//! CPU identification and model-specific register setup.

use core::arch::x86_64::__cpuid;

use x86_64::registers::model_specific::Msr;

use crate::sync::Once;

/// IA32_PAT: page attribute table.
const MSR_PAT: u32 = 0x277;

/// PAT layout used by TigerOS (identical to what Limine programs):
/// PA0=WB PA1=WT PA2=UC- PA3=UC PA4=WP PA5=WC PA6=UC- PA7=UC.
const PAT_LAYOUT: u64 = 0x0007_0105_0007_0406;

/// PAT index of the write-combining memory type under [`PAT_LAYOUT`].
pub const PAT_INDEX_WRITE_COMBINING: u8 = 5;

/// CPU feature bits TigerOS cares about.
#[derive(Debug, Clone, Copy, Default)]
pub struct Features {
    pub tsc: bool,
    pub invariant_tsc: bool,
    pub pat: bool,
    pub nx: bool,
    pub apic: bool,
    pub x2apic: bool,
    pub sse2: bool,
    pub huge_pages_1g: bool,
    pub rdrand: bool,
    pub hypervisor: bool,
}

/// Identification data gathered once at boot.
#[derive(Debug, Clone)]
pub struct CpuInfo {
    vendor: [u8; 12],
    brand: [u8; 48],
    pub family: u32,
    pub model: u32,
    pub stepping: u32,
    pub max_basic_leaf: u32,
    pub max_extended_leaf: u32,
    pub physical_address_bits: u8,
    pub virtual_address_bits: u8,
    pub features: Features,
}

impl CpuInfo {
    /// Vendor identification string, e.g. `GenuineIntel`.
    pub fn vendor(&self) -> &str {
        core::str::from_utf8(&self.vendor).unwrap_or("unknown").trim_matches('\0')
    }

    /// Processor brand string (or a generic name if the CPU has none).
    pub fn brand(&self) -> &str {
        let s = core::str::from_utf8(&self.brand).unwrap_or("").trim_matches('\0').trim();
        if s.is_empty() { "Unknown x86-64 processor" } else { s }
    }
}

static INFO: Once<CpuInfo> = Once::new();

#[allow(unused_unsafe)]
fn cpuid(leaf: u32) -> core::arch::x86_64::CpuidResult {
    // SAFETY: CPUID is available on every x86-64 processor.
    unsafe { __cpuid(leaf) }
}

fn bit(value: u32, n: u32) -> bool {
    value & (1 << n) != 0
}

fn detect() -> CpuInfo {
    let leaf0 = cpuid(0);
    let mut vendor = [0u8; 12];
    vendor[0..4].copy_from_slice(&leaf0.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&leaf0.edx.to_le_bytes());
    vendor[8..12].copy_from_slice(&leaf0.ecx.to_le_bytes());

    let max_ext = cpuid(0x8000_0000).eax;
    let mut brand = [0u8; 48];
    if max_ext >= 0x8000_0004 {
        for i in 0..3u32 {
            let r = cpuid(0x8000_0002 + i);
            let o = (i as usize) * 16;
            brand[o..o + 4].copy_from_slice(&r.eax.to_le_bytes());
            brand[o + 4..o + 8].copy_from_slice(&r.ebx.to_le_bytes());
            brand[o + 8..o + 12].copy_from_slice(&r.ecx.to_le_bytes());
            brand[o + 12..o + 16].copy_from_slice(&r.edx.to_le_bytes());
        }
    }

    let leaf1 = if leaf0.eax >= 1 { cpuid(1) } else { core::arch::x86_64::CpuidResult { eax: 0, ebx: 0, ecx: 0, edx: 0 } };
    let base_family = (leaf1.eax >> 8) & 0xF;
    let base_model = (leaf1.eax >> 4) & 0xF;
    let family = if base_family == 0xF { base_family + ((leaf1.eax >> 20) & 0xFF) } else { base_family };
    let model = if base_family == 0xF || base_family == 0x6 {
        base_model | (((leaf1.eax >> 16) & 0xF) << 4)
    } else {
        base_model
    };

    let ext1 = if max_ext >= 0x8000_0001 { cpuid(0x8000_0001) } else { core::arch::x86_64::CpuidResult { eax: 0, ebx: 0, ecx: 0, edx: 0 } };
    let ext7 = if max_ext >= 0x8000_0007 { cpuid(0x8000_0007) } else { core::arch::x86_64::CpuidResult { eax: 0, ebx: 0, ecx: 0, edx: 0 } };
    let (phys_bits, virt_bits) = if max_ext >= 0x8000_0008 {
        let r = cpuid(0x8000_0008);
        ((r.eax & 0xFF) as u8, ((r.eax >> 8) & 0xFF) as u8)
    } else {
        (36, 48)
    };

    CpuInfo {
        vendor,
        brand,
        family,
        model,
        stepping: leaf1.eax & 0xF,
        max_basic_leaf: leaf0.eax,
        max_extended_leaf: max_ext,
        physical_address_bits: phys_bits,
        virtual_address_bits: virt_bits,
        features: Features {
            tsc: bit(leaf1.edx, 4),
            pat: bit(leaf1.edx, 16),
            apic: bit(leaf1.edx, 9),
            sse2: bit(leaf1.edx, 26),
            x2apic: bit(leaf1.ecx, 21),
            rdrand: bit(leaf1.ecx, 30),
            hypervisor: bit(leaf1.ecx, 31),
            nx: bit(ext1.edx, 20),
            huge_pages_1g: bit(ext1.edx, 26),
            invariant_tsc: bit(ext7.edx, 8),
        },
    }
}

/// Detects the CPU and programs the page attribute table. Call once, early.
pub fn init() -> &'static CpuInfo {
    let info = INFO.call_once(detect);
    if info.features.pat {
        let mut pat = Msr::new(MSR_PAT);
        // SAFETY: IA32_PAT exists on every CPU that reports PAT support. We
        // write the layout Limine already installed, so existing mappings keep
        // their memory types; only write when it actually differs.
        unsafe {
            if pat.read() != PAT_LAYOUT {
                pat.write(PAT_LAYOUT);
            }
        }
    }
    info
}

/// Returns the detected CPU description.
pub fn info() -> &'static CpuInfo {
    INFO.expect("cpu info")
}

/// Reads the time-stamp counter.
#[inline]
pub fn rdtsc() -> u64 {
    // SAFETY: RDTSC is available on every x86-64 CPU and reads no memory.
    #[allow(unused_unsafe)]
    unsafe {
        core::arch::x86_64::_rdtsc()
    }
}
