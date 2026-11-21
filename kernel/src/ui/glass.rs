//! TigerGlass materials: the compositor's liquid-glass surfaces.
//!
//! The desktop compositor calls [`begin`] before it repaints a damaged
//! rectangle, naming the part of the scene that is valid to read (the damaged
//! rectangle grown by [`MARGIN`]). While that is in force, [`frost`] draws a
//! glass surface over the pixels already composited behind it (see
//! `tiger_gfx::liquid`): blurred, tinted backdrop in the body and lensed sharp
//! backdrop in the rim. The caller then draws its content, and [`light`] adds
//! the specular rim and edge shading on top; [`shadow`] draws the elevation
//! shadow before any of it. Outside the compositor (a Ring 3 application
//! drawing into its own window surface) there is nothing behind the surface to
//! sample, so [`frost`] falls back to a plain translucent tint, which is all
//! that can honestly be done there; [`light`] and [`shadow`] work anywhere.
//!
//! Every surface picks one of a small set of [`Material`]s. A material is a
//! row of parameters (tint, how strongly the rim refracts, how it is lit, how
//! high it floats), not a code path, so the whole desktop moves together when
//! a value is tuned.
//!
//! Quality tiers trade cost for fidelity: **Full** blurs a 4-pixel grid and
//! splits the colour channels at the rim, **Balanced** blurs an 8-pixel grid,
//! **Lite** does no blur and still refracts the rim, **Reduced** draws opaque
//! high-contrast surfaces (reduced transparency). This is CPU rendering; no GPU
//! is involved.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};

use tiger_gfx::canvas::Canvas;
use tiger_gfx::color::Color;
use tiger_gfx::geom::Rect;
use tiger_gfx::glass::{GlassParams, GlassScratch};
use tiger_gfx::liquid::{Hotspot, Lens, Lighting, LiquidParams};

/// The kinds of glass surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Material {
    /// Floating glass that lets the backdrop through: the dock and its pills.
    Clear,
    /// Adaptive window glass: window chrome, sidebars, notifications.
    Standard,
    /// Control glass that sits above other glass: segmented controls, chips.
    Elevated,
    /// Menus, popovers and tooltips.
    Menu,
    /// Expanded glass: the launcher and dialogs.
    Thick,
    /// The glass of a window that is not in front.
    Inactive,
    /// Text-heavy surfaces: terminal and editor content, the top bar.
    Dense,
}

#[cfg(test)]
impl Material {
    pub const ALL: [Material; 7] = [Self::Clear, Self::Standard, Self::Elevated, Self::Menu, Self::Thick, Self::Inactive, Self::Dense];
}

/// A material, or a smooth mix of two (the glass of a window that is gaining
/// or losing focus). `t` is 0 for `from` and 255 for `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Blend {
    pub from: Material,
    pub to: Material,
    pub t: u8,
}

impl Blend {
    pub const fn between(from: Material, to: Material, t: u8) -> Self {
        Self { from, to, t }
    }
}

impl From<Material> for Blend {
    fn from(material: Material) -> Self {
        Self { from: material, to: material, t: 0 }
    }
}

/// How much the compositor spends on glass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Full = 0,
    Balanced = 1,
    Lite = 2,
    /// Reduced transparency: opaque surfaces, no backdrop sampling.
    Reduced = 3,
}

impl Tier {
    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "Full Glass",
            Self::Balanced => "Balanced Glass",
            Self::Lite => "Lite Glass",
            Self::Reduced => "Reduced transparency",
        }
    }

    fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Full,
            1 => Self::Balanced,
            2 => Self::Lite,
            _ => Self::Reduced,
        }
    }
}

/// Pixels of surrounding scene the compositor must keep valid around every
/// damaged rectangle so that glass at the rectangle's edge is exact.
pub const MARGIN: i32 = 32;

/// Surfaces larger than this many pixels use the coarse blur grid: they are
/// mostly covered by their own content, so the finer blur would be invisible
/// and cost a lot (a maximised window is over a million pixels).
const COARSE_AREA: i64 = 90_000;

/// Direction toward the light, Q8 unit vector (from the upper left).
pub const LIGHT_DIR: (i32, i32) = (-96, -237);

static ENABLED: AtomicBool = AtomicBool::new(false);
static TIER: AtomicU8 = AtomicU8::new(Tier::Full as u8);
static READ_X: AtomicI32 = AtomicI32::new(0);
static READ_Y: AtomicI32 = AtomicI32::new(0);
static READ_W: AtomicI32 = AtomicI32::new(0);
static READ_H: AtomicI32 = AtomicI32::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);

struct Shared(UnsafeCell<GlassScratch>);
// SAFETY: access is serialised by `BUSY` (taken with compare_exchange in `frost`).
unsafe impl Sync for Shared {}
static SCRATCH: Shared = Shared(UnsafeCell::new(GlassScratch::new()));

/// Starts glass painting for one damaged rectangle. `readable` is the part of
/// the canvas that has just been repainted and may be sampled.
pub fn begin(readable: Rect) {
    READ_X.store(readable.x, Ordering::Relaxed);
    READ_Y.store(readable.y, Ordering::Relaxed);
    READ_W.store(readable.w, Ordering::Relaxed);
    READ_H.store(readable.h, Ordering::Relaxed);
    ENABLED.store(true, Ordering::Release);
}

/// Ends glass painting; later [`frost`] calls fall back to a tint.
pub fn end() {
    ENABLED.store(false, Ordering::Release);
}

pub fn set_tier(tier: Tier) {
    TIER.store(tier as u8, Ordering::Relaxed);
    if matches!(tier, Tier::Lite | Tier::Reduced) {
        release_memory();
    }
}

pub fn tier() -> Tier {
    Tier::from_u8(TIER.load(Ordering::Relaxed))
}

/// Frees the blur grid (used when the quality tier drops to Lite).
pub fn release_memory() {
    if BUSY.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_ok() {
        // SAFETY: `BUSY` is held, so nothing else touches the scratch.
        unsafe { (*SCRATCH.0.get()).release() };
        BUSY.store(false, Ordering::Release);
    }
}

/// Bytes of blur grid and rim records currently allocated.
pub fn scratch_bytes() -> usize {
    if BUSY.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_ok() {
        // SAFETY: `BUSY` is held.
        let bytes = unsafe { (*SCRATCH.0.get()).bytes() };
        BUSY.store(false, Ordering::Release);
        bytes
    } else {
        0
    }
}

/// One row of the material table.
#[derive(Clone, Copy, Debug)]
struct Spec {
    /// Tint colour; its alpha is the base tint strength.
    tint: Color,
    /// Extra tint alpha per unit of backdrop luminance above 96, in 1/256.
    adapt: u8,
    /// The adaptive tint never exceeds this alpha.
    max_tint: u8,
    /// Backdrop saturation, 256 = unchanged.
    saturation: u16,
    /// Blur radius in grid cells per pass (1 is clear glass, 2 is frosted).
    blur: i32,
    /// Lens: rim width, inward reach, dispersion, tint kept on the rim.
    bezel: i32,
    depth: i32,
    dispersion: i32,
    clarity: u8,
    /// Brightness at the top and bottom of the surface.
    lift_top: i32,
    lift_bottom: i32,
    /// Lighting: bright arc, opposite glint, inner sheen, dark hairline.
    rim: u8,
    counter: u8,
    sheen: u8,
    dark: u8,
    rim_width: i32,
    sheen_width: i32,
    /// Elevation: ambient shadow blur, its peak opacity and vertical offset,
    /// and the peak opacity of the tight contact shadow.
    shadow_blur: i32,
    shadow_alpha: u8,
    shadow_dy: i32,
    contact_alpha: u8,
}

const fn spec(material: Material) -> Spec {
    match material {
        Material::Clear => Spec {
            tint: Color::rgba(14, 20, 34, 34),
            adapt: 36,
            max_tint: 118,
            saturation: 350,
            blur: 1,
            bezel: 16,
            depth: 8,
            dispersion: 40,
            clarity: 120,
            lift_top: 26,
            lift_bottom: 2,
            rim: 190,
            counter: 44,
            sheen: 58,
            dark: 150,
            rim_width: 3,
            sheen_width: 9,
            shadow_blur: 38,
            shadow_alpha: 96,
            shadow_dy: 12,
            contact_alpha: 70,
        },
        Material::Standard => Spec {
            tint: Color::rgba(18, 24, 36, 120),
            adapt: 96,
            max_tint: 200,
            saturation: 300,
            blur: 2,
            bezel: 14,
            depth: 7,
            dispersion: 28,
            clarity: 120,
            lift_top: 12,
            lift_bottom: -4,
            rim: 190,
            counter: 40,
            sheen: 56,
            dark: 140,
            rim_width: 3,
            sheen_width: 8,
            shadow_blur: 36,
            shadow_alpha: 120,
            shadow_dy: 12,
            contact_alpha: 90,
        },
        Material::Elevated => Spec {
            tint: Color::rgba(26, 32, 48, 120),
            adapt: 70,
            max_tint: 205,
            saturation: 310,
            blur: 1,
            bezel: 9,
            depth: 4,
            dispersion: 24,
            clarity: 150,
            lift_top: 18,
            lift_bottom: -2,
            rim: 200,
            counter: 50,
            sheen: 64,
            dark: 130,
            rim_width: 2,
            sheen_width: 6,
            shadow_blur: 20,
            shadow_alpha: 90,
            shadow_dy: 6,
            contact_alpha: 80,
        },
        Material::Menu => Spec {
            tint: Color::rgba(20, 26, 40, 150),
            adapt: 72,
            max_tint: 218,
            saturation: 310,
            blur: 2,
            bezel: 14,
            depth: 6,
            dispersion: 30,
            clarity: 140,
            lift_top: 14,
            lift_bottom: -4,
            rim: 185,
            counter: 46,
            sheen: 54,
            dark: 150,
            rim_width: 3,
            sheen_width: 8,
            shadow_blur: 40,
            shadow_alpha: 128,
            shadow_dy: 14,
            contact_alpha: 90,
        },
        Material::Thick => Spec {
            tint: Color::rgba(20, 27, 42, 160),
            adapt: 70,
            max_tint: 226,
            saturation: 310,
            blur: 2,
            bezel: 18,
            depth: 8,
            dispersion: 34,
            clarity: 130,
            lift_top: 18,
            lift_bottom: -8,
            rim: 205,
            counter: 52,
            sheen: 72,
            dark: 150,
            rim_width: 3,
            sheen_width: 12,
            shadow_blur: 56,
            shadow_alpha: 150,
            shadow_dy: 20,
            contact_alpha: 100,
        },
        Material::Inactive => Spec {
            tint: Color::rgba(22, 28, 40, 182),
            adapt: 60,
            max_tint: 216,
            saturation: 260,
            blur: 2,
            bezel: 10,
            depth: 4,
            dispersion: 0,
            clarity: 150,
            lift_top: 4,
            lift_bottom: -4,
            rim: 96,
            counter: 18,
            sheen: 28,
            dark: 96,
            rim_width: 2,
            sheen_width: 6,
            shadow_blur: 26,
            shadow_alpha: 80,
            shadow_dy: 8,
            contact_alpha: 60,
        },
        Material::Dense => Spec {
            tint: Color::rgba(14, 19, 28, 205),
            adapt: 40,
            max_tint: 238,
            saturation: 256,
            blur: 2,
            bezel: 12,
            depth: 5,
            dispersion: 14,
            clarity: 140,
            lift_top: 6,
            lift_bottom: -6,
            rim: 150,
            counter: 30,
            sheen: 30,
            dark: 130,
            rim_width: 2,
            sheen_width: 7,
            shadow_blur: 32,
            shadow_alpha: 118,
            shadow_dy: 10,
            contact_alpha: 90,
        },
    }
}

#[inline]
fn lerp_i(a: i32, b: i32, t: i32) -> i32 {
    a + (b - a) * t / 255
}

/// The row of the table for a blend: a linear mix of two materials.
fn spec_of(blend: Blend) -> Spec {
    let a = spec(blend.from);
    if blend.t == 0 || blend.from == blend.to {
        return a;
    }
    let b = spec(blend.to);
    let t = blend.t as i32;
    let m = |x: i32, y: i32| lerp_i(x, y, t);
    Spec {
        tint: a.tint.lerp(b.tint, blend.t),
        adapt: m(a.adapt as i32, b.adapt as i32) as u8,
        max_tint: m(a.max_tint as i32, b.max_tint as i32) as u8,
        saturation: m(a.saturation as i32, b.saturation as i32) as u16,
        blur: a.blur.max(b.blur),
        bezel: m(a.bezel, b.bezel),
        depth: m(a.depth, b.depth),
        dispersion: m(a.dispersion, b.dispersion),
        clarity: m(a.clarity as i32, b.clarity as i32) as u8,
        lift_top: m(a.lift_top, b.lift_top),
        lift_bottom: m(a.lift_bottom, b.lift_bottom),
        rim: m(a.rim as i32, b.rim as i32) as u8,
        counter: m(a.counter as i32, b.counter as i32) as u8,
        sheen: m(a.sheen as i32, b.sheen as i32) as u8,
        dark: m(a.dark as i32, b.dark as i32) as u8,
        rim_width: m(a.rim_width, b.rim_width),
        sheen_width: m(a.sheen_width, b.sheen_width),
        shadow_blur: m(a.shadow_blur, b.shadow_blur),
        shadow_alpha: m(a.shadow_alpha as i32, b.shadow_alpha as i32) as u8,
        shadow_dy: m(a.shadow_dy, b.shadow_dy),
        contact_alpha: m(a.contact_alpha as i32, b.contact_alpha as i32) as u8,
    }
}

fn params(blend: impl Into<Blend>, tier: Tier, area: i64) -> LiquidParams {
    let s = spec_of(blend.into());
    let (shift, radius) = match tier {
        Tier::Full if area <= COARSE_AREA => (2, s.blur),
        Tier::Full | Tier::Balanced => (3, 1),
        Tier::Lite | Tier::Reduced => (3, 0),
    };
    let glass = GlassParams { shift, radius, passes: 2, tint: s.tint, adapt: s.adapt, max_tint: s.max_tint, saturation: s.saturation };
    let dispersion = if tier == Tier::Full { s.dispersion } else { 0 };
    LiquidParams {
        glass,
        lens: Lens { bezel: s.bezel, depth: s.depth, dispersion, clarity: s.clarity },
        lift_top: s.lift_top,
        lift_bottom: s.lift_bottom,
        fade: 255,
        phase: (0, 0),
    }
}

/// An opaque stand-in for a material, used by the Reduced tier: the tint laid
/// over a solid dark base so text keeps its contrast with no backdrop at all.
fn opaque(blend: Blend) -> Color {
    Color::hex(0x1E222A).lerp(spec_of(blend).tint.with_alpha(255), 70)
}

/// Paints the glass material `material` over `rect` (local coordinates of
/// `canvas`) with the given corner radius. Content drawn afterwards sits on it.
pub fn frost(canvas: &mut Canvas, rect: Rect, radius: i32, material: impl Into<Blend>) {
    frost_faded(canvas, rect, radius, material, 255);
}

/// Renders the material of `rect` into `canvas`, sampling the backdrop from
/// `read` (both in canvas coordinates).
///
/// This is [`frost`] with the readable area named explicitly, for building a
/// window's glass body into an offscreen surface instead of the screen: the
/// caller copies the backdrop (the frame grown by [`MARGIN`]) into that surface
/// first, then renders with `rect` in its coordinates and `read` the whole
/// surface. The pixels produced are exactly the ones `frost` would write over
/// the same backdrop, which is what makes caching the body safe. Returns
/// `false` when the shared scratch is busy; the caller then draws directly.
pub fn render_body(canvas: &mut Canvas, rect: Rect, radius: i32, material: impl Into<Blend>, read: Rect, phase: (i32, i32)) -> bool {
    let blend = material.into();
    let tier = tier();
    if tier == Tier::Reduced {
        canvas.fill_rounded_rect(rect, radius, opaque(blend).with_alpha(255));
        return true;
    }
    if BUSY.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        return false;
    }
    // SAFETY: `BUSY` is held until the call below returns.
    let scratch = unsafe { &mut *SCRATCH.0.get() };
    let mut p = params(blend, tier, rect.area());
    p.fade = 255;
    // The cells must land where the screen's own grid puts them. `phase` is
    // the offset subtracted from buffer coordinates to reach screen space,
    // so an offscreen body passes the negation of its screen origin.
    p.phase = phase;
    canvas.liquid(rect, radius, &p, scratch, read);
    BUSY.store(false, Ordering::Release);
    true
}

/// Like [`frost`], but only `fade` / 255 of the way into the surface: a glass
/// surface that is appearing or disappearing blends into its backdrop.
pub fn frost_faded(canvas: &mut Canvas, rect: Rect, radius: i32, material: impl Into<Blend>, fade: u8) {
    let blend = material.into();
    if fade == 0 {
        return;
    }
    let tier = tier();
    if tier == Tier::Reduced {
        let color = opaque(blend);
        canvas.fill_rounded_rect(rect, radius, color.with_alpha(((255 * fade as u32) / 255) as u8));
        return;
    }
    if ENABLED.load(Ordering::Acquire) {
        let read = Rect::new(
            READ_X.load(Ordering::Relaxed),
            READ_Y.load(Ordering::Relaxed),
            READ_W.load(Ordering::Relaxed),
            READ_H.load(Ordering::Relaxed),
        );
        if BUSY.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_ok() {
            // SAFETY: `BUSY` is held until the call below returns.
            let scratch = unsafe { &mut *SCRATCH.0.get() };
            let mut p = params(blend, tier, rect.area());
            p.fade = fade;
            canvas.liquid(rect, radius, &p, scratch, read);
            BUSY.store(false, Ordering::Release);
            return;
        }
    }
    // Outside the compositor, or the scratch is busy: a translucent tint
    // without blur.
    let s = spec_of(blend);
    let alpha = (s.tint.a() as u32 + 70).min(s.max_tint as u32) * fade as u32 / 255;
    canvas.fill_rounded_rect(rect, radius, s.tint.with_alpha(alpha as u8));
}

/// How a lit surface reacts right now.
#[derive(Clone, Copy, Debug, Default)]
pub struct Touch {
    /// 0-255: extra rim light for hover (about 60) and press or activity.
    pub boost: u8,
    /// A point of light on the rim: the pointer over a control, a grab point.
    pub hot: Option<Hotspot>,
    /// Tilts the light against the motion of the surface (Q8, usually small).
    pub tilt: (i32, i32),
    /// 0-255: how much of the surface's own light to take away (a surface
    /// that is fading in or out is only partly lit).
    pub dim: u8,
}

/// The lighting of `material` with a reaction applied.
pub fn lighting(material: impl Into<Blend>, touch: Touch) -> Lighting {
    let s = spec_of(material.into());
    let boost = touch.boost as u32;
    let keep = 255 - touch.dim as u32;
    let rim = ((s.rim as u32 + boost / 2).min(255) * keep / 255) as u8;
    let sheen = ((s.sheen as u32 + boost / 3).min(255) * keep / 255) as u8;
    let (tx, ty) = touch.tilt;
    let dir = (LIGHT_DIR.0 + tx, LIGHT_DIR.1 + ty);
    // A tilt only ever moves the light a little; keep it a unit vector.
    let len = (tiger_gfx::color::isqrt((dir.0 * dir.0 + dir.1 * dir.1) as u64) as i32).max(1);
    let dir = (dir.0 * 256 / len, dir.1 * 256 / len);
    Lighting {
        dir: (dir.0.clamp(-256, 256), dir.1.clamp(-256, 256)),
        rim,
        counter: (s.counter as u32 * keep / 255) as u8,
        sheen,
        dark: (s.dark as u32 * keep / 255) as u8,
        rim_width: s.rim_width,
        sheen_width: s.sheen_width,
        hotspot: touch.hot,
    }
}

/// Adds the specular rim and edge shading of `material` to a surface that has
/// been drawn (content included). Works anywhere, compositor or not.
pub fn light(canvas: &mut Canvas, rect: Rect, radius: i32, material: impl Into<Blend>, touch: Touch) {
    let mut l = lighting(material, touch);
    if tier() == Tier::Reduced {
        // High contrast: a plain, even outline instead of soft highlights.
        l.rim = 120;
        l.counter = 90;
        l.sheen = 0;
        l.dark = 0;
        l.hotspot = None;
    }
    canvas.lighting(rect, radius, &l);
}

/// Draws the elevation shadow of a surface: a wide ambient shadow and a tight
/// contact shadow. `elevation` is 0-256 (256 is the material's own height; a
/// window being dragged goes above it, an inactive one sits below). Draw it
/// before the surface.
pub fn shadow(canvas: &mut Canvas, rect: Rect, radius: i32, material: impl Into<Blend>, elevation: u32) {
    if elevation == 0 || (tier() == Tier::Reduced && elevation < 64) {
        return;
    }
    let s = spec_of(material.into());
    let e = elevation as i32;
    let blur = (s.shadow_blur * (192 + e / 4) / 256).max(4);
    let dy = s.shadow_dy * e / 256;
    let ambient = (s.shadow_alpha as u32 * elevation.min(384) / 256).min(255) as u8;
    let contact = (s.contact_alpha as u32 * elevation.min(384) / 256).min(255) as u8;
    canvas.soft_shadow(rect, radius, blur, (0, dy), Color::BLACK.with_alpha(ambient));
    canvas.soft_shadow(rect, radius, (blur / 5).max(4), (0, (dy / 4).max(1)), Color::BLACK.with_alpha(contact));
}

/// The strengths of a surface's elevation shadow, for callers that draw it
/// from precomputed profiles (`tiger_gfx::shadow::BoxShadow`, which windows
/// keep because it is much cheaper than a per-pixel distance field): the peak
/// opacity of the ambient and of the contact shadow, and how far down the
/// ambient one is shifted.
pub fn shadow_levels(material: impl Into<Blend>, elevation: u32) -> (u8, u8, i32) {
    let s = spec_of(material.into());
    let e = elevation.min(384);
    let ambient = (s.shadow_alpha as u32 * e / 256).min(255) as u8;
    let contact = (s.contact_alpha as u32 * e / 256).min(255) as u8;
    (ambient, contact, s.shadow_dy * e as i32 / 256)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_repaint_margin_covers_the_reach_of_every_tier_and_material() {
        for tier in [Tier::Full, Tier::Balanced, Tier::Lite] {
            for material in Material::ALL {
                for area in [0, COARSE_AREA + 1] {
                    assert!(params(material, tier, area).reach() <= MARGIN, "{tier:?} {material:?} {area}");
                }
            }
        }
    }

    #[test]
    fn tiers_round_trip_and_reduced_is_the_most_conservative() {
        for tier in [Tier::Full, Tier::Balanced, Tier::Lite, Tier::Reduced] {
            assert_eq!(Tier::from_u8(tier as u8), tier);
        }
        assert!(Tier::Lite as u8 > Tier::Balanced as u8 && Tier::Balanced as u8 > Tier::Full as u8);
    }

    #[test]
    fn every_lens_keeps_the_mapping_monotonic() {
        // The refraction depth may not exceed half the bezel, or the sampled
        // position would fold back on itself.
        for material in Material::ALL {
            let s = spec(material);
            assert!(s.depth * 2 <= s.bezel, "{material:?}");
            assert!(s.sheen_width <= MARGIN && s.shadow_blur <= 64, "{material:?}");
        }
    }

    #[test]
    fn a_tilted_light_stays_a_unit_vector() {
        for tilt in [(0, 0), (30, -20), (-60, 40)] {
            let l = lighting(Material::Clear, Touch { tilt, ..Touch::default() });
            let len2 = l.dir.0 * l.dir.0 + l.dir.1 * l.dir.1;
            assert!((60_000..=71_000).contains(&len2), "{tilt:?} gives |dir|^2 = {len2}");
        }
    }

    #[test]
    fn the_light_comes_from_the_upper_left() {
        assert!(LIGHT_DIR.0 < 0 && LIGHT_DIR.1 < 0);
        let len2 = LIGHT_DIR.0 * LIGHT_DIR.0 + LIGHT_DIR.1 * LIGHT_DIR.1;
        assert!((65_000..=66_100).contains(&len2));
    }

    #[test]
    fn higher_elevation_means_a_stronger_shadow_that_sits_lower() {
        let (low_ambient, _, low_drop) = shadow_levels(Material::Standard, 128);
        let (high_ambient, high_contact, high_drop) = shadow_levels(Material::Standard, 384);
        assert!(high_ambient > low_ambient && high_drop > low_drop && high_contact > 0);
        assert_eq!(shadow_levels(Material::Standard, 0), (0, 0, 0));
    }
}
