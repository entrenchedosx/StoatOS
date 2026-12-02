//! The StoatOS motion vocabulary.
//!
//! Every kind of transition in the system names a token here:
//! - overlay, launcher and menu opening ([`OVERLAY_OPEN`]);
//! - tooltip reveal, sharing the overlay curve after [`TOOLTIP_DELAY_MS`];
//! - dock magnification ([`DOCK_FOLLOW`]) and launch acknowledgement
//!   ([`DOCK_BOUNCE`]);
//! - window open, close, focus, drag lift, minimise and geometry in
//!   [`window`], re-exported by the window manager's own model;
//! - the reduced-motion contract through [`enter`] and [`retarget`].
//!
//! Timing values are springs, not durations: a spring takes the same path at
//! any frame rate and can be retargeted mid-flight without jumping. The frame
//! budgets below are the maximum a 60 Hz compositor may spend before the
//! geometry must be settled. `cargo xtask test` checks them, so a slower token
//! cannot land silently.
//!
//! ## Reduced motion contract
//!
//! When the user enables **Reduce animations** in Settings, every caller of
//! [`enter`]/[`retarget`] receives a spring already at its target. The desktop
//! also snaps its live overlay springs, the dock snaps its magnification and
//! bounce springs, and the window manager snaps every window and closing ghost.
//! Nothing may advance a frame merely to reach a resting state; a surface is
//! either at rest or at its destination. New motion code must route through
//! these helpers rather than constructing a `Spring::from_to` by hand.

use stoat_gfx::spring::{ONE, Spring, SpringCfg};

/// Menus, the launcher and tooltips opening: quick, with a little give.
pub const OVERLAY_OPEN: SpringCfg = SpringCfg::new(240, 215);

/// Dock magnification following the pointer.
pub const DOCK_FOLLOW: SpringCfg = SpringCfg::new(150, 215);

/// A launching dock icon's bounce.
pub const DOCK_BOUNCE: SpringCfg = SpringCfg::new(380, 90);

/// Hover time before a tooltip appears.
pub const TOOLTIP_DELAY_MS: u64 = 600;

/// Time a notification card takes to slide in or out. The toast policy uses an
/// eased duration because it is a lifecycle, not an interactive retarget, but
/// the value still lives with the rest of the motion vocabulary.
pub const TOAST_SLIDE_MS: u64 = 260;

/// How far outside a menu or tooltip its shadow reaches, and therefore how much
/// has to be damaged when it moves.
pub const OVERLAY_SHADOW: i32 = crate::ui::theme::elevation::OVERLAY_SHADOW;

/// Window motion tokens, used by [`crate::wm::motion::WindowAnim`].
pub mod window {
    use stoat_gfx::spring::{ONE, SpringCfg};

    /// Scale a window starts opening from.
    pub const OPEN_SCALE: i32 = ONE * 92 / 100;
    /// How far a window rises while opening, in pixels.
    pub const OPEN_RISE: i32 = 14;
    /// Scale a window closes down to.
    pub const CLOSE_SCALE: i32 = ONE * 95 / 100;
    /// How far a closing window sinks, in pixels.
    pub const CLOSE_RISE: i32 = 6;
    /// Fraction of the minimised window's size left at the dock.
    pub const MINIMIZED_SIZE: i32 = 40;

    /// Scale and rise of a window that is opening (slightly bouncy).
    pub const OPEN: SpringCfg = SpringCfg::new(320, 205);
    /// Visibility while opening.
    pub const APPEAR: SpringCfg = SpringCfg::new(200, 256);
    /// Everything about a window that is closing.
    pub const CLOSE: SpringCfg = SpringCfg::new(230, 256);
    /// Active/inactive emphasis.
    pub const FOCUS: SpringCfg = SpringCfg::new(180, 256);
    /// Lift of a dragged window: a little give on pick-up and on landing.
    pub const LIFT: SpringCfg = SpringCfg::new(240, 170);
    /// Collapsing into the dock and coming back.
    pub const MINIMIZE: SpringCfg = SpringCfg::new(420, 235);
    /// Maximise, snap and restore.
    pub const GEOMETRY: SpringCfg = SpringCfg::new(340, 235);
    /// Maximising: slightly quicker than a restore, so the screen settles first.
    pub const MAXIMIZE: SpringCfg = SpringCfg::new(300, 240);
    /// Restoring a maximised or snapped window.
    pub const RESTORE: SpringCfg = SpringCfg::new(340, 235);
}

/// The frame quantum the budget tests use (60 Hz), in milliseconds.
#[allow(dead_code)]
pub const BUDGET_FRAME_MS: u32 = 16;

/// Maximum frames an overlay may take to settle.
#[allow(dead_code)]
pub const OVERLAY_BUDGET_FRAMES: u32 = 40;
/// Maximum frames a tooltip may take to settle.
#[allow(dead_code)]
pub const TOOLTIP_BUDGET_FRAMES: u32 = 40;
/// Maximum frames dock magnification may take to settle.
#[allow(dead_code)]
pub const DOCK_BUDGET_FRAMES: u32 = 40;
/// Maximum frames a focus transition may take to settle.
#[allow(dead_code)]
pub const FOCUS_BUDGET_FRAMES: u32 = 24;
/// Maximum frames a window open may take to settle.
#[allow(dead_code)]
pub const WINDOW_OPEN_BUDGET_FRAMES: u32 = 60;
/// Maximum frames a window close may take to settle.
#[allow(dead_code)]
pub const WINDOW_CLOSE_BUDGET_FRAMES: u32 = 40;
/// Maximum frames a window minimise may take to settle.
#[allow(dead_code)]
pub const WINDOW_MINIMIZE_BUDGET_FRAMES: u32 = 48;
/// Maximum frames a window maximise may take to settle.
#[allow(dead_code)]
pub const WINDOW_MAXIMIZE_BUDGET_FRAMES: u32 = 48;
/// Maximum frames a window restore may take to settle.
#[allow(dead_code)]
pub const WINDOW_RESTORE_BUDGET_FRAMES: u32 = 48;

/// Starts an entering surface. With reduced motion it is already settled.
pub fn enter(reduced: bool) -> Spring {
    if reduced { Spring::at(ONE) } else { Spring::from_to(0, ONE) }
}

/// Retargets a spring, honouring reduced motion by snapping at once. The
/// position and velocity are kept when motion is allowed, so an interrupted
/// transition bends instead of jumping.
#[allow(dead_code)]
pub fn retarget(spring: &mut Spring, target: i32, reduced: bool) {
    spring.set_target(target);
    if reduced {
        spring.snap(target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle_frames(spring: &mut Spring, cfg: &SpringCfg, limit: u32) -> u32 {
        for frame in 1..=limit {
            if !spring.step(cfg, BUDGET_FRAME_MS) {
                return frame;
            }
        }
        limit + 1
    }

    #[test]
    fn every_motion_token_settles_inside_its_frame_budget() {
        let mut overlay = enter(false);
        assert!(settle_frames(&mut overlay, &OVERLAY_OPEN, OVERLAY_BUDGET_FRAMES) <= OVERLAY_BUDGET_FRAMES);
        let mut tooltip = enter(false);
        assert!(settle_frames(&mut tooltip, &OVERLAY_OPEN, TOOLTIP_BUDGET_FRAMES) <= TOOLTIP_BUDGET_FRAMES);
        let mut dock = Spring::from_to(ONE, ONE + ONE / 8);
        assert!(settle_frames(&mut dock, &DOCK_FOLLOW, DOCK_BUDGET_FRAMES) <= DOCK_BUDGET_FRAMES);
        let mut focus = Spring::from_to(0, ONE);
        assert!(settle_frames(&mut focus, &window::FOCUS, FOCUS_BUDGET_FRAMES) <= FOCUS_BUDGET_FRAMES);
        let mut open = Spring::from_to(ONE * 92 / 100, ONE);
        assert!(settle_frames(&mut open, &window::OPEN, WINDOW_OPEN_BUDGET_FRAMES) <= WINDOW_OPEN_BUDGET_FRAMES);
        let mut close = Spring::from_to(ONE, 0);
        assert!(settle_frames(&mut close, &window::CLOSE, WINDOW_CLOSE_BUDGET_FRAMES) <= WINDOW_CLOSE_BUDGET_FRAMES);
        let mut minimize = Spring::from_to(ONE, 0);
        assert!(settle_frames(&mut minimize, &window::MINIMIZE, WINDOW_MINIMIZE_BUDGET_FRAMES) <= WINDOW_MINIMIZE_BUDGET_FRAMES);
        let mut maximize = Spring::from_to(0, ONE);
        assert!(settle_frames(&mut maximize, &window::MAXIMIZE, WINDOW_MAXIMIZE_BUDGET_FRAMES) <= WINDOW_MAXIMIZE_BUDGET_FRAMES);
        let mut restore = Spring::from_to(0, ONE);
        assert!(settle_frames(&mut restore, &window::RESTORE, WINDOW_RESTORE_BUDGET_FRAMES) <= WINDOW_RESTORE_BUDGET_FRAMES);
        assert_eq!(overlay.value, ONE);
        assert_eq!(tooltip.value, ONE);
        assert_eq!(focus.value, ONE);
    }

    #[test]
    fn reduced_motion_snaps_instead_of_animating_a_frame() {
        let mut overlay = enter(true);
        assert!(overlay.at_rest() && overlay.value == ONE);
        retarget(&mut overlay, 0, true);
        assert!(overlay.at_rest() && overlay.value == 0);
        let mut moving = Spring::from_to(0, ONE);
        moving.step(&OVERLAY_OPEN, BUDGET_FRAME_MS);
        retarget(&mut moving, 0, true);
        assert!(moving.at_rest() && moving.value == 0, "a reduced toggle must settle a live transition");
    }

    #[test]
    fn an_overlay_open_close_open_cycle_stays_bounded() {
        let mut spring = enter(false);
        let mut total = settle_frames(&mut spring, &OVERLAY_OPEN, OVERLAY_BUDGET_FRAMES);
        assert!(total <= OVERLAY_BUDGET_FRAMES);
        retarget(&mut spring, 0, false);
        total += settle_frames(&mut spring, &OVERLAY_OPEN, OVERLAY_BUDGET_FRAMES);
        retarget(&mut spring, ONE, false);
        total += settle_frames(&mut spring, &OVERLAY_OPEN, OVERLAY_BUDGET_FRAMES);
        assert!(spring.at_rest() && spring.value == ONE);
        assert!(total <= 3 * OVERLAY_BUDGET_FRAMES, "cycle took {total} frames");
    }
}
