//! Shared appearance tokens for StoatGlass, the installer and native apps.

use stoat_gfx::FontFace;
use stoat_gfx::color::Color;
use stoat_gfx::fonts;

/// Surface and foreground colors for the current appearance. The compositor
/// sets its own mode and each application process receives it through Settings.
pub mod palette {
    use core::sync::atomic::{AtomicBool, Ordering};
    use stoat_gfx::color::Color;

    static LIGHT: AtomicBool = AtomicBool::new(false);

    pub fn set_light(light: bool) {
        LIGHT.store(light, Ordering::Relaxed);
    }

    pub fn is_light() -> bool {
        LIGHT.load(Ordering::Relaxed)
    }

    macro_rules! colors {
        ($($name:ident, $constant:ident: $dark:expr, $light:expr);+ $(;)?) => {$ (
            /// Dark-mode token for SDK callers that need a compile-time color.
            pub const $constant: Color = Color::hex($dark);

            pub fn $name() -> Color {
                if is_light() { Color::hex($light) } else { $constant }
            }
        )+};
    }

    colors! {
        surface, SURFACE: 0x232b27, 0xf1eee5;
        surface_sunken, SURFACE_SUNKEN: 0x18201c, 0xe5e3da;
        surface_raised, SURFACE_RAISED: 0x2d3731, 0xfbf8ee;
        surface_hover, SURFACE_HOVER: 0x35423a, 0xdce6db;
        surface_pressed, SURFACE_PRESSED: 0x435248, 0xc8d8cc;
        border, BORDER: 0x454f46, 0xb0bcb1;
        border_strong, BORDER_STRONG: 0x657269, 0x778b80;
        text, TEXT: 0xf4efe4, 0x1a2d25;
        text_dim, TEXT_DIM: 0xc2c9bb, 0x3f5148;
        text_faint, TEXT_FAINT: 0x9ea99f, 0x4c6057;
        danger, DANGER: 0xf38d80, 0x922e25;
        success, SUCCESS: 0xa7cca7, 0x326d48;
    }

    /// Terminal colours.
    pub const TERM_BG: Color = Color::hex(0x161d19);
    pub const TERM_TEXT: Color = Color::hex(0xdde6d8);
    pub const TERM_DIR: Color = Color::hex(0xabc8bd);
    pub const TERM_DIM: Color = Color::hex(0xb5c4b6);
    pub const TERM_ERROR: Color = Color::hex(0xf38d80);
    pub const TERM_OK: Color = Color::hex(0xa7cca7);
}

/// Accent colour presets offered by Stoat Settings.
pub const ACCENT_PRESETS: [(&str, u32); 7] = [
    ("Sage", 0xa7c3aa),
    ("Clay", 0xe4a685),
    ("Copper", 0xd99679),
    ("Oat", 0xd6bc86),
    ("Tide", 0x84bbb2),
    ("Mist", 0xa2bedc),
    ("Heather", 0xb9accd),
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
        let on_accent = if accent.luma() > 140 { Color::hex(0x19231d) } else { Color::WHITE };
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
}

/// Shared layout and material tokens, in framebuffer pixels.
pub mod metrics {
    pub const SPACE: i32 = 8;
    pub const CONTROL_RADIUS: i32 = 6;
    pub const PANEL_HEIGHT: i32 = 30;
    pub const ICON_APP: i32 = 32;
    pub const WINDOW_RADIUS: i32 = 10;
    /// Compositor opacity of window surfaces over their frosted backdrop.
    pub const ALPHA_WINDOW: u8 = 218;
    pub const ALPHA_TERMINAL: u8 = 225;
}
