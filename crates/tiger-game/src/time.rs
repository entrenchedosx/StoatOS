use tiger_rt as rt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameStep {
    pub delta_us: u64,
    pub steps: u32,
    /// Simulation work still pending after the per-frame catch-up limit.
    pub backlog_steps: u64,
    /// Sub-tick remainder for rendering interpolation.
    pub remainder_us: u64,
}

/// A fixed update clock independent of compositor/presentation rate. It never
/// drops pending updates; a catch-up budget bounds work within one frame.
pub struct FrameClock {
    previous_us: u64,
    step_us: u64,
    accumulated_us: u64,
    max_steps: u32,
}

impl FrameClock {
    pub fn new(step_us: u64, max_steps: u32) -> Option<Self> {
        Self::at(rt::time_us(), step_us, max_steps)
    }

    pub fn at(now_us: u64, step_us: u64, max_steps: u32) -> Option<Self> {
        if step_us == 0 || max_steps == 0 {
            return None;
        }
        Some(Self { previous_us: now_us, step_us, accumulated_us: 0, max_steps })
    }

    pub fn advance(&mut self) -> FrameStep {
        self.advance_to(rt::time_us())
    }

    pub fn advance_to(&mut self, now_us: u64) -> FrameStep {
        let delta_us = now_us.saturating_sub(self.previous_us);
        self.previous_us = self.previous_us.max(now_us);
        self.accumulated_us = self.accumulated_us.saturating_add(delta_us);
        let pending = self.accumulated_us / self.step_us;
        let steps = pending.min(u64::from(self.max_steps)) as u32;
        self.accumulated_us -= u64::from(steps) * self.step_us;
        FrameStep { delta_us, steps, backlog_steps: self.accumulated_us / self.step_us, remainder_us: self.accumulated_us % self.step_us }
    }

    pub fn step_us(&self) -> u64 {
        self.step_us
    }
}

/// Deadline-based sleeping. The caller polls input between early GUI wakeups
/// and calls `remaining_ms` again; the deadline never drifts with render time.
pub struct FramePacer {
    deadline_us: u64,
    period_us: u64,
}

impl FramePacer {
    pub fn new(now_us: u64, period_us: u64) -> Option<Self> {
        if period_us == 0 { None } else { Some(Self { deadline_us: now_us.saturating_add(period_us), period_us }) }
    }

    pub fn remaining_ms(&self, now_us: u64) -> u64 {
        self.deadline_us.saturating_sub(now_us).div_ceil(1000)
    }

    /// Finish this frame and choose a future deadline, skipping only obsolete
    /// presentation deadlines (simulation catch-up belongs to `FrameClock`).
    pub fn next(&mut self, now_us: u64) {
        let behind = now_us.saturating_sub(self.deadline_us);
        let periods = behind / self.period_us + 1;
        self.deadline_us = self.deadline_us.saturating_add(periods.saturating_mul(self.period_us));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_ticks_are_independent_of_frame_partitioning() {
        let mut a = FrameClock::at(0, 50_000, 20).unwrap();
        let mut b = FrameClock::at(0, 50_000, 20).unwrap();
        let a_count: u32 = [16_000, 40_000, 73_000, 120_000, 155_000].into_iter().map(|t| a.advance_to(t).steps).sum();
        let once = b.advance_to(155_000);
        assert_eq!(a_count, 3);
        assert_eq!(a_count, once.steps);
        assert_eq!(once.remainder_us, 5_000);
    }

    #[test]
    fn slow_frames_keep_debt_and_backward_time_adds_nothing() {
        let mut clock = FrameClock::at(1000, 1000, 2).unwrap();
        let first = clock.advance_to(6500);
        assert_eq!((first.steps, first.backlog_steps, first.remainder_us), (2, 3, 500));
        let second = clock.advance_to(6000);
        assert_eq!((second.delta_us, second.steps, second.backlog_steps, second.remainder_us), (0, 2, 1, 500));
        let last = clock.advance_to(6500);
        assert_eq!((last.delta_us, last.steps, last.backlog_steps, last.remainder_us), (0, 1, 0, 500));
    }

    #[test]
    fn pacing_advances_on_schedule_after_a_missed_deadline() {
        let mut pacer = FramePacer::new(0, 16_000).unwrap();
        assert_eq!(pacer.remaining_ms(10_500), 6);
        pacer.next(50_000);
        assert_eq!(pacer.remaining_ms(50_000), 14);
        pacer.next(64_000);
        assert_eq!(pacer.remaining_ms(64_000), 16);
    }
}
