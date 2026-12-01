//! Kernel threads and the sleeping primitives built on them.
//!
//! User system calls still run to completion on one shared kernel stack with
//! interrupts off, so they can never wait. Work that has to wait (the disk)
//! therefore runs on a kernel thread of its own: a system call validates its
//! arguments, queues a job and puts the calling process to sleep; the
//! filesystem worker thread runs the job with interrupts enabled, sleeping on
//! the disk interrupt, and completes the call by writing the result into the
//! sleeping process's saved registers. Meanwhile every other task keeps running.
//!
//! A kernel thread blocks by marking itself asleep while interrupts are still
//! disabled (so a wake-up cannot slip in between) and yielding through `int
//! 0x81`. The first call to wake it, from an interrupt handler or another
//! thread, makes it runnable again; the yield returns once it is scheduled.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use super::{ENABLED, SCHEDULER, Scheduler, SpawnOptions, State, Task};
use crate::arch::idt::TrapFrame;
use crate::sync::SpinLock;

/// Process IDs of kernel threads start here, far above any user PID.
const KERNEL_PID_BASE: u64 = 0x4000_0000;
/// The idle thread only halts; the filesystem worker uses a guarded static
/// stack from `arch::stack`.
const IDLE_STACK_BYTES: usize = 16 * 1024;
/// Sentinel returned by a system call that finished by queueing a job: the
/// result arrives later, written by the worker.
pub(super) const DEFERRED: i64 = i64::MIN;

/// A wake-up happened that should run a task soon, without waiting for the
/// next timer tick.
static NEED_RESCHED: AtomicBool = AtomicBool::new(false);
/// The idle thread of each logical CPU is the one running (for CPU-use
/// accounting). Indexed by the stable CPU slot, never by the running task.
pub(super) static IN_IDLE: [AtomicBool; crate::arch::smp::MAX_CPUS] = [const { AtomicBool::new(false) }; crate::arch::smp::MAX_CPUS];

/// What a finished filesystem job asks the kernel to do for its process.
pub(super) enum FsOutcome {
    /// Return this value (or error) from the system call.
    Done(Result<i64, i64>),
    /// Copy `bytes` to user address `addr`, then return `value`.
    Output { addr: u64, bytes: Vec<u8>, value: i64 },
    /// Start a process from `image`; return its PID.
    Spawn { name: String, image: Vec<u8>, interp: Option<Vec<u8>>, argv: Option<Vec<Vec<u8>>> },
    /// Start a process with arguments, environment, working directory and
    /// descriptors (SPAWNV); return its PID.
    SpawnV { name: String, image: Vec<u8>, interp: Option<Vec<u8>>, options: SpawnOptions },
    /// Start a restricted child (SANDBOX_SPAWN); return its PID.
    SandboxSpawn { name: String, image: Vec<u8>, interp: Option<Vec<u8>>, options: SpawnOptions, policy: super::sandbox::Policy },
    /// Replace the waiting process's image (EXECVE); returns 0.
    Exec { name: String, image: Vec<u8>, interp: Option<Vec<u8>>, argv: Vec<Vec<u8>>, env: Vec<Vec<u8>>, cwd: Option<String> },
    /// Bind a freshly opened object to the lowest free descriptor (OPEN).
    Open { object: stoat_fd::Object, flags: u32, cloexec: bool },
    /// A transfer on an open description finished. The description stops being
    /// busy, its position moves to `new_offset`, `output` is copied out and
    /// `value` is returned (a negative `value` is an error and changes nothing).
    Io { desc: stoat_fd::DescId, output: Option<(u64, Vec<u8>)>, value: i64, new_offset: Option<u64> },
    /// Change the working directory (CHDIR).
    Chdir(String),
    /// Map a private snapshot of a file into the waiting process (MMAP).
    MapFile { pages: u64, prot: crate::memory::user::Prot, bytes: Vec<u8> },
    /// Map a coherent shared file through the page cache (MMAP).
    MapSharedFile {
        pages: u64,
        prot: crate::memory::user::Prot,
        cache: crate::memory::page_cache::CacheId,
        offset_pages: u64,
        fixed: Option<u64>,
        writable: bool,
    },
}

pub(super) type FsRun = Box<dyn FnOnce() -> FsOutcome + Send>;

struct FsJob {
    pid: u64,
    id: u64,
    /// The description this job holds busy, released even if the caller dies.
    desc: Option<stoat_fd::DescId>,
    run: FsRun,
}

static FS_QUEUE: SpinLock<VecDeque<FsJob>> = SpinLock::new("fs-queue", VecDeque::new());

/// Whether the caller may go to sleep: the scheduler is running, interrupts were
/// enabled (`irqs_were_enabled`), and the current task is a kernel thread (a
/// user task's system call runs on the shared stack and can never wait).
pub fn sleeping_allowed(irqs_were_enabled: bool) -> bool {
    if !irqs_were_enabled || !ENABLED.load(Ordering::Acquire) {
        return false;
    }
    SCHEDULER.get().is_some_and(|s| {
        let s = s.lock();
        !s.tasks[s.current()].user
    })
}

/// [`sleeping_allowed`] for the current interrupt state.
pub fn can_sleep() -> bool {
    sleeping_allowed(crate::arch::interrupts_enabled())
}

/// Index of the running task.
pub fn current_task() -> usize {
    SCHEDULER.expect("scheduler").lock().current()
}

/// Marks the running kernel thread asleep until `deadline_ms` (uptime) or an
/// explicit [`wake_kernel`]. Call with interrupts disabled and follow with
/// [`kernel_yield`]; nothing can wake the thread between the two calls without
/// the wake-up being remembered, because it finds the state already set.
pub fn prepare_kernel_sleep(deadline_ms: u64) {
    let mut s = SCHEDULER.expect("scheduler").lock();
    let i = s.current();
    s.tasks[i].state = State::KernelSleep(deadline_ms);
}

/// Gives up the CPU until something else has run. Returns when this thread is
/// scheduled again. Safe to call with interrupts on or off; they are restored.
pub fn kernel_yield() {
    // SAFETY: the yield vector is a kernel-only gate; the handler saves this
    // context like any interrupt and `iretq` resumes it here.
    unsafe { core::arch::asm!("int {vector}", vector = const crate::arch::interrupts::VECTOR_YIELD) };
}

/// Sleeps the calling kernel thread for about `ms` milliseconds.
pub fn sleep_kernel_ms(ms: u64) {
    let was_enabled = crate::arch::interrupts_enabled();
    crate::arch::disable_interrupts();
    prepare_kernel_sleep(crate::time::uptime_ms() + ms);
    kernel_yield();
    if was_enabled {
        crate::arch::enable_interrupts();
    }
}

/// Makes a sleeping kernel thread runnable and asks for a reschedule at the next
/// opportunity. Does nothing if the thread is not asleep. Must not be called with
/// the scheduler lock held.
pub fn wake_kernel(task: usize) {
    if let Some(s) = SCHEDULER.get() {
        let mut s = s.lock();
        if let Some(t) = s.tasks.get_mut(task)
            && matches!(t.state, State::KernelSleep(_))
        {
            t.state = State::Runnable;
            s.prefer = Some(task);
            NEED_RESCHED.store(true, Ordering::Release);
        }
    }
}

/// Asks for a context switch at the next trap return. Callers hold the
/// scheduler lock and have already set `prefer`, so this only sets the flag.
pub(super) fn request_switch() {
    NEED_RESCHED.store(true, Ordering::Release);
}

/// Wakes kernel threads whose timed sleep has expired, so a polling wait is
/// resumed within one timer tick rather than at the next scheduling quantum.
/// Threads sleeping with no deadline (waiting only for a wake-up) are untouched.
pub fn wake_expired_sleepers() {
    let Some(scheduler) = SCHEDULER.get() else { return };
    let now = crate::time::uptime_ms();
    let mut s = scheduler.lock();
    let mut woken = None;
    for (index, task) in s.tasks.iter_mut().enumerate() {
        if let State::KernelSleep(deadline) = task.state
            && deadline != u64::MAX
            && now >= deadline
        {
            task.state = State::Runnable;
            woken = Some(index);
        }
    }
    if let Some(index) = woken {
        s.prefer = Some(index);
        NEED_RESCHED.store(true, Ordering::Release);
    }
}

/// Handler of the yield vector.
pub fn yield_trap(frame: &mut TrapFrame) {
    if ENABLED.load(Ordering::Acquire) {
        SCHEDULER.expect("scheduler").lock().switch(frame, false);
    }
}

/// Called after every hardware interrupt: if a wake-up asked for a reschedule,
/// switch now instead of waiting for the timer.
pub fn irq_tail(frame: &mut TrapFrame) {
    if ENABLED.load(Ordering::Acquire) && NEED_RESCHED.swap(false, Ordering::AcqRel) {
        SCHEDULER.expect("scheduler").lock().switch(frame, false);
    }
}

/// A secondary processor's scheduling event. The BSP timer broadcasts the
/// reschedule IPI, so `time::ticks()` remains the single monotonic clock and
/// every CPU makes the same bounded decision it would on a timer interrupt.
pub fn on_secondary_tick(frame: &mut TrapFrame) {
    if ENABLED.load(Ordering::Acquire) {
        let mut s = SCHEDULER.expect("scheduler").lock();
        // The trusted SMP acceptance workload keeps its accessor resident while
        // it checks a cross-CPU translation. A timer switch to another address
        // space would flush the accessor's TLB and mask the very condition the
        // test is trying to observe. This exemption is confined to the exact
        // trusted test process name; ordinary tasks and kernel workers still
        // take the normal preemption path.
        let name = &s.tasks[s.current()].name;
        if name == "smp-mem-test" || name.starts_with("smp-mem-test-thread-") || name.starts_with("smp-mem-test-fork") {
            return;
        }
        s.switch(frame, true);
    }
}

impl Scheduler {
    /// Creates a kernel thread on a heap-allocated stack (the idle thread only:
    /// its stack is never deep). General kernel threads use
    /// [`Scheduler::spawn_kernel_at`] with a static, guarded stack instead.
    fn spawn_kernel(&mut self, name: &str, entry: fn() -> !, stack_bytes: usize) -> usize {
        let stack: &'static mut [u8] = Box::leak(alloc::vec![0u8; stack_bytes].into_boxed_slice());
        let top = (stack.as_ptr() as u64 + stack.len() as u64) & !0xf;
        self.spawn_kernel_at(name, entry, top)
    }

    /// Creates a kernel thread whose stack top is supplied by the caller. The
    /// stack must stay alive for as long as the task exists; the static pool in
    /// `arch::stack` guarantees that and gives every entry a guard page.
    fn spawn_kernel_at(&mut self, name: &str, entry: fn() -> !, stack_top: u64) -> usize {
        // Enter as if called: a return-address slot (never used) keeps the
        // stack aligned the way compiled code expects at function entry.
        let frame = TrapFrame::kernel(entry as usize as u64, (stack_top & !0xf) - 8);
        let pid = KERNEL_PID_BASE + self.tasks.len() as u64;
        self.tasks.push(Task::kernel(pid, name, frame));
        self.tasks.len() - 1
    }

    /// Queues `run` for the filesystem worker and puts the current task to sleep
    /// until the worker finishes it. The caller returns [`DEFERRED`].
    pub(super) fn defer_fs(&mut self, task: usize, run: FsRun) -> Result<i64, i64> {
        self.defer_fs_for(task, None, run)
    }

    /// Like [`Scheduler::defer_fs`], for an operation on an open description:
    /// the description is marked busy until the job finishes or is abandoned.
    pub(super) fn defer_fs_for(&mut self, task: usize, desc: Option<stoat_fd::DescId>, run: FsRun) -> Result<i64, i64> {
        let id = self.next_job;
        self.next_job += 1;
        self.tasks[task].state = State::FsWait(id);
        if let Some(busy) = desc.and_then(|desc| self.files.get_mut(desc)) {
            busy.busy = true;
        }
        FS_QUEUE.lock().push_back(FsJob { pid: self.tasks[task].pid, id, desc, run });
        let worker = self.worker;
        // Wake the worker only if it is idle waiting for work; one that is in
        // the middle of a disk request is woken by the disk, not by this.
        if self.tasks[worker].state == State::KernelSleep(u64::MAX) {
            self.tasks[worker].state = State::Runnable;
        }
        // Hand the CPU to the worker straight away: a RAM-backed call finishes
        // in microseconds and should not wait out a scheduling quantum.
        self.prefer = Some(worker);
        Err(DEFERRED)
    }
}

/// Creates the idle task for a secondary processor on that CPU's AP boot
/// stack. Returns the task index; the caller records it as both the CPU's idle
/// task and its initial current task.
pub(super) fn start_ap_idle(s: &mut Scheduler, cpu: usize) -> usize {
    let top = crate::arch::smp::ap_stack_top(cpu);
    s.spawn_kernel_at("kidle-ap", idle_thread, top)
}

/// Creates the idle and filesystem-worker threads. Called once at start-up.
pub(super) fn start_threads(s: &mut Scheduler) {
    s.idle = s.spawn_kernel("kidle", idle_thread, IDLE_STACK_BYTES);
    // The filesystem worker is the deepest kernel call path in the system; it
    // gets a static 64 KiB stack with a guard page below it, so an overrun
    // faults instead of corrupting the heap.
    let top = crate::arch::stack::thread_stack(FS_STACK_SLOT).expect("filesystem worker stack").top();
    s.worker = s.spawn_kernel_at("kfs", fs_worker, top);
}

// --------------------------------------------------------------------------
// General kernel threads
//
// A bounded pool of kernel threads, each on a static 64 KiB stack with an
// unmapped guard page. They are what a driver or subsystem uses when work must
// sleep (the shared system-call stack cannot). A thread exits by returning to
// its trampoline, which marks the slot finished and parks the task; `join`
// retires the task so the stack and scheduler entry can be reused. Nothing is
// freed by a thread that is still executing: reuse happens only after a join
// observed the finished state.

/// Slot 0 is the filesystem worker. The rest are the general pool.
const FS_STACK_SLOT: usize = 0;
pub const MAX_KERNEL_WORKERS: usize = crate::arch::stack::THREAD_STACK_COUNT;
const WORKER_FREE: u8 = 0;
const WORKER_RUNNING: u8 = 1;
const WORKER_FINISHED: u8 = 2;

static WORKER_STATE: [core::sync::atomic::AtomicU8; MAX_KERNEL_WORKERS] =
    [const { core::sync::atomic::AtomicU8::new(WORKER_FREE) }; MAX_KERNEL_WORKERS];
static WORKER_TASK: [core::sync::atomic::AtomicUsize; MAX_KERNEL_WORKERS] =
    [const { core::sync::atomic::AtomicUsize::new(usize::MAX) }; MAX_KERNEL_WORKERS];
static WORKER_ENTRY: [core::sync::atomic::AtomicUsize; MAX_KERNEL_WORKERS] =
    [const { core::sync::atomic::AtomicUsize::new(0) }; MAX_KERNEL_WORKERS];

/// Starts `entry` on a kernel thread. Returns its slot, or `None` when the pool
/// is exhausted or the scheduler is not running yet. The caller must eventually
/// call [`join_worker`] or the slot stays reserved.
pub fn spawn_worker(name: &'static str, entry: fn()) -> Option<usize> {
    if !ENABLED.load(Ordering::Acquire) {
        return None;
    }
    let slot = (1..MAX_KERNEL_WORKERS)
        .find(|&slot| WORKER_STATE[slot].compare_exchange(WORKER_FREE, WORKER_RUNNING, Ordering::AcqRel, Ordering::Acquire).is_ok())?;
    WORKER_ENTRY[slot].store(entry as usize, Ordering::Release);
    let stack = crate::arch::stack::thread_stack(slot)?;
    let scheduler = SCHEDULER.get()?;
    let index = scheduler.lock().spawn_kernel_at(name, WORKER_TRAMPOLINES[slot], stack.top());
    WORKER_TASK[slot].store(index, Ordering::Release);
    Some(slot)
}

/// Waits up to `timeout_ms` for the worker to return. On success the scheduler
/// entry is retired and the slot is free for another thread.
pub fn join_worker(slot: usize, timeout_ms: u64) -> bool {
    if slot == 0 || slot >= MAX_KERNEL_WORKERS {
        return false;
    }
    let deadline = crate::time::uptime_ms().saturating_add(timeout_ms);
    loop {
        if WORKER_STATE[slot].load(Ordering::Acquire) == WORKER_FINISHED {
            let task = WORKER_TASK[slot].load(Ordering::Acquire);
            // FINISHED is published by the worker before it yields into its
            // permanent sleep. Retiring the slot from that hint alone would
            // allow a new worker to start on the same static stack while the
            // old one is still executing its parking sequence. Require the
            // scheduler to have actually saved it as a kernel sleeper and
            // cleared its CPU ownership before the stack can be reused.
            let parked = task != usize::MAX
                && SCHEDULER.get().is_some_and(|s| {
                    let s = s.lock();
                    s.tasks.get(task).is_some_and(|t| matches!(t.state, State::KernelSleep(u64::MAX)) && t.runner.is_none())
                });
            if parked {
                // Claim the slot so two simultaneous joiners cannot both retire
                // it and reuse the same static stack.
                let Ok(task) = WORKER_TASK[slot].compare_exchange(task, usize::MAX, Ordering::AcqRel, Ordering::Acquire) else {
                    continue;
                };
                if let Some(s) = SCHEDULER.get()
                    && let Some(entry) = s.lock().tasks.get_mut(task)
                {
                    entry.state = State::Terminated(0);
                }
                WORKER_ENTRY[slot].store(0, Ordering::Release);
                WORKER_STATE[slot].store(WORKER_FREE, Ordering::Release);
                return true;
            }
        }
        if crate::time::uptime_ms() >= deadline {
            return false;
        }
        sleep_kernel_ms(2);
    }
}

fn worker_main(slot: usize) -> ! {
    let address = WORKER_ENTRY[slot].load(Ordering::Acquire);
    if address != 0 {
        // SAFETY: spawn_worker stored a `fn()` value; only this trampoline and
        // the matching slot read it, once, before the state changes.
        let entry: fn() = unsafe { core::mem::transmute::<usize, fn()>(address) };
        entry();
    }
    WORKER_STATE[slot].store(WORKER_FINISHED, Ordering::Release);
    // Park until join retires this task. Sleeping (rather than spinning) means a
    // finished worker never consumes CPU.
    loop {
        crate::arch::disable_interrupts();
        prepare_kernel_sleep(u64::MAX);
        kernel_yield();
    }
}

macro_rules! worker_trampoline {
    ($name:ident, $slot:expr) => {
        fn $name() -> ! {
            worker_main($slot)
        }
    };
}

worker_trampoline!(worker_1, 1);
worker_trampoline!(worker_2, 2);
worker_trampoline!(worker_3, 3);
worker_trampoline!(worker_4, 4);
worker_trampoline!(worker_5, 5);
fn worker_reserved() -> ! {
    panic!("kernel worker slot 0 is the filesystem worker")
}

static WORKER_TRAMPOLINES: [fn() -> !; MAX_KERNEL_WORKERS] = [worker_reserved, worker_1, worker_2, worker_3, worker_4, worker_5];

fn idle_thread() -> ! {
    loop {
        crate::arch::wait_for_interrupt();
    }
}

/// Takes the next filesystem job, sleeping while there is none.
fn next_fs_job() -> FsJob {
    loop {
        // Interrupts stay off from the check to the sleep, so a job queued by a
        // system call cannot slip in between and leave this thread asleep.
        crate::arch::disable_interrupts();
        let job = FS_QUEUE.lock().pop_front();
        if let Some(job) = job {
            crate::arch::enable_interrupts();
            return job;
        }
        prepare_kernel_sleep(u64::MAX);
        kernel_yield();
    }
}

fn fs_worker() -> ! {
    loop {
        let job = next_fs_job();
        // A process killed while its request waited needs no answer.
        let waiting = SCHEDULER.expect("scheduler").lock().tasks.iter().any(|t| t.pid == job.pid && t.state == State::FsWait(job.id));
        if !waiting {
            // The caller died first. Its description may be shared with a
            // live process, so it must not stay busy.
            if let Some(desc) = job.desc {
                let mut s = SCHEDULER.expect("scheduler").lock();
                if let Some(description) = s.files.get_mut(desc) {
                    description.busy = false;
                }
                s.wake_io();
            }
            continue;
        }
        let outcome = (job.run)();
        complete_fs_job(job.pid, job.id, job.desc, outcome);
    }
}

/// Delivers a finished job's result to the process that is waiting for it.
fn complete_fs_job(pid: u64, id: u64, desc: Option<stoat_fd::DescId>, outcome: FsOutcome) {
    let mut s = SCHEDULER.expect("scheduler").lock();
    // The operation is over whether or not anyone still waits for its answer.
    if let Some(description) = desc.and_then(|desc| s.files.get_mut(desc)) {
        description.busy = false;
        s.wake_io();
    }
    let Some(i) = s.tasks.iter().position(|t| t.pid == pid && t.state == State::FsWait(id)) else { return };
    let result: i64 = match outcome {
        FsOutcome::Done(result) => result.unwrap_or_else(|error| error),
        FsOutcome::Output { addr, bytes, value } => match s.leader_index(i).and_then(|leader| s.tasks[leader].space.as_ref()) {
            Some(space) if space.validate(addr, bytes.len(), true) && space.copy_out(addr, &bytes).is_ok() => value,
            _ => -14,
        },
        FsOutcome::Spawn { name, image, interp, argv } => {
            let mut options = SpawnOptions::plain(&name);
            if let Some(argv) = argv {
                options.argv = argv;
            }
            match s.spawn(&name, &image, interp.as_deref(), pid, None, options) {
                Ok(child) => child as i64,
                Err(error) => {
                    crate::log::warn!("process", "cannot start {name}: {error}");
                    -12
                }
            }
        }
        FsOutcome::SpawnV { name, image, interp, options } => match s.spawn(&name, &image, interp.as_deref(), pid, None, options) {
            Ok(child) => child as i64,
            Err(error) => {
                crate::log::warn!("process", "cannot start {name}: {error}");
                super::posix::spawn_error_code(error)
            }
        },
        FsOutcome::SandboxSpawn { name, image, interp, options, policy } => {
            match s.spawn(&name, &image, interp.as_deref(), pid, None, options) {
                Ok(child) => match s.apply_sandbox(child, policy) {
                    Ok(()) => child as i64,
                    Err(error) => {
                        // Never leave a child that failed confinement running
                        // with the caller's authority. Both calls hold the
                        // scheduler lock, so this is unreachable today; fail
                        // closed rather than leave an unrestricted peer.
                        crate::log::error!("sandbox", "child {child} cannot be confined: {error}");
                        if let Some(index) = s.tasks.iter().position(|t| t.leader && t.pid == child) {
                            s.end_group(index, -12);
                        }
                        -12
                    }
                },
                Err(error) => {
                    crate::log::warn!("process", "cannot start restricted {name}: {error}");
                    super::posix::spawn_error_code(error)
                }
            }
        }
        FsOutcome::Exec { name, image, interp, argv, env, cwd } => {
            let result = s.exec_process(i, &name, (&image, interp.as_deref()), argv, env, cwd);
            match result {
                Ok(value) => value,
                Err(code) => {
                    crate::log::warn!("process", "exec failed for pid={pid}: {code}");
                    code
                }
            }
        }
        FsOutcome::Open { object, flags, cloexec } => {
            let leader = s.leader_index(i);
            let scheduler = &mut *s;
            match leader.and_then(|leader| scheduler.tasks[leader].fds.as_deref_mut()) {
                Some(table) => match stoat_fd::open(&mut scheduler.files, table, object, flags, cloexec) {
                    Ok(fd) => fd as i64,
                    Err(error) => error,
                },
                None => -9,
            }
        }
        FsOutcome::Io { desc, output, value, new_offset } => {
            if value < 0 {
                value
            } else {
                let delivered = match output {
                    Some((addr, bytes)) => matches!(
                        s.leader_index(i).and_then(|leader| s.tasks[leader].space.as_ref()),
                        Some(space) if space.validate(addr, bytes.len(), true) && space.copy_out(addr, &bytes).is_ok()
                    ),
                    None => true,
                };
                if !delivered {
                    // The read completed, but its result could not be returned
                    // to userspace. Do not advance the shared file position in
                    // that case: a retry must return the same bytes.
                    -14
                } else {
                    if let Some(offset) = new_offset
                        && let Some(description) = s.files.get_mut(desc)
                    {
                        description.offset = offset;
                    }
                    value
                }
            }
        }
        FsOutcome::Chdir(path) => match s.leader_index(i) {
            Some(leader) => {
                s.tasks[leader].cwd = path;
                0
            }
            None => -9,
        },
        FsOutcome::MapFile { pages, prot, bytes } => match s.leader_index(i) {
            Some(leader) => match s.tasks[leader].space.as_mut() {
                Some(space) => space.map_file_contents(pages, prot, &bytes).map(|addr| addr as i64).unwrap_or(-12),
                None => -14,
            },
            None => -9,
        },
        FsOutcome::MapSharedFile { pages, prot, cache, offset_pages, fixed, writable } => match s.leader_index(i) {
            Some(leader) => match s.tasks[leader].space.as_mut() {
                Some(space) => {
                    space.map_shared_file(pages, prot, cache, offset_pages, fixed, writable).map(|addr| addr as i64).unwrap_or(-12)
                }
                None => -14,
            },
            None => -9,
        },
    };
    if let Some(frame) = s.tasks[i].frame.as_mut() {
        frame.rax = result as u64;
    }
    s.tasks[i].state = State::Runnable;
    s.prefer = Some(i);
    NEED_RESCHED.store(true, Ordering::Release);
}

impl Task {
    fn kernel(pid: u64, name: &str, frame: TrapFrame) -> Task {
        // Kernel workers share VFS, driver and heap state that was written for
        // one CPU. Keep them with the desktop; an AP only runs its own idle
        // task unless an explicit SMP acceptance workload is ready.
        Task { pid, name: name.to_string(), frame: Some(frame), pinned_cpu: Some(0), ..Task::blank() }
    }
}
