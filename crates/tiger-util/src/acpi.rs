//! Pure parsing helpers for the few ACPI structures the kernel needs to power
//! the machine off. They operate on byte slices only, so they are unit-tested on
//! the host; the kernel supplies the slices from firmware memory.

/// Length of the common ACPI system description table header.
pub const SDT_HEADER_LEN: usize = 36;

/// Whether the bytes sum to zero (the ACPI checksum rule).
pub fn checksum_ok(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)) == 0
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
