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
        surface, SURFACE: 0x1d231f, 0xf4f0e5;
        surface_sunken, SURFACE_SUNKEN: 0x141914, 0xe7e2d6;
        surface_raised, SURFACE_RAISED: 0x262d27, 0xfcf9ef;
        surface_hover, SURFACE_HOVER: 0x303831, 0xe2e6dc;
        surface_pressed, SURFACE_PRESSED: 0x3b443c, 0xccd8cc;
        border, BORDER: 0x3c443d, 0xb1bab0;
        border_strong, BORDER_STRONG: 0x5c665d, 0x74847a;
        text, TEXT: 0xf1ebde, 0x1a221c;
        text_dim, TEXT_DIM: 0xbfc6b9, 0x46534a;
        text_faint, TEXT_FAINT: 0x8d988e, 0x5c6a60;
        danger, DANGER: 0xd97a6e, 0x922e25;
        success, SUCCESS: 0x94b894, 0x326d48;
        warning, WARNING: 0xd9ac52, 0x8a5c00;
        selection, SELECTION: 0x4f7f6d, 0x3f6f5d;
        selection_hi, SELECTION_HI: 0x6c9c88, 0x2a584a;
        knob, KNOB: 0xf0f2ea, 0xffffff;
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

    /// The close control is the one control that gains colour, and only under
    /// the pointer. Every other chrome colour follows [`super::palette`].
    pub const CONTROL_CLOSE_HOVER: Color = Color::hex(0xa9433a);
    pub const CONTROL_CLOSE_PRESSED: Color = Color::hex(0x8e3730);

    pub const BOOT_GROUND: Color = Color::hex(0x17241e);
    pub const BOOT_INK: Color = Color::hex(0xf3eee0);
    pub const PANIC_GROUND: Color = Color::hex(0x120A0C);
    pub const PANIC_ACCENT: Color = Color::hex(0xF5A524);
    pub const PANIC_INK: Color = Color::hex(0xE8E9EC);
    pub const PANIC_DIM: Color = Color::hex(0x9AA0AB);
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
pub struct Fonts;

impl Fonts {
    pub const CAPTION: &'static FontFace = &fonts::INTER_REGULAR_11;
    pub const SMALL: &'static FontFace = &fonts::INTER_REGULAR_12;
    pub const BODY: &'static FontFace = &fonts::INTER_REGULAR_13;
    pub const BODY_MEDIUM: &'static FontFace = &fonts::INTER_SEMIBOLD_13;
    pub const HEADING: &'static FontFace = &fonts::INTER_SEMIBOLD_20;
    pub const MONO_SMALL: &'static FontFace = &fonts::MONO_REGULAR_12;
    pub const MONO: &'static FontFace = &fonts::MONO_REGULAR_13;

    /// Page and dialog title.
    pub const TITLE: &'static FontFace = Self::HEADING;
    /// Section heading inside a page.
    pub const SECTION: &'static FontFace = &fonts::INTER_SEMIBOLD_16;
    /// Control label or a short emphasized line.
    pub const LABEL: &'static FontFace = Self::BODY_MEDIUM;
}

/// Shared layout and material tokens, in framebuffer pixels. Individual steps
/// are part of the SDK surface even when one binary does not use every one.
pub mod metrics {
    /// Four-pixel spacing scale. Use the smallest step that reads correctly;
    /// do not add a private value for one app.
    pub const SPACE_1: i32 = 4;
    pub const SPACE_2: i32 = 8;
    pub const SPACE_3: i32 = 12;
    pub const SPACE_4: i32 = 16;
    /// The common gutter, retained for existing callers.
    pub const SPACE: i32 = SPACE_2;

    /// Corner radii, from a chip to a floating overlay. The shell is a
    /// precision tool, not a set of pebbles: corners are eased, never rounded
    /// into pills.
    pub const RADIUS_XS: i32 = 2;
    pub const RADIUS_SM: i32 = 3;
    pub const RADIUS_MD: i32 = 4;
    pub const RADIUS_LG: i32 = 6;
    pub const RADIUS_XL: i32 = 8;
    pub const RADIUS_ICON: i32 = 3;
    pub const RADIUS_OVERLAY: i32 = 6;

    pub const CONTROL_RADIUS: i32 = RADIUS_SM;
    pub const WINDOW_RADIUS: i32 = RADIUS_MD;
    pub const PANEL_HEIGHT: i32 = 32;
    pub const ICON_APP: i32 = 30;
    pub const CONTROL_H: i32 = 32;
    pub const ROW_H: i32 = 28;
    pub const MENU_ROW_H: i32 = 28;
    pub const MENU_SEPARATOR_H: i32 = 9;
    pub const MENU_PAD: i32 = 4;

    /// Page and section padding for app surfaces.
    pub const PAGE_MARGIN: i32 = 28;
    pub const DIALOG_PAD: i32 = 16;
    pub const OVERLAY_PAD: i32 = 10;

    /// Compositor opacity of window surfaces over their frosted backdrop. The
    /// window reads as a solid tool; the material adds only a shallow depth.
    pub const ALPHA_WINDOW: u8 = 244;
    pub const ALPHA_TERMINAL: u8 = 248;
}

/// Elevation levels and the shadow reach an overlay must damage when it moves.
pub mod elevation {
    pub const RAISED: u32 = 96;

    /// How far outside a menu, launcher or tooltip its shadow reaches. This is
    /// also the area that must be repainted when the overlay moves.
    pub const OVERLAY_SHADOW: i32 = 28;
    /// Precomputed shadow blur for the launcher's cached `BoxShadow`.
    pub const OVERLAY_SHADOW_BLUR: i32 = 14;
}

/// The glass material each surface class uses. Applications and the shell ask
/// for a role such as `surfaces::MENU`, never for a raw `Material`.
pub mod surfaces {
    use crate::ui::glass::Material;

    pub const DOCK: Material = Material::Clear;
    pub const MENU: Material = Material::Smoked;
    pub const NOTIFICATION: Material = Material::Regular;
}
