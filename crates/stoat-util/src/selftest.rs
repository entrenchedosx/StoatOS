//! Pass criteria of the boot self-tests that depend on how many timer interrupts the host delivers.
//!
//! The userspace self-test runs two CPU-bound workers for a fixed span of clock time and counts how
//! often the scheduler preempted each of them from a timer interrupt. The count is a function of the
//! timer tick rate the *host* delivers, not only of the scheduler. Under QEMU TCG on a host with a
//! coarse timer (Windows without a 1 ms timer request) the guest reports, at boot,
//! `only 8 of ~110 due ticks arrived (host timer coalescing)`; every retained boot log with that
//! warning shows 2 to 6 preemptions per worker, and one shows a worker preempted exactly once. The
//! old rule (at least 2 each, and the larger count at most twice the smaller) therefore failed a
//! correct kernel, the desktop kept running, and `userspace: verified` never appeared
//! (docs/BOOT_SELFTEST.md).
//!
//! What the test can honestly establish is:
//!
//! * each worker was taken off the CPU by a timer interrupt at least once, and then resumed and ran
//!   to a normal exit (the exit status is checked separately), and
//! * when there are enough samples for a ratio to mean anything, neither worker was favoured.

/// Smallest per-worker sample for which the fairness ratio is judged. With fewer preemptions the
/// counts are small integers (1 against 3 is a ratio of 3 and means nothing).
pub const FAIRNESS_MIN_SAMPLES: u64 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreemptionVerdict {
    /// A worker was never preempted by the timer: preemption is not working (or no tick arrived).
    Starved,
    /// Both were preempted; the sample is too small to judge fairness, and none is claimed.
    Preempted,
    /// Both were preempted, enough times to judge, and neither was favoured.
    Fair,
    /// Enough samples, and one worker got more than twice the other's share.
    Unfair,
}

impl PreemptionVerdict {
    pub fn passed(self) -> bool {
        matches!(self, Self::Preempted | Self::Fair)
    }

    pub fn describe(self) -> &'static str {
        match self {
            Self::Starved => "a worker was never preempted by the timer",
            Self::Preempted => "both workers were preempted by the timer; too few samples to judge fairness",
            Self::Fair => "both workers were preempted by the timer, fairly",
            Self::Unfair => "timer preemption favoured one worker by more than 2x",
        }
    }
}

/// Judges the preemption counts of the two self-test workers.
pub fn preemption_verdict(a: u64, b: u64) -> PreemptionVerdict {
    if a == 0 || b == 0 {
        PreemptionVerdict::Starved
    } else if a.min(b) < FAIRNESS_MIN_SAMPLES {
        PreemptionVerdict::Preempted
    } else if a.min(b) * 2 >= a.max(b) {
        PreemptionVerdict::Fair
    } else {
        PreemptionVerdict::Unfair
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_seen_on_a_host_that_coalesces_timer_ticks_pass() {
        // From retained boot logs that carry the "host timer coalescing" warning. The first of these
        // (worker-a preempted once) is the boot that never printed `userspace: verified`.
        for (a, b) in [(1, 3), (2, 2), (2, 3), (3, 3), (4, 3), (5, 6), (2, 4), (2, 5), (1, 1)] {
            assert!(preemption_verdict(a, b).passed(), "{a}/{b}");
        }
    }

    #[test]
    fn counts_seen_with_a_fine_timer_pass() {
        for (a, b) in [(8, 8), (9, 11), (14, 16), (16, 17), (24, 24), (10, 12), (9, 18)] {
            assert_eq!(preemption_verdict(a, b), PreemptionVerdict::Fair, "{a}/{b}");
        }
    }

    #[test]
    fn a_worker_that_was_never_preempted_fails() {
        assert_eq!(preemption_verdict(0, 5), PreemptionVerdict::Starved);
        assert_eq!(preemption_verdict(7, 0), PreemptionVerdict::Starved);
        assert_eq!(preemption_verdict(0, 0), PreemptionVerdict::Starved);
        assert!(!preemption_verdict(0, 100).passed());
    }

    #[test]
    fn a_real_imbalance_is_still_caught_when_there_are_enough_samples() {
        assert_eq!(preemption_verdict(8, 17), PreemptionVerdict::Unfair);
        assert_eq!(preemption_verdict(10, 40), PreemptionVerdict::Unfair);
        assert!(!preemption_verdict(9, 100).passed());
        // Exactly twice is allowed; one more is not.
        assert_eq!(preemption_verdict(8, 16), PreemptionVerdict::Fair);
        assert_eq!(preemption_verdict(8, 17), PreemptionVerdict::Unfair);
    }

    #[test]
    fn the_verdict_is_symmetric() {
        for a in 0..40 {
            for b in 0..40 {
                assert_eq!(preemption_verdict(a, b), preemption_verdict(b, a));
            }
        }
    }
}
