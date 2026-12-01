//! Secondary-processor startup and per-CPU identity.
//!
//! Limine parks every firmware-discovered AP and releases it when the kernel
//! writes that CPU's `goto_address`. The AP entry configures the StoatOS GDT,
//! IDT, FPU/SSE control registers and local APIC, records that it is online,
//! then enters a per-CPU idle task. Once `process::init` publishes the
//! scheduler, every online processor picks tasks from the shared run queue; the
//! BSP's calibrated timer broadcasts reschedule IPIs so secondaries preempt on
//! the same boundary.

use alloc::format;
use alloc::string::String;
use core::arch::global_asm;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::arch::idt::TrapFrame;
use crate::arch::stack::KernelStack;
use crate::boot;
use crate::boot::limine::MpInfo;
use crate::sync::SpinLock;
use x86_64::PhysAddr;
use x86_64::registers::control::{Cr3, Cr3Flags};
use x86_64::registers::model_specific::Msr;
use x86_64::structures::paging::PhysFrame;

pub const MAX_CPUS: usize = 8;

/// Per-CPU scratch MSR holding the logical CPU index. It is architectural
/// state, so a scheduling decision never depends on a memory-mapped LAPIC read
/// or a global table lookup. Userspace cannot read or write it.
const MSR_TSC_AUX: u32 = 0xC000_0103;

fn set_cpu_index(index: usize) {
    // SAFETY: TSC_AUX is a per-CPU, ring-0 scratch MSR on x86-64. StoatOS does
    // not use RDTSCP's auxiliary value for anything else.
    unsafe { Msr::new(MSR_TSC_AUX).write(index as u64) }
}

/// IPI vector used to prove that a secondary processor is executing StoatOS
/// interrupt code. It is above the syscall/yield vectors and below the IOAPIC
/// range; no device owns it.
pub const VECTOR_SMP_PING: u8 = 0x82;
/// IPI used to invalidate one translation on every other online CPU.
pub const VECTOR_SMP_TLB: u8 = 0x83;
/// IPI that gives a secondary processor a scheduling event. The BSP owns the
/// only calibrated timer, so it broadcasts this vector on its own tick; an AP
/// handles it exactly like a timer interrupt (accounting, wake-ups and a
/// bounded reschedule) without needing a second, unsynchronised time source.
pub const VECTOR_SMP_RESCHED: u8 = 0x84;

struct Cpu {
    apic_id: AtomicU32,
    online: AtomicBool,
    started_ms: AtomicU64,
    pings: AtomicU64,
    tlb_acks: AtomicU64,
    /// Last TLB shootdown sequence this CPU finished. A monotonic ack counter
    /// alone can mistake an old IPI for the acknowledgement of a newer
    /// invalidation; the caller waits for this exact sequence instead.
    tlb_seen: AtomicU64,
    ticks: AtomicU64,
}

impl Cpu {
    const fn new() -> Self {
        Self {
            apic_id: AtomicU32::new(u32::MAX),
            online: AtomicBool::new(false),
            started_ms: AtomicU64::new(0),
            pings: AtomicU64::new(0),
            tlb_acks: AtomicU64::new(0),
            tlb_seen: AtomicU64::new(0),
            ticks: AtomicU64::new(0),
        }
    }
}

static CPUS: [Cpu; MAX_CPUS] = [const { Cpu::new() }; MAX_CPUS];
static DETECTED: AtomicU32 = AtomicU32::new(1);
static ONLINE: AtomicU32 = AtomicU32::new(0);
static BSP_APIC_ID: AtomicU32 = AtomicU32::new(u32::MAX);
static BSP_CR3: AtomicU64 = AtomicU64::new(0);
static TLB_PAGE: AtomicU64 = AtomicU64::new(0);
/// Even values are stable request generations, odd values mean a publisher is
/// between the generation and payload stores. This is a seqlock so a target can
/// never pair an old sequence with a newer page (see `on_tlb_ipi`).
static TLB_SEQUENCE: AtomicU64 = AtomicU64::new(0);
/// Serialises publishers. Without it two CPUs could interleave `TLB_PAGE` and
/// `TLB_SEQUENCE`, and the older shooter could accept an acknowledgement after
/// a target had flushed the newer page instead of the older one.
static TLB_LOCK: SpinLock<()> = SpinLock::new("smp-tlb", ());
/// A CPU already waiting in `shootdown` must not re-enter it from a timer
/// interrupt and spin on the lock held by its own outer invocation. A nested
/// request returns zero acknowledgements, which every caller treats as a
/// failed barrier (frames remain deferred).
static TLB_ACTIVE: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];
/// A mapping permission or presence change needs a remote invalidation even
/// when it does not free a frame (for example `mprotect`).
static TLB_DIRTY: AtomicBool = AtomicBool::new(false);
/// Diagnostic count of IPIs that reached the TLB handler, before APIC identity
/// and sequence validation. It distinguishes missing delivery from a handler
/// that cannot identify or acknowledge its CPU.
static TLB_IPIS: AtomicU64 = AtomicU64::new(0);
/// Requests whose local APIC id had no CPU slot. Counted rather than logged:
/// this runs in the NMI path and must not allocate or take a log lock.
static TLB_ORPHAN_IPIS: AtomicU64 = AtomicU64::new(0);
/// Number of published shootdowns by scope and the number of remote NMIs sent.
/// These make the cost of the invalidation path observable without timing it
/// from a guest, where TCG timing is not representative of hardware.
static TLB_PAGE_SHOOTDOWNS: AtomicU64 = AtomicU64::new(0);
static TLB_FULL_SHOOTDOWNS: AtomicU64 = AtomicU64::new(0);
static TLB_REMOTE_TARGETS: AtomicU64 = AtomicU64::new(0);
/// A target CPU has a pending NMI-based TLB request. NMI delivery is not
/// masked by IF, so a CPU spinning in a kernel critical section can still
/// invalidate its translations and acknowledge before the publisher times out.
static TLB_NMI_PENDING: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];
static START_LOCK: SpinLock<()> = SpinLock::new("smp-start", ());
/// Set once the scheduler exists and an AP may enter it. Before this, an AP
/// only services IPIs and halts; it never touches the task table.
static SCHEDULER_READY: AtomicBool = AtomicBool::new(false);
/// BSP scheduling events sent to secondary processors (diagnostic).
static RESCHED_IPS: AtomicU64 = AtomicU64::new(0);

/// The bootloader hands an AP a stack in its own address space. StoatOS
/// switches to this kernel-image stack before loading the BSP's CR3, because
/// the BSP's dynamically mapped MMIO and page tables are not guaranteed to be
/// present in the bootloader's per-CPU page tables.
const AP_STACK_BYTES: usize = 32 * 1024;
static AP_STACKS: [KernelStack<AP_STACK_BYTES>; MAX_CPUS] = [const { KernelStack::new() }; MAX_CPUS];

pub fn ap_stack_top(index: usize) -> u64 {
    AP_STACKS[index.min(MAX_CPUS - 1)].top()
}

pub fn ap_stack_top_guard(index: usize) -> u64 {
    AP_STACKS[index.min(MAX_CPUS - 1)].guard_base()
}

global_asm!(
    r#"
    .section .text.smp, "ax", @progbits
    .global smp_ap_trampoline
smp_ap_trampoline:
    mov rsp, [rdi + 24]
    and rsp, -16
    call smp_ap_entry_rust
    ud2

    .global smp_ap_park_trampoline
smp_ap_park_trampoline:
    mov rsp, [rdi + 24]
    and rsp, -16
    cli
1:
    hlt
    jmp 1b
    "#
);

unsafe extern "C" {
    fn smp_ap_trampoline(info: *mut MpInfo) -> !;
    fn smp_ap_park_trampoline(info: *mut MpInfo) -> !;
}

fn index_for_apic(id: u32) -> Option<usize> {
    CPUS.iter().position(|cpu| cpu.apic_id.load(Ordering::Acquire) == id)
}

fn claim_slot(id: u32) -> Option<usize> {
    if let Some(index) = index_for_apic(id) {
        return Some(index);
    }
    for (index, cpu) in CPUS.iter().enumerate().skip(1) {
        if cpu.apic_id.compare_exchange(u32::MAX, id, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            return Some(index);
        }
    }
    None
}

/// Records the BSP and the firmware CPU count. Called after ACPI and the BSP
/// local APIC are initialized, before any AP is released.
pub fn init_bsp() {
    let id = crate::arch::apic::id();
    BSP_CR3.store(Cr3::read().0.start_address().as_u64(), Ordering::Release);
    BSP_APIC_ID.store(id, Ordering::Release);
    set_cpu_index(0);
    CPUS[0].apic_id.store(id, Ordering::Release);
    CPUS[0].online.store(true, Ordering::Release);
    CPUS[0].started_ms.store(crate::time::uptime_ms(), Ordering::Relaxed);
    ONLINE.store(1, Ordering::Release);
    let detected = boot::mp()
        .map_or_else(|| crate::acpi::platform().map_or(1, |platform| platform.enabled_processors().max(1)), |mp| mp.cpus().len().max(1));
    DETECTED.store(detected.min(MAX_CPUS) as u32, Ordering::Release);
    crate::log::info!("smp", "BSP apic_id={id}; {detected} processor(s) detected, 1 online");
}

/// Releases every non-BSP processor reported by Limine. Each AP must report
/// online within two seconds; a missing AP is logged and does not abort boot.
pub fn start_aps() -> usize {
    let _guard = START_LOCK.lock();
    let Some(mp) = boot::mp() else {
        crate::log::warn!("smp", "bootloader provided no MP response; running single-CPU");
        return 0;
    };
    let bsp = BSP_APIC_ID.load(Ordering::Acquire);
    let mut started = 0;
    for &raw_info in mp.cpus() {
        if raw_info.is_null() {
            continue;
        }
        // SAFETY: Limine guarantees each non-null entry points at a live
        // `limine_mp_info` in its reclaimable memory.
        let info = unsafe { &mut *(raw_info as *mut MpInfo) };
        if info.lapic_id == bsp {
            continue;
        }
        let Some(index) = claim_slot(info.lapic_id) else {
            crate::log::warn!("smp", "no per-CPU slot for apic_id={}", info.lapic_id);
            continue;
        };
        // The AP entry receives this structure in RDI. Writing the address is
        // the documented release operation; it must be the last store.
        info.extra_argument = ap_stack_top(index);
        info.goto_address.store(smp_ap_trampoline as *const () as usize as u64, Ordering::Release);
        let mut deadline = crate::time::Deadline::after_ms(2_000);
        while !CPUS[index].online.load(Ordering::Acquire) && !deadline.expired() {
            core::hint::spin_loop();
        }
        if CPUS[index].online.load(Ordering::Acquire) {
            started += 1;
            crate::log::info!(
                "smp",
                "AP cpu={index} apic_id={} online at {} ms",
                info.lapic_id,
                CPUS[index].started_ms.load(Ordering::Relaxed)
            );
        } else {
            crate::log::warn!("smp", "AP apic_id={} did not come online", info.lapic_id);
        }
    }
    crate::log::info!("smp", "{} secondary processor(s) online", ONLINE.load(Ordering::Acquire) - 1);
    started
}

/// Releases every non-BSP processor into a permanent `cli; hlt` loop on a
/// kernel-image stack. This is the safe `nosmp` diagnostic mode: no AP loads
/// StoatOS state, enters the scheduler, or keeps a bootloader stack alive after
/// bootloader memory is reclaimed. Returns how many APs were parked.
pub fn park_aps() -> usize {
    let Some(mp) = boot::mp() else { return 0 };
    let bsp = BSP_APIC_ID.load(Ordering::Acquire);
    let mut parked = 0;
    for &raw_info in mp.cpus() {
        if raw_info.is_null() {
            continue;
        }
        // SAFETY: Limine guarantees a live, writable MP record per non-null
        // entry; only the parking address and stack argument are written.
        let info = unsafe { &mut *(raw_info as *mut MpInfo) };
        if info.lapic_id == bsp {
            continue;
        }
        let Some(index) = claim_slot(info.lapic_id) else { continue };
        info.extra_argument = ap_stack_top(index);
        // SAFETY: the stub only changes RSP to a mapped kernel stack and halts;
        // it never returns to the bootloader's parking code.
        info.goto_address.store(smp_ap_park_trampoline as *const () as usize as u64, Ordering::Release);
        parked += 1;
    }
    parked
}

/// Entry point called by Limine on a parked AP. Interrupts are disabled and the
/// bootloader supplies a 64 KiB stack; the function never returns.
#[unsafe(no_mangle)]
pub extern "C" fn smp_ap_entry_rust(info: *mut MpInfo) -> ! {
    crate::arch::disable_interrupts();
    if info.is_null() {
        crate::log::error!("smp", "AP entry received a null MP record");
        crate::arch::halt_forever();
    }
    // SAFETY: Limine owns the record and passes a valid pointer in RDI.
    let lapic_id = unsafe { (*info).lapic_id };
    let Some(index) = index_for_apic(lapic_id) else {
        crate::log::error!("smp", "AP apic_id={lapic_id} has no registered slot");
        crate::arch::halt_forever();
    };
    let bsp_root = BSP_CR3.load(Ordering::Acquire);
    if bsp_root != 0 && Cr3::read().0.start_address().as_u64() != bsp_root {
        // SAFETY: the AP is now on its own static kernel stack, which belongs
        // to the kernel image mapped identically by the BSP's page tables. All
        // later AP code and device mappings are valid in that address space.
        unsafe { Cr3::write(PhysFrame::containing_address(PhysAddr::new(bsp_root)), Cr3Flags::empty()) };
    }
    // The AP starts on the bootloader's selectors. Load StoatOS's GDT and TSS
    // before any IDT gate can fire, then the shared immutable IDT.
    crate::arch::gdt::load_for_ap(index);
    crate::arch::idt::load();
    // CR0/CR4 are per-CPU; without this an AP kills the first user thread that
    // executes an SSE instruction with #UD.
    crate::arch::cpu::init_ap_fpu();
    let local = crate::arch::apic::init_ap();
    if local != lapic_id {
        crate::log::warn!("smp", "AP cpu={index} reports apic_id={local}, expected {lapic_id}");
    }
    set_cpu_index(index);
    if cpu_index() != index {
        crate::log::error!("smp", "AP cpu={index} has inconsistent per-CPU index {}", cpu_index());
    }
    CPUS[index].started_ms.store(crate::time::uptime_ms(), Ordering::Relaxed);
    CPUS[index].online.store(true, Ordering::Release);
    ONLINE.fetch_add(1, Ordering::AcqRel);
    crate::arch::enable_interrupts();
    // The scheduler is created later in boot (it needs the heap, the VFS and
    // the userspace loader). Until then the AP only handles IPIs. Once the BSP
    // publishes the scheduler, this CPU enters it and starts claiming tasks.
    while !SCHEDULER_READY.load(Ordering::Acquire) {
        crate::arch::wait_for_interrupt();
    }
    crate::process::ap_main(index)
}

/// Logical CPU index of the processor executing this call. The mapping is the
/// stable slot assigned at AP startup, not the firmware enumeration order.
pub fn cpu_index() -> usize {
    // SAFETY: TSC_AUX is a per-CPU scratch MSR; reading it has no side effects.
    let index = unsafe { Msr::new(MSR_TSC_AUX).read() } as usize;
    if index < MAX_CPUS { index } else { 0 }
}

/// Publishes the scheduler and wakes every AP that is waiting for it.
pub fn release_scheduler() {
    SCHEDULER_READY.store(true, Ordering::Release);
    broadcast_resched();
}

/// Sends one scheduling event to every online secondary processor. Called by
/// the BSP timer with interrupts disabled; delivery is asynchronous, so a slow
/// AP can never stall the BSP.
pub fn broadcast_resched() -> usize {
    let mut sent = 0;
    for cpu in CPUS.iter().skip(1) {
        if !cpu.online.load(Ordering::Acquire) {
            continue;
        }
        if crate::arch::apic::send_ipi(cpu.apic_id.load(Ordering::Acquire), VECTOR_SMP_RESCHED) {
            sent += 1;
        }
    }
    if sent != 0 {
        RESCHED_IPS.fetch_add(1, Ordering::Relaxed);
    }
    sent
}

/// Scheduling event delivered to an AP. This is the AP's timer equivalent: it
/// counts the local tick, then lets the scheduler make a bounded decision. The
/// AP EOI is sent here because this vector is not a PIC/IOAPIC interrupt.
pub fn on_resched(frame: &mut TrapFrame) {
    let id = crate::arch::apic::local_id();
    if let Some(index) = index_for_apic(id) {
        CPUS[index].ticks.fetch_add(1, Ordering::Relaxed);
    }
    crate::process::on_secondary_tick(frame);
    crate::arch::apic::eoi();
}

/// IPI handler: records the wake-up and acknowledges the local APIC. It does not
/// touch the BSP scheduler or any shared mutable task state.
pub fn on_ipi() {
    let id = crate::arch::apic::local_id();
    if let Some(index) = index_for_apic(id) {
        CPUS[index].pings.fetch_add(1, Ordering::Relaxed);
    }
    crate::arch::apic::eoi();
}

/// TLB shootdown handler. The page address is published before the IPI is
/// sent; `invlpg` is safe for any canonical address, including one that is not
/// currently mapped in this address space.
pub fn on_tlb_ipi() {
    handle_tlb_request();
    // This vector was delivered through the local APIC's in-service path and
    // must be acknowledged after the invalidation. The NMI path deliberately
    // does not do this: an NMI has no in-service vector, and an EOI there could
    // retire an unrelated device interrupt that was interrupted by the NMI.
    crate::arch::apic::eoi();
}

/// Handles a TLB request delivered by NMI. NMI does not participate in the
/// local APIC in-service mechanism, so this path must not issue an EOI.
pub fn on_tlb_nmi() {
    handle_tlb_request();
}

fn handle_tlb_request() {
    TLB_IPIS.fetch_add(1, Ordering::Release);
    // Seqlock read of one request (sequence, page). A publisher marks the
    // generation odd while it replaces the payload. Reading the payload first
    // and the sequence second (the previous order) could pair an older
    // sequence with a newer page, acknowledge the older shootdown after
    // invalidating the wrong address, and let the older caller release a frame
    // that still has a stale translation on this CPU.
    let (sequence, page) = loop {
        let first = TLB_SEQUENCE.load(Ordering::Acquire);
        if first & 1 != 0 {
            core::hint::spin_loop();
            continue;
        }
        let page = TLB_PAGE.load(Ordering::Acquire);
        if TLB_SEQUENCE.load(Ordering::Acquire) == first {
            break (first, page);
        }
    };
    if page != 0 && canonical_address(page) {
        // SAFETY: executes on the interrupted CPU and invalidates one
        // translation. `invlpg` is safe for any canonical address. A page
        // request names the only virtual page whose leaf changed; flushing
        // the whole CR3 here would discard unrelated resident translations.
        unsafe { core::arch::asm!("invlpg [{}]", in(reg) page, options(nostack)) };
    } else {
        // A zero page means "the whole address space changed". Reloading CR3
        // is the architectural way to drop every non-global translation;
        // StoatOS's kernel mappings are global or shared, so this only
        // discards user TLB entries. It also covers a stale entry whose
        // address was not published.
        let root = Cr3::read().0;
        // SAFETY: writing the current CR3 back is a TLB invalidation, not an
        // address-space change; the PCID field is preserved.
        unsafe { Cr3::write(root, Cr3Flags::empty()) };
    }
    let id = crate::arch::apic::local_id();
    if let Some(index) = index_for_apic(id) {
        // Publish the completed sequence only after the invalidation. The
        // caller uses an acquire load of this exact sequence, so an IPI from a
        // previous shootdown cannot satisfy the new request.
        CPUS[index].tlb_seen.store(sequence, Ordering::Release);
        CPUS[index].tlb_acks.fetch_add(1, Ordering::Release);
    } else {
        TLB_ORPHAN_IPIS.fetch_add(1, Ordering::Release);
    }
}

/// Invalidates `addr` on the calling CPU and every online AP, then waits with a
/// bound for each AP to acknowledge. A zero address means the whole address
/// space changed. APs can run the same address space, so the caller's own TLB
/// must be flushed too when the change was made elsewhere.
pub fn shootdown(addr: u64) -> usize {
    shootdown_epoch(addr).0
}

/// Like [`shootdown`], but also returns the stable sequence of the barrier this
/// call completed. Deferred-frame reclamation must use this value, not the
/// global current epoch: another CPU may publish a newer barrier before the
/// drain runs, and that newer barrier has not finished its remote flushes yet.
/// A frame queued under the newer sequence is not safe to release merely
/// because the older caller has finished.
pub fn shootdown_epoch(addr: u64) -> (usize, u64) {
    // The publisher owns per-CPU `TLB_ACTIVE` and the global publisher lock.
    // If the scheduler preempts this section, another task on the same CPU can
    // observe the active flag and return a false zero-acknowledgement barrier,
    // while the suspended publisher still holds the lock. `housekeeping()`
    // reaches here with interrupts enabled, so that is not hypothetical. Mask
    // maskable interrupts for the bounded wait; NMI remains available for the
    // remote acknowledgement path.
    let _restore = RestoreInterrupts(crate::arch::interrupts_enabled());
    crate::arch::disable_interrupts();
    let cpu = cpu_index();
    if TLB_ACTIVE[cpu].swap(true, Ordering::AcqRel) {
        return (0, 0);
    }
    // A competing publisher may be waiting for this CPU's acknowledgement.
    // Acquire the publisher lock with a bounded retry rather than spinning
    // without a bound: NMI delivery lets the active publisher complete even
    // while this CPU has interrupts disabled, then this request can publish.
    let mut lock_deadline = crate::time::Deadline::after_ms(1_000);
    let _publisher = loop {
        if let Some(guard) = TLB_LOCK.try_lock() {
            break guard;
        }
        if lock_deadline.expired() {
            TLB_ACTIVE[cpu].store(false, Ordering::Release);
            return (0, 0);
        }
        core::hint::spin_loop();
    };
    if addr == 0 {
        TLB_FULL_SHOOTDOWNS.fetch_add(1, Ordering::Relaxed);
    } else {
        TLB_PAGE_SHOOTDOWNS.fetch_add(1, Ordering::Relaxed);
    }
    let sequence = TLB_SEQUENCE.load(Ordering::Relaxed).wrapping_add(1) | 1;
    TLB_SEQUENCE.store(sequence, Ordering::Release);
    TLB_PAGE.store(addr, Ordering::Relaxed);
    core::sync::atomic::fence(Ordering::Release);
    let sequence = sequence.wrapping_add(1);
    TLB_SEQUENCE.store(sequence, Ordering::Release);
    flush_local(addr);
    // Keep the publisher lock until every acknowledgement is collected. This
    // prevents a second barrier from publishing while the first is waiting;
    // a competing CPU retries without disabling the NMI path, so it can answer
    // the active publisher. The previous unbounded spin-then-drop arrangement
    // let two CPUs wait for each other.
    let acknowledged = shootdown_after_publish(sequence, cpu);
    drop(_publisher);
    TLB_ACTIVE[cpu].store(false, Ordering::Release);
    (acknowledged, sequence)
}

/// Drops the calling CPU's translation for `addr`, or every non-global
/// translation when `addr` is zero.
fn flush_local(addr: u64) {
    if addr != 0 && canonical_address(addr) {
        // SAFETY: `invlpg` invalidates one translation and is safe for any
        // canonical address, mapped or not. The caller only publishes an
        // address for a change that is confined to that one virtual page.
        unsafe { core::arch::asm!("invlpg [{}]", in(reg) addr, options(nostack)) };
        return;
    }
    let root = Cr3::read().0;
    // SAFETY: writing the active CR3 back is a TLB invalidation. Kernel
    // mappings are global and therefore retained; user entries are dropped.
    unsafe { Cr3::write(root, Cr3Flags::empty()) };
}

/// `invlpg` treats a non-canonical operand as a no-op on Intel, but the result
/// is not uniform across x86 implementations. The syscall barrier only publishes
/// a validated user address; this defensive check keeps a future caller from
/// relying on that implementation detail. A non-canonical request falls back to
/// the full-address-space flush.
fn canonical_address(addr: u64) -> bool {
    addr < 0x0000_8000_0000_0000 || addr >= 0xffff_8000_0000_0000
}

/// Restores the caller's interrupt state after the publisher critical section,
/// including on its early-return paths.
struct RestoreInterrupts(bool);

impl Drop for RestoreInterrupts {
    fn drop(&mut self) {
        if self.0 {
            crate::arch::enable_interrupts();
        }
    }
}

/// Current stable shootdown sequence. This stamps newly deferred frames; it is
/// deliberately not a completed-barrier cutoff. A newer publisher can advance
/// this value before its remote flushes finish. Reclamation must use the
/// sequence returned by [`shootdown_epoch`]. An in-progress publisher leaves an
/// odd value, so a frame stamped with it is safely deferred to a later drain.
pub fn tlb_epoch() -> u64 {
    TLB_SEQUENCE.load(Ordering::Acquire)
}

/// Records that the current address space changed a translation on this CPU.
/// The BSP timer turns this into one bounded broadcast and clears the flag.
pub fn mark_tlb_dirty() {
    TLB_DIRTY.store(true, Ordering::Release);
}

pub fn take_tlb_dirty() -> bool {
    TLB_DIRTY.swap(false, Ordering::AcqRel)
}

/// Diagnostic: whether this CPU still owns an in-progress shootdown. A true
/// value after a call means that call was nested under an outer publisher.
pub fn tlb_active(cpu: usize) -> bool {
    TLB_ACTIVE[cpu.min(MAX_CPUS - 1)].load(Ordering::Acquire)
}

fn shootdown_after_publish(sequence: u64, caller: usize) -> usize {
    let mut targets = 0usize;
    // The caller already flushed its own CR3. Every other online CPU that may
    // run this address space must acknowledge, including the BSP when an AP is
    // the publisher.
    for (index, cpu) in CPUS.iter().enumerate() {
        if index == caller || !cpu.online.load(Ordering::Acquire) {
            continue;
        }
        TLB_NMI_PENDING[index].store(true, Ordering::Release);
        if crate::arch::apic::send_nmi(cpu.apic_id.load(Ordering::Acquire)) {
            targets += 1;
        } else {
            TLB_NMI_PENDING[index].store(false, Ordering::Release);
        }
    }
    TLB_REMOTE_TARGETS.fetch_add(targets as u64, Ordering::Relaxed);
    let mut deadline = crate::time::Deadline::after_ms(1_000);
    loop {
        let acked = CPUS
            .iter()
            .enumerate()
            .all(|(index, cpu)| index == caller || !cpu.online.load(Ordering::Acquire) || cpu.tlb_seen.load(Ordering::Acquire) >= sequence);
        if acked || deadline.expired() {
            break;
        }
        core::hint::spin_loop();
    }
    let acked = CPUS
        .iter()
        .enumerate()
        .filter(|(index, cpu)| *index != caller && cpu.online.load(Ordering::Acquire) && cpu.tlb_seen.load(Ordering::Acquire) >= sequence)
        .count();
    if acked < targets {
        // Keep this diagnostic allocation-free: a timer or process teardown can
        // reach it with interrupts disabled, and the timeout path must not
        // depend on the heap or a logging lock being available.
        crate::log::warn!(
            "smp",
            "TLB shootdown {acked}/{targets} CPUs acknowledged sequence {sequence}; caller={caller} ipis={} orphan={} cpus={}",
            TLB_IPIS.load(Ordering::Acquire),
            TLB_ORPHAN_IPIS.load(Ordering::Acquire),
            CPUS.iter().filter(|cpu| cpu.online.load(Ordering::Acquire)).count()
        );
    }
    acked
}

/// Consumes a pending NMI-based TLB request for `cpu`. Called only from the
/// NMI exception path; the NMI handler must not take scheduler or publisher
/// locks.
pub fn take_tlb_nmi(cpu: usize) -> bool {
    TLB_NMI_PENDING[cpu.min(MAX_CPUS - 1)].swap(false, Ordering::AcqRel)
}

/// Number of TLB requests whose APIC id did not map to a CPU slot. This is a
/// diagnostic only; such a target cannot be acknowledged and the publisher
/// treats the barrier as incomplete.
pub fn orphan_tlb_requests() -> u64 {
    TLB_ORPHAN_IPIS.load(Ordering::Acquire)
}

/// Sends one ping to each online AP and waits for the counter to move. This is
/// a real interrupt-delivery gate, not a firmware CPU count.
pub fn self_test() -> usize {
    let mut passed = 0;
    for (index, cpu) in CPUS.iter().enumerate().skip(1) {
        if !cpu.online.load(Ordering::Acquire) {
            continue;
        }
        let before = cpu.pings.load(Ordering::Relaxed);
        if !crate::arch::apic::send_ipi(cpu.apic_id.load(Ordering::Acquire), VECTOR_SMP_PING) {
            crate::log::warn!("smp", "cpu={index} IPI was not accepted by the local APIC");
            continue;
        }
        let mut deadline = crate::time::Deadline::after_ms(1_000);
        while cpu.pings.load(Ordering::Acquire) == before && !deadline.expired() {
            core::hint::spin_loop();
        }
        if cpu.pings.load(Ordering::Acquire) > before {
            passed += 1;
            crate::log::info!("smp", "cpu={index} IPI acknowledged (pings={})", cpu.pings.load(Ordering::Relaxed));
        } else {
            crate::log::warn!("smp", "cpu={index} did not acknowledge the IPI");
        }
    }
    let tlb = shootdown(0x400000);
    crate::log::info!("smp", "TLB shootdown test: {tlb} secondary CPU(s) acknowledged");
    passed
}

pub fn detected_count() -> u32 {
    DETECTED.load(Ordering::Acquire)
}

pub fn online_count() -> u32 {
    ONLINE.load(Ordering::Acquire)
}

/// Human-readable per-CPU status for the System panel and `/sys/cpu`.
pub fn report_text() -> String {
    let mut out = format!(
        "cpus_detected={}\ncpus_online={}\ntlb_orphan_requests={}\ntlb_page_shootdowns={}\ntlb_full_shootdowns={}\ntlb_remote_targets={}\nnmis={}\nlast_nmi_rip={:#x}\n",
        detected_count(),
        online_count(),
        orphan_tlb_requests(),
        TLB_PAGE_SHOOTDOWNS.load(Ordering::Acquire),
        TLB_FULL_SHOOTDOWNS.load(Ordering::Acquire),
        TLB_REMOTE_TARGETS.load(Ordering::Acquire),
        crate::arch::interrupts::nmi_count(),
        crate::arch::interrupts::last_nmi_rip()
    );
    for (index, cpu) in CPUS.iter().enumerate().take(MAX_CPUS) {
        let apic = cpu.apic_id.load(Ordering::Acquire);
        if apic == u32::MAX {
            continue;
        }
        out.push_str(&format!(
            "cpu={index} apic_id={apic} online={} runner={} pings={} tlb_acks={} ticks={} started_ms={}\n",
            cpu.online.load(Ordering::Acquire),
            crate::process::task_running_on(index).map_or_else(|| String::from("-"), |pid| format!("pid={pid}")),
            cpu.pings.load(Ordering::Relaxed),
            cpu.tlb_acks.load(Ordering::Relaxed),
            cpu.ticks.load(Ordering::Relaxed),
            cpu.started_ms.load(Ordering::Relaxed)
        ));
    }
    out
}

pub fn summary() -> String {
    format!("{}/{} CPUs online, scheduler active", online_count(), detected_count())
}

/// Per-CPU scheduling-event counts for the About panel. These are ticks each
/// processor actually handled, not an invented utilisation percentage.
pub fn tick_summary() -> String {
    let mut out = String::new();
    for (index, cpu) in CPUS.iter().enumerate() {
        if !cpu.online.load(Ordering::Acquire) {
            continue;
        }
        if !out.is_empty() {
            out.push_str(" · ");
        }
        out.push_str(&format!("cpu{index} {}", cpu.ticks.load(Ordering::Relaxed)));
    }
    out
}
