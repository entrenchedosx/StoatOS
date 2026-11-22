//! Liquid glass: backdrop lensing, geometry-aware lighting and soft shadows on
//! rounded shapes, in integer arithmetic.
//!
//! A glass surface is drawn in three steps that the caller sequences around
//! its own content:
//!
//! 1. [`Canvas::liquid`] replaces the surface with the backdrop that is really
//!    behind it. The body is the blurred, tinted backdrop of [`crate::glass`];
//!    the *bezel* (the rim, a few pixels to a dozen wide) is the backdrop seen
//!    through a convex lens: every pixel there samples the **sharp** backdrop
//!    at a point displaced along the shape's outward normal, by an amount that
//!    is largest at the very edge and falls to nothing where the bezel ends. The
//!    content just outside the glass therefore appears to bend and compress
//!    into the rim, as it does at the edge of a drop of water, and the three
//!    colour channels are displaced by slightly
//!    different amounts (dispersion) so a high-contrast edge picks up a faint
//!    colour fringe. Silhouette anti-aliasing comes from the same signed
//!    distance field, so straight edges, corners and pill ends are all smooth.
//! 2. The caller draws its content on the glass.
//! 3. [`Canvas::lighting`] adds the specular rim and the edge shading on top:
//!    a bright arc where the surface normal faces the light, a weaker glint on
//!    the opposite side, a faint sheen just inside the lit edges and a dark
//!    hairline on the shaded side. All of it is computed from the same signed
//!    distance field and the surface normal, so it follows curvature instead of
//!    being a uniform stroke, and it is scaled by what is underneath (less white
//!    over a bright backdrop, a stronger dark line there).
//!
//! The lens reads the untouched backdrop: the per-pixel results of step 1 are
//! kept in scratch memory and written only after the body has been drawn, so a
//! surface never refracts its own pixels. Every pixel's result depends only on
//! its position, the shape and the backdrop, never on which rectangle was being
//! repainted, which keeps partial repaints seamless.
//!
//! This is CPU rendering. There is no GPU path.

use crate::canvas::{Canvas, Surface};
use crate::color::{Color, blend_over, div255, isqrt};
use crate::geom::Rect;
use crate::glass::{GlassParams, GlassScratch, Grid, build_grid, channels, lerp_packed, pack, treat};

/// How the rim of a surface bends what is behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lens {
    /// Width of the refracting rim in pixels. Zero turns refraction off (the
    /// edge is still anti-aliased).
    pub bezel: i32,
    /// How many pixels beyond the edge the content at the very edge is taken
    /// from. The sampled position always moves faster than the pixel does, so
    /// the rim compresses the surroundings and the mapping never folds.
    pub depth: i32,
    /// Chromatic dispersion, 0-64: how much further apart the red and blue
    /// samples are, in 1/256 of the displacement.
    pub dispersion: i32,
    /// How much of the surface tint the refracted rim keeps, 0-255. The rim is
    /// clearer than the body.
    pub clarity: u8,
}

impl Lens {
    pub const OFF: Lens = Lens { bezel: 0, depth: 0, dispersion: 0, clarity: 255 };
}

/// Everything [`Canvas::liquid`] needs to draw one surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiquidParams {
    pub glass: GlassParams,
    pub lens: Lens,
    /// Brightness added to the top of the surface and to its bottom (signed,
    /// in 0-255 steps), interpolated linearly between them: thick glass is
    /// lighter where light enters and darker where it leaves.
    pub lift_top: i32,
    pub lift_bottom: i32,
    /// Strength (0-255) of the dark contour just inside the refracting rim.
    /// This is the thickness of the glass seen edge-on, not a border stroke:
    /// it rises just inside the bright rim and fades into the body.
    pub inner_shade: u8,
    /// Width of that contour in pixels, measured inward from the outline.
    pub inner_width: i32,
    /// 255 draws the surface fully; less blends it into the backdrop, which is
    /// how a surface fades in without a flash.
    pub fade: u8,
    /// Offset subtracted from buffer coordinates to reach screen space, which
    /// is what the blur grid is phased on. Zero when drawing straight to the
    /// screen; an offscreen glass body passes the negation of its screen origin,
    /// so its cells line up with the ones the screen would have used and its
    /// pixels are identical.
    pub phase: (i32, i32),
}

impl LiquidParams {
    /// Pixels beyond the surface that the result depends on. A caller that
    /// repaints damaged rectangles must keep this much of the scene valid.
    pub const fn reach(&self) -> i32 {
        let blur = self.glass.reach();
        let lens = self.lens.bezel + self.lens.depth + 2;
        let inner = self.inner_width + 2;
        let mut reach = if blur > lens { blur } else { lens };
        if inner > reach {
            reach = inner;
        }
        reach
    }
}

/// A point of light on the rim: the pointer, or a grab point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotspot {
    pub x: i32,
    pub y: i32,
    pub radius: i32,
    pub strength: u8,
}

/// The light that [`Canvas::lighting`] reflects off the rim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lighting {
    /// Unit vector pointing *toward* the light, Q8 (`(-96, -237)` is light from
    /// the upper left).
    pub dir: (i32, i32),
    /// Strength of the bright arc where the surface faces the light.
    pub rim: u8,
    /// Strength of the weaker glint on the opposite edge.
    pub counter: u8,
    /// Strength of the faint sheen just inside the lit edges.
    pub sheen: u8,
    /// Strength of the narrow, nearly neutral rim seen at every edge. This is
    /// the Fresnel term: it follows the viewing angle (the distance field)
    /// rather than only the light direction, so a curved corner keeps a thin
    /// bright contour even where its normal does not face the light.
    pub fresnel: u8,
    /// Strength of the dark hairline on the shaded side.
    pub dark: u8,
    /// Width of the bright arc in pixels.
    pub rim_width: i32,
    /// Width of the sheen in pixels.
    pub sheen_width: i32,
    pub hotspot: Option<Hotspot>,
}

impl Lighting {
    /// Light from the upper left, no highlights at all.
    pub const NONE: Lighting =
        Lighting { dir: (-96, -237), rim: 0, counter: 0, sheen: 0, fresnel: 0, dark: 0, rim_width: 3, sheen_width: 8, hotspot: None };

    /// Pixels the lighting reaches inward from the edge.
    pub const fn reach(&self) -> i32 {
        let hot = if self.hotspot.is_some() { self.sheen_width } else { 0 };
        let a = if self.rim_width > self.sheen_width { self.rim_width } else { self.sheen_width };
        let a = if a > hot { a } else { hot };
        a + 1
    }
}

/* ---- stage profiling ----------------------------------------------------
 * Glass is the largest single term in a composed frame, so the three passes
 * of one surface are counted separately: preparing the blur grid, computing
 * the lensed edge records, and writing the surface. The stamps are two RDTSC
 * reads per call and are always compiled in; readers divide by the call count.
 */
static STAGE_CALLS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static STAGE_GRID: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static STAGE_LENS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static STAGE_WRITE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static STAGE_PIXELS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

#[inline]
fn stage_stamp() -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: RDTSC is an unprivileged read of the time-stamp counter.
        unsafe { core::arch::x86_64::_rdtsc() }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        0
    }
}

fn stage_note(call: u64, grid_start: u64, grid_end: u64, phase1_end: u64) {
    use core::sync::atomic::Ordering::Relaxed;
    let end = stage_stamp();
    STAGE_CALLS.fetch_add(1, Relaxed);
    STAGE_GRID.fetch_add(grid_end.saturating_sub(grid_start), Relaxed);
    STAGE_LENS.fetch_add(phase1_end.saturating_sub(grid_end), Relaxed);
    STAGE_WRITE.fetch_add(end.saturating_sub(phase1_end), Relaxed);
    STAGE_PIXELS.fetch_add(end.saturating_sub(call), Relaxed);
}

/// Cycles spent in `liquid` since boot, as (calls, grid, lens, write, total).
pub fn liquid_stages() -> (u64, u64, u64, u64, u64) {
    use core::sync::atomic::Ordering::Relaxed;
    (STAGE_CALLS.load(Relaxed), STAGE_GRID.load(Relaxed), STAGE_LENS.load(Relaxed), STAGE_WRITE.load(Relaxed), STAGE_PIXELS.load(Relaxed))
}

/// Starts a fresh stage window; readers report the calls since the last reset.
pub fn reset_stages() {
    use core::sync::atomic::Ordering::Relaxed;
    for slot in [&STAGE_CALLS, &STAGE_GRID, &STAGE_LENS, &STAGE_WRITE, &STAGE_PIXELS] {
        slot.store(0, Relaxed);
    }
}

/// Signed distance to a rounded rectangle, in 1/16 pixel.
#[derive(Clone, Copy)]
struct Sdf {
    cx: i32,
    cy: i32,
    ex: i32,
    ey: i32,
    r: i32,
}

impl Sdf {
    fn new(shape: Rect, radius: i32) -> Self {
        let r = radius.clamp(0, shape.w.min(shape.h) / 2) * 16;
        Self { cx: shape.x * 16 + shape.w * 8, cy: shape.y * 16 + shape.h * 8, ex: shape.w * 8 - r, ey: shape.h * 8 - r, r }
    }

    /// Depth of the centre of pixel `(x, y)` inside the shape (negative when
    /// outside), in 1/16 px, and the outward unit normal there in Q8.
    #[inline]
    fn at(&self, x: i32, y: i32) -> (i32, i32, i32) {
        let px = x * 16 + 8 - self.cx;
        let py = y * 16 + 8 - self.cy;
        let (qx, qy) = (px.abs() - self.ex, py.abs() - self.ey);
        let (sx, sy) = (if px < 0 { -1 } else { 1 }, if py < 0 { -1 } else { 1 });
        if qx > 0 && qy > 0 {
            let d = (isqrt((qx as i64 * qx as i64 + qy as i64 * qy as i64) as u64) as i32).max(1);
            (self.r - d, sx * (qx * 256 / d), sy * (qy * 256 / d))
        } else if qx >= qy {
            (self.r - qx, sx * 256, 0)
        } else {
            (self.r - qy, 0, sy * 256)
        }
    }

    /// Depth only (no normal), for shadows.
    #[inline]
    fn depth(&self, x: i32, y: i32) -> i32 {
        let px = x * 16 + 8 - self.cx;
        let py = y * 16 + 8 - self.cy;
        let (qx, qy) = (px.abs() - self.ex, py.abs() - self.ey);
        if qx > 0 && qy > 0 { self.r - isqrt((qx as i64 * qx as i64 + qy as i64 * qy as i64) as u64) as i32 } else { self.r - qx.max(qy) }
    }
}

/// `a * b / 256` for 8-bit fixed-point factors.
#[inline]
fn m8(a: u32, b: u32) -> u32 {
    (a * b) >> 8
}

/// Silhouette coverage (0-255) of a pixel whose centre is `depth16` inside.
#[inline]
fn coverage(depth16: i32) -> u32 {
    ((depth16 + 8).clamp(0, 16) * 255 / 16) as u32
}

/// `((width - d) / width)^2` in 0..=256, with the outermost pixel counting as
/// distance zero.
#[inline]
fn falloff(depth16: i32, width16: i32) -> u32 {
    let d = (depth16 - 8).max(0);
    if d >= width16 || width16 <= 0 {
        return 0;
    }
    let t = (width16 - d) as u64;
    (t * t * 256 / (width16 as u64 * width16 as u64)) as u32
}

/// The three column ranges of row `y` of `dest`: a left zone and a right zone
/// that need per-pixel shape evaluation, and the plain interior between them.
/// Everything within `reach` pixels of the shape's outline is in a zone.
struct Zones {
    left: (i32, i32),
    inner: (i32, i32),
    right: (i32, i32),
}

fn zones(shape: Rect, r: i32, reach: i32, dest: Rect, y: i32) -> Zones {
    let from_top = y - shape.y;
    let from_bottom = shape.bottom() - 1 - y;
    let none = (0, 0);
    if from_top < reach || from_bottom < reach {
        return Zones { left: (dest.x, dest.right()), inner: none, right: none };
    }
    let width = if from_top < r || from_bottom < r { r + reach } else { reach };
    let left_end = (shape.x + width).min(shape.right());
    let right_start = (shape.right() - width).max(left_end);
    let norm = |(a, b): (i32, i32)| if b > a { (a, b) } else { none };
    Zones {
        left: norm((dest.x, dest.right().min(left_end))),
        inner: norm((dest.x.max(left_end), dest.right().min(right_start))),
        right: norm((dest.x.max(right_start), dest.right())),
    }
}

/// `a * 256 / d`, exactly, without the division.
///
/// The rim of a surface runs this every pixel (the bezel profile, the edge
/// fade of a window), and an integer division there costs more than the rest of
/// the pixel's arithmetic put together. `m` is `2^40 / d` truncated, so the
/// product is at most `d * 256 * 2^40 / d = 2^48` and cannot overflow; the
/// multiplier's truncation error is below `d * 256 / 2^40`, which for every
/// divisor a surface can have (at most 18 bezel pixels, 288 in 1/16 px) is
/// smaller than the smallest gap between two results, `1 / d`. The quotient is
/// therefore the one `a * 256 / d` would give, for every `0 <= a <= d`.
#[inline]
fn recip256(d: i32) -> u64 {
    (1u64 << 40) / d.max(1) as u64
}

#[inline]
fn scale256(a: i32, recip: u64) -> u32 {
    ((((a.max(0) as u64) << 8) * recip) >> 40) as u32
}

/// Bilinear sample of the backdrop at `(x16, y16)` (1/16 px, pixel centres at
/// `n * 16 + 8`), clamped to the readable rectangle.
#[inline]
fn sample(pixels: &[u32], stride: usize, readable: Rect, x16: i32, y16: i32) -> u32 {
    let (fx, fy) = (x16 - 8, y16 - 8);
    let (ix, iy) = (fx >> 4, fy >> 4);
    let (wx, wy) = (((fx & 15) * 16) as u32, ((fy & 15) * 16) as u32);
    // Interior of the readable area: every tap is in bounds, so the four
    // clamps are not needed. The arithmetic below is the same either way; the
    // edge-band case falls through to the clamping path.
    if ix >= readable.x && iy >= readable.y && ix + 1 < readable.right() && iy + 1 < readable.bottom() {
        let (x0, y0) = (ix as usize, iy as usize);
        let top = lerp_packed(pixels[y0 * stride + x0], pixels[y0 * stride + x0 + 1], wx);
        let bottom = lerp_packed(pixels[(y0 + 1) * stride + x0], pixels[(y0 + 1) * stride + x0 + 1], wx);
        return lerp_packed(top, bottom, wy);
    }
    let cx = |v: i32| v.clamp(readable.x, readable.right() - 1) as usize;
    let cy = |v: i32| v.clamp(readable.y, readable.bottom() - 1) as usize;
    let (x0, x1, y0, y1) = (cx(ix), cx(ix + 1), cy(iy), cy(iy + 1));
    let top = lerp_packed(pixels[y0 * stride + x0], pixels[y0 * stride + x1], wx);
    let bottom = lerp_packed(pixels[y1 * stride + x0], pixels[y1 * stride + x1], wx);
    lerp_packed(top, bottom, wy)
}

/// Bilinear sample along one backdrop row (`y` is an integer pixel row), used
/// where the lens normal is horizontal: the sample's vertical coordinate is a
/// pixel centre, so only two taps and one interpolation are needed.
#[inline]
fn sample_horizontal(pixels: &[u32], stride: usize, readable: Rect, x16: i32, y: i32) -> u32 {
    let fx = x16 - 8;
    let ix = fx >> 4;
    let wx = ((fx & 15) * 16) as u32;
    if ix >= readable.x && ix + 1 < readable.right() && y >= readable.y && y < readable.bottom() {
        let row = y as usize * stride + ix as usize;
        return lerp_packed(pixels[row], pixels[row + 1], wx);
    }
    let x0 = ix.clamp(readable.x, readable.right() - 1) as usize;
    let x1 = (ix + 1).clamp(readable.x, readable.right() - 1) as usize;
    let row = y.clamp(readable.y, readable.bottom() - 1) as usize * stride;
    lerp_packed(pixels[row + x0], pixels[row + x1], wx)
}

/// The same for a vertical edge: the sampled column is fixed and the two
/// remaining taps are interpolated vertically.
#[inline]
fn sample_vertical(pixels: &[u32], stride: usize, readable: Rect, x: i32, y16: i32) -> u32 {
    let fy = y16 - 8;
    let iy = fy >> 4;
    let wy = ((fy & 15) * 16) as u32;
    if x >= readable.x && x < readable.right() && iy >= readable.y && iy + 1 < readable.bottom() {
        let at = iy as usize * stride + x as usize;
        return lerp_packed(pixels[at], pixels[at + stride], wy);
    }
    let y0 = iy.clamp(readable.y, readable.bottom() - 1) as usize;
    let y1 = (iy + 1).clamp(readable.y, readable.bottom() - 1) as usize;
    let x = x.clamp(readable.x, readable.right() - 1) as usize;
    lerp_packed(pixels[y0 * stride + x], pixels[y1 * stride + x], wy)
}

/// Fills `row` with the blurred backdrop grid blended vertically for row `y`,
/// plus the surface's own top-to-bottom lift.
fn fill_row(grid: &[u32], info: &Grid, row: &mut [u32], y: i32, lift: i32) {
    let half = (1i32 << info.shift) / 2;
    let v = ((y - info.phase.1 - half) << 8) >> info.shift;
    let j = (v >> 8) - info.cy0;
    let fy = (v & 255) as u32;
    let j0 = j.clamp(0, info.gh as i32 - 1) as usize;
    let j1 = (j + 1).clamp(0, info.gh as i32 - 1) as usize;
    let gw = info.gw;
    for gx in 0..gw {
        row[gx] = lerp_packed(grid[j0 * gw + gx], grid[j1 * gw + gx], fy);
    }
    if lift != 0 {
        for cell in row[..gw].iter_mut() {
            let (r, g, b) = channels(*cell);
            let add = |c: u32| (c as i32 + lift).clamp(0, 255) as u32;
            *cell = pack(add(r), add(g), add(b));
        }
    }
}

/// Blurred backdrop colour at column `x` from a row prepared by [`fill_row`].
#[inline]
fn grid_color(row: &[u32], info: &Grid, x: i32) -> u32 {
    let half = (1i32 << info.shift) / 2;
    let u = ((x - info.phase.0 - half) << 8) >> info.shift;
    let i = (u >> 8) - info.cx0;
    let fx = (u & 255) as u32;
    let i0 = i.clamp(0, info.gw as i32 - 1) as usize;
    let i1 = (i + 1).clamp(0, info.gw as i32 - 1) as usize;
    lerp_packed(row[i0], row[i1], fx)
}

/// Blends `new` over `old` with `cov` (0-255), returning an opaque pixel.
#[inline]
fn mix(old: u32, new: u32, cov: u32) -> u32 {
    let (nr, ng, nb) = channels(new);
    let (or, og, ob) = channels(old);
    let m = |n: u32, o: u32| div255(n * cov + o * (255 - cov));
    0xFF00_0000 | pack(m(nr, or), m(ng, og), m(nb, ob))
}

/// Multiplies an opaque packed colour by `1 - amount / 255`.
#[inline]
fn darken(pixel: u32, amount: u32) -> u32 {
    let (r, g, b) = channels(pixel);
    let keep = 255 - amount.min(255);
    pack(div255(r * keep), div255(g * keep), div255(b * keep))
}

/// Blends one source pixel over `d` at `opacity` (0-255), the arithmetic of
/// `Canvas::blit_rect_opacity`.
#[inline]
fn blend_px(d: &mut u32, s: u32, opacity: u32) {
    // An opaque source pixel (the whole client area) needs no multiply.
    let alpha = if s >> 24 == 255 { opacity } else { div255((s >> 24) * opacity) };
    if alpha == 0 {
        return;
    }
    if alpha == 255 {
        *d = s | 0xFF00_0000;
        return;
    }
    if *d >> 24 == 255 {
        let ia = 255 - alpha;
        let t = (*d & 0x00FF_00FF) * ia + (s & 0x00FF_00FF) * alpha + 0x0080_0080;
        let rb = (t + ((t >> 8) & 0x00FF_00FF)) >> 8 & 0x00FF_00FF;
        let g = div255(((*d >> 8) & 0xFF) * ia + ((s >> 8) & 0xFF) * alpha);
        *d = 0xFF00_0000 | rb | g << 8;
    } else {
        *d = blend_over(*d, Color(s).fade(opacity as u8).0);
    }
}

/// Blends a run of source pixels over `out` at one `opacity`: [`blend_px`] with
/// the per-pixel work that does not change along a run (the inverse opacity)
/// hoisted, and a straight copy at full opacity.
#[inline]
fn blend_run(out: &mut [u32], src: &[u32], opacity: u32) {
    if opacity == 0 {
        return;
    }
    let ia = 255 - opacity;
    for (d, &s) in out.iter_mut().zip(src) {
        if s >> 24 == 255 && *d >> 24 == 255 {
            if opacity == 255 {
                *d = s;
                continue;
            }
            let t = (*d & 0x00FF_00FF) * ia + (s & 0x00FF_00FF) * opacity + 0x0080_0080;
            let rb = (t + ((t >> 8) & 0x00FF_00FF)) >> 8 & 0x00FF_00FF;
            let g = div255(((*d >> 8) & 0xFF) * ia + ((s >> 8) & 0xFF) * opacity);
            *d = 0xFF00_0000 | rb | g << 8;
        } else {
            blend_px(d, s, opacity);
        }
    }
}

/// Writes the blurred backdrop colour of the plain interior run starting at
/// column `x0` into `out`: the same values as [`grid_color`] per pixel, without
/// recomputing the cell index and its clamps for every one.
fn fill_interior(out: &mut [u32], row: &[u32], info: &Grid, x0: i32) {
    let shift = info.shift;
    let half = (1i32 << shift) / 2;
    let mask = (1i32 << shift) - 1;
    let last = info.gw - 1;
    for (k, px) in out.iter_mut().enumerate() {
        let t = x0 + k as i32 - info.phase.0 - half;
        let i = ((t >> shift) - info.cx0) as usize;
        let f = ((t & mask) << (8 - shift)) as u32;
        *px = 0xFF00_0000 | lerp_packed(row[i], row[(i + 1).min(last)], f);
    }
}

impl Canvas<'_> {
    /// Draws a liquid-glass surface over `rect` (local coordinates): the
    /// blurred backdrop in the body, the lensed sharp backdrop in the bezel,
    /// tinted, with an anti-aliased rounded silhouette. `read` is the part of
    /// the canvas whose pixels may be sampled (local coordinates); pass the
    /// rectangle being repainted grown by [`LiquidParams::reach`]. Writes are
    /// limited to the canvas clip.
    pub fn liquid(&mut self, rect: Rect, corner: i32, params: &LiquidParams, scratch: &mut GlassScratch, read: Rect) {
        let call_start = stage_stamp();
        let (stride, origin, clip, buf_w, buf_h) = self.raw_geometry();
        let shape = rect.translate(origin.x, origin.y);
        let dest = shape.intersection(&clip);
        let readable = read.translate(origin.x, origin.y).intersection(&Rect::new(0, 0, buf_w, buf_h));
        if dest.is_empty() || readable.is_empty() || params.fade == 0 {
            return;
        }
        let r = corner.clamp(0, shape.w.min(shape.h) / 2);
        let lens = params.lens;
        let reach = lens.bezel.max(params.inner_width).max(2);
        let sdf = Sdf::new(shape, r);
        let pixels = self.raw_pixels();
        let grid_start = stage_stamp();
        // Build the grid over the whole surface, not just the part being
        // written. A grid clipped to `dest` clamps its edge cells there, so a
        // partial repaint produced slightly different blur than a full one;
        // translucent chrome then differed by a least-significant bit per
        // channel depending only on the damage rectangle. The extra cells are
        // bounded by the surface, not the screen.
        let Some(info) = build_grid(pixels, stride, shape, readable, &params.glass, scratch, params.phase) else {
            self.fallback_fill(rect, r, params);
            return;
        };
        let grid_end = stage_stamp();
        let GlassScratch { a: grid, b: row, band } = scratch;

        // How many per-pixel records the zones need.
        let mut records = 0usize;
        for y in dest.y..dest.bottom() {
            let z = zones(shape, r, reach, dest, y);
            records += (z.left.1 - z.left.0 + z.right.1 - z.right.0) as usize;
        }
        band.clear();
        if records > crate::glass::MAX_BAND || band.try_reserve(records).is_err() {
            self.fallback_fill(rect, r, params);
            return;
        }

        let height = shape.h.max(1);
        let lift_at = |y: i32| params.lift_top + (params.lift_bottom - params.lift_top) * (y - shape.y) / height;
        let bezel16 = lens.bezel * 16;
        let bezel_recip = recip256(bezel16);
        let depth16 = lens.depth * 16;
        let inner16 = params.inner_width.max(0) * 16;
        let inner_on = params.inner_shade > 0 && inner16 > 0;
        let fade = params.fade as u32;
        let lens_on = lens.bezel > 0 && lens.depth > 0;

        // Phase 1: read-only. Compute every zone pixel from the untouched
        // backdrop and remember it (coverage in the top byte).
        for y in dest.y..dest.bottom() {
            let z = zones(shape, r, reach, dest, y);
            fill_row(grid, &info, row, y, lift_at(y));
            for (x0, x1) in [z.left, z.right] {
                for x in x0..x1 {
                    let (inside, nx, ny) = sdf.at(x, y);
                    let cov = coverage(inside) * fade / 255;
                    if cov == 0 {
                        band.push(0);
                        continue;
                    }
                    let mut body = grid_color(row, &info, x);
                    if inner_on && inside < inner16 {
                        // A soft dark band whose peak sits a few pixels inside
                        // the outline: the rim itself stays clear and bright,
                        // and the body starts a little darker, as thick glass
                        // does when it is seen edge-on. `edge` removes the term
                        // at the silhouette so it cannot read as a border.
                        let depth = inside.max(0);
                        let edge = falloff(depth, 3 * 16);
                        let band = falloff(depth, inner16) * (256 - edge) >> 8;
                        body = darken(body, m8(band, params.inner_shade as u32));
                    }
                    let mut color = body;
                    if lens_on && inside < bezel16 {
                        let inside = inside.max(0);
                        let t = scale256(inside, bezel_recip); // 0 at the edge, 256 at the inner end
                        let f = ((256 - t) * (256 - t)) >> 8; // 256 at the edge, 0 at the inner end
                        let shift = (depth16 * f as i32) >> 8; // 1/16 px inward
                        let (px, py) = (x * 16 + 8, y * 16 + 8);
                        // Along a straight edge the normal has one axis, so the
                        // sample stays on a pixel-centre row or column. The
                        // general bilinear sampler would then compute the same
                        // result from two of its four taps, with the other
                        // two multiplied by a zero weight. Most bezel pixels
                        // are on straight edges; those now do one lerp.
                        let raw = if ny == 0 {
                            let at = |scale: i32| {
                                let s = (shift * scale) >> 8;
                                sample_horizontal(pixels, stride, readable, px + nx * s / 256, py >> 4)
                            };
                            if lens.dispersion == 0 {
                                at(256)
                            } else {
                                let red = at(256 - lens.dispersion);
                                let green = at(256);
                                let blue = at(256 + lens.dispersion);
                                (red & 0x00FF_0000) | (green & 0x0000_FF00) | (blue & 0x0000_00FF)
                            }
                        } else if nx == 0 {
                            let at = |scale: i32| {
                                let s = (shift * scale) >> 8;
                                sample_vertical(pixels, stride, readable, px >> 4, py + ny * s / 256)
                            };
                            if lens.dispersion == 0 {
                                at(256)
                            } else {
                                let red = at(256 - lens.dispersion);
                                let green = at(256);
                                let blue = at(256 + lens.dispersion);
                                (red & 0x00FF_0000) | (green & 0x0000_FF00) | (blue & 0x0000_00FF)
                            }
                        } else {
                            let at = |scale: i32| {
                                let s = (shift * scale) >> 8;
                                sample(pixels, stride, readable, px + nx * s / 256, py + ny * s / 256)
                            };
                            if lens.dispersion == 0 {
                                at(256)
                            } else {
                                let red = at(256 - lens.dispersion);
                                let green = at(256);
                                let blue = at(256 + lens.dispersion);
                                (red & 0x00FF_0000) | (green & 0x0000_FF00) | (blue & 0x0000_00FF)
                            }
                        };
                        let (rr, rg, rb) = channels(raw);
                        let (tr, tg, tb) = treat(rr, rg, rb, &params.glass, lens.clarity as u32);
                        // The refracted rim fades into the body toward the
                        // inner end of the bezel, so there is no seam.
                        let weight = ((f * 232) >> 8).min(255);
                        color = lerp_packed(body, pack(tr, tg, tb), weight);
                    }
                    band.push(cov << 24 | (color & 0x00FF_FFFF));
                }
            }
        }

        let phase1_end = stage_stamp();
        // Phase 2: write. Interior runs come straight from the blurred grid;
        // zone pixels from the records.
        let mut cursor = 0usize;
        for y in dest.y..dest.bottom() {
            let z = zones(shape, r, reach, dest, y);
            fill_row(grid, &info, row, y, lift_at(y));
            let out_row = y as usize * stride;
            for (x0, x1) in [z.left, z.right] {
                for x in x0..x1 {
                    let record = band[cursor];
                    cursor += 1;
                    let cov = record >> 24;
                    if cov == 0 {
                        continue;
                    }
                    let index = out_row + x as usize;
                    pixels[index] = if cov >= 255 { 0xFF00_0000 | (record & 0x00FF_FFFF) } else { mix(pixels[index], record, cov) };
                }
            }
            let (x0, x1) = z.inner;
            if x0 < x1 && fade >= 255 {
                fill_interior(&mut pixels[out_row + x0 as usize..out_row + x1 as usize], row, &info, x0);
            } else {
                for x in x0..x1 {
                    let body = grid_color(row, &info, x);
                    let index = out_row + x as usize;
                    pixels[index] = mix(pixels[index], body, fade);
                }
            }
        }
        stage_note(call_start, grid_start, grid_end, phase1_end);
    }

    /// Used when the blur grid or the record buffer cannot be had: a plain
    /// tinted shape, so a constrained system still draws the surface.
    fn fallback_fill(&mut self, rect: Rect, radius: i32, params: &LiquidParams) {
        let tint = params.glass.tint;
        let alpha = ((tint.a() as u32 + 70).min(params.glass.max_tint as u32) * params.fade as u32 / 255) as u8;
        self.fill_rounded_rect(rect, radius, tint.with_alpha(alpha));
    }

    /// Adds the specular rim, the sheen and the edge shading of `light` to a
    /// glass surface that has already been drawn (content included), over the
    /// pixels that are there now.
    pub fn lighting(&mut self, rect: Rect, corner: i32, light: &Lighting) {
        let (stride, origin, clip, ..) = self.raw_geometry();
        let shape = rect.translate(origin.x, origin.y);
        let dest = shape.intersection(&clip);
        if dest.is_empty() {
            return;
        }
        let r = corner.clamp(0, shape.w.min(shape.h) / 2);
        let reach = light.reach();
        let sdf = Sdf::new(shape, r);
        let (rim16, sheen16) = (light.rim_width * 16, light.sheen_width * 16);
        let (lx, ly) = light.dir;
        let hot = light.hotspot.map(|h| (h.x + origin.x, h.y + origin.y, h.radius.max(1), h.strength as u32));
        let pixels = self.raw_pixels();
        for y in dest.y..dest.bottom() {
            let z = zones(shape, r, reach, dest, y);
            for (x0, x1) in [z.left, z.right] {
                for x in x0..x1 {
                    let (inside, nx, ny) = sdf.at(x, y);
                    let cov = coverage(inside);
                    if cov == 0 || inside >= reach * 16 {
                        continue;
                    }
                    let ndl = ((nx * lx + ny * ly) >> 8).clamp(-256, 256);
                    let (mut white, mut black) = (0u32, 0u32);
                    if light.fresnel != 0 {
                        // Fresnel: a thin edge response independent of which
                        // way the edge faces. It is intentionally narrower
                        // than the directional arc, so the lit side still wins.
                        white += m8(light.fresnel as u32, falloff(inside, (rim16).max(16)));
                    }
                    if ndl > 0 {
                        let p = ndl as u32;
                        white += m8(m8(light.rim as u32, (p * p) >> 8), falloff(inside, rim16));
                        white += m8(m8(light.sheen as u32, p), falloff(inside, sheen16));
                    } else if ndl < 0 {
                        let q = (-ndl) as u32;
                        white += m8(m8(light.counter as u32, (q * q) >> 8), falloff(inside, rim16 * 5 / 4));
                        black += m8(m8(light.dark as u32, q), falloff(inside, 24));
                    }
                    if let Some((hx, hy, radius, strength)) = hot {
                        let (dx, dy) = ((x - hx) as i64, (y - hy) as i64);
                        let d2 = dx * dx + dy * dy;
                        let r2 = radius as i64 * radius as i64;
                        if d2 < r2 {
                            let w = ((r2 - d2) * 256 / r2) as u32;
                            white += m8(m8(strength, (w * w) >> 8), falloff(inside, sheen16));
                        }
                    }
                    if white == 0 && black == 0 {
                        continue;
                    }
                    let index = y as usize * stride + x as usize;
                    let old = pixels[index];
                    let (or, og, ob) = channels(old);
                    let luma = (or * 77 + og * 150 + ob * 29) >> 8;
                    // Less white over a bright backdrop, more dark.
                    let white = ((white * (256 - luma / 3)) >> 8).min(255) * cov / 255;
                    let black = ((black * (128 + luma / 2)) >> 8).min(255) * cov / 255;
                    let lit = |c: u32| {
                        let c = c + ((255 - c) * white + 127) / 255;
                        (c * (255 - black) + 127) / 255
                    };
                    pixels[index] = (old & 0xFF00_0000) | pack(lit(or), lit(og), lit(ob));
                }
            }
        }
    }

    /// Draws a soft shadow of a rounded rectangle: strongest at the edge of the
    /// (offset) shape and fading smoothly over `blur` pixels, centred on the
    /// edge. The shape's own area is left alone so the surface it belongs to is
    /// not darkened twice. `color`'s alpha is the shadow's peak opacity.
    pub fn soft_shadow(&mut self, rect: Rect, corner: i32, blur: i32, offset: (i32, i32), color: Color) {
        if blur <= 0 || color.a() == 0 {
            return;
        }
        let (_, origin, ..) = self.raw_geometry();
        let shifted = rect.translate(offset.0, offset.1);
        let vis = self.visible(shifted.outset(blur / 2 + 2).union(&rect));
        if vis.is_empty() {
            return;
        }
        let r = corner.clamp(0, rect.w.min(rect.h) / 2);
        let moved = Sdf::new(shifted.translate(origin.x, origin.y), r);
        let own = rect.translate(origin.x, origin.y);
        let own_sdf = Sdf::new(own, r);
        let own_core = own.inset(r);
        let blur16 = blur * 16;
        let tint = color.0 & 0x00FF_FFFF;
        let peak = color.a() as u32;
        for y in vis.y..vis.bottom() {
            // Cheap row skip: rows outside the shadow's vertical reach.
            let row_core_inside = y >= own_core.y && y < own_core.bottom();
            for (index, pixel) in self.span_mut(y, vis.x, vis.right()).iter_mut().enumerate() {
                let x = vis.x + index as i32;
                if row_core_inside && x >= own_core.x && x < own_core.right() {
                    continue;
                }
                let outside = -moved.depth(x, y); // positive beyond the edge
                if outside >= blur16 / 2 {
                    continue;
                }
                // Skip pixels that belong to the surface itself.
                if own.contains(crate::geom::Point::new(x, y)) && own_sdf.depth(x, y) >= 8 {
                    continue;
                }
                let t = ((outside + blur16 / 2) * 256 / blur16).clamp(0, 256) as u32;
                let s = (t * t * (768 - 2 * t)) >> 16; // smoothstep, 0..=256
                let alpha = (peak * (256 - s)) >> 8;
                if alpha != 0 {
                    *pixel = blend_over(*pixel, tint | alpha << 24);
                }
            }
        }
    }

    /// Composites `src_rect` of `src` at `dst` with the compositor's opacity,
    /// `top_opacity` for the first `top_rows` rows of `shape` (the title bar)
    /// and `opacity` below, and lets the surface fade toward `edge_alpha`
    /// (0-255) over the outermost `edge` pixels of the rounded `shape`, so the
    /// lensed glass rim shows through the border of a window. Interior spans
    /// use the same arithmetic as `blit_rect_opacity`.
    #[allow(clippy::too_many_arguments)]
    pub fn blit_shaped(
        &mut self,
        src: &Surface,
        src_rect: Rect,
        dst: crate::geom::Point,
        shape: Rect,
        corner: i32,
        edge: i32,
        edge_alpha: u8,
        (top_rows, top_opacity, opacity): (i32, u8, u8),
    ) {
        let src_rect = src_rect.intersection(&src.bounds());
        let (_, origin, ..) = self.raw_geometry();
        let vis = self.visible(Rect::new(dst.x, dst.y, src_rect.w, src_rect.h));
        if vis.is_empty() {
            return;
        }
        let shape_b = shape.translate(origin.x, origin.y);
        let r = corner.clamp(0, shape_b.w.min(shape_b.h) / 2);
        let sdf = Sdf::new(shape_b, r);
        let edge = edge.max(1);
        let edge16 = edge * 16;
        let edge_recip = recip256(edge16);
        let dx = src_rect.x - (dst.x + origin.x);
        let dy = src_rect.y - (dst.y + origin.y);
        for by in vis.y..vis.bottom() {
            let row_opacity = if by - shape_b.y < top_rows { top_opacity } else { opacity } as u32;
            if row_opacity == 0 {
                continue;
            }
            let src_row = src.row(by + dy);
            let z = zones(shape_b, r, edge, vis, by);
            let out = self.span_mut(by, vis.x, vis.right());
            for (x0, x1) in [z.left, z.right] {
                for x in x0..x1 {
                    let (inside, ..) = sdf.at(x, by);
                    let o = if inside < edge16 {
                        let t = scale256(inside.max(0), edge_recip); // 0 at the outline
                        let factor = edge_alpha as u32 + (255 - edge_alpha as u32) * t / 256;
                        // The same distance field gives the anti-aliased silhouette.
                        row_opacity * factor / 255 * coverage(inside) / 255
                    } else {
                        row_opacity
                    };
                    blend_px(&mut out[(x - vis.x) as usize], src_row[(x + dx) as usize], o);
                }
            }
            let (x0, x1) = z.inner;
            if x0 < x1 {
                blend_run(
                    &mut out[(x0 - vis.x) as usize..(x1 - vis.x) as usize],
                    &src_row[(x0 + dx) as usize..(x1 + dx) as usize],
                    row_opacity,
                );
            }
        }
    }

    /// Draws `src_rect` of `src` stretched to `dst` (local coordinates) with the
    /// compositor's `opacity`, bilinearly filtered in premultiplied space so the
    /// transparent corners of a window do not bleed dark fringes. Used while a
    /// window scales during an animation. `corner` rounds the destination.
    pub fn blit_scaled(&mut self, src: &Surface, src_rect: Rect, dst: Rect, opacity: u8, corner: i32) {
        let src_rect = src_rect.intersection(&src.bounds());
        if src_rect.is_empty() || dst.w <= 0 || dst.h <= 0 || opacity == 0 {
            return;
        }
        let vis = self.visible(dst);
        if vis.is_empty() {
            return;
        }
        let (_, origin, ..) = self.raw_geometry();
        let step_x = ((src_rect.w as i64) << 16) / dst.w as i64;
        let step_y = ((src_rect.h as i64) << 16) / dst.h as i64;
        let (dx0, dy0) = (dst.x + origin.x, dst.y + origin.y);
        let (max_x, max_y) = (src_rect.w - 1, src_rect.h - 1);
        let round = corner.clamp(0, dst.w.min(dst.h) / 2);
        let dst_b = Rect::new(dx0, dy0, dst.w, dst.h);
        for by in vis.y..vis.bottom() {
            let sy = ((by - dy0) as i64 * step_y + step_y / 2 - 32_768).clamp(0, (max_y as i64) << 16);
            let (iy, wy) = ((sy >> 16) as i32, ((sy >> 8) & 255) as u32);
            let iy1 = (iy + 1).min(max_y);
            let row0 = src.row(src_rect.y + iy);
            let row1 = src.row(src_rect.y + iy1);
            let out = self.span_mut(by, vis.x, vis.right());
            for (index, d) in out.iter_mut().enumerate() {
                let bx = vis.x + index as i32;
                let sx = ((bx - dx0) as i64 * step_x + step_x / 2 - 32_768).clamp(0, (max_x as i64) << 16);
                let (ix, wx) = ((sx >> 16) as i32, ((sx >> 8) & 255) as u32);
                let ix1 = (ix + 1).min(max_x);
                let (a, b) = (row0[(src_rect.x + ix) as usize], row0[(src_rect.x + ix1) as usize]);
                let (c, e) = (row1[(src_rect.x + ix) as usize], row1[(src_rect.x + ix1) as usize]);
                let (color, alpha) = if (a & b & c & e) >> 24 == 255 {
                    (lerp_packed(lerp_packed(a, b, wx), lerp_packed(c, e, wx), wy) & 0x00FF_FFFF, 255)
                } else {
                    // Premultiplied bilinear: weight each tap by its alpha.
                    let w = [(256 - wx) * (256 - wy), wx * (256 - wy), (256 - wx) * wy, wx * wy];
                    let taps = [a, b, c, e];
                    let (mut acc_a, mut acc_r, mut acc_g, mut acc_b) = (0u64, 0u64, 0u64, 0u64);
                    for (tap, weight) in taps.iter().zip(w) {
                        let ta = (tap >> 24) as u64 * weight as u64;
                        acc_a += ta;
                        acc_r += ta * ((tap >> 16) & 0xFF) as u64;
                        acc_g += ta * ((tap >> 8) & 0xFF) as u64;
                        acc_b += ta * (tap & 0xFF) as u64;
                    }
                    if acc_a == 0 {
                        continue;
                    }
                    let alpha = ((acc_a + 32_768) >> 16).min(255) as u32;
                    (pack((acc_r / acc_a) as u32, (acc_g / acc_a) as u32, (acc_b / acc_a) as u32), alpha)
                };
                let mut alpha = div255(alpha * opacity as u32);
                if round > 0 && (bx < dx0 + round || bx >= dst_b.right() - round) && (by < dy0 + round || by >= dst_b.bottom() - round) {
                    alpha = div255(alpha * crate::shape::rounded_coverage(dst_b, round, bx, by));
                }
                if alpha == 0 {
                    continue;
                }
                *d = if *d >> 24 == 255 {
                    let ia = 255 - alpha;
                    let (cr, cg, cb) = channels(color);
                    let (dr, dg, db) = channels(*d);
                    0xFF00_0000 | pack(div255(cr * alpha + dr * ia), div255(cg * alpha + dg * ia), div255(cb * alpha + db * ia))
                } else {
                    blend_over(*d, color | alpha << 24)
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// Rendering a glass body into an offscreen copy of the backdrop and
    /// blitting it back must reproduce exactly the pixels of rendering it
    /// straight onto the canvas. That identity is what lets the compositor keep
    /// a window's body between frames, so it is asserted rather than assumed,
    /// including flush against the buffer edge where the lens clamps and where
    /// the body's readable area is clipped the same way.
    #[test]
    fn offscreen_body_is_pixel_identical() {
        use crate::canvas::Surface;
        use crate::color::Color;
        use crate::geom::Point;
        const MARGIN: i32 = 32;
        let params = LiquidParams {
            glass: GlassParams {
                shift: 2,
                radius: 2,
                passes: 2,
                tint: Color::rgba(20, 26, 40, 150),
                adapt: 72,
                max_tint: 218,
                saturation: 310,
                contrast: 256,
            },
            lens: Lens { bezel: 14, depth: 6, dispersion: 28, clarity: 140 },
            lift_top: 14,
            lift_bottom: -4,
            inner_shade: 0,
            inner_width: 0,
            fade: 255,
            phase: (0, 0),
        };
        for (fx, fy) in [(30, 20), (0, 0), (40, 0), (0, 30), (150, 70)] {
            let mut scene = Surface::new(300, 200);
            for (index, px) in scene.pixels_mut().iter_mut().enumerate() {
                *px = 0xFF00_0000 | (index as u32).wrapping_mul(2_654_435_761) & 0x00FF_FFFF;
            }
            let shape = Rect::new(fx, fy, 80, 60);
            let bounds = scene.bounds();

            let mut direct = scene.clone();
            let mut scratch = GlassScratch::new();
            direct.canvas().liquid(shape, 10, &params, &mut scratch, bounds);

            // This mirrors `wm::window::glass_region`: the body covers the frame
            // plus the lens margin, and its phase is its own screen origin, so
            // its blur cells land exactly where the screen's do.
            let region = shape.outset(MARGIN);
            let on_screen = region.intersection(&bounds);
            let mut body = Surface::new(region.w, region.h);
            let place = Point::new(on_screen.x - region.x, on_screen.y - region.y);
            assert!(scene.canvas().copy_out_rect(on_screen, &mut body, place));
            let local = Rect::new(shape.x - region.x, shape.y - region.y, shape.w, shape.h);
            let (got, want) =
                (body.pixels()[(local.y * region.w + local.x) as usize], scene.pixels()[(shape.y * scene.width() + shape.x) as usize]);
            assert_eq!(got, want, "copy at local {local:?} of region {region:?} for {fx},{fy}");
            let (source, want) = (on_screen.y * scene.width() + on_screen.x, body.pixels()[(place.y * region.w + place.x) as usize]);
            let (got, want) = (want, scene.pixels()[source as usize]);
            assert_eq!(got, want, "copy at place {place:?} of region {region:?}");
            let read = on_screen.translate(-region.x, -region.y);
            let body_params = LiquidParams { phase: (-region.x, -region.y), ..params };
            let mut body_canvas = body.canvas();
            let mut body_scratch = GlassScratch::new();
            body_canvas.liquid(local, 10, &body_params, &mut body_scratch, read);

            let mut cached = scene.clone();
            cached.canvas().blit_opaque(&body, local, shape.origin());
            let (a, b) = (direct.pixels(), cached.pixels());
            if let Some(i) = (0..a.len()).find(|&i| a[i] != b[i]) {
                let (x, y) = (i as i32 % direct.width(), i as i32 / direct.width());
                let count = (0..a.len()).filter(|&i| a[i] != b[i]).count();
                let body_px = body.pixels()[((y - region.y) * region.w + (x - region.x)) as usize];
                let scene_px = scene.pixels()[(y * scene.width() + x) as usize];
                panic!(
                    "offscreen body differs at {fx},{fy}: first px ({x},{y}) direct {:08x} cached {:08x} body {:08x} scene {:08x}, {count} differ",
                    a[i], b[i], body_px, scene_px
                );
            }
        }
    }

    /// The compositor switches to the coarse grid for a typical window, so
    /// prove the offscreen identity with that grid too, at an offset large
    /// enough that the body's screen origin is positive.
    #[test]
    fn large_offscreen_body_is_pixel_identical() {
        use crate::canvas::Surface;
        use crate::color::Color;
        use crate::geom::Point;
        const MARGIN: i32 = 32;
        let params = LiquidParams {
            glass: GlassParams {
                shift: 3,
                radius: 1,
                passes: 2,
                tint: Color::rgba(20, 26, 40, 200),
                adapt: 72,
                max_tint: 218,
                saturation: 310,
                contrast: 256,
            },
            lens: Lens { bezel: 14, depth: 7, dispersion: 28, clarity: 140 },
            lift_top: 10,
            lift_bottom: -4,
            inner_shade: 0,
            inner_width: 0,
            fade: 255,
            phase: (0, 0),
        };
        let mut scene = Surface::new(1280, 800);
        for (index, px) in scene.pixels_mut().iter_mut().enumerate() {
            *px = 0xFF00_0000 | (index as u32).wrapping_mul(2_654_435_761) & 0x00FF_FFFF;
        }
        let shape = Rect::new(150, 70, 762, 477);
        let bounds = scene.bounds();
        let mut scratch = GlassScratch::new();
        let mut direct = scene.clone();
        direct.canvas().liquid(shape, 12, &params, &mut scratch, bounds);

        let region = shape.outset(MARGIN);
        let on_screen = region.intersection(&bounds);
        let mut body = Surface::new(region.w, region.h);
        let place = Point::new(on_screen.x - region.x, on_screen.y - region.y);
        assert!(scene.canvas().copy_out_rect(on_screen, &mut body, place));
        let local = Rect::new(shape.x - region.x, shape.y - region.y, shape.w, shape.h);
        let read = on_screen.translate(-region.x, -region.y);
        let body_params = LiquidParams { phase: (-region.x, -region.y), ..params };
        let mut body_canvas = body.canvas();
        let mut body_scratch = GlassScratch::new();
        body_canvas.liquid(local, 12, &body_params, &mut body_scratch, read);

        let mut cached = scene.clone();
        cached.canvas().blit_opaque(&body, local, shape.origin());
        let (a, b) = (direct.pixels(), cached.pixels());
        let diff = (0..a.len()).filter(|&i| a[i] != b[i]).count();
        assert_eq!(diff, 0, "large body differs at {diff} pixel(s)");
    }

    use super::*;
    use crate::canvas::Surface;

    const GLASS: GlassParams = GlassParams {
        shift: 2,
        radius: 2,
        passes: 2,
        tint: Color::rgba(0, 0, 0, 0),
        adapt: 0,
        max_tint: 0,
        saturation: 256,
        contrast: 256,
    };
    const LENS: Lens = Lens { bezel: 14, depth: 6, dispersion: 0, clarity: 255 };
    const PARAMS: LiquidParams =
        LiquidParams { glass: GLASS, lens: LENS, lift_top: 0, lift_bottom: 0, inner_shade: 0, inner_width: 0, fade: 255, phase: (0, 0) };

    /// A backdrop of vertical stripes so lensing is easy to see.
    fn stripes(w: i32, h: i32) -> Surface {
        let mut s = Surface::new(w, h);
        for y in 0..h {
            for x in 0..w {
                s.pixels_mut()[(y * w + x) as usize] = if (x / 3) % 2 == 0 { 0xFFFF_FFFF } else { 0xFF10_2040 };
            }
        }
        s
    }

    fn copy(s: &Surface) -> Surface {
        let mut t = Surface::new(s.width(), s.height());
        t.pixels_mut().copy_from_slice(s.pixels());
        t
    }

    #[test]
    fn the_signed_distance_is_exact_on_edges_and_round_on_corners() {
        let sdf = Sdf::new(Rect::new(10, 10, 100, 60), 16);
        // Centre of the left-most pixel column: half a pixel inside.
        assert_eq!(sdf.at(10, 40).0, 8);
        assert_eq!(sdf.at(10, 40).1, -256);
        // Deep inside: far from every edge.
        assert!(sdf.at(60, 40).0 >= 29 * 16);
        // The corner pixel of the bounding box is outside the arc.
        assert!(sdf.at(10, 10).0 < 0);
        // On the 45-degree diagonal of a corner the normal points diagonally.
        let (_, nx, ny) = sdf.at(14, 14);
        assert!(nx < -150 && ny < -150, "({nx},{ny})");
        assert_eq!(coverage(sdf.at(60, 40).0), 255);
        assert_eq!(coverage(sdf.at(10, 10).0), 0);
    }

    #[test]
    fn a_flat_backdrop_stays_flat_inside_and_the_outside_is_untouched() {
        let mut s = Surface::filled(120, 90, Color::hex(0x336699));
        let mut scratch = GlassScratch::new();
        let full = Rect::new(0, 0, 120, 90);
        s.canvas().liquid(Rect::new(10, 10, 80, 60), 12, &PARAMS, &mut scratch, full);
        for y in 10..70 {
            for x in 10..90 {
                let inside = Sdf::new(Rect::new(10, 10, 80, 60), 12).at(x, y).0;
                if inside >= 8 {
                    assert_eq!(s.get(x, y).unwrap() & 0xFFFFFF, 0x336699, "({x},{y})");
                }
            }
        }
        assert_eq!(s.get(5, 5).unwrap() & 0xFFFFFF, 0x336699);
        assert_eq!(s.get(10, 10).unwrap() & 0xFFFFFF, 0x336699, "the corner pixel keeps the backdrop");
    }

    #[test]
    fn the_rim_shows_sharp_displaced_backdrop_while_the_body_is_blurred() {
        let source = stripes(200, 120);
        let mut s = copy(&source);
        let mut scratch = GlassScratch::new();
        let shape = Rect::new(30, 20, 140, 80);
        s.canvas().liquid(shape, 16, &PARAMS, &mut scratch, Rect::new(0, 0, 200, 120));
        // Body: the stripes are gone (blur), only a flat mean remains. (The blur
        // grid reads every second pixel, so this period-6 pattern averages to
        // two thirds light rather than a half.)
        let body: Vec<u32> = (90..110).map(|x| s.get(x, 60).unwrap() & 0xFF).collect();
        assert!(body.iter().all(|v| (150..=215).contains(v)), "body {body:?}");
        assert!(body.iter().max().unwrap() - body.iter().min().unwrap() <= 8, "the body is flat: {body:?}");
        // Rim on the left edge: still high contrast stripes, and not the same
        // pixels the backdrop had (they come from further inside).
        let mut changed = 0;
        let (mut lo, mut hi) = (255, 0);
        for x in 31..44 {
            let v = s.get(x, 60).unwrap() & 0xFF;
            lo = lo.min(v);
            hi = hi.max(v);
            if s.get(x, 60) != source.get(x, 60) {
                changed += 1;
            }
        }
        assert!(hi - lo >= 40, "the rim keeps sharp detail (the body is flat to within 8), range {lo}..{hi}");
        assert!(changed >= 3, "the rim is displaced, {changed} pixels differ from the backdrop");
    }

    #[test]
    fn axis_samples_are_the_general_sampler_at_pixel_centres() {
        let mut s = Surface::new(47, 33);
        for (i, px) in s.pixels_mut().iter_mut().enumerate() {
            *px = 0xFF00_0000 | (i as u32).wrapping_mul(747_796_405) & 0x00FF_FFFF;
        }
        let (pixels, stride) = (s.pixels(), s.width() as usize);
        let readable = Rect::new(3, 2, 39, 27);
        for y in -2..35 {
            for x16 in (-4..200).step_by(5) {
                assert_eq!(
                    sample_horizontal(pixels, stride, readable, x16, y),
                    sample(pixels, stride, readable, x16, y * 16 + 8),
                    "horizontal ({x16},{y})"
                );
            }
        }
        for x in -2..49 {
            for y16 in (-4..160).step_by(5) {
                assert_eq!(
                    sample_vertical(pixels, stride, readable, x, y16),
                    sample(pixels, stride, readable, x * 16 + 8, y16),
                    "vertical ({x},{y16})"
                );
            }
        }
    }

    #[test]
    fn displacement_never_folds_back() {
        // Sampling outward: the sampled depth (inside - shift) must keep growing
        // with the pixel's own depth, for any configured depth.
        let (bezel16, depth16) = (14 * 16, 9 * 16);
        let mut last = i32::MIN;
        for inside in 0..bezel16 {
            let t = inside * 256 / bezel16;
            let f = ((256 - t) * (256 - t)) >> 8;
            let source = inside - ((depth16 * f) >> 8);
            assert!(source >= last, "folds at {inside}");
            last = source;
        }
    }

    #[test]
    fn thickness_contour_darkens_inside_the_rim_but_not_the_body() {
        let mut s = Surface::filled(220, 160, Color::hex(0x808080));
        let params = LiquidParams { inner_shade: 180, inner_width: 24, ..PARAMS };
        let mut scratch = GlassScratch::new();
        let full = Rect::new(0, 0, 220, 160);
        s.canvas().liquid(Rect::new(20, 20, 180, 120), 24, &params, &mut scratch, full);
        let at = |x, y| (s.get(x, y).unwrap() & 0xFF) as i32;
        assert!(at(20, 80) > 0x78, "the refracting outline stays clear: {:#x}", at(20, 80));
        assert!(at(35, 80) < 0x78, "the glass is darker just inside the rim: {:#x}", at(35, 80));
        assert_eq!(at(110, 80), 0x80, "the body is untouched");
        assert_eq!(at(5, 80), 0x80, "outside the shape is untouched");
    }

    #[test]
    fn a_second_surface_refracts_the_first_surfaces_output() {
        let source = stripes(220, 160);
        let shape_a = Rect::new(20, 20, 120, 100);
        let shape_b = Rect::new(80, 30, 100, 90);
        let mut only_b = copy(&source);
        let mut both = copy(&source);
        let mut scratch = GlassScratch::new();
        let full = Rect::new(0, 0, 220, 160);
        only_b.canvas().liquid(shape_b, 18, &PARAMS, &mut scratch, full);
        both.canvas().liquid(shape_a, 18, &PARAMS, &mut scratch, full);
        both.canvas().liquid(shape_b, 18, &PARAMS, &mut scratch, full);
        // The left rim of the second surface looks through the first one, so it
        // must not be identical to the same rim over the raw backdrop.
        let a = only_b.get(84, 75).unwrap();
        let b = both.get(84, 75).unwrap();
        assert_ne!(a, b, "the upper glass did not sample the lower glass");
    }

    #[test]
    fn a_moving_backdrop_changes_the_refracted_rim() {
        let first = stripes(220, 160);
        let mut second = Surface::new(220, 160);
        for y in 0..160 {
            for x in 0..220 {
                second.pixels_mut()[y * 220 + x] = if (x / 3 + 1) % 2 == 0 { 0xFFFF_FFFF } else { 0xFF10_2040 };
            }
        }
        let mut a = copy(&first);
        let mut b = copy(&second);
        let mut scratch = GlassScratch::new();
        let full = Rect::new(0, 0, 220, 160);
        let shape = Rect::new(30, 20, 150, 110);
        a.canvas().liquid(shape, 20, &PARAMS, &mut scratch, full);
        b.canvas().liquid(shape, 20, &PARAMS, &mut scratch, full);
        assert_ne!(a.get(31, 75).unwrap(), b.get(31, 75).unwrap(), "the rim kept a stale backdrop");
        assert_ne!(a.get(110, 75).unwrap(), b.get(110, 75).unwrap(), "the body kept a stale backdrop");
    }

    #[test]
    fn the_result_does_not_depend_on_which_rectangle_is_repainted() {
        let source = stripes(220, 170);
        let mut whole = copy(&source);
        let mut pieces = copy(&source);
        let mut scratch = GlassScratch::new();
        let target = Rect::new(30, 25, 150, 110);
        let full = Rect::new(0, 0, 220, 170);
        whole.canvas().liquid(target, 20, &PARAMS, &mut scratch, full);
        let reach = PARAMS.reach();
        for piece in [Rect::new(30, 25, 37, 41), Rect::new(67, 25, 113, 41), Rect::new(30, 66, 150, 69)] {
            let mut scene = copy(&source);
            let read = piece.outset(reach).intersection(&full);
            {
                let mut canvas = scene.canvas();
                let mut view = canvas.clipped(piece);
                view.liquid(target, 20, &PARAMS, &mut scratch, read);
            }
            for y in piece.y..piece.bottom() {
                for x in piece.x..piece.right() {
                    pieces.pixels_mut()[(y * 220 + x) as usize] = scene.get(x, y).unwrap();
                }
            }
        }
        for y in target.y..target.bottom() {
            for x in target.x..target.right() {
                assert_eq!(whole.get(x, y), pieces.get(x, y), "seam at ({x},{y})");
            }
        }
    }

    #[test]
    fn dispersion_separates_the_colour_channels_at_the_edge() {
        let mut source = Surface::new(200, 120);
        for y in 0..120 {
            for x in 0..200 {
                source.pixels_mut()[y * 200 + x] = if (x / 3) % 2 == 0 { 0xFFFF_FFFF } else { 0xFF00_0000 };
            }
        }
        let mut plain = copy(&source);
        let mut split = copy(&source);
        let mut scratch = GlassScratch::new();
        let full = Rect::new(0, 0, 200, 120);
        let shape = Rect::new(40, 10, 120, 100);
        plain.canvas().liquid(shape, 12, &PARAMS, &mut scratch, full);
        let dispersed = LiquidParams { lens: Lens { dispersion: 40, ..LENS }, ..PARAMS };
        split.canvas().liquid(shape, 12, &dispersed, &mut scratch, full);
        let fringe = |s: &Surface| {
            (40..48)
                .map(|x| {
                    let p = s.get(x, 60).unwrap();
                    (((p >> 16) & 0xFF) as i32 - (p & 0xFF) as i32).abs()
                })
                .max()
                .unwrap()
        };
        assert_eq!(fringe(&plain), 0, "no dispersion: grey stays grey");
        assert!(fringe(&split) > 8, "dispersion leaves a colour fringe, got {}", fringe(&split));
    }

    #[test]
    fn partial_fade_blends_toward_the_backdrop_and_zero_draws_nothing() {
        let mut a = Surface::filled(100, 80, Color::hex(0xFF0000));
        let params = LiquidParams { glass: GlassParams { tint: Color::rgba(0, 0, 255, 255), max_tint: 255, ..GLASS }, fade: 128, ..PARAMS };
        let mut scratch = GlassScratch::new();
        let full = Rect::new(0, 0, 100, 80);
        a.canvas().liquid(Rect::new(10, 10, 80, 60), 10, &params, &mut scratch, full);
        let mid = a.get(50, 40).unwrap();
        assert!(((mid >> 16) & 0xFF) > 100 && (mid & 0xFF) > 100, "half way between red and blue: {mid:#x}");
        let mut b = Surface::filled(100, 80, Color::hex(0xFF0000));
        b.canvas().liquid(Rect::new(10, 10, 80, 60), 10, &LiquidParams { fade: 0, ..params }, &mut scratch, full);
        assert_eq!(b.get(50, 40).unwrap() & 0xFFFFFF, 0xFF0000);
    }

    #[test]
    fn shapes_at_and_beyond_the_buffer_edge_do_not_overrun() {
        let mut s = stripes(64, 48);
        let mut scratch = GlassScratch::new();
        let full = Rect::new(0, 0, 64, 48);
        s.canvas().liquid(Rect::new(-20, -20, 200, 200), 10, &PARAMS, &mut scratch, full);
        s.canvas().liquid(Rect::new(50, 40, 30, 30), 6, &PARAMS, &mut scratch, Rect::new(-100, -100, 400, 400));
        s.canvas().lighting(Rect::new(-20, -20, 200, 200), 10, &LIGHT);
        s.canvas().lighting(Rect::new(50, 40, 30, 30), 6, &LIGHT);
        s.canvas().soft_shadow(Rect::new(50, 40, 30, 30), 6, 20, (0, 6), Color::BLACK.with_alpha(100));
    }

    const LIGHT: Lighting = Lighting {
        dir: (-96, -237),
        rim: 200,
        counter: 40,
        sheen: 60,
        // Directional terms only; the Fresnel rim has its own test below.
        fresnel: 0,
        dark: 150,
        rim_width: 3,
        sheen_width: 8,
        hotspot: None,
    };

    #[test]
    fn lighting_follows_the_normal_bright_on_the_lit_side_dark_on_the_shaded_side() {
        let base = Color::hex(0x404858);
        let mut s = Surface::filled(200, 140, base);
        s.canvas().lighting(Rect::new(30, 20, 140, 100), 24, &LIGHT);
        let luma = |x, y| {
            let p = s.get(x, y).unwrap();
            ((p >> 16) & 0xFF) + ((p >> 8) & 0xFF) + (p & 0xFF)
        };
        let flat = luma(100, 70);
        assert!(luma(100, 20) > flat + 40, "top edge catches the light");
        assert!(luma(30, 70) > flat + 20, "left edge catches the light");
        // The upper-left corner arc is lit more than the lower-right one.
        assert!(luma(38, 28) > luma(161, 111), "lit corner is brighter than the shaded one");
        assert!(luma(100, 119) < flat, "bottom edge is shaded darker");
        assert_eq!(luma(100, 70), flat, "the body is untouched");
        assert_eq!(s.get(5, 5).unwrap() & 0xFFFFFF, 0x404858, "outside is untouched");
    }

    #[test]
    fn lighting_is_dimmer_over_a_bright_backdrop() {
        let mut dark = Surface::filled(120, 90, Color::hex(0x202020));
        let mut bright = Surface::filled(120, 90, Color::hex(0xE8E8E8));
        let shape = Rect::new(10, 10, 100, 70);
        dark.canvas().lighting(shape, 14, &LIGHT);
        bright.canvas().lighting(shape, 14, &LIGHT);
        let gain = |s: &Surface, base: i32| (s.get(60, 10).unwrap() & 0xFF) as i32 - base;
        assert!(gain(&dark, 0x20) > gain(&bright, 0xE8) + 20, "{} vs {}", gain(&dark, 0x20), gain(&bright, 0xE8));
    }

    #[test]
    fn a_hotspot_brightens_the_rim_near_it_and_not_far_away() {
        let shape = Rect::new(10, 10, 160, 70);
        let mut near = Surface::filled(180, 90, Color::hex(0x303030));
        let still = Lighting { rim: 0, counter: 0, sheen: 0, fresnel: 0, dark: 0, ..LIGHT };
        let with_spot = Lighting { hotspot: Some(Hotspot { x: 40, y: 10, radius: 30, strength: 220 }), ..still };
        near.canvas().lighting(shape, 16, &with_spot);
        let at = |x, y| near.get(x, y).unwrap() & 0xFF;
        assert!(at(40, 10) > 0x30 + 20, "lit at the hotspot, got {:#x}", at(40, 10));
        assert_eq!(at(140, 10), 0x30, "untouched far from it");
    }

    #[test]
    fn fresnel_keeps_a_narrow_bright_edge_on_every_side() {
        let base = Color::hex(0x303030);
        let mut s = Surface::filled(200, 140, base);
        let light = Lighting { rim: 0, counter: 0, sheen: 0, fresnel: 70, dark: 0, ..LIGHT };
        s.canvas().lighting(Rect::new(30, 20, 140, 100), 24, &light);
        let at = |x, y| (s.get(x, y).unwrap() & 0xFF) as i32;
        assert!(at(100, 119) > 0x30 + 10, "the shaded bottom edge still has a thin rim");
        assert!(at(30, 70) > 0x30 + 10, "the left edge does too");
        assert!(at(169, 70) > 0x30 + 10, "so does the right");
        assert_eq!(at(100, 70), 0x30, "the body is untouched");
        // It is a rim, not a wash: 12 px inside is already back to the body.
        assert_eq!(at(100, 107), 0x30);
    }

    #[test]
    fn a_soft_shadow_fades_outward_and_leaves_the_shape_alone() {
        let mut s = Surface::filled(200, 140, Color::WHITE);
        let shape = Rect::new(50, 30, 100, 60);
        s.canvas().soft_shadow(shape, 14, 24, (0, 8), Color::BLACK.with_alpha(160));
        let v = |x, y| s.get(x, y).unwrap() & 0xFF;
        assert_eq!(v(100, 60), 0xFF, "inside the shape is left for the surface to draw");
        let near = v(100, 92);
        let far = v(100, 104);
        assert!(near < 0xC0, "dark just below the shape, got {near}");
        assert!(far > near, "lighter further away ({far} vs {near})");
        assert_eq!(v(100, 125), 0xFF, "no shadow beyond its blur");
        assert!(v(100, 28) > v(100, 92), "weaker above (offset downward)");
    }

    #[test]
    fn scaled_blit_matches_a_plain_copy_at_unit_scale_and_shrinks_cleanly() {
        let mut src = Surface::new(40, 30);
        src.canvas().fill_rect(Rect::new(0, 0, 40, 30), Color::hex(0x2040C0));
        src.canvas().set(0, 0, Color::TRANSPARENT);
        let mut unit = Surface::filled(60, 50, Color::BLACK);
        unit.canvas().blit_scaled(&src, src.bounds(), Rect::new(10, 10, 40, 30), 255, 0);
        assert_eq!(unit.get(30, 25), Some(0xFF2040C0));
        assert_eq!(unit.get(10, 10), Some(0xFF000000), "a transparent source pixel does not bleed black");
        let mut half = Surface::filled(60, 50, Color::BLACK);
        half.canvas().blit_scaled(&src, src.bounds(), Rect::new(10, 10, 20, 15), 255, 0);
        assert_eq!(half.get(20, 17), Some(0xFF2040C0));
        assert_eq!(half.get(31, 17), Some(0xFF000000), "nothing outside the destination");
        let mut faded = Surface::filled(60, 50, Color::BLACK);
        faded.canvas().blit_scaled(&src, src.bounds(), Rect::new(10, 10, 40, 30), 128, 0);
        let p = faded.get(30, 25).unwrap();
        assert!((p & 0xFF).abs_diff(0x60) <= 2, "half of 0xC0 over black, got {p:#x}");
        let mut none = Surface::filled(60, 50, Color::BLACK);
        none.canvas().blit_scaled(&src, src.bounds(), Rect::new(10, 10, 40, 30), 0, 0);
        assert_eq!(none.get(30, 25), Some(0xFF000000));
        // Degenerate rectangles are ignored rather than dividing by zero.
        none.canvas().blit_scaled(&src, src.bounds(), Rect::new(10, 10, 0, 30), 255, 0);
        // Rounded: the corner pixel of the destination stays the backdrop.
        let mut round = Surface::filled(60, 50, Color::BLACK);
        round.canvas().blit_scaled(&src, src.bounds(), Rect::new(10, 10, 40, 30), 255, 12);
        assert_eq!(round.get(10, 10), Some(0xFF000000));
        assert_eq!(round.get(30, 25), Some(0xFF2040C0));
    }

    #[test]
    fn the_shaped_blit_fades_the_border_and_leaves_the_interior_alone() {
        let src = Surface::filled(100, 80, Color::hex(0x2040C0));
        let mut dst = Surface::filled(120, 100, Color::BLACK);
        let shape = Rect::new(10, 10, 100, 80);
        dst.canvas().blit_shaped(&src, src.bounds(), crate::geom::Point::new(10, 10), shape, 12, 8, 64, (0, 255, 255));
        let blue = |x, y| dst.get(x, y).unwrap() & 0xFF;
        assert_eq!(blue(60, 50), 0xC0, "the interior is the plain surface");
        assert_eq!(blue(10, 10), 0, "the rounded corner leaves the backdrop");
        assert!(blue(10, 50) < 0x40, "the outline pixel is mostly the backdrop, got {:#x}", blue(10, 50));
        assert!(blue(14, 50) > blue(10, 50) && blue(14, 50) < 0xC0, "it ramps up inward");
        assert!(blue(109, 50) < 0x40 && blue(105, 50) > blue(109, 50), "and the right edge fades the same way");
        // Rows above `top_rows` use the top opacity.
        let mut two = Surface::filled(120, 100, Color::BLACK);
        two.canvas().blit_shaped(&src, src.bounds(), crate::geom::Point::new(10, 10), shape, 12, 4, 255, (20, 128, 255));
        assert!((two.get(60, 15).unwrap() & 0xFF).abs_diff(0x60) <= 2);
        assert_eq!(two.get(60, 50).unwrap() & 0xFF, 0xC0);
    }
}
