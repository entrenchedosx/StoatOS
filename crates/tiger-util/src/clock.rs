//! Choosing between a tick-counted clock and a cycle counter.
//!
//! The kernel counts PIT interrupts as milliseconds. An emulator or a busy
//! machine can deliver far fewer interrupts than were due (an idle virtual CPU
//! on a coarse host timer delivers a small fraction), so the tick clock falls
//! behind real time and everything built on it (sleeps, timeouts, double-click
//! intervals, the taskbar clock) runs slow. The calibrated TSC does not lose
//! time. On a healthy machine the tick clock stays the authority; once it is
//! seen to lag by a clearly larger margin than any calibration error, the
//! cycle counter becomes the clock for good.
//!
//! The switch is a latch rather than a running correction on purpose: a
//! correction that applies lost time in steps makes the clock jump, and a jump
//! between the two presses of a double-click makes them look seconds apart.
//! After the latch the clock is simply the cycle counter, which is smooth.

/// The tick clock counts as lagging once it is behind the cycle counter by more
/// than `ticks / LAG_DIVISOR + LAG_SLACK_US`, that is about 10 % plus 100 ms.
const LAG_DIVISOR: u64 = 10;
const LAG_SLACK_US: u64 = 100_000;

/// Chooses the uptime to report and whether the cycle counter is now the clock.
///
/// * `ticks_us`: time according to the tick counter.
/// * `tsc_us`: time according to the cycle counter, or `None` when it is not
///   calibrated (then the tick clock is always used).
/// * `latched`: whether an earlier call already switched to the cycle counter.
///
/// Returns `(uptime_us, latched)`; the caller stores the new `latched`. Both
/// sources only ever increase, so the reported clock is monotonic except for
/// the one forward jump when the latch is first set.
pub fn choose(ticks_us: u64, tsc_us: Option<u64>, latched: bool) -> (u64, bool) {
    let Some(tsc_us) = tsc_us else { return (ticks_us, false) };
    let lagging = tsc_us > ticks_us.saturating_add(ticks_us / LAG_DIVISOR).saturating_add(LAG_SLACK_US);
    if latched || lagging {
        // A latched clock never falls back to a tick count that is behind it.
        (tsc_us.max(ticks_us), true)
    } else {
        (ticks_us, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_cycle_counter_the_tick_clock_is_used() {
        assert_eq!(choose(1_000_000, None, false), (1_000_000, false));
        // A latch cannot outlive the counter it depends on.
        assert_eq!(choose(1_000_000, None, true), (1_000_000, false));
    }

    #[test]
    fn a_healthy_machine_keeps_the_tick_clock() {
        // Cycle counter within calibration error either way: no switch.
        for tsc in [990_000_000, 1_000_000_000, 1_001_000_000, 1_050_000_000, 1_099_000_000] {
            assert_eq!(choose(1_000_000_000, Some(tsc), false), (1_000_000_000, false), "tsc={tsc}");
        }
        // A cycle counter running slow is simply ignored.
        assert_eq!(choose(5_000_000, Some(1_000_000), false), (5_000_000, false));
    }

    #[test]
    fn a_lagging_tick_clock_hands_over_to_the_cycle_counter() {
        // 6 s of real time but 0.4 s of ticks (the idle-VM case).
        assert_eq!(choose(400_000, Some(6_000_000), false), (6_000_000, true));
        // Just past the margin (10 % + 100 ms of 10 s) switches; just inside does not.
        assert_eq!(choose(10_000_000, Some(11_100_001), false), (11_100_001, true));
        assert_eq!(choose(10_000_000, Some(11_099_999), false), (10_000_000, false));
    }

    #[test]
    fn the_latch_holds_even_if_ticks_recover() {
        assert_eq!(choose(9_000_000, Some(9_050_000), true), (9_050_000, true));
        // And never goes behind either source.
        assert_eq!(choose(9_100_000, Some(9_050_000), true), (9_100_000, true));
    }

    #[test]
    fn the_clock_is_smooth_and_monotonic_after_the_switch() {
        let mut latched = false;
        let mut previous = 0;
        let mut biggest_step = 0;
        let mut switched_at = None;
        // 7 % of ticks arrive; sampled every 10 ms of real time.
        for step in 0..5_000u64 {
            let tsc = step * 10_000;
            let ticks = step * 700;
            let (uptime, now_latched) = choose(ticks, Some(tsc), latched);
            assert!(uptime >= previous, "step {step}: {uptime} < {previous}");
            if now_latched && !latched {
                switched_at = Some(step);
            } else if latched {
                biggest_step = biggest_step.max(uptime - previous);
            }
            latched = now_latched;
            previous = uptime;
        }
        assert!(latched, "a 7 % tick delivery rate must trigger the switch");
        assert!(switched_at.is_some_and(|step| step < 50), "switch should happen early: {switched_at:?}");
        assert_eq!(biggest_step, 10_000, "after the switch every step is exactly the real time that passed");
        assert_eq!(previous, 4_999 * 10_000, "and the clock equals real time");
    }

    #[test]
    fn extreme_values_saturate_instead_of_overflowing() {
        assert_eq!(choose(u64::MAX, Some(u64::MAX), false), (u64::MAX, false));
        assert_eq!(choose(0, Some(u64::MAX), false), (u64::MAX, true));
        assert_eq!(choose(u64::MAX, Some(0), true), (u64::MAX, true));
    }
}
