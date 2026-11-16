//! Local APIC: virtual-wire configuration.
//!
//! Limine (base revision 5 and later) enables the local APIC and masks all its
//! local vector table entries, including LINT0, the pin through which the
//! legacy 8259 PIC delivers its interrupts ("ExtINT"). TigerOS keeps using the
//! PIC for the PIT and PS/2 devices, so it must unmask LINT0 in ExtINT mode —
//! the classic *virtual wire* setup — or no legacy interrupt would ever reach
//! the CPU.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};

use x86_64::registers::model_specific::Msr;

use crate::memory::paging;
use crate::sync::{Once, SpinLock};

const MSR_APIC_BASE: u32 = 0x1B;
const APIC_BASE_ENABLE: u64 = 1 << 11;
const APIC_BASE_X2APIC: u64 = 1 << 10;
const APIC_BASE_ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// LVT LINT0 register: MMIO offset and x2APIC MSR number.
const REG_ID: usize = 0x20;
const REG_VERSION: usize = 0x30;
const REG_LVT_LINT0: usize = 0x350;
const REG_LVT_TIMER: usize = 0x320;
const REG_EOI: usize = 0xB0;
const REG_SVR: usize = 0xF0;
const REG_ICR_LOW: usize = 0x300;
const REG_ICR_HIGH: usize = 0x310;
/// Spurious-vector register: software enable bit and the spurious vector.
const SVR_SOFTWARE_ENABLE: u32 = 1 << 8;
const SVR_SPURIOUS_VECTOR: u32 = 0xFF;
const MSR_X2APIC_BASE: u32 = 0x800;
const MSR_X2APIC_ICR: u32 = 0x830;
const ICR_DELIVERY_PENDING: u32 = 1 << 12;
const LVT_MASKED: u32 = 1 << 16;

/// ExtINT delivery mode (bits 8-10 = 0b111), unmasked (bit 16 clear).
const LVT_EXTINT_UNMASKED: u32 = 0b111 << 8;

static LAPIC_MODE: AtomicU8 = AtomicU8::new(0);
static LAPIC_MMIO: AtomicU64 = AtomicU64::new(0);
static LAPIC_ID: AtomicU32 = AtomicU32::new(0);
static IOAPICS: Once<Vec<IoApic>> = Once::new();

/// A discovered IOAPIC. `base_virtual` is the uncached mapping of its register
/// page; redirection entries are written only through [`route_gsi`].
#[derive(Debug, Clone, Copy)]
pub struct IoApic {
    pub id: u8,
    pub version: u8,
    pub address: u64,
    pub gsi_base: u32,
    pub redirections: u32,
    base_virtual: u64,
}

/// One programmed redirection entry. The raw ACPI flags encode polarity in bits
/// 0-1 and trigger mode in bits 2-3; zero means firmware-default ISA wiring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoApicRoute {
    pub ioapic_id: u8,
    pub gsi: u32,
    pub vector: u8,
    pub flags: u16,
}

/// Active IOAPIC routes. There is one entry per programmed vector; it is kept
/// after programming so diagnostics and cleanup have authoritative ownership.
static ROUTES: SpinLock<Vec<IoApicRoute>> = SpinLock::new("ioapic-routes", Vec::new());

/// ACPI interrupt-source-override flags for a conventional PCI INTx line:
/// active-low, level-triggered.
pub const PCI_INTX_FLAGS: u16 = 0x000f;

fn read_register(base: u64, selector: u32) -> u32 {
    // SAFETY: `base` maps one 4 KiB IOAPIC register page; IOREGSEL and IOWIN
    // are the architectural 32-bit registers at +0 and +16.
    unsafe {
        core::ptr::write_volatile(base as *mut u32, selector);
        core::ptr::read_volatile((base + 0x10) as *const u32)
    }
}

fn write_register(base: u64, selector: u32, value: u32) {
    // SAFETY: as above; the caller bounds the selector to this IOAPIC's
    // redirection table.
    unsafe {
        core::ptr::write_volatile(base as *mut u32, selector);
        core::ptr::write_volatile((base + 0x10) as *mut u32, value);
    }
}

/// Maps and identifies each IOAPIC described by the ACPI MADT. Programming is
/// explicit: identifying the controller does not unmask any GSI.
pub fn init_ioapics() -> usize {
    if IOAPICS.get().is_some() {
        return IOAPICS.get().map_or(0, Vec::len);
    }
    let mut found = Vec::new();
    if let Some(madt) = crate::acpi::platform().and_then(|platform| platform.madt.as_ref()) {
        for entry in &madt.io_apics {
            let address = u64::from(entry.address);
            if address == 0 || address & 0xfff != 0 {
                crate::log::warn!("ioapic", "ignoring invalid IOAPIC address {:#x}", address);
                continue;
            }
            let Ok(base) = paging::map_mmio(address, 4096) else {
                crate::log::warn!("ioapic", "cannot map IOAPIC at {:#x}; routing remains legacy", address);
                continue;
            };
            let read = |selector: u32| -> u32 {
                // SAFETY: `base` maps one 4 KiB IOAPIC register page; IOREGSEL
                // and IOWIN are the architectural 32-bit registers at +0 and +16.
                unsafe {
                    core::ptr::write_volatile(base.as_u64() as *mut u32, selector);
                    core::ptr::read_volatile((base.as_u64() + 0x10) as *const u32)
                }
            };
            let id = (read(0) >> 24) as u8;
            let version = read(1);
            let redirections = ((version >> 16) & 0xff) + 1;
            found.push(IoApic {
                id,
                version: (version & 0xff) as u8,
                address,
                gsi_base: entry.gsi_base,
                redirections,
                base_virtual: base.as_u64(),
            });
        }
    }
    let count = found.len();
    if IOAPICS.set(found).is_ok() {
        crate::sysinfo::record_selftest("ioapic", &format!("{} discovered; routing available, no GSI programmed yet", count));
        crate::log::info!("ioapic", "{} IOAPIC(s) identified; routing available, no GSI programmed yet", count);
    }
    count
}

/// The IOAPIC input whose Global System Interrupt range contains `gsi`.
fn ioapic_for(gsi: u32) -> Option<&'static IoApic> {
    IOAPICS.get()?.iter().find(|apic| gsi >= apic.gsi_base && gsi < apic.gsi_base + apic.redirections)
}

/// Translates an ISA IRQ number through the MADT interrupt-source overrides.
/// A firmware override belongs to bus 0; absent one, ISA IRQ N is GSI N.
pub fn gsi_for_irq(irq: u8) -> u32 {
    crate::acpi::platform()
        .and_then(|platform| platform.madt.as_ref())
        .and_then(|madt| madt.overrides.iter().find(|o| o.bus == 0 && o.source == irq))
        .map_or(u32::from(irq), |o| o.gsi)
}

/// Conventional ICH9 q35 root-complex PCI INTx swizzle: slots are rotated over
/// PIRQ E-H, which are wired to GSIs 20-23, with PIRQ A-D on 16-19. This is not
/// an ACPI `_PRT` interpreter; callers must use it only for the q35 test image
/// or when firmware did not describe a usable route. Returns `None` for an
/// invalid slot/pin.
pub fn pci_intx_gsi(slot: u8, pin: u8) -> Option<u32> {
    if !(1..=4).contains(&pin) || slot >= 32 {
        return None;
    }
    Some(16 + u32::from((slot + pin - 1) % 4 + 4))
}

/// Programs one IOAPIC redirection entry and unmasks it. The vector must not
/// overlap the CPU exception, legacy PIC (`0x20..=0x2f`), syscall or MSI ranges.
/// `flags` are the raw MADT ISO flags: bit 0-1 polarity, bit 2-3 trigger mode.
/// Returns the programmed route; on failure the entry is left masked.
pub fn route_gsi(gsi: u32, vector: u8, flags: u16) -> Result<IoApicRoute, &'static str> {
    if !(0x60..0x80).contains(&vector) {
        return Err("IOAPIC vector is outside the allocatable range");
    }
    if !is_enabled() {
        return Err("local APIC is not enabled");
    }
    let id = LAPIC_ID.load(Ordering::Relaxed);
    if id > 0xff {
        return Err("x2APIC destination id does not fit an IOAPIC entry");
    }
    let apic = ioapic_for(gsi).ok_or("no IOAPIC covers this GSI")?;
    if ROUTES.lock().iter().any(|route| route.vector == vector) {
        return Err("IOAPIC vector is already in use");
    }
    let index = gsi - apic.gsi_base;
    let mut low = u32::from(vector);
    if flags & 3 == 3 {
        low |= 1 << 13; // active low
    }
    if (flags >> 2) & 3 == 3 {
        low |= 1 << 15; // level triggered
    }
    let high = (id & 0xff) << 24;
    let selector = 0x10 + 2 * index;
    // Destination first, then a masked low half, then the unmasked low half:
    // the device cannot observe a half-written entry.
    write_register(apic.base_virtual, selector + 1, high);
    write_register(apic.base_virtual, selector, low | (1 << 16));
    let route = IoApicRoute { ioapic_id: apic.id, gsi, vector, flags };
    ROUTES.lock().push(route);
    unmask_gsi(gsi);
    crate::log::info!(
        "ioapic",
        "route gsi={gsi} -> vector={vector:#x} ioapic={} active_low={} level={}",
        apic.id,
        flags & 3 == 3,
        (flags >> 2) & 3 == 3
    );
    Ok(route)
}

/// Masks one programmed GSI. No device can reach the CPU through that entry
/// after this returns.
pub fn mask_gsi(gsi: u32) -> bool {
    let Some(apic) = ioapic_for(gsi) else { return false };
    let selector = 0x10 + 2 * (gsi - apic.gsi_base);
    let low = read_register(apic.base_virtual, selector);
    write_register(apic.base_virtual, selector, low | (1 << 16));
    true
}

/// Unmasks a GSI that was previously programmed by [`route_gsi`].
pub fn unmask_gsi(gsi: u32) -> bool {
    let Some(apic) = ioapic_for(gsi) else { return false };
    let selector = 0x10 + 2 * (gsi - apic.gsi_base);
    let low = read_register(apic.base_virtual, selector);
    write_register(apic.base_virtual, selector, low & !(1 << 16));
    true
}

/// Drops a route from the ownership table. The caller masks the GSI first; this
/// is not allowed to free a vector that still has a registered handler.
pub fn forget_route(vector: u8) {
    ROUTES.lock().retain(|route| route.vector != vector);
}

pub fn ioapic_text() -> String {
    let Some(apics) = IOAPICS.get() else {
        return String::from("IOAPIC: not probed\n");
    };
    let routes = ROUTES.lock();
    let mut out = format!(
        "ioapics={}\nrouting={}\nroutes={}\n",
        apics.len(),
        if routes.is_empty() { "legacy-pic-virtual-wire" } else { "ioapic+legacy-pic" },
        routes.len()
    );
    for apic in apics {
        out.push_str(&format!(
            "ioapic id={} version={:#x} address={:#x} gsi_base={} redirections={}\n",
            apic.id, apic.version, apic.address, apic.gsi_base, apic.redirections
        ));
    }
    for route in routes.iter() {
        out.push_str(&format!("route ioapic={} gsi={} vector={:#x} flags={:#x}\n", route.ioapic_id, route.gsi, route.vector, route.flags));
    }
    out
}

/// Whether a local APIC is enabled, so message-signalled interrupts can be delivered.
pub fn is_enabled() -> bool {
    LAPIC_MODE.load(Ordering::Relaxed) != 0
}

/// The boot CPU's local APIC id (the destination of device interrupt messages).
pub fn id() -> u32 {
    LAPIC_ID.load(Ordering::Relaxed)
}

/// Signals the end of an interrupt that arrived through the local APIC
/// (as opposed to the legacy PIC, which has its own EOI).
pub fn eoi() {
    match LAPIC_MODE.load(Ordering::Relaxed) {
        2 => {
            // SAFETY: x2APIC mode is active (recorded at setup), so the EOI MSR exists.
            unsafe { Msr::new(MSR_X2APIC_BASE + (REG_EOI as u32 >> 4)).write(0) }
        }
        1 => {
            let mmio = LAPIC_MMIO.load(Ordering::Relaxed);
            // SAFETY: `mmio` is the mapped local APIC page recorded at setup; EOI is a write-only register.
            unsafe { core::ptr::write_volatile((mmio + REG_EOI as u64) as *mut u32, 0) }
        }
        _ => {}
    }
}

/// Reads the local APIC id of the processor executing this call. Unlike
/// [`id`], this is not cached from the BSP and is safe on an AP.
pub fn local_id() -> u32 {
    match LAPIC_MODE.load(Ordering::Relaxed) {
        2 => {
            // SAFETY: x2APIC mode is active; the ID MSR is per-CPU.
            unsafe { Msr::new(MSR_X2APIC_BASE + (REG_ID as u32 >> 4)).read() as u32 }
        }
        1 => {
            let mmio = LAPIC_MMIO.load(Ordering::Relaxed);
            if mmio == 0 {
                return 0;
            }
            // SAFETY: `mmio` is the mapped local APIC page. The ID register is
            // read-only and per-CPU.
            unsafe { (core::ptr::read_volatile((mmio + REG_ID as u64) as *const u32)) >> 24 }
        }
        _ => 0,
    }
}

/// Initializes the local APIC on a secondary processor without changing the
/// BSP's cached mode or IOAPIC destination. Legacy PIC delivery is masked on
/// APs: only the BSP owns the virtual wire, and APs receive targeted IPIs.
pub fn init_ap() -> u32 {
    match LAPIC_MODE.load(Ordering::Relaxed) {
        2 => {
            // SAFETY: x2APIC mode is active on this CPU.
            unsafe {
                let mut lvt = Msr::new(MSR_X2APIC_BASE + (REG_LVT_LINT0 as u32 >> 4));
                lvt.write(u64::from(LVT_MASKED));
                let mut timer = Msr::new(MSR_X2APIC_BASE + (REG_LVT_TIMER as u32 >> 4));
                timer.write(u64::from(LVT_MASKED));
                let mut svr = Msr::new(MSR_X2APIC_BASE + (REG_SVR as u32 >> 4));
                let value = svr.read() as u32;
                if value & SVR_SOFTWARE_ENABLE == 0 {
                    svr.write(u64::from(value | SVR_SOFTWARE_ENABLE | SVR_SPURIOUS_VECTOR));
                }
                Msr::new(MSR_X2APIC_BASE + (REG_ID as u32 >> 4)).read() as u32
            }
        }
        1 => {
            let mmio = LAPIC_MMIO.load(Ordering::Relaxed);
            if mmio == 0 {
                return 0;
            }
            let reg = |offset: usize| (mmio + offset as u64) as *mut u32;
            // SAFETY: `mmio` maps the local APIC page; these are per-CPU
            // registers. Masking LINT0 prevents duplicate PIC delivery.
            unsafe {
                core::ptr::write_volatile(reg(REG_LVT_LINT0), LVT_MASKED);
                core::ptr::write_volatile(reg(REG_LVT_TIMER), LVT_MASKED);
                let svr = core::ptr::read_volatile(reg(REG_SVR));
                if svr & SVR_SOFTWARE_ENABLE == 0 {
                    core::ptr::write_volatile(reg(REG_SVR), svr | SVR_SOFTWARE_ENABLE | SVR_SPURIOUS_VECTOR);
                }
                core::ptr::read_volatile(reg(REG_ID)) >> 24
            }
        }
        _ => 0,
    }
}

/// Sends a physical-destination NMI to `destination`. Returns false when the
/// local APIC is disabled or the ICR never becomes idle. Called with the
/// destination online; the caller applies the bounded retry policy.
pub fn send_nmi(destination: u32) -> bool {
    const ICR_DELIVERY_NMI: u32 = 0b100 << 8;
    match LAPIC_MODE.load(Ordering::Relaxed) {
        2 => {
            // SAFETY: x2APIC mode is active; ICR is a per-CPU MSR. The NMI
            // delivery mode ignores the vector field.
            unsafe {
                let mut icr = Msr::new(MSR_X2APIC_ICR);
                icr.write((u64::from(destination) << 32) | u64::from(ICR_DELIVERY_NMI));
                for _ in 0..1_000_000 {
                    if icr.read() as u32 & ICR_DELIVERY_PENDING == 0 {
                        return true;
                    }
                    core::hint::spin_loop();
                }
            }
            false
        }
        1 => {
            if destination > 0xff {
                return false;
            }
            let mmio = LAPIC_MMIO.load(Ordering::Relaxed);
            if mmio == 0 {
                return false;
            }
            let low = (mmio + REG_ICR_LOW as u64) as *mut u32;
            let high = (mmio + REG_ICR_HIGH as u64) as *mut u32;
            // SAFETY: the mapped local APIC page owns these registers; the
            // destination is bounded to the 8-bit xAPIC address space.
            unsafe {
                core::ptr::write_volatile(high, destination << 24);
                core::ptr::write_volatile(low, ICR_DELIVERY_NMI);
                for _ in 0..1_000_000 {
                    if core::ptr::read_volatile(low) & ICR_DELIVERY_PENDING == 0 {
                        return true;
                    }
                    core::hint::spin_loop();
                }
            }
            false
        }
        _ => false,
    }
}

/// Sends a fixed, physical-destination IPI to `destination`. Returns false when
/// the local APIC is disabled or the ICR never becomes idle. Called with the
/// destination online; the caller applies the bounded retry policy.
pub fn send_ipi(destination: u32, vector: u8) -> bool {
    match LAPIC_MODE.load(Ordering::Relaxed) {
        2 => {
            // SAFETY: x2APIC mode is active; ICR is a per-CPU MSR.
            unsafe {
                let mut icr = Msr::new(MSR_X2APIC_ICR);
                icr.write((u64::from(destination) << 32) | u64::from(vector));
                for _ in 0..1_000_000 {
                    if icr.read() as u32 & ICR_DELIVERY_PENDING == 0 {
                        return true;
                    }
                    core::hint::spin_loop();
                }
            }
            false
        }
        1 => {
            if destination > 0xff {
                return false;
            }
            let mmio = LAPIC_MMIO.load(Ordering::Relaxed);
            if mmio == 0 {
                return false;
            }
            let low = (mmio + REG_ICR_LOW as u64) as *mut u32;
            let high = (mmio + REG_ICR_HIGH as u64) as *mut u32;
            // SAFETY: the mapped local APIC page owns these registers; the
            // destination is bounded to the 8-bit xAPIC address space.
            unsafe {
                core::ptr::write_volatile(high, destination << 24);
                core::ptr::write_volatile(low, u32::from(vector));
                for _ in 0..1_000_000 {
                    if core::ptr::read_volatile(low) & ICR_DELIVERY_PENDING == 0 {
                        return true;
                    }
                    core::hint::spin_loop();
                }
            }
            false
        }
        _ => false,
    }
}

/// How the local APIC is accessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Globally disabled; legacy interrupts reach the CPU directly.
    Disabled,
    /// Memory-mapped registers (xAPIC).
    XApic,
    /// MSR-based registers (x2APIC).
    X2Apic,
}

/// Result of local APIC setup.
#[derive(Debug, Clone, Copy)]
pub struct ApicStatus {
    pub mode: Mode,
    pub id: u32,
    pub version: u32,
}

/// Routes legacy PIC interrupts through the local APIC (virtual wire mode).
///
/// Requires the kernel page tables (xAPIC registers are memory mapped).
pub fn init_virtual_wire() -> ApicStatus {
    let base = Msr::new(MSR_APIC_BASE);
    // SAFETY: IA32_APIC_BASE exists on every CPU with a local APIC; reading it
    // has no side effects.
    let value = unsafe { base.read() };

    if value & APIC_BASE_ENABLE == 0 {
        return ApicStatus { mode: Mode::Disabled, id: 0, version: 0 };
    }

    if value & APIC_BASE_X2APIC != 0 {
        let msr = |reg: usize| Msr::new(MSR_X2APIC_BASE + (reg as u32 >> 4));
        // SAFETY: x2APIC mode is active, so these MSRs exist; LINT0 is the only
        // register modified and it is set to the documented virtual-wire value.
        let (id, version) = unsafe {
            msr(REG_LVT_LINT0).write(u64::from(LVT_EXTINT_UNMASKED));
            // Fixed-vector interrupts (device messages) need the software enable bit.
            let svr = msr(REG_SVR).read() as u32;
            if svr & SVR_SOFTWARE_ENABLE == 0 {
                msr(REG_SVR).write(u64::from(svr | SVR_SOFTWARE_ENABLE | SVR_SPURIOUS_VECTOR));
            }
            (msr(REG_ID).read() as u32, msr(REG_VERSION).read() as u32)
        };
        LAPIC_ID.store(id, Ordering::Relaxed);
        LAPIC_MODE.store(2, Ordering::Relaxed);
        return ApicStatus { mode: Mode::X2Apic, id, version };
    }

    let phys = value & APIC_BASE_ADDR_MASK;
    let mmio = paging::map_mmio(phys, 4096).expect("mapping the local APIC registers");
    let reg = |offset: usize| (mmio.as_u64() + offset as u64) as *mut u32;
    // SAFETY: `mmio` maps the 4 KiB local APIC register page (uncached), and
    // the offsets are architecturally defined, 16-byte aligned registers.
    let (id, version) = unsafe {
        core::ptr::write_volatile(reg(REG_LVT_LINT0), LVT_EXTINT_UNMASKED);
        // Fixed-vector interrupts (device messages) need the software enable bit.
        let svr = core::ptr::read_volatile(reg(REG_SVR));
        if svr & SVR_SOFTWARE_ENABLE == 0 {
            core::ptr::write_volatile(reg(REG_SVR), svr | SVR_SOFTWARE_ENABLE | SVR_SPURIOUS_VECTOR);
        }
        (core::ptr::read_volatile(reg(REG_ID)) >> 24, core::ptr::read_volatile(reg(REG_VERSION)))
    };
    LAPIC_ID.store(id, Ordering::Relaxed);
    LAPIC_MMIO.store(mmio.as_u64(), Ordering::Relaxed);
    LAPIC_MODE.store(1, Ordering::Relaxed);
    ApicStatus { mode: Mode::XApic, id, version }
}
