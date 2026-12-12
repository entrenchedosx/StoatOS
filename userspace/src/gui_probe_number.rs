//! Decimal log fields for the graphical stress probe.
//!
//! A single write syscall keeps a prefix, number and suffix in one kernel log
//! record; separate writes would split the number onto another line and make
//! host-side parsing ambiguous.

use stoat_rt as rt;

fn append(buffer: &mut [u8], length: &mut usize, bytes: &[u8]) {
    let end = *length + bytes.len();
    buffer[*length..end].copy_from_slice(bytes);
    *length = end;
}

pub fn print_number(prefix: &str, mut value: u64, suffix: &str) {
    let mut buffer = [0u8; 160];
    let mut length = 0;
    append(&mut buffer, &mut length, prefix.as_bytes());
    let mut digits = [0u8; 20];
    let mut count = 0;
    loop {
        digits[count] = b'0' + (value % 10) as u8;
        count += 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    for digit in digits[..count].iter().rev() {
        append(&mut buffer, &mut length, &[*digit]);
    }
    append(&mut buffer, &mut length, suffix.as_bytes());
    let _ = rt::write(&buffer[..length]);
}
