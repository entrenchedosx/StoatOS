//! Rust side of interrupt and exception handling.
//!
//! The assembly stubs in [`super::idt`] call [`dispatch`] with a pointer to the
//! saved [`TrapFrame`]. Hardware IRQs are routed to handlers registered by
//! drivers; CPU exceptions are fatal in the kernel except for the benign ones.

use core::sync::atomic::{AtomicPtr, AtomicU64, Ordering};

use super::idt::TrapFrame;
use super::pic;

/// Vector the local APIC uses for spurious interrupts.
pub const VECTOR_APIC_SPURIOUS: u8 = 0xFF;

/// Software interrupt (DPL 0, so user code cannot raise it) by which a kernel
/// thread gives up the CPU after marking itself asleep.
pub const VECTOR_YIELD: u8 = 0x81;

const NUM_IRQS: usize = 16;

/// A hardware interrupt handler. Runs with interrupts disabled, must be short,
/// must not allocate and must not block.
pub type IrqHandler = fn();

static IRQ_HANDLERS: [AtomicPtr<()>; NUM_IRQS] = [const { AtomicPtr::new(core::ptr::null_mut()) }; NUM_IRQS];
static IRQ_COUNTS: [AtomicU64; NUM_IRQS] = [const { AtomicU64::new(0) }; NUM_IRQS];
static SPURIOUS_IRQS: AtomicU64 = AtomicU64::new(0);
static UNEXPECTED_INTERRUPTS: AtomicU64 = AtomicU64::new(0);
static BREAKPOINTS: AtomicU64 = AtomicU64::new(0);
static NMIS: AtomicU64 = AtomicU64::new(0);

/// Installs `handler` for legacy IRQ line `irq` and unmasks it at the PIC.
///
/// # Panics
/// Panics if `irq` is out of range or already has a handler.
pub fn register_irq(irq: u8, handler: IrqHandler) {
    let slot = &IRQ_HANDLERS[usize::from(irq)];
    let installed = slot.compare_exchange(core::ptr::null_mut(), handler as *mut (), Ordering::AcqRel, Ordering::Acquire).is_ok();
    assert!(installed, "IRQ {irq} already has a handler");
    pic::set_masked(irq, false);
}

/// Number of times IRQ line `irq` has fired.
pub fn irq_count(irq: u8) -> u64 {
    IRQ_COUNTS[usize::from(irq)].load(Ordering::Relaxed)
}

/// Number of breakpoint exceptions (`int3`) handled so far.
pub fn breakpoint_count() -> u64 {
    BREAKPOINTS.load(Ordering::Relaxed)
}

/// Number of spurious PIC interrupts ignored.
pub fn spurious_count() -> u64 {
    SPURIOUS_IRQS.load(Ordering::Relaxed)
}

/// Common Rust entry for every vector; called from the assembly stubs.
pub extern "C" fn dispatch(frame: &mut TrapFrame) {
    let vector = frame.vector();
    if vector == 0x80 {
        let started = crate::latency::now();
        // Read the number first: the call overwrites it with the result.
        let number = frame.rax;
        crate::process::syscall(frame, started, number);
        return;
    }
    if vector == VECTOR_YIELD {
        // Raised by kernel threads that have just marked themselves asleep.
        crate::process::yield_trap(frame);
        return;
    }
    if vector == crate::drivers::virtio_blk::MSI_VECTOR {
        // Message-signalled completion from the disk; acknowledged at the local
        // APIC (there is no PIC line behind it).
        let started = crate::latency::now();
        crate::drivers::virtio_blk::msi_interrupt();
        super::apic::eoi();
        crate::process::irq_tail(frame);
        crate::latency::note(crate::latency::Section::Irq, started);
        return;
    }
    if vector == crate::drivers::virtio_net::MSI_VECTOR {
        // Message-signalled receive notification from the NIC. The handler
        // only acknowledges it and records that frames are waiting; the stack
        // polls the used ring from task context.
        let started = crate::latency::now();
        crate::drivers::virtio_net::msi_interrupt();
        super::apic::eoi();
        crate::process::irq_tail(frame);
        crate::latency::note(crate::latency::Section::Irq, started);
        return;
    }
    if frame.is_user() && vector < 32 && !matches!(vector, 2 | 18) {
        crate::process::fault(frame);
        return;
    }
    match vector {
        0..=31 => handle_exception(frame),
        v if (pic::IRQ_BASE..pic::IRQ_BASE + 16).contains(&v) => {
            let started = crate::latency::now();
            handle_irq(v - pic::IRQ_BASE);
            if v == pic::IRQ_BASE {
                crate::process::on_timer(frame);
            }
            // A completion interrupt may have woken a thread; run it now rather
            // than at the next timer tick.
            crate::process::irq_tail(frame);
            crate::latency::note(crate::latency::Section::Irq, started);
        }
        VECTOR_APIC_SPURIOUS => {
            // Local APIC spurious interrupts must not be acknowledged.
            SPURIOUS_IRQS.fetch_add(1, Ordering::Relaxed);
        }
        v => {
            UNEXPECTED_INTERRUPTS.fetch_add(1, Ordering::Relaxed);
            crate::log::warn!("interrupt", "unexpected interrupt vector {v:#04x}");
        }
    }
}

fn handle_irq(irq: u8) {
    if pic::is_spurious(irq) {
        SPURIOUS_IRQS.fetch_add(1, Ordering::Relaxed);
        return;
    }
    IRQ_COUNTS[usize::from(irq)].fetch_add(1, Ordering::Relaxed);
    let raw = IRQ_HANDLERS[usize::from(irq)].load(Ordering::Acquire);
    if raw.is_null() {
        crate::log::warn!("interrupt", "IRQ {irq} fired with no handler; masking it");
        pic::set_masked(irq, true);
    } else {
        // SAFETY: only `register_irq` stores into the table, and it only ever
        // stores valid `fn()` pointers.
        let handler = unsafe { core::mem::transmute::<*mut (), IrqHandler>(raw) };
        handler();
    }
    pic::end_of_interrupt(irq);
}

fn handle_exception(frame: &mut TrapFrame) {
    match frame.vector() {
        2 => {
            // Non-maskable interrupt: report and resume. Real hardware raises
            // these for memory errors; there is nothing safe to recover here.
            NMIS.fetch_add(1, Ordering::Relaxed);
            crate::log::warn!("interrupt", "NMI at {:#018x}", frame.rip);
        }
        3 => {
            BREAKPOINTS.fetch_add(1, Ordering::Relaxed);
            crate::log::debug!("interrupt", "breakpoint at {:#018x}", frame.rip);
        }
        _ => crate::fatal::cpu_exception(frame),
    }
}

/// Human-readable name for an exception vector.
pub fn exception_name(vector: u8) -> &'static str {
    match vector {
        0 => "Divide Error (#DE)",
        1 => "Debug (#DB)",
        2 => "Non-Maskable Interrupt",
        3 => "Breakpoint (#BP)",
        4 => "Overflow (#OF)",
        5 => "Bound Range Exceeded (#BR)",
        6 => "Invalid Opcode (#UD)",
        7 => "Device Not Available (#NM)",
        8 => "Double Fault (#DF)",
        9 => "Coprocessor Segment Overrun",
        10 => "Invalid TSS (#TS)",
        11 => "Segment Not Present (#NP)",
        12 => "Stack-Segment Fault (#SS)",
        13 => "General Protection Fault (#GP)",
        14 => "Page Fault (#PF)",
        16 => "x87 Floating-Point Exception (#MF)",
        17 => "Alignment Check (#AC)",
        18 => "Machine Check (#MC)",
        19 => "SIMD Floating-Point Exception (#XM)",
        20 => "Virtualization Exception (#VE)",
        21 => "Control Protection Exception (#CP)",
        28 => "Hypervisor Injection Exception (#HV)",
        29 => "VMM Communication Exception (#VC)",
        30 => "Security Exception (#SX)",
        _ => "Reserved Exception",
    }
}
