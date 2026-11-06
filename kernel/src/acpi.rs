//! Minimal ACPI support: just enough to power the machine off.
//!
//! The firmware describes how to enter the S5 (soft-off) sleep state: the
//! FADT gives the PM1 control register ports, and the DSDT's `_S5_` object
//! gives the sleep-type values to write. The byte-level parsing lives in
//! `tiger_util::acpi` (unit-tested on the host); this module walks the firmware
//! tables from the RSDP, validating headers and checksums on the way.

use tiger_util::acpi::{SDT_HEADER_LEN, checksum_ok, find_s5, parse_fadt, read_u32, read_u64};

use crate::{boot, memory};

/// Everything needed to enter S5.
#[derive(Debug, Clone, Copy)]
pub struct PowerOff {
    /// I/O port of PM1a_CNT.
    pub pm1a_control: u16,
    /// I/O port of PM1b_CNT, if the machine has one.
    pub pm1b_control: Option<u16>,
    /// `SLP_TYPa` value for S5.
    pub slp_typ_a: u16,
    /// `SLP_TYPb` value for S5.
    pub slp_typ_b: u16,
}

/// A table's bytes at physical address `phys`, after validating its header,
/// signature, length and checksum.
fn table(phys: u64, signature: &[u8; 4]) -> Option<&'static [u8]> {
    let view = |len: usize| {
        // SAFETY: ACPI tables are in memory the bootloader maps in the direct
        // map (base revision >= 4 guarantees this for every table reachable
        // from the RSDP); the firmware keeps them valid and immutable.
        unsafe { core::slice::from_raw_parts((memory::hhdm_offset() + phys) as *const u8, len) }
    };
    let header = view(SDT_HEADER_LEN);
    if &header[0..4] != signature {
        return None;
    }
    let length = read_u32(header, 4)? as usize;
    if !(SDT_HEADER_LEN..=16 * 1024 * 1024).contains(&length) {
        return None;
    }
    let whole = view(length);
    checksum_ok(whole).then_some(whole)
}

/// Finds a table by signature through the XSDT (or the RSDT on ACPI 1.0).
fn find_table(signature: &[u8; 4]) -> Option<&'static [u8]> {
    let rsdp_virt = boot::info().rsdp?;
    // SAFETY: the RSDP address comes from the bootloader and is mapped.
    let rsdp = unsafe { core::slice::from_raw_parts(rsdp_virt as *const u8, 36) };
    if &rsdp[0..8] != b"RSD PTR " || !checksum_ok(&rsdp[0..20]) {
        return None;
    }
    let xsdt = read_u64(rsdp, 24).filter(|&a| rsdp[15] >= 2 && a != 0);
    let (root_phys, entry_size, root_signature): (u64, usize, &[u8; 4]) = match xsdt {
        Some(address) => (address, 8, b"XSDT"),
        None => (u64::from(read_u32(rsdp, 16)?), 4, b"RSDT"),
    };
    let root = table(root_phys, root_signature)?;
    root[SDT_HEADER_LEN..].chunks_exact(entry_size).find_map(|entry| {
        let phys = match entry_size {
            8 => read_u64(entry, 0)?,
            _ => u64::from(read_u32(entry, 0)?),
        };
        table(phys, signature)
    })
}

/// Reads the firmware tables and works out how to power off.
pub fn power_off_info() -> Option<PowerOff> {
    let fadt = parse_fadt(find_table(b"FACP")?)?;
    let dsdt = table(fadt.dsdt, b"DSDT")?;
    let (slp_typ_a, slp_typ_b) = find_s5(dsdt)?;
    Some(PowerOff {
        pm1a_control: u16::try_from(fadt.pm1a_control).ok().filter(|p| *p != 0)?,
        pm1b_control: u16::try_from(fadt.pm1b_control).ok().filter(|p| *p != 0),
        slp_typ_a,
        slp_typ_b,
    })
}
