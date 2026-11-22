//! Frosted glass: a blurred, tinted copy of what is already on the canvas.
//!
//! [`Canvas::frost`] reads the pixels behind a rectangle, averages them into a
//! coarse grid (4 or 8 pixel cells), blurs the grid with a separable box
//! filter (two passes approximate a Gaussian), upsamples it bilinearly, applies
//! a luminance-adaptive tint and writes the result back. Because it samples the
//! canvas, it frosts whatever really is behind the surface: wallpaper, desktop
//! icons or other windows.
//!
//! Two properties matter to a compositor that repaints damaged rectangles:
//!
//! * the grid is anchored at buffer `(0, 0)`, so a pixel's frosted colour does
//!   not depend on which rectangle was being repainted, and partial repaints do
//!   not leave seams;
//! * all work is bounded: the grid lives in a caller-owned [`GlassScratch`]
//!   with a hard size cap, and a blur that would exceed it automatically uses
//!   coarser cells instead of allocating more.
//!
//! This is CPU rendering with integer arithmetic. There is no GPU path.

use alloc::vec::Vec;

use crate::canvas::Canvas;
use crate::color::{Color, div255};
use crate::geom::Rect;
use crate::shape::rounded_coverage;

/// Largest blur grid in cells. 160,000 cells of one `u32` is 640 KiB per
/// buffer, two buffers.
pub const MAX_CELLS: usize = 160_000;

/// How a surface is frosted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlassParams {
    /// Cell size is `1 << shift` pixels (2 = 4 px, 3 = 8 px).
    pub shift: u32,
    /// Box radius in cells for each pass.
    pub radius: i32,
    /// Number of box passes (2 approximates a Gaussian).
    pub passes: u32,
    /// Tint colour; its alpha is the base tint strength.
    pub tint: Color,
    /// Extra tint alpha per unit of backdrop luminance above 96, in 1/256.
    /// Brighter backdrops get a stronger tint so text stays readable.
    pub adapt: u8,
    /// The adaptive tint never exceeds this alpha.
    pub max_tint: u8,
    /// Colour saturation of the frosted backdrop, 256 = unchanged.
    pub saturation: u16,
    /// Contrast of the frosted backdrop around mid-grey, 256 = unchanged.
    /// The effective value also follows the backdrop luminance a little, so a
    /// dark backdrop keeps its colour without turning muddy and a bright one
    /// does not wash the tint out.
    pub contrast: u16,
}

impl GlassParams {
    /// Pixels the blur reaches beyond the rectangle it frosts. A caller that
    /// repaints damaged rectangles must make this much of the surrounding
    /// scene readable for the result to be exact.
    pub const fn reach(&self) -> i32 {
        (self.radius * self.passes as i32 + 2) << self.shift
    }
}

/// Largest number of per-pixel records the refractive pass keeps for one
/// surface (see [`crate::liquid`]). 4 bytes each, so 768 KiB at most.
pub const MAX_BAND: usize = 196_608;

/// Reusable grid memory for [`Canvas::frost`] and [`Canvas::liquid`].
#[derive(Default)]
pub struct GlassScratch {
    pub(crate) a: Vec<u32>,
    pub(crate) b: Vec<u32>,
    /// Per-pixel results of the refracting rim, kept apart from the canvas so
    /// the lens always reads untouched backdrop pixels.
    pub(crate) band: Vec<u32>,
}

impl GlassScratch {
    pub const fn new() -> Self {
        Self { a: Vec::new(), b: Vec::new(), band: Vec::new() }
    }

    /// Bytes currently held.
    pub fn bytes(&self) -> usize {
        (self.a.capacity() + self.b.capacity() + self.band.capacity()) * 4
    }

    /// Frees the buffers (e.g. when switching to a lighter quality tier).
    pub fn release(&mut self) {
        self.a = Vec::new();
        self.b = Vec::new();
        self.band = Vec::new();
    }

    fn prepare(&mut self, cells: usize) -> bool {
        for buffer in [&mut self.a, &mut self.b] {
            buffer.clear();
            if buffer.try_reserve(cells).is_err() {
                return false;
            }
            buffer.resize(cells, 0);
        }
        true
    }

    /// Makes room for `records` band entries. Returns false when the memory
    /// cannot be had, in which case the caller falls back to plain frost.
    #[allow(dead_code)]
    pub(crate) fn prepare_band(&mut self, records: usize) -> bool {
        self.band.clear();
        records <= MAX_BAND && self.band.try_reserve(records).is_ok()
    }
}

#[inline]
pub(crate) fn channels(p: u32) -> (u32, u32, u32) {
    ((p >> 16) & 0xFF, (p >> 8) & 0xFF, p & 0xFF)
}

#[inline]
pub(crate) fn pack(r: u32, g: u32, b: u32) -> u32 {
    r << 16 | g << 8 | b
}

/// Placement of the blurred backdrop grid built by [`build_grid`]: its cell
/// size is `1 << shift` pixels and cell `(0, 0)` covers buffer pixel
/// `(cx0 << shift, cy0 << shift)`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Grid {
    pub shift: u32,
    pub cx0: i32,
    pub cy0: i32,
    pub gw: usize,
    pub gh: usize,
    /// Offset from buffer space to the space the cells are phased on. Zero when
    /// drawing straight to the screen; an offscreen glass body passes its own
    /// origin, so it blurs exactly the cells the screen would.
    pub phase: (i32, i32),
}

/// Samples the backdrop below `dest` into a coarse grid, blurs it and applies
/// the saturation and adaptive tint of `params`; the finished grid is left in
/// `scratch.a`. `readable` is the part of the buffer that may be sampled.
pub(crate) fn build_grid(
    pixels: &[u32],
    stride: usize,
    dest: Rect,
    readable: Rect,
    params: &GlassParams,
    scratch: &mut GlassScratch,
    phase: (i32, i32),
) -> Option<Grid> {
    let reach_cells = params.radius * params.passes as i32 + 1;
    let (px, py) = phase;

    // Pick the finest grid that fits the memory cap.
    let mut shift = params.shift;
    let (mut cx0, mut cy0, mut gw, mut gh);
    loop {
        cx0 = ((dest.x - px) >> shift) - reach_cells;
        cy0 = ((dest.y - py) >> shift) - reach_cells;
        let cx1 = ((dest.right() - 1 - px) >> shift) + reach_cells + 1;
        let cy1 = ((dest.bottom() - 1 - py) >> shift) + reach_cells + 1;
        gw = (cx1 - cx0) as usize;
        gh = (cy1 - cy0) as usize;
        if gw * gh <= MAX_CELLS || shift >= 6 {
            break;
        }
        shift += 1;
    }
    if gw * gh > MAX_CELLS || !scratch.prepare(gw * gh) {
        return None;
    }

    // 1. Average the backdrop into cells (every second pixel).
    let step = 2;
    for gy in 0..gh {
        let py0 = (((cy0 + gy as i32) << shift) + py).clamp(readable.y, readable.bottom() - 1);
        let py1 = ((((cy0 + gy as i32 + 1) << shift) - 1) + py).clamp(py0, readable.bottom() - 1);
        for gx in 0..gw {
            let px0 = (((cx0 + gx as i32) << shift) + px).clamp(readable.x, readable.right() - 1);
            let px1 = ((((cx0 + gx as i32 + 1) << shift) - 1) + px).clamp(px0, readable.right() - 1);
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            let mut y = py0;
            while y <= py1 {
                let row = y as usize * stride;
                let mut x = px0;
                while x <= px1 {
                    let (pr, pg, pb) = channels(pixels[row + x as usize]);
                    r += pr;
                    g += pg;
                    b += pb;
                    n += 1;
                    x += step;
                }
                y += step;
            }
            scratch.a[gy * gw + gx] = pack(r / n, g / n, b / n);
        }
    }

    // 2. Blur the grid: horizontal then vertical, `passes` times.
    if params.radius > 0 {
        for _ in 0..params.passes {
            box_blur(&scratch.a, &mut scratch.b, gw, gh, params.radius, true);
            box_blur(&scratch.b, &mut scratch.a, gw, gh, params.radius, false);
        }
    }

    // 3. Saturate and tint at grid resolution: the colour of a cell is final
    // before it is spread over 16 or 64 pixels, so the per-pixel loop that
    // follows is only an interpolation.
    for cell_color in scratch.a[..gw * gh].iter_mut() {
        let (r, g, b) = channels(*cell_color);
        let (r, g, b) = treat(r, g, b, params, 255);
        *cell_color = pack(r, g, b);
    }
    Some(Grid { shift, cx0, cy0, gw, gh, phase })
}

/// Saturation and luminance-adaptive tint of one colour. `clarity` (0-255)
/// scales how much of the tint is kept: the refracting rim of a surface is
/// clearer than its body.
#[inline]
pub(crate) fn treat(mut r: u32, mut g: u32, mut b: u32, params: &GlassParams, clarity: u32) -> (u32, u32, u32) {
    let luma = (r * 77 + g * 150 + b * 29) >> 8;
    // Contrast is applied around mid-grey before saturation. It is nudged by
    // the backdrop's distance from mid-grey (the same `adapt` that strengthens
    // the tint over bright content), so the result is not a fixed opacity or a
    // fixed curve. The range stays deliberately small: glass must not posterise
    // the content behind it.
    let adapt_contrast = ((luma as i32 - 128) * params.adapt as i32) >> 11;
    let contrast = (params.contrast as i32 + adapt_contrast).clamp(128, 384);
    if contrast != 256 {
        let curve = |c: u32| (((c as i32 - 128) * contrast >> 8) + 128).clamp(0, 255) as u32;
        r = curve(r);
        g = curve(g);
        b = curve(b);
    }
    if params.saturation != 256 {
        let s = params.saturation as i32;
        let boost = |c: u32| (luma as i32 + (((c as i32 - luma as i32) * s) >> 8)).clamp(0, 255) as u32;
        r = boost(r);
        g = boost(g);
        b = boost(b);
    }
    let base = params.tint.a() as u32;
    let ta = (base + ((luma.saturating_sub(96) * params.adapt as u32) >> 8)).min(params.max_tint as u32).min(255);
    let ta = if clarity >= 255 { ta } else { ta * clarity / 255 };
    let ia = 255 - ta;
    (
        div255(r * ia + params.tint.r() as u32 * ta),
        div255(g * ia + params.tint.g() as u32 * ta),
        div255(b * ia + params.tint.b() as u32 * ta),
    )
}

/// Blurs `src` into `dst` along rows (`horizontal`) or columns with a box of
/// `radius` cells, clamping at the edges.
fn box_blur(src: &[u32], dst: &mut [u32], w: usize, h: usize, radius: i32, horizontal: bool) {
    let (lines, len, step_line, step_cell) = if horizontal { (h, w, w, 1) } else { (w, h, 1, w) };
    let window = (2 * radius + 1) as u32;
    for line in 0..lines {
        let base = line * step_line;
        let at = |i: i32| -> (u32, u32, u32) {
            let i = i.clamp(0, len as i32 - 1) as usize;
            channels(src[base + i * step_cell])
        };
        let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
        for k in -radius..=radius {
            let (pr, pg, pb) = at(k);
            r += pr;
            g += pg;
            b += pb;
        }
        for i in 0..len as i32 {
            dst[base + i as usize * step_cell] = pack(r / window, g / window, b / window);
            let (ar, ag, ab) = at(i + radius + 1);
            let (sr, sg, sb) = at(i - radius);
            r = r + ar - sr;
            g = g + ag - sg;
            b = b + ab - sb;
        }
    }
}

impl Canvas<'_> {
    /// Replaces `rect` (local coordinates) with a frosted copy of its current
    /// contents. `read` is the part of the canvas whose pixels may be sampled
    /// (local coordinates); pass the rectangle being repainted, grown by
    /// `params.reach()`, so that nothing stale is blurred in. `corner` rounds
    /// the shape's corners, blending the glass into what is underneath.
    /// Writes are limited to the canvas clip.
    pub fn frost(&mut self, rect: Rect, corner: i32, params: &GlassParams, scratch: &mut GlassScratch, read: Rect) {
        let (stride, origin, clip, buf_w, buf_h) = self.raw_geometry();
        let dest = rect.translate(origin.x, origin.y).intersection(&clip);
        let readable = read.translate(origin.x, origin.y).intersection(&Rect::new(0, 0, buf_w, buf_h));
        if dest.is_empty() || readable.is_empty() {
            return;
        }
        let shape = rect.translate(origin.x, origin.y);
        let pixels = self.raw_pixels();
        // Straight onto the buffer, so the cells are phased on its own origin.
        let Some(Grid { shift, cx0, cy0, gw, gh, .. }) = build_grid(pixels, stride, dest, readable, params, scratch, (0, 0)) else {
            return;
        };
        let cell = 1i32 << shift;

        // Upsample bilinearly and write. Each destination row first blends the
        // two grid rows it lies between (into `scratch.b`), then every pixel
        // blends two entries of that row. Colours are blended two channels at a
        // time (red and blue together, green alone).
        let half = cell / 2;
        let corner_r = corner.clamp(0, shape.w.min(shape.h) / 2);
        let (grid, row) = (&scratch.a, &mut scratch.b);
        for y in dest.y..dest.bottom() {
            let v = ((y - half) << 8) >> shift;
            let j = (v >> 8) - cy0;
            let fy = (v & 255) as u32;
            let j0 = j.clamp(0, gh as i32 - 1) as usize;
            let j1 = (j + 1).clamp(0, gh as i32 - 1) as usize;
            for gx in 0..gw {
                row[gx] = lerp_packed(grid[j0 * gw + gx], grid[j1 * gw + gx], fy);
            }
            let in_corner_y = corner_r > 0 && (y < shape.y + corner_r || y >= shape.bottom() - corner_r);
            let out_row = y as usize * stride;
            for x in dest.x..dest.right() {
                let u = ((x - half) << 8) >> shift;
                let i = (u >> 8) - cx0;
                let fx = (u & 255) as u32;
                let i0 = i.clamp(0, gw as i32 - 1) as usize;
                let i1 = (i + 1).clamp(0, gw as i32 - 1) as usize;
                let frosted = lerp_packed(row[i0], row[i1], fx);
                let index = out_row + x as usize;
                let in_corner_x = x < shape.x + corner_r || x >= shape.right() - corner_r;
                pixels[index] = if in_corner_y && in_corner_x {
                    let cov = rounded_coverage(shape, corner_r, x, y);
                    let (nr, ng, nb) = channels(frosted);
                    let (or, og, ob) = channels(pixels[index]);
                    let mix = |new: u32, prev: u32| div255(new * cov + prev * (255 - cov));
                    0xFF00_0000 | pack(mix(nr, or), mix(ng, og), mix(nb, ob))
                } else {
                    0xFF00_0000 | frosted
                };
            }
        }
    }
}

/// Blends two `0x00RRGGBB` colours: `a * (256 - f) + b * f`, shifted back.
#[inline]
pub(crate) fn lerp_packed(a: u32, b: u32, f: u32) -> u32 {
    let rb = ((a & 0x00FF_00FF) * (256 - f) + (b & 0x00FF_00FF) * f) >> 8 & 0x00FF_00FF;
    let g = ((a & 0x0000_FF00) * (256 - f) + (b & 0x0000_FF00) * f) >> 8 & 0x0000_FF00;
    rb | g
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::Surface;

    const PARAMS: GlassParams =
        GlassParams { shift: 2, radius: 2, passes: 2, tint: Color::rgba(0, 0, 0, 0), adapt: 0, max_tint: 0, saturation: 256, contrast: 256 };

    fn checker(w: i32, h: i32) -> Surface {
        let mut s = Surface::new(w, h);
        for y in 0..h {
            for x in 0..w {
                s.pixels_mut()[(y * w + x) as usize] = if (x / 2 + y / 2) % 2 == 0 { 0xFFFF_FFFF } else { 0xFF00_0000 };
            }
        }
        s
    }

    fn variance(s: &Surface, r: Rect) -> u64 {
        let mut values = Vec::new();
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                values.push((s.get(x, y).unwrap() & 0xFF) as i64);
            }
        }
        let mean = values.iter().sum::<i64>() / values.len() as i64;
        (values.iter().map(|v| (v - mean) * (v - mean)).sum::<i64>() / values.len() as i64) as u64
    }

    #[test]
    fn a_flat_backdrop_stays_flat() {
        let mut s = Surface::filled(120, 90, Color::hex(0x336699));
        let mut scratch = GlassScratch::new();
        let full = Rect::new(0, 0, 120, 90);
        s.canvas().frost(Rect::new(10, 10, 80, 60), 0, &PARAMS, &mut scratch, full);
        for y in 10..70 {
            for x in 10..90 {
                assert_eq!(s.get(x, y).unwrap() & 0xFFFFFF, 0x336699, "({x},{y})");
            }
        }
    }

    #[test]
    fn detail_is_removed_and_the_mean_is_kept() {
        let mut s = checker(160, 120);
        let before = variance(&s, Rect::new(40, 30, 80, 60));
        let mut scratch = GlassScratch::new();
        s.canvas().frost(Rect::new(20, 20, 120, 80), 0, &PARAMS, &mut scratch, Rect::new(0, 0, 160, 120));
        let after = variance(&s, Rect::new(40, 30, 80, 60));
        assert!(before > 10_000 && after < before / 100, "variance {before} -> {after}");
        let mid = s.get(80, 60).unwrap() & 0xFF;
        assert!((110..=145).contains(&mid), "average grey, got {mid}");
    }

    #[test]
    fn the_result_does_not_depend_on_which_rectangle_is_repainted() {
        let source = checker(200, 160);
        let mut whole = Surface::new(200, 160);
        whole.pixels_mut().copy_from_slice(source.pixels());
        let mut pieces = Surface::new(200, 160);
        pieces.pixels_mut().copy_from_slice(source.pixels());
        let mut scratch = GlassScratch::new();
        let target = Rect::new(30, 25, 130, 100);
        let full = Rect::new(0, 0, 200, 160);
        whole.canvas().frost(target, 0, &PARAMS, &mut scratch, full);
        // The same area repainted in odd-sized pieces. As in the compositor, each
        // repaint starts from a freshly drawn scene, may only read its own piece
        // grown by the reach, and only the piece itself is kept.
        let reach = PARAMS.reach();
        for piece in [Rect::new(30, 25, 37, 41), Rect::new(67, 25, 93, 41), Rect::new(30, 66, 130, 59)] {
            let mut scene = Surface::new(200, 160);
            scene.pixels_mut().copy_from_slice(source.pixels());
            let read = piece.outset(reach).intersection(&full);
            {
                let mut canvas = scene.canvas();
                let mut view = canvas.clipped(piece);
                view.frost(target, 0, &PARAMS, &mut scratch, read);
            }
            for y in piece.y..piece.bottom() {
                for x in piece.x..piece.right() {
                    pieces.pixels_mut()[(y * 200 + x) as usize] = scene.get(x, y).unwrap();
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
    fn tint_darkens_in_proportion_and_bright_backdrops_get_more() {
        let params = GlassParams { tint: Color::rgba(0, 0, 0, 100), adapt: 200, max_tint: 220, ..PARAMS };
        let mut dark = Surface::filled(80, 60, Color::hex(0x202020));
        let mut bright = Surface::filled(80, 60, Color::hex(0xF0F0F0));
        let mut scratch = GlassScratch::new();
        let full = Rect::new(0, 0, 80, 60);
        dark.canvas().frost(full, 0, &params, &mut scratch, full);
        bright.canvas().frost(full, 0, &params, &mut scratch, full);
        let d = dark.get(40, 30).unwrap() & 0xFF;
        let b = bright.get(40, 30).unwrap() & 0xFF;
        assert!(d < 0x20 && d > 0x10, "dark backdrop: {d:#x}");
        // Without adaptation a 0xF0 backdrop under alpha 100 would be about 0x92.
        assert!(b < 0x80, "bright backdrop is tinted harder: {b:#x}");
    }

    #[test]
    fn contrast_follows_luminance_and_keeps_the_tint_transparent() {
        let params = GlassParams { contrast: 320, adapt: 128, ..PARAMS };
        let dark = treat(70, 70, 70, &params, 255).0;
        let light = treat(190, 190, 190, &params, 255).0;
        assert!(dark < 70, "dark content is pushed darker, got {dark}");
        assert!(light > 190, "bright content is pushed brighter, got {light}");
        // At the neutral setting the same colours are unchanged.
        assert_eq!(treat(70, 70, 70, &PARAMS, 255).0, 70);
    }

    #[test]
    fn rounded_corners_blend_into_the_backdrop_and_the_outside_is_untouched() {
        let mut s = Surface::filled(100, 80, Color::hex(0xFF0000));
        let params = GlassParams { tint: Color::rgba(0, 0, 255, 255), max_tint: 255, ..PARAMS };
        let mut scratch = GlassScratch::new();
        let full = Rect::new(0, 0, 100, 80);
        s.canvas().frost(Rect::new(10, 10, 60, 40), 12, &params, &mut scratch, full);
        assert_eq!(s.get(10, 10).unwrap() & 0xFFFFFF, 0xFF0000, "the corner pixel keeps the backdrop");
        assert_eq!(s.get(40, 30).unwrap() & 0xFFFFFF, 0x0000FF, "the interior is glass");
        assert_eq!(s.get(5, 5).unwrap() & 0xFFFFFF, 0xFF0000, "outside the shape nothing changes");
    }

    #[test]
    fn shapes_at_and_beyond_the_buffer_edge_do_not_overrun() {
        let mut s = checker(64, 48);
        let mut scratch = GlassScratch::new();
        let full = Rect::new(0, 0, 64, 48);
        s.canvas().frost(Rect::new(-20, -20, 200, 200), 10, &PARAMS, &mut scratch, full);
        s.canvas().frost(Rect::new(50, 40, 30, 30), 6, &PARAMS, &mut scratch, Rect::new(-100, -100, 400, 400));
    }

    #[test]
    fn a_huge_area_falls_back_to_coarser_cells_within_the_memory_cap() {
        let mut s = Surface::filled(1920, 1080, Color::hex(0x445566));
        let mut scratch = GlassScratch::new();
        let full = Rect::new(0, 0, 1920, 1080);
        s.canvas().frost(full, 0, &PARAMS, &mut scratch, full);
        assert!(scratch.bytes() <= 2 * MAX_CELLS * 4 + 4096, "{} bytes", scratch.bytes());
        assert_eq!(s.get(900, 500).unwrap() & 0xFFFFFF, 0x445566);
    }
}
