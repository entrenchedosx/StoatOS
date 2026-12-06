//! User-configurable desktop settings and their persistent home-file form.

use alloc::string::String;

use stoat_util::kv::Config;

use crate::ui::theme::{ACCENT_PRESETS, Theme};
use crate::ui::wallpaper::WallpaperStyle;

/// Stored alongside the user's documents on the persistent `/home` mount.
pub const CONFIG_PATH: &str = "/home/stoat/stoat-desktop.conf";

/// Lowest and highest pointer speed, in sixteenths of a pixel per mouse count.
pub const POINTER_SPEED_RANGE: (i32, i32) = (8, 40);

/// Which glass quality tier the user asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassQuality {
    /// Chosen from the RAM the machine has.
    Auto,
    Full,
    Balanced,
    Lite,
    /// Reduced transparency: opaque, high-contrast surfaces.
    Opaque,
}

impl GlassQuality {
    pub const ALL: [Self; 5] = [Self::Auto, Self::Full, Self::Balanced, Self::Lite, Self::Opaque];

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Full => "Full",
            Self::Balanced => "Balanced",
            Self::Lite => "Lite",
            Self::Opaque => "Opaque",
        }
    }

    /// The word shown in Settings. [`name`](Self::name) stays the stored form, so
    /// settings saved by an older version still load.
    pub fn label(self) -> &'static str {
        match self {
            Self::Lite => "Low",
            Self::Opaque => "Off",
            other => other.name(),
        }
    }

    /// The tier the compositor uses. `usable_bytes` is the machine's usable RAM:
    /// Auto picks Full from 256 MiB up and Balanced below, so a 128 MiB machine
    /// keeps the blur at the cheaper grid instead of losing it.
    pub fn tier(self, usable_bytes: u64) -> crate::ui::glass::Tier {
        use crate::ui::glass::Tier;
        match self {
            Self::Full => Tier::Full,
            Self::Balanced => Tier::Balanced,
            Self::Lite => Tier::Lite,
            Self::Opaque => Tier::Reduced,
            Self::Auto if usable_bytes >= 256 * 1024 * 1024 => Tier::Full,
            Self::Auto => Tier::Balanced,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Index into [`ACCENT_PRESETS`].
    pub accent: usize,
    pub wallpaper: WallpaperStyle,
    pub light: bool,
    /// Pointer speed in sixteenths (16 = one pixel per mouse count).
    pub pointer_speed: i32,
    /// 24-hour clock instead of 12-hour.
    pub clock_24h: bool,
    pub show_desktop_icons: bool,
    /// Skip window animations.
    pub reduce_motion: bool,
    pub glass: GlassQuality,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            accent: 0,
            wallpaper: WallpaperStyle::Forest,
            light: false,
            pointer_speed: 16,
            clock_24h: true,
            show_desktop_icons: true,
            reduce_motion: false,
            glass: GlassQuality::Auto,
        }
    }
}

impl Settings {
    pub fn theme(&self) -> Theme {
        crate::ui::theme::palette::set_light(self.light);
        let mut accent = Theme::from_rgb(ACCENT_PRESETS[self.accent.min(ACCENT_PRESETS.len() - 1)].1).accent;
        if self.light {
            accent = accent.darken(112);
        }
        Theme::new(accent)
    }

    /// Parses stored settings; missing or invalid values fall back to defaults.
    pub fn from_config_text(text: &str) -> Self {
        let config = Config::parse(text);
        let defaults = Self::default();
        if config.get("appearance-version").is_some_and(|version| version != "1") {
            return defaults;
        }
        Self {
            accent: config.get_parsed::<usize>("accent").filter(|&i| i < ACCENT_PRESETS.len()).unwrap_or(defaults.accent),
            wallpaper: config.get("wallpaper").and_then(WallpaperStyle::from_name).unwrap_or(defaults.wallpaper),
            light: config.get_bool("light").unwrap_or(defaults.light),
            pointer_speed: config
                .get_parsed::<i32>("pointer_speed")
                .map(|v| v.clamp(POINTER_SPEED_RANGE.0, POINTER_SPEED_RANGE.1))
                .unwrap_or(defaults.pointer_speed),
            clock_24h: config.get_bool("clock_24h").unwrap_or(defaults.clock_24h),
            show_desktop_icons: config.get_bool("desktop_icons").unwrap_or(defaults.show_desktop_icons),
            reduce_motion: config.get_bool("reduce_motion").unwrap_or(defaults.reduce_motion),
            glass: config
                .get("glass")
                .and_then(|name| GlassQuality::ALL.into_iter().find(|q| q.name().eq_ignore_ascii_case(name)))
                .unwrap_or(defaults.glass),
        }
    }

    pub fn to_config_text(&self) -> String {
        let mut config = Config::new();
        config.set("appearance-version", 1);
        config.set("accent", self.accent);
        config.set("wallpaper", self.wallpaper.name());
        config.set("light", self.light);
        config.set("pointer_speed", self.pointer_speed);
        config.set("clock_24h", self.clock_24h);
        config.set("desktop_icons", self.show_desktop_icons);
        config.set("reduce_motion", self.reduce_motion);
        config.set("glass", self.glass.name());
        let mut text = String::from("# StoatOS desktop settings\n");
        text.push_str(&config.render());
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::glass::Tier;

    #[test]
    fn glass_and_motion_survive_a_round_trip() {
        let settings = Settings { glass: GlassQuality::Balanced, reduce_motion: true, ..Settings::default() };
        let parsed = Settings::from_config_text(&settings.to_config_text());
        assert_eq!(parsed, settings);
        assert!(settings.to_config_text().contains("Balanced"));
    }

    #[test]
    fn a_user_picture_is_persisted_through_the_same_wallpaper_setting() {
        let settings = Settings { wallpaper: WallpaperStyle::Picture, ..Settings::default() };
        let text = settings.to_config_text();
        assert!(text.contains("wallpaper = Picture"), "{text}");
        assert_eq!(Settings::from_config_text(&text), settings);
        let reverted = Settings { wallpaper: WallpaperStyle::Midnight, ..settings.clone() };
        assert_eq!(Settings::from_config_text(&reverted.to_config_text()), reverted);
    }

    #[test]
    fn old_config_files_and_nonsense_fall_back_to_defaults() {
        let old = Settings::from_config_text("accent=2\nclock_24h=false\n");
        assert_eq!(old.glass, GlassQuality::Auto);
        assert!(!old.reduce_motion);
        assert_eq!(old.accent, 2);
        assert_eq!(Settings::from_config_text("glass=sparkly\nreduce_motion=maybe\n").glass, GlassQuality::Auto);
    }

    #[test]
    fn auto_chooses_the_tier_from_the_ram() {
        let mib = 1024 * 1024;
        assert_eq!(GlassQuality::Auto.tier(128 * mib), Tier::Balanced);
        assert_eq!(GlassQuality::Auto.tier(512 * mib), Tier::Full);
        assert_eq!(GlassQuality::Lite.tier(4096 * mib), Tier::Lite);
        assert_eq!(GlassQuality::Opaque.tier(4096 * mib), Tier::Reduced);
        assert_eq!(GlassQuality::Full.tier(64 * mib), Tier::Full);
    }
}
