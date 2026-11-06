//! Local APIC: virtual-wire configuration.
//!
//! Limine (base revision 5 and later) enables the local APIC and masks all its
//! local vector table entries, including LINT0, the pin through which the
//! legacy 8259 PIC delivers its interrupts ("ExtINT"). TigerOS keeps using the
//! PIC for the PIT and PS/2 devices, so it must unmask LINT0 in ExtINT mode —
//! the classic *virtual wire* setup — or no legacy interrupt would ever reach
//! the CPU.

use x86_64::registers::model_specific::Msr;

use crate::memory::paging;

const MSR_APIC_BASE: u32 = 0x1B;
const APIC_BASE_ENABLE: u64 = 1 << 11;
const APIC_BASE_X2APIC: u64 = 1 << 10;
const APIC_BASE_ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// LVT LINT0 register: MMIO offset and x2APIC MSR number.
const REG_ID: usize = 0x20;
const REG_VERSION: usize = 0x30;
const REG_LVT_LINT0: usize = 0x350;
const MSR_X2APIC_BASE: u32 = 0x800;

/// ExtINT delivery mode (bits 8-10 = 0b111), unmasked (bit 16 clear).
const LVT_EXTINT_UNMASKED: u32 = 0b111 << 8;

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
            (msr(REG_ID).read() as u32, msr(REG_VERSION).read() as u32)
        };
        return ApicStatus { mode: Mode::X2Apic, id, version };
    }

    let phys = value & APIC_BASE_ADDR_MASK;
    let mmio = paging::map_mmio(phys, 4096).expect("mapping the local APIC registers");
    let reg = |offset: usize| (mmio.as_u64() + offset as u64) as *mut u32;
    // SAFETY: `mmio` maps the 4 KiB local APIC register page (uncached), and
    // the offsets are architecturally defined, 16-byte aligned registers.
    let (id, version) = unsafe {
        core::ptr::write_volatile(reg(REG_LVT_LINT0), LVT_EXTINT_UNMASKED);
        (core::ptr::read_volatile(reg(REG_ID)) >> 24, core::ptr::read_volatile(reg(REG_VERSION)))
    };
    ApicStatus { mode: Mode::XApic, id, version }
}
