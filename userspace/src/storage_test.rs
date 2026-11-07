//! Standalone disk I/O probe. Existing large.bin is only read and verified,
//! allowing the same ELF to prove persistence in a completely fresh VM.
#![no_std]
#![no_main]
use tiger_rt as rt;
rt::entry!(main);
const ROOT: &str = "/home/tiger/Storage02";
const FILE: &str = "/home/tiger/Storage02/large.bin";
const STAGING: &str = "/home/tiger/Storage02/large.tmp";
const OPS: &str = "/home/tiger/Storage02/operations.txt";
const RENAMED: &str = "/home/tiger/Storage02/renamed.txt";
const FULL: &str = "/home/tiger/Storage02/full.tmp";
const LENGTH: usize = 6 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;

fn check(ok: bool, reason: &str) {
    if !ok {
        rt::print("storage-test FAILED: ");
        rt::print(reason);
        rt::print("\n");
        rt::exit(1);
    }
}
/// Like `check`, but reports the kernel's error number (no heap formatting).
fn require<T>(result: rt::Result<T>, reason: &str) -> T {
    match result {
        Ok(value) => value,
        Err(rt::Error(code)) => {
            rt::print("storage-test FAILED: ");
            rt::print(reason);
            rt::print(" (error -");
            let mut digits = [0u8; 20];
            let mut at = digits.len();
            let mut value = code.unsigned_abs();
            loop {
                at -= 1;
                digits[at] = b'0' + (value % 10) as u8;
                value /= 10;
                if value == 0 {
                    break;
                }
            }
            rt::write(&digits[at..]).ok();
            rt::print(
                ")
",
            );
            rt::exit(1)
        }
    }
}
fn pattern(offset: usize) -> u8 {
    (offset.wrapping_mul(131).wrapping_add(offset / 257).wrapping_add(42)) as u8
}

fn verify(buffer: &mut [u8]) {
    check(rt::stat(FILE).is_ok_and(|info| info.size == LENGTH as u64 && info.persistent == 1), "persistent metadata and six MiB length");
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for offset in (0..LENGTH).step_by(CHUNK) {
        check(rt::read_at(FILE, offset as u64, buffer) == Ok(CHUNK), "bounded chunk read");
        for (index, &byte) in buffer.iter().enumerate() {
            check(byte == pattern(offset + index), "large file data integrity");
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
        }
        rt::yield_now();
    }
    check(rt::read_at(FILE, LENGTH as u64, &mut buffer[..1]) == Ok(0), "EOF");
    // Print actual content hash without requiring heap allocation or formatting.
    let mut hex = *b"0000000000000000";
    for (index, digit) in hex.iter_mut().enumerate() {
        *digit = b"0123456789abcdef"[((hash >> (60 - index * 4)) & 15) as usize];
    }
    let prefix = b"storage-test six MiB integrity PASS bytes=6291456 hash=0x";
    let mut message = [0u8; 96];
    message[..prefix.len()].copy_from_slice(prefix);
    message[prefix.len()..prefix.len() + 16].copy_from_slice(&hex);
    message[prefix.len() + 16] = b'\n';
    rt::write(&message[..prefix.len() + 17]).ok();
}

fn operations() {
    check(rt::write_file(OPS, b"persist truncate rename").is_ok(), "create small file");
    check(rt::truncate(OPS, 7).is_ok(), "truncate file");
    let mut bytes = [0xa5; 16];
    check(rt::read_at(OPS, 0, &mut bytes) == Ok(7) && &bytes[..7] == b"persist", "truncate data");
    check(rt::truncate(OPS, 16).is_ok(), "grow sparse file");
    check(rt::read_at(OPS, 7, &mut bytes[..9]) == Ok(9) && bytes[..9].iter().all(|&b| b == 0), "growth zero fill");
    check(rt::rename(OPS, RENAMED).is_ok(), "rename");
    check(rt::stat(OPS).is_err() && rt::stat(RENAMED).is_ok_and(|info| info.size == 16), "rename metadata");
    check(rt::remove(RENAMED).is_ok() && rt::stat(RENAMED).is_err(), "delete");
    let info = rt::stat(ROOT).unwrap_or_else(|_| rt::exit(2));
    check(info.capacity > 4 * 1024 * 1024, "persistent capacity exceeds old snapshot limit");
    check(rt::write_at(FILE, info.capacity, b"beyond capacity") == Err(rt::Error(-28)), "capacity error propagation");
    check(rt::truncate(FILE, u64::MAX) == Err(rt::Error(-28)), "oversize truncate rejected");
    rt::print("storage-test operations PASS create read write truncate rename delete capacity errors\n");
}

fn full_disk_test(buffer: &[u8]) {
    let info = rt::stat(ROOT).unwrap_or_else(|_| rt::exit(2));
    // The eight-MiB integration configuration exercises real exhausted block
    // allocation. Bound work on normal 128-MiB development volumes.
    if info.capacity > 16 * 1024 * 1024 {
        return;
    }
    let mut offset = 0usize;
    loop {
        match rt::write_at(FULL, offset as u64, buffer) {
            Ok(CHUNK) => {
                offset += CHUNK;
                check(offset as u64 <= info.capacity, "bounded full-disk loop");
            }
            Err(rt::Error(-28)) => break,
            _ => check(false, "unexpected full-disk result"),
        }
        rt::yield_now();
    }
    check(rt::stat(FILE).is_ok_and(|v| v.size == LENGTH as u64), "existing document survives full volume");
    check(rt::remove(FULL).is_ok(), "remove full-disk fixture");
    check(rt::sync().is_ok(), "flush after full-disk error");
    rt::print("storage-test exhausted disk PASS ENOSPC preserves existing file\n");
}

fn main() -> ! {
    let mut pages = rt::Pages::allocate(CHUNK / 4096).unwrap_or_else(|_| rt::exit(2));
    let buffer = pages.as_mut_slice();
    if rt::stat(FILE).is_ok() {
        verify(buffer);
        rt::print("storage-test reboot recovery PASS existing six MiB document was not recreated\n");
    } else {
        // A directory left by an interrupted earlier run is not an error.
        match rt::mkdir(ROOT) {
            Err(rt::Error(-17)) | Ok(()) => {}
            Err(error) => require::<()>(Err(error), "directory creation"),
        }
        for offset in (0..LENGTH).step_by(CHUNK) {
            for (index, byte) in buffer.iter_mut().enumerate() {
                *byte = pattern(offset + index);
            }
            check(require(rt::write_at(STAGING, offset as u64, buffer), "large file append") == CHUNK, "large file append length");
            rt::yield_now();
        }
        check(rt::rename(STAGING, FILE).is_ok(), "publish large file by rename");
        operations();
        full_disk_test(buffer);
        check(rt::sync().is_ok(), "explicit disk flush");
        verify(buffer);
        rt::print("storage-test create PASS six MiB document synced\n");
    }
    drop(pages);
    rt::exit(0)
}
