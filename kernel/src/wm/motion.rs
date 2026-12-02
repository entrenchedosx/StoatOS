//! Window motion: the springs that drive opening, closing, minimising,
//! restoring, maximising, focus changes and the lift of a dragged window.
//!
//! Every window owns a [`WindowAnim`]. The window manager only ever *retargets*
//! its springs ("this window should now be on screen", "this one should now be
//! collapsed into the dock"); [`WindowAnim::step`] advances them by the real
//! time since the last frame, so a slow frame covers more of the curve instead
//! of stretching it, and retargeting in the middle of a motion keeps position
//! and velocity, so interrupted animations (a window closed while still
//! opening, a minimise reversed half way, a drag started during an open) bend
//! instead of jumping.
//!
//! Timing tokens are springs, not durations, and they live with the rest of the
//! design system in [`crate::ui::motion::window`]. `SpringCfg::new(response,
//! damping)` settles in roughly 0.7 (critically damped) to 0.8 (slightly
//! bouncy) times the response: open 320 ms settles in about 250 ms, close 230 ms
//! in about 170 ms, focus 180 ms in about 130 ms, minimise 420 ms in about
//! 330 ms.
//!
//! With **reduce motion** on, nothing animates: every spring snaps to its
//! target, and the window appears, disappears and moves in one step. The
//! window manager calls [`WindowAnim::settle`] when the setting changes, so a
//! live transition also stops immediately.

use stoat_gfx::geom::Rect;
use stoat_gfx::spring::{ONE, Spring, SpringCfg, fx, lerp};

/// Spring constants, owned by the shared motion vocabulary.
pub use crate::ui::motion::window as cfg;

/// The animation state of one window.
#[derive(Clone, Debug)]
pub struct WindowAnim {
    /// Scale about the window centre (`ONE` at rest).
    pub scale: Spring,
    /// Vertical offset in pixels (0 at rest; positive is down).
    pub rise: Spring,
    /// Visibility from opening and closing (`ONE` when fully there).
    pub fade: Spring,
    /// Active emphasis: `ONE` when focused.
    pub focus: Spring,
    /// Lift while being dragged: `ONE` when carried.
    pub lift: Spring,
    /// `ONE` when the window is on screen at its frame, 0 when it has
    /// collapsed into the dock.
    pub morph: Spring,
    /// `ONE` when the window is at its frame, 0 when it is still at `from`
    /// (maximise, snap and restore move the frame in one step; this walks the
    /// picture there).
    pub geo: Spring,
    /// Which shared geometry token the current `geo` transition uses.
    geo_cfg: SpringCfg,
    /// Where the window was before the last geometry change.
    pub from: Rect,
    /// The dock button a minimising window collapses into, centre and size.
    pub dock: Rect,
    /// Smoothed pointer-driven velocity of a dragged window, pixels per
    /// second: tilts the light.
    pub velocity: (i32, i32),
    /// Uptime of the last step.
    last_ms: Option<u64>,
}

impl WindowAnim {
    /// A window at rest on screen.
    pub fn at_rest(frame: Rect) -> Self {
        Self {
            scale: Spring::at(ONE),
            rise: Spring::at(0),
            fade: Spring::at(ONE),
            focus: Spring::at(0),
            lift: Spring::at(0),
            morph: Spring::at(ONE),
            geo: Spring::at(ONE),
            geo_cfg: cfg::GEOMETRY,
            from: frame,
            dock: Rect::new(0, 0, 0, 0),
            velocity: (0, 0),
            last_ms: None,
        }
    }

    /// Starts the opening motion (or finishes it at once with reduced motion).
    pub fn open(&mut self, reduced: bool) {
        if reduced {
            self.scale.snap(ONE);
            self.rise.snap(0);
            self.fade.snap(ONE);
            self.geo.snap(ONE);
            self.morph.snap(ONE);
            return;
        }
        self.scale = Spring::from_to(cfg::OPEN_SCALE, ONE);
        self.rise = Spring::from_to(fx(cfg::OPEN_RISE), 0);
        self.fade = Spring::from_to(0, ONE);
    }

    /// Finishes every transition at its current target. Called when Reduce
    /// animations is switched on, so live windows and closing ghosts settle in
    /// the same frame instead of continuing to animate.
    pub fn settle(&mut self) {
        self.scale.snap(self.scale.target);
        self.rise.snap(self.rise.target);
        self.fade.snap(self.fade.target);
        self.focus.snap(self.focus.target);
        self.lift.snap(self.lift.target);
        self.morph.snap(self.morph.target);
        self.geo.snap(self.geo.target);
        self.velocity = (0, 0);
    }

    /// Starts the closing motion from wherever the window is now.
    pub fn close(&mut self, reduced: bool) {
        self.scale.set_target(cfg::CLOSE_SCALE);
        self.rise.set_target(fx(cfg::CLOSE_RISE));
        self.fade.set_target(0);
        if reduced {
            self.scale.snap(cfg::CLOSE_SCALE);
            self.rise.snap(fx(cfg::CLOSE_RISE));
            self.fade.snap(0);
        }
    }

    /// Collapses toward `dock` (minimise) or returns from it (restore).
    pub fn set_minimized(&mut self, minimized: bool, dock: Rect, reduced: bool) {
        if dock.w > 0 {
            self.dock = dock;
        }
        let target = if minimized { 0 } else { ONE };
        self.morph.set_target(target);
        if reduced {
            self.morph.snap(target);
        }
    }

    /// The frame changed in one step from `old`: animate the picture across
    /// with the shared geometry token for a maximise, restore or snap.
    pub fn move_from_with(&mut self, old: Rect, current_visual: Rect, reduced: bool, token: SpringCfg) {
        self.geo_cfg = token;
        if reduced {
            self.geo.snap(ONE);
            return;
        }
        self.from = if self.geo.at_rest() { old } else { current_visual };
        self.geo = Spring::from_to(0, ONE);
    }

    /// Sets the active emphasis.
    pub fn set_focused(&mut self, focused: bool, reduced: bool) {
        let target = if focused { ONE } else { 0 };
        self.focus.set_target(target);
        if reduced {
            self.focus.snap(target);
        }
    }

    /// Picks the window up (drag) or puts it down.
    pub fn set_carried(&mut self, carried: bool, reduced: bool) {
        let target = if carried { ONE } else { 0 };
        self.lift.set_target(target);
        if reduced {
            self.lift.snap(target);
        }
    }

    /// Advances every spring to `now_ms`. Returns whether anything is still
    /// moving, so the compositor knows to keep painting.
    pub fn step(&mut self, now_ms: u64) -> bool {
        let dt = match self.last_ms {
            Some(last) => now_ms.saturating_sub(last).min(250) as u32,
            None => 0,
        };
        self.last_ms = Some(now_ms);
        let mut moving = false;
        moving |= self.scale.step(&cfg::OPEN, dt);
        moving |= self.rise.step(&cfg::OPEN, dt);
        moving |= self.fade.step(&if self.fade.target == 0 { cfg::CLOSE } else { cfg::APPEAR }, dt);
        moving |= self.focus.step(&cfg::FOCUS, dt);
        moving |= self.lift.step(&cfg::LIFT, dt);
        moving |= self.morph.step(&cfg::MINIMIZE, dt);
        moving |= self.geo.step(&self.geo_cfg, dt);
        // The light tilt relaxes on its own when the window stops.
        if self.velocity != (0, 0) {
            self.velocity = (self.velocity.0 * 7 / 8, self.velocity.1 * 7 / 8);
            if self.velocity.0.abs() < 8 && self.velocity.1.abs() < 8 {
                self.velocity = (0, 0);
            }
            moving = true;
        }
        moving
    }

    /// True when no transform applies and the window paints on its plain path.
    pub fn is_identity(&self) -> bool {
        self.scale.value == ONE && self.rise.value == 0 && self.geo.value == ONE && self.morph.value == ONE && self.fade.value == ONE
    }

    /// True while a closing window still has something left to show.
    pub fn closed(&self) -> bool {
        self.fade.target == 0 && self.fade.value <= 0
    }

    /// Opacity of the whole window, 0..=ONE: its own fade, and the fade-out in
    /// the second half of a minimise (the window stays solid while it travels).
    pub fn opacity(&self) -> i32 {
        let travel = (self.morph.value * 2).clamp(0, ONE);
        ((self.fade.value.clamp(0, ONE) as i64 * travel as i64) >> 16) as i32
    }

    /// Where the window is drawn, given its logical `frame`.
    pub fn visual(&self, frame: Rect) -> Rect {
        let base = lerp_rect(self.from, frame, self.geo.value);
        let scaled = scale_about_center(base, self.scale.value);
        let risen = scaled.translate(0, self.rise.px());
        if self.morph.value >= ONE {
            return risen;
        }
        // Minimising: travel to a small rectangle at the dock button.
        let size = (self.dock.w.max(cfg::MINIMIZED_SIZE), self.dock.h.max(cfg::MINIMIZED_SIZE));
        let dock = Rect::new(self.dock.center().x - size.0 / 2, self.dock.center().y - size.1 / 2, size.0, size.1);
        lerp_rect(dock, risen, self.morph.value.clamp(0, ONE))
    }
}

/// Rectangle interpolation.
pub fn lerp_rect(a: Rect, b: Rect, t: i32) -> Rect {
    Rect::new(lerp(a.x, b.x, t), lerp(a.y, b.y, t), lerp(a.w, b.w, t).max(1), lerp(a.h, b.h, t).max(1))
}

/// `rect` scaled about its centre by `scale` (Q16.16).
pub fn scale_about_center(rect: Rect, scale: i32) -> Rect {
    if scale == ONE {
        return rect;
    }
    let w = ((rect.w as i64 * scale as i64) >> 16) as i32;
    let h = ((rect.h as i64 * scale as i64) >> 16) as i32;
    Rect::new(rect.x + (rect.w - w) / 2, rect.y + (rect.h - h) / 2, w.max(1), h.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(anim: &mut WindowAnim, from_ms: u64, to_ms: u64, frame_ms: u64) -> u64 {
        let mut t = from_ms;
        while t < to_ms {
            t += frame_ms;
            if !anim.step(t) {
                break;
            }
        }
        t
    }

    const FRAME: Rect = Rect::new(100, 100, 600, 400);

    #[test]
    fn opening_starts_small_and_transparent_and_ends_exactly_at_rest() {
        let mut a = WindowAnim::at_rest(FRAME);
        a.open(false);
        a.step(1000);
        assert!(!a.is_identity() && a.opacity() < ONE / 4);
        let first = a.visual(FRAME);
        assert!(first.w < FRAME.w && first.y > FRAME.y - 20);
        let end = run(&mut a, 1000, 3000, 16);
        assert!(a.is_identity(), "{a:?}");
        assert_eq!(a.visual(FRAME), FRAME);
        assert!(end - 1000 <= 700, "an open should settle in well under a second, took {} ms", end - 1000);
    }

    #[test]
    fn opening_takes_the_same_path_whatever_the_frame_rate() {
        let mut fast = WindowAnim::at_rest(FRAME);
        let mut slow = WindowAnim::at_rest(FRAME);
        fast.open(false);
        slow.open(false);
        fast.step(0);
        slow.step(0);
        for i in 1..=15 {
            fast.step(i * 10);
        }
        for i in 1..=3 {
            slow.step(i * 50);
        }
        let (a, b) = (fast.visual(FRAME), slow.visual(FRAME));
        assert!((a.w - b.w).abs() <= 3 && (a.y - b.y).abs() <= 3, "{a:?} vs {b:?}");
        assert!((fast.opacity() - slow.opacity()).abs() < ONE / 50);
    }

    #[test]
    fn reduced_motion_opens_instantly() {
        let mut a = WindowAnim::at_rest(FRAME);
        a.open(true);
        assert!(a.is_identity());
        a.set_minimized(true, Rect::new(300, 700, 44, 44), true);
        assert_eq!(a.morph.value, 0);
        a.close(true);
        assert!(a.closed());
    }

    #[test]
    fn settling_snaps_a_live_window_transition() {
        let mut a = WindowAnim::at_rest(FRAME);
        a.open(false);
        a.step(0);
        for t in 1..=5 {
            a.step(t * 16);
        }
        assert!(!a.is_identity());
        a.settle();
        assert!(a.is_identity(), "open settled: {a:?}");
        a.close(false);
        a.step(100);
        assert!(!a.closed());
        a.settle();
        assert!(a.closed(), "close settled: {a:?}");
        // A fresh window exercises the minimise pair independently of the
        // close transforms that intentionally leave scale and rise off rest.
        let mut b = WindowAnim::at_rest(FRAME);
        b.step(0);
        b.set_minimized(true, Rect::new(300, 700, 44, 44), false);
        b.step(80);
        b.settle();
        assert_eq!(b.morph.value, 0);
        b.set_minimized(false, Rect::new(0, 0, 0, 0), false);
        b.step(120);
        b.settle();
        assert_eq!(b.morph.value, ONE);
        assert_eq!(b.visual(FRAME), FRAME);
    }

    #[test]
    fn minimise_travels_to_the_dock_and_restore_reverses_it_without_a_jump() {
        let dock = Rect::new(500, 740, 44, 44);
        let mut a = WindowAnim::at_rest(FRAME);
        a.step(0);
        a.set_minimized(true, dock, false);
        let mut t = 0;
        for _ in 0..8 {
            t += 16;
            a.step(t);
        }
        let mid = a.visual(FRAME);
        assert!(mid.y > FRAME.y && mid.w < FRAME.w, "{mid:?}");
        // Reverse half way: the picture continues from where it is.
        let before = a.visual(FRAME);
        a.set_minimized(false, dock, false);
        assert_eq!(a.visual(FRAME), before, "retargeting must not move the picture");
        run(&mut a, t, t + 3000, 16);
        assert_eq!(a.visual(FRAME), FRAME);
        assert!(a.is_identity());
        // And a full minimise ends invisible at the dock.
        a.set_minimized(true, dock, false);
        run(&mut a, 0, 3000, 16);
        assert_eq!(a.morph.value, 0);
        assert_eq!(a.opacity(), 0);
        let end = a.visual(FRAME);
        assert!(end.w <= 44 && (end.center().x - dock.center().x).abs() <= 2);
    }

    #[test]
    fn closing_fades_out_and_reports_done_only_when_invisible() {
        let mut a = WindowAnim::at_rest(FRAME);
        a.step(0);
        a.close(false);
        assert!(!a.closed());
        a.step(60);
        assert!(a.opacity() < ONE && a.opacity() > 0, "{}", a.opacity());
        run(&mut a, 60, 2000, 16);
        assert!(a.closed());
    }

    #[test]
    fn closing_while_still_opening_continues_from_the_current_picture() {
        let mut a = WindowAnim::at_rest(FRAME);
        a.step(0);
        a.open(false);
        run(&mut a, 0, 50, 10);
        let at_interrupt = a.opacity();
        a.close(false);
        assert_eq!(a.opacity(), at_interrupt, "no jump when the close begins");
        run(&mut a, 50, 3000, 16);
        assert!(a.closed());
    }

    #[test]
    fn a_geometry_change_walks_the_picture_from_the_old_frame_to_the_new_one() {
        let new = Rect::new(0, 30, 1280, 700);
        let mut a = WindowAnim::at_rest(FRAME);
        a.step(0);
        a.move_from_with(FRAME, FRAME, false, cfg::GEOMETRY);
        assert_eq!(a.visual(new), FRAME, "starts where the window was");
        run(&mut a, 0, 3000, 16);
        assert_eq!(a.visual(new), new);
        // Interrupted: starts from the current picture, not the previous frame.
        let mut b = WindowAnim::at_rest(FRAME);
        b.step(0);
        b.move_from_with(FRAME, FRAME, false, cfg::GEOMETRY);
        run(&mut b, 0, 80, 16);
        let current = b.visual(new);
        b.move_from_with(new, current, false, cfg::GEOMETRY);
        assert_eq!(b.visual(FRAME), current);
    }

    #[test]
    fn the_light_tilt_decays_to_nothing_and_a_stalled_frame_is_bounded() {
        let mut a = WindowAnim::at_rest(FRAME);
        a.velocity = (900, -400);
        a.step(0);
        run(&mut a, 0, 5000, 16);
        assert_eq!(a.velocity, (0, 0));
        let mut b = WindowAnim::at_rest(FRAME);
        b.open(false);
        b.step(0);
        b.step(10_000_000);
        assert!(b.opacity() <= ONE);
    }

    fn settle_in_frames(a: &mut WindowAnim, limit: u32) -> u32 {
        let mut now = 0;
        for frame in 1..=limit {
            now += 16;
            if !a.step(now) {
                return frame;
            }
        }
        limit + 1
    }

    #[test]
    fn every_window_lifecycle_transition_settles_inside_its_budget() {
        use crate::ui::motion::{
            WINDOW_CLOSE_BUDGET_FRAMES, WINDOW_MAXIMIZE_BUDGET_FRAMES, WINDOW_MINIMIZE_BUDGET_FRAMES, WINDOW_OPEN_BUDGET_FRAMES,
            WINDOW_RESTORE_BUDGET_FRAMES,
        };

        let mut open = WindowAnim::at_rest(FRAME);
        open.open(false);
        assert!(settle_in_frames(&mut open, WINDOW_OPEN_BUDGET_FRAMES) <= WINDOW_OPEN_BUDGET_FRAMES);

        let mut close = WindowAnim::at_rest(FRAME);
        close.step(0);
        close.close(false);
        assert!(settle_in_frames(&mut close, WINDOW_CLOSE_BUDGET_FRAMES) <= WINDOW_CLOSE_BUDGET_FRAMES);

        let dock = Rect::new(500, 740, 44, 44);
        let mut minimize = WindowAnim::at_rest(FRAME);
        minimize.step(0);
        minimize.set_minimized(true, dock, false);
        assert!(settle_in_frames(&mut minimize, WINDOW_MINIMIZE_BUDGET_FRAMES) <= WINDOW_MINIMIZE_BUDGET_FRAMES);
        minimize.set_minimized(false, dock, false);
        assert!(settle_in_frames(&mut minimize, WINDOW_RESTORE_BUDGET_FRAMES) <= WINDOW_RESTORE_BUDGET_FRAMES);

        let mut maximize = WindowAnim::at_rest(FRAME);
        maximize.step(0);
        maximize.move_from_with(FRAME, FRAME, false, cfg::MAXIMIZE);
        assert!(settle_in_frames(&mut maximize, WINDOW_MAXIMIZE_BUDGET_FRAMES) <= WINDOW_MAXIMIZE_BUDGET_FRAMES);
        maximize.move_from_with(Rect::new(0, 30, 1280, 700), FRAME, false, cfg::RESTORE);
        assert!(settle_in_frames(&mut maximize, WINDOW_RESTORE_BUDGET_FRAMES) <= WINDOW_RESTORE_BUDGET_FRAMES);
    }

    #[test]
    fn reduced_motion_settles_every_lifecycle_transition_without_a_frame() {
        let mut a = WindowAnim::at_rest(FRAME);
        a.open(true);
        assert!(a.is_identity());
        a.set_focused(true, true);
        assert_eq!(a.focus.value, ONE);
        a.set_focused(false, true);
        assert_eq!(a.focus.value, 0);
        a.set_carried(true, true);
        assert_eq!(a.lift.value, ONE);
        a.set_carried(false, true);
        assert_eq!(a.lift.value, 0);
        let dock = Rect::new(500, 740, 44, 44);
        a.set_minimized(true, dock, true);
        assert_eq!(a.morph.value, 0);
        a.set_minimized(false, dock, true);
        assert_eq!(a.morph.value, ONE);
        a.move_from_with(FRAME, FRAME, true, cfg::MAXIMIZE);
        assert_eq!(a.geo.value, ONE);
        a.move_from_with(Rect::new(0, 30, 1280, 700), FRAME, true, cfg::RESTORE);
        assert_eq!(a.geo.value, ONE);
        a.close(true);
        assert!(a.closed());
        assert!(!a.step(0), "a reduced lifecycle must not need another frame");
    }
}
