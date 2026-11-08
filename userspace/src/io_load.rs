//! Sustained large-file I/O with measurements.
//!
//! Writes a 16 MiB file in 64 KiB chunks, flushes it, reads it back and checks
//! every byte, four times over, while a second process (`tick-probe`) measures how well other
//! tasks keep being scheduled and the kernel's own latency counters
//! (`/sys/latency`) record how long interrupts stayed disabled and how long
//! input waited. The harness types and moves the mouse meanwhile.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use tiger_rt::{self as rt, Pages};

rt::entry!(main);

const PATH: &str = "/home/tiger/ioload.bin";
const TOTAL: usize = 16 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;
const PASSES: usize = 4;

fn fail(reason: &str) -> ! {
    rt::print(&format!("io-load FAILED: {reason}\n"));
    rt::exit(1)
}

fn pattern(offset: usize) -> u8 {
    (offset.wrapping_mul(2654435761).wrapping_add(offset >> 7).wrapping_add(7)) as u8
}

fn fnv(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

/// Value of `key=` in a `/sys` style report.
fn field(report: &str, key: &str) -> u64 {
    report
        .lines()
        .find_map(|line| line.split_whitespace().find_map(|word| word.strip_prefix(key)?.strip_prefix('=')?.parse().ok()))
        .unwrap_or(0)
}

/// Text after `key=` on the first line carrying it, so the system-call
/// attribution and the name of the slowest lock reach the harness intact.
fn text_field<'a>(report: &'a str, key: &str) -> &'a str {
    report.lines().find_map(|line| line.split_whitespace().find_map(|word| word.strip_prefix(key)?.strip_prefix('='))).unwrap_or("?")
}

fn read_sys(path: &str) -> String {
    let mut buffer = [0u8; 2048];
    match rt::read_file(path, &mut buffer) {
        Ok(length) => String::from_utf8_lossy(&buffer[..length]).into_owned(),
        Err(_) => String::new(),
    }
}

fn main() -> ! {
    let mut pages = Pages::allocate(CHUNK / 4096).unwrap_or_else(|_| fail("allocate buffer"));
    let buffer = pages.as_mut_slice();
    let probe = rt::spawn("/bin/tick-probe.elf").unwrap_or_else(|_| fail("start tick-probe"));
    // Start a new measurement interval for the kernel counters.
    let _ = read_sys("/sys/latency-reset");
    rt::print("io-load start: four passes of 16 MiB write, flush, verify\n");

    let (mut hash, mut slowest_call, mut write_ms, mut read_ms) = (0u64, 0usize, 0usize, 0usize);
    for pass in 0..PASSES {
        let started = rt::time_ms();
        hash = 0xcbf2_9ce4_8422_2325u64;
        let _ = rt::remove(PATH);
        for offset in (0..TOTAL).step_by(CHUNK) {
            for (index, byte) in buffer.iter_mut().enumerate() {
                // A different stream every pass, so stale data cannot pass for new.
                *byte = pattern(offset + index).wrapping_add(pass as u8);
            }
            hash = fnv(hash, buffer);
            let call = rt::time_ms();
            match rt::write_at(PATH, offset as u64, buffer) {
                Ok(written) if written == CHUNK => {}
                _ => fail("write_at"),
            }
            slowest_call = slowest_call.max(rt::time_ms().saturating_sub(call));
        }
        let call = rt::time_ms();
        if rt::sync().is_err() {
            fail("sync");
        }
        slowest_call = slowest_call.max(rt::time_ms().saturating_sub(call));
        write_ms += rt::time_ms().saturating_sub(started);

        let read_started = rt::time_ms();
        let mut check = 0xcbf2_9ce4_8422_2325u64;
        for offset in (0..TOTAL).step_by(CHUNK) {
            let call = rt::time_ms();
            if rt::read_at(PATH, offset as u64, buffer) != Ok(CHUNK) {
                fail("read_at");
            }
            slowest_call = slowest_call.max(rt::time_ms().saturating_sub(call));
            check = fnv(check, buffer);
        }
        read_ms += rt::time_ms().saturating_sub(read_started);
        if check != hash {
            fail("file contents differ from what was written");
        }
        let storage = read_sys("/sys/storage");
        rt::print(&format!(
            "io-load pass {} verified bytes={TOTAL} hash={hash:#x} elapsed_ms={} io_requests={} io_interrupts={} io_by_poll={}\n",
            pass + 1,
            rt::time_ms().saturating_sub(started),
            field(&storage, "io_requests"),
            field(&storage, "io_interrupts"),
            field(&storage, "io_completed_by_poll"),
        ));
    }

    let latency = read_sys("/sys/latency");
    let storage = read_sys("/sys/storage");
    // Stop the probe and let it print its figures first.
    let _ = rt::send_input(probe, b"stop\n");
    let _ = rt::wait(probe);
    let _ = rt::remove(PATH);
    rt::print(&format!(
        "io-load PASS bytes={TOTAL} hash={hash:#x} write_ms={write_ms} read_ms={read_ms} slowest_call_ms={slowest_call} \
         irq_off_max_us={} irq_off_syscall_max_us={} irq_off_lock_max_us={} irq_off_over_1ms={} input_events={} input_latency_max_us={} \
         io_requests={} io_interrupts={} io_by_poll={} io_in_irq={} io_timeouts={} io_suppressed_with_sleepers={} io_sleepers={} \
         slow_syscalls_total={} slowest_syscalls_us={} lock={} \
         lock_phase_us={}/{}/{} submit_us={}/{}\n",
        field(&latency, "irq_off_max_us"),
        field(&latency, "irq_off_syscall_max_us"),
        field(&latency, "irq_off_lock_max_us"),
        field(&latency, "irq_off_under_10ms") + field(&latency, "irq_off_under_100ms") + field(&latency, "irq_off_over_100ms"),
        field(&latency, "input_events"),
        field(&latency, "input_latency_max_us"),
        field(&storage, "io_requests"),
        field(&storage, "io_interrupts"),
        field(&storage, "io_completed_by_poll"),
        field(&storage, "io_completed_in_irq"),
        field(&storage, "io_timeouts"),
        field(&storage, "io_suppressed_with_sleepers"),
        field(&storage, "io_sleepers"),
        field(&latency, "slow_syscalls_over_250us_total"),
        text_field(&latency, "slowest_syscalls_us"),
        text_field(&latency, "lock"),
        field(&storage, "io_lock_reap_max_us"),
        field(&storage, "io_lock_copy_max_us"),
        field(&storage, "io_lock_recover_max_us"),
        field(&storage, "io_submit_copy_max_us"),
        field(&storage, "io_submit_publish_max_us"),
    ));
    rt::exit(0)
}
