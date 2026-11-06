//! Fatal-error handling: CPU exceptions and kernel panics.
//!
//! Everything here runs with the kernel in an unknown state, so it avoids the
//! heap, never blocks on a lock and tolerates unmapped memory. A report is built
//! in fixed-size buffers, written to the serial console, handed to the display
//! hook (if the graphics stack registered one) and then the machine halts.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use tiger_util::fixedstr::FixedString;
use x86_64::registers::control::{Cr0, Cr2, Cr3, Cr4};

use crate::arch::idt::TrapFrame;
use crate::arch::{self, interrupts, stack};
use crate::memory::paging;

/// Longest report line retained for the on-screen display.
pub const LINE_CAPACITY: usize = 110;
/// Maximum lines in an on-screen report.
pub const MAX_LINES: usize = 44;

/// A fatal-error report: a title and monospaced lines of text.
pub struct Report {
    pub title: &'static str,
    pub lines: [FixedString<LINE_CAPACITY>; MAX_LINES],
    pub count: usize,
}

impl Report {
    fn new(title: &'static str) -> Self {
        Self { title, lines: [const { FixedString::new() }; MAX_LINES], count: 0 }
    }

    /// Appends one formatted line (silently dropped when the report is full).
    fn line(&mut self, args: core::fmt::Arguments<'_>) {
        if self.count < MAX_LINES {
            let _ = self.lines[self.count].write_fmt(args);
            self.count += 1;
        }
    }

    /// The populated lines.
    pub fn lines(&self) -> &[FixedString<LINE_CAPACITY>] {
        &self.lines[..self.count]
    }
}

/// Callback that renders a [`Report`] on the display.
pub type ScreenHook = fn(&Report);

static SCREEN_HOOK: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static FATAL_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

/// Registers the function used to draw fatal reports on screen.
pub fn set_screen_hook(hook: ScreenHook) {
    SCREEN_HOOK.store(hook as *mut (), Ordering::Release);
}

/// Whether the system has already entered the fatal path.
pub fn in_progress() -> bool {
    FATAL_IN_PROGRESS.load(Ordering::Acquire)
}

/// Reports an unrecoverable CPU exception and halts.
pub fn cpu_exception(frame: &TrapFrame) -> ! {
    if FATAL_IN_PROGRESS.swap(true, Ordering::AcqRel) {
        // A fault inside the fatal path itself: nothing safe is left but to stop.
        crate::log::emergency(format_args!("\n*** nested fatal exception (vector {}) ***\n", frame.vector()));
        terminate(false);
    }
    arch::disable_interrupts();

    let vector = frame.vector();
    let mut r = Report::new("KERNEL EXCEPTION");
    r.line(format_args!("{} - vector {}, error code {:#x}", interrupts::exception_name(vector), vector, frame.error_code));

    if vector == 14 {
        describe_page_fault(&mut r, frame);
    } else if vector == 8 {
        let cr2 = Cr2::read_raw();
        if stack::is_guard_page(cr2) || stack::is_guard_page(frame.rsp) || stack::is_guard_page(frame.rsp.wrapping_sub(8)) {
            r.line(format_args!("Cause: kernel stack overflow (a stack guard page was hit)"));
        } else {
            r.line(format_args!("Cause: an exception occurred while delivering another exception"));
        }
    }

    r.line(format_args!("RIP {:#018x}  CS {:#06x}  RFLAGS {:#010x}", frame.rip, frame.cs, frame.rflags));
    r.line(format_args!("RSP {:#018x}  SS {:#06x}", frame.rsp, frame.ss));
    r.line(format_args!("RAX {:#018x}  RBX {:#018x}  RCX {:#018x}", frame.rax, frame.rbx, frame.rcx));
    r.line(format_args!("RDX {:#018x}  RSI {:#018x}  RDI {:#018x}", frame.rdx, frame.rsi, frame.rdi));
    r.line(format_args!("RBP {:#018x}  R8  {:#018x}  R9  {:#018x}", frame.rbp, frame.r8, frame.r9));
    r.line(format_args!("R10 {:#018x}  R11 {:#018x}  R12 {:#018x}", frame.r10, frame.r11, frame.r12));
    r.line(format_args!("R13 {:#018x}  R14 {:#018x}  R15 {:#018x}", frame.r13, frame.r14, frame.r15));
    r.line(format_args!(
        "CR0 {:#010x}  CR2 {:#018x}  CR3 {:#018x}  CR4 {:#010x}",
        Cr0::read_raw(),
        Cr2::read_raw(),
        Cr3::read().0.start_address().as_u64(),
        Cr4::read_raw()
    ));
    r.line(format_args!("Backtrace (resolve with addr2line against the kernel ELF):"));
    r.line(format_args!("  #0 {:#018x}", frame.rip));
    walk_backtrace(frame.rbp, 1, &mut r);

    finish(&r)
}

/// Reports a kernel panic and halts.
pub fn kernel_panic(message: &str, location: Option<(&str, u32)>) -> ! {
    arch::disable_interrupts();
    if FATAL_IN_PROGRESS.swap(true, Ordering::AcqRel) {
        crate::log::emergency(format_args!("\n*** nested panic: {message} ***\n"));
        terminate(false);
    }

    let mut r = Report::new("KERNEL PANIC");
    // Wrap the message over several lines so long panic texts stay readable.
    for chunk in wrap(message, LINE_CAPACITY - 2).take(6) {
        r.line(format_args!("{chunk}"));
    }
    if let Some((file, line)) = location {
        r.line(format_args!("at {file}:{line}"));
    }
    let rbp: u64;
    // SAFETY: reads the frame-pointer register; no memory is touched.
    unsafe { core::arch::asm!("mov {}, rbp", out(reg) rbp, options(nomem, nostack, preserves_flags)) };
    r.line(format_args!("Backtrace (resolve with addr2line against the kernel ELF):"));
    walk_backtrace(rbp, 0, &mut r);

    finish(&r)
}

fn finish(report: &Report) -> ! {
    crate::log::emergency(format_args!("\n*** {} ***\n", report.title));
    for line in report.lines() {
        crate::log::emergency(format_args!("{}\n", line.as_str()));
    }
    crate::log::emergency(format_args!("*** system halted ***\n"));

    let hook = SCREEN_HOOK.load(Ordering::Acquire);
    if !hook.is_null() {
        // SAFETY: only `set_screen_hook` stores here, and it stores `ScreenHook`s.
        let hook = unsafe { core::mem::transmute::<*mut (), ScreenHook>(hook) };
        hook(report);
    }
    terminate(false)
}

/// Stops the machine. Under `qemu-exit` the emulator is asked to quit so test
/// harnesses see the outcome instead of waiting for a timeout.
pub fn terminate(success: bool) -> ! {
    #[cfg(feature = "qemu-exit")]
    // SAFETY: port 0xF4 is the isa-debug-exit device the test harness attaches;
    // writing it only terminates the emulator.
    unsafe {
        x86_64::instructions::port::Port::<u32>::new(0xF4).write(if success { 0x10 } else { 0x03 });
    }
    let _ = success;
    arch::halt_forever()
}

fn describe_page_fault(r: &mut Report, frame: &TrapFrame) {
    let cr2 = Cr2::read_raw();
    let e = frame.error_code;
    let access = if e & (1 << 4) != 0 {
        "instruction fetch"
    } else if e & (1 << 1) != 0 {
        "write"
    } else {
        "read"
    };
    let kind = if e & 1 != 0 { "protection violation" } else { "page not present" };
    r.line(format_args!(
        "Cause: {access} of {cr2:#018x} caused a {kind}{}{}",
        if e & (1 << 2) != 0 { " (user mode)" } else { "" },
        if e & (1 << 3) != 0 { " (reserved bit set in page table)" } else { "" },
    ));
    if cr2 < 4096 {
        r.line(format_args!("Hint: address is in the first page - almost certainly a null pointer dereference"));
    } else if stack::is_guard_page(cr2) {
        r.line(format_args!("Hint: address is a kernel stack guard page - kernel stack overflow"));
    } else if e & (1 << 4) != 0 && e & 1 != 0 {
        r.line(format_args!("Hint: executed memory that is mapped no-execute (data executed as code?)"));
    }
}

fn walk_backtrace(mut rbp: u64, first_index: usize, r: &mut Report) {
    if crate::memory::hhdm_offset() == 0 {
        return; // page-table walking needs the direct map
    }
    for depth in 0..24 {
        if rbp % 8 != 0 || rbp < 0xffff_8000_0000_0000 {
            break;
        }
        if !paging::is_mapped_in_active_space(rbp) || !paging::is_mapped_in_active_space(rbp + 8) {
            break;
        }
        // SAFETY: both words were just verified mapped in the live page tables.
        let (next, ret) = unsafe { (*(rbp as *const u64), *((rbp + 8) as *const u64)) };
        if ret == 0 {
            break;
        }
        r.line(format_args!("  #{} {:#018x}", first_index + depth, ret));
        if next <= rbp || next - rbp > 1024 * 1024 {
            break;
        }
        rbp = next;
    }
}

/// Splits `text` into chunks of at most `width` bytes on character boundaries.
fn wrap(text: &str, width: usize) -> impl Iterator<Item = &str> {
    let mut rest = text;
    core::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut cut = rest.len().min(width);
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        // Prefer breaking at a newline inside the window.
        if let Some(nl) = rest[..cut].find('\n') {
            let (head, tail) = rest.split_at(nl);
            rest = &tail[1..];
            return Some(head);
        }
        let (head, tail) = rest.split_at(cut);
        rest = tail;
        Some(head)
    })
}
