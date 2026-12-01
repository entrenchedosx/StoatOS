//! Verifies paged directory reads across the 240-record transfer boundary.
//! Runs in smoke02 only; cleans up its fixture under /tmp.
#![no_std]
#![no_main]
use core::mem::size_of;
use stoat_rt as rt;
use stoat_rt::protocol::DirRecord;

rt::entry!(main);

const DIR: &str = "/tmp/dir-page";
const COUNT: usize = 241;

fn check(ok: bool, message: &str) {
    if !ok {
        rt::print("dir-page-test FAILED: ");
        rt::print(message);
        rt::print("\n");
        rt::exit(1);
    }
}

/// Builds `/tmp/dir-page/fNNN` without heap formatting.
fn entry(index: usize) -> ([u8; 24], usize) {
    let mut bytes = [0u8; 24];
    let prefix = b"/tmp/dir-page/f";
    bytes[..prefix.len()].copy_from_slice(prefix);
    let digits = [index / 100, index / 10 % 10, index % 10];
    for (slot, digit) in bytes[prefix.len()..prefix.len() + 3].iter_mut().zip(digits) {
        *slot = b'0' + digit as u8;
    }
    (bytes, prefix.len() + 3)
}

fn main() -> ! {
    let _ = rt::remove(DIR);
    match rt::mkdir(DIR) {
        Ok(()) | Err(rt::Error(-17)) => {}
        Err(_) => rt::exit(2),
    }
    let mut pages = rt::Pages::allocate(16).unwrap_or_else(|_| rt::exit(2));
    pages.as_mut_slice().fill(0);
    // SAFETY: the region is 64 KiB, page aligned and zeroed, and `DirRecord`
    // is repr(C) integers and bytes, so every bit pattern is valid.
    let records: &mut [DirRecord] = unsafe { core::slice::from_raw_parts_mut(pages.as_mut_slice().as_mut_ptr().cast(), 240) };
    check(rt::read_dir_page(DIR, 0, records) == Ok(0), "empty directory reports EOF");
    for index in 0..COUNT {
        let (path, len) = entry(index);
        let path = core::str::from_utf8(&path[..len]).unwrap_or_else(|_| rt::exit(2));
        check(rt::write_file(path, b"x") == Ok(1), "create entry");
    }
    let mut seen = [0u64; COUNT.div_ceil(64)];
    let mut total = 0usize;
    let mut offset = 0u64;
    loop {
        let count = rt::read_dir_page(DIR, offset, records).unwrap_or_else(|_| rt::exit(2));
        check(count <= records.len(), "page bound");
        if count == 0 {
            break;
        }
        for record in &records[..count] {
            if !(record.kind == 0 && record.name_len == 4 && record.name[0] == b'f') {
                rt::print("dir-page-test FAILED: record shape kind=");
                rt::print(if record.kind == 0 { "file" } else { "dir" });
                rt::print(" name_len=");
                rt::print(if record.name_len == 4 { "4" } else { "other" });
                rt::print(" name=");
                rt::write(&record.name[..(record.name_len as usize).min(16)]).ok();
                rt::print("\n");
                rt::exit(1);
            }
            check(record.name[1..4].iter().all(|b| b.is_ascii_digit()), "numeric name");
            let index = (record.name[1] - b'0') as usize * 100 + (record.name[2] - b'0') as usize * 10 + (record.name[3] - b'0') as usize;
            check(index < COUNT, "entry in range");
            check(seen[index / 64] & (1u64 << (index % 64)) == 0, "no duplicate entry");
            seen[index / 64] |= 1u64 << (index % 64);
            total += 1;
        }
        offset += (count * size_of::<DirRecord>()) as u64;
        if count < records.len() {
            break;
        }
    }
    check(total == COUNT, "all 241 entries returned");
    check(seen.iter().map(|word| word.count_ones()).sum::<u32>() == COUNT as u32, "no entries missing");
    check(offset == (COUNT * size_of::<DirRecord>()) as u64, "continuation offsets advance by whole records");
    for index in 0..COUNT {
        let (path, len) = entry(index);
        let path = core::str::from_utf8(&path[..len]).unwrap_or_else(|_| rt::exit(2));
        check(rt::remove(path).is_ok(), "remove entry");
    }
    check(rt::remove(DIR).is_ok(), "remove directory");
    rt::print("dir-page-test PASS 241 entries across 2 pages\n");
    rt::exit(0)
}
