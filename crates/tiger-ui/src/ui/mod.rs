//! Shared native Tiger Desktop drawing primitives. The shell and userspace
//! clients compile the same source, keeping typography and widgets consistent.
#[path = "../../../../kernel/src/ui/cursor.rs"]
pub mod cursor;
#[path = "../../../../kernel/src/ui/glass.rs"]
pub mod glass;
#[path = "../../../../kernel/src/ui/icons.rs"]
pub mod icons;
#[path = "../../../../kernel/src/ui/menu.rs"]
pub mod menu;
#[path = "../../../../kernel/src/ui/theme.rs"]
pub mod theme;
#[path = "../../../../kernel/src/ui/wallpaper.rs"]
pub mod wallpaper;
#[path = "../../../../kernel/src/ui/widgets.rs"]
pub mod widgets;
