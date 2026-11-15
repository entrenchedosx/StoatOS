//! Secondary-processor startup and per-CPU identity.
//!
//! Limine parks every firmware-discovered AP and releases it when the kernel
//! writes that CPU's `goto_address`. The AP entry configures the TigerOS GDT,
//! IDT and local APIC, records that it is online, then waits for targeted IPIs.
//! The scheduler remains BSP-only in this milestone: an AP never runs a user
//! thread and never enters the shared ring-3 entry stack.

use alloc::format;
use alloc::string::String;
use core::arch::global_asm;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::arch::stack::KernelStack;
use crate::boot;
use crate::boot::limine::MpInfo;
use crate::sync::SpinLock;
use x86_64::PhysAddr;
use x86_64::registers::control::{Cr3, Cr3Flags};
use x86_64::structures::paging::PhysFrame;

pub const MAX_CPUS: usize = 8;

/// IPI vector used to prove that a secondary processor is executing TigerOS
/// interrupt code. It is above the syscall/yield vectors and below the IOAPIC
/// range; no device owns it.
pub const VECTOR_SMP_PING: u8 = 0x82;
/// IPI used to invalidate one translation on every other online CPU.
pub const VECTOR_SMP_TLB: u8 = 0x83;

struct Cpu {
    apic_id: AtomicU32,
    online: AtomicBool,
    started_ms: AtomicU64,
    pings: AtomicU64,
    tlb_acks: AtomicU64,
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
static TLB_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static START_LOCK: SpinLock<()> = SpinLock::new("smp-start", ());

/// The bootloader hands an AP a stack in its own address space. TigerOS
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
/// TigerOS state, enters the scheduler, or keeps a bootloader stack alive after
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
    // The AP starts on the bootloader's selectors. Load TigerOS's GDT and TSS
    // before any IDT gate can fire, then the shared immutable IDT.
    crate::arch::gdt::load_for_ap(index);
    crate::arch::idt::load();
    let local = crate::arch::apic::init_ap();
    if local != lapic_id {
        crate::log::warn!("smp", "AP cpu={index} reports apic_id={local}, expected {lapic_id}");
    }
    CPUS[index].started_ms.store(crate::time::uptime_ms(), Ordering::Relaxed);
    CPUS[index].online.store(true, Ordering::Release);
    ONLINE.fetch_add(1, Ordering::AcqRel);
    crate::arch::enable_interrupts();
    loop {
        CPUS[index].ticks.fetch_add(1, Ordering::Relaxed);
        crate::arch::wait_for_interrupt();
    }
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
    let page = TLB_PAGE.load(Ordering::Acquire);
    // SAFETY: executes on the interrupted CPU and invalidates one translation.
    unsafe { core::arch::asm!("invlpg [{}]", in(reg) page, options(nostack)) };
    let id = crate::arch::apic::local_id();
    if let Some(index) = index_for_apic(id) {
        CPUS[index].tlb_acks.fetch_add(1, Ordering::Release);
    }
    crate::arch::apic::eoi();
}

/// Invalidates `addr` on every online AP and waits, with a bound, for each one
/// to acknowledge. The caller must already have invalidated its own CPU. No AP
/// currently runs a user address space, so this is infrastructure plus a real
/// delivery test; callers that change a *user* mapping have no AP readers yet.
pub fn shootdown(addr: u64) -> usize {
    TLB_PAGE.store(addr, Ordering::Release);
    TLB_SEQUENCE.fetch_add(1, Ordering::AcqRel);
    let mut targets = 0usize;
    let mut before = [0u64; MAX_CPUS];
    for (index, cpu) in CPUS.iter().enumerate().skip(1) {
        if !cpu.online.load(Ordering::Acquire) {
            continue;
        }
        before[index] = cpu.tlb_acks.load(Ordering::Acquire);
        if crate::arch::apic::send_ipi(cpu.apic_id.load(Ordering::Acquire), VECTOR_SMP_TLB) {
            targets += 1;
        }
    }
    let mut deadline = crate::time::Deadline::after_ms(1_000);
    loop {
        let acked = CPUS
            .iter()
            .enumerate()
            .skip(1)
            .all(|(index, cpu)| !cpu.online.load(Ordering::Acquire) || cpu.tlb_acks.load(Ordering::Acquire) > before[index]);
        if acked || deadline.expired() {
            break;
        }
        core::hint::spin_loop();
    }
    let acked = CPUS
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(index, cpu)| cpu.online.load(Ordering::Acquire) && cpu.tlb_acks.load(Ordering::Acquire) > before[*index])
        .count();
    if acked < targets {
        crate::log::warn!("smp", "TLB shootdown {acked}/{targets} CPUs acknowledged");
    }
    acked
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
    let mut out = format!("cpus_detected={}\ncpus_online={}\n", detected_count(), online_count());
    for (index, cpu) in CPUS.iter().enumerate().take(MAX_CPUS) {
        let apic = cpu.apic_id.load(Ordering::Acquire);
        if apic == u32::MAX {
            continue;
        }
        out.push_str(&format!(
            "cpu={index} apic_id={apic} online={} pings={} tlb_acks={} ticks={} started_ms={}\n",
            cpu.online.load(Ordering::Acquire),
            cpu.pings.load(Ordering::Relaxed),
            cpu.tlb_acks.load(Ordering::Relaxed),
            cpu.ticks.load(Ordering::Relaxed),
            cpu.started_ms.load(Ordering::Relaxed)
        ));
    }
    out
}

pub fn summary() -> String {
    format!("{}/{} CPUs online", online_count(), detected_count())
}
