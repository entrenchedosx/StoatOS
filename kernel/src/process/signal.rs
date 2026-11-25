//! POSIX-style signal state, delivery and return for Ring 3 processes.
//!
//! Signals are process-wide: the leader task owns the dispositions, pending set
//! and blocked mask, and any thread of the process may run a handler. A caught
//! signal is delivered on return to user mode by building a [`SignalFrame`] on
//! the interrupted stack and pointing the trap frame at the handler. The frame
//! records the interrupted context and mask; the handler returns to a fixed,
//! read-only trampoline page mapped into every address space, which issues
//! `SIGRETURN`. The kernel validates the frame (magic, exact user selectors,
//! executable resume address and canonical stack) before restoring it, so a
//! forged frame can only reproduce a user context the process could already
//! run; it can never install supervisor state.
//!
//! Default actions terminate with status `128 + signal`. Hardware faults keep
//! their long-standing ABI 1.x status `128 + CPU vector` when no handler is
//! installed (so existing crash behaviour and tests are unchanged), but a
//! handler installed for SIGSEGV, SIGILL or SIGFPE receives the fault and may
//! fix it; returning retries the instruction.
//!
//! `SIGKILL` cannot be caught, ignored or blocked. `SIGSTOP` is not implemented
//! (job control does not exist) and is refused rather than approximated.

#![allow(dead_code)]

use core::mem::size_of;

use crate::arch::{gdt, idt::TrapFrame};
use crate::memory::user::{SIGRETURN_TRAMPOLINE, USER_END};

use super::{Scheduler, State, ksched};

pub const SIGHUP: u32 = 1;
pub const SIGINT: u32 = 2;
pub const SIGQUIT: u32 = 3;
pub const SIGILL: u32 = 4;
pub const SIGTRAP: u32 = 5;
pub const SIGABRT: u32 = 6;
pub const SIGBUS: u32 = 7;
pub const SIGFPE: u32 = 8;
pub const SIGKILL: u32 = 9;
pub const SIGUSR1: u32 = 10;
pub const SIGSEGV: u32 = 11;
pub const SIGUSR2: u32 = 12;
pub const SIGPIPE: u32 = 13;
pub const SIGALRM: u32 = 14;
pub const SIGTERM: u32 = 15;
pub const SIGCHLD: u32 = 17;
pub const SIGCONT: u32 = 18;
pub const SIGSTOP: u32 = 19;

pub const SIG_DFL: u64 = 0;
pub const SIG_IGN: u64 = 1;

pub const SA_SIGINFO: u32 = 0x0000_0004;
pub const SA_ONSTACK: u32 = 0x0800_0000;
pub const SA_NODEFER: u32 = 0x4000_0000;
pub const SA_RESETHAND: u32 = 0x8000_0000;
pub const SA_RESTART: u32 = 0x1000_0000;

// Register indices in the user-visible ucontext_t, shared with libc's
// <signal.h>. They follow the SysV x86-64 signal-context order.
const REG_R8: usize = 0;
const REG_R9: usize = 1;
const REG_R10: usize = 2;
const REG_R11: usize = 3;
const REG_R12: usize = 4;
const REG_R13: usize = 5;
const REG_R14: usize = 6;
const REG_R15: usize = 7;
const REG_RDI: usize = 8;
const REG_RSI: usize = 9;
const REG_RBP: usize = 10;
const REG_RBX: usize = 11;
const REG_RDX: usize = 12;
const REG_RAX: usize = 13;
const REG_RCX: usize = 14;
const REG_RSP: usize = 15;
const REG_RIP: usize = 16;
const REG_EFL: usize = 17;
const REG_CSGSFS: usize = 18;
const REG_ERR: usize = 19;
const REG_TRAPNO: usize = 20;

/// Marks a frame written by [`deliver`]. A value a process invents is rejected
/// exactly like a damaged one.
const MAGIC: u64 = 0x5449_4745_5253_4947;
const FRAME_BYTES: usize = size_of::<SignalFrame>();
const EINTR: i64 = -4;
const SS_ONSTACK: i32 = 1;
const SS_DISABLE: i32 = 2;
const MIN_ALTSTACK: u64 = 4096;

#[derive(Clone, Copy)]
pub(super) struct Action {
    pub handler: u64,
    pub mask: u64,
    pub flags: u32,
}

impl Action {
    pub(super) const DEFAULT: Self = Self { handler: SIG_DFL, mask: 0, flags: 0 };
}

/// Per-process signal state, held by the leader task.
#[derive(Clone)]
pub(super) struct SignalState {
    pub actions: [Action; 32],
    pub pending: u64,
    pub blocked: u64,
}

impl SignalState {
    pub const fn new() -> Self {
        Self { actions: [Action::DEFAULT; 32], pending: 0, blocked: 0 }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MContext {
    gregs: [u64; 23],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct StackT {
    ss_sp: u64,
    ss_flags: i32,
    _pad: i32,
    ss_size: u64,
}

/// User-visible `ucontext_t`, laid out identically in libc <signal.h>.
#[repr(C)]
#[derive(Clone, Copy)]
struct UContext {
    uc_flags: u64,
    uc_link: u64,
    uc_stack: StackT,
    uc_mcontext: MContext,
    uc_sigmask: u64,
}

impl UContext {
    fn capture(frame: &TrapFrame, mask: u64) -> Self {
        let mut gregs = [0u64; 23];
        gregs[REG_R8] = frame.r8;
        gregs[REG_R9] = frame.r9;
        gregs[REG_R10] = frame.r10;
        gregs[REG_R11] = frame.r11;
        gregs[REG_R12] = frame.r12;
        gregs[REG_R13] = frame.r13;
        gregs[REG_R14] = frame.r14;
        gregs[REG_R15] = frame.r15;
        gregs[REG_RDI] = frame.rdi;
        gregs[REG_RSI] = frame.rsi;
        gregs[REG_RBP] = frame.rbp;
        gregs[REG_RBX] = frame.rbx;
        gregs[REG_RDX] = frame.rdx;
        gregs[REG_RAX] = frame.rax;
        gregs[REG_RCX] = frame.rcx;
        gregs[REG_RSP] = frame.rsp;
        gregs[REG_RIP] = frame.rip;
        gregs[REG_EFL] = frame.rflags;
        gregs[REG_CSGSFS] = frame.cs;
        gregs[REG_ERR] = frame.error_code;
        Self {
            uc_flags: 0,
            uc_link: 0,
            uc_stack: StackT { ss_sp: 0, ss_flags: 0, _pad: 0, ss_size: 0 },
            uc_mcontext: MContext { gregs },
            uc_sigmask: mask,
        }
    }

    /// Applies the register edits a SA_SIGINFO handler made to its context.
    /// Selectors and the stack segment remain the kernel-validated ones.
    fn apply(&self, frame: &mut TrapFrame) {
        let gregs = &self.uc_mcontext.gregs;
        frame.r8 = gregs[REG_R8];
        frame.r9 = gregs[REG_R9];
        frame.r10 = gregs[REG_R10];
        frame.r11 = gregs[REG_R11];
        frame.r12 = gregs[REG_R12];
        frame.r13 = gregs[REG_R13];
        frame.r14 = gregs[REG_R14];
        frame.r15 = gregs[REG_R15];
        frame.rdi = gregs[REG_RDI];
        frame.rsi = gregs[REG_RSI];
        frame.rbp = gregs[REG_RBP];
        frame.rbx = gregs[REG_RBX];
        frame.rdx = gregs[REG_RDX];
        frame.rax = gregs[REG_RAX];
        frame.rcx = gregs[REG_RCX];
        frame.rsp = gregs[REG_RSP];
        frame.rip = gregs[REG_RIP];
        frame.rflags = gregs[REG_EFL];
    }
}

/// Linux-compatible 128-byte `siginfo_t` prefix. For hardware faults the fault
/// address is the value CR2 held at the trap boundary (or the interrupted RIP
/// for non-page faults), retained per task until this signal is delivered.
#[repr(C)]
#[derive(Clone, Copy)]
struct Siginfo {
    signo: i32,
    err: i32,
    code: i32,
    pad: i32,
    addr: u64,
    rest: [u64; 13],
}

impl Siginfo {
    fn new(signal: u32, addr: u64, err: i32) -> Self {
        let code = match signal {
            SIGILL => 2,                  // ILL_ILLOPC
            SIGSEGV if err & 1 != 0 => 2, // SEGV_ACCERR
            SIGSEGV => 1,                 // SEGV_MAPERR
            SIGBUS => 1,                  // BUS_ADRALN
            SIGFPE => 1,                  // FPE_INTDIV
            _ => 0,                       // SI_USER
        };
        Self { signo: signal as i32, err, code, pad: 0, addr, rest: [0; 13] }
    }
}

#[repr(C)]
struct SignalFrame {
    magic: u64,
    frame: TrapFrame,
    blocked: u64,
    signal: u64,
    siginfo: Siginfo,
    ucontext: UContext,
    /// Whether the interrupted context was already running a handler on the
    /// alternate stack. `sigreturn` restores it, so nested handlers cannot
    /// leave the task marked as on-stack after the outer handler returns.
    alt_stack_previous: u64,
}

/// What happened when pending signals were examined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    None,
    Delivered,
    /// The process was terminated by a default action.
    Fatal,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DefaultAction {
    Terminate,
    Ignore,
}

fn bit(signal: u32) -> u64 {
    1u64 << signal
}

fn unblockable() -> u64 {
    bit(SIGKILL) | bit(SIGSTOP)
}

fn default_action(signal: u32) -> DefaultAction {
    match signal {
        SIGCHLD | SIGCONT => DefaultAction::Ignore,
        _ => DefaultAction::Terminate,
    }
}

/// Status a process reports when a signal with a default action kills it.
pub fn death_status(signal: u32) -> i64 {
    128 + i64::from(signal)
}

/// The signal a CPU exception corresponds to, for handler delivery.
pub fn hardware_signal(vector: u8) -> Option<u32> {
    match vector {
        0 => Some(SIGFPE),
        6 => Some(SIGILL),
        13 | 14 => Some(SIGSEGV),
        19 => Some(SIGFPE),
        _ => None,
    }
}

fn interruptible(state: &State) -> bool {
    matches!(
        state,
        State::Sleeping(_)
            | State::Waiting(_)
            | State::FutexWait(_, _)
            | State::IoWait
            | State::NetWait
            | State::GuiWait(_)
            | State::Joining(_)
    )
}

/// Installs or replaces a disposition. Returns the previous handler.
pub fn install(s: &mut Scheduler, leader: usize, signal: u32, handler: u64, mask: u64, flags: u32) -> Result<u64, i64> {
    if !(1..=31).contains(&signal) || matches!(signal, SIGKILL | SIGSTOP) {
        return Err(-22);
    }
    if flags & !(SA_SIGINFO | SA_ONSTACK | SA_NODEFER | SA_RESETHAND | SA_RESTART) != 0 {
        return Err(-22);
    }
    if handler != SIG_DFL && handler != SIG_IGN {
        let Some(space) = s.tasks[leader].space.as_ref() else { return Err(-14) };
        if !space.is_executable(handler) {
            return Err(-13); // EACCES: a handler must be executable user code
        }
    }
    let previous = s.tasks[leader].signals.actions[signal as usize].handler;
    s.tasks[leader].signals.actions[signal as usize] = Action { handler, mask: mask & !unblockable(), flags };
    Ok(previous)
}

/// Delivers `signal` to a process. Default-fatal actions terminate it at once;
/// a caught, unblocked signal wakes an interrupted sleep so the handler runs.
pub fn send_to(s: &mut Scheduler, target: usize, signal: u32) -> Result<(), i64> {
    if !(1..=31).contains(&signal) {
        return Err(-22);
    }
    if signal == SIGSTOP {
        return Err(-38); // ENOSYS: stopping and continuing are not implemented
    }
    if matches!(s.tasks[target].state, State::Terminated(_)) {
        return Err(-3); // ESRCH
    }
    if signal == SIGKILL {
        s.tasks[target].signals.pending &= !bit(SIGKILL);
        s.end_group_signal(target, death_status(SIGKILL), SIGKILL);
        return Ok(());
    }
    let action = s.tasks[target].signals.actions[signal as usize];
    if action.handler == SIG_IGN {
        return Ok(());
    }
    if action.handler == SIG_DFL {
        if default_action(signal) == DefaultAction::Ignore {
            return Ok(());
        }
        s.end_group_signal(target, death_status(signal), signal);
        return Ok(());
    }
    s.tasks[target].signals.pending |= bit(signal);
    if s.tasks[target].signals.blocked & bit(signal) != 0 {
        return Ok(());
    }
    let state = s.tasks[target].state;
    if interruptible(&state) {
        if matches!(state, State::Waiting(_)) {
            s.waiters.cancel(target as u64);
        }
        s.tasks[target].state = State::Runnable;
        s.prefer = Some(target);
        ksched::request_switch();
    }
    Ok(())
}

/// Reports a child's exit to its parent when the parent has a SIGCHLD handler.
/// The default SIGCHLD action is ignore; WAIT never depends on this.
pub fn queue_child_exit(s: &mut Scheduler, parent_pid: u64) {
    let Some(parent) = s.tasks.iter().position(|t| t.leader && t.pid == parent_pid && t.space.is_some()) else { return };
    let action = s.tasks[parent].signals.actions[SIGCHLD as usize];
    if action.handler == SIG_IGN || action.handler == SIG_DFL {
        return;
    }
    s.tasks[parent].signals.pending |= bit(SIGCHLD);
    if s.tasks[parent].signals.blocked & bit(SIGCHLD) != 0 {
        return;
    }
    let state = s.tasks[parent].state;
    if interruptible(&state) {
        if matches!(state, State::Waiting(_)) {
            s.waiters.cancel(parent as u64);
        }
        s.tasks[parent].state = State::Runnable;
        s.prefer = Some(parent);
        ksched::request_switch();
    }
}

/// Delivers the lowest unblocked pending signal to `task`'s user context.
///
/// Called on the return path to Ring 3, so `frame` is the context that would
/// resume. The caller holds the scheduler lock. Ignored signals are consumed
/// here; a default-fatal one terminates the process and returns [`Delivery::Fatal`].
pub fn deliver(s: &mut Scheduler, task: usize, frame: &mut TrapFrame) -> Delivery {
    let Some(leader) = s.leader_index(task) else { return Delivery::None };
    // Snapshot the fault context that belongs to this thread. A signal queued
    // by another thread or by kill() has no fault address and reports zero.
    let (fault_signal, fault_addr, fault_error) = (s.tasks[task].fault_signal, s.tasks[task].fault_addr, s.tasks[task].fault_error);
    let (alt_stack_sp, alt_stack_size, alt_stack_active) =
        (s.tasks[task].altstack_sp, s.tasks[task].altstack_size, s.tasks[task].altstack_active);
    if s.tasks[leader].space.is_none() || matches!(s.tasks[task].state, State::FsWait(_) | State::Terminated(_)) {
        return Delivery::None;
    }
    loop {
        let state = &s.tasks[leader].signals;
        let ready = state.pending & !state.blocked;
        if ready == 0 {
            return Delivery::None;
        }
        let signal = ready.trailing_zeros();
        let mask = bit(signal);
        if signal == SIGKILL {
            s.tasks[leader].signals.pending &= !mask;
            s.end_group_signal(task, death_status(SIGKILL), SIGKILL);
            return Delivery::Fatal;
        }
        let action = s.tasks[leader].signals.actions[signal as usize];
        if action.handler == SIG_IGN || (action.handler == SIG_DFL && default_action(signal) == DefaultAction::Ignore) {
            s.tasks[leader].signals.pending &= !mask;
            continue;
        }
        if action.handler == SIG_DFL {
            s.tasks[leader].signals.pending &= !mask;
            s.end_group_signal(task, death_status(signal), signal);
            return Delivery::Fatal;
        }
        if !s.tasks[leader].space.as_ref().is_some_and(|space| space.is_executable(action.handler)) {
            s.tasks[leader].signals.pending &= !mask;
            s.end_group_signal(task, death_status(signal), signal);
            return Delivery::Fatal;
        }

        // A syscall that blocked is interrupted: it reports EINTR and does not
        // silently restart. A restarted trap is moved past its `int 0x80`.
        //
        // `restart_syscall` matters here: `send_to` wakes an interrupted waiter
        // by setting it Runnable before this delivery runs, so the blocking
        // state it was in is already gone. Without this arm the woken
        // `poll`/`epoll_wait`/socket/pipe wait simply re-armed its timeout and
        // the handler ran after the full timeout expired instead of the call
        // returning EINTR.
        let old_state = s.tasks[task].state;
        let interrupted = interruptible(&old_state) || s.tasks[task].restart_syscall;
        let mut saved = *frame;
        if interrupted {
            saved.rax = EINTR as u64;
            if s.tasks[task].restart_syscall {
                saved.rip = saved.rip.wrapping_add(2);
                s.tasks[task].restart_syscall = false;
            }
        }
        // Layout from low to high: [return address][SignalFrame]. The handler
        // is entered with rsp pointing at the return slot and 8 mod 16, as a
        // normal call would leave it, so its own pushes grow away from the
        // frame instead of overwriting the last field. Its `ret` leaves rsp at
        // the frame base, where `sigreturn` reads it.
        let total = FRAME_BYTES + 8;
        // SA_ONSTACK runs the handler on the registered alternate stack unless
        // this task is already executing on it (nested delivery stays on the
        // current stack). A stack too small for the frame falls back safely to
        // the interrupted stack rather than corrupting user memory.
        let use_alt = action.flags & SA_ONSTACK != 0
            && alt_stack_size >= MIN_ALTSTACK
            && !alt_stack_active
            && alt_stack_sp.checked_add(alt_stack_size).is_some_and(|top| {
                top.checked_sub(total as u64 + 8)
                    .map(|value| (value & !15) | 8)
                    .is_some_and(|base| base >= alt_stack_sp && base.checked_add(total as u64).is_some_and(|end| end <= top))
            });
        let base = if use_alt {
            let top = alt_stack_sp + alt_stack_size;
            (top - total as u64 - 8) & !15 | 8
        } else {
            let Some(base) = saved.rsp.checked_sub(total as u64 + 8).map(|value| (value & !15) | 8) else {
                s.tasks[leader].signals.pending &= !mask;
                s.end_group_signal(task, death_status(signal), signal);
                return Delivery::Fatal;
            };
            base
        };
        let cannot_push = {
            let Some(space) = s.tasks[leader].space.as_ref() else { return Delivery::Fatal };
            if !space.validate(base, total, true) {
                true
            } else {
                let mut ucontext = UContext::capture(&saved, s.tasks[leader].signals.blocked);
                if use_alt {
                    ucontext.uc_stack = StackT { ss_sp: alt_stack_sp, ss_flags: SS_ONSTACK, _pad: 0, ss_size: alt_stack_size };
                }
                let signal_frame = SignalFrame {
                    magic: MAGIC,
                    frame: saved,
                    blocked: s.tasks[leader].signals.blocked,
                    signal: u64::from(signal),
                    siginfo: Siginfo::new(
                        signal,
                        if signal == fault_signal { fault_addr } else { 0 },
                        if signal == fault_signal { fault_error as i32 } else { 0 },
                    ),
                    ucontext,
                    alt_stack_previous: u64::from(alt_stack_active),
                };
                // SAFETY: `signal_frame` is a plain sequence of u64 fields; reading
                // it as exactly `FRAME_BYTES` bytes is in bounds and has no padding.
                let bytes = unsafe { core::slice::from_raw_parts((&signal_frame as *const SignalFrame).cast::<u8>(), FRAME_BYTES) };
                space.copy_out(base, &SIGRETURN_TRAMPOLINE.to_le_bytes()).is_err() || space.copy_out(base + 8, bytes).is_err()
            }
        };
        if cannot_push {
            s.tasks[leader].signals.pending &= !mask;
            s.end_group_signal(task, death_status(signal), signal);
            return Delivery::Fatal;
        }

        frame.rip = action.handler;
        // The handler is entered as if by `call`: rsp points at the trampoline
        // return address, just below the frame. SA_SIGINFO handlers also receive
        // pointers to the frame's siginfo_t and ucontext_t.
        frame.rsp = base;
        frame.rdi = u64::from(signal);
        if action.flags & SA_SIGINFO != 0 {
            let frame_base = base + 8;
            frame.rsi = frame_base + core::mem::offset_of!(SignalFrame, siginfo) as u64;
            frame.rdx = frame_base + core::mem::offset_of!(SignalFrame, ucontext) as u64;
        }
        frame.rax = 0;
        frame.rflags &= !(1 << 10); // clear DF
        frame.rflags |= 0x2;

        let mut blocked = s.tasks[leader].signals.blocked | action.mask;
        if action.flags & SA_NODEFER == 0 {
            blocked |= mask;
        }
        s.tasks[leader].signals.blocked = blocked & !unblockable();
        s.tasks[leader].signals.pending &= !mask;
        if s.tasks[task].fault_signal == signal {
            s.tasks[task].fault_signal = 0;
            s.tasks[task].fault_addr = 0;
            s.tasks[task].fault_error = 0;
        }
        if use_alt {
            s.tasks[task].altstack_active = true;
        }
        if action.flags & SA_RESETHAND != 0 {
            s.tasks[leader].signals.actions[signal as usize] = Action::DEFAULT;
        }
        if interrupted {
            if matches!(old_state, State::Waiting(_)) {
                s.waiters.cancel(task as u64);
            }
            s.tasks[task].state = State::Runnable;
            s.prefer = Some(task);
            ksched::request_switch();
        }
        return Delivery::Delivered;
    }
}

/// `SIGRETURN`: restores the context and mask saved by [`deliver`].
pub fn sigreturn(s: &mut Scheduler, task: usize, frame: &mut TrapFrame) -> Result<(), i64> {
    let Some(leader) = s.leader_index(task) else { return Err(-14) };
    let space = s.tasks[leader].space.as_ref().ok_or(-14i64)?;
    // The handler's `ret` popped the trampoline return slot below the frame,
    // so rsp now points exactly at the frame.
    let base = frame.rsp;
    if !base.is_multiple_of(8) || !space.validate(base, FRAME_BYTES, false) {
        return Err(-14);
    }
    let mut bytes = [0u8; FRAME_BYTES];
    space.copy_in(base, &mut bytes).map_err(|_| -14i64)?;
    // SAFETY: reading exactly `FRAME_BYTES` bytes into a `SignalFrame`; the
    // buffer is aligned and `SignalFrame` has no invalid bit patterns.
    let saved: SignalFrame = unsafe { core::ptr::read_unaligned(bytes.as_ptr().cast::<SignalFrame>()) };
    if saved.magic != MAGIC || saved.signal == 0 || saved.signal > 31 {
        return Err(-22);
    }
    let (user_cs, user_ss) = gdt::user_selectors();
    if saved.frame.cs != u64::from(user_cs) || saved.frame.ss != u64::from(user_ss) || !saved.frame.is_user() {
        return Err(-22); // a frame can never restore a Ring 0 selector
    }
    if saved.frame.rip >= USER_END || !space.is_executable(saved.frame.rip) || saved.frame.rsp >= USER_END {
        return Err(-22);
    }
    let mut restored = saved.frame;
    // A SA_SIGINFO handler may change registers (for example to resume at a
    // recovery PC). Apply those edits before checking the values that iretq
    // will load: the saved frame above is only the pre-handler context, while
    // the handler-controlled ucontext is what is about to become live.
    saved.ucontext.apply(&mut restored);
    if restored.cs != u64::from(user_cs)
        || restored.ss != u64::from(user_ss)
        || !restored.is_user()
        || restored.rip >= USER_END
        || !space.is_executable(restored.rip)
        || restored.rsp >= USER_END
    {
        return Err(-22);
    }
    // Keep only arithmetic and condition flags: IOPL, NT, VM, AC, RF and TF are
    // never taken from a user frame.
    restored.rflags = 0x202 | (restored.rflags & 0x8d5);
    s.tasks[leader].signals.blocked = saved.blocked & !unblockable();
    s.tasks[task].altstack_active = saved.alt_stack_previous != 0;
    *frame = restored;
    Ok(())
}

/// `SIGACTION(signal, handler, mask, flags, old_out)`: returns the previous
/// handler and, when `old_out` is non-zero, writes 24 bytes of previous state
/// (`handler`, `mask`, `flags` + padding).
pub fn sigaction_call(
    s: &mut Scheduler,
    leader: usize,
    signal: u64,
    handler: u64,
    mask: u64,
    flags: u64,
    old_out: u64,
) -> Result<i64, i64> {
    let signal = u32::try_from(signal).map_err(|_| -22i64)?;
    let flags = u32::try_from(flags).map_err(|_| -22i64)?;
    if !(1..=31).contains(&signal) {
        return Err(-22);
    }
    let previous = s.tasks[leader].signals.actions[signal as usize];
    // `u64::MAX` is not a valid user address: it is the query-only request that
    // `sigaction(sig, NULL, &old)` uses.
    let previous_handler = if handler == u64::MAX { previous.handler } else { install(s, leader, signal, handler, mask, flags)? };
    if old_out != 0 {
        let mut out = [0u8; 24];
        out[..8].copy_from_slice(&previous_handler.to_le_bytes());
        out[8..16].copy_from_slice(&previous.mask.to_le_bytes());
        out[16..20].copy_from_slice(&previous.flags.to_le_bytes());
        super::user_output(s, old_out, 24, &out)?;
    }
    Ok(previous_handler as i64)
}

/// `SIGPROCMASK(how, set, old)` with how = 0 block, 1 unblock, 2 set.
pub fn sigprocmask_call(s: &mut Scheduler, leader: usize, how: u64, set: u64, old: u64) -> Result<i64, i64> {
    if how > 2 {
        return Err(-22);
    }
    let current = s.tasks[leader].signals.blocked;
    if old != 0 {
        super::user_output(s, old, 8, &current.to_le_bytes())?;
    }
    if set == 0 {
        return Ok(0);
    }
    let bytes = super::user_bytes(s, set, 8)?;
    let requested = u64::from_le_bytes(bytes.as_slice().try_into().expect("eight bytes"));
    let updated = match how {
        0 => current | requested,
        1 => current & !requested,
        _ => requested,
    };
    s.tasks[leader].signals.blocked = updated & !unblockable();
    Ok(0)
}

/// `SIGALTSTACK(ss, old)`: registers the per-thread signal stack. The stack
/// must be a writable user mapping; disabling it while a handler is running on
/// it is refused, as POSIX requires.
pub fn sigaltstack_call(s: &mut Scheduler, task: usize, ss: u64, old: u64) -> Result<i64, i64> {
    if old != 0 {
        let (sp, size) = (s.tasks[task].altstack_sp, s.tasks[task].altstack_size);
        let flags = if s.tasks[task].altstack_active {
            SS_ONSTACK
        } else if size == 0 {
            SS_DISABLE
        } else {
            0
        };
        let mut out = [0u8; 24];
        out[..8].copy_from_slice(&sp.to_le_bytes());
        out[8..12].copy_from_slice(&flags.to_le_bytes());
        out[16..].copy_from_slice(&size.to_le_bytes());
        super::user_output(s, old, 24, &out)?;
    }
    if ss == 0 {
        return Ok(0);
    }
    let bytes = super::user_bytes(s, ss, 24)?;
    let sp = u64::from_le_bytes(bytes[..8].try_into().expect("eight bytes"));
    let flags = i32::from_le_bytes(bytes[8..12].try_into().expect("four bytes"));
    let size = u64::from_le_bytes(bytes[16..24].try_into().expect("eight bytes"));
    if flags & !SS_DISABLE != 0 {
        return Err(-22);
    }
    if flags & SS_DISABLE != 0 {
        if s.tasks[task].altstack_active {
            return Err(-22);
        }
        s.tasks[task].altstack_sp = 0;
        s.tasks[task].altstack_size = 0;
        return Ok(0);
    }
    if size < MIN_ALTSTACK || sp >= USER_END || size > USER_END - sp {
        return Err(-22);
    }
    let Some(leader) = s.leader_index(task) else { return Err(-14) };
    let Some(space) = s.tasks[leader].space.as_ref() else { return Err(-14) };
    if !space.validate(sp, size as usize, true) {
        return Err(-22);
    }
    s.tasks[task].altstack_sp = sp;
    s.tasks[task].altstack_size = size;
    s.tasks[task].altstack_active = false;
    Ok(0)
}

/// `SIGRETURN`.
pub fn sigreturn_call(s: &mut Scheduler, task: usize, frame: &mut TrapFrame) -> Result<i64, i64> {
    // The restored context's `rax` is what the interrupted code expects. The
    // system-call epilogue stores this return value into `rax`, so it must be
    // that register, not zero: otherwise a handler returning to code that was
    // between instructions (or holding a just-completed call's result) silently
    // corrupts it (TOS-1.2-S1).
    sigreturn(s, task, frame).map(|()| frame.rax as i64)
}
