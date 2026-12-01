//! Pure parsing helpers for the few ACPI structures the kernel needs to power
//! the machine off. They operate on byte slices only, so they are unit-tested on
//! the host; the kernel supplies the slices from firmware memory.

/// Length of the common ACPI system description table header.
pub const SDT_HEADER_LEN: usize = 36;

/// Whether the bytes sum to zero (the ACPI checksum rule).
pub fn checksum_ok(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)) == 0
}

pub fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    bytes.get(offset..offset + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

pub fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes.get(offset..offset + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub fn read_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    bytes.get(offset..offset + 8).map(|b| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
}

/// Fields of the Fixed ACPI Description Table that matter for S5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fadt {
    /// Physical address of the DSDT (64-bit pointer preferred, else 32-bit).
    pub dsdt: u64,
    /// I/O port of PM1a_CNT (0 if absent).
    pub pm1a_control: u32,
    /// I/O port of PM1b_CNT (0 if absent).
    pub pm1b_control: u32,
}

/// Extracts the power-management fields from a validated FADT.
pub fn parse_fadt(fadt: &[u8]) -> Option<Fadt> {
    let pm1a_control = read_u32(fadt, 64)?;
    let pm1b_control = read_u32(fadt, 68)?;
    // The 64-bit X_DSDT pointer exists in revision 2+ tables (length >= 148).
    let x_dsdt = if fadt.len() >= 148 { read_u64(fadt, 140)? } else { 0 };
    let dsdt = if x_dsdt != 0 { x_dsdt } else { u64::from(read_u32(fadt, 40)?) };
    Some(Fadt { dsdt, pm1a_control, pm1b_control })
}

/// Locates the `_S5_` object in a DSDT and returns `(SLP_TYPa, SLP_TYPb)`.
///
/// `_S5_` is a `Name` whose value is a `Package` of byte constants. This scans
/// for that exact byte pattern rather than interpreting AML.
pub fn find_s5(dsdt: &[u8]) -> Option<(u16, u16)> {
    let body = dsdt.get(SDT_HEADER_LEN..)?;
    let at = body.windows(4).position(|w| w == b"_S5_")?;
    // Must be introduced by NameOp (0x08), optionally with a root prefix (\).
    let named = (at >= 1 && body[at - 1] == 0x08) || (at >= 2 && body[at - 1] == b'\\' && body[at - 2] == 0x08);
    if !named {
        return None;
    }
    let mut p = at + 4;
    if *body.get(p)? != 0x12 {
        return None; // PackageOp
    }
    p += 1;
    // PkgLength: the top two bits of the lead byte give the count of extra bytes.
    p += 1 + usize::from(*body.get(p)? >> 6);
    p += 1; // NumElements
    let element = |p: &mut usize| -> Option<u16> {
        let byte = *body.get(*p)?;
        if byte == 0x0A {
            // BytePrefix followed by the value.
            let value = *body.get(*p + 1)?;
            *p += 2;
            Some(u16::from(value))
        } else {
            // ZeroOp / OneOp (0x00 / 0x01) encode the constants directly.
            *p += 1;
            Some(u16::from(byte))
        }
    };
    let a = element(&mut p)?;
    let b = element(&mut p)?;
    Some((a, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    fn dsdt_with(body: &[u8]) -> Vec<u8> {
        let mut table = vec![0u8; SDT_HEADER_LEN];
        table.extend_from_slice(body);
        table
    }

    #[test]
    fn checksum_rule() {
        assert!(checksum_ok(&[1, 2, 253]));
        assert!(!checksum_ok(&[1, 2, 3]));
        assert!(checksum_ok(&[]));
    }

    #[test]
    fn s5_with_byte_prefixed_values() {
        // Name(\_S5_, Package(4) { 5, 5, 0, 0 }) as emitted by typical firmware.
        let body = [0x00, 0x08, b'_', b'S', b'5', b'_', 0x12, 0x07, 0x04, 0x0A, 0x05, 0x0A, 0x05, 0x00, 0x00];
        assert_eq!(find_s5(&dsdt_with(&body)), Some((5, 5)));
    }

    #[test]
    fn s5_with_zero_constants_with_and_without_root_prefix() {
        // QEMU encodes the sleep types as ZeroOp; the name may carry a root prefix.
        let plain = [0x08, b'_', b'S', b'5', b'_', 0x12, 0x06, 0x04, 0x00, 0x00, 0x00, 0x00];
        let rooted = [0x08, 0x5C, b'_', b'S', b'5', b'_', 0x12, 0x06, 0x04, 0x00, 0x00, 0x00, 0x00]; // 0x5C = '\'
        assert_eq!(find_s5(&dsdt_with(&plain)), Some((0, 0)));
        assert_eq!(find_s5(&dsdt_with(&rooted)), Some((0, 0)));
    }

    #[test]
    fn s5_rejects_lookalikes() {
        // The bytes "_S5_" inside a string, not introduced by NameOp.
        let body = [0x0D, b'_', b'S', b'5', b'_', 0x00];
        assert_eq!(find_s5(&dsdt_with(&body)), None);
        assert_eq!(find_s5(&dsdt_with(&[])), None);
        assert_eq!(find_s5(&[0u8; 10]), None);
        // Truncated right after the name.
        assert_eq!(find_s5(&dsdt_with(&[0x08, b'_', b'S', b'5', b'_', 0x12])), None);
    }

    #[test]
    fn fadt_fields() {
        let mut fadt = vec![0u8; 148];
        fadt[40..44].copy_from_slice(&0x1000u32.to_le_bytes());
        fadt[64..68].copy_from_slice(&0x604u32.to_le_bytes());
        let parsed = parse_fadt(&fadt).unwrap();
        assert_eq!(parsed, Fadt { dsdt: 0x1000, pm1a_control: 0x604, pm1b_control: 0 });
        // A 64-bit pointer wins when present.
        fadt[140..148].copy_from_slice(&0x1_2345_0000u64.to_le_bytes());
        assert_eq!(parse_fadt(&fadt).unwrap().dsdt, 0x1_2345_0000);
        // Short (ACPI 1.0) tables only have the 32-bit pointer.
        assert_eq!(parse_fadt(&fadt[..116]).unwrap().dsdt, 0x1000);
        assert_eq!(parse_fadt(&fadt[..60]), None);
    }
}

// ---------------------------------------------------------------------------
// Platform discovery structures
//
// The power-off path above needs only a couple of fields.  The general-purpose
// OS needs the rest of the firmware description, so the parsers below keep the
// same property as the kernel: they are pure byte-slice validators and never
// trust a length or a checksum supplied by firmware.

/// RSDP fields needed to walk the ACPI table roots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rsdp {
    pub revision: u8,
    /// 20 for ACPI 1.0, 36 for ACPI 2.0+.
    pub length: u32,
    /// 32-bit RSDT physical address (zero when absent).
    pub rsdt: u32,
    /// 64-bit XSDT physical address (zero for ACPI 1.0).
    pub xsdt: u64,
}

/// Validates an RSDP and returns its root pointers.
///
/// The caller supplies the bytes starting at the RSDP.  ACPI 2.0+ RSDPs carry
/// two checksums; both must be valid.  The extended structure's own length is
/// checked before it is accepted.
pub fn parse_rsdp(bytes: &[u8]) -> Option<Rsdp> {
    if bytes.len() < 20 || &bytes[0..8] != b"RSD PTR " || !checksum_ok(&bytes[0..20]) {
        return None;
    }
    let revision = bytes[15];
    let rsdt = read_u32(bytes, 16)?;
    let mut xsdt = 0;
    let mut length = 20;
    if revision >= 2 {
        if bytes.len() < 36 || !checksum_ok(&bytes[0..36]) {
            return None;
        }
        let declared = read_u32(bytes, 20)? as usize;
        if !(36..=4096).contains(&declared) || declared > bytes.len() {
            return None;
        }
        length = declared as u32;
        xsdt = read_u64(bytes, 24)?;
    }
    if rsdt == 0 && xsdt == 0 {
        return None;
    }
    Some(Rsdp { revision, length, rsdt, xsdt })
}

/// The common ACPI system-description-table header fields used by the kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SdtHeader {
    pub signature: [u8; 4],
    pub length: u32,
    pub revision: u8,
}

/// Reads and validates the fixed part of an SDT header without requiring the
/// entire table to be resident yet.  This is intentionally separate from
/// [`parse_sdt_header`]: the caller can use `length` to map or bound the full
/// table before reading it.
pub fn parse_sdt_prefix(bytes: &[u8]) -> Option<SdtHeader> {
    if bytes.len() < SDT_HEADER_LEN {
        return None;
    }
    let mut signature = [0u8; 4];
    signature.copy_from_slice(&bytes[0..4]);
    let length = read_u32(bytes, 4)?;
    if !(SDT_HEADER_LEN as u32..=16 * 1024 * 1024).contains(&length) {
        return None;
    }
    Some(SdtHeader { signature, length, revision: bytes[8] })
}

/// Validates an entire SDT: header, declared length and checksum.
pub fn parse_sdt_header(bytes: &[u8]) -> Option<SdtHeader> {
    let header = parse_sdt_prefix(bytes)?;
    let length = header.length as usize;
    if bytes.len() < length || !checksum_ok(&bytes[..length]) {
        return None;
    }
    Some(header)
}

/// One variable-length MADT interrupt-controller entry.  `bytes` includes the
/// entry's type and length bytes.
#[derive(Debug, Clone, Copy)]
pub struct MadtEntry<'a> {
    pub kind: u8,
    pub bytes: &'a [u8],
}

/// Bounded iterator over a validated MADT's variable-length entries.
#[derive(Clone, Copy)]
pub struct MadtEntries<'a> {
    table: &'a [u8],
    offset: usize,
}

impl<'a> Iterator for MadtEntries<'a> {
    type Item = MadtEntry<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let table = self.table;
        if self.offset + 2 > table.len() {
            return None;
        }
        let kind = table[self.offset];
        let length = usize::from(table[self.offset + 1]);
        // A zero or truncated entry would make the next iteration loop or read
        // outside the validated table.  Stop instead of guessing.
        if length < 2 || self.offset + length > table.len() {
            self.offset = table.len();
            return None;
        }
        let start = self.offset;
        self.offset += length;
        Some(MadtEntry { kind, bytes: &table[start..start + length] })
    }
}

/// Validates a MADT header and returns an iterator over its entries.
pub fn madt_entries(table: &[u8]) -> Option<MadtEntries<'_>> {
    let header = parse_sdt_header(table)?;
    if &header.signature != b"APIC" || header.length < 44 {
        return None;
    }
    Some(MadtEntries { table: &table[..header.length as usize], offset: 44 })
}

/// Header fields of the Multiple APIC Description Table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MadtHeader {
    pub local_apic_address: u32,
    pub flags: u32,
}

pub fn parse_madt_header(table: &[u8]) -> Option<MadtHeader> {
    let header = parse_sdt_header(table)?;
    if &header.signature != b"APIC" || header.length < 44 {
        return None;
    }
    Some(MadtHeader { local_apic_address: read_u32(table, 36)?, flags: read_u32(table, 40)? })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MadtLocalApic {
    pub processor_id: u8,
    pub apic_id: u8,
    pub flags: u32,
}

pub fn parse_madt_local_apic(entry: &MadtEntry<'_>) -> Option<MadtLocalApic> {
    (entry.kind == 0 && entry.bytes.len() >= 8).then(|| MadtLocalApic {
        processor_id: entry.bytes[2],
        apic_id: entry.bytes[3],
        flags: read_u32(entry.bytes, 4).unwrap_or(0),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MadtX2Apic {
    pub x2apic_id: u32,
    pub flags: u32,
    pub processor_id: u32,
}

pub fn parse_madt_x2apic(entry: &MadtEntry<'_>) -> Option<MadtX2Apic> {
    (entry.kind == 9 && entry.bytes.len() >= 16).then(|| MadtX2Apic {
        x2apic_id: read_u32(entry.bytes, 4).unwrap_or(0),
        flags: read_u32(entry.bytes, 8).unwrap_or(0),
        processor_id: read_u32(entry.bytes, 12).unwrap_or(0),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MadtIoApic {
    pub id: u8,
    pub address: u32,
    pub gsi_base: u32,
}

pub fn parse_madt_io_apic(entry: &MadtEntry<'_>) -> Option<MadtIoApic> {
    (entry.kind == 1 && entry.bytes.len() >= 12).then(|| MadtIoApic {
        id: entry.bytes[2],
        address: read_u32(entry.bytes, 4).unwrap_or(0),
        gsi_base: read_u32(entry.bytes, 8).unwrap_or(0),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MadtInterruptOverride {
    pub bus: u8,
    pub source: u8,
    pub gsi: u32,
    pub flags: u16,
}

pub fn parse_madt_interrupt_override(entry: &MadtEntry<'_>) -> Option<MadtInterruptOverride> {
    (entry.kind == 2 && entry.bytes.len() >= 10).then(|| MadtInterruptOverride {
        bus: entry.bytes[2],
        source: entry.bytes[3],
        gsi: read_u32(entry.bytes, 4).unwrap_or(0),
        flags: read_u16(entry.bytes, 8).unwrap_or(0),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MadtLocalApicAddressOverride {
    pub address: u64,
}

pub fn parse_madt_local_apic_address_override(entry: &MadtEntry<'_>) -> Option<MadtLocalApicAddressOverride> {
    (entry.kind == 5 && entry.bytes.len() >= 12).then(|| MadtLocalApicAddressOverride { address: read_u64(entry.bytes, 4).unwrap_or(0) })
}

/// One MCFG PCIe ECAM allocation range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McfgEntry {
    pub base: u64,
    pub segment: u16,
    pub start_bus: u8,
    pub end_bus: u8,
}

/// A bounded copy of the MCFG allocation entries.  Sixteen ranges is more than
/// any PC firmware this port targets; extra entries are marked truncated rather
/// than silently changing the enumeration.
pub const MAX_MCFG_ENTRIES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McfgTable {
    entries: [McfgEntry; MAX_MCFG_ENTRIES],
    count: usize,
    truncated: bool,
}

impl McfgTable {
    pub fn entries(&self) -> &[McfgEntry] {
        &self.entries[..self.count]
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }
}

/// Validates an MCFG and returns its ECAM ranges.  Every range must be
/// page-aligned, non-empty and a valid bus interval.
pub fn parse_mcfg(table: &[u8]) -> Option<McfgTable> {
    let header = parse_sdt_header(table)?;
    if &header.signature != b"MCFG" || header.length < 44 {
        return None;
    }
    let mut entries = [McfgEntry { base: 0, segment: 0, start_bus: 0, end_bus: 0 }; MAX_MCFG_ENTRIES];
    let mut count = 0;
    let mut truncated = false;
    let end = header.length as usize;
    let mut offset = 44;
    while offset < end {
        if offset + 16 > end {
            return None;
        }
        let base = read_u64(table, offset)?;
        let segment = read_u16(table, offset + 8)?;
        let start_bus = table[offset + 10];
        let end_bus = table[offset + 11];
        if base == 0 || base % 4096 != 0 || start_bus > end_bus {
            return None;
        }
        if count == MAX_MCFG_ENTRIES {
            truncated = true;
        } else {
            entries[count] = McfgEntry { base, segment, start_bus, end_bus };
            count += 1;
        }
        offset += 16;
    }
    Some(McfgTable { entries, count, truncated })
}

/// Validated HPET description table fields.  This does not program the timer;
/// it only exposes the firmware-described register block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hpet {
    pub base: u64,
    pub number: u8,
    pub minimum_tick: u16,
}

pub fn parse_hpet(table: &[u8]) -> Option<Hpet> {
    let header = parse_sdt_header(table)?;
    if &header.signature != b"HPET" || header.length < 56 {
        return None;
    }
    if table[40] != 0 {
        // Only system-memory HPET blocks are usable through the kernel's
        // physical-memory mapping; I/O-space HPET blocks are not supported.
        return None;
    }
    Some(Hpet { base: read_u64(table, 44)?, number: table[52], minimum_tick: read_u16(table, 53)? })
}

#[cfg(test)]
mod platform_tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    fn finish(mut table: Vec<u8>) -> Vec<u8> {
        let length = table.len();
        table[4..8].copy_from_slice(&(length as u32).to_le_bytes());
        let sum = table.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        table[9] = table[9].wrapping_sub(sum);
        table
    }

    fn sdt(signature: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut table = vec![0u8; SDT_HEADER_LEN];
        table[0..4].copy_from_slice(signature);
        table[8] = 2;
        table.extend_from_slice(body);
        finish(table)
    }

    fn rsdp_v1(rsdt: u32) -> Vec<u8> {
        let mut table = vec![0u8; 20];
        table[0..8].copy_from_slice(b"RSD PTR ");
        table[15] = 0;
        table[16..20].copy_from_slice(&rsdt.to_le_bytes());
        let sum = table.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        table[8] = table[8].wrapping_sub(sum);
        table
    }

    #[test]
    fn rsdp_and_sdt_validation() {
        let rsdp = rsdp_v1(0x1000);
        let parsed = parse_rsdp(&rsdp).unwrap();
        assert_eq!(parsed.revision, 0);
        assert_eq!(parsed.rsdt, 0x1000);
        assert_eq!(parsed.xsdt, 0);

        let mut bad = rsdp.clone();
        bad[16] ^= 1;
        assert!(parse_rsdp(&bad).is_none());
        assert!(parse_rsdp(&rsdp[..19]).is_none());

        let table = sdt(b"TEST", &[1, 2, 3]);
        assert_eq!(parse_sdt_header(&table).unwrap().signature, *b"TEST");
        assert!(parse_sdt_header(&table[..SDT_HEADER_LEN]).is_none());
        let mut corrupt = table.clone();
        corrupt[36] ^= 1;
        assert!(parse_sdt_header(&corrupt).is_none());
    }

    #[test]
    fn rsdp_v2_has_two_checksums() {
        let mut table = vec![0u8; 36];
        table[0..8].copy_from_slice(b"RSD PTR ");
        table[15] = 2;
        table[16..20].copy_from_slice(&0x1000u32.to_le_bytes());
        table[20..24].copy_from_slice(&36u32.to_le_bytes());
        table[24..32].copy_from_slice(&0x1_0000u64.to_le_bytes());
        let sum = table[..20].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        table[8] = table[8].wrapping_sub(sum);
        let sum = table.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        table[32] = table[32].wrapping_sub(sum);
        let parsed = parse_rsdp(&table).unwrap();
        assert_eq!(parsed.revision, 2);
        assert_eq!(parsed.xsdt, 0x1_0000);
        let mut corrupt = table.clone();
        corrupt[24] ^= 1;
        assert!(parse_rsdp(&corrupt).is_none());
    }

    #[test]
    fn madt_entries_are_bounded_and_typed() {
        let mut body = vec![0u8; 8];
        body.extend_from_slice(&[0, 8, 1, 2, 1, 0, 0, 0]); // local APIC id 2, enabled
        body.extend_from_slice(&[9, 16, 0, 0, 7, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 0]); // x2APIC id 7
        body.extend_from_slice(&[1, 12, 5, 0, 0, 0, 0xf0, 0xfe, 0, 0, 0, 0]); // IOAPIC
        body.extend_from_slice(&[2, 10, 0, 9, 0x10, 0, 0, 0, 0x0d, 0]); // ISO
        let table = sdt(b"APIC", &body);
        let header = parse_madt_header(&table).unwrap();
        assert_eq!(header.flags, 0);
        let entries: Vec<_> = madt_entries(&table).unwrap().collect();
        assert_eq!(entries.len(), 4);
        let cpu = parse_madt_local_apic(&entries[0]).unwrap();
        assert_eq!((cpu.processor_id, cpu.apic_id, cpu.flags), (1, 2, 1));
        let cpu = parse_madt_x2apic(&entries[1]).unwrap();
        assert_eq!((cpu.x2apic_id, cpu.processor_id, cpu.flags), (7, 3, 1));
        let io = parse_madt_io_apic(&entries[2]).unwrap();
        assert_eq!((io.id, io.address, io.gsi_base), (5, 0xfef0_0000, 0));
        let iso = parse_madt_interrupt_override(&entries[3]).unwrap();
        assert_eq!((iso.source, iso.gsi, iso.flags), (9, 0x10, 0x0d));

        let mut truncated = body;
        truncated.push(0);
        let table = sdt(b"APIC", &truncated);
        // The table itself is checksummed, but the final entry is truncated.
        assert!(madt_entries(&table).unwrap().count() == 4);
    }

    #[test]
    fn mcfg_ranges_and_hpet_validate() {
        let mut body = vec![0u8; 8];
        body.extend_from_slice(&0xe000_0000u64.to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes());
        body.extend_from_slice(&[0, 255, 0, 0, 0, 0]);
        let table = sdt(b"MCFG", &body);
        let mcfg = parse_mcfg(&table).unwrap();
        assert_eq!(mcfg.entries().len(), 1);
        assert_eq!(mcfg.entries()[0].base, 0xe000_0000);
        assert_eq!((mcfg.entries()[0].start_bus, mcfg.entries()[0].end_bus), (0, 255));

        let mut bad = body.clone();
        bad[8] = 1; // unaligned ECAM base
        let table = sdt(b"MCFG", &bad);
        assert!(parse_mcfg(&table).is_none());

        let mut hpet_body = vec![0u8; 20];
        hpet_body[8..16].copy_from_slice(&0xfed0_0000u64.to_le_bytes());
        let mut hpet = sdt(b"HPET", &hpet_body);
        hpet[52] = 1; // HPET number
        hpet[53..55].copy_from_slice(&0x1234u16.to_le_bytes());
        let sum = hpet.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        hpet[9] = hpet[9].wrapping_sub(sum);
        let parsed = parse_hpet(&hpet).unwrap();
        assert_eq!(parsed.base, 0xfed0_0000);
        assert_eq!(parsed.number, 1);
        assert_eq!(parsed.minimum_tick, 0x1234);
    }
}
