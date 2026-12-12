//! Narrow, ownership-checked tracing for an explicitly spawned child (ABI 1.20).
//!
//! There is no attach. `TRACE_SPAWN` is the only way a process becomes traced,
//! and it records the tracer's PID in the child's task. Every later request is
//! refused unless the caller has that exact PID. The tracer may only inspect the
//! address space of its own traced child; there is no call that names a kernel
//! address, another user's process or an unrelated protected application.
//!
//! Software breakpoints are mediated here. The kernel replaces one byte of an
//! executable page with `int3`, remembers the original, and restores it before
//! the child resumes past that instruction. Page protections are never changed:
//! the write goes through the kernel's direct map after the page table walk
//! confirms the leaf is present, user-owned and executable. W^X is therefore
//! intact for the target.
//!
//! Stepping uses the architectural trap flag. A breakpoint stop removes the
//! `int3`, so a continue from that exact address arms the trap flag to execute
//! the real instruction once, then re-installs the breakpoint without reporting
//! another stop. Step and continue are instruction-level operations: TinyCC
//! emits symbols but no debug-location program, so this interface makes no
//! source-line or local-variable claims.
//!
//! Only a process's leader thread is a valid target. Sibling threads are not
//! debugged; a fault in one keeps the ordinary signal path. This is deliberate:
//! a per-thread register record without a stop-the-world protocol would let a
//! tracer report a context that was already changing.

use alloc::vec::Vec;

use super::{Scheduler, State, posix, user_output};
use crate::arch::idt::TrapFrame;
use crate::memory::user::AddressSpace;
use stoat_protocol::abi::debug::{self, event as stop_event};

/// Per-child trace state, held only on the process leader.
pub(super) struct Trace {
    tracer_pid: u64,
    breakpoints: Vec<Breakpoint>,
    stop: Option<Stop>,
    /// The current stop was already returned by TRACE_WAIT.
    reported: bool,
    /// A breakpoint address whose original instruction is being single-stepped
    /// as part of `continue`, so the resulting #DB is internal, not a user stop.
    internal_step: Option<u64>,
}

#[derive(Clone, Copy)]
struct Breakpoint {
    addr: u64,
    original: u8,
    /// The `int3` byte is currently installed in the target.
    armed: bool,
}

#[derive(Clone, Copy)]
struct Stop {
    event: u64,
    signal: u64,
    status: i64,
    rip: u64,
    fault_addr: u64,
    vector: u64,
    error: u64,
}

impl Trace {
    pub(super) fn new(tracer_pid: u64, entry: u64) -> Self {
        Self {
            tracer_pid,
            breakpoints: Vec::new(),
            stop: Some(Stop { event: stop_event::INITIAL, signal: 0, status: 0, rip: entry, fault_addr: 0, vector: 0, error: 0 }),
            reported: false,
            internal_step: None,
        }
    }

    fn breakpoint(&self, addr: u64) -> Option<&Breakpoint> {
        self.breakpoints.iter().find(|breakpoint| breakpoint.addr == addr)
    }

    /// Writes `int3` at every breakpoint except `except`, and restores the
    /// original byte everywhere else. `except` is the instruction about to be
    /// executed, which must stay intact while the target steps over it.
    fn install_except(&mut self, space: &mut AddressSpace, except: Option<u64>) -> Result<(), &'static str> {
        for breakpoint in &mut self.breakpoints {
            let wanted = Some(breakpoint.addr) != except;
            match (breakpoint.armed, wanted) {
                (false, true) => {
                    space.debug_patch_code(breakpoint.addr, &[debug::INT3])?;
                    breakpoint.armed = true;
                }
                (true, false) => {
                    space.debug_patch_code(breakpoint.addr, &[breakpoint.original])?;
                    breakpoint.armed = false;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn install_all(&mut self, space: &mut AddressSpace) -> Result<(), &'static str> {
        self.install_except(space, None)
    }
}

/// Wait-queue event for a stop of `pid`. It is deliberately separate from the
/// legacy WAIT and WAIT4 events: three different result protocols must not wake
/// each other's sleepers.
pub(super) const TRACE_EVENT_BASE: u64 = 1 << 61;

/// The kernel-side record `TRACE_WAIT` returns. Kept as eight little-endian
/// words so C and Rust agree without a packed structure.
fn stop_record(trace: &Trace, task: &super::Task) -> [u8; debug::STOP_BYTES] {
    let (event, signal, status, rip, fault_addr, vector, error) = match trace.stop {
        Some(stop) => (stop.event, stop.signal, stop.status, stop.rip, stop.fault_addr, stop.vector, stop.error),
        None => {
            let (status, signal) = match task.state {
                State::Terminated(status) => {
                    let signal = u64::from(task.wait_signal.unwrap_or(0));
                    // The trace record uses the same wait-status encoding as
                    // WAIT4: a normal exit is `code << 8`, and a signal death
                    // is the signal number. Returning the raw exit code here
                    // made WIFEXITED in a debugger classify exit 7 as signal 7.
                    let status = if signal != 0 {
                        stoat_protocol::abi::wait_status_signal(signal as i32)
                    } else {
                        stoat_protocol::abi::wait_status_exit(status as i32)
                    };
                    (i64::from(status), signal)
                }
                _ => (0, 0),
            };
            (stop_event::EXIT, signal, status, task.frame.map_or(0, |frame| frame.rip), 0, 0, 0)
        }
    };
    let mut record = [0u8; debug::STOP_BYTES];
    for (index, value) in [event, signal, task.pid, status as u64, rip, fault_addr, vector, error].into_iter().enumerate() {
        record[index * 8..index * 8 + 8].copy_from_slice(&value.to_le_bytes());
    }
    record
}

impl Scheduler {
    /// Finds a traced leader by PID and proves the caller owns the trace.
    fn trace_target(&self, tracer_pid: u64, pid: u64) -> Result<usize, i64> {
        let index = self.tasks.iter().position(|task| task.leader && task.pid == pid).ok_or(-3i64)?;
        let trace = self.tasks[index].trace.as_ref().ok_or(-1i64)?;
        if trace.tracer_pid != tracer_pid {
            return Err(-1);
        }
        Ok(index)
    }

    /// Wakes the tracer blocked in TRACE_WAIT for `pid`, if any. The system
    /// call restarts, so it re-reads the stop record rather than resuming with
    /// a result in `rax`.
    fn trace_wake(&mut self, pid: u64) {
        let tasks = &mut self.tasks;
        let mut first = None;
        self.waiters.wake_all(TRACE_EVENT_BASE + pid, |waiter| {
            if let Some(task) = tasks.get_mut(waiter as usize) {
                task.state = State::Runnable;
                first.get_or_insert(waiter as usize);
            }
        });
        if let Some(index) = first {
            self.prefer = Some(index);
            super::ksched::request_switch();
        }
    }

    /// Stops the target and publishes one stop record. The caller switches out
    /// of the target's trap; it is not scheduled again until TRACE_CONTINUE or
    /// TRACE_STEP clears the stop.
    fn trace_stop(&mut self, index: usize, frame: &TrapFrame, stop: Stop) {
        let Some(trace) = self.tasks[index].trace.as_mut() else { return };
        trace.stop = Some(stop);
        trace.reported = false;
        self.tasks[index].frame = Some(*frame);
        self.tasks[index].state = State::DebugStop;
        let pid = self.tasks[index].pid;
        crate::log::info!(
            "trace",
            "stop pid={pid} event={} rip={:#x} vector={} fault={:#x}",
            stop.event,
            stop.rip,
            stop.vector,
            stop.fault_addr
        );
        self.trace_wake(pid);
    }

    /// Called from the user-fault path after lazy commitment was ruled out.
    /// Returns `None` for an untraced process, `Some(false)` when the trap was
    /// handled and the target should keep running, and `Some(true)` when the
    /// target stopped and the caller must switch away.
    pub(super) fn trace_fault(&mut self, index: usize, frame: &mut TrapFrame, cr2: u64) -> Option<bool> {
        let leader = self.leader_index(index)?;
        if leader != index {
            return None;
        }
        let (vector, internal_step, matched) = {
            let trace = self.tasks[index].trace.as_ref()?;
            // An `int3` trap normally reports RIP after the one-byte instruction.
            // Some exception paths and earlier kernel rewinds can instead leave
            // RIP at the trapped instruction, so accept either form rather than
            // turning a real breakpoint into an opaque SIGTRAP fault.
            let after = frame.rip.wrapping_sub(1);
            let matched = if vector_is(frame, 3) {
                trace
                    .breakpoint(after)
                    .or_else(|| trace.breakpoint(frame.rip))
                    .filter(|breakpoint| breakpoint.armed)
                    .map(|breakpoint| (breakpoint.addr, breakpoint.original))
            } else {
                None
            };
            (frame.vector(), trace.internal_step, matched)
        };
        // A #DB from an architectural single-step. For a step-over-breakpoint
        // it is internal: re-arm the breakpoint and continue with no event.
        if vector == 1 && internal_step.is_some() {
            let except = internal_step;
            let task = &mut self.tasks[index];
            if let (Some(space), Some(trace)) = (task.space.as_mut(), task.trace.as_mut()) {
                let _ = trace.install_except(space, except);
            }
            frame.rflags &= !debug::TRAP_FLAG;
            self.tasks[index].frame = Some(*frame);
            if let Some(trace) = self.tasks[index].trace.as_mut() {
                trace.internal_step = None;
            }
            return Some(false);
        }
        // A user step or a breakpoint stop also restores every removed byte.
        if vector == 1 || vector == 3 {
            let task = &mut self.tasks[index];
            if let (Some(space), Some(trace)) = (task.space.as_mut(), task.trace.as_mut()) {
                let _ = trace.install_all(space);
            }
        }
        frame.rflags &= !debug::TRAP_FLAG;
        let signal = super::signal::hardware_signal(vector as u8).unwrap_or(super::signal::SIGTRAP);
        if let Some((address, _original)) = matched {
            // The CPU reports RIP after `int3`; software breakpoints are
            // reported at the instruction that was replaced.
            frame.rip = address;
            self.trace_stop(
                index,
                frame,
                Stop {
                    event: stop_event::BREAKPOINT,
                    signal: u64::from(super::signal::SIGTRAP),
                    status: 0,
                    rip: address,
                    fault_addr: address,
                    vector: u64::from(vector),
                    error: 0,
                },
            );
            return Some(true);
        }
        let event = if vector == 1 { stop_event::STEP } else { stop_event::FAULT };
        let fault_addr = if vector == 14 { cr2 } else { frame.rip };
        self.trace_stop(
            index,
            frame,
            Stop {
                event,
                signal: u64::from(signal),
                status: 0,
                rip: frame.rip,
                fault_addr,
                vector: u64::from(vector),
                error: frame.error_code,
            },
        );
        Some(true)
    }

    /// `TRACE_WAIT(pid, record, 64, 0)`. Returns one stop or the exit status.
    pub(super) fn trace_wait(
        &mut self,
        caller: usize,
        tracer_pid: u64,
        pid: u64,
        out: u64,
        out_len: u64,
        flow: &mut posix::Flow,
    ) -> Result<i64, i64> {
        if out_len != debug::STOP_BYTES as u64 || out == 0 {
            return Err(-22);
        }
        let target = self.trace_target(tracer_pid, pid)?;
        {
            let space = self.tasks[caller].space.as_ref().ok_or(-14i64)?;
            if !space.validate(out, debug::STOP_BYTES, true) {
                return Err(-14);
            }
        }
        let (pending, reported, terminated) = {
            let trace = self.tasks[target].trace.as_ref().ok_or(-1i64)?;
            (trace.stop.is_some(), trace.reported, matches!(self.tasks[target].state, State::Terminated(_)))
        };
        if pending && !reported {
            let record = {
                let trace = self.tasks[target].trace.as_ref().ok_or(-1i64)?;
                stop_record(trace, &self.tasks[target])
            };
            user_output(self, out, out_len, &record)?;
            if let Some(trace) = self.tasks[target].trace.as_mut() {
                trace.reported = true;
            }
            return Ok(0);
        }
        if terminated {
            let record = {
                let trace = self.tasks[target].trace.as_ref().ok_or(-1i64)?;
                stop_record(trace, &self.tasks[target])
            };
            user_output(self, out, out_len, &record)?;
            self.tasks[target].waited = true;
            if let Some(trace) = self.tasks[target].trace.as_mut() {
                trace.stop = None;
            }
            return Ok(0);
        }
        if pending {
            // The debugger already owns this stop and has not resumed the
            // target. Waiting again would deadlock the pair.
            return Err(-16);
        }
        match self.waiters.wait(caller as u64, TRACE_EVENT_BASE + pid) {
            Ok(()) => {}
            // A duplicate registration means this tracer still owns a wait for
            // another stop; report it instead of corrupting the queue state.
            Err(stoat_util::waitqueue::WaitError::AlreadyWaiting) => return Err(-16),
            // The trace wait table is sized to the process table, so a full
            // queue is a resource failure and not a reason to abort the kernel.
            Err(stoat_util::waitqueue::WaitError::Full) => return Err(-11),
        }
        self.tasks[caller].state = State::Waiting(TRACE_EVENT_BASE + pid);
        flow.restart = true;
        Ok(0)
    }

    /// `TRACE_CONTINUE(pid, signal, 0, 0)` or `TRACE_STEP(pid, 0, 0, 0)`.
    /// A non-zero signal terminates the target with that signal; signal 0
    /// resumes it. A fault stop resumed with signal 0 re-executes the faulting
    /// instruction, because StoatOS has no debugger signal-injection protocol.
    pub(super) fn trace_resume(&mut self, tracer_pid: u64, pid: u64, step: bool, signal: u64) -> Result<i64, i64> {
        let target = self.trace_target(tracer_pid, pid)?;
        if matches!(self.tasks[target].state, State::Terminated(_)) {
            return Err(-3);
        }
        let stop = {
            let trace = self.tasks[target].trace.as_ref().ok_or(-1i64)?;
            match trace.stop {
                Some(stop) => stop,
                None => return Err(-16),
            }
        };
        if signal != 0 {
            if signal > 64 {
                return Err(-22);
            }
            if let Some(trace) = self.tasks[target].trace.as_mut() {
                trace.stop = None;
            }
            let number = signal as u32;
            self.end_group_signal(target, 128 + i64::from(number), number);
            return Ok(0);
        }
        let rip = self.tasks[target].frame.as_ref().ok_or(-14i64)?.rip;
        {
            let task = &mut self.tasks[target];
            let space = task.space.as_mut().ok_or(-14i64)?;
            let trace = task.trace.as_mut().ok_or(-1i64)?;
            let at_breakpoint = trace.breakpoint(rip).is_some();
            // The instruction under RIP must be the original byte while it is
            // executed. A continue from a breakpoint therefore steps over it
            // once; a stepi from it leaves it restored and reports the #DB.
            trace.install_except(space, if at_breakpoint { Some(rip) } else { None }).map_err(|_| -14i64)?;
            let frame = task.frame.as_mut().ok_or(-14i64)?;
            if step {
                frame.rflags |= debug::TRAP_FLAG;
                trace.internal_step = None;
            } else if at_breakpoint {
                trace.internal_step = Some(rip);
                frame.rflags |= debug::TRAP_FLAG;
            } else {
                frame.rflags &= !debug::TRAP_FLAG;
                trace.internal_step = None;
            }
            trace.stop = None;
            trace.reported = false;
        }
        crate::log::info!("trace", "resume pid={} step={} from_rip={:#x} stop_event={}", pid, step, rip, stop.event);
        self.tasks[target].state = State::Runnable;
        self.prefer = Some(target);
        super::ksched::request_switch();
        Ok(0)
    }

    /// `TRACE_GETREGS(pid, buffer, 192, 0)`. Only a stopped target has a stable
    /// register file. The record is 24 little-endian words.
    pub(super) fn trace_regs(&mut self, tracer_pid: u64, pid: u64, out: u64, out_len: u64) -> Result<i64, i64> {
        if out_len != debug::REGS_BYTES as u64 || out == 0 {
            return Err(-22);
        }
        let target = self.trace_target(tracer_pid, pid)?;
        if !matches!(self.tasks[target].state, State::DebugStop) {
            return Err(-16);
        }
        let frame = self.tasks[target].frame.ok_or(-14i64)?;
        crate::log::info!("trace", "registers pid={pid} rip={:#x}", frame.rip);
        let trace = self.tasks[target].trace.as_ref().ok_or(-1i64)?;
        let stop = trace.stop.unwrap_or(Stop {
            event: stop_event::FAULT,
            signal: 0,
            status: 0,
            rip: frame.rip,
            fault_addr: 0,
            vector: 0,
            error: 0,
        });
        let words = [
            frame.r15,
            frame.r14,
            frame.r13,
            frame.r12,
            frame.r11,
            frame.r10,
            frame.r9,
            frame.r8,
            frame.rdi,
            frame.rsi,
            frame.rbp,
            frame.rbx,
            frame.rdx,
            frame.rcx,
            frame.rax,
            frame.rip,
            frame.rflags,
            frame.rsp,
            frame.cs,
            frame.ss,
            stop.vector,
            frame.error_code,
            stop.fault_addr,
            self.tasks[target].fs_base,
        ];
        let mut record = [0u8; debug::REGS_BYTES];
        for (index, value) in words.into_iter().enumerate() {
            record[index * 8..index * 8 + 8].copy_from_slice(&value.to_le_bytes());
        }
        user_output(self, out, out_len, &record)?;
        Ok(0)
    }

    /// `TRACE_READ_MEM(pid, address, buffer, length)`. Reads only while the
    /// target is stopped, only present pages, and never commits a lazy page.
    pub(super) fn trace_read_mem(&mut self, tracer_pid: u64, pid: u64, address: u64, buffer: u64, length: u64) -> Result<i64, i64> {
        if length == 0 || length > debug::MAX_READ as u64 || buffer == 0 {
            return Err(-22);
        }
        let target = self.trace_target(tracer_pid, pid)?;
        if !matches!(self.tasks[target].state, State::DebugStop) {
            return Err(-16);
        }
        {
            let tracer = self.leader_index(self.current()).ok_or(-14i64)?;
            let space = self.tasks[tracer].space.as_ref().ok_or(-14i64)?;
            if !space.validate(buffer, length as usize, true) {
                return Err(-14);
            }
        }
        let mut bytes = alloc::vec![0u8; length as usize];
        self.tasks[target].space.as_ref().ok_or(-14i64)?.debug_peek(address, &mut bytes).map_err(|_| -14i64)?;
        crate::log::info!("trace", "read pid={pid} addr={address:#x} len={length}");
        user_output(self, buffer, length, &bytes).map(|_| length as i64)
    }

    /// `TRACE_BREAK(pid, address, operation, 0)`. The address must be in an
    /// executable, present, user-owned page. The kernel owns the original byte
    /// and restores it when the breakpoint is cleared or the target exits.
    pub(super) fn trace_break(&mut self, tracer_pid: u64, pid: u64, address: u64, operation: u64) -> Result<i64, i64> {
        let target = self.trace_target(tracer_pid, pid)?;
        if !matches!(self.tasks[target].state, State::DebugStop) {
            return Err(-16);
        }
        let stopped_at = self.tasks[target].frame.as_ref().ok_or(-14i64)?.rip;
        crate::log::info!("trace", "break request pid={pid} addr={address:#x} op={operation} stopped_at={stopped_at:#x}");
        match operation {
            debug::breakpoint::SET => {
                if address == 0 {
                    return Err(-22);
                }
                let trace = self.tasks[target].trace.as_mut().ok_or(-1i64)?;
                if trace.breakpoint(address).is_some() {
                    return Ok(0);
                }
                if trace.breakpoints.len() >= debug::MAX_BREAKPOINTS {
                    return Err(-28);
                }
                let mut original = [0u8; 1];
                if self.tasks[target].space.as_ref().ok_or(-14i64)?.debug_peek(address, &mut original).is_err() {
                    crate::log::warn!("trace", "break rejected pid={pid} addr={address:#x}: not readable");
                    return Err(-22);
                }
                if address != stopped_at {
                    if self.tasks[target].space.as_mut().ok_or(-14i64)?.debug_patch_code(address, &[debug::INT3]).is_err() {
                        crate::log::warn!("trace", "break rejected pid={pid} addr={address:#x}: not executable user code");
                        return Err(-22);
                    }
                }
                let trace = self.tasks[target].trace.as_mut().ok_or(-1i64)?;
                trace.breakpoints.push(Breakpoint { addr: address, original: original[0], armed: address != stopped_at });
                crate::log::info!("trace", "break set pid={pid} addr={address:#x} original={:#x} stopped_at={stopped_at:#x}", original[0]);
                Ok(0)
            }
            debug::breakpoint::CLEAR => {
                let trace = self.tasks[target].trace.as_mut().ok_or(-1i64)?;
                let Some(index) = trace.breakpoints.iter().position(|breakpoint| breakpoint.addr == address) else {
                    return Err(-2);
                };
                let breakpoint = trace.breakpoints[index];
                if breakpoint.armed {
                    self.tasks[target]
                        .space
                        .as_mut()
                        .ok_or(-14i64)?
                        .debug_patch_code(address, &[breakpoint.original])
                        .map_err(|_| -22i64)?;
                }
                self.tasks[target].trace.as_mut().ok_or(-1i64)?.breakpoints.remove(index);
                crate::log::info!("trace", "break clear pid={pid} addr={address:#x}");
                Ok(0)
            }
            _ => Err(-22),
        }
    }

    /// `TRACE_KILL(pid, 0, 0, 0)`. The target is ended with SIGKILL; the tracer
    /// still collects its exit record through TRACE_WAIT.
    pub(super) fn trace_kill(&mut self, tracer_pid: u64, pid: u64) -> Result<i64, i64> {
        let target = self.trace_target(tracer_pid, pid)?;
        if matches!(self.tasks[target].state, State::Terminated(_)) {
            self.tasks[target].waited = true;
            return Ok(0);
        }
        if let Some(trace) = self.tasks[target].trace.as_mut() {
            trace.stop = None;
            trace.internal_step = None;
        }
        crate::log::info!("trace", "kill pid={pid} tracer={tracer_pid}");
        self.end_group_signal(target, 137, super::signal::SIGKILL);
        Ok(0)
    }

    /// Ends every trace whose tracer is exiting. A debugger never leaks a
    /// stopped or running child into the system, and no target outlives the
    /// authority that created it.
    pub(super) fn trace_orphans(&mut self, tracer_pid: u64) {
        let mut orphans = Vec::new();
        for task in &self.tasks {
            if task.leader
                && task.trace.as_ref().is_some_and(|trace| trace.tracer_pid == tracer_pid)
                && !matches!(task.state, State::Terminated(_))
            {
                orphans.push(task.pid);
            }
        }
        for pid in orphans {
            if let Some(index) = self.tasks.iter().position(|task| task.leader && task.pid == pid) {
                if let Some(trace) = self.tasks[index].trace.as_mut() {
                    trace.stop = None;
                    trace.internal_step = None;
                }
                self.end_group_signal(index, 137, super::signal::SIGKILL);
                // Nobody can collect this record now. Mark it reaped so the
                // terminated entry does not hold a task slot forever.
                if let Some(task) = self.tasks.iter_mut().find(|task| task.leader && task.pid == pid) {
                    task.trace = None;
                    task.waited = true;
                }
            }
        }
        // Exit records of already-terminal children are no longer collectable.
        for task in &mut self.tasks {
            if task.leader
                && task.trace.as_ref().is_some_and(|trace| trace.tracer_pid == tracer_pid)
                && matches!(task.state, State::Terminated(_))
            {
                task.waited = true;
            }
        }
    }
}

fn vector_is(frame: &TrapFrame, vector: u64) -> bool {
    frame.vector() == vector as u8
}
