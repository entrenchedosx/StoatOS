//! Single-CPU preemptive processes and the version 1 int80 ABI.
//!
//! Only trap return switches contexts. Syscalls run with IF=0, copy user
//! buffers through owned physical pages, and never suspend a Rust continuation
//! or carry a lock into another process. The desktop is scheduler task 0.

use crate::{
    arch::{gdt, idt::TrapFrame},
    memory::user::{AddressSpace, FaultOutcome, Prot, TLS_PAGES},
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
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use stoat_protocol::caps;
use x86_64::{
    PhysAddr, PrivilegeLevel,
    registers::control::{Cr3, Cr3Flags},
    registers::model_specific::Msr,
    registers::segmentation::{FS, GS, Segment, SegmentSelector},
    structures::paging::PhysFrame,
};

mod debug;
mod event;
mod filelock;
mod ksched;
pub(crate) mod local;
mod posix;
pub(crate) mod sandbox;
mod signal;
mod sockets;
use ksched::{DEFERRED, FsOutcome, IN_IDLE};
pub use ksched::{
    MAX_KERNEL_WORKERS, can_sleep, current_task, irq_tail, join_worker, kernel_yield, on_secondary_tick, prepare_kernel_sleep,
    sleep_kernel_ms, spawn_worker, wake_kernel, yield_trap,
};

/// The task table holds processes, their threads and the two kernel threads.
/// Process slots are limited separately so threads cannot starve process launch.
// Limits are sized for the scheduler's fixed wait queue and the per-task
// bookkeeping, not by an arbitrary process count: 512 task slots hold 128
// address spaces with 64 threads each, while the leader reserve keeps process
// launch possible when threads fill the table. The wait queue grows with
// MAX_TASKS and every lookup stays a linear scan of at most 512 entries.
const MAX_TASKS: usize = 512;
const MAX_PROCESSES: usize = 128;
const MAX_THREADS_PER_PROCESS: usize = 64;
const MAX_IO: usize = 64 * 1024;
/// Thread stacks are 16 pages each; the window and stride live with the rest
/// of the per-process layout so all four randomized regions stay in one place.
const THREAD_STACK_PAGES: u64 = 16;
const EPERM: i64 = -1;
const EACCES: i64 = -13;
const IA32_FS_BASE: u32 = 0xc000_0100;
const IA32_GS_BASE: u32 = 0xc000_0101;
static SCHEDULER: Once<SpinLock<Scheduler>> = Once::new();
static ENABLED: AtomicBool = AtomicBool::new(false);
static DESKTOP_IDLE: AtomicBool = AtomicBool::new(false);
static IDLE_SAMPLES: AtomicU64 = AtomicU64::new(0);
static BUSY_SAMPLES: AtomicU64 = AtomicU64::new(0);
static SHELL_REQUESTS: SpinLock<Vec<crate::apps::Request>> = SpinLock::new("shell-requests", Vec::new());

/// A resolved installed-application image kept in RAM so a second launch does
/// not reread the package executable from the persistent volume. The bytes
/// were signature-checked and parsed on the launch that filled the entry;
/// install, update and uninstall clear the cache. The stored size is checked
/// against the file before reuse, so a removed or replaced executable is read
/// again instead of running a stale image.
struct CachedInstalledProgram {
    id: String,
    version: String,
    path: String,
    size: u64,
    program: Program,
    /// First-launch materialisation of `program`, built by the boot prewarm.
    /// It is consumed by the first spawn and never reused as a process image;
    /// later launches load normally into their own address space.
    loaded: Option<LoadedImage>,
    /// Initial stack words the preloaded image was built with. A launch whose
    /// arguments or environment differ falls back to the normal loader.
    warm_argv: Vec<Vec<u8>>,
    warm_env: Vec<Vec<u8>>,
}

/// The cache is bounded by bytes as well as entries: an installed executable
/// may be up to 24 MiB, and eight of those would not fit in the 128 MiB boot
/// class. Eight entries is only an upper bound for tiny applications.
const INSTALLED_PROGRAM_CACHE_LIMIT: usize = 8;
const INSTALLED_PROGRAM_CACHE_BYTES: usize = 8 * 1024 * 1024;
static INSTALLED_PROGRAMS: SpinLock<Vec<CachedInstalledProgram>> = SpinLock::new("installed-programs", Vec::new());

fn cached_image_bytes(entry: &CachedInstalledProgram) -> usize {
    entry.program.image.len() + entry.program.interp.as_ref().map_or(0, Vec::len)
}

/// Package contents changed: a cached executable may no longer be the one on
/// disk. Called after every successful install, update and uninstall.
pub fn invalidate_installed_program_cache() {
    INSTALLED_PROGRAMS.lock().clear();
}

/// Loads a Ring 3 data selector and publishes the thread pointer through
/// IA32_FS_BASE. FSGSBASE remains disabled, so user code can read but not
/// replace it.
fn set_user_fs(base: u64) {
    let (_, user_data) = gdt::user_selectors();
    // SAFETY: the GDT contains this Ring 3 data descriptor for the lifetime of
    // the kernel; changing FS is part of the scheduler's context switch.
    // `SegmentSelector::new` takes a descriptor-table index, while the GDT
    // helper returns the encoded selector byte (index << 3 | RPL).
    unsafe { FS::set_reg(SegmentSelector::new(user_data >> 3, PrivilegeLevel::Ring3)) };
    // SAFETY: the privileged MSR is written by the kernel on the boot CPU;
    // interrupts are disabled and every user thread has its own saved base.
    unsafe { Msr::new(IA32_FS_BASE).write(base) };
}

fn clear_user_fs() {
    // SAFETY: loading the null selector into FS is valid in 64-bit mode and
    // prevents a kernel context from inheriting a user-controlled base.
    unsafe { FS::set_reg(SegmentSelector::new(0, PrivilegeLevel::Ring0)) };
    // SAFETY: see `set_user_fs`; kernel contexts have no FS-relative state.
    unsafe { Msr::new(IA32_FS_BASE).write(0) };
}

/// Publishes a user-controlled GS base for Windows TEB/TLS addressing. No
/// kernel code uses GS, so a user GS base is safe to leave installed while the
/// kernel handles a trap; the null selector is restored for kernel tasks and
/// cleared on exec. Windows x64 reaches the TEB through GS:[0], and TLS through
/// GS:[0x58], so this must be a real architectural base, not an emulation.
fn set_user_gs(base: u64) {
    let (_, user_data) = gdt::user_selectors();
    // SAFETY: the GDT contains this Ring 3 data descriptor for the lifetime of
    // the kernel; changing GS is part of the scheduler's context switch.
    unsafe { GS::set_reg(SegmentSelector::new(user_data >> 3, PrivilegeLevel::Ring3)) };
    // SAFETY: this MSR is kernel-only and is written by the kernel with
    // interrupts disabled on the context-switch path.
    unsafe { Msr::new(IA32_GS_BASE).write(base) };
}

fn clear_user_gs() {
    // SAFETY: a null selector is valid in 64-bit mode and prevents a kernel
    // context from inheriting a user-controlled GS base.
    unsafe { GS::set_reg(SegmentSelector::new(0, PrivilegeLevel::Ring0)) };
    // SAFETY: see `set_user_gs`; kernel contexts have no GS-relative state.
    unsafe { Msr::new(IA32_GS_BASE).write(0) };
}

fn option_align_up(value: u64, align: u64) -> Option<u64> {
    let mask = align.checked_sub(1)?;
    value.checked_add(mask).map(|v| v & !mask)
}

/// Maps one thread's private TLS block and returns its mapping and thread
/// pointer. x86-64 variant II places the aligned TLS image immediately below
/// the pointer, which is what `R_X86_64_TPOFF64` addresses expect.
fn setup_tls(space: &mut AddressSpace, template: Option<&TlsTemplate>, slot: usize) -> Result<((u64, u64), u64), &'static str> {
    if slot >= MAX_THREADS_PER_PROCESS {
        return Err("thread slot exhausted");
    }
    let base = space.layout().tls_base(slot);
    let (memory_size, align) = template.map_or((0, 16), |tls| (tls.memory_size, tls.align.max(16)));
    if memory_size > TLS_PAGES * 4096 - 64 {
        return Err("TLS image too large");
    }
    space.map(base, TLS_PAGES, true, false)?;
    if let Some(tls) = template {
        space.copy_out(base, &tls.data).map_err(|_| "load TLS image")?;
    }
    let pointer = base + option_align_up(memory_size.max(1), align).ok_or("TLS alignment overflow")?;
    // The System V TLS ABI keeps the thread pointer itself at `fs:0`, which is
    // what compilers read to take the address of a thread-local variable.
    if pointer + 8 > base + TLS_PAGES * 4096 {
        return Err("TLS image too large");
    }
    space.copy_out(pointer, &pointer.to_le_bytes()).map_err(|_| "write thread pointer")?;
    Ok(((base, TLS_PAGES), pointer))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Runnable,
    /// A traced child stopped for its debugger. It is not schedulable until
    /// TRACE_CONTINUE or TRACE_STEP clears the stop.
    DebugStop,
    Sleeping(u64),
    Waiting(u64),
    GuiWait(u64),
    /// A kernel thread asleep until the uptime deadline or an explicit wake-up.
    KernelSleep(u64),
    /// A process waiting for the filesystem worker to finish this job.
    FsWait(u64),
    /// A thread waiting for another thread's exit status.
    Joining(u64),
    /// A thread blocked on a user futex word. The pair is (address, deadline).
    FutexWait(u64, u64),
    /// A thread blocked in a descriptor operation (empty pipe, full pipe, no
    /// console input). Any change to a pipe or input queue makes it runnable
    /// again and the system call restarts, so it always re-checks the state.
    IoWait,
    /// A thread blocked in a socket operation. The stack wakes it after a
    /// frame or timer changed something, and the call is restarted.
    NetWait,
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
    tid: u64,
    parent: u64,
    name: String,
    /// Ring 3 task (process leader or sibling thread).
    user: bool,
    /// The one task that owns the address space, allocation list and process
    /// metadata. Sibling threads leave those fields empty.
    leader: bool,
    state: State,
    frame: Option<TrapFrame>,
    fx: FxState,
    space: Option<AddressSpace>,
    entered: bool,
    preemptions: u64,
    switches: u64,
    /// Microseconds this task has spent on a CPU, and the uptime at which its
    /// current run started. `cpu_us` excludes the current run.
    cpu_us: u64,
    loaded_us: u64,
    fault_vector: Option<u8>,
    /// Hardware-fault context retained until its signal is delivered. It is
    /// per task, so two threads faulting at different addresses cannot see each
    /// other's values, and CR2 is consumed exactly once.
    fault_addr: u64,
    fault_signal: u32,
    fault_error: u64,
    altstack_sp: u64,
    altstack_size: u64,
    altstack_active: bool,
    gui: String,
    gui_updates: u64,
    freed_frames: usize,
    stdin: [u8; 256],
    stdin_len: usize,
    waited: bool,
    /// Signal that ended the process, if it was not a normal exit. This is kept
    /// separately from the exit status because `exit(134)` and a SIGABRT death
    /// both have the historical status 134; WAIT4 must not guess from the code.
    wait_signal: Option<u32>,
    app_kind: Option<u32>,
    /// Privileges granted by whoever created the process; see `stoat_protocol::caps`.
    caps: u32,
    /// Whether the process ever created a window (its launch did not fail early).
    had_window: bool,
    launch_arg: String,
    /// x86-64 variant-II thread pointer (the address loaded into FS base).
    fs_base: u64,
    /// Windows-compatible GS base (the TEB address); zero for native ELF
    /// threads that do not use GS.
    gs_base: u64,
    /// Thread stack and TLS mappings, released by THREAD_JOIN.
    stack: Option<(u64, u64)>,
    tls: Option<(u64, u64)>,
    thread_slot: u8,
    /// The stack, TLS and thread slot have been given back. Together with
    /// `Terminated` this makes a thread's table entry reusable.
    released: bool,
    /// A join asked for the resources while this task still had a CPU owner.
    /// They must not be unmapped under a thread that may still be executing;
    /// the owning CPU releases them after it clears `runner`.
    release_pending: bool,
    /// Logical CPU currently executing this task, or `None` when it is not
    /// running. A task with an owner is never picked by another CPU, so two
    /// processors can never execute one thread at the same time.
    runner: Option<u8>,
    /// CPU this task may not leave (the kernel's single-threaded desktop).
    pinned_cpu: Option<u8>,
    /// Leader-only thread accounting. Bit zero is the main thread; 64 bits
    /// cover MAX_THREADS_PER_PROCESS exactly.
    thread_slots: u64,
    live_threads: u32,
    tls_template: Option<TlsTemplate>,
    /// Leader-only: descriptor numbers and the working directory shared by all
    /// threads of the process.
    fds: Option<Box<stoat_fd::FdTable>>,
    cwd: String,
    /// Deadline (uptime ms) of the restarted socket call; 0 means none.
    net_deadline: u64,
    /// Dispositions, pending set and blocked mask. Leader-only; sibling threads
    /// read and write their process's state through the leader.
    signals: signal::SignalState,
    /// Present only on a restricted content process (leader-only). The policy
    /// is checked by path lookups, process creation and signalling; there is no
    /// call that removes or widens it.
    sandbox: Option<sandbox::Policy>,
    /// The process-tree slot held by this leader. It is taken when the group
    /// ends, so the limit is released once even if exit/signal paths overlap.
    sandbox_slot: Option<alloc::sync::Arc<sandbox::TreeBudget>>,
    /// The saved trap was rewound to re-execute `int 0x80`; if a signal is
    /// delivered instead, the return path must move past the instruction and
    /// report EINTR.
    restart_syscall: bool,
    /// Present only on the leader of a child started by TRACE_SPAWN. It names
    /// the one process allowed to inspect this address space and owns the
    /// software-breakpoint bytes the kernel put into its text pages.
    trace: Option<debug::Trace>,
}

#[derive(Clone)]
struct TlsTemplate {
    data: Vec<u8>,
    memory_size: u64,
    align: u64,
}

impl Task {
    /// A task with every field at its starting value; callers set what differs.
    fn blank() -> Task {
        Task {
            pid: 0,
            tid: 0,
            parent: 0,
            name: String::new(),
            user: false,
            leader: false,
            state: State::Runnable,
            frame: None,
            fx: FxState::clean(),
            space: None,
            entered: true,
            preemptions: 0,
            switches: 0,
            cpu_us: 0,
            loaded_us: 0,
            fault_vector: None,
            fault_addr: 0,
            fault_signal: 0,
            fault_error: 0,
            altstack_sp: 0,
            altstack_size: 0,
            altstack_active: false,
            gui: String::new(),
            gui_updates: 0,
            freed_frames: 0,
            stdin: [0; 256],
            stdin_len: 0,
            waited: false,
            wait_signal: None,
            app_kind: None,
            caps: 0,
            had_window: false,
            launch_arg: String::new(),
            fs_base: 0,
            gs_base: 0,
            stack: None,
            tls: None,
            thread_slot: 0,
            released: false,
            release_pending: false,
            runner: None,
            pinned_cpu: None,
            thread_slots: 0,
            live_threads: 0,
            tls_template: None,
            fds: None,
            cwd: String::new(),
            net_deadline: 0,
            signals: signal::SignalState::new(),
            sandbox: None,
            sandbox_slot: None,
            restart_syscall: false,
            trace: None,
        }
    }
}

struct Scheduler {
    kernel_root: u64,
    tasks: Vec<Task>,
    /// Running task per logical CPU. Every access is under the scheduler lock.
    current: [usize; crate::arch::smp::MAX_CPUS],
    /// Per-CPU idle task; CPU 0 uses `idle`.
    ap_idle: [usize; crate::arch::smp::MAX_CPUS],
    next_pid: u64,
    next_tid: u64,
    verified: bool,
    waiters: stoat_util::waitqueue::WaitQueue<MAX_TASKS>,
    /// Kernel idle thread: runs only when nothing else can.
    idle: usize,
    /// Kernel thread that executes filesystem system calls.
    worker: usize,
    /// Task to run next if it is runnable (set by wake-ups so they are prompt).
    prefer: Option<usize>,
    next_job: u64,
    /// Open-file descriptions and pipes shared by every process.
    files: stoat_fd::OpenFiles,
    /// Address spaces replaced by `EXECVE` whose CR3 may still be the active
    /// one. They are dropped by the desktop's housekeeping pass, outside the
    /// scheduler lock and after the CPU has moved to another space.
    retired: Vec<AddressSpace>,
    /// Advisory file locks (`FILE_LOCK`).
    locks: filelock::Table,
}

/// What a new process starts with besides its executable image.
pub(crate) struct SpawnOptions {
    pub argv: Vec<Vec<u8>>,
    pub env: Vec<Vec<u8>>,
    pub cwd: String,
    /// Interpreter image loaded on behalf of a `PT_INTERP` executable.
    pub interp: Option<Vec<u8>>,
    /// `(child descriptor, description)`; `None` leaves that descriptor closed.
    pub fds: Vec<(usize, Option<stoat_fd::DescId>)>,
    /// Give descriptors 0-2 that `fds` does not mention their own console files.
    pub console_defaults: bool,
    /// Allow this process's threads on every CPU. Only the SMP acceptance
    /// workload sets this until general application/driver concurrency is
    /// audited; every other user process stays with the desktop on CPU 0.
    pub unpinned: bool,
    /// Start the child stopped for the tracer that called TRACE_SPAWN.
    pub trace: bool,
}

pub(crate) const DEFAULT_CWD: &str = "/home/stoat";

impl SpawnOptions {
    /// The options of a program started without arguments: `argv[0]` is its
    /// path, the environment is empty, and 0-2 are console descriptors.
    pub(crate) fn plain(program: &str) -> Self {
        Self {
            argv: vec![program.as_bytes().to_vec()],
            env: Vec::new(),
            cwd: DEFAULT_CWD.to_string(),
            interp: None,
            fds: Vec::new(),
            console_defaults: true,
            unpinned: false,
            trace: false,
        }
    }
}

/// A freshly loaded executable image, ready to become (or replace) a process.
struct LoadedImage {
    space: AddressSpace,
    entry: u64,
    rsp: u64,
    tls: (u64, u64),
    fs_base: u64,
    tls_template: Option<TlsTemplate>,
}

/// What one executable load cost, in microseconds, split by stage. Application
/// start-up is either the loader (these numbers), the program's own start-up or
/// the desktop compositing its first frame; without the split a slow launch
/// cannot be attributed to any of them.
#[derive(Clone, Copy, Default)]
struct LoadStats {
    samples: u64,
    last_total: u64,
    max_total: u64,
    /// Elf header/segment parsing.
    max_parse: u64,
    /// New address space, including the signal trampoline.
    max_space: u64,
    /// Eager segment mapping: page-table walk, frame allocation, zeroing.
    max_map: u64,
    /// Copying segment contents into the mapped pages.
    max_copy: u64,
    /// Stack mapping and the System V argument block.
    max_stack: u64,
    /// Thread-local storage block.
    max_tls: u64,
    /// Largest image mapped, in frames.
    max_frames: u64,
}

static LOAD_STATS: SpinLock<LoadStats> = SpinLock::new(
    "load-stats",
    LoadStats {
        samples: 0,
        last_total: 0,
        max_total: 0,
        max_parse: 0,
        max_space: 0,
        max_map: 0,
        max_copy: 0,
        max_stack: 0,
        max_tls: 0,
        max_frames: 0,
    },
);

/// Records one load and reports a new worst case. Called once per process
/// creation, so the cost is negligible; the log line is emitted only when the
/// total is worse than any load since boot, which makes it bounded.
fn record_load(stats: LoadStats) {
    let mut recorded = LOAD_STATS.lock();
    recorded.samples += 1;
    recorded.last_total = stats.last_total;
    recorded.max_total = recorded.max_total.max(stats.last_total);
    recorded.max_parse = recorded.max_parse.max(stats.max_parse);
    recorded.max_space = recorded.max_space.max(stats.max_space);
    recorded.max_map = recorded.max_map.max(stats.max_map);
    recorded.max_copy = recorded.max_copy.max(stats.max_copy);
    recorded.max_stack = recorded.max_stack.max(stats.max_stack);
    recorded.max_tls = recorded.max_tls.max(stats.max_tls);
    recorded.max_frames = recorded.max_frames.max(stats.max_frames);
    let worst = recorded.max_total == stats.last_total;
    drop(recorded);
    if worst && stats.last_total >= 2_000 {
        crate::log::info!(
            "loader",
            "load {} us (parse {} space {} map {} copy {} stack {} tls {}) {} frames",
            stats.last_total,
            stats.max_parse,
            stats.max_space,
            stats.max_map,
            stats.max_copy,
            stats.max_stack,
            stats.max_tls,
            stats.max_frames
        );
    }
}

/// Text for `/sys/spawn`: the executable loader's own cost, separate from the
/// program's start-up and from the desktop. A loader figure is not a launch
/// figure.
pub fn loader_report() -> String {
    let s = *LOAD_STATS.lock();
    alloc::format!(
        "samples={}\nlast_total_us={}\nmax_total_us={}\nmax_parse_us={}\nmax_space_us={}\nmax_map_us={}\nmax_copy_us={}\nmax_stack_us={}\nmax_tls_us={}\nmax_frames={}\n",
        s.samples,
        s.last_total,
        s.max_total,
        s.max_parse,
        s.max_space,
        s.max_map,
        s.max_copy,
        s.max_stack,
        s.max_tls,
        s.max_frames
    )
}

/// The text a [`Scheduler::load_image`] failure is reported with; `spawn_error_code`
/// maps it back to the errno a SPAWNV caller sees.
fn loader_text(code: i64) -> &'static str {
    match code {
        -8 => "invalid ELF64 executable",
        -7 => "arguments too large for the stack",
        -14 => "write the initial stack",
        _ => "out of memory",
    }
}

/// Range in which a PIE image's load bias is chosen: below the interpreter
/// window and far above the lowest address the image may use. The bias is
/// 2 MiB aligned, which keeps the 2 MiB pages an eventual large-page mapping
/// would need aligned as well.
const PIE_BIAS_MIN: u64 = 0x0100_0000;
const PIE_BIAS_MAX: u64 = 0x3000_0000;
const PIE_BIAS_ALIGN: u64 = 0x0020_0000;

/// Fallback sequence when the entropy source is not ready. It still gives each
/// load a different bias, but it is predictable; [`crate::random`] is the
/// preferred source.
static PIE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Chooses a load bias for a PIE image of `image_end` bytes. The bias is
/// validated against the image window; arithmetic is checked so a malformed
/// image size cannot wrap the placement.
fn choose_pie_bias(image_end: u64) -> u64 {
    let end = image_end.clamp(1, stoat_elf::USER_IMAGE_END - stoat_elf::USER_IMAGE_START);
    let highest = PIE_BIAS_MAX.saturating_sub(end).max(PIE_BIAS_MIN);
    let slots = ((highest - PIE_BIAS_MIN) / PIE_BIAS_ALIGN).max(1);
    let mut raw = [0u8; 8];
    let value = if crate::random::fill(&mut raw).is_ok() {
        u64::from_le_bytes(raw)
    } else {
        PIE_SEQUENCE.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ time::tsc_now()
    };
    PIE_BIAS_MIN + value % slots * PIE_BIAS_ALIGN
}

/// A program read by the filesystem worker: the executable bytes, the
/// interpreter image when the executable names one, and the argument vector
/// after a shebang substitution.
pub(super) struct Program {
    pub image: Vec<u8>,
    pub interp: Option<Vec<u8>>,
    /// `Some` only when a script was executed: the new `argv[0..]` prefix; the
    /// caller appends its own `argv[1..]`.
    pub argv: Option<Vec<Vec<u8>>>,
}

/// Deepest chain of scripts the kernel will follow (`#!/a` where `/a` is also
/// a script). POSIX leaves the limit implementation-defined; four is enough
/// for a script whose interpreter is itself a script, without allowing an
/// unbounded recursion through the filesystem.
const MAX_SCRIPT_DEPTH: usize = 4;
const ELOOP: i64 = -40;

fn read_program_file(path: &str) -> Result<Vec<u8>, i64> {
    crate::fs::with(|vfs| {
        let meta = vfs.metadata(path).map_err(fs_error)?;
        if meta.kind != stoat_vfs::NodeKind::File {
            return Err(-21); // EISDIR
        }
        if meta.size > 24 * 1024 * 1024 {
            return Err(-8); // ENOEXEC: no runnable image is this large
        }
        vfs.read_file(path).map_err(fs_error)
    })
}

/// Parses `#!interpreter [argument]` from the first line of `image`. The path
/// is bounded and must be absolute with plain components; the rest of the line
/// is at most one argument, as the shebang convention has no quoting.
fn parse_shebang(image: &[u8]) -> Result<(String, Option<String>), i64> {
    if !image.starts_with(b"#!") {
        return Err(-8);
    }
    let end = image.iter().take(256).position(|&b| b == b'\n').ok_or(-8i64)?;
    let line = &image[2..end];
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.len() > 200 {
        return Err(-8);
    }
    let mut at = 0;
    while at < line.len() && (line[at] == b' ' || line[at] == b'\t') {
        at += 1;
    }
    let start = at;
    while at < line.len() && line[at] != b' ' && line[at] != b'\t' {
        at += 1;
    }
    let path = &line[start..at];
    if !stoat_elf::interp_path_is_safe(path) {
        return Err(-8);
    }
    let mut rest = &line[at..];
    while rest.first() == Some(&b' ') || rest.first() == Some(&b'\t') {
        rest = &rest[1..];
    }
    while rest.last() == Some(&b' ') || rest.last() == Some(&b'\t') {
        rest = &rest[..rest.len() - 1];
    }
    if rest.len() > 128 || rest.iter().any(|&b| b < 0x20 || b == 0x7f) {
        return Err(-8);
    }
    let path = core::str::from_utf8(path).map_err(|_| -8i64)?.to_string();
    let argument = if rest.is_empty() { None } else { Some(core::str::from_utf8(rest).map_err(|_| -8i64)?.to_string()) };
    Ok((path, argument))
}

/// Reads `path` and resolves it into a runnable program.
///
/// * A file starting with `#!` is a script: its interpreter is read in turn,
///   and the argument vector becomes `[interp, argument?, script, argv[1..]]`.
/// * An ELF with `PT_INTERP` has the system interpreter image read for it. The
///   path in the ELF was already validated against `SYSTEM_INTERP` by the ELF
///   parser, so an executable can never name an interpreter in a writable
///   directory.
/// * Anything else is `ENOEXEC`.
///
/// Runs in the filesystem worker (or the kernel's own loader, which already
/// reads through the VFS) and never trusts a path or length from userspace.
pub(super) fn resolve_program(path: &str, argv: &[Vec<u8>]) -> Result<Program, i64> {
    let mut prefix: Vec<Vec<u8>> = Vec::new();
    let mut current = path.to_string();
    let mut seen: Vec<String> = Vec::new();
    let mut depth = 0usize;
    loop {
        let image = read_program_file(&current)?;
        if image.starts_with(b"#!") {
            if depth >= MAX_SCRIPT_DEPTH || seen.iter().any(|previous| previous == &current) {
                return Err(ELOOP);
            }
            seen.push(current.clone());
            let (interpreter, argument) = parse_shebang(&image)?;
            // `prefix` already starts with `current` (it is this script's own
            // argv[0]); the interpreter replaces that slot and the script
            // becomes its first argument. Keeping `prefix[1..]` is what makes a
            // two-level chain `#!B` where `#!I` produce `[I, B, A, args]`
            // rather than repeating B.
            let mut next = Vec::with_capacity(prefix.len() + 2);
            next.push(interpreter.clone().into_bytes());
            if let Some(argument) = argument {
                next.push(argument.into_bytes());
            }
            next.push(current.clone().into_bytes());
            next.extend(prefix.iter().skip(1).cloned());
            prefix = next;
            current = interpreter;
            depth += 1;
            continue;
        }
        let elf = stoat_elf::parse(&image).map_err(|error| {
            let magic = image.get(..4).unwrap_or(&image);
            crate::log::info!("loader", "cannot parse {current}: {} bytes, magic {:02x?}, parser error {:?}", image.len(), magic, error);
            -8i64
        })?;
        let interp = match elf.interp {
            Some(_) => Some(read_program_file("/lib/ld-stoatos.so")?),
            None => None,
        };
        let argv = if prefix.is_empty() {
            None
        } else {
            let mut merged = prefix;
            merged.extend(argv.iter().skip(1).cloned());
            Some(merged)
        };
        return Ok(Program { image, interp, argv });
    }
}

impl Scheduler {
    /// Loads `image` into a fresh address space with the System V initial
    /// stack. Shared by process creation and `EXECVE`; nothing is recorded in
    /// the task table, so a failure leaves the caller unchanged.
    ///
    /// `interp` is the already-read interpreter image when the ELF requests
    /// one; the kernel maps both images, applies a static PIE's relative
    /// relocations, and hands the interpreter control through the initial
    /// stack. An interpreter is never read here: the caller resolves the path
    /// policy in the filesystem worker.
    fn load_image(&self, image: &[u8], interp: Option<&[u8]>, argv: &[Vec<u8>], env: &[Vec<u8>]) -> Result<LoadedImage, i64> {
        const ENOEXEC: i64 = -8;
        const E2BIG: i64 = -7;
        const ENOMEM: i64 = -12;
        let started = time::tsc_now();
        let elf = stoat_elf::parse(image).map_err(|_| ENOEXEC)?;
        if elf.interp.is_some() != interp.is_some() {
            return Err(ENOEXEC);
        }
        let bias = match elf.kind {
            stoat_elf::Kind::Executable => 0,
            stoat_elf::Kind::Pie => choose_pie_bias(elf.image_end),
        };
        // The interpreter is a program in its own right: static, at a fixed
        // address, with no interpreter of its own.
        let interpreter = match interp {
            Some(bytes) => Some(stoat_elf::parse_interpreter(bytes).map_err(|_| ENOEXEC)?),
            None => None,
        };
        let parsed = time::tsc_now();
        let mut space = AddressSpace::new(self.kernel_root).map_err(|_| ENOMEM)?;
        let space_at = time::tsc_now();
        let mut cursor = space_at;
        // Segment mapping and the copy that fills it are timed separately: the
        // first is page-table and frame work, the second is memory bandwidth.
        let (mut map_cycles, mut copy_cycles) = (0u64, 0u64);
        for seg in &elf.segments {
            let start = bias.checked_add(seg.vaddr).ok_or(ENOEXEC)? & !4095;
            // The validator bounds this already; keep the loader free of
            // arithmetic that a malformed image could turn into a panic.
            let segment_end = seg.vaddr.checked_add(seg.memory_size).ok_or(ENOEXEC)?;
            let rounded_end = segment_end.checked_add(4095).ok_or(ENOEXEC)?;
            let pages = (rounded_end - (seg.vaddr & !4095)) / 4096;
            let mapped = time::tsc_now();
            if pages != 0 {
                space.map(start, pages, seg.writable(), seg.executable()).map_err(|_| ENOMEM)?;
            }
            let copied = time::tsc_now();
            space.load_segment(bias.checked_add(seg.vaddr).ok_or(ENOEXEC)?, seg.data);
            map_cycles = map_cycles.saturating_add(mapped.saturating_sub(cursor));
            copy_cycles = copy_cycles.saturating_add(copied.saturating_sub(mapped));
            cursor = copied;
        }
        for seg in interpreter.iter().flat_map(|interpreter| interpreter.segments.iter()) {
            let start = seg.vaddr & !4095;
            let pages = (seg.vaddr + seg.memory_size).div_ceil(4096) - start / 4096;
            space.map(start, pages, seg.writable(), seg.executable()).map_err(|_| ENOMEM)?;
            space.load_segment(seg.vaddr, seg.data);
        }
        // A static PIE is relocated by the kernel: every entry is
        // `R_X86_64_RELATIVE`, validated by `stoat_elf::parse`. A dynamic
        // executable's relocations are the interpreter's job.
        if interpreter.is_none() {
            for &(offset, addend) in &elf.relative {
                let at = bias.checked_add(offset).ok_or(ENOEXEC)?;
                // RELA carries the addend in the relocation entry; the word at
                // the destination is not an addend. Wrapping addition keeps a
                // legitimate negative addend working.
                let value = bias.wrapping_add(addend);
                if !space.patch_image(at, &value.to_le_bytes()) {
                    return Err(ENOEXEC);
                }
            }
            // Full RELRO: the relocations are written first, then the range the
            // image nominated becomes read-only for the rest of its life. A
            // dynamic executable is skipped: its interpreter owns binding and
            // must apply its own relocation and RELRO policy.
            if let Some((start, pages)) = elf.relro {
                let at = bias.checked_add(start).ok_or(ENOEXEC)?;
                space.protect_static(at, pages, Prot { read: true, write: false, execute: false }).map_err(|_| ENOEXEC)?;
            }
        }
        // The main stack (64 KiB unless the image asks for another size with
        // PT_GNU_STACK) has unmapped pages above and below it. The arguments
        // and environment sit at its top in the System V layout.
        let stack_bytes = elf.stack_bytes.unwrap_or(stoat_protocol::abi::DEFAULT_STACK_BYTES);
        let stack_top = space.layout().stack_top();
        space.map(stack_top - stack_bytes, stack_bytes / 4096, true, false).map_err(|_| ENOMEM)?;
        let arguments: Vec<&[u8]> = argv.iter().map(Vec::as_slice).collect();
        let environment: Vec<&[u8]> = env.iter().map(Vec::as_slice).collect();
        // AT_PHDR is omitted when no LOAD segment maps the header table (see
        // the ELF parser): an address userspace cannot read is worse than none.
        let mut auxv = Vec::with_capacity(8);
        if elf.phdr != 0 {
            auxv.push((stoat_fd::stack::AT_PHDR, bias.checked_add(elf.phdr).ok_or(ENOEXEC)?));
            auxv.push((stoat_fd::stack::AT_PHENT, 56));
            auxv.push((stoat_fd::stack::AT_PHNUM, u64::from(elf.phnum)));
        }
        // AT_BASE is the interpreter's load bias; the shipped interpreter is
        // linked at its absolute address, so its bias is zero.
        auxv.extend([
            (stoat_fd::stack::AT_BASE, 0),
            (stoat_fd::stack::AT_ENTRY, bias.checked_add(elf.entry).ok_or(ENOEXEC)?),
            (stoat_fd::stack::AT_EXECFN, stoat_fd::stack::EXECFN_AUTO),
        ]);
        if interpreter.is_some() {
            // The executable's own start-up must not load the shared objects a
            // second time: the interpreter already did. `AT_STOAT_LINKER` is a
            // slot the interpreter fills with its finalization routine so the
            // executable can run library destructors at exit.
            auxv.push((stoat_fd::stack::AT_STOAT_PRELINKED, 1));
            auxv.push((stoat_fd::stack::AT_STOAT_LINKER, 0));
        }
        let initial =
            stoat_fd::stack::build_with_auxv(stack_top, &arguments, &environment, (stack_bytes / 2) as usize, &auxv).map_err(|_| E2BIG)?;
        space.copy_out(initial.rsp, &initial.bytes).map_err(|_| -14i64)?;
        let stacked = time::tsc_now();
        let tls_template = elf.tls.map(|tls| TlsTemplate { data: tls.data.to_vec(), memory_size: tls.memory_size, align: tls.align });
        let (tls, fs_base) = setup_tls(&mut space, tls_template.as_ref(), 0).map_err(|_| ENOMEM)?;
        let finished = time::tsc_now();
        // Stage durations are TSC deltas converted once; `tsc_micros_since`
        // measures to the present, which is not what a finished interval needs.
        let per_us = time::tsc_per_us().max(1);
        let us = |from: u64, to: u64| to.saturating_sub(from) / per_us;
        record_load(LoadStats {
            samples: 0,
            last_total: us(started, finished),
            max_total: 0,
            max_parse: us(started, parsed),
            max_space: us(parsed, space_at),
            max_map: map_cycles / per_us,
            max_copy: copy_cycles / per_us,
            max_stack: us(cursor, stacked),
            max_tls: us(stacked, finished),
            max_frames: space.frame_count() as u64,
        });
        let entry = match &interpreter {
            Some(interpreter) => interpreter.entry,
            None => bias.checked_add(elf.entry).ok_or(ENOEXEC)?,
        };
        Ok(LoadedImage { space, entry, rsp: initial.rsp, tls, fs_base, tls_template })
    }

    /// `EXECVE`: replaces the process image in place, keeping its PID, parent,
    /// descriptors (minus close-on-exec), working directory, signal mask and
    /// window. Only a single-threaded leader is accepted: POSIX would terminate
    /// the other threads, and refusing is better than half-doing it.
    fn exec_process(
        &mut self,
        task: usize,
        name: &str,
        image: (&[u8], Option<&[u8]>),
        argv: Vec<Vec<u8>>,
        env: Vec<Vec<u8>>,
        cwd: Option<String>,
    ) -> Result<i64, i64> {
        let (image, interp) = image;
        const EAGAIN: i64 = -11;
        const ENOMEM: i64 = -12;
        const EBADF: i64 = -9;
        let leader = self.leader_index(task).ok_or(-38i64)?;
        if !self.tasks[leader].leader || self.tasks[leader].live_threads != 1 {
            return Err(EAGAIN);
        }
        let loaded = self.load_image(image, interp, &argv, &env)?;
        let old = self.tasks[leader].space.as_ref().ok_or(ENOMEM)?.root();
        // The space the CPU is running in cannot be freed here; hand it to the
        // desktop's housekeeping pass instead.
        let active = Cr3::read().0.start_address().as_u64() == old;
        if active {
            self.retired.try_reserve(1).map_err(|_| ENOMEM)?;
        }
        // Everything that can still fail is decided before the commit point: a
        // descriptor table that cannot be read must leave the caller untouched,
        // not half-exec'd.
        let close_on_exec: Vec<u64> =
            self.tasks[leader].fds.as_deref().ok_or(EBADF)?.iter().filter(|(_, entry)| entry.cloexec).map(|(fd, _)| fd as u64).collect();
        // The commit point: nothing below can fail.
        let previous = self.tasks[leader].space.replace(loaded.space).expect("space checked above");
        if active {
            self.retired.push(previous);
        } else {
            drop(previous);
        }
        let mut closed = false;
        {
            let Scheduler { files, tasks, .. } = self;
            if let Some(table) = tasks[leader].fds.as_deref_mut() {
                for fd in close_on_exec {
                    if stoat_fd::close(files, table, fd).is_ok() {
                        closed = true;
                    }
                }
            }
        }
        if closed {
            self.wake_io();
        }
        self.release_sockets();
        let t = &mut self.tasks[leader];
        t.frame = Some(TrapFrame::user(loaded.entry, loaded.rsp));
        t.fs_base = loaded.fs_base;
        t.gs_base = 0;
        clear_user_gs();
        t.tls = Some(loaded.tls);
        t.tls_template = loaded.tls_template;
        t.name = name.to_string();
        t.fx = FxState::clean();
        t.net_deadline = 0;
        t.restart_syscall = false;
        t.stdin_len = 0;
        // POSIX: caught dispositions revert to the default, ignored ones stay
        // ignored, the blocked mask and the pending set are untouched by exec
        // (the pending set belongs to the old image, so it is cleared).
        for (slot, action) in t.signals.actions.iter_mut().enumerate() {
            if slot != 0 && action.handler != signal::SIG_IGN {
                *action = signal::Action::DEFAULT;
            }
        }
        t.signals.pending = 0;
        if let Some(cwd) = cwd {
            t.cwd = cwd;
        }
        crate::log::info!("process", "exec pid={} image={name} entry={:#x}", t.pid, loaded.entry);
        Ok(0)
    }

    /// Makes every task blocked in a descriptor operation runnable so its
    /// restarted system call can look at the new state. A readiness wait is a
    /// descriptor operation too: an `epoll_wait` can be watching a pipe, a
    /// socket or an event counter, and all three report here.
    fn wake_io(&mut self) {
        let mut first = None;
        for (index, task) in self.tasks.iter_mut().enumerate() {
            if matches!(task.state, State::IoWait | State::NetWait) {
                task.state = State::Runnable;
                first.get_or_insert(index);
            }
        }
        if let Some(index) = first {
            self.prefer = Some(index);
            ksched::request_switch();
        }
    }

    /// Closes every socket whose last descriptor was released. Teardown is
    /// outside the descriptor table so a socket's buffers go back to the stack
    /// exactly once, whether the holder exited, crashed or closed a duplicate.
    fn wake_socket_waiters(&mut self) {
        let mut first = None;
        for (index, task) in self.tasks.iter_mut().enumerate() {
            if matches!(task.state, State::NetWait | State::IoWait) {
                task.state = State::Runnable;
                first.get_or_insert(index);
            }
        }
        if let Some(index) = first {
            self.prefer = Some(index);
            ksched::request_switch();
        }
    }

    fn release_sockets(&mut self) {
        // Closing an endpoint can release descriptors that were in flight in
        // its receive queue; releasing those can close further sockets, so the
        // loop runs until nothing is left. Each pass strictly reduces the set
        // of live descriptions, so it terminates.
        loop {
            let closed = self.files.drain_closed_sockets();
            if closed.is_empty() {
                // A socket whose only references are descriptors queued inside
                // sockets nobody can reach never closes by itself: collect them.
                if self.collect_inflight_cycles() {
                    continue;
                }
                break;
            }
            for id in closed {
                if local::is_local(id) {
                    for desc in local::close(id) {
                        self.files.release(desc);
                    }
                } else {
                    crate::net::close(id);
                }
            }
        }
        for id in self.files.drain_closed_events() {
            event::release_counter(id);
        }
        for id in self.files.drain_closed_epolls() {
            event::release_set(id);
        }
        for id in self.files.drain_closed_timers() {
            event::release_timer(id);
        }
        self.wake_socket_waiters();
        for raw in self.files.drain_closed_shm() {
            if let Some(id) = crate::memory::shm::ShmId::from_raw(raw) {
                crate::memory::shm::release(id);
            }
        }
    }

    /// Finds AF_UNIX endpoints that are alive only because descriptors queued
    /// in each other's receive buffers refer to them (a socket sent through
    /// itself, or two sockets sent to each other) and releases what those
    /// queues hold. Returns true when it released anything, so the caller runs
    /// another pass over the sockets that released.
    ///
    /// An endpoint is reachable if some descriptor table (or an exec/spawn in
    /// flight) holds a reference that is not itself an in-flight copy, or if a
    /// reachable endpoint's queue holds it. Everything else is garbage.
    fn collect_inflight_cycles(&mut self) -> bool {
        let queues = local::inflight();
        if queues.is_empty() {
            return false;
        }
        // In-flight references per description.
        let mut counted: Vec<(stoat_fd::DescId, u32)> = Vec::new();
        if counted.try_reserve(queues.iter().map(|(_, descs)| descs.len()).sum()).is_err() {
            return false;
        }
        for (_, descs) in &queues {
            for &desc in descs {
                match counted.iter_mut().find(|(known, _)| *known == desc) {
                    Some((_, count)) => *count += 1,
                    None => counted.push((desc, 1)),
                }
            }
        }
        let inflight = |desc: stoat_fd::DescId| counted.iter().find(|(known, _)| *known == desc).map_or(0, |(_, count)| *count);
        // Endpoints with a queue, and whether each is externally referenced.
        let mut reachable: Vec<u32> = Vec::new();
        if reachable.try_reserve(queues.len() * 2).is_err() {
            return false;
        }
        for (endpoint, _) in &queues {
            let held = self.files.find_socket(*endpoint).and_then(|desc| self.files.get(desc).map(|d| (desc, d.refs())));
            if let Some((desc, refs)) = held
                && refs > inflight(desc)
            {
                reachable.push(*endpoint);
            }
        }
        // Everything a reachable endpoint's queue holds is reachable too.
        let mut at = 0;
        while at < reachable.len() {
            let endpoint = reachable[at];
            at += 1;
            let Some((_, descs)) = queues.iter().find(|(id, _)| *id == endpoint) else { continue };
            for &desc in descs {
                let Some(stoat_fd::Object::Socket { id }) = self.files.get(desc).map(|d| d.object.clone()) else { continue };
                if local::is_local(id) && !reachable.contains(&id) {
                    if reachable.try_reserve(1).is_err() {
                        return false;
                    }
                    reachable.push(id);
                }
            }
        }
        let mut released = false;
        for (endpoint, _) in &queues {
            if reachable.contains(endpoint) {
                continue;
            }
            for desc in local::drain_rights(*endpoint) {
                self.files.release(desc);
                released = true;
            }
        }
        if released {
            crate::log::info!("process", "released descriptors held only by unreachable socket queues");
        }
        released
    }

    /// Raises a signal in a process for a condition the kernel detected, such
    /// as writing to a pipe whose reader is gone. A terminating disposition
    /// ends the process here; the caller still returns its own error.
    fn raise(&mut self, leader: usize, signal: u32) {
        if let Err(code) = signal::send_to(self, leader, signal) {
            crate::log::warn!("process", "cannot raise signal {signal} for task {leader}: {code}");
        }
    }

    /// Closes one AF_UNIX endpoint and releases any descriptor references it
    /// still held, so a socket closed with unread `SCM_RIGHTS` data leaks
    /// nothing.
    fn release_local(&mut self, id: u32) {
        for desc in local::close(id) {
            self.files.release(desc);
        }
        self.release_sockets();
    }

    fn spawn(
        &mut self,
        name: &str,
        bytes: &[u8],
        interp: Option<&[u8]>,
        parent: u64,
        identity: Option<(u32, u32)>,
        options: SpawnOptions,
    ) -> Result<u64, &'static str> {
        self.spawn_with_loaded(name, bytes, interp, parent, identity, options, None)
    }

    /// [`spawn`](Self::spawn), optionally taking a boot-prewarmed image instead
    /// of copying it into a fresh address space on the launch path. The
    /// prewarmed space is consumed once; a later launch loads normally.
    fn spawn_with_loaded(
        &mut self,
        name: &str,
        bytes: &[u8],
        interp: Option<&[u8]>,
        parent: u64,
        identity: Option<(u32, u32)>,
        options: SpawnOptions,
        preloaded: Option<LoadedImage>,
    ) -> Result<u64, &'static str> {
        let leader_slot = self.tasks.iter().position(|t| {
            t.leader
                && t.pid != 0
                && matches!(t.state, State::Terminated(_))
                && t.space.is_none()
                && t.runner.is_none()
                && (t.waited || t.parent == 0 && self.verified)
        });
        let active = self.tasks.iter().filter(|t| t.leader && t.space.is_some()).count();
        // The entry of a finished thread is as good a place as a finished
        // process's, as long as the process limit itself is respected.
        let slot = leader_slot.or_else(|| if active < MAX_PROCESSES { self.reusable_thread_slot() } else { None });
        if slot.is_none() && (active >= MAX_PROCESSES || self.tasks.len() >= MAX_TASKS) {
            return Err("process table full");
        }
        let image = match preloaded {
            Some(image) => image,
            None => self.load_image(bytes, interp, &options.argv, &options.env).map_err(loader_text)?,
        };
        let space = image.space;
        let (entry, initial_rsp) = (image.entry, image.rsp);
        let (tls, fs_base) = (image.tls, image.fs_base);
        let tls_template = image.tls_template;
        let table = self.build_fd_table(&options)?;
        let traced = options.trace;
        let pid = self.next_pid;
        self.next_pid = self.next_pid.checked_add(1).ok_or("PID exhausted")?;
        // PID and TID are separate namespaces. A leader keeps tid == pid when
        // possible, but must never reuse a TID already issued to a sibling
        // thread (the second platform-demo wave used to collide with its own
        // leader after enough spawns).
        let tid = self.next_tid.max(pid);
        self.next_tid = tid.checked_add(1).ok_or("thread ID exhausted")?;
        let task = Task {
            pid,
            tid,
            parent,
            name: name.to_string(),
            user: true,
            leader: true,
            state: if traced { State::DebugStop } else { State::Runnable },
            frame: Some(TrapFrame::user(entry, initial_rsp)),
            fx: FxState::clean(),
            space: Some(space),
            entered: false,
            preemptions: 0,
            switches: 0,
            cpu_us: 0,
            loaded_us: 0,
            fault_vector: None,
            fault_addr: 0,
            fault_signal: 0,
            fault_error: 0,
            altstack_sp: 0,
            altstack_size: 0,
            altstack_active: false,
            gui: String::new(),
            gui_updates: 0,
            freed_frames: 0,
            stdin: [0; 256],
            stdin_len: 0,
            waited: false,
            wait_signal: None,
            // Only the desktop's own launcher assigns an identity and capabilities;
            // an executable's name or a window request can never confer either.
            app_kind: identity.map(|(kind, _)| kind),
            caps: identity.map_or(0, |(_, caps)| caps),
            had_window: false,
            launch_arg: String::new(),
            fs_base,
            gs_base: 0,
            stack: None,
            tls: Some(tls),
            thread_slot: 0,
            released: false,
            release_pending: false,
            runner: None,
            // The shared-window refcount, compositor flip protocol and input
            // routing are still single-CPU code. Until the SMP corruption
            // investigation is conclusive, every ordinary process (including
            // command-line programs and their forks) stays on CPU 0. The
            // kernel sets `unpinned` only for trusted acceptance images or for
            // children of an already-unpinned acceptance process; a filename
            // chosen by a user cannot change this policy.
            pinned_cpu: if options.unpinned && !traced { None } else { Some(0) },
            thread_slots: 1,
            live_threads: 1,
            tls_template,
            fds: Some(table),
            cwd: options.cwd,
            net_deadline: 0,
            signals: signal::SignalState::new(),
            sandbox: None,
            sandbox_slot: None,
            restart_syscall: false,
            trace: traced.then(|| debug::Trace::new(parent, entry)),
        };
        crate::log::info!(
            "process",
            "spawn pid={pid} parent={parent} {name} entry={:#x} cr3={:#x} tp={:#x} traced={traced}",
            entry,
            task.space.as_ref().unwrap().root(),
            fs_base
        );
        if traced {
            crate::log::info!("trace", "initial stop pid={pid} entry={entry:#x} tracer={parent}");
        }
        if let Some(i) = slot {
            self.tasks[i] = task;
        } else {
            self.tasks.push(task);
        }
        Ok(pid)
    }

    /// Applies a sandbox policy to a freshly created child. The child's address
    /// space receives the frame budget immediately, its capability set is empty
    /// and it has no launcher identity, so nothing but the policy grants it
    /// authority. Called after `spawn` succeeded, before the child can run
    /// (both run under the scheduler lock).
    fn apply_sandbox(&mut self, pid: u64, policy: sandbox::Policy) -> Result<(), &'static str> {
        let index = self.tasks.iter().position(|t| t.leader && t.pid == pid && t.space.is_some()).ok_or("child disappeared")?;
        let slot = policy.tree.try_join().ok_or("sandbox process-tree limit")?;
        let limit = policy.frame_limit;
        let root = policy.root.clone();
        if let Some(space) = self.tasks[index].space.as_mut() {
            space.set_frame_quota(limit);
        }
        self.tasks[index].sandbox = Some(policy);
        self.tasks[index].sandbox_slot = Some(slot.commit());
        self.tasks[index].caps = 0;
        self.tasks[index].app_kind = None;
        self.tasks[index].cwd = root;
        // `parse_spawn_request` fills descriptors 0-2 from the caller even when
        // the spawn map does not mention them. A file or directory the caller
        // had on stdio is authority the map never granted, so it must not cross
        // the sandbox boundary: replace it with a console rather than trusting
        // a descriptor created under the caller's policy.
        {
            use stoat_fd::Object;
            use stoat_protocol::abi::open::{O_RDONLY, O_WRONLY};
            let confined = self.tasks[index].cwd.clone();
            let mut escaped = [false; 3];
            if let Some(table) = self.tasks[index].fds.as_deref() {
                for (fd, flag) in escaped.iter_mut().enumerate() {
                    if let Ok(entry) = table.get(fd as u64)
                        && let Some(description) = self.files.get(entry.desc)
                        && let Object::File { path } | Object::Dir { path } = &description.object
                        && !sandbox::is_within(&confined, path)
                    {
                        *flag = true;
                    }
                }
            }
            for fd in 0..3 {
                if !escaped[fd] {
                    continue;
                }
                let old = self.tasks[index]
                    .fds
                    .as_deref()
                    .ok_or("child has no descriptor table")?
                    .get(fd as u64)
                    .map_err(|_| "child lost stdio")?;
                let object = match fd {
                    0 => Object::ConsoleIn,
                    1 => Object::ConsoleOut { error: false },
                    _ => Object::ConsoleOut { error: true },
                };
                let flags = if fd == 0 { O_RDONLY } else { O_WRONLY };
                let desc = self.files.create(object, flags).map_err(|_| "cannot replace inherited stdio")?;
                self.tasks[index]
                    .fds
                    .as_deref_mut()
                    .ok_or("child has no descriptor table")?
                    .set(fd, stoat_fd::FdEntry { desc, cloexec: false });
                self.files.release(old.desc);
            }
        }
        crate::log::info!("sandbox", "pid={pid} restricted root={} frame_limit={limit}", self.tasks[index].cwd);
        Ok(())
    }

    /// Copies the caller into a new process with COW private pages and shared
    /// open-file descriptions. Only a single-threaded leader is accepted so a
    /// child can never inherit another thread's kernel-stack context.
    fn fork_process(&mut self, parent: usize, frame: &TrapFrame) -> Result<u64, i64> {
        const EAGAIN: i64 = -11;
        const ENOMEM: i64 = -12;
        let parent_pid = self.tasks.get(parent).ok_or(-3i64)?.pid;
        if !self.tasks[parent].leader || self.tasks[parent].live_threads != 1 {
            return Err(EAGAIN);
        }
        let active = self.tasks.iter().filter(|t| t.leader && t.space.is_some()).count();
        if active >= MAX_PROCESSES {
            return Err(EAGAIN);
        }
        // Reserve the child's place in its sandbox tree before allocating its
        // address space or descriptor table. The guard releases the slot on
        // every later error path; only a successfully inserted task commits it.
        let tree_slot = match self.tasks[parent].sandbox.as_ref() {
            Some(policy) => Some(policy.tree.try_join().ok_or(EAGAIN)?),
            None => None,
        };
        let slot = self.tasks.iter().position(|t| {
            t.leader
                && t.pid != 0
                && matches!(t.state, State::Terminated(_))
                && t.space.is_none()
                && t.runner.is_none()
                && (t.waited || t.parent == 0 && self.verified)
        });
        if slot.is_none() && self.tasks.len() >= MAX_TASKS {
            return Err(EAGAIN);
        }
        self.tasks[parent].fx.save();
        let child_space = self.tasks[parent].space.as_mut().ok_or(ENOMEM)?.fork_copy().map_err(|_| ENOMEM)?;
        let child_table = self.clone_fd_table(parent)?;
        // The live trap frame, not the task's saved copy, is the context that
        // returns from this system call. Both processes resume here.
        let mut child_frame = *frame;
        // The return-value register is the only architectural difference: the
        // child resumes from the same instruction with zero in rax.
        child_frame.rax = 0;
        let pid = self.next_pid;
        self.next_pid = self.next_pid.checked_add(1).ok_or(ENOMEM)?;
        let tid = self.next_tid.max(pid);
        self.next_tid = tid.checked_add(1).ok_or(ENOMEM)?;
        let parent_task = &self.tasks[parent];
        let name = format!("{}-fork", parent_task.name);
        let fs_base = parent_task.fs_base;
        let gs_base = parent_task.gs_base;
        let tls_template = parent_task.tls_template.clone();
        let cwd = parent_task.cwd.clone();
        let mut signals = parent_task.signals.clone();
        // Pending signals are process state that is not inherited by a new
        // child; dispositions and the blocked mask are.
        signals.pending = 0;
        let stdin = parent_task.stdin;
        let stdin_len = parent_task.stdin_len;
        let fx = parent_task.fx;
        // A forked child inherits the parent's CPU restriction; forking must
        // not move an ordinary application onto a secondary CPU while shared
        // GUI/driver paths are still single-CPU code. The trusted cross-CPU
        // COW fixture is the one exception: its child is placed on the other
        // processor so the write fault it exercises is genuinely cross-CPU.
        // As with the thread hook, the trusted unpinned property is required,
        // not merely the task name.
        let trusted_cow_child =
            parent_task.name == "smp-mem-test" && parent_task.pinned_cpu.is_none() && crate::arch::smp::online_count() > 1;
        let child_pinned_cpu = if trusted_cow_child {
            Some(((crate::arch::smp::cpu_index() + 1) % crate::arch::smp::online_count() as usize) as u8)
        } else {
            parent_task.pinned_cpu
        };
        if trusted_cow_child {
            crate::log::info!("process", "COW fixture: forked child pinned to CPU {:?}", child_pinned_cpu);
        }
        let task = Task {
            pid,
            tid,
            parent: parent_pid,
            name,
            user: true,
            leader: true,
            state: State::Runnable,
            frame: Some(child_frame),
            fx,
            space: Some(child_space),
            entered: false,
            preemptions: 0,
            switches: 0,
            cpu_us: 0,
            loaded_us: 0,
            fault_vector: None,
            fault_addr: 0,
            fault_signal: 0,
            fault_error: 0,
            altstack_sp: 0,
            altstack_size: 0,
            altstack_active: false,
            gui: String::new(),
            gui_updates: 0,
            freed_frames: 0,
            stdin,
            stdin_len,
            waited: false,
            wait_signal: None,
            // A forked child is not the desktop-launched application identity;
            // it must not inherit a window or elevated launcher capability.
            app_kind: None,
            caps: 0,
            had_window: false,
            launch_arg: String::new(),
            fs_base,
            gs_base,
            stack: None,
            tls: None,
            thread_slot: 0,
            released: false,
            release_pending: false,
            runner: None,
            pinned_cpu: child_pinned_cpu,
            thread_slots: 1,
            live_threads: 1,
            tls_template,
            fds: Some(child_table),
            cwd,
            net_deadline: 0,
            signals,
            // A forked child of a content process is a content process too:
            // forking must not be an escape from the policy.
            sandbox: self.tasks[parent].sandbox.clone(),
            sandbox_slot: tree_slot.map(|slot| slot.commit()),
            restart_syscall: false,
            trace: None,
        };
        let index = match slot {
            Some(index) => {
                self.tasks[index] = task;
                index
            }
            None => {
                self.tasks.push(task);
                self.tasks.len() - 1
            }
        };
        self.prefer = Some(index);
        crate::log::info!("process", "fork pid={pid} parent={parent_pid} cr3={:#x}", self.tasks[index].space.as_ref().unwrap().root());
        Ok(pid)
    }

    /// Copies every descriptor number while retaining each underlying open-file
    /// description. Offsets and flags therefore stay shared, as fork requires.
    fn clone_fd_table(&mut self, parent: usize) -> Result<Box<stoat_fd::FdTable>, i64> {
        let entries: Vec<(usize, stoat_fd::FdEntry)> = self.tasks[parent].fds.as_deref().ok_or(-9i64)?.iter().collect();
        let mut table = Box::new(stoat_fd::FdTable::new());
        for (fd, entry) in entries {
            if !self.files.retain(entry.desc) {
                stoat_fd::close_all(&mut self.files, &mut table);
                return Err(-9);
            }
            table.set(fd, entry);
        }
        Ok(table)
    }

    /// Builds the new process's descriptor table. Every inherited description
    /// is checked before any reference is taken, so a failure leaves no
    /// reference behind.
    fn build_fd_table(&mut self, options: &SpawnOptions) -> Result<Box<stoat_fd::FdTable>, &'static str> {
        use stoat_fd::{FdEntry, Object};
        use stoat_protocol::abi::open::{O_RDONLY, O_WRONLY};
        let mut table = Box::new(stoat_fd::FdTable::new());
        for (fd, desc) in &options.fds {
            if *fd >= stoat_fd::MAX_FDS || options.fds.iter().filter(|(other, _)| other == fd).count() != 1 {
                return Err("invalid descriptor map");
            }
            if desc.is_some_and(|desc| self.files.get(desc).is_none()) {
                return Err("inherited descriptor is closed");
            }
        }
        for (fd, desc) in &options.fds {
            if let Some(desc) = *desc {
                assert!(self.files.retain(desc), "checked above");
                table.set(*fd, FdEntry { desc, cloexec: false });
            }
        }
        if options.console_defaults {
            let consoles = [
                (0usize, Object::ConsoleIn, O_RDONLY),
                (1, Object::ConsoleOut { error: false }, O_WRONLY),
                (2, Object::ConsoleOut { error: true }, O_WRONLY),
            ];
            for (fd, object, flags) in consoles {
                if options.fds.iter().any(|(listed, _)| *listed == fd) {
                    continue;
                }
                match self.files.create(object, flags) {
                    Ok(desc) => {
                        table.set(fd, FdEntry { desc, cloexec: false });
                    }
                    Err(_) => {
                        stoat_fd::close_all(&mut self.files, &mut table);
                        return Err("too many open files");
                    }
                }
            }
        }
        Ok(table)
    }

    /// The task running on this CPU. Callers hold the scheduler lock.
    fn current(&self) -> usize {
        self.current[crate::arch::smp::cpu_index()]
    }

    /// The idle task owned by `cpu`. Idle tasks are never migrated: each has a
    /// kernel stack that is only valid on its own processor.
    fn idle_for(&self, cpu: usize) -> usize {
        if cpu == 0 { self.idle } else { self.ap_idle[cpu.min(crate::arch::smp::MAX_CPUS - 1)] }
    }

    fn is_idle(&self, index: usize) -> bool {
        index == self.idle || self.ap_idle.contains(&index)
    }

    /// Whether `index` may be executed on `cpu` right now. The scheduler lock
    /// serialises the check with the owner transition, so two CPUs cannot both
    /// claim one task.
    fn can_run(&self, cpu: usize, index: usize) -> bool {
        let task = &self.tasks[index];
        if task.state != State::Runnable || self.is_idle(index) {
            return false;
        }
        if task.runner.is_some_and(|owner| owner as usize != cpu) {
            return false;
        }
        !task.pinned_cpu.is_some_and(|pinned| pinned as usize != cpu)
    }

    fn switch(&mut self, frame: &mut TrapFrame, timer: bool) {
        CONTEXT_SWITCHES.fetch_add(1, Ordering::Relaxed);
        let cpu = crate::arch::smp::cpu_index();
        let now = time::uptime_ms();
        // A timer that fires is an event for every readiness wait: advance the
        // timers here and wake the sleepers when at least one expired. Without
        // this, a `poll`/`epoll_wait`/blocking `read` on a timer only woke at its
        // own timeout, which is not what a timer descriptor promises.
        let timers_expired = event::advance_timers(now);
        for i in 0..self.tasks.len() {
            let wake = match self.tasks[i].state {
                State::Sleeping(deadline) | State::GuiWait(deadline) | State::KernelSleep(deadline) => now >= deadline,
                State::FutexWait(_, deadline) if deadline != u64::MAX => now >= deadline,
                // A blocking readiness call (poll, epoll_wait, a socket timeout)
                // must wake when its deadline passes, or a timeout would never
                // be observed while nothing else happens.
                State::NetWait => (self.tasks[i].net_deadline != u64::MAX && now >= self.tasks[i].net_deadline) || timers_expired,
                _ => false,
            };
            if wake {
                if matches!(self.tasks[i].state, State::FutexWait(_, _))
                    && let Some(frame) = self.tasks[i].frame.as_mut()
                {
                    frame.rax = (-110i64) as u64;
                }
                self.tasks[i].state = State::Runnable;
            }
        }
        let old = self.current[cpu];
        // A CPU must switch out the task its own slot names. If another CPU
        // overwrote this slot (or the slot was reused under it), the saved
        // context and the installed CR3 would belong to different tasks.
        if let Some(owner) = self.tasks[old].runner
            && owner as usize != cpu
        {
            crate::log::error!(
                "sched",
                "cpu={cpu} slot task={old} is owned by cpu={owner} frame_user={} task_user={}",
                frame.is_user(),
                self.tasks[old].user
            );
        }
        if self.tasks[old].user != frame.is_user() && !self.tasks[old].user {
            crate::log::error!(
                "sched",
                "cpu={cpu} task={old} is a kernel task but the trap frame came from {} mode",
                if frame.is_user() { "user" } else { "kernel" }
            );
        }
        self.tasks[old].frame = Some(*frame);
        let mut next = self.pick(cpu, old);
        // Pending signals are delivered on the way back to Ring 3. A default
        // action can terminate the chosen process, so the choice is repeated.
        loop {
            if next == old || self.is_idle(next) || !self.tasks[next].user {
                break;
            }
            let mut context = self.tasks[next].frame.expect("runnable context");
            match signal::deliver(self, next, &mut context) {
                signal::Delivery::Delivered => {
                    self.tasks[next].frame = Some(context);
                    break;
                }
                signal::Delivery::Fatal => next = self.pick(cpu, old),
                signal::Delivery::None => {
                    self.tasks[next].frame = Some(context);
                    break;
                }
            }
        }
        IN_IDLE[cpu].store(next == self.idle_for(cpu), Ordering::Relaxed);
        if next == old {
            return;
        }
        let now = time::uptime_us();
        self.tasks[old].cpu_us = self.tasks[old].cpu_us.saturating_add(now.saturating_sub(self.tasks[old].loaded_us));
        self.tasks[next].loaded_us = now;
        self.tasks[old].fx.save();
        if timer && self.tasks[old].user {
            self.tasks[old].preemptions += 1;
        }
        self.current[cpu] = next;
        DESKTOP_ACTIVE[cpu].store(next == 0, Ordering::Relaxed);
        self.tasks[next].runner = Some(cpu as u8);
        self.tasks[next].switches += 1;
        self.load_context(next);
        // Keep `old` owned until this CPU has actually installed the next
        // CR3. If the owner were cleared first, housekeeping could see a
        // terminated group as unreferenced and free its page tables while
        // this CPU was still walking them.
        self.tasks[old].runner = None;
        // A thread join may have arrived while this CPU still owned the exited
        // task's user stack and TLS. Now that the CPU has installed the next
        // address space and no longer executes the task, those mappings can be
        // removed without pulling the stack out from under a running thread.
        if self.tasks[old].release_pending
            && let Some(leader) = self.leader_index(old)
        {
            self.release_thread_resources_now(old, leader);
        }
        *frame = self.tasks[next].frame.expect("runnable context");
        self.tasks[next].fx.restore();
    }

    /// Installs the address space, thread pointer and FPU state of `next` on
    /// this CPU. Shared kernel mappings make every address space valid here.
    fn load_context(&self, next: usize) {
        let root =
            self.leader_index(next).and_then(|leader| self.tasks[leader].space.as_ref()).map_or(self.kernel_root, AddressSpace::root);
        // SAFETY: every space shares the mapped kernel image, heap, interrupt
        // stack and supervisor-only direct map. User half belongs to next task.
        unsafe { Cr3::write(PhysFrame::containing_address(PhysAddr::new(root)), Cr3Flags::empty()) };
        if self.tasks[next].user {
            set_user_fs(self.tasks[next].fs_base);
            set_user_gs(self.tasks[next].gs_base);
        } else {
            clear_user_fs();
            clear_user_gs();
        }
    }

    /// First entry on a secondary processor. The CPU has no interrupted
    /// context, so the chosen task's saved frame is resumed directly.
    fn enter_cpu(&mut self, cpu: usize, frame: &mut TrapFrame) {
        let idle = self.idle_for(cpu);
        self.current[cpu] = idle;
        let next = self.pick(cpu, idle);
        self.current[cpu] = next;
        DESKTOP_ACTIVE[cpu].store(next == 0, Ordering::Relaxed);
        self.tasks[next].runner = Some(cpu as u8);
        self.tasks[next].loaded_us = time::uptime_us();
        self.tasks[next].switches += 1;
        self.load_context(next);
        *frame = self.tasks[next].frame.expect("AP runnable context");
        self.tasks[next].fx.restore();
    }

    /// Chooses the task to run next: a task a wake-up asked for, else the next
    /// runnable one in round-robin order, else this CPU's idle thread.
    fn pick(&mut self, cpu: usize, old: usize) -> usize {
        let idle = self.idle_for(cpu);
        if let Some(preferred) = self.prefer.take()
            && self.can_run(cpu, preferred)
        {
            return preferred;
        }
        let len = self.tasks.len();
        (1..=len).map(|offset| (old + offset) % len).find(|&i| self.can_run(cpu, i)).unwrap_or(idle)
    }

    fn terminate(&mut self, status: i64) {
        let current = self.current();
        self.end_group(current, status);
    }

    /// Ends a process group because a signal's default action was taken.
    fn end_group_signal(&mut self, index: usize, status: i64, signal: u32) {
        self.end_group_with(index, status, Some(signal));
    }

    /// Returns the leader task (the one that owns the address space) for any
    /// task in a Ring 3 process.
    fn leader_index(&self, index: usize) -> Option<usize> {
        let task = self.tasks.get(index)?;
        if !task.user {
            return None;
        }
        if task.leader {
            return Some(index);
        }
        self.tasks.iter().position(|t| t.leader && t.user && t.pid == task.pid && t.space.is_some())
    }

    fn group_alive(&self, pid: u64) -> bool {
        // A task marked Terminated by another CPU can still be executing in
        // this group's address space until its own context switch clears
        // `runner`. Reclaiming the address space at that point frees page
        // tables still installed in that CPU's CR3 and can corrupt an
        // unrelated task after the frames are reused.
        self.tasks.iter().any(|t| t.user && t.pid == pid && (!matches!(t.state, State::Terminated(_)) || t.runner.is_some()))
    }

    /// Ends every thread in a process. The leader keeps its address space in a
    /// terminated placeholder until the desktop reaps it, so a joiner can never
    /// observe a live task whose CR3 has been freed.
    fn end_group(&mut self, index: usize, status: i64) {
        self.end_group_with(index, status, None);
    }

    fn end_group_with(&mut self, index: usize, status: i64, wait_signal: Option<u32>) {
        let pid = self.tasks[index].pid;
        let Some(leader) = self.leader_index(index) else { return };
        if self.tasks[leader].space.is_none() {
            return;
        }
        // Release the tree slot exactly once. Doing it here, before the
        // address space is reaped by housekeeping, prevents a dead child from
        // consuming its parent's fork budget while its pages are being torn
        // down. The slot is owned by the leader, not by each thread.
        if let Some(slot) = self.tasks[leader].sandbox_slot.take() {
            slot.leave();
        }
        // Capture the GUI kind before clearing every group task's authority.
        // `owner_exit_with_status` needs it to remove the exited app's window.
        let kind = self.tasks[leader].app_kind.filter(|_| !self.tasks[leader].had_window);
        self.tasks[leader].state = State::Terminated(status);
        self.tasks[leader].wait_signal = wait_signal;
        crate::log::info!(
            "process",
            "exit pid={} {} status={status} preemptions={} threads={}",
            pid,
            self.tasks[leader].name,
            self.tasks[leader].preemptions,
            self.tasks[leader].live_threads
        );
        for t in self.tasks.iter_mut().filter(|t| t.user && t.pid == pid) {
            t.state = State::Terminated(status);
            t.wait_signal = wait_signal;
            // A sibling can still be in Ring 3 on another CPU until its next
            // scheduling event. It must not retain the authority of a process
            // that has already been declared dead.
            t.caps = 0;
            t.app_kind = None;
        }
        self.tasks[leader].live_threads = 0;
        self.tasks[leader].thread_slots = 0;
        // Do not unmap shared surfaces or drop their object references while a
        // sibling can still be in Ring 3 on another CPU. The leader keeps the
        // space until `housekeeping` has seen every runner clear; dropping the
        // AddressSpace then releases the shared mappings (its Drop calls
        // `release_all_shared`) after the last user of the page tables is gone.
        // Every descriptor closes with the process. A pipe end it held may be
        // the last one, so tasks blocked on that pipe must look again.
        if let Some(mut table) = self.tasks[leader].fds.take()
            && stoat_fd::close_all(&mut self.files, &mut table)
        {
            self.wake_io();
        }
        self.release_sockets();
        crate::gui::owner_exit_with_status(pid, status, kind);
        for i in 0..self.tasks.len() {
            if self.tasks[i].user && self.tasks[i].pid == pid {
                self.waiters.cancel(i as u64);
            }
        }
        // Decide automatic reaping before waking anyone. A wake makes the
        // parent Runnable, so inspecting its state afterwards would make a
        // parent that was blocked in WAIT4 look uninterested and mark the child
        // it was waiting for as already collected: the parent would then
        // re-execute and report ECHILD for a child whose status was discarded.
        // Only a wait aimed at this child keeps it collectable; a parent
        // blocked on a sibling is still reaped automatically.
        let parent = self.tasks[leader].parent;
        let mut autoreap = false;
        if parent != 0
            && let Some(parent_index) = self.tasks.iter().position(|t| t.leader && t.pid == parent && t.space.is_some())
        {
            let ignores = self.tasks[parent_index].signals.actions[signal::SIGCHLD as usize].handler == signal::SIG_IGN;
            let waiting = match self.tasks[parent_index].state {
                State::Waiting(event) => event == pid || event == ANY_CHILD || event == WAIT4_EVENT_BASE + pid,
                _ => false,
            };
            autoreap = ignores && !waiting;
        }
        // A parent blocked in WAIT is the task that has to run next: it is what
        // the exiting child was making progress towards. Without this hint the
        // parent waits for its round-robin turn, which costs several ticks per
        // fork/wait pair.
        let first_waiter = self.tasks.iter().position(|t| t.user && t.state == State::Waiting(pid));
        let tasks = &mut self.tasks;
        self.waiters.wake_all(pid, |waiter| {
            let waiter = &mut tasks[waiter as usize];
            assert_eq!(waiter.state, State::Waiting(pid));
            waiter.frame.as_mut().expect("blocked waiter frame").rax = status as u64;
            waiter.state = State::Runnable;
        });
        // A WAIT4 waiter collects the status itself, so it must re-execute the
        // trap rather than resume with a value in rax. Both the per-child event
        // and the any-child event are woken by this exit.
        let mut first_wait4 = None;
        for event in [WAIT4_EVENT_BASE + pid, ANY_CHILD] {
            self.waiters.wake_all(event, |waiter| {
                let index = waiter as usize;
                let waiter = &mut tasks[index];
                waiter.state = State::Runnable;
                if let Some(frame) = waiter.frame.as_mut() {
                    frame.rip = frame.rip.wrapping_sub(2);
                    frame.rax = stoat_protocol::abi::syscall::WAIT4;
                }
                waiter.restart_syscall = true;
                first_wait4.get_or_insert(index);
            });
        }
        // A debugger blocked in TRACE_WAIT re-executes the call so it can
        // build the stop or exit record from the task state.
        let mut trace_waiter = None;
        self.waiters.wake_all(debug::TRACE_EVENT_BASE + pid, |waiter| {
            if let Some(task) = tasks.get_mut(waiter as usize) {
                task.state = State::Runnable;
                trace_waiter.get_or_insert(waiter as usize);
            }
        });
        let preferred = first_waiter.or(first_wait4).or(trace_waiter);
        if let Some(index) = preferred
            && self.tasks[index].state == State::Runnable
        {
            self.prefer = Some(index);
        }
        for child in &mut self.tasks {
            if child.leader && child.parent == pid {
                child.parent = 0;
            }
        }
        // A traced child has its own status collector: TRACE_WAIT. It must not
        // disappear because the debugger ignored SIGCHLD or is not blocked in
        // WAIT4 at this instant.
        if autoreap && self.tasks[leader].trace.is_none() {
            // POSIX: a child whose parent has SIGCHLD set to SIG_IGN is reaped
            // automatically. Without this every such child stayed a zombie
            // holding a task-table entry for the parent's whole lifetime, so a
            // long-running launcher that ignores SIGCHLD could fill the table
            // and then could not start anything. A child a blocked wait is
            // aimed at keeps the normal path, so no waiter loses its status.
            self.tasks[leader].waited = true;
        }
        if parent != 0 {
            signal::queue_child_exit(self, parent);
        }
        // If the exiting process was a debugger, no traced child may survive it
        // stopped or running. This is the EXITKILL rule: authority over a trace
        // ends with the process that was granted it.
        self.trace_orphans(pid);
    }

    /// Ends one thread. The last thread finalizes the process; a non-leader can
    /// exit while the process's other threads continue using the same CR3.
    fn end_thread(&mut self, index: usize, status: i64) {
        let pid = self.tasks[index].pid;
        let tid = self.tasks[index].tid;
        self.tasks[index].state = State::Terminated(status);
        let Some(leader) = self.leader_index(index) else { return };
        self.tasks[leader].live_threads = self.tasks[leader].live_threads.saturating_sub(1);
        crate::log::info!(
            "process",
            "thread exit tid={tid} pid={pid} {} status={status} live={}",
            self.tasks[index].name,
            self.tasks[leader].live_threads
        );
        // A thread that is already waiting to join this one gets the stack and
        // TLS back now: it will not call THREAD_JOIN again, so nothing else
        // would ever release them and the slot would stay taken for good.
        if self.tasks.iter().any(|t| t.user && t.pid == pid && t.state == State::Joining(tid)) {
            self.release_thread_resources(index, leader);
        }
        let tasks = &mut self.tasks;
        let mut preferred = None;
        for (i, waiter) in tasks.iter_mut().enumerate().filter(|(_, t)| t.user && t.pid == pid) {
            if waiter.state == State::Joining(tid) {
                waiter.frame.as_mut().expect("joining frame").rax = status as u64;
                waiter.state = State::Runnable;
                preferred = Some(i);
            }
        }
        if preferred.is_some() {
            self.prefer = preferred;
        }
        if self.tasks[leader].live_threads == 0 {
            self.end_group(leader, status);
        }
    }

    /// Creates a sibling thread in `leader`'s address space. Stack and TLS are
    /// mapped before the task becomes runnable, so another CPU or a timer
    /// switch can never observe a thread with a partial context.
    fn spawn_thread(&mut self, leader: usize, entry: u64, arg: u64) -> Result<u64, i64> {
        let reuse = self.reusable_thread_slot();
        if reuse.is_none() && self.tasks.len() >= MAX_TASKS {
            return Err(-12);
        }
        let t = &self.tasks[leader];
        if t.live_threads as usize >= MAX_THREADS_PER_PROCESS {
            return Err(-12);
        }
        // A restricted process has a lower thread budget: a content process
        // cannot fill the global task table and starve the rest of the system.
        if t.sandbox.as_ref().is_some_and(|policy| t.live_threads >= policy.thread_limit) {
            return Err(-11);
        }
        let Some(slot) = (1..MAX_THREADS_PER_PROCESS).find(|slot| t.thread_slots & (1 << slot) == 0) else {
            return Err(-12);
        };
        if !t.space.as_ref().is_some_and(|space| space.is_executable(entry)) {
            return Err(-13);
        }
        let stack_end = t.space.as_ref().ok_or(-14i64)?.layout().thread_stack_end(slot);
        let stack_base = stack_end - THREAD_STACK_PAGES * 4096;
        let template = t.tls_template.clone();
        let tid = self.next_tid;
        self.next_tid = self.next_tid.checked_add(1).ok_or(-12i64)?;
        let (tls, fs_base) = {
            let space = self.tasks[leader].space.as_mut().ok_or(-14i64)?;
            space.map(stack_base, THREAD_STACK_PAGES, true, false).map_err(|_| -12i64)?;
            match setup_tls(space, template.as_ref(), slot) {
                Ok(result) => result,
                Err(_) => {
                    let _ = space.unmap_fixed(stack_base, THREAD_STACK_PAGES);
                    return Err(-12);
                }
            }
        };
        self.tasks[leader].thread_slots |= 1 << slot;
        self.tasks[leader].live_threads += 1;
        let pid = self.tasks[leader].pid;
        // The trusted SMP acceptance workload uses its thread argument as a
        // CPU index so its cross-CPU mapping test is deterministic rather than
        // depending on scheduler migration. The task name alone is not
        // authority: an ordinary process can execute the same initramfs path,
        // so the placement also requires the trusted unpinned property that
        // only the kernel's own startup path grants. Every other process and
        // its workers keep the CPU-0 containment pin unchanged.
        let trusted_smp = self.tasks[leader].name == "smp-mem-test" && self.tasks[leader].pinned_cpu.is_none();
        let pinned_cpu = if trusted_smp && crate::arch::smp::online_count() > 1 {
            Some((arg as usize % crate::arch::smp::online_count() as usize) as u8)
        } else {
            self.tasks[leader].pinned_cpu
        };
        let task = Task {
            pid,
            tid,
            parent: self.tasks[leader].parent,
            name: format!("{}-thread-{slot}", self.tasks[leader].name),
            user: true,
            leader: false,
            state: State::Runnable,
            frame: Some(TrapFrame::user_thread(entry, stack_end, arg)),
            fs_base,
            stack: Some((stack_base, THREAD_STACK_PAGES)),
            tls: Some(tls),
            thread_slot: slot as u8,
            entered: false,
            pinned_cpu,
            ..Task::blank()
        };
        match reuse {
            Some(index) => self.tasks[index] = task,
            None => self.tasks.push(task),
        }
        crate::log::info!("process", "thread pid={pid} tid={tid} entry={entry:#x} stack={stack_base:#x} tp={fs_base:#x}");
        Ok(tid)
    }

    /// A table entry nothing can refer to any more: a terminated thread whose
    /// stack and TLS were released by a join, or one whose process has been
    /// reaped. Without reusing these the table (160 entries) would fill up
    /// after that many threads had ever been created.
    fn reusable_thread_slot(&self) -> Option<usize> {
        self.tasks.iter().position(|t| {
            t.user
                && !t.leader
                && matches!(t.state, State::Terminated(_))
                // A released thread may still be executing its exit system call
                // on another CPU. Reusing the slot before that CPU clears its
                // owner would overwrite the frame the switch is about to save.
                && t.runner.is_none()
                && (t.released || !self.tasks.iter().any(|l| l.leader && l.pid == t.pid && l.space.is_some()))
        })
    }

    fn release_thread_resources(&mut self, target: usize, leader: usize) {
        if self.tasks[target].released || self.tasks[target].release_pending {
            return; // repeated joins must not free a slot a newer thread now holds
        }
        if self.tasks[target].runner.is_some() {
            // The task is still owned by a CPU: it may be in Ring 3 on another
            // processor, or still on its exit path here. Unmapping its stack
            // now would fault it on a live mapping. The owner calls
            // `release_thread_resources_now` after clearing `runner`.
            self.tasks[target].release_pending = true;
            return;
        }
        self.release_thread_resources_now(target, leader);
    }

    fn release_thread_resources_now(&mut self, target: usize, leader: usize) {
        self.tasks[target].release_pending = false;
        if self.tasks[target].released {
            return;
        }
        self.tasks[target].released = true;
        let slot = self.tasks[target].thread_slot as usize;
        let stack = self.tasks[target].stack.take();
        let tls = self.tasks[target].tls.take();
        if slot > 0 {
            self.tasks[leader].thread_slots &= !(1 << slot);
        }
        if let Some(space) = self.tasks[leader].space.as_mut() {
            if let Some((base, pages)) = stack {
                let _ = space.unmap_fixed(base, pages);
            }
            if let Some((base, pages)) = tls {
                let _ = space.unmap_fixed(base, pages);
            }
        }
    }
}

pub fn init() {
    use x86_64::registers::model_specific::{Efer, EferFlags, Msr};
    assert!(crate::arch::cpu::info().features.nx && Efer::read().contains(EferFlags::NO_EXECUTE_ENABLE), "userspace requires NX/NXE");
    // SMEP/SMAP are enabled by `arch::cpu::init` when CPUID reports them. Do not
    // silently continue with a weaker supervisor configuration if a feature
    // was detected but the control bit did not stick.
    let cpu = crate::arch::cpu::info();
    let cr4 = crate::arch::cpu::cr4();
    assert!(!cpu.features.smep || cr4 & (1 << 20) != 0, "SMEP detected but CR4.SMEP is clear");
    assert!(!cpu.features.smap || cr4 & (1 << 21) != 0, "SMAP detected but CR4.SMAP is clear");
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
        tid: 0,
        parent: 0,
        name: "Stoat Desktop".to_string(),
        state: State::Runnable,
        frame: None,
        entered: true,
        caps: stoat_protocol::caps::ALL,
        pinned_cpu: Some(0),
        ..Task::blank()
    };
    let mut scheduler = Scheduler {
        kernel_root: Cr3::read().0.start_address().as_u64(),
        tasks: vec![desktop],
        current: [0; crate::arch::smp::MAX_CPUS],
        // No AP idle task exists until the loop below creates it. Zero would
        // name the desktop task, which must never be treated as idle.
        ap_idle: [usize::MAX; crate::arch::smp::MAX_CPUS],
        next_pid: 1,
        next_tid: 1,
        verified: false,
        waiters: stoat_util::waitqueue::WaitQueue::new(),
        idle: 0,
        worker: 0,
        prefer: None,
        next_job: 1,
        files: stoat_fd::OpenFiles::new(),
        retired: Vec::new(),
        locks: filelock::Table::new(),
    };
    ksched::start_threads(&mut scheduler);
    // The BSP is already executing the desktop task (index 0) on the boot
    // stack. APs have no interrupted context yet, so they start on their idle
    // tasks; the BSP must not, or housekeeping would run outside its owner.
    // Each secondary processor gets an idle task on its own AP boot stack. The
    // task is created here, while the table is still private, and is never
    // migrated: it is the context an AP runs when no user work is available.
    for cpu in 1..crate::arch::smp::MAX_CPUS {
        let idle = ksched::start_ap_idle(&mut scheduler, cpu);
        scheduler.ap_idle[cpu] = idle;
        scheduler.current[cpu] = idle;
    }
    // Publish the boot task before scheduling starts: the first paint may run
    // before the first timer-driven context switch.
    DESKTOP_ACTIVE[0].store(true, Ordering::Relaxed);
    assert!(SCHEDULER.set(SpinLock::new("scheduler", scheduler)).is_ok());
    // Spawn before enabling scheduling; no intermediate partial boot is visible.
    for name in ["worker-a", "worker-b", "syscall-test", "fault-test", "stoat-status", "platform-demo"] {
        spawn_path(&format!("/bin/{name}.elf")).expect("loading bundled userspace ELF");
    }
    // A boot image may carry explicitly deployed native applications. The list
    // is part of the trusted initramfs, not writable user data.
    if let Ok(bytes) = crate::fs::with(|vfs| vfs.read_file("/etc/startup-apps")) {
        let list = core::str::from_utf8(&bytes).expect("startup-apps is not UTF-8");
        for name in list.lines().map(str::trim).filter(|name| !name.is_empty()) {
            assert!(name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'), "invalid startup app name");
            spawn_path(&format!("/bin/{name}.elf")).unwrap_or_else(|error| panic!("loading startup app {name}: {error}"));
        }
    }
    ENABLED.store(true, Ordering::Release);
    crate::log::info!(
        "process",
        "scheduler active: 4-tick quantum, {MAX_PROCESSES} process slots, {MAX_THREADS_PER_PROCESS} threads per process, {} CPU(s) online",
        crate::arch::smp::online_count()
    );
    // APs have been parked since early boot. This is the first point at which
    // the task table, kernel heap and userspace loader are all ready.
    crate::arch::smp::release_scheduler();
}

pub fn spawn_path(path: &str) -> Result<u64, &'static str> {
    let mut options = SpawnOptions::plain(path);
    let program = resolve_program(path, &options.argv).map_err(loader_text)?;
    if let Some(argv) = program.argv {
        options.argv = argv;
    }
    let (image, interp) = (program.image, program.interp);
    options.interp = interp.clone();
    // Only exact trusted initramfs paths may start unpinned. `spawn_path` is
    // used by the kernel's startup list, not by a user-controlled filename.
    options.unpinned = matches!(path, "/bin/smp-test.elf" | "/bin/smp-mem-test.elf" | "/bin/smp-exit-test.elf");
    let mut s = SCHEDULER.expect("scheduler").lock();
    let parent = s.tasks[s.current()].pid;
    let name = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".elf").to_string();
    s.spawn(&name, &image, interp.as_deref(), parent, None, options)
}

/// Starts `path` as a child of the calling kernel task with an explicit
/// argument vector, environment and working directory. The Terminal uses this
/// to start the native launcher (`/bin/c-execrun.elf`); that program then uses
/// `fork` + `execve` for every application it launches. A user-controlled name
/// never changes the CPU placement: the child is pinned to CPU 0 like every
/// other ordinary process.
pub fn spawn_argv(path: &str, argv: Vec<Vec<u8>>, env: Vec<Vec<u8>>, cwd: &str) -> Result<u64, &'static str> {
    let mut options = SpawnOptions {
        argv,
        env,
        cwd: cwd.to_string(),
        interp: None,
        fds: Vec::new(),
        console_defaults: true,
        unpinned: false,
        trace: false,
    };
    let program = resolve_program(path, &options.argv).map_err(loader_text)?;
    if let Some(argv) = program.argv {
        options.argv = argv;
    }
    let name = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".elf").to_string();
    let (image, interp) = (program.image, program.interp);
    let mut s = SCHEDULER.expect("scheduler").lock();
    let parent = s.tasks[s.current()].pid;
    s.spawn(&name, &image, interp.as_deref(), parent, None, options)
}

/// Loads an installed package's executable into the launch cache without
/// starting it. Provisioning calls this after installing the desktop package
/// set, so the first user launch already has the image in memory instead of
/// paying a disk read while the desktop is animating.
pub fn prewarm_installed_program(id: &str) {
    if INSTALLED_PROGRAMS.lock().iter().any(|entry| entry.id == id) {
        return;
    }
    let Ok(app) = crate::fs::with(|fs| stoat_pkg::load(fs, id)).ok_or(()) else { return };
    let path = app.exec_path();
    let Ok(meta) = crate::fs::with(|fs| fs.metadata(&path)) else { return };
    if meta.size > stoat_pkg::MAX_FILE_BYTES as u64 {
        return;
    }
    let mut options = SpawnOptions::plain(&path);
    let Ok(program) = resolve_program(&path, &options.argv) else { return };
    if let Some(argv) = program.argv.clone() {
        options.argv = argv;
    }
    // Materialise the first launch's address space here, at provisioning time.
    // The cached bytes alone still make the first user launch copy the image
    // into fresh pages and apply its relocations; doing that now removes the
    // first-touch work from the interactive launch. The space is consumed by
    // the first spawn and is never shared between processes.
    let loaded = SCHEDULER.get().and_then(|scheduler| {
        let s = scheduler.lock();
        s.load_image(&program.image, program.interp.as_deref(), &options.argv, &options.env).ok()
    });
    let entry = CachedInstalledProgram {
        id: id.to_string(),
        version: app.manifest.version.to_string(),
        path,
        size: meta.size,
        program,
        loaded,
        warm_argv: options.argv,
        warm_env: options.env,
    };
    let needed = cached_image_bytes(&entry);
    if needed > INSTALLED_PROGRAM_CACHE_BYTES {
        return;
    }
    let mut cache = INSTALLED_PROGRAMS.lock();
    let mut held: usize = cache.iter().map(cached_image_bytes).sum();
    while !cache.is_empty() && (cache.len() >= INSTALLED_PROGRAM_CACHE_LIMIT || held + needed > INSTALLED_PROGRAM_CACHE_BYTES) {
        held = held.saturating_sub(cached_image_bytes(&cache[0]));
        cache.remove(0);
    }
    cache.push(entry);
}

/// First launch of an installed package from a syscall context. The package
/// manifest and executable are read here instead of waiting for the desktop;
/// the VFS is the same in-memory filesystem the ordinary syscall path reads,
/// and the desktop's fs-first loader releases that lock before taking the
/// scheduler lock this function already holds.
fn spawn_installed_fresh(s: &mut Scheduler, id: &str, launch_arg: Option<&str>) -> Result<u64, String> {
    let app =
        crate::fs::with(|vfs| stoat_pkg::load(vfs, id)).ok_or_else(|| String::from("not installed, or its installation is incomplete"))?;
    let path = app.exec_path();
    let meta = crate::fs::with(|vfs| vfs.metadata(&path)).map_err(|error| format!("cannot read the executable: {error}"))?;
    if meta.size > stoat_pkg::MAX_FILE_BYTES as u64 {
        return Err(String::from("the executable is larger than this system runs"));
    }
    let mut options = SpawnOptions::plain(&path);
    let program = resolve_program(&path, &options.argv).map_err(|error| format!("cannot read the executable: {error}"))?;
    if let Some(argv) = program.argv.clone() {
        options.argv = argv;
    }
    options.interp = program.interp.clone();
    let interp = options.interp.clone();
    let pid = s.spawn(id, &program.image, interp.as_deref(), 0, None, options).map_err(String::from)?;
    let task = s.tasks.iter_mut().find(|task| task.leader && task.pid == pid).ok_or("the spawned task disappeared")?;
    task.launch_arg = launch_arg.unwrap_or_default().to_string();
    let arg = task.launch_arg.clone();
    let version = app.manifest.version.to_string();
    crate::log::info!("process", "launched installed app {id} {version} pid={pid} arg={arg} executable=disk");
    let mut cache = INSTALLED_PROGRAMS.lock();
    if !cache.iter().any(|entry| entry.id == id) {
        let entry = CachedInstalledProgram {
            id: id.to_string(),
            version,
            path,
            size: meta.size,
            program,
            loaded: None,
            warm_argv: Vec::new(),
            warm_env: Vec::new(),
        };
        let needed = cached_image_bytes(&entry);
        if needed <= INSTALLED_PROGRAM_CACHE_BYTES {
            let mut held: usize = cache.iter().map(cached_image_bytes).sum();
            while !cache.is_empty() && (cache.len() >= INSTALLED_PROGRAM_CACHE_LIMIT || held + needed > INSTALLED_PROGRAM_CACHE_BYTES) {
                held = held.saturating_sub(cached_image_bytes(&cache[0]));
                cache.remove(0);
            }
            cache.push(entry);
        }
    }
    Ok(pid)
}

/// Spawns an installed package whose executable image is already in the
/// bounded launch cache. A cache miss loads and spawns it directly, so no
/// launch waits for a compositor frame. The metadata check keeps a userspace
/// uninstall or upgrade from resurrecting a stale cached image.
fn spawn_installed_cached(s: &mut Scheduler, id: &str, launch_arg: Option<&str>) -> Option<Result<u64, String>> {
    let entry = {
        let mut cache = INSTALLED_PROGRAMS.lock();
        cache.iter().position(|entry| entry.id == id).map(|index| cache.remove(index))
    };
    let Some(entry) = entry else {
        return Some(spawn_installed_fresh(s, id, launch_arg));
    };
    // The desktop's package operations invalidate this cache, but a userspace
    // installer shares the same command code and cannot reach kernel state.
    // Its unlink/upgrade is visible as a missing or resized executable, so a
    // cached hit is only usable while the file still matches. This metadata
    // read is the same fs-under-scheduler order ordinary file syscalls use;
    // the desktop's fs-first loader releases that lock before taking this one.
    if !crate::fs::with(|vfs| vfs.metadata(&entry.path).is_ok_and(|meta| meta.size == entry.size)) {
        return None;
    }
    let CachedInstalledProgram { id: owned_id, version, path, size, program, loaded, warm_argv, warm_env } = entry;
    let mut options = SpawnOptions::plain(&path);
    if let Some(argv) = program.argv.clone() {
        options.argv = argv;
    }
    options.interp = program.interp.clone();
    let interp = options.interp.clone();
    let preloaded = loaded.filter(|_| warm_argv == options.argv && warm_env == options.env);
    let preloaded_used = preloaded.is_some();
    let spawned = s.spawn_with_loaded(&owned_id, &program.image, interp.as_deref(), 0, None, options, preloaded);
    let result = match spawned {
        Ok(pid) => {
            let task = s.tasks.iter_mut().find(|task| task.leader && task.pid == pid);
            match task {
                Some(task) => {
                    task.launch_arg = launch_arg.unwrap_or_default().to_string();
                    let arg = task.launch_arg.clone();
                    crate::log::info!(
                        "process",
                        "launched installed app {owned_id} {version} pid={pid} arg={arg} executable={}",
                        if preloaded_used { "preloaded" } else { "cached" }
                    );
                    Ok(pid)
                }
                None => Err(String::from("the spawned task disappeared")),
            }
        }
        Err(error) => Err(String::from(error)),
    };
    INSTALLED_PROGRAMS.lock().push(CachedInstalledProgram {
        id: owned_id,
        version,
        path,
        size,
        program,
        loaded: None,
        warm_argv: Vec::new(),
        warm_env: Vec::new(),
    });
    Some(result)
}

/// The package-backed half of [`spawn_app`], usable under the syscall's
/// scheduler lock when the launch cache already holds the executable. `None`
/// means the request must take the filesystem-backed desktop path.
fn spawn_app_cached(s: &mut Scheduler, kind: crate::apps::AppKind, arg: Option<&str>) -> Option<Result<u64, String>> {
    let package = kind.package_id()?;
    let launch_arg = match kind {
        crate::apps::AppKind::Sheet => Some(format!("sheet:{}", arg.unwrap_or(""))),
        crate::apps::AppKind::PdfViewer => Some(format!("pdf:{}", arg.unwrap_or(""))),
        _ => arg.map(str::to_string),
    };
    let result = spawn_installed_cached(s, package, launch_arg.as_deref())?;
    Some(result.map(|pid| {
        crate::log::info!("gui", "launched {} as isolated pid={pid} (installed package {package})", kind.executable());
        pid
    }))
}

/// Starts an installed third-party application by id. The executable is read
/// from its installation directory on the persistent volume, checked again by
/// the loader, and runs with no capabilities, like any other spawned program.
pub fn spawn_installed(id: &str, launch_arg: Option<&str>) -> Result<u64, String> {
    // A cached image is reused only while the executable on disk still has the
    // same size. This one metadata lookup replaces rereading the manifest and
    // the whole executable on every launch; package operations clear the
    // cache so an update can never run the previous version.
    let cached = {
        let mut cache = INSTALLED_PROGRAMS.lock();
        cache.iter().position(|entry| entry.id == id).map(|index| cache.remove(index))
    };
    // Check the disk size without holding the cache lock: package operations
    // take the filesystem lock first and then invalidate this cache.
    let cached = cached.filter(|entry| crate::fs::with(|vfs| vfs.metadata(&entry.path)).is_ok_and(|meta| meta.size == entry.size));
    let cached_hit = cached.is_some();
    let (program, version, path, size, loaded, warm_argv, warm_env) = match cached {
        Some(entry) => (entry.program, entry.version, entry.path, entry.size, entry.loaded, entry.warm_argv, entry.warm_env),
        None => {
            let app = crate::fs::with(|vfs| stoat_pkg::load(vfs, id))
                .ok_or_else(|| String::from("not installed, or its installation is incomplete"))?;
            let path = app.exec_path();
            let meta = crate::fs::with(|vfs| vfs.metadata(&path)).map_err(|error| format!("cannot read the executable: {error}"))?;
            if meta.size > stoat_pkg::MAX_FILE_BYTES as u64 {
                return Err(String::from("the executable is larger than this system runs"));
            }
            let mut options = SpawnOptions::plain(&path);
            let program = resolve_program(&path, &options.argv).map_err(|error| format!("cannot read the executable: {error}"))?;
            if let Some(argv) = program.argv.clone() {
                options.argv = argv;
            }
            (program, app.manifest.version.to_string(), path, meta.size, None, Vec::new(), Vec::new())
        }
    };
    let mut options = SpawnOptions::plain(&path);
    if let Some(argv) = program.argv.clone() {
        options.argv = argv;
    }
    options.interp = program.interp.clone();
    let interp = options.interp.clone();
    let preloaded = loaded.filter(|_| warm_argv == options.argv && warm_env == options.env);
    let preloaded_used = preloaded.is_some();
    let mut s = SCHEDULER.expect("scheduler").lock();
    let pid = s.spawn_with_loaded(id, &program.image, interp.as_deref(), 0, None, options, preloaded).map_err(String::from)?;
    // The launcher hands an installed application the same argument a `/bin`
    // copy receives (`open help shortcuts` opens that topic either way).
    let task = s.tasks.iter_mut().find(|task| task.leader && task.pid == pid).ok_or("the spawned task disappeared")?;
    task.launch_arg = launch_arg.unwrap_or_default().to_string();
    let arg = task.launch_arg.clone();
    drop(s);
    crate::log::info!(
        "process",
        "launched installed app {id} {version} pid={pid} arg={arg} executable={}",
        if preloaded_used {
            "preloaded"
        } else if cached_hit {
            "cached"
        } else {
            "disk"
        }
    );
    let mut cache = INSTALLED_PROGRAMS.lock();
    if !cache.iter().any(|entry| entry.id == id) {
        let entry = CachedInstalledProgram {
            id: id.to_string(),
            version,
            path,
            size,
            program,
            loaded: None,
            warm_argv: Vec::new(),
            warm_env: Vec::new(),
        };
        let needed = cached_image_bytes(&entry);
        if needed <= INSTALLED_PROGRAM_CACHE_BYTES {
            let mut held: usize = cache.iter().map(cached_image_bytes).sum();
            while !cache.is_empty() && (cache.len() >= INSTALLED_PROGRAM_CACHE_LIMIT || held + needed > INSTALLED_PROGRAM_CACHE_BYTES) {
                held = held.saturating_sub(cached_image_bytes(&cache[0]));
                cache.remove(0);
            }
            cache.push(entry);
        }
    }
    Ok(pid)
}

/// Starts a launcher/desktop application. The boot image's `/bin` copy is
/// always preferred; an application the image omits is resolved through its
/// signed package (`AppKind::package_id`) in persistent storage instead.
pub fn spawn_app(kind: crate::apps::AppKind, arg: Option<&str>) -> Result<u64, &'static str> {
    let name = kind.executable();
    let path = format!("/bin/{name}.elf");
    let launch_arg = match kind {
        crate::apps::AppKind::Sheet => Some(format!("sheet:{}", arg.unwrap_or(""))),
        crate::apps::AppKind::PdfViewer => Some(format!("pdf:{}", arg.unwrap_or(""))),
        _ => arg.map(str::to_string),
    };
    let mut options = SpawnOptions::plain(&path);
    let program = match resolve_program(&path, &options.argv) {
        Ok(program) => program,
        Err(_) => {
            // The boot image may deliberately omit an optional application and
            // publish it as a signed package instead. Resolving it through the
            // ordinary installed-application registry keeps one launcher entry,
            // one desktop icon and one set of file associations for both
            // sources; the package executable declares the same Ring 3 window
            // kind and runs with no capabilities, like every installed program.
            let Some(package) = kind.package_id() else { return Err("application executable missing") };
            let pid = spawn_installed(package, launch_arg.as_deref()).map_err(|_| kind.not_installed_message())?;
            crate::log::info!("gui", "launched {name} as isolated pid={pid} (installed package {package})");
            return Ok(pid);
        }
    };
    if let Some(argv) = program.argv {
        options.argv = argv;
    }
    options.interp = program.interp;
    let interp = options.interp.clone();
    let mut s = SCHEDULER.expect("scheduler").lock();
    let kind_id = kind as u32;
    let pid = s.spawn(name, &program.image, interp.as_deref(), 0, Some((kind_id, stoat_protocol::caps::for_app(kind_id))), options)?;
    let task = s.tasks.iter_mut().find(|t| t.leader && t.pid == pid).unwrap();
    task.launch_arg = launch_arg.unwrap_or_default();
    crate::log::info!("gui", "launched {name} as isolated pid={pid} arg={}", task.launch_arg);
    Ok(pid)
}

pub fn is_alive(pid: u64) -> bool {
    SCHEDULER.get().is_some_and(|s| s.lock().tasks.iter().any(|t| t.user && t.pid == pid && !matches!(t.state, State::Terminated(_))))
}

pub fn wake_gui(pid: u64) {
    if let Some(scheduler) = SCHEDULER.get() {
        let mut s = scheduler.lock();
        if let Some(index) = s.tasks.iter().position(|t| t.user && t.pid == pid && matches!(t.state, State::GuiWait(_))) {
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
        if let Some(space) = s.tasks.iter_mut().find(|t| t.leader && t.pid == pid).and_then(|t| t.space.as_mut()) {
            space.unmap_shared(run);
        }
    }
}

pub fn take_shell_requests() -> Vec<crate::apps::Request> {
    core::mem::take(&mut *SHELL_REQUESTS.lock())
}

fn shell_request(s: &mut Scheduler, request: crate::apps::Request) -> Result<i64, i64> {
    let mut requests = SHELL_REQUESTS.lock();
    if requests.len() >= 32 {
        return Err(-11);
    }
    requests.push(request);
    drop(requests);
    // A launch request is user-visible work: wake the desktop now instead of
    // letting it wait for the next timer tick. The desktop is scheduler task 0
    // and sleeps in `wait_for_interrupt`; making it runnable resumes that
    // wait, and `prefer` makes the next trap return switch to it.
    if let Some(desktop) = s.tasks.get_mut(0)
        && matches!(desktop.state, State::KernelSleep(_))
    {
        desktop.state = State::Runnable;
    }
    s.prefer = Some(0);
    ksched::request_switch();
    Ok(0)
}

/// A foreground program started by the Terminal. The kernel-hosted legacy
/// desktop has no per-process descriptors to hand a child, so no value of this type exists
/// there: [`start_job`] always fails.
pub struct Job {
    _never: core::convert::Infallible,
}

pub struct JobEnd {
    pub statuses: Vec<i64>,
}

pub fn start_job(_stages: &[stoat_util::exec::Stage], _cwd: &str, _stdin_path: Option<&str>, _env: &[String]) -> Result<Job, String> {
    Err(String::from("external programs need the isolated desktop (not available in --legacy mode)"))
}

impl Job {
    pub fn read(&mut self, _out: &mut Vec<u8>, _limit: usize) -> bool {
        match self._never {}
    }
    pub fn send(&mut self, _bytes: &[u8]) {
        match self._never {}
    }
    pub fn accepts_input(&self) -> bool {
        match self._never {}
    }
    pub fn close_input(&mut self) {
        match self._never {}
    }
    pub fn elapsed_ms(&self) -> u64 {
        match self._never {}
    }
    pub fn kill(&mut self) {
        match self._never {}
    }
    pub fn finish(self) -> JobEnd {
        match self._never {}
    }
}

pub fn kill(pid: u64) -> Result<(), &'static str> {
    if pid == 0 {
        return Err("cannot terminate desktop");
    }
    let mut s = SCHEDULER.expect("scheduler").lock();
    let index = s.tasks.iter().position(|t| t.leader && t.pid == pid).ok_or("process not found")?;
    if s.tasks[index].space.is_none() {
        return Err("cannot terminate a kernel thread");
    }
    if matches!(s.tasks[index].state, State::Terminated(_)) {
        return Err("process already terminated");
    }
    s.end_group_signal(index, 137, signal::SIGKILL);
    Ok(())
}

pub fn send_input(pid: u64, bytes: &[u8]) -> Result<(), &'static str> {
    let mut s = SCHEDULER.expect("scheduler").lock();
    let t = s
        .tasks
        .iter_mut()
        .find(|t| t.leader && t.pid == pid && pid != 0 && !matches!(t.state, State::Terminated(_)))
        .ok_or("process not found")?;
    if bytes.len() > t.stdin.len() - t.stdin_len {
        return Err("stdin queue full");
    }
    t.stdin[t.stdin_len..t.stdin_len + bytes.len()].copy_from_slice(bytes);
    t.stdin_len += bytes.len();
    s.wake_io();
    Ok(())
}

/// Wakes socket waiters after network progress. A waiter whose timeout has
/// expired is woken even without progress, so a blocking call can report
/// `ETIMEDOUT`.
pub fn wake_net(changed: bool) {
    let Some(scheduler) = SCHEDULER.get() else { return };
    let now = time::uptime_ms();
    let mut s = scheduler.lock();
    let mut first = None;
    for (index, task) in s.tasks.iter_mut().enumerate() {
        if task.state != State::NetWait {
            continue;
        }
        let expired = task.net_deadline != 0 && task.net_deadline != u64::MAX && now >= task.net_deadline;
        if changed || expired {
            task.state = State::Runnable;
            first.get_or_insert(index);
        }
    }
    if let Some(index) = first {
        s.prefer = Some(index);
        ksched::request_switch();
    }
}

pub fn on_timer(frame: &mut TrapFrame) {
    if ENABLED.load(Ordering::Acquire) {
        // The sound engine has no interrupt of its own here: the tick is where
        // played chunks are refilled from the mixer, and the work per tick is
        // one index read plus (every ~21 ms) a 4 KiB copy.
        crate::drivers::ac97::service();
        // Frames freed by mapping changes are held until every online CPU has
        // dropped the matching translation. The timer runs outside all
        // address-space locks, so the bounded IPI wait is legal here.
        crate::memory::frames::reclaim_deferred();
        if IN_IDLE[0].load(Ordering::Relaxed) || (!frame.is_user() && DESKTOP_IDLE.load(Ordering::Relaxed)) {
            IDLE_SAMPLES.fetch_add(1, Ordering::Relaxed);
        } else {
            BUSY_SAMPLES.fetch_add(1, Ordering::Relaxed);
        }
        ksched::wake_expired_sleepers();
        if time::ticks().is_multiple_of(4) {
            SCHEDULER.expect("scheduler").lock().switch(frame, true);
            // The only calibrated clock is the BSP's. Give every online AP a
            // scheduling event on the same boundary; each AP accounts it as a
            // local tick and makes the same bounded preemption decision.
            crate::arch::smp::broadcast_resched();
        }
    }
}

/// First scheduler entry on a secondary processor. Called by `arch::smp` after
/// the AP has its GDT, TSS, IDT and local APIC and the BSP has published the
/// scheduler. Returns only through `iretq` into the chosen task.
pub fn ap_main(cpu: usize) -> ! {
    // The AP has no interrupted context yet: between choosing a task and
    // `iretq` there is no saved frame on this CPU to switch out of. A
    // reschedule IPI in that window would otherwise overwrite the chosen
    // task's context with the AP's boot context. The frame itself restores
    // IF, so the task still starts with interrupts enabled.
    crate::arch::disable_interrupts();
    let mut frame;
    {
        let mut s = SCHEDULER.expect("scheduler").lock();
        frame = s.tasks[s.idle_for(cpu)].frame.expect("AP idle context");
        s.enter_cpu(cpu, &mut frame);
    }
    // SAFETY: `enter_cpu` installed the chosen task's CR3, FS base and FPU
    // state, and the frame is that task's saved context on its own stack.
    unsafe { crate::arch::idt::resume(&frame) }
}

/// Whether a freed frame must wait for a cross-CPU TLB barrier. True only once
/// the scheduler is live and at least one AP is online; boot and single-CPU
/// operation keep the immediate free path.
pub fn smp_reclaim_deferred() -> bool {
    ENABLED.load(Ordering::Acquire) && crate::arch::smp::online_count() > 1
}

/// Diagnostic: the PID currently executing on `cpu`, if the scheduler lock is
/// available. `/sys/cpu` must never stall or deadlock just to name a process.
pub fn task_running_on(cpu: usize) -> Option<u64> {
    let s = SCHEDULER.get()?.try_lock()?;
    let index = *s.current.get(cpu)?;
    s.tasks.get(index).map(|task| task.pid)
}

pub fn desktop_idle(idle: bool) {
    DESKTOP_IDLE.store(idle, Ordering::Relaxed);
}

/// PIT samples classify the interrupted context, not host CPU utilisation.
pub fn scheduling_samples() -> String {
    format!("Idle PIT samples: {}\nActive PIT samples: {}\n", IDLE_SAMPLES.load(Ordering::Relaxed), BUSY_SAMPLES.load(Ordering::Relaxed))
}

pub fn fault(frame: &mut TrapFrame) {
    // Capture CR2 before any lock or allocation: it describes this trap and a
    // later kernel fault or interrupt must not be able to replace it.
    let cr2 = x86_64::registers::control::Cr2::read_raw();
    if !ENABLED.load(Ordering::Acquire) {
        crate::fatal::cpu_exception(frame);
    }
    let mut s = SCHEDULER.expect("scheduler").lock();
    let i = s.current();
    assert!(i != 0 && frame.is_user(), "userspace fault without current process");
    s.tasks[i].fault_vector = Some(frame.vector());
    // Retain the fault address and error while the signal is pending. CR2 is
    // only valid for a page fault; other hardware exceptions report the
    // interrupted instruction, never a stale or supervisor address.
    if let Some(signum) = signal::hardware_signal(frame.vector()) {
        s.tasks[i].fault_signal = signum;
        s.tasks[i].fault_addr = if frame.vector() == 14 { cr2 } else { frame.rip };
        s.tasks[i].fault_error = frame.error_code;
    }
    // A page fault inside a live VMA is a lazy commitment, not a crash. Every
    // other case (guard page, NX, write to read-only, unmapped address) keeps
    // the process-isolated fatal path below.
    let resolved = if frame.vector() == 14 {
        s.leader_index(i).and_then(|leader| s.tasks[leader].space.as_mut().map(|space| space.fault_in(cr2, frame.error_code)))
    } else {
        None
    };
    match resolved {
        Some(FaultOutcome::Resolved) => return,
        Some(FaultOutcome::OutOfMemory) => {
            crate::log::warn!("process", "page fault cannot be backed: pid={} {} cr2={:#x}", s.tasks[i].pid, s.tasks[i].name, cr2);
            s.end_group_signal(i, 137, signal::SIGKILL);
            s.switch(frame, false);
            return;
        }
        _ => {}
    }
    // A traced child does not take the signal path: its debugger sees the real
    // vector, RIP and fault address first. Lazy commitment above already
    // returned, so a normal demand page never becomes a debug event.
    match s.trace_fault(i, frame, cr2) {
        Some(true) => {
            s.switch(frame, false);
            return;
        }
        Some(false) => return,
        None => {}
    }
    // A handler installed for the hardware exception gets a chance to repair
    // the fault; without one the ABI 1.x status (128 + CPU vector) is kept.
    if let Some(signum) = signal::hardware_signal(frame.vector()) {
        let caught = s.leader_index(i).is_some_and(|leader| s.tasks[leader].signals.actions[signum as usize].handler > 1);
        if caught {
            let leader = s.leader_index(i).expect("leader checked above");
            s.tasks[leader].signals.pending |= 1u64 << signum;
            match signal::deliver(&mut s, i, frame) {
                signal::Delivery::Delivered => return,
                signal::Delivery::Fatal => {
                    s.switch(frame, false);
                    return;
                }
                signal::Delivery::None => {}
            }
        }
    }
    crate::log::warn!(
        "process",
        "fault contained: pid={} {} vector={} rip={:#x} error={:#x} cr2={:#x} rax={:#x} rsp={:#x} fsbase={:#x}",
        s.tasks[i].pid,
        s.tasks[i].name,
        frame.vector(),
        frame.rip,
        frame.error_code,
        cr2,
        frame.rax,
        frame.rsp,
        // SAFETY: Ring 0 may read the FS-base MSR on the boot CPU; the value is
        // diagnostic only and no user pointer is dereferenced.
        unsafe { Msr::new(IA32_FS_BASE).read() }
    );
    let wait_signal = signal::hardware_signal(frame.vector()).unwrap_or(signal::SIGSEGV);
    s.end_group_signal(i, 128 + i64::from(frame.vector()), wait_signal);
    s.switch(frame, false);
}

fn user_bytes(s: &Scheduler, addr: u64, len: u64) -> Result<Vec<u8>, i64> {
    if len > MAX_IO as u64 {
        return Err(-22);
    }
    let leader = s.leader_index(s.current()).ok_or(-14i64)?;
    let space = s.tasks[leader].space.as_ref().ok_or(-14i64)?;
    if !space.validate(addr, len as usize, false) {
        return Err(-14);
    }
    // A hostile caller can make the kernel heap run dry; that is a refusal
    // (ENOMEM), not a kernel panic.
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len as usize).map_err(|_| -12i64)?;
    bytes.resize(len as usize, 0);
    space.copy_in(addr, &mut bytes).map_err(|_| -14i64)?;
    Ok(bytes)
}

/// A package id accepted by the public StoatPKG naming rules. Ids are not
/// paths, so this does not normalize or follow anything; `spawn_installed`
/// still loads only a complete signed installation from the registry.
fn user_package_id(s: &Scheduler, ptr: u64, len: u64) -> Result<String, i64> {
    if len == 0 || len > 64 {
        return Err(-22);
    }
    let bytes = user_bytes(s, ptr, len)?;
    let text = core::str::from_utf8(&bytes).map_err(|_| -22i64)?;
    if !stoat_pkg::valid_id(text) {
        return Err(-22);
    }
    Ok(String::from(text))
}

/// Browser addresses keep their scheme. Files uses `archive:` with a payload
/// that still needs filesystem path normalization and the usual read policy.
fn user_launch_arg(s: &Scheduler, kind: crate::apps::AppKind, ptr: u64, len: u64) -> Result<String, i64> {
    if len == 0 || len > 768 {
        return Err(-22);
    }
    let bytes = user_bytes(s, ptr, len)?;
    let text = core::str::from_utf8(&bytes).map_err(|_| -22i64)?;
    if kind == crate::apps::AppKind::Browser && ["http://", "https://", "about:"].iter().any(|scheme| text.starts_with(scheme)) {
        if current_sandbox(s).is_some() {
            return Err(EACCES);
        }
        if text.bytes().any(|byte| byte.is_ascii_control()) {
            return Err(-22);
        }
        return Ok(String::from(text));
    }
    let Some(raw_path) = text.strip_prefix("archive:") else {
        return user_path(s, ptr, len);
    };
    let cwd = s.leader_index(s.current()).map_or(DEFAULT_CWD, |leader| s.tasks[leader].cwd.as_str());
    let path = stoat_vfs::path::normalize(cwd, raw_path).map_err(|_| -22)?;
    if let Some(policy) = current_sandbox(s)
        && !policy.permits_read(&path)
    {
        return Err(EACCES);
    }
    let mut argument = String::from("archive:");
    argument.push_str(&path);
    Ok(argument)
}

fn user_path(s: &Scheduler, ptr: u64, len: u64) -> Result<String, i64> {
    if len == 0 || len > 255 {
        return Err(-22);
    }
    let b = user_bytes(s, ptr, len)?;
    let text = core::str::from_utf8(&b).map_err(|_| -22i64)?;
    // Normalize before VFS dispatch. Relative paths resolve from the process's
    // working directory, which starts as /home/stoat and changes with CHDIR.
    let cwd = s.leader_index(s.current()).map_or(DEFAULT_CWD, |leader| s.tasks[leader].cwd.as_str());
    let path = stoat_vfs::path::normalize(cwd, text).map_err(|_| -22)?;
    // A restricted content process may name only its own tree (plus the small
    // read-only information allowlist). The check uses the normalised path, so
    // a `..` component cannot reach outside the root.
    match current_sandbox(s) {
        Some(policy) if !policy.permits_read(&path) => {
            if policy.note_denial() {
                let pid = s.leader_index(s.current()).and_then(|index| s.tasks.get(index)).map_or(0, |task| task.pid);
                crate::log::warn!("sandbox", "pid={pid} denied read path={path}");
            }
            Err(EACCES)
        }
        _ => Ok(path),
    }
}

/// Applies the sandbox path policy to an AF_UNIX name. A restricted process may
/// bind or connect only inside its own tree; the global socket-name namespace is
/// otherwise a way to reach, or impersonate, a service outside the policy.
/// Trusted processes keep the historical exact-string semantics.
fn sandbox_socket_path(s: &Scheduler, leader: usize, path: &str, write: bool) -> Result<String, i64> {
    let Some(policy) = s.tasks[leader].sandbox.as_ref() else { return Ok(path.into()) };
    if path.is_empty() {
        return Err(-22);
    }
    let normalized = stoat_vfs::path::normalize(&s.tasks[leader].cwd, path).map_err(|_| -22i64)?;
    let allowed = if write { policy.permits_write(&normalized) } else { policy.permits_read(&normalized) };
    if !allowed {
        return Err(-13);
    }
    Ok(normalized)
}

/// The sandbox policy of the running process, if it is restricted.
fn current_sandbox(s: &Scheduler) -> Option<&sandbox::Policy> {
    let leader = s.leader_index(s.current())?;
    s.tasks[leader].sandbox.as_ref()
}

/// A path the caller wants to create, change or delete. Unprivileged
/// processes may only do that under `/home` and `/tmp`: the programs in `/bin`
/// and the system configuration are not theirs to replace.
fn user_mutable_path(s: &Scheduler, ptr: u64, len: u64) -> Result<String, i64> {
    let path = user_path(s, ptr, len)?;
    if !stoat_vfs::path::user_may_modify(&path) {
        return Err(EACCES);
    }
    match current_sandbox(s) {
        Some(policy) if !policy.permits_write(&path) => Err(EACCES),
        _ => Ok(path),
    }
}

/// Fails with `EPERM` unless the running process holds `capability`.
/// ABI 1.4 `MPROTECT` (90) and `MUNMAP` (91) on memory the process obtained from
/// `ALLOC` (the `mmap` of the C library). They only ever touch such regions: the
/// program's own code, data and stacks cannot be re-protected or unmapped this way.
fn memory_call(s: &mut Scheduler, leader: usize, number: u64, addr: u64, len: u64, prot: u64) -> Result<i64, i64> {
    const PAGE: u64 = 4096;
    if len == 0 || !addr.is_multiple_of(PAGE) || !len.is_multiple_of(PAGE) {
        return Err(-22);
    }
    let pages = len / PAGE;
    let space = s.tasks[leader].space.as_mut().ok_or(-22i64)?;
    if number == 90 {
        if prot & !7 != 0 {
            return Err(-22);
        }
        if prot & 2 != 0 && prot & 4 != 0 {
            return Err(-13); // W^X
        }
        let Some(prot) = Prot::from_bits(prot) else { return Err(-22) };
        return space.protect(addr, pages, prot).map(|()| 0).map_err(|error| {
            if error.contains("read-only") || error.contains("executable") {
                -13 // EACCES: the mapping kind or descriptor access mode refuses it
            } else {
                -22
            }
        });
    }
    space.unmap(addr, pages).map(|()| 0).map_err(|_| -22i64)
}

/// ABI 1.17 `MREMAP` (123): resize a private dynamic mapping. Growing in place
/// requires the tail to be free; otherwise `MREMAP_MAYMOVE` lets the kernel move
/// the mapping, keeping the committed frames rather than copying the bytes.
/// Shared mappings are refused: another process observes their pages, so
/// resizing one from here would change the peer's view.
fn mremap_call(s: &mut Scheduler, leader: usize, addr: u64, old_len: u64, new_len: u64, flags: u64, new_addr: u64) -> Result<i64, i64> {
    use crate::memory::user::RemapError;
    use stoat_protocol::abi::errno::{EINVAL, ENOMEM};
    use stoat_protocol::abi::remap;
    const PAGE: u64 = 4096;
    if addr == 0
        || old_len == 0
        || new_len == 0
        || !addr.is_multiple_of(PAGE)
        || !old_len.is_multiple_of(PAGE)
        || !new_len.is_multiple_of(PAGE)
        || flags & !(remap::MAYMOVE | remap::FIXED) != 0
    {
        return Err(EINVAL);
    }
    let fixed = if flags & remap::FIXED != 0 {
        if flags & remap::MAYMOVE == 0 || new_addr == 0 || !new_addr.is_multiple_of(PAGE) {
            return Err(EINVAL);
        }
        Some(new_addr)
    } else {
        None
    };
    let space = s.tasks[leader].space.as_mut().ok_or(ENOMEM)?;
    space.mremap(addr, old_len / PAGE, new_len / PAGE, flags & remap::MAYMOVE != 0, fixed).map(|address| address as i64).map_err(|error| {
        match error {
            RemapError::Invalid | RemapError::Shared => EINVAL,
            RemapError::NoSpace => ENOMEM,
        }
    })
}

/// ABI 1.5 MMAP. Anonymous reservations are lazy; a file mapping copies a
/// private snapshot through the filesystem worker, so it works while the caller
/// sleeps and is independent of the descriptor afterwards.
fn mmap_call(s: &mut Scheduler, task: usize, leader: usize, args: [u64; 6]) -> Result<i64, i64> {
    use stoat_protocol::abi::errno::{EACCES, EBADF, EINVAL, ENOMEM, ENOSYS};
    const PAGE: u64 = 4096;
    const MAP_SHARED: u64 = 1;
    const MAP_PRIVATE: u64 = 2;
    const MAP_FIXED: u64 = 0x10;
    const MAP_ANONYMOUS: u64 = 0x20;
    // Portable stack hint. StoatOS does not need to distinguish stack mappings
    // from other anonymous memory, so accepting the hint changes no state.
    const MAP_STACK: u64 = 0x20000;
    // Linux's hint that the mapping need not reserve swap; StoatOS reserves
    // lazily already, so accepting it changes no accounting.
    const MAP_NORESERVE: u64 = 0x4000;
    const MAX_FILE_MAP_BYTES: u64 = crate::memory::page_cache::MAX_FILE_BYTES;
    let [hint, requested, protection, flags, fd, offset] = args;
    let access = flags & (MAP_SHARED | MAP_PRIVATE);
    if requested == 0
        || flags & !(MAP_SHARED | MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS | MAP_NORESERVE | MAP_STACK) != 0
        || access != MAP_PRIVATE && access != MAP_SHARED
    {
        return Err(EINVAL);
    }
    if protection & 2 != 0 && protection & 4 != 0 {
        return Err(EACCES);
    }
    let Some(prot) = Prot::from_bits(protection) else { return Err(EINVAL) };
    let Some(length) = requested.checked_add(PAGE - 1).map(|v| v & !(PAGE - 1)) else { return Err(ENOMEM) };
    let pages = length / PAGE;
    let fixed = if flags & MAP_FIXED != 0 {
        if hint == 0 || !hint.is_multiple_of(PAGE) {
            return Err(EINVAL);
        }
        Some(hint)
    } else {
        None
    };
    if flags & MAP_ANONYMOUS != 0 {
        if fd as i64 != -1 || offset != 0 {
            return Err(EINVAL);
        }
        let space = s.tasks[leader].space.as_mut().ok_or(ENOMEM)?;
        if flags & MAP_SHARED != 0 {
            // An unnamed object backs the mapping; it is genuinely shared, and
            // the mapping reference alone keeps it alive after the creation
            // reference is dropped here.
            let object = crate::memory::shm::create_anonymous(length)?;
            let result = space.map_shared_object(pages, prot, object, 0, fixed, true);
            crate::memory::shm::release(object);
            return result.map(|addr| addr as i64).map_err(|_| ENOMEM);
        }
        return match fixed {
            // JIT code heaps reserve a PROT_NONE range and then commit
            // subranges with MAP_FIXED.
            Some(start) => space.remap_fixed_anonymous(start, pages, prot).map(|()| start as i64).map_err(|_| ENOMEM),
            None => space.reserve(pages, prot).map(|addr| addr as i64).map_err(|_| ENOMEM),
        };
    }
    if (fd as i64) < 0 || fd >= stoat_protocol::abi::MAX_FDS as u64 || !offset.is_multiple_of(PAGE) {
        return Err(EINVAL);
    }
    let entry = s.tasks[leader].fds.as_deref().ok_or(EBADF)?.get(fd)?;
    let description = s.files.get(entry.desc).ok_or(EBADF)?.clone();
    if !description.readable() {
        return Err(EBADF);
    }
    // A shared-memory descriptor is mapped as a real shared mapping; it is
    // never quietly turned into a private copy.
    if let stoat_fd::Object::Shm { id } = &description.object {
        if flags & MAP_SHARED == 0 {
            return Err(EINVAL);
        }
        if prot.execute {
            return Err(EACCES);
        }
        if protection & 2 != 0 && !description.writable() {
            return Err(EACCES);
        }
        let Some(object) = crate::memory::shm::ShmId::from_raw(*id) else { return Err(EBADF) };
        let space = s.tasks[leader].space.as_mut().ok_or(ENOMEM)?;
        let writable = description.writable();
        return space.map_shared_object(pages, prot, object, offset / PAGE, fixed, writable).map(|addr| addr as i64).map_err(|_| ENOMEM);
    }
    if requested > MAX_FILE_MAP_BYTES {
        return Err(ENOMEM);
    }
    offset.checked_add(requested).ok_or(EINVAL)?;
    let stoat_fd::Object::File { path } = description.object.clone() else { return Err(EINVAL) };
    if flags & MAP_SHARED != 0 {
        // A writable shared mapping needs a writable description; a read-only
        // shared mapping is valid. Regular-file MAP_SHARED is coherent with
        // read/write through the page cache and persistent after MSYNC/FSYNC.
        //
        // Executable shared-file mappings are refused for the same reason as
        // executable shared-memory objects: another mapping can write the same
        // page-cache frame, so the page would be writable and executable at
        // once even though this VMA alone is read-execute.
        if prot.execute {
            return Err(EACCES);
        }
        if prot.write && !description.writable() {
            return Err(EACCES);
        }
        let offset_pages = offset / PAGE;
        return s.defer_fs(
            task,
            Box::new(move || match crate::fs::load_shared(&path) {
                Ok(cache) => FsOutcome::MapSharedFile { pages, prot, cache, offset_pages, fixed, writable: description.writable() },
                Err(error) => FsOutcome::Done(Err(fs_error(error))),
            }),
        );
    }
    if fixed.is_some() {
        return Err(ENOSYS);
    }
    // File-backed private mapping: the contents are copied at mapping time, so
    // the mapping works after the descriptor is closed and never writes back.
    s.defer_fs(
        task,
        Box::new(move || {
            let mut bytes = Vec::new();
            if bytes.try_reserve_exact(requested as usize).is_err() {
                return FsOutcome::Done(Err(ENOMEM));
            }
            // Read only the requested bytes; the page tail beyond the mapping
            // length is zero-filled by `map_file_contents`.
            bytes.resize(requested as usize, 0);
            match crate::fs::read_at(&path, &mut bytes, offset) {
                Ok(count) => {
                    bytes.truncate(count);
                    FsOutcome::MapFile { pages, prot, bytes }
                }
                Err(error) => FsOutcome::Done(Err(fs_error(error))),
            }
        }),
    )
}

/// Copies a shared-memory name out of user memory and validates it.
fn shm_name(s: &Scheduler, ptr: u64, len: u64) -> Result<String, i64> {
    if len == 0 || len > crate::memory::shm::MAX_NAME as u64 {
        return Err(-22);
    }
    let bytes = user_bytes(s, ptr, len)?;
    let name = core::str::from_utf8(&bytes).map_err(|_| -22i64)?;
    if !crate::memory::shm::valid_name(name) {
        return Err(-22);
    }
    Ok(name.to_string())
}

/// `SHM_OPEN(name, len, flags, size)`: creates or opens a named object and
/// returns a descriptor. `O_CREAT` uses `size`; an existing object keeps its
/// size, and `O_EXCL` makes creation of an existing name fail with `EEXIST`.
fn shm_open_call(s: &mut Scheduler, leader: usize, name_ptr: u64, name_len: u64, flags: u64, size: u64) -> Result<i64, i64> {
    use stoat_protocol::abi::open::{O_CREAT, O_EXCL, O_RDONLY, O_RDWR, O_WRONLY};
    // Named shared memory is a second directory-like namespace. A restricted
    // process may only reach names created under its own sandbox root: the
    // broker hands over an object with SCM_RIGHTS, it never relies on a name a
    // content process could guess.
    let flags = u32::try_from(flags).map_err(|_| -22i64)?;
    if flags & !(O_CREAT | O_EXCL | 3) != 0 {
        return Err(-22);
    }
    let name = shm_name(s, name_ptr, name_len)?;
    let owner = s.tasks[leader].sandbox.as_ref().map(|policy| policy.root.clone());
    let id = if flags & O_CREAT != 0 {
        match crate::memory::shm::create_owned(&name, size, owner.as_deref()) {
            Ok(id) => id,
            Err(-17) if flags & O_EXCL == 0 => crate::memory::shm::open_checked(&name, owner.as_deref())?,
            Err(error) => return Err(error),
        }
    } else {
        crate::memory::shm::open_checked(&name, owner.as_deref())?
    };
    let mode = match flags & 3 {
        O_RDONLY => O_RDONLY,
        O_WRONLY => O_WRONLY,
        _ => O_RDWR,
    };
    let Scheduler { files, tasks, .. } = s;
    let Some(table) = tasks[leader].fds.as_deref_mut() else {
        crate::memory::shm::release(id);
        return Err(-9);
    };
    match stoat_fd::open(files, table, stoat_fd::Object::Shm { id: id.to_raw() }, mode, false) {
        Ok(fd) => Ok(fd as i64),
        Err(error) => {
            crate::memory::shm::release(id);
            Err(error)
        }
    }
}

/// `SHM_UNLINK(name, len)`.
fn shm_unlink_call(s: &Scheduler, name_ptr: u64, name_len: u64) -> Result<i64, i64> {
    let name = shm_name(s, name_ptr, name_len)?;
    let owner = s.leader_index(s.current()).and_then(|leader| s.tasks[leader].sandbox.as_ref()).map(|policy| policy.root.clone());
    crate::memory::shm::unlink_checked(&name, owner.as_deref()).map(|()| 0)
}

/// `SHM_TRUNCATE(fd, size)`, the kernel side of `ftruncate` for shm objects.
fn shm_truncate_call(s: &mut Scheduler, leader: usize, fd: u64, size: u64) -> Result<i64, i64> {
    let entry = s.tasks[leader].fds.as_deref().ok_or(-9i64)?.get(fd)?;
    let description = s.files.get(entry.desc).ok_or(-9i64)?;
    if !description.writable() {
        return Err(-9);
    }
    let stoat_fd::Object::Shm { id } = &description.object else { return Err(-22) };
    let id = crate::memory::shm::ShmId::from_raw(*id).ok_or(-9i64)?;
    crate::memory::shm::truncate(id, size).map(|()| 0)
}

/// Notices any process may post per window of [`NOTICE_WINDOW_MS`].
const NOTICE_BUDGET: u32 = 6;
const NOTICE_WINDOW_MS: u64 = 10_000;
static NOTICE_WINDOW_START: AtomicU64 = AtomicU64::new(0);
static NOTICE_COUNT: AtomicU32 = AtomicU32::new(0);

/// ABI 1.3 `NOTIFY(title, title_len, message, message_len)`. Text is copied and
/// bounded; a flood is dropped (reported as success) rather than filling the
/// screen, because a notification is advice and never a delivery guarantee.
fn notify_call(s: &Scheduler, title_ptr: u64, title_len: u64, message_ptr: u64, message_len: u64) -> Result<i64, i64> {
    if title_len == 0 || title_len > 64 || message_len > 180 {
        return Err(-22);
    }
    let title = user_bytes(s, title_ptr, title_len)?;
    let message = user_bytes(s, message_ptr, message_len)?;
    let title = core::str::from_utf8(&title).map_err(|_| -22i64)?;
    let message = core::str::from_utf8(&message).map_err(|_| -22i64)?;
    if title.chars().any(char::is_control) || message.chars().any(|c| c.is_control() && c != '\n') {
        return Err(-22);
    }
    let now = crate::time::uptime_ms();
    if now.saturating_sub(NOTICE_WINDOW_START.load(Ordering::Relaxed)) >= NOTICE_WINDOW_MS {
        NOTICE_WINDOW_START.store(now, Ordering::Relaxed);
        NOTICE_COUNT.store(0, Ordering::Relaxed);
    }
    if NOTICE_COUNT.fetch_add(1, Ordering::Relaxed) >= NOTICE_BUDGET {
        return Ok(0);
    }
    crate::gui::notify(title, message);
    Ok(0)
}

fn require(s: &Scheduler, capability: u32) -> Result<(), i64> {
    let leader = s.leader_index(s.current()).ok_or(EPERM)?;
    if s.tasks[leader].caps & capability == capability { Ok(()) } else { Err(EPERM) }
}

fn fs_error(error: stoat_vfs::VfsError) -> i64 {
    use stoat_vfs::VfsError as E;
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
    let leader = s.leader_index(s.current()).ok_or(-14i64)?;
    let space = s.tasks[leader].space.as_ref().ok_or(-14i64)?;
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
fn encode_dir_record(record: &mut [u8], entry: &stoat_vfs::DirEntry) -> Result<(), i64> {
    if record.len() < 272 || entry.name.len() > 256 {
        return Err(-22);
    }
    record[..272].fill(0);
    let kind: u32 = if entry.kind == stoat_vfs::NodeKind::Directory { 1 } else { 0 };
    record[..4].copy_from_slice(&kind.to_le_bytes());
    record[4..8].copy_from_slice(&(entry.name.len() as u32).to_le_bytes());
    record[8..16].copy_from_slice(&entry.size.to_le_bytes());
    record[16..16 + entry.name.len()].copy_from_slice(entry.name.as_bytes());
    Ok(())
}

pub fn syscall(frame: &mut TrapFrame, started: u64, number: u64) {
    if !frame.is_user() || !ENABLED.load(Ordering::Acquire) {
        frame.rax = (-38i64) as u64;
        return;
    }
    let mut s = SCHEDULER.expect("scheduler").lock();
    let i = s.current();
    assert!(i != 0);
    // A sibling may reach the syscall gate after another CPU terminated its
    // process group. Do not let it execute one more privileged operation.
    // Sibling tasks intentionally have no `space` of their own, so the live
    // address space belongs to the leader.
    let group_space = s.leader_index(i).and_then(|leader| s.tasks[leader].space.as_ref()).is_some();
    if matches!(s.tasks[i].state, State::Terminated(_)) || !group_space {
        frame.rax = (-3i64) as u64;
        s.switch(frame, false);
        return;
    }
    // A trap that re-executes after a blocked call starts from a clean slate.
    s.tasks[i].restart_syscall = false;
    let Some(leader) = s.leader_index(i) else {
        frame.rax = (-38i64) as u64;
        return;
    };
    if !s.tasks[i].entered {
        s.tasks[i].entered = true;
        crate::log::info!(
            "process",
            "ring3: entered pid={} tid={} {} cs={:#x} fsbase={:#x}",
            s.tasks[i].pid,
            s.tasks[i].tid,
            s.tasks[i].name,
            frame.cs,
            // SAFETY: this is a privileged Ring 0 read of the FS-base MSR for
            // the first-entry diagnostic; it does not follow the user address.
            unsafe { Msr::new(IA32_FS_BASE).read() }
        );
    }
    let (a, b, c, d) = (frame.rdi, frame.rsi, frame.rdx, frame.r10);
    let (e, f) = (frame.r8, frame.r9);
    let mut reschedule = false;
    let mut flow = posix::Flow::default();
    let caller_pid = s.tasks[leader].pid;
    let result: Result<i64, i64> = (|| {
        match frame.rax {
            0 => Ok(1),
            57..=72 | 103 => posix::call(&mut s, i, leader, frame.rax, [a, b, c, d], &mut flow),
            73..=88 => sockets::call(&mut s, i, leader, frame.rax, [a, b, c, d], &mut flow),
            89 => notify_call(&s, a, b, c, d),
            90 | 91 => memory_call(&mut s, leader, frame.rax, a, b, c),
            92 => mmap_call(&mut s, i, leader, [a, b, c, d, e, f]),
            99 => posix::msync_call(&mut s, i, leader, [a, b, c, d]),
            100 => posix::fsync_call(&mut s, i, leader, [a, b, c, d]),
            101 => s.fork_process(leader, frame).map(|pid| pid as i64),
            102 | 104 | 105 | 127 => sockets::call(&mut s, i, leader, frame.rax, [a, b, c, d], &mut flow),
            110 => random_call(&mut s, a, b, c),
            111 => madvise_call(&mut s, leader, a, b, c),
            112 => posix::sandbox_spawn(&mut s, i, leader, [a, b, c, d]),
            113 => sandbox_info_call(&s, leader, a, b, c, d),
            114 => random_info_call(&s, a, b),
            115 => wait4_call(&mut s, i, leader, [a, b, c, d], &mut flow),
            116 => filelock::call(&mut s, leader, [a, b, c, d]),
            117 => signal::sigaltstack_call(&mut s, i, a, b),
            // ABI 1.10: the logical CPU executing this thread. It is real
            // per-CPU scheduler state, not a firmware CPU count.
            118 => Ok(crate::arch::smp::cpu_index() as i64),
            // ABI 1.21: install a Windows-compatible GS base for this thread.
            // The address must be in the user half and 16-byte aligned; zero
            // clears it. This is the real IA32_GS_BASE, not an emulation.
            136 => {
                if a != 0 && (a >= 0x0000_8000_0000_0000 || a & 0xf != 0) {
                    Err(-22)
                } else {
                    set_user_gs(a);
                    s.tasks[i].gs_base = a;
                    Ok(0)
                }
            }
            // ABI 1.22: start an installed package by id with at most one
            // path argument. This is how a file association declared by a
            // third-party package reaches its executable without adding a
            // fixed AppKind to the kernel. The package itself gets no caps.
            137 => {
                require(&s, caps::LAUNCH)?;
                let id = user_package_id(&s, a, b)?;
                let arg = if d == 0 { None } else { Some(user_path(&s, c, d)?) };
                if let Some(result) = spawn_installed_cached(&mut s, &id, arg.as_deref()) {
                    match result {
                        Ok(_) => return Ok(0),
                        Err(_) => {}
                    }
                }
                shell_request(&mut s, crate::apps::package_request(&id, arg.as_deref()))
            }
            123 => mremap_call(&mut s, leader, a, b, c, d, e),
            // ABI 1.20: debugging is limited to a child this process started
            // with TRACE_SPAWN. The trace record, not a global table, grants
            // every operation.
            128 => posix::trace_spawn(&mut s, i, leader, [a, b, c, d]),
            129 => s.trace_wait(i, caller_pid, a, b, c, &mut flow),
            130 => s.trace_resume(caller_pid, a, false, b),
            131 => s.trace_resume(caller_pid, a, true, 0),
            132 => s.trace_regs(caller_pid, a, b, c),
            133 => s.trace_read_mem(caller_pid, a, b, c, d),
            134 => s.trace_break(caller_pid, a, b, c),
            135 => s.trace_kill(caller_pid, a),
            // ABI 1.16 audio: the mixer state, writing samples, and the
            // volume/mute control the panel also drives.
            120 => audio_info_call(&s, a, b),
            121 => audio_write_call(&s, a, b),
            122 => audio_control_call(a, b),
            119 => sockets::call(&mut s, i, leader, frame.rax, [a, b, c, d], &mut flow),
            106..=109 | 124..=126 => event::call(&mut s, i, leader, frame.rax, [a, b, c, d], &mut flow),
            93 => signal::sigreturn_call(&mut s, i, frame),
            94 => signal::sigaction_call(&mut s, leader, a, b, c, d, e),
            95 => signal::sigprocmask_call(&mut s, leader, a, b, c),
            96 => shm_open_call(&mut s, leader, a, b, c, d),
            97 => shm_unlink_call(&s, a, b),
            98 => shm_truncate_call(&mut s, leader, a, b),
            1 => {
                let bytes = user_bytes(&s, a, b)?;
                // A short write is logged in the trap. A long one is handed to
                // the filesystem worker: this system call runs with interrupts
                // disabled under the scheduler lock, and a large record used to
                // hold them off for the whole time the serial port needed it
                // (measured at 42.5 ms for 16 KiB). The worker runs with
                // interrupts enabled, so the wire can be fed there instead.
                if bytes.len() <= posix::INLINE_CONSOLE_BYTES {
                    let text = core::str::from_utf8(&bytes).map_err(|_| -22i64)?;
                    crate::log::info!("user", "pid={} tid={} {}: {}", s.tasks[i].pid, s.tasks[i].tid, s.tasks[i].name, text.trim_end());
                    Ok(b as i64)
                } else {
                    // The same validation the inline path applies, decided before
                    // the call returns; only the logging itself moves.
                    core::str::from_utf8(&bytes).map_err(|_| -22i64)?;
                    let (pid, tid, name) = (s.tasks[i].pid, s.tasks[i].tid, s.tasks[leader].name.clone());
                    s.defer_fs(
                        i,
                        Box::new(move || {
                            // One record per line: a single record holding the
                            // whole buffer stays in the log ring under its lock
                            // for as long as the wire needs it.
                            posix::log_console(pid, tid, &name, false, &bytes);
                            FsOutcome::Done(Ok(b as i64))
                        }),
                    )
                }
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
            52 => Ok(time::monotonic_us() as i64),
            53 => {
                if b != stoat_protocol::MEMORY_INFO_BYTES as u64 || c != 0 || d != 0 {
                    return Err(-22);
                }
                let task = &s.tasks[leader];
                let space = task.space.as_ref().ok_or(-14i64)?;
                let info = stoat_protocol::MemoryInfo {
                    // Virtual heap reservations; committed frames are reported
                    // separately, because untouched pages cost no RAM.
                    heap_bytes: space.anonymous_reserved_bytes(),
                    private_frames: space.frame_count() as u64,
                    allocations: space.anonymous_vmas() as u64,
                    heap_limit_bytes: AddressSpace::arena_limit_bytes(),
                };
                user_output(&s, a, b, &info.to_bytes()).map(|_| 0)
            }
            5 => Ok(s.tasks[leader].pid as i64),
            6 => {
                let path = user_path(&s, a, b)?;
                // Whole-file reads used by the on-disk JavaScript helper may
                // exceed the small IPC chunk bound; the destination is still
                // validated against the caller's address space below.
                if d > 24 * 1024 * 1024 {
                    return Err(-22);
                }
                if !s.tasks[leader].space.as_ref().unwrap().validate(c, d as usize, true) {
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
                s.defer_fs(i, Box::new(move || FsOutcome::Done(crate::fs::write_file(&path, &bytes).map(|()| length).map_err(fs_error))))
            }
            8 => {
                let path = user_mutable_path(&s, a, b)?;
                s.defer_fs(i, Box::new(move || FsOutcome::Done(crate::fs::remove(&path).map(|()| 0).map_err(fs_error))))
            }
            9 => {
                // A restricted content process may not create an unrestricted
                // peer. The legacy call resolves and starts any executable it
                // can name, so it refuses a sandboxed caller before parsing the
                // path just as SPAWNV, EXECVE and SANDBOX_SPAWN do.
                if s.tasks[leader].sandbox.is_some() {
                    return Err(-1); // EPERM
                }
                let path = user_path(&s, a, b)?;
                s.defer_fs(
                    i,
                    Box::new(move || match resolve_program(&path, &[path.as_bytes().to_vec()]) {
                        Ok(program) => FsOutcome::Spawn {
                            name: path.rsplit('/').next().unwrap_or(&path).trim_end_matches(".elf").to_string(),
                            image: program.image,
                            interp: program.interp,
                            // A shebang script's interpreter needs its own
                            // `[interp, script, ...]` argv; the legacy call
                            // used to drop it and start `tsh` with no script.
                            argv: program.argv,
                        },
                        Err(code) => FsOutcome::Done(Err(code)),
                    }),
                )
            }
            10 => {
                if a == 0 {
                    return Err(-22);
                }
                // ALLOC reserves virtual space; the page-fault handler commits
                // zeroed frames on first touch.
                let space = s.tasks[leader].space.as_mut().ok_or(-12i64)?;
                space.reserve(a, Prot::RW).map(|addr| addr as i64).map_err(|_| -12i64)
            }
            11 => {
                if b > 1024 {
                    return Err(-22);
                }
                let bytes = user_bytes(&s, a, b)?;
                let text = core::str::from_utf8(&bytes).map_err(|_| -22i64)?;
                s.tasks[leader].gui = text.to_string();
                s.tasks[leader].gui_updates += 1;
                Ok(b as i64)
            }
            12 => {
                reschedule = true;
                Ok(0)
            }
            13 => {
                let child_index = s.tasks.iter().position(|t| t.leader && t.pid == a && t.parent == s.tasks[leader].pid).ok_or(-2i64)?;
                if s.tasks[child_index].waited {
                    return Err(-2);
                }
                s.tasks[child_index].waited = true;
                if !s.group_alive(a) {
                    match s.tasks[child_index].state {
                        State::Terminated(status) => Ok(status),
                        _ => Err(-2),
                    }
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
                let t = &mut s.tasks[leader];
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
                let space = s.tasks[leader].space.as_mut().ok_or(-22i64)?;
                space.unmap(a, b).map(|()| 0).map_err(|_| -22i64)
            }
            16..=22 | 39 | 43..=45 | 54..=56 => {
                // The clipboard is process-external user data. A restricted
                // content process may not sample or replace it merely because
                // it can create a window; a broker must expose any deliberate
                // user-authorized copy or paste through an explicit grant.
                if matches!(frame.rax, 21 | 22) && s.tasks[leader].sandbox.as_ref().is_some_and(|policy| !policy.may_use_clipboard) {
                    return Err(-13); // EACCES
                }
                // Window creation is UI authority, not a consequence of being a
                // Ring 3 process. The policy bit was previously reported but
                // never consulted, so a restricted content process could still
                // take focus and a compositor slot. Check it at the only entry
                // point that creates a surface.
                if frame.rax == 16 && s.tasks[leader].sandbox.as_ref().is_some_and(|policy| !policy.may_use_window) {
                    return Err(-13); // EACCES
                }
                let pid = s.tasks[leader].pid;
                let mut new_identity = None;
                if frame.rax == 16 {
                    if b != 112 {
                        return Err(-22);
                    }
                    let mut header = [0u8; 12];
                    s.tasks[leader].space.as_ref().unwrap().copy_in(a, &mut header).map_err(|_| -14i64)?;
                    let kind = u32::from_le_bytes(header[8..12].try_into().unwrap());
                    // The launcher list is not the complete identity table:
                    // arbitrary clients (11) and the Image Viewer (12) are
                    // deliberately absent from ALL. Resolve them before
                    // deciding whether the requested identity is real.
                    if crate::apps::AppKind::from_client_kind(kind).is_none()
                        || s.tasks[leader].app_kind.is_some_and(|identity| identity != kind)
                    {
                        return Err(-13);
                    }
                    new_identity = Some(kind);
                }
                let result = crate::gui::syscall(pid, s.tasks[leader].space.as_mut().unwrap(), frame.rax, a, b, c, d);
                if result.is_ok()
                    && let Some(kind) = new_identity
                {
                    s.tasks[leader].app_kind = Some(kind);
                    s.tasks[leader].had_window = true;
                    // A process started as a command-line program may create
                    // a window later. Once it owns a surface it joins the
                    // compositor on CPU 0; subsequent scheduling obeys this.
                    for task in s.tasks.iter_mut().filter(|task| task.pid == pid) {
                        task.pinned_cpu = Some(0);
                    }
                    // The window is only visible after the desktop attaches
                    // the validated surface. Let the desktop do that now: the
                    // launching process can continue with its title and first
                    // paint once the window exists, instead of making the
                    // user wait for a later compositor turn.
                    s.prefer = Some(0);
                    reschedule = true;
                }
                result
            }
            23 => {
                if b > 60_000 {
                    return Err(-22);
                }
                if !crate::gui::has_events(s.tasks[leader].pid, a)? {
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
                if !s.tasks[leader].space.as_ref().unwrap().validate(c, d as usize, true) {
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
                                let kind: u32 = if entry.kind == stoat_vfs::NodeKind::File { 0 } else { 1 };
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
                if !s.tasks[leader].space.as_ref().unwrap().validate(c, 40, true) {
                    return Err(-14);
                }
                let destination = c;
                // Size, kind and read-only follow from a path the caller may
                // already read. The mount's capacity and backing class do not,
                // so a restricted caller gets those fields zeroed rather than
                // a wider report than its file-level policy grants.
                let report_capacity = current_sandbox(&s).is_none();
                s.defer_fs(
                    i,
                    Box::new(move || {
                        let info = (|| {
                            let meta = crate::fs::metadata(&path)?;
                            let space = crate::fs::with(|vfs| vfs.space(&path))?;
                            Ok::<_, stoat_vfs::VfsError>((meta, space))
                        })()
                        .map_err(fs_error);
                        match info {
                            Ok((meta, space)) => {
                                let out = posix::file_info(meta, space, report_capacity).to_vec();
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
            139 => {
                // Microseconds of CPU (user plus system) the calling thread has
                // consumed. A frame that stalls on the host keeps this flat.
                let now = time::uptime_us();
                let task = &s.tasks[s.current()];
                Ok(task.cpu_us.saturating_add(if task.runner.is_some() { now.saturating_sub(task.loaded_us) } else { 0 }) as i64)
            }
            27 => {
                // A restricted content process must not enumerate the host
                // process table (names, parents, memory use). It may inspect
                // itself; unrestricted tools still see every process.
                let self_pid = s.tasks[leader].pid;
                let restricted = s.tasks[leader].sandbox.is_some();
                let mut text = "PID PPID STATE SWITCH PREEMPT FRAMES NAME\n".to_string();
                for task in s.tasks.iter().filter(|t| t.leader && (!restricted || t.pid == self_pid)) {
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
                let target = s.tasks.iter().position(|t| t.leader && t.pid == a).ok_or(-2i64)?;
                // A restricted process may signal only itself, whatever the
                // capability table says. This is separate from capabilities so
                // a mistake in the launcher cannot turn it into process control.
                if s.tasks[leader].sandbox.is_some() && target != leader {
                    return Err(EPERM);
                }
                if matches!(s.tasks[target].state, State::Terminated(_)) {
                    // A terminated leader remains as a status holder until its
                    // parent collects it. Killing it again is not a successful
                    // signal; it is a request for a process that no longer runs.
                    return Err(-2);
                }
                // A process may signal itself and the processes it started;
                // signalling anyone else takes the KILL_ANY capability.
                if target != leader && s.tasks[target].parent != s.tasks[leader].pid {
                    require(&s, caps::KILL_ANY)?;
                }
                // ABI 1.0 callers pass 0 and expect the process to end; that
                // legacy meaning is preserved. New code passes a signal number.
                let signum = if b == 0 { signal::SIGKILL } else { u32::try_from(b).map_err(|_| -22i64)? };
                signal::send_to(&mut s, target, signum)?;
                if target == leader && !s.group_alive(a) {
                    reschedule = true;
                }
                Ok(0)
            }
            29 => {
                let bytes = user_bytes(&s, b, c)?;
                let sender = s.tasks[leader].pid;
                let task = s
                    .tasks
                    .iter_mut()
                    .find(|t| t.leader && t.pid == a && t.pid != 0 && !matches!(t.state, State::Terminated(_)))
                    .ok_or(-2i64)?;
                // Input is only ever delivered to a process the sender started.
                if task.parent != sender {
                    return Err(EPERM);
                }
                if bytes.len() > task.stdin.len() - task.stdin_len {
                    return Err(-11);
                }
                task.stdin[task.stdin_len..task.stdin_len + bytes.len()].copy_from_slice(&bytes);
                task.stdin_len += bytes.len();
                s.wake_io();
                Ok(bytes.len() as i64)
            }
            30 => {
                require(&s, caps::LAUNCH)?;
                let kind = crate::apps::AppKind::from_client_kind(a as u32).ok_or(-22i64)?;
                let arg = if c == 0 { None } else { Some(user_launch_arg(&s, kind, b, c)?) };
                // A package image already in the launch cache is spawned now:
                // a long compositor frame must not delay the process the user
                // asked for. A first launch needs the filesystem and stays on
                // the desktop queue, where the fs-then-scheduler lock order is
                // safe.
                if let Some(result) = spawn_app_cached(&mut s, kind, arg.as_deref()) {
                    match result {
                        Ok(pid) => {
                            // The new process is ready and the user is waiting
                            // for its first frame. Hand it the CPU at this
                            // syscall boundary instead of leaving it behind a
                            // compositor frame or another round-robin turn.
                            if let Some(slot) = s.tasks.iter().position(|task| task.leader && task.pid == pid) {
                                s.prefer = Some(slot);
                            }
                            reschedule = true;
                            return Ok(0);
                        }
                        // The direct path deliberately reports the same refusal
                        // through the desktop, which owns the visible notice.
                        Err(_) => {}
                    }
                }
                shell_request(&mut s, crate::apps::Request::Open { kind, arg })
            }
            31 => user_output(&s, a, b, s.tasks[leader].launch_arg.as_bytes()),
            32 => {
                require(&s, caps::POWER)?;
                let request = match a {
                    0 => crate::apps::Request::Shutdown,
                    1 => crate::apps::Request::Reboot,
                    _ => return Err(-22),
                };
                shell_request(&mut s, request)
            }
            33 => {
                // The aggregate report is not a broader authority than the
                // filesystem allowlist: version, uptime and memory already have
                // read-only `/sys` entries a restricted process may open, while
                // framebuffer geometry, channel layout and its memory size do
                // not. A content process therefore receives only the allowlisted
                // part; a trusted tool keeps the complete report.
                let mut text =
                    format!("{}\n{}{}", crate::sysinfo::version_line(), crate::sysinfo::uptime_text(), crate::sysinfo::meminfo_text());
                if current_sandbox(&s).is_none() {
                    text += &crate::sysinfo::display_text();
                }
                user_output(&s, a, b, text.as_bytes())
            }
            34 | 35 => {
                if b != 48 {
                    return Err(-22);
                }
                let mut request = [0u8; 48];
                s.tasks[leader].space.as_ref().unwrap().copy_in(a, &mut request).map_err(|_| -14i64)?;
                let field = |n: usize| u64::from_le_bytes(request[n * 8..n * 8 + 8].try_into().unwrap());
                let path = if frame.rax == 35 { user_mutable_path(&s, field(0), field(1))? } else { user_path(&s, field(0), field(1))? };
                let (offset, buffer, length, flags) = (field(2), field(3), field(4), field(5));
                if flags != 0 || length > MAX_IO as u64 || offset.checked_add(length).is_none() {
                    return Err(-22);
                }
                if frame.rax == 34 {
                    if !s.tasks[leader].space.as_ref().unwrap().validate(buffer, length as usize, true) {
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
                            let count = if crate::fs::with(|vfs| vfs.is_dir(&path)) {
                                crate::fs::with(|vfs| {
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
                                })
                            } else {
                                crate::fs::read_at(&path, &mut bytes, offset).map_err(fs_error)
                            };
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
                        Box::new(move || FsOutcome::Done(crate::fs::write_at(&path, &bytes, offset).map(|n| n as i64).map_err(fs_error))),
                    )
                }
            }
            36 => {
                let path = user_mutable_path(&s, a, b)?;
                let length = c;
                s.defer_fs(i, Box::new(move || FsOutcome::Done(crate::fs::truncate(&path, length).map(|()| 0).map_err(fs_error))))
            }
            37 => {
                let old = user_mutable_path(&s, a, b)?;
                let new = user_mutable_path(&s, c, d)?;
                s.defer_fs(i, Box::new(move || FsOutcome::Done(crate::fs::rename(&old, &new).map(|()| 0).map_err(fs_error))))
            }
            38 => s.defer_fs(i, Box::new(|| FsOutcome::Done(crate::fs::with(|vfs| vfs.sync()).map(|()| 0).map_err(fs_error)))),
            42 => {
                // Status lines published by graphical processes with GUI_TEXT:
                // each record is the PID, a newline, the message, then 0x1E.
                // Restricted processes only see their own status, not every
                // graphical application's text.
                let self_pid = s.tasks[leader].pid;
                let restricted = s.tasks[leader].sandbox.is_some();
                let mut text = String::new();
                for task in s.tasks.iter().filter(|t| {
                    t.leader && !t.gui.is_empty() && (!restricted || t.pid == self_pid) && !matches!(t.state, State::Terminated(_))
                }) {
                    text += &format!("{}\n{}\u{1e}", task.pid, task.gui);
                }
                user_output(&s, a, b, text.as_bytes())
            }
            40 => {
                let text = crate::desktop::settings_channel::applied_text();
                user_output(&s, a, b, text.as_bytes())
            }
            46 => {
                if c != 0 || d != 0 {
                    return Err(-22);
                }
                s.spawn_thread(leader, a, b).map(|tid| tid as i64)
            }
            47 => {
                s.end_thread(i, (a & 255) as i64);
                reschedule = true;
                Ok(0)
            }
            48 => {
                if a == s.tasks[i].tid {
                    return Err(-22);
                }
                let target = s.tasks.iter().position(|t| t.user && t.pid == s.tasks[leader].pid && t.tid == a).ok_or(-2i64)?;
                if let State::Terminated(status) = s.tasks[target].state {
                    s.release_thread_resources(target, leader);
                    Ok(status)
                } else if matches!(s.tasks[target].state, State::Joining(_)) {
                    Err(-16)
                } else {
                    s.tasks[i].state = State::Joining(a);
                    reschedule = true;
                    Ok(0)
                }
            }
            49 => Ok(s.tasks[i].tid as i64),
            50 => {
                if a & 3 != 0 {
                    return Err(-22);
                }
                let space = s.tasks[leader].space.as_ref().ok_or(-14i64)?;
                if !space.validate(a, 4, false) {
                    return Err(-14);
                }
                let mut raw = [0u8; 4];
                space.copy_in(a, &mut raw).map_err(|_| -14i64)?;
                if u32::from_le_bytes(raw) != b as u32 {
                    return Err(-11);
                }
                let deadline = if c == 0 { u64::MAX } else { time::uptime_ms().saturating_add(c) };
                if s.tasks.iter().filter(|t| t.user && t.pid == s.tasks[leader].pid && matches!(t.state, State::FutexWait(_, _))).count()
                    >= 64
                {
                    return Err(-12);
                }
                s.tasks[i].state = State::FutexWait(a, deadline);
                reschedule = true;
                Ok(0)
            }
            51 => {
                if a & 3 != 0 {
                    return Err(-22);
                }
                let pid = s.tasks[leader].pid;
                let limit = if b == 0 { usize::MAX } else { b as usize };
                let mut woken = 0usize;
                let mut first = None;
                for (index, task) in s.tasks.iter_mut().enumerate() {
                    if task.user && task.pid == pid && woken < limit && matches!(task.state, State::FutexWait(addr, _) if addr == a) {
                        task.state = State::Runnable;
                        if let Some(frame) = task.frame.as_mut() {
                            frame.rax = 0;
                        }
                        first.get_or_insert(index);
                        woken += 1;
                    }
                }
                if let Some(index) = first {
                    s.prefer = Some(index);
                    ksched::request_switch();
                }
                Ok(woken as i64)
            }
            138 => {
                require(&s, caps::WALLPAPER)?;
                let source = user_path(&s, a, b)?;
                // Off the scheduler lock: read the chosen file, prove the shared
                // JPEG decoder accepts it, copy it into the one kernel-owned
                // wallpaper slot, then submit the selection through the same
                // settings channel every appearance change uses.
                s.defer_fs(
                    i,
                    Box::new(move || {
                        let result = crate::fs::with(|vfs| vfs.read_file(&source)).map_err(fs_error).and_then(|bytes| {
                            if bytes.len() > 16 * 1024 * 1024 {
                                return Err(-27);
                            }
                            crate::ui::wallpaper::picture_dimensions(&bytes).map_err(|_| -22)?;
                            crate::fs::write_file(crate::ui::wallpaper::PICTURE_PATH, &bytes).map_err(fs_error)?;
                            crate::desktop::settings_channel::submit_picture().map_err(|_| -22)
                        });
                        FsOutcome::Done(result.map(|generation| generation as i64))
                    }),
                )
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
    // Only a successful mapping operation may publish a single-page TLB
    // invalidation address. The barrier below runs after the scheduler lock is
    // dropped, so it must not trust a user-supplied `rdi` for a call that
    // failed validation: `invlpg` on a non-canonical address is a no-op on
    // Intel but is not guaranteed to be harmless on every x86 implementation,
    // and even a no-op costs an unnecessary broadcast. Hints that do not alter
    // a mapping (`MADV_NORMAL` and friends) must not start a shootdown either.
    let mapping_changed = match number {
        // A failed mremap can have moved leaves before it rolls them back. The
        // rollback is a second PTE change, so the full barrier is still needed
        // even though the call returns an error.
        43..=45 | 123 => true,
        // These three are rejected before any leaf changes, so a failed call
        // must not publish its raw user address or start a shootdown.
        90 | 91 | 92 => result.is_ok(),
        // Pure advice changes no mapping; only DONTNEED discards leaves.
        111 => result.is_ok() && frame.rdx == stoat_protocol::abi::advice::MADV_DONTNEED,
        _ => true,
    };
    if result == Err(DEFERRED) {
        // The call went to the filesystem worker; this process sleeps until it answers.
        reschedule = true;
    }
    if flow.restart {
        // The call could not finish (an empty pipe, a busy description). The
        // task is already marked, so run the `int 0x80` again from the start
        // when it is next scheduled: the registers still hold the arguments.
        frame.rip -= 2;
        frame.rax = number;
        reschedule = true;
        s.tasks[i].restart_syscall = true;
    } else {
        frame.rax = result.unwrap_or_else(|error| error) as u64;
    }
    // A call can end its own process as a side effect (SIGPIPE with the default
    // disposition, raised from a write). The task must not return to ring 3: it
    // would run on, and its next `exit` would overwrite the signal's status.
    if matches!(s.tasks[i].state, State::Terminated(_)) {
        reschedule = true;
    }
    // When the trap already reschedules, `switch` delivers for whichever task
    // is chosen (possibly this one); otherwise the return path delivers here.
    if !reschedule && matches!(signal::deliver(&mut s, i, frame), signal::Delivery::Fatal) {
        reschedule = true;
    }
    // Timed before any switch: the section covers the kernel work this call
    // did, not the time the task then waited for the CPU or for the disk.
    // The fourth argument is still intact: only the return register is set.
    let ended = crate::latency::now();
    crate::latency::note_syscall(number, started, ended, s.tasks[i].pid, frame.r10);
    if reschedule {
        s.switch(frame, false);
    }
    // A synchronous revocation must happen after the scheduler lock is
    // released: an AP spinning on that lock cannot service a TLB IPI while the
    // publisher waits with interrupts disabled. These calls change live user
    // mappings and return directly without rescheduling; the barrier below
    // therefore completes before the syscall returns to Ring 3.
    let barrier =
        !reschedule && crate::arch::smp::online_count() > 1 && mapping_changed && matches!(number, 15 | 43..=45 | 90..=92 | 111 | 123);
    // A single-page mprotect/munmap/madvise changes exactly one leaf. Publish
    // that virtual address so remote CPUs can use `invlpg` instead of dropping
    // every resident user translation with a CR3 reload. Ranges and the
    // mmap/surface paths keep the full-address-space barrier: they can replace
    // or remove several leaves, and their callers do not carry a per-page list
    // to the post-syscall barrier. `rsi` holds the length argument in all three
    // syscalls and is still intact when the scheduler lock is released.
    // A single-page success can only refer to the lower canonical user half;
    // anything else takes the safe full-address-space flush.
    let barrier_addr =
        if matches!(number, 90 | 91 | 111) && frame.rsi == 4096 && frame.rdi < 0x0000_8000_0000_0000 { frame.rdi } else { 0 };
    drop(s);
    if barrier {
        let online = crate::arch::smp::online_count() as usize;
        let acknowledged = crate::arch::smp::shootdown(barrier_addr);
        if acknowledged + 1 < online {
            // Never pretend a remote revocation completed when a CPU did not
            // answer. The frames remain deferred for the next timer attempt.
            crate::arch::smp::mark_tlb_dirty();
            crate::log::warn!(
                "process",
                "live TLB barrier after syscall {number} on cpu={} active={}: only {acknowledged}/{} AP(s) acknowledged",
                crate::arch::smp::cpu_index(),
                crate::arch::smp::tlb_active(crate::arch::smp::cpu_index()),
                online - 1
            );
        }
    }
}

/// `MADVISE(addr, length, advice)`. Only the advices that change real kernel
/// state are accepted: `MADV_DONTNEED` discards committed private pages of a
/// dynamic mapping while keeping the reservation, which is what a JavaScript
/// engine needs to hand freed nursery memory back without unmapping it. The
/// pure hints are accepted as no-ops; `MADV_FREE`'s lazy semantics are not
/// implemented and are refused rather than silently made destructive.
fn madvise_call(s: &mut Scheduler, leader: usize, addr: u64, length: u64, advice: u64) -> Result<i64, i64> {
    use stoat_protocol::abi::{advice as adv, errno};
    const PAGE: u64 = 4096;
    if length == 0 || !addr.is_multiple_of(PAGE) || !length.is_multiple_of(PAGE) {
        return Err(errno::EINVAL);
    }
    match advice {
        adv::MADV_NORMAL | adv::MADV_RANDOM | adv::MADV_SEQUENTIAL | adv::MADV_WILLNEED => Ok(0),
        adv::MADV_DONTNEED => {
            let space = s.tasks[leader].space.as_mut().ok_or(errno::EINVAL)?;
            space.discard(addr, length / PAGE).map(|()| 0).map_err(|_| errno::EINVAL)
        }
        adv::MADV_FREE => Err(errno::EOPNOTSUPP),
        _ => Err(errno::EINVAL),
    }
}

/// `SANDBOX_INFO(info, 64, root_buffer, root_capacity)`: reports the caller's
/// class, quota and root. Returns the root path length (no terminator).
fn sandbox_info_call(s: &Scheduler, leader: usize, info_ptr: u64, info_len: u64, root_ptr: u64, root_capacity: u64) -> Result<i64, i64> {
    use stoat_protocol::abi::{self, SANDBOX_INFO_BYTES, SandboxInfo, sandbox_flag};
    if info_len != SANDBOX_INFO_BYTES as u64 || root_capacity > abi::SANDBOX_ROOT_MAX as u64 {
        return Err(abi::errno::EINVAL);
    }
    let space = s.tasks[leader].space.as_ref().ok_or(abi::errno::EFAULT)?;
    if !space.validate(info_ptr, SANDBOX_INFO_BYTES, true) {
        return Err(abi::errno::EFAULT);
    }
    if root_capacity != 0 && (root_ptr == 0 || !space.validate(root_ptr, root_capacity as usize, true)) {
        return Err(abi::errno::EFAULT);
    }
    let task = &s.tasks[leader];
    let (class, flags, frame_limit, thread_limit, root) = match &task.sandbox {
        Some(policy) => (abi::SANDBOX_RESTRICTED, policy.flags(), policy.frame_limit, policy.thread_limit as u64, policy.root.as_str()),
        None => (
            abi::SANDBOX_TRUSTED,
            sandbox_flag::MAY_SPAWN | sandbox_flag::MAY_READ_SYSTEM_INFO | sandbox_flag::MAY_USE_WINDOW,
            u64::MAX,
            MAX_THREADS_PER_PROCESS as u64,
            "",
        ),
    };
    let info = SandboxInfo {
        class,
        flags,
        frame_limit,
        frames_committed: task.space.as_ref().map_or(0, AddressSpace::committed_frames),
        thread_limit,
        live_threads: task.live_threads as u64,
        root_bytes: root.len() as u64,
        reserved: 0,
    };
    let bytes = info.to_bytes();
    s.tasks[leader].space.as_ref().unwrap().copy_out(info_ptr, &bytes).map_err(|_| abi::errno::EFAULT)?;
    let written = (root.len() as u64).min(root_capacity);
    if written != 0 {
        s.tasks[leader].space.as_ref().unwrap().copy_out(root_ptr, &root.as_bytes()[..written as usize]).map_err(|_| abi::errno::EFAULT)?;
    }
    Ok(root.len() as i64)
}

/// `RANDOM_INFO(info, 64)`.
fn random_info_call(s: &Scheduler, info_ptr: u64, info_len: u64) -> Result<i64, i64> {
    use stoat_protocol::abi::{RANDOM_INFO_BYTES, errno};
    if info_len != RANDOM_INFO_BYTES as u64 {
        return Err(errno::EINVAL);
    }
    user_output(s, info_ptr, info_len, &crate::random::info().to_bytes()).map(|_| 0)
}

/// The wait-queue event used by `WAIT4(-1, ...)`: no real PID can equal it.
const ANY_CHILD: u64 = u64::MAX;
/// `WAIT4`'s per-child event. It is deliberately distinct from a bare PID: the
/// legacy `WAIT` (13) reports its result in `rax`, while `WAIT4` re-executes so
/// it can collect a POSIX status, and one wake-up path must not do the other's
/// job.
const WAIT4_EVENT_BASE: u64 = 1 << 62;

/// `WAIT4(pid, status_ptr, options, reserved)`: collects one child.
///
/// `pid > 0` waits for that child, `pid <= 0` for any child. `WNOHANG` returns 0
/// when nothing has finished instead of blocking. The returned status uses the
/// POSIX encoding: `code << 8` for a normal exit, the signal number for a
/// process the kernel ended with a signal.
fn wait4_call(s: &mut Scheduler, i: usize, leader: usize, a: [u64; 4], flow: &mut posix::Flow) -> Result<i64, i64> {
    use stoat_protocol::abi::{self, errno};
    let pid = a[0] as i64;
    let options = a[2];
    if a[3] != 0 || options & !abi::WNOHANG != 0 {
        return Err(errno::EINVAL);
    }
    if a[1] != 0 {
        let space = s.tasks[leader].space.as_ref().ok_or(errno::EFAULT)?;
        if !space.validate(a[1], 4, true) {
            return Err(errno::EFAULT);
        }
    }
    let parent = s.tasks[leader].pid;
    let matches = |task: &Task| task.leader && task.parent == parent && (pid <= 0 || task.pid == pid as u64);
    // A child that was already collected is not a child any more: `waited`
    // keeps its terminated slot only so no later process can reuse its PID.
    // This also covers the no-children case for `pid <= 0`, which POSIX makes
    // an immediate ECHILD (both blocking and WNOHANG); without it `wait(-1)`
    // with no children slept on an event nothing could ever raise.
    if !s.tasks.iter().any(|t| matches(t) && !t.waited) {
        return Err(errno::ECHILD);
    }
    let found = s.tasks.iter().position(|t| matches(t) && matches!(t.state, State::Terminated(_)) && !t.waited);
    if let Some(index) = found {
        let status = match s.tasks[index].state {
            State::Terminated(status) => status,
            _ => unreachable!(),
        };
        let wait_signal = s.tasks[index].wait_signal;
        let child = s.tasks[index].pid;
        // The status must reach user memory before the child is marked
        // collected: a failed copy would otherwise lose the only copy of the
        // status and make every retry report ECHILD.
        write_wait_status(s, leader, a[1], encode_wait_status(status, wait_signal))?;
        s.tasks[index].waited = true;
        return Ok(child as i64);
    }
    if options & abi::WNOHANG != 0 {
        return Ok(0);
    }
    // Blocking: a specific PID has its own queue event and ANY_CHILD wakes on
    // any child's exit. The exit path re-executes this call so the collection
    // logic above runs against fresh state.
    let event = if pid > 0 { WAIT4_EVENT_BASE + pid as u64 } else { ANY_CHILD };
    s.waiters.wait(i as u64, event).map_err(|_| errno::EAGAIN)?;
    s.tasks[i].state = State::Waiting(event);
    flow.restart = true;
    Err(DEFERRED)
}

fn write_wait_status(s: &Scheduler, leader: usize, ptr: u64, status: i32) -> Result<(), i64> {
    if ptr == 0 {
        return Ok(());
    }
    let bytes = status.to_le_bytes();
    s.tasks[leader].space.as_ref().ok_or(-14i64)?.copy_out(ptr, &bytes).map_err(|_| -14i64)
}

/// Encodes a collected child's termination the way POSIX callers expect. The
/// kernel records the signal that ended the process separately from the
/// historical `128 + signal` exit status, so `exit(134)` and a SIGABRT death
/// cannot be confused.
fn encode_wait_status(raw: i64, wait_signal: Option<u32>) -> i32 {
    match wait_signal {
        Some(signal) => stoat_protocol::abi::wait_status_signal(signal as i32),
        None => stoat_protocol::abi::wait_status_exit(raw.clamp(0, 255) as i32),
    }
}

/// `GETRANDOM(buffer, length, flags)`: fills the buffer with secure random
/// bytes. At most [`crate::random::MAX_REQUEST`] bytes per call, no flags;
/// `EAGAIN` if the generator has not been seeded.
/// Bytes reported by `AUDIO_INFO`. The C header mirrors this layout.
const AUDIO_INFO_BYTES: u64 = 8 * 4;

fn audio_info_call(s: &Scheduler, buffer: u64, length: u64) -> Result<i64, i64> {
    if length != AUDIO_INFO_BYTES {
        return Err(-22);
    }
    let info = crate::audio::info();
    let word = |value: u32| value.to_le_bytes();
    let mut out = [0u8; AUDIO_INFO_BYTES as usize];
    out[0..4].copy_from_slice(&word(info.present as u32));
    out[4..8].copy_from_slice(&word(info.rate));
    out[8..12].copy_from_slice(&word(info.channels));
    out[12..16].copy_from_slice(&word(info.volume));
    out[16..20].copy_from_slice(&word(info.muted as u32));
    out[20..24].copy_from_slice(&word(info.queued_frames as u32));
    let played = info.played_frames.min(u32::MAX as u64) as u32;
    out[24..28].copy_from_slice(&word(played));
    let starved = info.starved_frames.min(u32::MAX as u64) as u32;
    out[28..32].copy_from_slice(&word(starved));
    user_output(s, buffer, length, &out).map(|_| length as i64)
}

fn audio_write_call(s: &Scheduler, buffer: u64, length: u64) -> Result<i64, i64> {
    if length == 0 || length > crate::audio::MAX_REQUEST as u64 {
        return Err(-22);
    }
    if !length.is_multiple_of(crate::audio::FRAME_BYTES as u64) {
        return Err(-22);
    }
    if !crate::audio::present() {
        return Err(-19);
    }
    // Never fetch more than the ring can take (TIG-SEC-034): otherwise a caller
    // that keeps writing to a full ring still pays a 16 KiB heap allocation and
    // user copy per call, which an unprivileged process can force indefinitely.
    // The answer is the short write the contract already gives; the mixer
    // re-checks the space it actually has, so a race stays correct.
    let room = (crate::audio::space() as u64) & !(crate::audio::FRAME_BYTES as u64 - 1);
    if room == 0 {
        return Ok(0);
    }
    let length = length.min(room);
    let samples = user_bytes(s, buffer, length)?;
    // A short write is the contract: the caller keeps the rest and tries again
    // once the device has drained some of the ring.
    Ok(crate::audio::write(&samples) as i64)
}

fn audio_control_call(volume: u64, mute: u64) -> Result<i64, i64> {
    if !crate::audio::present() {
        return Err(-19);
    }
    // Validate both arguments before applying either: a refused call must leave
    // the output exactly as it found it, not with half of the request applied
    // (TIG-SEC-033).
    if (volume != u64::MAX && volume > 100) || (mute != u64::MAX && mute > 1) {
        return Err(-22);
    }
    if volume != u64::MAX {
        crate::audio::set_volume(volume as u32);
    }
    if mute != u64::MAX {
        crate::audio::set_muted(mute == 1);
    }
    let state = (crate::audio::volume() | (crate::audio::muted() as u32) << 8) as i64;
    Ok(state)
}

fn random_call(s: &mut Scheduler, buffer: u64, length: u64, flags: u64) -> Result<i64, i64> {
    if flags != 0 || length == 0 || length > crate::random::MAX_REQUEST as u64 {
        return Err(-22);
    }
    let mut bytes = [0u8; crate::random::MAX_REQUEST];
    let bytes = &mut bytes[..length as usize];
    crate::random::fill(bytes)?;
    user_output(s, buffer, length, bytes).map(|_| length as i64)
}

/// Runs only in the desktop task: frees inactive spaces outside IRQ context.
/// The address spaces are removed under the scheduler lock but dropped after
/// it is released: freeing thousands of frames with interrupts disabled was
/// one of the longest interrupt-off sections in the system.
pub fn housekeeping() {
    if !ENABLED.load(Ordering::Acquire) {
        return;
    }
    // The desktop task is the system's idle loop: polling the NIC here costs
    // a few atomic loads when there is no traffic and keeps TCP timers moving.
    #[cfg(feature = "bench")]
    let net_started = crate::time::tsc_now();
    crate::net::poll();
    #[cfg(feature = "bench")]
    crate::bench::note_net(crate::time::tsc_now().saturating_sub(net_started) / crate::time::tsc_per_us().max(1));
    loop {
        let next = {
            let mut s = SCHEDULER.expect("scheduler").lock();
            assert_eq!(s.current(), 0);
            let Some(pid) = s
                .tasks
                .iter()
                .filter(|t| t.leader && matches!(t.state, State::Terminated(_)) && t.space.is_some())
                .map(|t| t.pid)
                .find(|&pid| !s.group_alive(pid))
            else {
                break;
            };
            // The owner check above must hold when the space is detached, not
            // only when the group was selected. Otherwise a CPU that has not
            // yet switched away can still walk freed page tables.
            assert!(s.tasks.iter().all(|t| !(t.user && t.pid == pid && t.runner.is_some())));
            let Some(t) = s.tasks.iter_mut().find(|t| t.leader && t.pid == pid) else { break };
            let space = t.space.take().expect("space checked above");
            let frames = space.frame_count();
            t.freed_frames = frames;
            let pid = t.pid;
            let name = t.name.clone();
            for thread in s.tasks.iter_mut().filter(|thread| thread.user && thread.pid == pid) {
                thread.stack = None;
                thread.tls = None;
                thread.thread_slots = 0;
            }
            (space, frames, pid, name)
        };
        let (space, frames, pid, name) = next;
        // The scheduler lock proves every CPU has left this CR3, but a CPU can
        // retain user TLB entries after the last write. Flush them before any
        // page-table frame is returned to the allocator. If an AP does not
        // acknowledge, leaking the space is safer than reuse under a stale
        // translation.
        let online = crate::arch::smp::online_count() as usize;
        let acknowledged = crate::arch::smp::shootdown(0);
        if online > 1 && acknowledged + 1 < online {
            crate::log::error!("process", "reap pid={pid} deferred: only {acknowledged}/{} AP(s) acknowledged the TLB barrier", online - 1);
            core::mem::forget(space);
            continue;
        }
        let before = crate::memory::frames::stats().free_frames;
        drop(space);
        // This runs with interrupts enabled now, so another task can allocate
        // frames between the two readings. The per-space count above is the
        // figure that does not depend on concurrent allocator activity; the
        // frame allocator's own unit tests verify its accounting.
        let after = crate::memory::frames::stats().free_frames;
        crate::log::info!("process", "reaped pid={pid} {name} freed_frames={frames} free_before={before} free_after={after}");
    }
    // Address spaces replaced by EXECVE. The CPU left each of them when it
    // switched to this task, so they can be freed here without the scheduler
    // lock and without touching a live CR3.
    let retired = core::mem::take(&mut SCHEDULER.expect("scheduler").lock().retired);
    let retired_frames: usize = retired.iter().map(AddressSpace::frame_count).sum();
    let online = crate::arch::smp::online_count() as usize;
    let acknowledged = crate::arch::smp::shootdown(0);
    if online > 1 && acknowledged + 1 < online {
        crate::log::error!(
            "process",
            "releasing {retired_frames} replaced exec frames deferred: only {acknowledged}/{} AP(s) acknowledged the TLB barrier",
            online - 1
        );
        core::mem::forget(retired);
    } else {
        drop(retired);
    }
    if retired_frames != 0 {
        crate::log::info!("process", "released {retired_frames} frames of replaced exec images");
    }
    let mut s = SCHEDULER.expect("scheduler").lock();
    if !s.verified {
        let passed = ["worker-a", "worker-b", "syscall-test"]
            .iter()
            .all(|name| s.tasks.iter().any(|t| &t.name == name && t.state == State::Terminated(0) && t.freed_frames > 0));
        let contained = s.tasks.iter().any(|t| t.name == "fault-test" && t.fault_vector == Some(14) && t.freed_frames > 0);
        let gui = s.tasks.iter().any(|t| t.name == "stoat-status" && t.gui_updates > 0);
        let platform = s.tasks.iter().any(|t| t.name == "platform-demo" && t.state == State::Terminated(0) && t.freed_frames > 0);
        let a = s.tasks.iter().find(|t| t.name == "worker-a").map_or(0, |t| t.preemptions);
        let b = s.tasks.iter().find(|t| t.name == "worker-b").map_or(0, |t| t.preemptions);
        // The criterion lives in stoat-util, where its unit tests record why it is not "at least two
        // each and within 2x": the counts depend on the timer ticks the host delivers.
        let verdict = stoat_util::selftest::preemption_verdict(a, b);
        if passed && contained && gui && platform && verdict.passed() {
            s.verified = true;
            crate::log::info!("selftest", "preemption fairness: worker-a={a} worker-b={b} ({})", verdict.describe());
            crate::log::info!(
                "selftest",
                "userspace: verified (Ring3, syscall validation, timer preemption, fault containment, frame cleanup, graphical IPC, threads/TLS)"
            );
        } else if crate::time::uptime_ms() > SELFTEST_DIAGNOSTIC_AFTER_MS && !SELFTEST_DIAGNOSED.swap(true, Ordering::Relaxed) {
            // The check is evaluated each time the desktop task runs housekeeping, so by now every
            // input to it is final or genuinely missing. Say which one, with the clock state, so a
            // missing "userspace: verified" can be told apart from a stalled guest (docs/BOOT_SELFTEST.md).
            let state = |name: &str| s.tasks.iter().find(|t| t.name == name).map(|t| (t.state, t.preemptions, t.freed_frames));
            crate::log::warn!(
                "selftest",
                "userspace not verified after {} ms: workers_ok={passed} fault_contained={contained} gui={gui} platform={platform} \
                 preemption={:?} worker-a={:?} worker-b={:?} syscall-test={:?} ticks={} tick_hz={} lost_tick_us={} tsc_is_clock={}",
                crate::time::uptime_ms(),
                verdict,
                state("worker-a"),
                state("worker-b"),
                state("syscall-test"),
                crate::time::ticks(),
                crate::time::tick_hz(),
                crate::time::lost_tick_micros(),
                crate::time::tsc_is_clock()
            );
        }
    }
}

/// Guest time after which a boot that has not passed its userspace self-test says why.
const SELFTEST_DIAGNOSTIC_AFTER_MS: u64 = 20_000;
static SELFTEST_DIAGNOSED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Monotonic count of context switches. A measurement that spans a frame or a
/// system call compares two readings to tell its own work from another task's.
static CONTEXT_SWITCHES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// Whether the single desktop task is executing on each CPU. The allocator
/// reads this without the scheduler lock to tell a desktop repaint's own
/// allocations from another task allocating while it was preempted.
static DESKTOP_ACTIVE: [AtomicBool; crate::arch::smp::MAX_CPUS] = [const { AtomicBool::new(false) }; crate::arch::smp::MAX_CPUS];

pub fn context_switches() -> u64 {
    CONTEXT_SWITCHES.load(Ordering::Relaxed)
}

/// CPU microseconds consumed by the calling process group. Time spent while
/// the task is not on a CPU is excluded, so a wall-clock stall can be split
/// into running work and host scheduling.
#[cfg(feature = "legacy-desktop")]
pub fn cpu_time_us() -> u64 {
    let Some(scheduler) = SCHEDULER.get() else { return 0 };
    let s = scheduler.lock();
    let task = &s.tasks[s.current()];
    let now = time::uptime_us();
    task.cpu_us.saturating_add(if task.runner.is_some() { now.saturating_sub(task.loaded_us) } else { 0 })
}

/// Whether the kernel's single desktop task (task index zero) is executing.
/// The allocator uses this to attribute allocations between snapshot points to
/// the shell repaint that made them, rather than to another task that ran while
/// the desktop was preempted.
pub fn desktop_task_active() -> bool {
    DESKTOP_ACTIVE[crate::arch::smp::cpu_index()].load(Ordering::Relaxed)
}

#[cfg(feature = "legacy-desktop")]
pub fn gui_snapshot() -> Vec<(u64, String)> {
    SCHEDULER
        .get()
        .map(|s| {
            s.lock()
                .tasks
                .iter()
                .filter(|t| t.leader && !t.gui.is_empty() && !matches!(t.state, State::Terminated(_)))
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
        .map(|s| {
            s.tasks
                .iter()
                .filter(|t| t.leader)
                .filter_map(|t| t.space.as_ref().map(|space| (t.pid, t.name.clone(), space.frame_count())))
                .collect()
        })
        .unwrap_or_default()
}

/// Open descriptions and pipes, for `/sys/files`. Best effort like
/// [`frames_by_task`]: a caller that already holds the scheduler lock gets a
/// placeholder instead of a deadlock.
static KT_COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn kt_work_0() {
    KT_COUNTS[0].fetch_add(1, Ordering::SeqCst);
    ksched::sleep_kernel_ms(5);
    KT_COUNTS[0].fetch_add(1, Ordering::SeqCst);
}

fn kt_work_1() {
    KT_COUNTS[1].fetch_add(1, Ordering::SeqCst);
    ksched::sleep_kernel_ms(2);
    KT_COUNTS[1].fetch_add(1, Ordering::SeqCst);
}

fn kt_work_reuse() {
    KT_COUNTS[2].fetch_add(1, Ordering::SeqCst);
}

/// Boot self-test of the general kernel-thread pool: two threads start, sleep,
/// wake, return and are joined; a retired slot is then reused. It also proves
/// the guarded stacks are registered with the page-fault diagnostics. Running
/// at boot means a regression fails loudly rather than surfacing later as a
/// mysterious hang inside a driver.
pub fn kernel_thread_selftest() {
    let first = spawn_worker("ktest-a", kt_work_0).expect("kernel-thread pool exhausted at boot");
    let second = spawn_worker("ktest-b", kt_work_1).expect("kernel-thread pool exhausted at boot");
    assert!(join_worker(first, 3_000), "kernel thread ktest-a did not finish");
    assert!(join_worker(second, 3_000), "kernel thread ktest-b did not finish");
    assert_eq!(KT_COUNTS[0].load(Ordering::SeqCst), 2, "ktest-a did not sleep and resume");
    assert_eq!(KT_COUNTS[1].load(Ordering::SeqCst), 2, "ktest-b did not sleep and resume");
    for slot in 0..MAX_KERNEL_WORKERS {
        let guard = crate::arch::stack::thread_stack(slot).expect("thread stack pool").guard_base();
        assert!(crate::arch::stack::is_guard_page(guard), "kernel thread stack {slot} has no registered guard page");
    }
    let reused = spawn_worker("ktest-reuse", kt_work_reuse).expect("retired kernel-thread slot was not reusable");
    assert!(join_worker(reused, 3_000), "reused kernel thread did not finish");
    assert_eq!(KT_COUNTS[2].load(Ordering::SeqCst), 1);
    crate::log::info!(
        "selftest",
        "kernel threads: ok (spawn, sleep/wake, exit, join and slot reuse on {} guarded stacks)",
        MAX_KERNEL_WORKERS
    );
    crate::sysinfo::record_selftest("kernel-threads", "spawn, sleep/wake, exit, join and slot reuse on guarded static stacks");
}

/// One line per live process and its kernel-enforced class, for `/sys/sandbox`.
/// A test can therefore verify confinement by reading the same state the kernel
/// uses, instead of trusting a log line from the application under test.
pub fn sandbox_text() -> String {
    let Some(s) = SCHEDULER.get().and_then(|s| s.try_lock()) else {
        return "unavailable\n".to_string();
    };
    let mut text = String::from("PID CLASS ROOT FRAMES LIMIT THREADS TREE\n");
    for task in s.tasks.iter().filter(|t| t.leader && t.space.is_some() && !matches!(t.state, State::Terminated(_))) {
        let space = task.space.as_ref().unwrap();
        match &task.sandbox {
            Some(policy) => {
                text += &format!(
                    "{} restricted {} {} {} {} {} {}/{}\n",
                    task.pid,
                    policy.root,
                    space.committed_frames(),
                    space.frame_quota(),
                    task.live_threads,
                    policy.thread_limit,
                    policy.tree.live(),
                    policy.tree.limit()
                )
            }
            None => text += &format!("{} trusted - {} - {} - -\n", task.pid, space.committed_frames(), task.live_threads),
        }
    }
    text
}

pub fn files_text() -> String {
    let Some(s) = SCHEDULER.get().and_then(|s| s.try_lock()) else {
        return "unavailable
"
        .to_string();
    };
    let (objects, bytes, peak, created) = crate::memory::shm::stats();
    format!(
        "descriptions={}
description_limit={}
pipes={}
pipe_limit={}
process_descriptor_limit={}
shm_objects={objects}
shm_bytes={bytes}
shm_peak_bytes={peak}
shm_objects_created={created}
",
        s.files.live(),
        stoat_fd::MAX_DESCRIPTIONS,
        s.files.pipes_live(),
        stoat_fd::MAX_PIPES,
        stoat_fd::MAX_FDS
    )
}

pub fn snapshot() -> String {
    let Some(s) = SCHEDULER.get() else {
        return "scheduler starting\n".to_string();
    };
    let s = s.lock();
    let mut text = "PID TID PPID STATE       SWITCH PREEMPT FRAMES NAME\n".to_string();
    for t in &s.tasks {
        if !t.user {
            continue;
        }
        text += &format!(
            "{} {} {} {:?} {} {} {} {}\n",
            t.pid,
            t.tid,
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
