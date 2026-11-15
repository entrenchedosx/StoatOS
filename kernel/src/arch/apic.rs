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
use crate::sync::Once;

const MSR_APIC_BASE: u32 = 0x1B;
const APIC_BASE_ENABLE: u64 = 1 << 11;
const APIC_BASE_X2APIC: u64 = 1 << 10;
const APIC_BASE_ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// LVT LINT0 register: MMIO offset and x2APIC MSR number.
const REG_ID: usize = 0x20;
const REG_VERSION: usize = 0x30;
const REG_LVT_LINT0: usize = 0x350;
const REG_EOI: usize = 0xB0;
const REG_SVR: usize = 0xF0;
/// Spurious-vector register: software enable bit and the spurious vector.
const SVR_SOFTWARE_ENABLE: u32 = 1 << 8;
const SVR_SPURIOUS_VECTOR: u32 = 0xFF;
const MSR_X2APIC_BASE: u32 = 0x800;

/// ExtINT delivery mode (bits 8-10 = 0b111), unmasked (bit 16 clear).
const LVT_EXTINT_UNMASKED: u32 = 0b111 << 8;

static LAPIC_MODE: AtomicU8 = AtomicU8::new(0);
static LAPIC_MMIO: AtomicU64 = AtomicU64::new(0);
static LAPIC_ID: AtomicU32 = AtomicU32::new(0);
static IOAPICS: Once<Vec<IoApic>> = Once::new();

/// A discovered IOAPIC. Routing is deliberately not enabled here: the legacy
/// PIC/virtual-wire path remains authoritative until IOAPIC redirection and
/// interrupt-source overrides have their own guest-verified bring-up.
#[derive(Debug, Clone, Copy)]
pub struct IoApic {
    pub id: u8,
    pub version: u8,
    pub address: u64,
    pub gsi_base: u32,
    pub redirections: u32,
}

/// Maps and identifies each IOAPIC described by the ACPI MADT. This only reads
/// the ID/version registers; no redirection entry is programmed.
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
            found.push(IoApic { id, version: (version & 0xff) as u8, address, gsi_base: entry.gsi_base, redirections });
        }
    }
    let count = found.len();
    if IOAPICS.set(found).is_ok() {
        crate::sysinfo::record_selftest("ioapic", &format!("{} discovered; redirection not enabled (legacy PIC/virtual wire)", count));
        crate::log::info!("ioapic", "{} IOAPIC(s) identified; redirection remains disabled", count);
    }
    count
}

pub fn ioapic_text() -> String {
    let Some(apics) = IOAPICS.get() else {
        return String::from("IOAPIC: not probed\n");
    };
    let mut out = format!("ioapics={}\nrouting=legacy-pic-virtual-wire\n", apics.len());
    for apic in apics {
        out.push_str(&format!(
            "ioapic id={} version={:#x} address={:#x} gsi_base={} redirections={}\n",
            apic.id, apic.version, apic.address, apic.gsi_base, apic.redirections
        ));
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
