//! System time: PIT-driven tick counter, uptime and the wall clock.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use stoat_util::datetime::DateTime;

use crate::arch::interrupts::register_irq;
use crate::arch::{self, pit};

const IRQ_TIMER: u8 = 0;

static TICKS: AtomicU64 = AtomicU64::new(0);
/// TSC cycles per microsecond, or zero before (or without) calibration.
static TSC_PER_US: AtomicU64 = AtomicU64::new(0);
/// TSC reading when the tick counter started, the origin of the cycle clock.
static TSC_ORIGIN: AtomicU64 = AtomicU64::new(0);
/// Set once the tick counter has been seen lagging and the TSC became the
/// clock (see `stoat_util::clock`); it is never cleared.
static TSC_IS_CLOCK: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Last high-resolution result. Clamping protects clients if firmware's TSC
/// ever moves backwards; no uncalibrated cycle counts cross the userspace ABI.
static MONOTONIC_US: AtomicU64 = AtomicU64::new(0);

/// Wall-clock time read from the RTC at boot, together with the uptime (in
/// microseconds) at which it was read. Later wall-clock queries add the
/// uptime delta, so the CMOS is only touched once.
static BOOT_WALL_CLOCK: crate::sync::SpinLock<Option<(DateTime, u64)>> = crate::sync::SpinLock::new("wallclock", None);

fn on_timer_irq() {
    TICKS.fetch_add(1, Ordering::Relaxed);
}

/// Starts the system tick. Requires the PIC to be initialised and the IDT loaded.
pub fn init() {
    register_irq(IRQ_TIMER, on_timer_irq);
    pit::init();
    TSC_ORIGIN.store(tsc_now(), Ordering::Relaxed);
    RUNNING.store(true, Ordering::Release);

    let rtc = arch::rtc::read();
    *BOOT_WALL_CLOCK.lock() = rtc.map(|t| (t, uptime_us()));
    match rtc {
        Some(t) => crate::log::info!(
            "time",
            "system tick at {} Hz; RTC reads {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
            tick_hz(),
            t.year,
            t.month,
            t.day,
            t.hour,
            t.minute,
            t.second
        ),
        None => crate::log::warn!("time", "RTC contents are invalid; wall clock unavailable"),
    }
}

/// Measures the TSC against PIT channel 2 for about 20 ms. Works with
/// interrupts disabled, so it can run before the system tick exists; callers
/// needing bounded busy-waits (device polling with interrupts masked) use it
/// because the tick counter does not advance while interrupts are off.
pub fn calibrate_tsc() {
    const COUNT: u16 = 23_864; // 19 999 us at the 1 193 182 Hz input clock
    const MICROS: u64 = COUNT as u64 * 1_000_000 / pit::BASE_HZ;
    if !arch::cpu::info().features.tsc {
        crate::log::warn!("time", "no TSC; bounded waits fall back to iteration limits");
        return;
    }
    let start = read_tsc();
    let reached = pit::busy_wait_ticks(COUNT);
    let cycles = read_tsc().wrapping_sub(start);
    let per_us = cycles / MICROS;
    // Anything outside 100 MHz..100 GHz is a failed measurement, not a clock.
    if !reached || !(100..=100_000).contains(&per_us) {
        crate::log::warn!("time", "TSC calibration failed ({cycles} cycles); bounded waits use iteration limits");
        return;
    }
    TSC_PER_US.store(per_us, Ordering::Relaxed);
    crate::latency::enable(per_us);
    crate::log::info!("time", "TSC calibrated against PIT channel 2: {per_us} MHz");
}

fn read_tsc() -> u64 {
    // SAFETY: RDTSC has no memory effects; callers check the TSC feature bit.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// A hang bound for busy-waits that run with interrupts masked. It is wall-clock
/// based when the TSC is calibrated, so slow emulation or a slow host disk does
/// not turn a long operation into a false failure; otherwise it counts polls.
pub struct Deadline {
    end_tsc: Option<u64>,
    polls_left: u64,
}

impl Deadline {
    /// Iteration budget per millisecond when no clock is available. Deliberately
    /// large: this path only needs to terminate eventually, not be accurate.
    const FALLBACK_POLLS_PER_MS: u64 = 200_000;

    pub fn after_ms(ms: u64) -> Self {
        let per_us = TSC_PER_US.load(Ordering::Relaxed);
        Self {
            end_tsc: (per_us != 0).then(|| read_tsc().saturating_add(ms.saturating_mul(1000).saturating_mul(per_us))),
            polls_left: ms.saturating_mul(Self::FALLBACK_POLLS_PER_MS),
        }
    }

    /// Returns true once the bound has been exceeded. Call once per poll.
    pub fn expired(&mut self) -> bool {
        match self.end_tsc {
            Some(end) => read_tsc() >= end,
            None => {
                self.polls_left = self.polls_left.saturating_sub(1);
                self.polls_left == 0
            }
        }
    }
}

/// Microseconds elapsed since `start_tsc`, or zero when the TSC is uncalibrated.
pub fn tsc_micros_since(start_tsc: u64) -> u64 {
    match TSC_PER_US.load(Ordering::Relaxed) {
        0 => 0,
        per_us => read_tsc().saturating_sub(start_tsc) / per_us,
    }
}

/// Calibrated TSC cycles per microsecond, or zero before calibration. A caller
/// that converts several intervals can read this once instead of dividing per
/// interval.
pub fn tsc_per_us() -> u64 {
    TSC_PER_US.load(Ordering::Relaxed)
}

/// Raw TSC reading for [`tsc_micros_since`].
pub fn tsc_now() -> u64 {
    if arch::cpu::info().features.tsc { read_tsc() } else { 0 }
}

/// Timer interrupts since boot.
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// Tick frequency in hertz (rounded).
pub fn tick_hz() -> u64 {
    (pit::BASE_HZ + u64::from(pit::RELOAD) / 2) / u64::from(pit::RELOAD)
}

/// Whether the calibrated TSC has replaced the tick counter as the clock (the tick counter was
/// seen lagging; see [`uptime_us`]).
pub fn tsc_is_clock() -> bool {
    TSC_IS_CLOCK.load(Ordering::Relaxed)
}

/// Microseconds the tick counter alone accounts for.
fn tick_micros() -> u64 {
    let t = u128::from(ticks());
    (t * u128::from(pit::RELOAD) * 1_000_000 / u128::from(pit::BASE_HZ)) as u64
}

/// Microseconds since the tick source started, according to the calibrated TSC.
fn tsc_micros() -> Option<u64> {
    let per_us = TSC_PER_US.load(Ordering::Relaxed);
    // Zero means the tick counter has not started, so there is no origin yet.
    let origin = TSC_ORIGIN.load(Ordering::Relaxed);
    (per_us != 0 && origin != 0).then(|| read_tsc().saturating_sub(origin) / per_us)
}

/// Microseconds of timer interrupts that were due but never arrived (an idle
/// virtual CPU on a coarse host timer delivers few), zero while the tick
/// counter keeps up. Once the TSC has taken over, this is how far behind the
/// tick counter alone would be.
pub fn lost_tick_micros() -> u64 {
    if TSC_IS_CLOCK.load(Ordering::Relaxed) { tsc_micros().unwrap_or(0).saturating_sub(tick_micros()) } else { 0 }
}

/// Microseconds since the tick source started. The PIT tick count is the
/// authority while it keeps up; if it is seen lagging the calibrated TSC
/// becomes the clock, so sleeps, timeouts and double-click intervals stay in
/// real time under an emulator that coalesces timer interrupts.
pub fn uptime_us() -> u64 {
    let (uptime, latched) = stoat_util::clock::choose(tick_micros(), tsc_micros(), TSC_IS_CLOCK.load(Ordering::Relaxed));
    if latched {
        TSC_IS_CLOCK.store(true, Ordering::Relaxed);
    }
    uptime
}

/// Milliseconds since the tick source started.
pub fn uptime_ms() -> u64 {
    uptime_us() / 1_000
}

/// CPU microseconds consumed by the calling process group.
#[cfg(feature = "legacy-desktop")]
pub fn cpu_us() -> u64 {
    crate::process::cpu_time_us()
}

/// Microsecond clock for frame pacing and profiling. Unlike `uptime_us`, the
/// calibrated cycle clock is used immediately so clients can measure intervals
/// shorter than a timer interrupt. Both clocks have the tick source's origin,
/// but clients must measure an interval using a single clock. On machines with
/// no calibrated TSC this has the PIT's coarser resolution. This is an elapsed
/// clock, not a wall clock and not a microsecond sleep guarantee.
pub fn monotonic_us() -> u64 {
    let observed = tsc_micros().unwrap_or_else(tick_micros).min(i64::MAX as u64);
    MONOTONIC_US.fetch_max(observed, Ordering::Relaxed).max(observed)
}

/// Current wall-clock time in UTC, if the RTC provided a valid date at boot.
pub fn wall_clock() -> Option<DateTime> {
    let (base, base_uptime_us) = (*BOOT_WALL_CLOCK.lock())?;
    let elapsed_s = (uptime_us().saturating_sub(base_uptime_us) / 1_000_000) as i64;
    Some(DateTime::from_unix(base.unix_timestamp() + elapsed_s))
}

/// Wall-clock time as Unix seconds plus nanoseconds, if the RTC was valid at
/// boot. The RTC is read once, so this is the boot-time wall clock advanced by
/// the monotonic uptime; it has microsecond resolution and is not NTP-disciplined.
pub fn wall_clock_unix() -> Option<(i64, u32)> {
    let (base, base_uptime_us) = (*BOOT_WALL_CLOCK.lock())?;
    let elapsed_us = uptime_us().saturating_sub(base_uptime_us);
    Some((base.unix_timestamp() + (elapsed_us / 1_000_000) as i64, ((elapsed_us % 1_000_000) * 1000) as u32))
}

/// Blocks until `ms` milliseconds have elapsed, halting between ticks.
///
/// Only for use outside interrupt context after [`init`].
pub fn sleep_ms(ms: u64) {
    let deadline = uptime_ms() + ms;
    while uptime_ms() < deadline {
        arch::wait_for_interrupt();
    }
}
