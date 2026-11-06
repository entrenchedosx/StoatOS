//! System time: PIT-driven tick counter, uptime and the wall clock.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tiger_util::datetime::DateTime;

use crate::arch::interrupts::register_irq;
use crate::arch::{self, pit};

const IRQ_TIMER: u8 = 0;

static TICKS: AtomicU64 = AtomicU64::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Wall-clock time read from the RTC at boot, together with the uptime (in
/// microseconds) at which it was read. Later wall-clock queries add the
/// uptime delta, so the CMOS is only touched once.
static BOOT_WALL_CLOCK: crate::sync::SpinLock<Option<(DateTime, u64)>> =
    crate::sync::SpinLock::new("wallclock", None);

fn on_timer_irq() {
    TICKS.fetch_add(1, Ordering::Relaxed);
}

/// Starts the system tick. Requires the PIC to be initialised and the IDT loaded.
pub fn init() {
    register_irq(IRQ_TIMER, on_timer_irq);
    pit::init();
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

/// Whether the tick source has been started.
pub fn is_running() -> bool {
    RUNNING.load(Ordering::Acquire)
}

/// Timer interrupts since boot.
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// Tick frequency in hertz (rounded).
pub fn tick_hz() -> u64 {
    (pit::BASE_HZ + u64::from(pit::RELOAD) / 2) / u64::from(pit::RELOAD)
}

/// Microseconds since the tick source started.
pub fn uptime_us() -> u64 {
    let t = u128::from(ticks());
    (t * u128::from(pit::RELOAD) * 1_000_000 / u128::from(pit::BASE_HZ)) as u64
}

/// Milliseconds since the tick source started.
pub fn uptime_ms() -> u64 {
    uptime_us() / 1_000
}

/// Current wall-clock time in UTC, if the RTC provided a valid date at boot.
pub fn wall_clock() -> Option<DateTime> {
    let (base, base_uptime_us) = (*BOOT_WALL_CLOCK.lock())?;
    let elapsed_s = (uptime_us().saturating_sub(base_uptime_us) / 1_000_000) as i64;
    Some(DateTime::from_unix(base.unix_timestamp() + elapsed_s))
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
