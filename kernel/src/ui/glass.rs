//! TigerGlass materials: the compositor's frosted-glass surfaces.
//!
//! The desktop compositor calls [`begin`] before it repaints a damaged
//! rectangle, naming the part of the scene that is valid to read (the damaged
//! rectangle grown by [`margin`]). While that is in force, [`frost`] samples
//! the pixels already composited behind a surface, blurs and tints them
//! (`tiger_gfx::glass`), and the caller then draws its content on top. Outside
//! the compositor (a Ring 3 application drawing into its own window surface)
//! there is nothing behind the surface to frost, so [`frost`] falls back to a
//! plain translucent tint, which is all that can honestly be done there.
//!
//! Quality tiers trade cost for fidelity: **Full** blurs a 4-pixel grid,
//! **Balanced** an 8-pixel grid, **Lite** does no blur at all and only tints.
//! This is CPU rendering; no GPU is involved.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};

use tiger_gfx::canvas::Canvas;
use tiger_gfx::color::Color;
use tiger_gfx::geom::Rect;
use tiger_gfx::glass::{GlassParams, GlassScratch};

/// The kinds of glass surface, from most transparent to most solid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Material {
    /// Dock, floating panels, light popovers.
    Clear,
    /// Window chrome, sidebars, menus, notifications.
    Frosted,
    /// Text-heavy surfaces: terminal and editor content, dialogs.
    Dense,
    /// Launcher, active menus, modal dialogs.
    Elevated,
}

/// How much the compositor spends on glass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Full = 0,
    Balanced = 1,
    Lite = 2,
}

impl Tier {
    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "Full Glass",
            Self::Balanced => "Balanced Glass",
            Self::Lite => "Lite Glass",
        }
    }

    fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Full,
            1 => Self::Balanced,
            _ => Self::Lite,
        }
    }
}

/// Pixels of surrounding scene the compositor must keep valid around every
/// damaged rectangle so that frosting at the rectangle's edge is exact.
pub const MARGIN: i32 = 32;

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
    if tier == Tier::Lite {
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

/// Bytes of blur grid currently allocated.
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

/// Tint colour and base strength of each material (dark theme).
const fn tint(material: Material) -> (Color, u8, u8, u16) {
    // (colour with base alpha, adaptive gain, maximum alpha, saturation)
    match material {
        Material::Clear => (Color::rgba(16, 22, 34, 96), 90, 176, 300),
        Material::Frosted => (Color::rgba(18, 24, 36, 138), 110, 214, 285),
        Material::Dense => (Color::rgba(14, 19, 28, 205), 40, 238, 256),
        Material::Elevated => (Color::rgba(20, 27, 42, 176), 80, 232, 300),
    }
}

fn params(material: Material, tier: Tier) -> GlassParams {
    let (color, adapt, max_tint, saturation) = tint(material);
    let (shift, radius) = if tier == Tier::Full { (2, 2) } else { (3, 1) };
    GlassParams { shift, radius, passes: 2, tint: color, adapt, max_tint, saturation }
}

/// Paints the glass material `material` over `rect` (local coordinates of
/// `canvas`) with the given corner radius. Content drawn afterwards sits on it.
pub fn frost(canvas: &mut Canvas, rect: Rect, radius: i32, material: Material) {
    let tier = tier();
    if ENABLED.load(Ordering::Acquire) && tier != Tier::Lite {
        let read = Rect::new(
            READ_X.load(Ordering::Relaxed),
            READ_Y.load(Ordering::Relaxed),
            READ_W.load(Ordering::Relaxed),
            READ_H.load(Ordering::Relaxed),
        );
        if BUSY.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_ok() {
            // SAFETY: `BUSY` is held until the call below returns.
            let scratch = unsafe { &mut *SCRATCH.0.get() };
            canvas.frost(rect, radius, &params(material, tier), scratch, read);
            BUSY.store(false, Ordering::Release);
            return;
        }
    }
    // Lite, or outside the compositor: a translucent tint without blur.
    let (color, _, max_tint, _) = tint(material);
    let alpha = (color.a() as u32 + 70).min(max_tint as u32) as u8;
    canvas.fill_rounded_rect(rect, radius, color.with_alpha(alpha));
}

/// The luminous edge of a glass surface: a thin outer border that is brighter
/// along the top (where light falls) plus a one-pixel inner highlight.
pub fn rim(canvas: &mut Canvas, rect: Rect, radius: i32, strength: u8) {
    canvas.stroke_rounded_rect(rect, radius, 1, Color::WHITE.with_alpha(strength));
    let inner = rect.inset(1);
    canvas.hline(inner.x + radius, inner.y, (inner.w - 2 * radius).max(0), Color::WHITE.with_alpha(strength / 2 + 8));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_repaint_margin_covers_the_reach_of_every_tier_and_material() {
        for tier in [Tier::Full, Tier::Balanced] {
            for material in [Material::Clear, Material::Frosted, Material::Dense, Material::Elevated] {
                assert!(params(material, tier).reach() <= MARGIN, "{tier:?} {material:?}");
            }
        }
    }

    #[test]
    fn tiers_round_trip_and_lite_is_the_cheapest() {
        for tier in [Tier::Full, Tier::Balanced, Tier::Lite] {
            assert_eq!(Tier::from_u8(tier as u8), tier);
        }
        assert!(Tier::Lite as u8 > Tier::Balanced as u8 && Tier::Balanced as u8 > Tier::Full as u8);
    }
}
