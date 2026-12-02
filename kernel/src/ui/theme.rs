//! The StoatOS design tokens, shared by the shell, the launcher and every native
//! application.
//!
//! This module is the single place to change a colour, radius, spacing step,
//! type role, glass material or elevation. `crates/stoat-ui/src/ui/mod.rs`
//! includes this same source for Ring 3 applications, so a kernel-hosted app and
//! its userspace executable cannot drift apart.
//!
//! Ownership:
//! - [`palette`]: semantic colour roles that follow light/dark mode.
//! - [`Theme`]: the user's accent and the colours derived from it.
//! - [`Fonts`]: type roles, not arbitrary sizes. Prefer `TITLE`, `BODY`, ... .
//! - [`metrics`]: the spacing scale, radii and shared control geometry.
//! - [`surfaces`]: which glass material a surface type uses.
//! - [`elevation`]: shadow strength levels and the overlay shadow reach.
//!
//! Motion is owned next door by [`crate::ui::motion`].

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
        warning, WARNING: 0xe3b341, 0x8a5c00;
        selection, SELECTION: 0x6aa9da, 0x3d7fae;
        selection_hi, SELECTION_HI: 0x8ccbfa, 0x1f5d86;
        knob, KNOB: 0xe4e7ec, 0xffffff;
    }

    /// Terminal colours.
    pub const TERM_BG: Color = Color::hex(0x161d19);
    pub const TERM_TEXT: Color = Color::hex(0xdde6d8);
    pub const TERM_DIR: Color = Color::hex(0xabc8bd);
    pub const TERM_DIM: Color = Color::hex(0xb5c4b6);
    pub const TERM_ERROR: Color = Color::hex(0xf38d80);
    pub const TERM_OK: Color = Color::hex(0xa7cca7);
}

/// Window controls and boot surfaces. These are shared chrome, not a private
/// palette: every window draws the same controls and every boot screen uses the
/// same ink and ground as the desktop.
pub mod chrome {
    use stoat_gfx::color::Color;

    pub const TITLEBAR_MAXIMIZED: Color = Color::hex(0x242A34);
    pub const CONTROL_CLOSE: Color = Color::hex(0xFF5F57);
    pub const CONTROL_MAXIMIZE: Color = Color::hex(0x2ACB42);
    pub const CONTROL_MINIMIZE: Color = Color::hex(0xFEBC2E);
    pub const CONTROL_INACTIVE: Color = Color::hex(0x7D8594);

    pub const BOOT_GROUND: Color = Color::hex(0x17241e);
    pub const BOOT_INK: Color = Color::hex(0xf3eee0);
    pub const PANIC_GROUND: Color = Color::hex(0x120A0C);
    pub const PANIC_ACCENT: Color = Color::hex(0xF5A524);
    pub const PANIC_INK: Color = Color::hex(0xE8E9EC);
    pub const PANIC_DIM: Color = Color::hex(0x9AA0AB);
}

/// Syntax roles shared by code-editing surfaces. These are semantic colours,
/// not a second app palette: a keyword reads the same in every editor.
#[allow(dead_code)] // Part of the shared SDK surface; only editors consume it.
pub mod syntax {
    use stoat_gfx::color::Color;

    pub const COMMENT: Color = Color::hex(0x7E8B9E);
    pub const STRING: Color = Color::hex(0x9BD17F);
    pub const NUMBER: Color = Color::hex(0xE0A458);
    pub const KEYWORD: Color = Color::hex(0x8CB4F0);
    pub const PREPROCESSOR: Color = Color::hex(0xC792EA);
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

/// The accent used before the user chooses one, and by surfaces that need a
/// compile-time accent colour.
pub const DEFAULT_ACCENT: Color = Color::hex(ACCENT_PRESETS[0].1);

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
        Self::new(DEFAULT_ACCENT)
    }
}

/// UI typefaces, named by role. Sizes are an implementation detail: use
/// `TITLE` for a window or page title, `BODY` for prose, `LABEL` for controls
/// and `CAPTION` for secondary metadata. A role may be unused in the kernel
/// binary and still be part of the shared SDK surface.
#[allow(dead_code)]
pub struct Fonts;

#[allow(dead_code)]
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

    /// Window, page and dialog title.
    pub const TITLE: &'static FontFace = Self::HEADING;
    /// Section heading inside a page.
    pub const SECTION: &'static FontFace = Self::HEADING;
    /// Control label or a short emphasized line.
    pub const LABEL: &'static FontFace = Self::BODY_MEDIUM;
    /// Strong body copy.
    pub const STRONG: &'static FontFace = Self::BODY_MEDIUM;
    /// Inline code and terminal text.
    pub const CODE: &'static FontFace = Self::MONO;
}

/// Shared layout and material tokens, in framebuffer pixels. Individual steps
/// are part of the SDK surface even when one binary does not use every one.
#[allow(dead_code)]
pub mod metrics {
    /// Four-pixel spacing scale. Use the smallest step that reads correctly;
    /// do not add a private value for one app.
    pub const SPACE_1: i32 = 4;
    pub const SPACE_2: i32 = 8;
    pub const SPACE_3: i32 = 12;
    pub const SPACE_4: i32 = 16;
    pub const SPACE_5: i32 = 24;
    pub const SPACE_6: i32 = 32;
    /// The common gutter, retained for existing callers.
    pub const SPACE: i32 = SPACE_2;

    /// Corner radii, from a chip to a floating overlay.
    pub const RADIUS_XS: i32 = 3;
    pub const RADIUS_SM: i32 = 6;
    pub const RADIUS_MD: i32 = 8;
    pub const RADIUS_LG: i32 = 10;
    pub const RADIUS_XL: i32 = 12;
    pub const RADIUS_ICON: i32 = 11;
    pub const RADIUS_OVERLAY: i32 = 14;
    pub const RADIUS_PILL: i32 = 22;

    pub const CONTROL_RADIUS: i32 = RADIUS_SM;
    pub const WINDOW_RADIUS: i32 = RADIUS_LG;
    pub const PANEL_HEIGHT: i32 = 30;
    pub const ICON_APP: i32 = 32;
    pub const CONTROL_H: i32 = 32;
    pub const ROW_H: i32 = 28;
    pub const MENU_ROW_H: i32 = 28;
    pub const MENU_SEPARATOR_H: i32 = 9;
    pub const MENU_PAD: i32 = 4;
    pub const MENU_MIN_W: i32 = 160;

    /// Page and section padding for app surfaces.
    pub const PAGE_MARGIN: i32 = 28;
    pub const DIALOG_PAD: i32 = 16;
    pub const OVERLAY_PAD: i32 = 10;

    /// Compositor opacity of window surfaces over their frosted backdrop.
    pub const ALPHA_WINDOW: u8 = 218;
    pub const ALPHA_TERMINAL: u8 = 225;
}

/// Elevation levels and the shadow reach an overlay must damage when it moves.
#[allow(dead_code)]
pub mod elevation {
    pub const FLAT: u32 = 0;
    pub const RAISED: u32 = 96;
    pub const WINDOW: u32 = 128;
    pub const FLOATING: u32 = 192;
    pub const OVERLAY: u32 = 256;
    pub const DRAGGED: u32 = 384;

    /// How far outside a menu, launcher or tooltip its shadow reaches. This is
    /// also the area that must be repainted when the overlay moves.
    pub const OVERLAY_SHADOW: i32 = 44;
    /// Precomputed shadow blur for the launcher's cached `BoxShadow`.
    pub const OVERLAY_SHADOW_BLUR: i32 = 24;
}

/// The glass material each surface class uses. Applications and the shell ask
/// for a role such as `surfaces::MENU`, never for a raw `Material`.
#[allow(dead_code)]
pub mod surfaces {
    use crate::ui::glass::Material;

    pub const WINDOW: Material = Material::Regular;
    pub const PANEL: Material = Material::Dense;
    pub const DOCK: Material = Material::Clear;
    pub const LAUNCHER: Material = Material::Frosted;
    pub const MENU: Material = Material::Smoked;
    pub const DIALOG: Material = Material::Smoked;
    pub const TOOLTIP: Material = Material::Regular;
    pub const NOTIFICATION: Material = Material::Regular;
}
