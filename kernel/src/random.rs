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
//! [`status_text`] (`/sys/random`) reports which sources were used, so a
//! deployment can see whether its generator has a hardware seed. Until at least
//! one source has been absorbed the generator refuses to answer (`EAGAIN`)
//! instead of returning predictable bytes.

use core::arch::x86_64::_rdrand64_step;

use alloc::format;
use alloc::string::String;

use tiger_util::random::Drbg;

use crate::sync::SpinLock;

static DRBG: SpinLock<Drbg> = SpinLock::new("random", Drbg::new());

#[derive(Clone, Copy)]
struct Report {
    ready: bool,
    rdrand_words: u32,
    jitter_samples: u32,
    requests: u64,
    bytes: u64,
}

static REPORT: SpinLock<Report> =
    SpinLock::new("random-report", Report { ready: false, rdrand_words: 0, jitter_samples: 0, requests: 0, bytes: 0 });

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
/// previous delta, so the sequence feeds back into itself.
fn jitter_samples(count: usize) -> [u8; 64] {
    let mut out = [0u8; 64];
    let mut previous = crate::time::tsc_now();
    let mut spin = 3u64;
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
    }
    out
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
    for _ in 0..8 {
        drbg.mix(&jitter_samples(512));
        samples += 512;
    }
    let wall = crate::time::wall_clock_unix().map_or(0, |(s, n)| (s as u64) ^ ((n as u64) << 32));
    drbg.mix(&wall.to_le_bytes());
    drbg.mix(&crate::time::uptime_ms().to_le_bytes());
    drbg.mix(&(init as *const () as usize as u64).to_le_bytes());
    drop(drbg);
    let mut report = REPORT.lock();
    report.ready = words > 0 || samples > 0;
    report.rdrand_words = words;
    report.jitter_samples = samples;
    crate::log::info!(
        "random",
        "seeded: {words} RDRAND words, {samples} jitter samples ({})",
        if words > 0 { "hardware" } else { "timing jitter only" }
    );
}

/// Fills `out` (at most [`MAX_REQUEST`] bytes) with secure random bytes.
pub fn fill(out: &mut [u8]) -> Result<(), i64> {
    if !REPORT.lock().ready {
        return Err(-11);
    }
    let mut drbg = DRBG.lock();
    // Fresh material on every request: a hardware word when there is one, and
    // the TSC either way.
    if let Some(word) = rdrand_word() {
        drbg.mix(&word.to_le_bytes());
    }
    drbg.mix(&crate::time::tsc_now().to_le_bytes());
    drbg.fill(out);
    drop(drbg);
    let mut report = REPORT.lock();
    report.requests += 1;
    report.bytes += out.len() as u64;
    Ok(())
}

pub fn status_text() -> String {
    let r = *REPORT.lock();
    format!(
        "Ready: {}\nSource: {}\nRDRAND words absorbed: {}\nJitter samples absorbed: {}\nRequests served: {}\nBytes served: {}\n",
        if r.ready { "yes" } else { "no" },
        if r.rdrand_words > 0 { "RDRAND + timing jitter" } else { "timing jitter only (no RDRAND on this CPU)" },
        r.rdrand_words,
        r.jitter_samples,
        r.requests,
        r.bytes
    )
}
