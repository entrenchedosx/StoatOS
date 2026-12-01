//! Rust side of interrupt and exception handling.
//!
//! The assembly stubs in [`super::idt`] call [`dispatch`] with a pointer to the
//! saved [`TrapFrame`]. Hardware IRQs are routed to handlers registered by
//! drivers; CPU exceptions are fatal in the kernel except for the benign ones.

use core::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, Ordering};

use super::idt::TrapFrame;
use super::{apic, pic};
use crate::sync::SpinLock;

/// Vector the local APIC uses for spurious interrupts.
pub const VECTOR_APIC_SPURIOUS: u8 = 0xFF;

/// Software interrupt (DPL 0, so user code cannot raise it) by which a kernel
/// thread gives up the CPU after marking itself asleep.
pub const VECTOR_YIELD: u8 = 0x81;

const NUM_IRQS: usize = 16;

/// First vector reserved for IOAPIC-delivered device interrupts. Vectors
/// `0x60..=0x7f` do not overlap exceptions, the legacy PIC (0x20..=0x2f),
/// syscall 0x80, or the driver-assigned MSI vectors (0x50/0x51).
pub const IOAPIC_VECTOR_BASE: u8 = 0x60;
const IOAPIC_VECTORS: usize = 32;

/// A hardware interrupt handler. Runs with interrupts disabled, must be short,
/// must not allocate and must not block.
pub type IrqHandler = fn();

static IRQ_HANDLERS: [AtomicPtr<()>; NUM_IRQS] = [const { AtomicPtr::new(core::ptr::null_mut()) }; NUM_IRQS];
static IRQ_COUNTS: [AtomicU64; NUM_IRQS] = [const { AtomicU64::new(0) }; NUM_IRQS];
/// One handler per allocatable IOAPIC vector.
static IOAPIC_HANDLERS: [AtomicPtr<()>; IOAPIC_VECTORS] = [const { AtomicPtr::new(core::ptr::null_mut()) }; IOAPIC_VECTORS];
static IOAPIC_COUNTS: [AtomicU64; IOAPIC_VECTORS] = [const { AtomicU64::new(0) }; IOAPIC_VECTORS];
static IOAPIC_GSIS: [AtomicU32; IOAPIC_VECTORS] = [const { AtomicU32::new(u32::MAX) }; IOAPIC_VECTORS];
static IOAPIC_REGISTER_LOCK: SpinLock<()> = SpinLock::new("ioapic-register", ());
static SPURIOUS_IRQS: AtomicU64 = AtomicU64::new(0);
static UNEXPECTED_INTERRUPTS: AtomicU64 = AtomicU64::new(0);
static BREAKPOINTS: AtomicU64 = AtomicU64::new(0);
static NMIS: AtomicU64 = AtomicU64::new(0);
/// RIP of the most recent NMI that was not a TLB shootdown. Reported through
/// diagnostics instead of logging from the NMI stack: logging can allocate and
/// can deadlock if the NMI interrupted the logger or allocator.
static NMI_LAST_RIP: AtomicU64 = AtomicU64::new(0);

/// Installs `handler` for legacy IRQ line `irq` and unmasks it at the PIC.
///
/// # Panics
/// Panics if `irq` is out of range or already has a handler.
pub fn register_irq(irq: u8, handler: IrqHandler) {
    register_irq_named(irq, handler, "legacy");
}

/// Installs a legacy PIC handler under a diagnostic owner name. The name is
/// logged but does not outlive the call.
pub fn register_irq_named(irq: u8, handler: IrqHandler, owner: &'static str) {
    let slot = &IRQ_HANDLERS[usize::from(irq)];
    let installed = slot.compare_exchange(core::ptr::null_mut(), handler as *mut (), Ordering::AcqRel, Ordering::Acquire).is_ok();
    assert!(installed, "IRQ {irq} already has a handler");
    pic::set_masked(irq, false);
    crate::log::info!("interrupt", "legacy IRQ {irq} claimed by {owner}");
}

/// Releases a legacy PIC handler and masks the line. Returns false when no
/// handler was installed.
pub fn unregister_irq(irq: u8) -> bool {
    if usize::from(irq) >= NUM_IRQS {
        return false;
    }
    let slot = &IRQ_HANDLERS[usize::from(irq)];
    let previous = slot.swap(core::ptr::null_mut(), Ordering::AcqRel);
    pic::set_masked(irq, true);
    !previous.is_null()
}

/// Allocates a vector, programs an IOAPIC redirection entry for `gsi`, masks
/// the corresponding legacy PIC line when the GSI is in the ISA range, and
/// installs `handler`. Returns the vector, or `None` if every vector is in use
/// or the controller cannot route the GSI. The driver must call
/// [`unregister_ioapic_irq`] when it releases the device.
pub fn register_ioapic_irq(gsi: u32, flags: u16, handler: IrqHandler, owner: &'static str) -> Option<u8> {
    let _guard = IOAPIC_REGISTER_LOCK.lock();
    for slot in 0..IOAPIC_VECTORS {
        if !IOAPIC_HANDLERS[slot].load(Ordering::Acquire).is_null() || IOAPIC_GSIS[slot].load(Ordering::Relaxed) != u32::MAX {
            continue;
        }
        let vector = IOAPIC_VECTOR_BASE + slot as u8;
        let Ok(route) = apic::route_gsi(gsi, vector, flags) else { continue };
        // Both controllers must never deliver the same ISA line. Masking the
        // PIC line after the IOAPIC entry is programmed prevents the window in
        // which a level interrupt could be delivered twice.
        if route.gsi < 16 {
            pic::set_masked(route.gsi as u8, true);
        }
        IOAPIC_GSIS[slot].store(gsi, Ordering::Release);
        IOAPIC_COUNTS[slot].store(0, Ordering::Relaxed);
        IOAPIC_HANDLERS[slot].store(handler as *mut (), Ordering::Release);
        crate::log::info!("interrupt", "IOAPIC GSI {gsi} claimed by {owner} on vector {vector:#x}");
        return Some(vector);
    }
    None
}

/// Masks the GSI and clears its vector. Pending hardware is left asserted, so
/// the device driver must quiesce the device before calling this.
pub fn unregister_ioapic_irq(vector: u8) -> bool {
    let slot = usize::from(vector.wrapping_sub(IOAPIC_VECTOR_BASE));
    if slot >= IOAPIC_VECTORS {
        return false;
    }
    let gsi = IOAPIC_GSIS[slot].swap(u32::MAX, Ordering::AcqRel);
    if gsi == u32::MAX {
        return false;
    }
    apic::mask_gsi(gsi);
    apic::forget_route(vector);
    IOAPIC_HANDLERS[slot].store(core::ptr::null_mut(), Ordering::Release);
    crate::log::info!("interrupt", "IOAPIC GSI {gsi} released from vector {vector:#x}");
    true
}

/// Number of times IRQ line `irq` has fired.
pub fn irq_count(irq: u8) -> u64 {
    IRQ_COUNTS[usize::from(irq)].load(Ordering::Relaxed)
}

/// Number of times an IOAPIC vector has fired.
pub fn ioapic_count(vector: u8) -> u64 {
    let slot = usize::from(vector.wrapping_sub(IOAPIC_VECTOR_BASE));
    if slot < IOAPIC_VECTORS { IOAPIC_COUNTS[slot].load(Ordering::Relaxed) } else { 0 }
}

/// Per-vector IOAPIC interrupt accounting for `/sys/interrupts`.
pub fn ioapic_counts_text() -> alloc::string::String {
    let mut out = alloc::string::String::new();
    for (slot, entry) in IOAPIC_GSIS.iter().enumerate() {
        let gsi = entry.load(Ordering::Relaxed);
        if gsi != u32::MAX {
            out.push_str(&alloc::format!(
                "vector {:#04x} gsi={} count={}\n",
                IOAPIC_VECTOR_BASE + slot as u8,
                gsi,
                ioapic_count(IOAPIC_VECTOR_BASE + slot as u8)
            ));
        }
    }
    out
}

/// Number of NMIs that were not recognised as StoatOS TLB requests. Read from
/// task context so a real-hardware NMI never has to log from its IST stack.
pub fn nmi_count() -> u64 {
    NMIS.load(Ordering::Acquire)
}

/// RIP of the most recent non-TLB NMI, or zero if none has been recorded.
pub fn last_nmi_rip() -> u64 {
    NMI_LAST_RIP.load(Ordering::Acquire)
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
    if vector == crate::arch::smp::VECTOR_SMP_PING {
        crate::arch::smp::on_ipi();
        return;
    }
    if vector == crate::arch::smp::VECTOR_SMP_TLB {
        crate::arch::smp::on_tlb_ipi();
        return;
    }
    if vector == crate::arch::smp::VECTOR_SMP_RESCHED {
        crate::arch::smp::on_resched(frame);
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
    if (IOAPIC_VECTOR_BASE..IOAPIC_VECTOR_BASE + IOAPIC_VECTORS as u8).contains(&vector) {
        let started = crate::latency::now();
        handle_ioapic(vector);
        // Device interrupts delivered by the IOAPIC are acknowledged at the
        // local APIC. The legacy PIC EOI is not involved.
        apic::eoi();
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

fn handle_ioapic(vector: u8) {
    let slot = usize::from(vector - IOAPIC_VECTOR_BASE);
    IOAPIC_COUNTS[slot].fetch_add(1, Ordering::Relaxed);
    let raw = IOAPIC_HANDLERS[slot].load(Ordering::Acquire);
    if raw.is_null() {
        // A vector without an owner cannot be acknowledged safely in software:
        // mask its input and leave the device state to the driver's timeout.
        let gsi = IOAPIC_GSIS[slot].load(Ordering::Relaxed);
        if gsi != u32::MAX {
            apic::mask_gsi(gsi);
        }
        SPURIOUS_IRQS.fetch_add(1, Ordering::Relaxed);
        crate::log::warn!("interrupt", "unowned IOAPIC vector {vector:#04x} masked");
        return;
    }
    // SAFETY: only `register_ioapic_irq` stores into this table, and only a
    // valid `fn()` pointer.
    let handler = unsafe { core::mem::transmute::<*mut (), IrqHandler>(raw) };
    handler();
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
            // A TLB shootdown uses NMI delivery so a target stays reachable
            // while interrupts are disabled in a kernel critical section. The
            // handler only performs a CR3 reload and publishes an atomic
            // acknowledgement; it takes no scheduler or publisher locks.
            let cpu = crate::arch::smp::cpu_index();
            if crate::arch::smp::take_tlb_nmi(cpu) {
                // NMI has no local-APIC in-service entry, so this path must not
                // EOI. It only reloads CR3 and publishes an atomic ack.
                crate::arch::smp::on_tlb_nmi();
                return;
            }
            // Real hardware raises NMIs for memory errors; there is nothing
            // safe to recover here. Record the location without allocating or
            // logging from the NMI stack.
            NMIS.fetch_add(1, Ordering::Relaxed);
            NMI_LAST_RIP.store(frame.rip, Ordering::Release);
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
