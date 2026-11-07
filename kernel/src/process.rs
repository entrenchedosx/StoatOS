//! Single-CPU preemptive processes and the version 1 int80 ABI.
//!
//! Only trap return switches contexts. Syscalls run with IF=0, copy user
//! buffers through owned physical pages, and never suspend a Rust continuation
//! or carry a lock into another process. The desktop is scheduler task 0.

use crate::{
    arch::idt::TrapFrame,
    memory::user::{AddressSpace, STACK_TOP},
    sync::{Once, SpinLock},
    time,
};
use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tiger_protocol::caps;
use x86_64::{
    PhysAddr,
    registers::control::{Cr3, Cr3Flags},
    structures::paging::PhysFrame,
};

mod ksched;
use ksched::{DEFERRED, FsOutcome, IN_IDLE};
pub use ksched::{can_sleep, current_task, irq_tail, kernel_yield, prepare_kernel_sleep, sleep_kernel_ms, wake_kernel, yield_trap};

/// Two slots hold the kernel's idle and filesystem threads.
const MAX_TASKS: usize = 34;
const MAX_IO: usize = 64 * 1024;
const HEAP_START: u64 = 0x6000_0000;
const HEAP_END: u64 = 0x6400_0000;
const EPERM: i64 = -1;
const EACCES: i64 = -13;
static SCHEDULER: Once<SpinLock<Scheduler>> = Once::new();
static ENABLED: AtomicBool = AtomicBool::new(false);
static DESKTOP_IDLE: AtomicBool = AtomicBool::new(false);
static IDLE_SAMPLES: AtomicU64 = AtomicU64::new(0);
static BUSY_SAMPLES: AtomicU64 = AtomicU64::new(0);
static SHELL_REQUESTS: SpinLock<Vec<crate::apps::Request>> = SpinLock::new("shell-requests", Vec::new());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Runnable,
    Sleeping(u64),
    Waiting(u64),
    GuiWait(u64),
    /// A kernel thread asleep until the uptime deadline or an explicit wake-up.
    KernelSleep(u64),
    /// A process waiting for the filesystem worker to finish this job.
    FsWait(u64),
    Terminated(i64),
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct FxState([u8; 512]);
impl FxState {
    fn clean() -> Self {
        let mut s = Self([0; 512]);
        s.0[0..2].copy_from_slice(&0x037fu16.to_le_bytes());
        s.0[24..28].copy_from_slice(&0x1f80u32.to_le_bytes());
        s
    }
    fn save(&mut self) {
        // SAFETY: CPU FXSR enabled at init; aligned writable 512-byte buffer.
        unsafe { core::arch::asm!("fxsave64 [{}]", in(reg) self.0.as_mut_ptr(), options(nostack)) };
    }
    fn restore(&self) {
        // SAFETY: buffer contains clean defaults or state produced by FXSAVE.
        unsafe { core::arch::asm!("fxrstor64 [{}]", in(reg) self.0.as_ptr(), options(nostack)) };
    }
}

struct Task {
    pid: u64,
    parent: u64,
    name: String,
    state: State,
    frame: Option<TrapFrame>,
    fx: FxState,
    space: Option<AddressSpace>,
    allocations: Vec<(u64, u64)>,
    entered: bool,
    preemptions: u64,
    switches: u64,
    fault_vector: Option<u8>,
    gui: String,
    gui_updates: u64,
    freed_frames: usize,
    stdin: [u8; 256],
    stdin_len: usize,
    waited: bool,
    app_kind: Option<u32>,
    /// Privileges granted by whoever created the process; see `tiger_protocol::caps`.
    caps: u32,
    /// Whether the process ever created a window (its launch did not fail early).
    had_window: bool,
    launch_arg: String,
}

impl Task {
    /// A task with every field at its starting value; callers set what differs.
    fn blank() -> Task {
        Task {
            pid: 0,
            parent: 0,
            name: String::new(),
            state: State::Runnable,
            frame: None,
            fx: FxState::clean(),
            space: None,
            allocations: Vec::new(),
            entered: true,
            preemptions: 0,
            switches: 0,
            fault_vector: None,
            gui: String::new(),
            gui_updates: 0,
            freed_frames: 0,
            stdin: [0; 256],
            stdin_len: 0,
            waited: false,
            app_kind: None,
            caps: 0,
            had_window: false,
            launch_arg: String::new(),
        }
    }
}

struct Scheduler {
    kernel_root: u64,
    tasks: Vec<Task>,
    current: usize,
    next_pid: u64,
    verified: bool,
    waiters: tiger_util::waitqueue::WaitQueue<MAX_TASKS>,
    /// Kernel idle thread: runs only when nothing else can.
    idle: usize,
    /// Kernel thread that executes filesystem system calls.
    worker: usize,
    /// Task to run next if it is runnable (set by wake-ups so they are prompt).
    prefer: Option<usize>,
    next_job: u64,
}

impl Scheduler {
    fn spawn(&mut self, name: &str, bytes: &[u8], parent: u64, identity: Option<(u32, u32)>) -> Result<u64, &'static str> {
        let slot = self.tasks.iter().position(|t| {
            t.pid != 0 && matches!(t.state, State::Terminated(_)) && t.space.is_none() && (t.waited || t.parent == 0 && self.verified)
        });
        if slot.is_none() && self.tasks.len() == MAX_TASKS {
            return Err("process table full");
        }
        let elf = tiger_elf::parse(bytes).map_err(|_| "invalid ELF64 executable")?;
        let mut space = AddressSpace::new(self.kernel_root)?;
        for seg in &elf.segments {
            let start = seg.vaddr & !4095;
            // The validator bounds this already; keep the loader free of
            // arithmetic that a malformed image could turn into a panic.
            let segment_end = seg.vaddr.checked_add(seg.memory_size).ok_or("invalid ELF64 executable")?;
            let rounded_end = segment_end.checked_add(4095).ok_or("invalid ELF64 executable")?;
            let pages = (rounded_end - start) / 4096;
            if pages != 0 {
                space.map(start, pages, seg.writable(), seg.executable())?;
            }
            space.load_segment(seg.vaddr, seg.data);
        }
        // 64 KiB stack with unmapped pages above and below it.
        space.map(STACK_TOP - 65536, 16, true, false)?;
        let pid = self.next_pid;
        self.next_pid = self.next_pid.checked_add(1).ok_or("PID exhausted")?;
        let task = Task {
            pid,
            parent,
            name: name.to_string(),
            state: State::Runnable,
            frame: Some(TrapFrame::user(elf.entry, STACK_TOP - 8)),
            fx: FxState::clean(),
            space: Some(space),
            allocations: Vec::new(),
            entered: false,
            preemptions: 0,
            switches: 0,
            fault_vector: None,
            gui: String::new(),
            gui_updates: 0,
            freed_frames: 0,
            stdin: [0; 256],
            stdin_len: 0,
            waited: false,
            // Only the desktop's own launcher assigns an identity and capabilities;
            // an executable's name or a window request can never confer either.
            app_kind: identity.map(|(kind, _)| kind),
            caps: identity.map_or(0, |(_, caps)| caps),
            had_window: false,
            launch_arg: String::new(),
        };
        crate::log::info!(
            "process",
            "spawn pid={pid} parent={parent} {name} entry={:#x} cr3={:#x}",
            elf.entry,
            task.space.as_ref().unwrap().root()
        );
        if let Some(i) = slot {
            self.tasks[i] = task;
        } else {
            self.tasks.push(task);
        }
        Ok(pid)
    }

    fn switch(&mut self, frame: &mut TrapFrame, timer: bool) {
        let now = time::uptime_ms();
        for i in 0..self.tasks.len() {
            let wake = match self.tasks[i].state {
                State::Sleeping(deadline) | State::GuiWait(deadline) | State::KernelSleep(deadline) => now >= deadline,
                _ => false,
            };
            if wake {
                self.tasks[i].state = State::Runnable;
            }
        }
        let old = self.current;
        self.tasks[old].frame = Some(*frame);
        let next = self.pick(old);
        IN_IDLE.store(next == self.idle, Ordering::Relaxed);
        if next == old {
            return;
        }
        self.tasks[old].fx.save();
        if timer && self.tasks[old].space.is_some() {
            self.tasks[old].preemptions += 1;
        }
        self.current = next;
        self.tasks[next].switches += 1;
        let root = self.tasks[next].space.as_ref().map_or(self.kernel_root, AddressSpace::root);
        // SAFETY: every space shares the mapped kernel image, heap, interrupt
        // stack and supervisor-only direct map. User half belongs to next task.
        unsafe { Cr3::write(PhysFrame::containing_address(PhysAddr::new(root)), Cr3Flags::empty()) };
        *frame = self.tasks[next].frame.expect("runnable context");
        self.tasks[next].fx.restore();
    }

    /// Chooses the task to run next: a task a wake-up asked for, else the next
    /// runnable one in round-robin order, else the idle thread.
    fn pick(&mut self, old: usize) -> usize {
        if let Some(preferred) = self.prefer.take()
            && self.tasks[preferred].state == State::Runnable
        {
            return preferred;
        }
        let len = self.tasks.len();
        (1..=len)
            .map(|offset| (old + offset) % len)
            .find(|&i| i != self.idle && self.tasks[i].state == State::Runnable)
            .unwrap_or(self.idle)
    }

    fn terminate(&mut self, status: i64) {
        self.end_task(self.current, status);
    }

    fn end_task(&mut self, index: usize, status: i64) {
        let task = &mut self.tasks[index];
        task.state = State::Terminated(status);
        crate::log::info!("process", "exit pid={} {} status={status} preemptions={}", task.pid, task.name, task.preemptions);
        let pid = task.pid;
        // Shared surfaces this process had mapped go back first, so their
        // frames are freed as soon as the window server lets go too.
        if let Some(space) = task.space.as_mut() {
            space.release_all_shared();
        }
        crate::gui::owner_exit_with_status(pid, status, task.app_kind.filter(|_| !task.had_window));
        self.waiters.cancel(index as u64);
        let tasks = &mut self.tasks;
        self.waiters.wake_all(pid, |waiter| {
            let waiter = &mut tasks[waiter as usize];
            assert_eq!(waiter.state, State::Waiting(pid));
            waiter.frame.as_mut().expect("blocked waiter frame").rax = status as u64;
            waiter.state = State::Runnable;
        });
        for child in &mut self.tasks {
            if child.parent == pid {
                child.parent = 0;
            }
        }
    }
}

pub fn init() {
    use x86_64::registers::model_specific::{Efer, EferFlags, Msr};
    assert!(crate::arch::cpu::info().features.nx && Efer::read().contains(EferFlags::NO_EXECUTE_ENABLE), "userspace requires NX/NXE");
    // SAFETY: ABI v1 exclusively uses the checked int80/TSS entry. Disable
    // unused fast entry instructions instead of trusting firmware MSR state.
    unsafe {
        Efer::update(|flags| flags.remove(EferFlags::SYSTEM_CALL_EXTENSIONS));
        #[allow(unused_unsafe)]
        let leaf = core::arch::x86_64::__cpuid(1);
        if leaf.edx & (1 << 11) != 0 {
            Msr::new(0x174).write(0);
        }
    }
    // Enable legacy x87/SSE state management, leave AVX/XSAVE unavailable: the
    // v1 context saves x87/MMX/XMM, not extended vector registers.
    // SAFETY: single boot CPU; clears EM/TS, sets MP, WP, OSFXSR/OSXMMEXCPT.
    unsafe {
        let mut cr0: u64;
        let mut cr4: u64;
        core::arch::asm!("mov {}, cr0", out(reg) cr0, options(nostack));
        core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nostack));
        cr0 = (cr0 & !((1 << 2) | (1 << 3))) | (1 << 1) | (1 << 16);
        cr4 = (cr4 | (1 << 9) | (1 << 10)) & !((1 << 18) | (1 << 16));
        core::arch::asm!("mov cr0, {}", in(reg) cr0, options(nostack));
        core::arch::asm!("mov cr4, {}", in(reg) cr4, options(nostack));
    }
    let desktop = Task {
        pid: 0,
        parent: 0,
        name: "Tiger Desktop".to_string(),
        state: State::Runnable,
        frame: None,
        fx: FxState::clean(),
        space: None,
        allocations: Vec::new(),
        entered: true,
        preemptions: 0,
        switches: 0,
        fault_vector: None,
        gui: String::new(),
        gui_updates: 0,
        freed_frames: 0,
        stdin: [0; 256],
        stdin_len: 0,
        waited: false,
        app_kind: None,
        caps: tiger_protocol::caps::ALL,
        had_window: false,
        launch_arg: String::new(),
    };
    let mut scheduler = Scheduler {
        kernel_root: Cr3::read().0.start_address().as_u64(),
        tasks: vec![desktop],
        current: 0,
        next_pid: 1,
        verified: false,
        waiters: tiger_util::waitqueue::WaitQueue::new(),
        idle: 0,
        worker: 0,
        prefer: None,
        next_job: 1,
    };
    ksched::start_threads(&mut scheduler);
    assert!(SCHEDULER.set(SpinLock::new("scheduler", scheduler)).is_ok());
    // Spawn before enabling scheduling; no intermediate partial boot is visible.
    for name in ["worker-a", "worker-b", "syscall-test", "fault-test", "tiger-status"] {
        spawn_path(&format!("/bin/{name}.elf")).expect("loading bundled userspace ELF");
    }
    ENABLED.store(true, Ordering::Release);
    crate::log::info!("process", "scheduler active: 4-tick quantum, desktop plus standalone ELF64 processes");
}

pub fn spawn_path(path: &str) -> Result<u64, &'static str> {
    let bytes = crate::fs::with(|vfs| vfs.read_file(path)).map_err(|_| "executable not found")?;
    let mut s = SCHEDULER.expect("scheduler").lock();
    let parent = s.tasks[s.current].pid;
    s.spawn(path.rsplit('/').next().unwrap_or(path).trim_end_matches(".elf"), &bytes, parent, None)
}

pub fn spawn_app(kind: crate::apps::AppKind, arg: Option<&str>) -> Result<u64, &'static str> {
    let name = kind.executable();
    let bytes = crate::fs::with(|vfs| vfs.read_file(&format!("/bin/{name}.elf"))).map_err(|_| "application executable missing")?;
    let mut s = SCHEDULER.expect("scheduler").lock();
    let kind_id = kind as u32;
    let pid = s.spawn(name, &bytes, 0, Some((kind_id, tiger_protocol::caps::for_app(kind_id))))?;
    let task = s.tasks.iter_mut().find(|t| t.pid == pid).unwrap();
    task.launch_arg = arg.unwrap_or("").to_string();
    crate::log::info!("gui", "launched {name} as isolated pid={pid} arg={}", task.launch_arg);
    Ok(pid)
}

pub fn is_alive(pid: u64) -> bool {
    SCHEDULER.get().is_some_and(|s| s.lock().tasks.iter().any(|t| t.pid == pid && !matches!(t.state, State::Terminated(_))))
}

pub fn wake_gui(pid: u64) {
    if let Some(scheduler) = SCHEDULER.get() {
        let mut s = scheduler.lock();
        if let Some(index) = s.tasks.iter().position(|t| t.pid == pid && matches!(t.state, State::GuiWait(_))) {
            s.tasks[index].state = State::Runnable;
            // GUI work is interactive: run the client at the next interrupt
            // instead of waiting out the four-tick scheduling quantum.
            s.prefer = Some(index);
            ksched::request_switch();
        }
    }
}

/// Drops `pid`'s mapping of a shared surface after the desktop closed its
/// window while the process keeps running. Never called under the scheduler lock.
pub fn release_surface_mapping(pid: u64, run: crate::memory::shared::RunId) {
    if let Some(scheduler) = SCHEDULER.get() {
        let mut s = scheduler.lock();
        if let Some(space) = s.tasks.iter_mut().find(|t| t.pid == pid).and_then(|t| t.space.as_mut()) {
            space.unmap_shared(run);
        }
    }
}

pub fn take_shell_requests() -> Vec<crate::apps::Request> {
    core::mem::take(&mut *SHELL_REQUESTS.lock())
}

fn shell_request(request: crate::apps::Request) -> Result<i64, i64> {
    let mut requests = SHELL_REQUESTS.lock();
    if requests.len() >= 32 {
        return Err(-11);
    }
    requests.push(request);
    Ok(0)
}

pub fn kill(pid: u64) -> Result<(), &'static str> {
    if pid == 0 {
        return Err("cannot terminate desktop");
    }
    let mut s = SCHEDULER.expect("scheduler").lock();
    let index = s.tasks.iter().position(|t| t.pid == pid).ok_or("process not found")?;
    if s.tasks[index].space.is_none() {
        return Err("cannot terminate a kernel thread");
    }
    if matches!(s.tasks[index].state, State::Terminated(_)) {
        return Err("process already terminated");
    }
    s.end_task(index, 137);
    Ok(())
}

pub fn send_input(pid: u64, bytes: &[u8]) -> Result<(), &'static str> {
    let mut s = SCHEDULER.expect("scheduler").lock();
    let t = s.tasks.iter_mut().find(|t| t.pid == pid && pid != 0 && !matches!(t.state, State::Terminated(_))).ok_or("process not found")?;
    if bytes.len() > t.stdin.len() - t.stdin_len {
        return Err("stdin queue full");
    }
    t.stdin[t.stdin_len..t.stdin_len + bytes.len()].copy_from_slice(bytes);
    t.stdin_len += bytes.len();
    Ok(())
}

pub fn on_timer(frame: &mut TrapFrame) {
    if ENABLED.load(Ordering::Acquire) {
        if IN_IDLE.load(Ordering::Relaxed) || (!frame.is_user() && DESKTOP_IDLE.load(Ordering::Relaxed)) {
            IDLE_SAMPLES.fetch_add(1, Ordering::Relaxed);
        } else {
            BUSY_SAMPLES.fetch_add(1, Ordering::Relaxed);
        }
        ksched::wake_expired_sleepers();
        if time::ticks().is_multiple_of(4) {
            SCHEDULER.expect("scheduler").lock().switch(frame, true);
        }
    }
}

pub fn desktop_idle(idle: bool) {
    DESKTOP_IDLE.store(idle, Ordering::Relaxed);
}

/// PIT samples classify the interrupted context, not host CPU utilisation.
pub fn scheduling_samples() -> String {
    format!("Idle PIT samples: {}\nActive PIT samples: {}\n", IDLE_SAMPLES.load(Ordering::Relaxed), BUSY_SAMPLES.load(Ordering::Relaxed))
}

pub fn fault(frame: &mut TrapFrame) {
    if !ENABLED.load(Ordering::Acquire) {
        crate::fatal::cpu_exception(frame);
    }
    let mut s = SCHEDULER.expect("scheduler").lock();
    assert!(s.current != 0 && frame.is_user(), "userspace fault without current process");
    let i = s.current;
    s.tasks[i].fault_vector = Some(frame.vector());
    crate::log::warn!(
        "process",
        "fault contained: pid={} {} vector={} rip={:#x} error={:#x}",
        s.tasks[i].pid,
        s.tasks[i].name,
        frame.vector(),
        frame.rip,
        frame.error_code
    );
    s.terminate(128 + i64::from(frame.vector()));
    s.switch(frame, false);
}

fn user_bytes(s: &Scheduler, addr: u64, len: u64) -> Result<Vec<u8>, i64> {
    if len > MAX_IO as u64 {
        return Err(-22);
    }
    let space = s.tasks[s.current].space.as_ref().ok_or(-14i64)?;
    if !space.validate(addr, len as usize, false) {
        return Err(-14);
    }
    let mut bytes = vec![0; len as usize];
    space.copy_in(addr, &mut bytes).map_err(|_| -14i64)?;
    Ok(bytes)
}

fn user_path(s: &Scheduler, ptr: u64, len: u64) -> Result<String, i64> {
    if len == 0 || len > 255 {
        return Err(-22);
    }
    let b = user_bytes(s, ptr, len)?;
    let text = core::str::from_utf8(&b).map_err(|_| -22i64)?;
    // Normalize before VFS dispatch; relative paths use a fixed home cwd.
    tiger_vfs::path::normalize("/home/tiger", text).map_err(|_| -22)
}

/// A path the caller wants to create, change or delete. Unprivileged
/// processes may only do that under `/home` and `/tmp`: the programs in `/bin`
/// and the system configuration are not theirs to replace.
fn user_mutable_path(s: &Scheduler, ptr: u64, len: u64) -> Result<String, i64> {
    let path = user_path(s, ptr, len)?;
    if tiger_vfs::path::user_may_modify(&path) { Ok(path) } else { Err(EACCES) }
}

/// Fails with `EPERM` unless the running process holds `capability`.
fn require(s: &Scheduler, capability: u32) -> Result<(), i64> {
    if s.tasks[s.current].caps & capability == capability { Ok(()) } else { Err(EPERM) }
}

fn fs_error(error: tiger_vfs::VfsError) -> i64 {
    use tiger_vfs::VfsError as E;
    match error {
        E::NotFound => -2,
        E::NotADirectory => -20,
        E::IsADirectory => -21,
        E::AlreadyExists => -17,
        E::InvalidPath => -22,
        E::DirectoryNotEmpty => -39,
        E::ReadOnly => -30,
        E::NoSpace => -28,
        E::Unsupported => -95,
        E::Busy => -16,
        E::Io => -5,
    }
}

fn user_output(s: &Scheduler, addr: u64, cap: u64, bytes: &[u8]) -> Result<i64, i64> {
    if cap > MAX_IO as u64 {
        return Err(-22);
    }
    let space = s.tasks[s.current].space.as_ref().ok_or(-14i64)?;
    if !space.validate(addr, cap as usize, true) {
        return Err(-14);
    }
    if bytes.len() > cap as usize {
        return Err(-22);
    }
    space.copy_out(addr, bytes).map_err(|_| -14i64)?;
    Ok(bytes.len() as i64)
}

/// Serialises one directory entry into the 272-byte wire record shared by
/// READ_DIR and the paged READ_AT directory path.
fn encode_dir_record(record: &mut [u8], entry: &tiger_vfs::DirEntry) -> Result<(), i64> {
    if record.len() < 272 || entry.name.len() > 256 {
        return Err(-22);
    }
    record[..272].fill(0);
    let kind: u32 = if entry.kind == tiger_vfs::NodeKind::Directory { 1 } else { 0 };
    record[..4].copy_from_slice(&kind.to_le_bytes());
    record[4..8].copy_from_slice(&(entry.name.len() as u32).to_le_bytes());
    record[8..16].copy_from_slice(&entry.size.to_le_bytes());
    record[16..16 + entry.name.len()].copy_from_slice(entry.name.as_bytes());
    Ok(())
}

pub fn syscall(frame: &mut TrapFrame) {
    if !frame.is_user() || !ENABLED.load(Ordering::Acquire) {
        frame.rax = (-38i64) as u64;
        return;
    }
    let mut s = SCHEDULER.expect("scheduler").lock();
    let i = s.current;
    assert!(i != 0);
    if !s.tasks[i].entered {
        s.tasks[i].entered = true;
        crate::log::info!("process", "ring3: entered pid={} {} cs={:#x}", s.tasks[i].pid, s.tasks[i].name, frame.cs);
    }
    let (a, b, c, d) = (frame.rdi, frame.rsi, frame.rdx, frame.r10);
    let mut reschedule = false;
    let result: Result<i64, i64> = (|| {
        match frame.rax {
            0 => Ok(1),
            1 => {
                let bytes = user_bytes(&s, a, b)?;
                let text = core::str::from_utf8(&bytes).map_err(|_| -22i64)?;
                crate::log::info!("user", "pid={} {}: {}", s.tasks[i].pid, s.tasks[i].name, text.trim_end());
                Ok(b as i64)
            }
            2 => {
                s.terminate((a & 255) as i64);
                reschedule = true;
                Ok(0)
            }
            3 => {
                if a > 86_400_000 {
                    return Err(-22);
                }
                s.tasks[i].state = State::Sleeping(time::uptime_ms().saturating_add(a));
                reschedule = true;
                Ok(0)
            }
            4 => Ok(time::uptime_ms() as i64),
            5 => Ok(s.tasks[i].pid as i64),
            6 => {
                let path = user_path(&s, a, b)?;
                if d > MAX_IO as u64 {
                    return Err(-22);
                }
                if !s.tasks[i].space.as_ref().unwrap().validate(c, d as usize, true) {
                    return Err(-14);
                }
                let (destination, capacity) = (c, d);
                s.defer_fs(
                    i,
                    Box::new(move || {
                        let read = crate::fs::with(|vfs| {
                            if vfs.metadata(&path).map_err(fs_error)?.size > capacity {
                                return Err(-22i64);
                            }
                            vfs.read_file(&path).map_err(fs_error)
                        });
                        match read {
                            Ok(bytes) if bytes.len() as u64 <= capacity => {
                                let value = bytes.len() as i64;
                                FsOutcome::Output { addr: destination, bytes, value }
                            }
                            Ok(_) => FsOutcome::Done(Err(-22)),
                            Err(code) => FsOutcome::Done(Err(code)),
                        }
                    }),
                )
            }
            7 => {
                let path = user_mutable_path(&s, a, b)?;
                let bytes = user_bytes(&s, c, d)?;
                let length = d as i64;
                s.defer_fs(
                    i,
                    Box::new(move || {
                        FsOutcome::Done(crate::fs::with(|vfs| vfs.write_file(&path, &bytes)).map(|()| length).map_err(fs_error))
                    }),
                )
            }
            8 => {
                let path = user_mutable_path(&s, a, b)?;
                s.defer_fs(i, Box::new(move || FsOutcome::Done(crate::fs::with(|vfs| vfs.remove(&path)).map(|()| 0).map_err(fs_error))))
            }
            9 => {
                let path = user_path(&s, a, b)?;
                s.defer_fs(
                    i,
                    Box::new(move || match crate::fs::with(|vfs| vfs.read_file(&path)) {
                        Ok(image) => {
                            FsOutcome::Spawn { name: path.rsplit('/').next().unwrap_or(&path).trim_end_matches(".elf").to_string(), image }
                        }
                        Err(_) => FsOutcome::Done(Err(-2)),
                    }),
                )
            }
            10 => {
                if a == 0 || a > 4096 {
                    return Err(-22);
                }
                let t = &mut s.tasks[i];
                // First-fit allocation reuses released ranges. The fixed heap
                // window bounds per-process memory and pointer validation work.
                let mut addr = HEAP_START;
                loop {
                    let end = addr + a * 4096;
                    if let Some(&(start, pages)) = t.allocations.iter().find(|&&(start, pages)| addr < start + pages * 4096 && start < end)
                    {
                        addr = start + pages * 4096;
                    } else {
                        break;
                    }
                }
                let end = addr.checked_add(a * 4096).ok_or(-12i64)?;
                if end > HEAP_END {
                    return Err(-12);
                }
                t.space.as_mut().unwrap().map(addr, a, true, false).map_err(|_| -12i64)?;
                t.allocations.push((addr, a));
                Ok(addr as i64)
            }
            11 => {
                if b > 1024 {
                    return Err(-22);
                }
                let bytes = user_bytes(&s, a, b)?;
                let text = core::str::from_utf8(&bytes).map_err(|_| -22i64)?;
                s.tasks[i].gui = text.to_string();
                s.tasks[i].gui_updates += 1;
                Ok(b as i64)
            }
            12 => {
                reschedule = true;
                Ok(0)
            }
            13 => {
                let child_index = s.tasks.iter().position(|t| t.pid == a && t.parent == s.tasks[i].pid && !t.waited).ok_or(-2i64)?;
                s.tasks[child_index].waited = true;
                if let State::Terminated(status) = s.tasks[child_index].state {
                    Ok(status)
                } else {
                    s.waiters.wait(i as u64, a).expect("one wait per blocked task; queue sized to process table");
                    s.tasks[i].state = State::Waiting(a);
                    reschedule = true;
                    Ok(0)
                }
            }
            14 => {
                if b > 256 {
                    return Err(-22);
                }
                let t = &mut s.tasks[i];
                if !t.space.as_ref().unwrap().validate(a, b as usize, true) {
                    return Err(-14);
                }
                if b == 0 {
                    return Ok(0);
                }
                let n = (b as usize).min(t.stdin_len);
                if n == 0 {
                    return Err(-11);
                }
                t.space.as_ref().unwrap().copy_out(a, &t.stdin[..n]).map_err(|_| -14i64)?;
                t.stdin.copy_within(n..t.stdin_len, 0);
                t.stdin_len -= n;
                Ok(n as i64)
            }
            15 => {
                let t = &mut s.tasks[i];
                let index = t.allocations.iter().position(|&(addr, count)| addr == a && count == b).ok_or(-22i64)?;
                t.space.as_mut().unwrap().unmap(a, b).map_err(|_| -22i64)?;
                t.allocations.swap_remove(index);
                Ok(0)
            }
            16..=22 | 39 | 43..=45 => {
                let pid = s.tasks[i].pid;
                let mut new_identity = None;
                if frame.rax == 16 {
                    if b != 112 {
                        return Err(-22);
                    }
                    let mut header = [0u8; 12];
                    s.tasks[i].space.as_ref().unwrap().copy_in(a, &mut header).map_err(|_| -14i64)?;
                    let kind = u32::from_le_bytes(header[8..12].try_into().unwrap());
                    if kind >= 6 || s.tasks[i].app_kind.is_some_and(|identity| identity != kind) {
                        return Err(-13);
                    }
                    new_identity = Some(kind);
                }
                let result = crate::gui::syscall(pid, s.tasks[i].space.as_mut().unwrap(), frame.rax, a, b, c, d);
                if result.is_ok()
                    && let Some(kind) = new_identity
                {
                    s.tasks[i].app_kind = Some(kind);
                    s.tasks[i].had_window = true;
                }
                result
            }
            23 => {
                if b > 60_000 {
                    return Err(-22);
                }
                if !crate::gui::has_events(s.tasks[i].pid, a)? {
                    s.tasks[i].state = State::GuiWait(time::uptime_ms().saturating_add(b));
                    reschedule = true;
                }
                Ok(0)
            }
            24 => {
                let path = user_path(&s, a, b)?;
                if d > MAX_IO as u64 {
                    return Err(-22);
                }
                if !s.tasks[i].space.as_ref().unwrap().validate(c, d as usize, true) {
                    return Err(-14);
                }
                let (destination, capacity) = (c, d as usize);
                s.defer_fs(
                    i,
                    Box::new(move || {
                        let listing = crate::fs::with(|vfs| vfs.read_dir(&path)).map_err(fs_error).and_then(|entries| {
                            let length = entries.len().checked_mul(272).ok_or(-22i64)?;
                            if length > capacity {
                                return Err(-22);
                            }
                            let mut out = vec![0; length];
                            for (entry, record) in entries.iter().zip(out.as_chunks_mut::<272>().0) {
                                if entry.name.len() > 256 {
                                    return Err(-22);
                                }
                                let kind: u32 = if entry.kind == tiger_vfs::NodeKind::File { 0 } else { 1 };
                                record[..4].copy_from_slice(&kind.to_le_bytes());
                                record[4..8].copy_from_slice(&(entry.name.len() as u32).to_le_bytes());
                                record[8..16].copy_from_slice(&entry.size.to_le_bytes());
                                record[16..16 + entry.name.len()].copy_from_slice(entry.name.as_bytes());
                            }
                            Ok(out)
                        });
                        match listing {
                            Ok(bytes) => {
                                let value = bytes.len() as i64;
                                FsOutcome::Output { addr: destination, bytes, value }
                            }
                            Err(code) => FsOutcome::Done(Err(code)),
                        }
                    }),
                )
            }
            25 => {
                let path = user_path(&s, a, b)?;
                if d != 40 {
                    return Err(-22);
                }
                if !s.tasks[i].space.as_ref().unwrap().validate(c, 40, true) {
                    return Err(-14);
                }
                let destination = c;
                s.defer_fs(
                    i,
                    Box::new(move || {
                        let info = crate::fs::with(|vfs| Ok::<_, tiger_vfs::VfsError>((vfs.metadata(&path)?, vfs.space(&path)?)))
                            .map_err(fs_error);
                        match info {
                            Ok((meta, space)) => {
                                let mut out = alloc::vec![0u8; 40];
                                out[..8].copy_from_slice(&meta.size.to_le_bytes());
                                out[8..12]
                                    .copy_from_slice(&(if meta.kind == tiger_vfs::NodeKind::File { 0u32 } else { 1u32 }).to_le_bytes());
                                out[12..16].copy_from_slice(&u32::from(meta.read_only).to_le_bytes());
                                out[16..20].copy_from_slice(&u32::from(space.persistent).to_le_bytes());
                                out[24..32].copy_from_slice(&space.total_bytes.to_le_bytes());
                                out[32..40].copy_from_slice(&space.used_bytes.to_le_bytes());
                                FsOutcome::Output { addr: destination, bytes: out, value: 40 }
                            }
                            Err(code) => FsOutcome::Done(Err(code)),
                        }
                    }),
                )
            }
            26 => {
                let path = user_mutable_path(&s, a, b)?;
                s.defer_fs(i, Box::new(move || FsOutcome::Done(crate::fs::with(|vfs| vfs.create_dir(&path)).map(|()| 0).map_err(fs_error))))
            }
            27 => {
                let mut text = "PID PPID STATE SWITCH PREEMPT FRAMES NAME\n".to_string();
                for task in &s.tasks {
                    text += &format!(
                        "{} {} {:?} {} {} {} {}\n",
                        task.pid,
                        task.parent,
                        task.state,
                        task.switches,
                        task.preemptions,
                        task.space.as_ref().map_or(0, AddressSpace::frame_count),
                        task.name
                    );
                }
                user_output(&s, a, b, text.as_bytes())
            }
            28 => {
                if a == 0 {
                    return Err(-13);
                }
                let target = s.tasks.iter().position(|t| t.pid == a && !matches!(t.state, State::Terminated(_))).ok_or(-2i64)?;
                // A process may end itself and the processes it started; ending
                // anyone else's takes the KILL_ANY capability.
                if s.tasks[target].space.is_none() {
                    return Err(EPERM);
                }
                if target != i && s.tasks[target].parent != s.tasks[i].pid {
                    require(&s, caps::KILL_ANY)?;
                }
                s.end_task(target, 137);
                if target == i {
                    reschedule = true;
                }
                Ok(0)
            }
            29 => {
                let bytes = user_bytes(&s, b, c)?;
                let sender = s.tasks[i].pid;
                let task =
                    s.tasks.iter_mut().find(|t| t.pid == a && t.pid != 0 && !matches!(t.state, State::Terminated(_))).ok_or(-2i64)?;
                // Input is only ever delivered to a process the sender started.
                if task.parent != sender {
                    return Err(EPERM);
                }
                if bytes.len() > task.stdin.len() - task.stdin_len {
                    return Err(-11);
                }
                task.stdin[task.stdin_len..task.stdin_len + bytes.len()].copy_from_slice(&bytes);
                task.stdin_len += bytes.len();
                Ok(bytes.len() as i64)
            }
            30 => {
                require(&s, caps::LAUNCH)?;
                let kind = crate::apps::AppKind::ALL.get(a as usize).copied().ok_or(-22i64)?;
                let arg = if c == 0 { None } else { Some(user_path(&s, b, c)?) };
                shell_request(crate::apps::Request::Open { kind, arg })
            }
            31 => user_output(&s, a, b, s.tasks[i].launch_arg.as_bytes()),
            32 => {
                require(&s, caps::POWER)?;
                let request = match a {
                    0 => crate::apps::Request::Shutdown,
                    1 => crate::apps::Request::Reboot,
                    _ => return Err(-22),
                };
                shell_request(request)
            }
            33 => {
                let text = format!(
                    "{}\n{}{}{}",
                    crate::sysinfo::version_line(),
                    crate::sysinfo::uptime_text(),
                    crate::sysinfo::meminfo_text(),
                    crate::sysinfo::display_text()
                );
                user_output(&s, a, b, text.as_bytes())
            }
            34 | 35 => {
                if b != 48 {
                    return Err(-22);
                }
                let mut request = [0u8; 48];
                s.tasks[i].space.as_ref().unwrap().copy_in(a, &mut request).map_err(|_| -14i64)?;
                let field = |n: usize| u64::from_le_bytes(request[n * 8..n * 8 + 8].try_into().unwrap());
                let path = if frame.rax == 35 { user_mutable_path(&s, field(0), field(1))? } else { user_path(&s, field(0), field(1))? };
                let (offset, buffer, length, flags) = (field(2), field(3), field(4), field(5));
                if flags != 0 || length > MAX_IO as u64 || offset.checked_add(length).is_none() {
                    return Err(-22);
                }
                if frame.rax == 34 {
                    if !s.tasks[i].space.as_ref().unwrap().validate(buffer, length as usize, true) {
                        return Err(-14);
                    }
                    s.defer_fs(
                        i,
                        Box::new(move || {
                            let mut bytes = vec![0u8; length as usize];
                            // Directories are read as a bounded, offset-addressed
                            // sequence of 272-byte records. The offset is a byte offset
                            // and must land on a record boundary. Each page re-lists the
                            // directory, so concurrent changes can shift later pages;
                            // this is a best-effort walk, not a stable snapshot.
                            let count = crate::fs::with(|vfs| {
                                if !vfs.is_dir(&path) {
                                    return vfs.read_at(&path, &mut bytes, offset).map_err(fs_error);
                                }
                                let entries = vfs.read_dir(&path).map_err(fs_error)?;
                                let total = entries.len().checked_mul(272).ok_or(-28i64)?;
                                let start = usize::try_from(offset).map_err(|_| -22i64)?;
                                if start % 272 != 0 {
                                    return Err(-22);
                                }
                                if start >= total {
                                    return Ok(0usize);
                                }
                                let want = (length as usize / 272).min((total - start) / 272);
                                for (index, entry) in entries.iter().skip(start / 272).take(want).enumerate() {
                                    encode_dir_record(&mut bytes[index * 272..(index + 1) * 272], entry)?;
                                }
                                Ok(want * 272)
                            });
                            match count {
                                Ok(count) => {
                                    bytes.truncate(count);
                                    FsOutcome::Output { addr: buffer, bytes, value: count as i64 }
                                }
                                Err(code) => FsOutcome::Done(Err(code)),
                            }
                        }),
                    )
                } else {
                    let bytes = user_bytes(&s, buffer, length)?;
                    s.defer_fs(
                        i,
                        Box::new(move || {
                            FsOutcome::Done(crate::fs::with(|vfs| vfs.write_at(&path, &bytes, offset)).map(|n| n as i64).map_err(fs_error))
                        }),
                    )
                }
            }
            36 => {
                let path = user_mutable_path(&s, a, b)?;
                let length = c;
                s.defer_fs(
                    i,
                    Box::new(move || FsOutcome::Done(crate::fs::with(|vfs| vfs.truncate(&path, length)).map(|()| 0).map_err(fs_error))),
                )
            }
            37 => {
                let old = user_mutable_path(&s, a, b)?;
                let new = user_mutable_path(&s, c, d)?;
                s.defer_fs(
                    i,
                    Box::new(move || FsOutcome::Done(crate::fs::with(|vfs| vfs.rename(&old, &new)).map(|()| 0).map_err(fs_error))),
                )
            }
            38 => s.defer_fs(i, Box::new(|| FsOutcome::Done(crate::fs::with(|vfs| vfs.sync()).map(|()| 0).map_err(fs_error)))),
            42 => {
                // Status lines published by graphical processes with GUI_TEXT:
                // each record is the PID, a newline, the message, then 0x1E.
                let mut text = String::new();
                for task in s.tasks.iter().filter(|t| !t.gui.is_empty() && !matches!(t.state, State::Terminated(_))) {
                    text += &format!("{}\n{}\u{1e}", task.pid, task.gui);
                }
                user_output(&s, a, b, text.as_bytes())
            }
            40 => {
                let text = crate::desktop::settings_channel::applied_text();
                user_output(&s, a, b, text.as_bytes())
            }
            41 => {
                require(&s, caps::SETTINGS)?;
                if b > crate::desktop::settings_channel::MAX_SUBMISSION as u64 {
                    return Err(-22);
                }
                let bytes = user_bytes(&s, a, b)?;
                let text = core::str::from_utf8(&bytes).map_err(|_| -22i64)?;
                crate::desktop::settings_channel::submit(text).map(|generation| generation as i64).map_err(|_| -22)
            }
            _ => Err(-38),
        }
    })();
    if result == Err(DEFERRED) {
        // The call went to the filesystem worker; this process sleeps until it answers.
        reschedule = true;
    }
    frame.rax = result.unwrap_or_else(|error| error) as u64;
    if reschedule {
        s.switch(frame, false);
    }
}

/// Runs only in the desktop task: frees inactive spaces outside IRQ context.
/// The address spaces are removed under the scheduler lock but dropped after
/// it is released: freeing thousands of frames with interrupts disabled was
/// one of the longest interrupt-off sections in the system.
pub fn housekeeping() {
    if !ENABLED.load(Ordering::Acquire) {
        return;
    }
    loop {
        let next = {
            let mut s = SCHEDULER.expect("scheduler").lock();
            assert_eq!(s.current, 0);
            let Some(t) = s.tasks.iter_mut().find(|t| matches!(t.state, State::Terminated(_)) && t.space.is_some()) else {
                break;
            };
            let space = t.space.take().expect("space checked above");
            let frames = space.frame_count();
            t.freed_frames = frames;
            t.allocations.clear();
            (space, frames, t.pid, t.name.clone())
        };
        let (space, frames, pid, name) = next;
        let before = crate::memory::frames::stats().free_frames;
        drop(space);
        // This runs with interrupts enabled now, so another task can allocate
        // frames between the two readings. The per-space count above is the
        // figure that does not depend on concurrent allocator activity; the
        // frame allocator's own unit tests verify its accounting.
        let after = crate::memory::frames::stats().free_frames;
        crate::log::info!("process", "reaped pid={pid} {name} freed_frames={frames} free_before={before} free_after={after}");
    }
    let mut s = SCHEDULER.expect("scheduler").lock();
    if !s.verified {
        let passed = ["worker-a", "worker-b", "syscall-test"].iter().all(|name| {
            s.tasks.iter().any(|t| {
                &t.name == name
                    && t.state == State::Terminated(0)
                    && t.freed_frames > 0
                    && (!name.starts_with("worker") || t.preemptions >= 2)
            })
        });
        let contained = s.tasks.iter().any(|t| t.name == "fault-test" && t.fault_vector == Some(14) && t.freed_frames > 0);
        let gui = s.tasks.iter().any(|t| t.name == "tiger-status" && t.gui_updates > 0);
        let a = s.tasks.iter().find(|t| t.name == "worker-a").map_or(0, |t| t.preemptions);
        let b = s.tasks.iter().find(|t| t.name == "worker-b").map_or(0, |t| t.preemptions);
        if passed && contained && gui && a.min(b) * 2 >= a.max(b) {
            s.verified = true;
            crate::log::info!("selftest", "preemption fairness: worker-a={a} worker-b={b}");
            crate::log::info!(
                "selftest",
                "userspace: verified (Ring3, syscall validation, timer preemption, fault containment, frame cleanup, graphical IPC)"
            );
        }
    }
}

pub fn gui_snapshot() -> Vec<(u64, String)> {
    SCHEDULER
        .get()
        .map(|s| {
            s.lock()
                .tasks
                .iter()
                .filter(|t| !t.gui.is_empty() && !matches!(t.state, State::Terminated(_)))
                .map(|t| (t.pid, t.gui.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// `(pid, name, frames)` for every task that owns an address space, and the
/// frames of Ring 3 stacks/arenas are included in them.
pub fn frames_by_task() -> Vec<(u64, String, usize)> {
    // Best effort: when the caller is a syscall that already holds the
    // scheduler lock (reading /sys/memory), the per-process list is omitted.
    SCHEDULER
        .get()
        .and_then(|s| s.try_lock())
        .map(|s| s.tasks.iter().filter_map(|t| t.space.as_ref().map(|space| (t.pid, t.name.clone(), space.frame_count()))).collect())
        .unwrap_or_default()
}

pub fn snapshot() -> String {
    let Some(s) = SCHEDULER.get() else {
        return "scheduler starting\n".to_string();
    };
    let s = s.lock();
    let mut text = "PID PPID STATE       SWITCH PREEMPT FRAMES NAME\n".to_string();
    for t in &s.tasks {
        text += &format!(
            "{} {} {:?} {} {} {} {}\n",
            t.pid,
            t.parent,
            t.state,
            t.switches,
            t.preemptions,
            t.space.as_ref().map_or(0, AddressSpace::frame_count),
            t.name
        );
    }
    text
}
