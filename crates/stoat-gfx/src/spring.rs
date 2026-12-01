//! Damped springs and easing curves in fixed point.
//!
//! The kernel is built without floating point, so every quantity here is
//! Q16.16 (`65536` is `1.0`). A [`Spring`] chases a target; retargeting it in
//! the middle of a motion keeps its position *and* velocity, so an animation
//! that is interrupted (a window closed while it is still opening, a minimise
//! reversed half way) bends smoothly instead of jumping.
//!
//! Time is explicit: [`Spring::step`] takes the milliseconds since the last
//! call and integrates in fixed 2 ms substeps, so the path a spring takes does
//! not depend on how long the compositor took to draw each frame. A slow frame
//! shortens nothing and stretches nothing; it just samples the same curve
//! further along.

/// `1.0` in Q16.16.
pub const ONE: i32 = 1 << 16;

/// Largest time one [`Spring::step`] call integrates. Longer gaps (a stalled
/// frame, the first frame after idle) are treated as this long: the motion
/// resumes where it would be a quarter of a second later and cannot overshoot
/// into a numerically wild state.
pub const MAX_STEP_MS: u32 = 250;

const SUBSTEP_MS: u32 = 2;
/// Distance and speed below which a spring is considered at rest.
const REST_DISTANCE: i64 = 48;
const REST_SPEED: i64 = 640;

/// Spring constants: how fast it responds and how much it overshoots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpringCfg {
    stiffness: i64,
    damping: i64,
}

impl SpringCfg {
    /// A spring whose undamped period is `response_ms` and whose damping ratio
    /// is `damping_q8 / 256` (256 is critically damped: the fastest approach
    /// with no overshoot; 200 overshoots by about 1.5 %; 150 by about 9 %).
    pub const fn new(response_ms: u32, damping_q8: u32) -> Self {
        // omega = 2 pi / T, in Q16.16 radians per second.
        let omega = 411_775_000u64 / response_ms as u64;
        Self { stiffness: ((omega * omega) >> 16) as i64, damping: (2 * damping_q8 as u64 * omega / 256) as i64 }
    }
}

/// A value that chases a target with spring dynamics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spring {
    /// Current value, Q16.16.
    pub value: i32,
    /// Current velocity, Q16.16 per second.
    pub velocity: i32,
    /// Where it is heading, Q16.16.
    pub target: i32,
}

impl Spring {
    /// A spring resting at `value`.
    pub const fn at(value: i32) -> Self {
        Self { value, velocity: 0, target: value }
    }

    /// A spring at `from` heading for `to`.
    pub const fn from_to(from: i32, to: i32) -> Self {
        Self { value: from, velocity: 0, target: to }
    }

    /// Changes the destination. Position and velocity are kept.
    pub fn set_target(&mut self, target: i32) {
        self.target = target;
    }

    /// Jumps to `value` and stops there.
    pub fn snap(&mut self, value: i32) {
        *self = Self::at(value);
    }

    /// True when the spring is at its target and no longer moving.
    pub fn at_rest(&self) -> bool {
        self.value == self.target && self.velocity == 0
    }

    /// Advances the spring by `dt_ms` milliseconds. Returns whether it is still
    /// moving afterwards.
    pub fn step(&mut self, cfg: &SpringCfg, dt_ms: u32) -> bool {
        if self.at_rest() {
            return false;
        }
        let mut remaining = dt_ms.min(MAX_STEP_MS);
        let mut value = self.value as i64;
        let mut velocity = self.velocity as i64;
        let target = self.target as i64;
        while remaining > 0 {
            let sub = remaining.min(SUBSTEP_MS);
            remaining -= sub;
            let h = (sub as i64 * 65_536) / 1000;
            // Semi-implicit Euler: velocity first, then position with the new
            // velocity. Stable for the stiffness ranges used here.
            let accel = ((cfg.stiffness * (target - value)) >> 16) - ((cfg.damping * velocity) >> 16);
            velocity += (accel * h) >> 16;
            value += (velocity * h) >> 16;
        }
        if (target - value).abs() <= REST_DISTANCE && velocity.abs() <= REST_SPEED {
            self.value = self.target;
            self.velocity = 0;
            return false;
        }
        self.value = value.clamp(i32::MIN as i64 / 2, i32::MAX as i64 / 2) as i32;
        self.velocity = velocity.clamp(i32::MIN as i64 / 2, i32::MAX as i64 / 2) as i32;
        true
    }

    /// The value in whole units, rounded.
    pub fn px(&self) -> i32 {
        (self.value + ONE / 2) >> 16
    }

    /// The value clamped to `0..=ONE`, for use as an opacity or progress.
    pub fn unit(&self) -> i32 {
        self.value.clamp(0, ONE)
    }
}

/// Linear interpolation between `a` and `b` at `t` (Q16.16, 0..=ONE).
#[inline]
pub fn lerp(a: i32, b: i32, t: i32) -> i32 {
    a + (((b as i64 - a as i64) * t as i64) >> 16) as i32
}

/// `3t^2 - 2t^3` for `t` in `0..=ONE`.
#[inline]
pub fn smoothstep(t: i32) -> i32 {
    let t = t.clamp(0, ONE) as i64;
    ((t * t * (3 * 65_536 - 2 * t)) >> 32) as i32
}

/// Decelerating curve: fast first, settling at the end.
#[inline]
pub fn ease_out_cubic(t: i32) -> i32 {
    let inv = (ONE - t.clamp(0, ONE)) as i64;
    ONE - ((inv * inv * inv) >> 32) as i32
}

/// Converts whole units to Q16.16.
#[inline]
pub const fn fx(v: i32) -> i32 {
    v << 16
}

/// Converts a Q16.16 value to an 8-bit opacity (0..=255).
#[inline]
pub fn to_alpha(v: i32) -> u8 {
    ((v.clamp(0, ONE) as i64 * 255 + 32_768) >> 16) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNAPPY: SpringCfg = SpringCfg::new(220, 200);
    const CRITICAL: SpringCfg = SpringCfg::new(220, 256);

    fn run(spring: &mut Spring, cfg: &SpringCfg, frame_ms: u32, total_ms: u32) {
        let mut t = 0;
        while t < total_ms {
            spring.step(cfg, frame_ms);
            t += frame_ms;
        }
    }

    #[test]
    fn a_spring_settles_on_its_target_and_reports_rest() {
        let mut s = Spring::from_to(0, ONE);
        run(&mut s, &SNAPPY, 16, 1500);
        assert!(s.at_rest(), "{s:?}");
        assert_eq!(s.value, ONE);
    }

    #[test]
    fn critical_damping_does_not_overshoot_and_underdamping_does() {
        let mut critical = Spring::from_to(0, ONE);
        let mut bouncy = Spring::from_to(0, ONE);
        let (mut max_critical, mut max_bouncy) = (0, 0);
        for _ in 0..200 {
            critical.step(&CRITICAL, 8);
            bouncy.step(&SpringCfg::new(220, 120), 8);
            max_critical = max_critical.max(critical.value);
            max_bouncy = max_bouncy.max(bouncy.value);
        }
        assert!(max_critical <= ONE, "critically damped overshot to {max_critical}");
        assert!(max_bouncy > ONE + ONE / 50, "an underdamped spring should overshoot, peak {max_bouncy}");
    }

    #[test]
    fn the_path_does_not_depend_on_frame_time() {
        // The same 300 ms of motion sampled with 4 ms frames and with one
        // 100 ms and 33 ms frames must land within a hair of each other.
        let mut fine = Spring::from_to(0, ONE);
        let mut coarse = Spring::from_to(0, ONE);
        for _ in 0..75 {
            fine.step(&SNAPPY, 4);
        }
        for _ in 0..3 {
            coarse.step(&SNAPPY, 100);
        }
        let gap = (fine.value - coarse.value).abs();
        assert!(gap < ONE / 100, "fine {} vs coarse {}", fine.value, coarse.value);
    }

    #[test]
    fn retargeting_keeps_position_and_velocity() {
        let mut s = Spring::from_to(0, ONE);
        run(&mut s, &SNAPPY, 8, 80);
        let (value, velocity) = (s.value, s.velocity);
        assert!(value > 0 && velocity > 0);
        s.set_target(0);
        // Nothing jumps at the moment of the change.
        assert_eq!((s.value, s.velocity), (value, velocity));
        s.step(&SNAPPY, 8);
        assert!((s.value - value).abs() < ONE / 8, "moved {} in 8 ms", s.value - value);
        run(&mut s, &SNAPPY, 16, 2000);
        assert!(s.at_rest() && s.value == 0);
    }

    #[test]
    fn a_stalled_frame_is_bounded() {
        let mut s = Spring::from_to(0, fx(100));
        s.step(&SNAPPY, 60_000);
        assert!(s.value.abs() < fx(400), "{s:?}");
    }

    #[test]
    fn easing_curves_hit_their_endpoints_and_are_monotonic() {
        assert_eq!(smoothstep(0), 0);
        assert_eq!(smoothstep(ONE), ONE);
        assert_eq!(ease_out_cubic(0), 0);
        assert_eq!(ease_out_cubic(ONE), ONE);
        let (mut a, mut b) = (0, 0);
        for i in 0..=64 {
            let t = i * ONE / 64;
            assert!(smoothstep(t) >= a && ease_out_cubic(t) >= b);
            a = smoothstep(t);
            b = ease_out_cubic(t);
        }
        assert!(ease_out_cubic(ONE / 4) > ONE / 2, "ease-out is front loaded");
    }

    #[test]
    fn alpha_conversion_clamps() {
        assert_eq!(to_alpha(-5), 0);
        assert_eq!(to_alpha(ONE), 255);
        assert_eq!(to_alpha(ONE * 3), 255);
        assert_eq!(to_alpha(ONE / 2), 128);
    }
}
