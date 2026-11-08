//! Concurrent storage integrity test.
//!
//! Four threads submit overlapping 2 MiB write/read streams to four different
//! files at the same time, so completions arrive interleaved and in an order
//! unrelated to submission. Each thread verifies its own bytes afterwards.
//! A child process is then killed in the middle of its own stream to prove that
//! an abruptly terminated writer leaves no torn or stale data and no wedged
//! filesystem behind.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use tiger_rt::{self as rt, Pages};

rt::entry!(main);

const WORKERS: usize = 4;
const CHUNK: usize = 64 * 1024;
const TOTAL: usize = 2 * 1024 * 1024;
const CHILD_PATH: &str = "/home/tiger/iostress-child.bin";
const CHILD_TOTAL: usize = 640 * 1024;

fn fail(reason: &str) -> ! {
    rt::print(&format!("io-stress FAILED: {reason}\n"));
    rt::exit(1)
}

/// Byte the writer must have placed at `offset` of worker `worker`'s stream.
fn pattern(worker: usize, offset: usize) -> u8 {
    (offset.wrapping_mul(2654435761).wrapping_add(worker.wrapping_mul(97)).wrapping_add(offset >> 5)) as u8
}

fn fnv(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

fn path_of(worker: usize) -> String {
    format!("/home/tiger/iostress-{worker}.bin")
}

/// Writes, flushes and re-reads one private stream. Returns a status code that
/// says exactly which step failed.
fn run_worker(worker: usize) -> usize {
    let path = path_of(worker);
    let mut pages = match Pages::allocate(CHUNK / 4096) {
        Ok(pages) => pages,
        Err(_) => return 1,
    };
    let buffer = pages.as_mut_slice();
    let _ = rt::remove(&path);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for offset in (0..TOTAL).step_by(CHUNK) {
        for (index, byte) in buffer.iter_mut().enumerate() {
            *byte = pattern(worker, offset + index);
        }
        hash = fnv(hash, buffer);
        match rt::write_at(&path, offset as u64, buffer) {
            Ok(written) if written == CHUNK => {}
            _ => return 2,
        }
    }
    if rt::sync().is_err() {
        return 3;
    }
    let mut check = 0xcbf2_9ce4_8422_2325u64;
    for offset in (0..TOTAL).step_by(CHUNK) {
        if rt::read_at(&path, offset as u64, buffer) != Ok(CHUNK) {
            return 4;
        }
        check = fnv(check, buffer);
    }
    if check != hash {
        return 5;
    }
    let _ = rt::remove(&path);
    0
}

extern "C" fn worker(arg: usize) -> ! {
    rt::thread::exit(run_worker(arg))
}

fn read_sys(path: &str) -> String {
    let mut buffer = [0u8; 2048];
    match rt::read_file(path, &mut buffer) {
        Ok(length) => String::from_utf8_lossy(&buffer[..length]).into_owned(),
        Err(_) => String::new(),
    }
}

fn field(report: &str, key: &str) -> u64 {
    report
        .lines()
        .find_map(|line| line.split_whitespace().find_map(|word| word.strip_prefix(key)?.strip_prefix('=')?.parse().ok()))
        .unwrap_or(0)
}

fn main() -> ! {
    let requests_before = field(&read_sys("/sys/storage"), "io_requests");
    let started = rt::time_ms();

    let mut threads = [0usize; WORKERS];
    for (index, slot) in threads.iter_mut().enumerate() {
        *slot = rt::thread::spawn(worker, index).unwrap_or_else(|_| fail("spawn worker thread"));
    }
    let mut failed = 0;
    for (worker, thread) in threads.iter().enumerate() {
        match rt::thread::join(*thread) {
            Ok(0) => {}
            Ok(status) => {
                rt::print(&format!("io-stress worker {worker} failed at step {status}\n"));
                failed += 1;
            }
            Err(_) => failed += 1,
        }
    }
    if failed != 0 {
        fail("concurrent stream did not verify");
    }
    let requests_after = field(&read_sys("/sys/storage"), "io_requests");

    // ---- a writer that dies mid-stream ----
    let _ = rt::remove(CHILD_PATH);
    let child = rt::spawn("/bin/io-stress-child.elf").unwrap_or_else(|_| fail("start child"));
    if rt::wait(child).is_err() {
        fail("wait for child");
    }
    let mut pages = Pages::allocate(CHUNK / 4096).unwrap_or_else(|_| fail("allocate verify buffer"));
    let buffer = pages.as_mut_slice();
    let mut visible = 0usize;
    loop {
        match rt::read_at(CHILD_PATH, visible as u64, buffer) {
            Ok(0) => break,
            Ok(count) => {
                for (index, &byte) in buffer[..count].iter().enumerate() {
                    // Whatever of the dead writer's stream survived must be its
                    // own byte (or an unwritten hole): never another file's data.
                    if byte != pattern(0, visible + index) && byte != 0 {
                        fail("a killed writer exposed bytes it never wrote");
                    }
                }
                visible += count;
                if visible >= CHILD_TOTAL {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    // The filesystem must still take and return new data afterwards.
    let probe = "/home/tiger/iostress-probe.bin";
    let marker = [0xa5u8; 512];
    rt::write_file(probe, &marker).unwrap_or_else(|_| fail("filesystem unusable after an unclean writer"));
    let mut back = [0u8; 512];
    match rt::read_file(probe, &mut back) {
        Ok(512) if back.iter().all(|&byte| byte == 0xa5) => {}
        _ => fail("probe file wrong after an unclean writer"),
    }
    let _ = rt::remove(probe);
    let _ = rt::remove(CHILD_PATH);

    rt::print(&format!(
        "io-stress PASS workers={WORKERS} bytes={} requests={} child_bytes={} elapsed_ms={}\n",
        WORKERS * TOTAL,
        requests_after.saturating_sub(requests_before),
        visible,
        rt::time_ms().saturating_sub(started),
    ));
    rt::exit(0)
}
