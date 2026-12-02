//! Shell motion tokens.
//!
//! Window motion lives in [`crate::wm::motion`] because it is part of window
//! state. The desktop's overlays and the dock have their own, smaller vocabulary
//! collected here so the launcher, menus, tooltips, toasts and dock settle with
//! the same timing instead of each module growing private magic numbers.

use stoat_gfx::spring::SpringCfg;

/// Menus, the launcher and tooltips opening: quick, with a little give.
pub const OVERLAY_OPEN: SpringCfg = SpringCfg::new(240, 215);

/// Dock magnification following the pointer.
pub const DOCK_FOLLOW: SpringCfg = SpringCfg::new(150, 215);

/// A launching dock icon's bounce.
pub const DOCK_BOUNCE: SpringCfg = SpringCfg::new(380, 90);

/// Hover time before a tooltip appears.
pub const TOOLTIP_DELAY_MS: u64 = 600;

/// How far outside a menu or tooltip its shadow reaches, and therefore how much
/// has to be damaged when it moves.
pub const OVERLAY_SHADOW: i32 = 44;
