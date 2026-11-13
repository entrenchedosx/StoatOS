//! The kernel's source of secure random bytes (`GETRANDOM`).
//!
//! A ChaCha20 generator with fast key erasure ([`tiger_util::random::Drbg`])
//! is seeded at boot and reseeded on every request:
//!
//! * `RDRAND`, when the CPU has it: up to 64 words, each retried a bounded
//!   number of times, because the instruction can transiently fail.
//! * Timing jitter: the low bits of many time-stamp-counter deltas taken around
//!   short, data-dependent busy loops. This is real but weak entropy, and the
//!   only source on a CPU without `RDRAND` (QEMU's default CPU model has none:
//!   start the guest with `-cpu max` or `+rdrand` for a hardware source).
//! * The wall clock, the uptime counter and addresses of kernel objects, which
//!   are not secret but make streams differ between boots.
//!
//! [`status_text`] (`/sys/random`, `RANDOM_INFO` in ABI 1.13) reports which
//! sources were used and how strong the result is claimed to be. The report
//! distinguishes *ready* (the generator will answer) from *strong* (a hardware
//! seed was absorbed, so the stream does not rest on timing jitter alone). Until
//! at least one real source has been absorbed the generator refuses to answer
//! (`EAGAIN`) instead of returning predictable bytes.
//!
//! Jitter credit is deliberately conservative: it is accumulated only from
//! non-zero TSC deltas, at 1 bit per 16 samples, and capped. It is enough to run
//! the system, and it is *not* presented as a substitute for a hardware seed.

use core::arch::x86_64::_rdrand64_step;
use core::sync::atomic::{AtomicU64, Ordering};

use alloc::format;
use alloc::string::String;

use tiger_protocol::abi::RandomInfo;
use tiger_util::random::Drbg;

use crate::sync::SpinLock;

static DRBG: SpinLock<Drbg> = SpinLock::new("random", Drbg::new());

/// Lock-free accumulator for interrupt-time entropy samples (disk, network).
/// Interrupt handlers must not take the DRBG lock: a nested interrupt while a
/// request holds it would deadlock on one CPU. They XOR a TSC-derived value here
/// instead, and the next request absorbs it.
static STIR: AtomicU64 = AtomicU64::new(0);
static STIR_COUNT: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy)]
struct Report {
    ready: bool,
    strong: bool,
    quality_bits: u64,
    rdrand_words: u32,
    jitter_samples: u32,
    stir_samples: u32,
    requests: u64,
    bytes: u64,
}

static REPORT: SpinLock<Report> = SpinLock::new(
    "random-report",
    Report { ready: false, strong: false, quality_bits: 0, rdrand_words: 0, jitter_samples: 0, stir_samples: 0, requests: 0, bytes: 0 },
);

/// Largest request a single call serves.
pub const MAX_REQUEST: usize = 256;

fn rdrand_word() -> Option<u64> {
    if !crate::arch::cpu::info().features.rdrand {
        return None;
    }
    for _ in 0..16 {
        let mut value = 0u64;
        // SAFETY: the CPU advertises RDRAND (checked above); the instruction
        // only writes `value` and reports success in the carry flag.
        if unsafe { _rdrand64_step(&mut value) } == 1 {
            return Some(value);
        }
    }
    None
}

/// Collects timing jitter: TSC deltas around a short loop whose length depends on the
/// previous delta, so the sequence feeds back into itself. The second value counts
/// deltas that actually changed, which is what earns entropy credit: a machine
/// whose clock does not advance (no TSC) produces no usable source here.
fn jitter_samples(count: usize) -> ([u8; 64], u32) {
    let mut out = [0u8; 64];
    let mut previous = crate::time::tsc_now();
    let mut spin = 3u64;
    let mut useful = 0u32;
    for i in 0..count {
        let mut x = previous | 1;
        for _ in 0..(spin & 63) + 8 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            core::hint::black_box(&mut x);
        }
        let now = crate::time::tsc_now();
        let delta = now.wrapping_sub(previous);
        previous = now;
        spin = spin.wrapping_add(delta ^ x);
        out[i % 64] = out[i % 64].rotate_left(3) ^ (delta as u8) ^ ((delta >> 8) as u8);
        if delta != 0 && delta < (1 << 24) {
            useful += 1;
        }
    }
    (out, useful)
}

/// Adds one TSC-derived sample from an interrupt handler (disk or network
/// completion). Called with the sample already computed so the handler does not
/// extend its interrupt-disabled section.
pub fn stir(sample: u64) {
    // xorshift-scramble so a steady repeat of the same delta cannot cancel
    // itself out in the accumulator.
    let mixed = sample.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(17) ^ sample;
    STIR.fetch_xor(mixed, Ordering::Relaxed);
    STIR_COUNT.fetch_add(1, Ordering::Relaxed);
}

/// Absorbs the interrupt-time accumulator into the generator. Returns the
/// number of samples absorbed since the previous call.
fn absorb_stir(drbg: &mut Drbg) -> u32 {
    let count = STIR_COUNT.swap(0, Ordering::AcqRel).min(u32::MAX as u64) as u32;
    if count != 0 {
        let value = STIR.swap(0, Ordering::AcqRel);
        drbg.mix(&value.to_le_bytes());
        drbg.mix(&count.to_le_bytes());
    }
    count
}

/// Seeds the generator. Called once at boot, after the clocks are running.
pub fn init() {
    let mut drbg = DRBG.lock();
    let mut words = 0u32;
    for _ in 0..64 {
        match rdrand_word() {
            Some(word) => {
                drbg.mix(&word.to_le_bytes());
                words += 1;
            }
            None => break,
        }
    }
    let mut samples = 0u32;
    let mut useful = 0u32;
    for _ in 0..8 {
        let (bytes, changed) = jitter_samples(512);
        drbg.mix(&bytes);
        samples += 512;
        useful = useful.saturating_add(changed);
    }
    let wall = crate::time::wall_clock_unix().map_or(0, |(s, n)| (s as u64) ^ ((n as u64) << 32));
    drbg.mix(&wall.to_le_bytes());
    drbg.mix(&crate::time::uptime_ms().to_le_bytes());
    drbg.mix(&(init as *const () as usize as u64).to_le_bytes());
    let stirs = absorb_stir(&mut drbg);
    drop(drbg);
    // Credit: a hardware word is a full 64-bit seed; timing jitter earns one
    // bit per 16 useful samples, capped at 256 bits, which is enough to key a
    // DRBG but never enough to call the source strong by itself.
    let hardware_bits = u64::from(words) * 64;
    let jitter_bits = (u64::from(useful) / 16).min(256);
    let stir_bits = (u64::from(stirs) / 16).min(128);
    let quality_bits = hardware_bits + jitter_bits + stir_bits;
    let ready = quality_bits >= 128;
    let mut report = REPORT.lock();
    report.ready = ready;
    report.strong = words > 0;
    report.quality_bits = quality_bits;
    report.rdrand_words = words;
    report.jitter_samples = samples;
    report.stir_samples = stirs;
    crate::log::info!(
        "random",
        "seeded: {words} RDRAND words, {useful}/{samples} useful jitter samples ({quality_bits} bits, {})",
        if words > 0 { "hardware" } else { "timing jitter only - not strong" }
    );
    if !ready {
        crate::log::warn!("random", "no usable entropy source; GETRANDOM will refuse until one is absorbed");
    }
}

/// Fills `out` (at most [`MAX_REQUEST`] bytes) with secure random bytes.
pub fn fill(out: &mut [u8]) -> Result<(), i64> {
    if !REPORT.lock().ready {
        return Err(-11);
    }
    let mut drbg = DRBG.lock();
    // Fresh material on every request: a hardware word when there is one, the
    // TSC either way, and whatever interrupts have stirred in since last time.
    if let Some(word) = rdrand_word() {
        drbg.mix(&word.to_le_bytes());
    }
    drbg.mix(&crate::time::tsc_now().to_le_bytes());
    let stirs = absorb_stir(&mut drbg);
    drbg.fill(out);
    drop(drbg);
    let mut report = REPORT.lock();
    report.requests += 1;
    report.bytes += out.len() as u64;
    // A long-running system keeps earning a little credit from device timing,
    // but only to the jitter ceiling: this never turns a jitter-only boot into
    // a claimed hardware source.
    if stirs != 0 && report.quality_bits < 512 {
        report.quality_bits = (report.quality_bits + u64::from(stirs) / 16).min(512);
        report.stir_samples = report.stir_samples.saturating_add(stirs);
    }
    Ok(())
}

/// The machine-readable entropy report of ABI 1.13.
pub fn info() -> RandomInfo {
    let r = *REPORT.lock();
    RandomInfo {
        ready: u64::from(r.ready),
        strong: u64::from(r.strong),
        quality_bits: r.quality_bits,
        reserved: 0,
        rdrand_words: u64::from(r.rdrand_words),
        jitter_samples: u64::from(r.jitter_samples),
        requests: r.requests,
        bytes: r.bytes,
    }
}

pub fn status_text() -> String {
    let r = *REPORT.lock();
    format!(
        "Ready: {}\nStrength: {}\nSource: {}\nAssessed entropy credit: {} bits\nRDRAND words absorbed: {}\nJitter samples absorbed: {}\nDevice-timing samples absorbed: {}\nRequests served: {}\nBytes served: {}\n",
        if r.ready { "yes" } else { "no" },
        if r.strong { "strong (hardware seed)" } else { "weak (no hardware seed; timing jitter only)" },
        if r.rdrand_words > 0 { "RDRAND + timing jitter" } else { "timing jitter only (no RDRAND on this CPU)" },
        r.quality_bits,
        r.rdrand_words,
        r.jitter_samples,
        r.stir_samples,
        r.requests,
        r.bytes
    )
}
