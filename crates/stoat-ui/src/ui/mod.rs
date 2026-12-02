//! Shared native Stoat Desktop drawing primitives. The shell and userspace
//! clients compile the same source, keeping typography, colours, radii and
//! motion consistent.
//!
//! [`theme`] and [`motion`] are the design system: change a colour, radius,
//! spacing step or duration there, not in an application. The window manager's
//! spring model is included as [`window_motion`] so its host tests run here too;
//! its timing tokens are re-exported from [`motion::window`].
#[path = "../../../../kernel/src/ui/cursor.rs"]
pub mod cursor;
#[path = "../../../../kernel/src/ui/glass.rs"]
pub mod glass;
#[path = "../../../../kernel/src/ui/icons.rs"]
pub mod icons;
#[path = "../../../../kernel/src/ui/menu.rs"]
pub mod menu;
#[path = "../../../../kernel/src/ui/motion.rs"]
pub mod motion;
#[path = "../../../../kernel/src/wm/occlusion.rs"]
pub mod occlusion;
#[path = "../../../../kernel/src/ui/theme.rs"]
pub mod theme;
#[path = "../../../../kernel/src/ui/wallpaper.rs"]
pub mod wallpaper;
#[path = "../../../../kernel/src/ui/widgets.rs"]
pub mod widgets;
// Window motion (springs, minimise and geometry transforms). The window manager
// is the only user; it is compiled here so its tests run on the host.
#[path = "../../../../kernel/src/wm/motion.rs"]
pub mod window_motion;
