//! User-configurable desktop settings and their on-disk (RAM-filesystem) form.

use alloc::string::String;

use tiger_util::kv::Config;

use crate::ui::theme::{ACCENT_PRESETS, Theme};
use crate::ui::wallpaper::WallpaperStyle;

/// Where settings are stored in the (volatile) root filesystem.
pub const CONFIG_PATH: &str = "/etc/tiger-desktop.conf";

/// Lowest and highest pointer speed, in sixteenths of a pixel per mouse count.
pub const POINTER_SPEED_RANGE: (i32, i32) = (8, 40);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Index into [`ACCENT_PRESETS`].
    pub accent: usize,
    pub wallpaper: WallpaperStyle,
    /// Pointer speed in sixteenths (16 = one pixel per mouse count).
    pub pointer_speed: i32,
    /// 24-hour clock instead of 12-hour.
    pub clock_24h: bool,
    pub show_desktop_icons: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { accent: 0, wallpaper: WallpaperStyle::Graphite, pointer_speed: 16, clock_24h: true, show_desktop_icons: true }
    }
}

impl Settings {
    pub fn theme(&self) -> Theme {
        Theme::from_rgb(ACCENT_PRESETS[self.accent.min(ACCENT_PRESETS.len() - 1)].1)
    }

    /// Parses stored settings; missing or invalid values fall back to defaults.
    pub fn from_config_text(text: &str) -> Self {
        let config = Config::parse(text);
        let defaults = Self::default();
        Self {
            accent: config.get_parsed::<usize>("accent").filter(|&i| i < ACCENT_PRESETS.len()).unwrap_or(defaults.accent),
            wallpaper: config
                .get("wallpaper")
                .and_then(|name| WallpaperStyle::ALL.into_iter().find(|w| w.name().eq_ignore_ascii_case(name)))
                .unwrap_or(defaults.wallpaper),
            pointer_speed: config
                .get_parsed::<i32>("pointer_speed")
                .map(|v| v.clamp(POINTER_SPEED_RANGE.0, POINTER_SPEED_RANGE.1))
                .unwrap_or(defaults.pointer_speed),
            clock_24h: config.get_bool("clock_24h").unwrap_or(defaults.clock_24h),
            show_desktop_icons: config.get_bool("desktop_icons").unwrap_or(defaults.show_desktop_icons),
        }
    }

    pub fn to_config_text(&self) -> String {
        let mut config = Config::new();
        config.set("accent", self.accent);
        config.set("wallpaper", self.wallpaper.name());
        config.set("pointer_speed", self.pointer_speed);
        config.set("clock_24h", self.clock_24h);
        config.set("desktop_icons", self.show_desktop_icons);
        let mut text = String::from("# Tiger Desktop settings (stored in the RAM filesystem; lost at shutdown)\n");
        text.push_str(&config.render());
        text
    }
}
