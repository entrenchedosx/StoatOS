//! Tiger Desktop visual identity: dark charcoal and graphite surfaces with a
//! restrained amber accent that the user can change in Tiger Settings.

use tiger_gfx::color::Color;
use tiger_gfx::fonts;
use tiger_gfx::FontFace;

/// Fixed (non-accent) colours.
pub mod palette {
    use tiger_gfx::color::Color;

    pub const BG_DEEP: Color = Color::hex(0x0B0C0F);
    pub const BG: Color = Color::hex(0x121418);
    pub const SURFACE: Color = Color::hex(0x1A1C21);
    pub const SURFACE_SUNKEN: Color = Color::hex(0x131519);
    pub const SURFACE_RAISED: Color = Color::hex(0x22252B);
    pub const SURFACE_HOVER: Color = Color::hex(0x2B2F37);
    pub const SURFACE_PRESSED: Color = Color::hex(0x353A45);
    pub const BORDER: Color = Color::hex(0x2F333B);
    pub const BORDER_STRONG: Color = Color::hex(0x424853);
    pub const TEXT: Color = Color::hex(0xE7E9ED);
    pub const TEXT_DIM: Color = Color::hex(0xA1A7B2);
    pub const TEXT_FAINT: Color = Color::hex(0x6D7481);
    pub const DANGER: Color = Color::hex(0xE5484D);
    pub const SUCCESS: Color = Color::hex(0x3FB950);

    /// Terminal colours.
    pub const TERM_BG: Color = Color::hex(0x0F1114);
    pub const TERM_TEXT: Color = Color::hex(0xD5D8DE);
    pub const TERM_DIR: Color = Color::hex(0x7CB7FF);
    pub const TERM_ERROR: Color = Color::hex(0xFF7B72);
    pub const TERM_OK: Color = Color::hex(0x7EE787);
}

/// Accent colour presets offered by Tiger Settings.
pub const ACCENT_PRESETS: [(&str, u32); 7] = [
    ("Amber", 0xF5A524),
    ("Tiger Orange", 0xFF7A1A),
    ("Ember", 0xE8590C),
    ("Gold", 0xE5C02E),
    ("Teal", 0x2EC4B6),
    ("Sky", 0x4DA3FF),
    ("Violet", 0x9B7BFF),
];

/// The current theme: fixed palette plus the user's accent.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub accent: Color,
    pub accent_hi: Color,
    pub accent_lo: Color,
    /// Text colour that is readable on top of the accent.
    pub on_accent: Color,
}

impl Theme {
    pub fn new(accent: Color) -> Self {
        let on_accent = if accent.luma() > 140 { Color::hex(0x1B1305) } else { Color::WHITE };
        Self { accent, accent_hi: accent.lighten(70), accent_lo: accent.darken(60), on_accent }
    }

    pub fn from_rgb(rgb: u32) -> Self {
        Self::new(Color::hex(rgb))
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::from_rgb(ACCENT_PRESETS[0].1)
    }
}

/// UI typefaces.
pub struct Fonts;

impl Fonts {
    pub const CAPTION: &'static FontFace = &fonts::INTER_REGULAR_11;
    pub const SMALL: &'static FontFace = &fonts::INTER_REGULAR_12;
    pub const BODY: &'static FontFace = &fonts::INTER_REGULAR_13;
    pub const BODY_MEDIUM: &'static FontFace = &fonts::INTER_SEMIBOLD_13;
    pub const LARGE: &'static FontFace = &fonts::INTER_REGULAR_16;
    pub const HEADING: &'static FontFace = &fonts::INTER_SEMIBOLD_20;
    pub const DISPLAY: &'static FontFace = &fonts::INTER_SEMIBOLD_40;
    pub const MONO_SMALL: &'static FontFace = &fonts::MONO_REGULAR_12;
    pub const MONO: &'static FontFace = &fonts::MONO_REGULAR_13;
    pub const MONO_BOLD: &'static FontFace = &fonts::MONO_BOLD_13;
}
