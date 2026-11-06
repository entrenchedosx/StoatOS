//! Anti-aliased shapes: rounded rectangles, circles, thick lines, polygons.
//!
//! Coverage is computed with integer arithmetic only. Circles and rounded
//! corners use a signed-distance estimate in 1/16 pixel units; polygons use
//! 8 vertical sub-scanlines with exact horizontal coverage.

use alloc::vec;
use alloc::vec::Vec;

use crate::canvas::{Canvas, Paint};
use crate::color::{Color, isqrt};
use crate::geom::{Point, Rect};

/// Fixed-point scale for shape coordinates: 1/16 pixel.
const FX16: i32 = 16;
/// Fixed-point scale for polygon vertices: 1/256 pixel.
pub const POLY_ONE: i32 = 256;
const SUBSAMPLES: i32 = 8;

/// Converts whole pixels to polygon fixed point.
pub const fn px(v: i32) -> i32 {
    v * POLY_ONE
}

/// Coverage (0-255) of a disc of radius `r16` (1/16 px) at a pixel whose
/// centre is `(dx16, dy16)` away from the disc centre.
#[inline]
fn disc_coverage(dx16: i32, dy16: i32, r16: i32) -> u32 {
    let d2 = (dx16 as i64) * (dx16 as i64) + (dy16 as i64) * (dy16 as i64);
    // Quick rejects keep the square root off the hot path.
    let inner = (r16 - FX16).max(0) as i64;
    if d2 <= inner * inner {
        return 255;
    }
    let outer = (r16 + FX16) as i64;
    if d2 >= outer * outer {
        return 0;
    }
    let d = isqrt(d2 as u64) as i32;
    let c16 = (r16 - d + FX16 / 2).clamp(0, FX16);
    (c16 * 255 / FX16) as u32
}

/// Coverage of a rounded rectangle at pixel `(x, y)`.
fn rounded_coverage(rect: Rect, radius: i32, x: i32, y: i32) -> u32 {
    if x < rect.x || y < rect.y || x >= rect.right() || y >= rect.bottom() {
        return 0;
    }
    let r = radius;
    // Corner centre in 1/16 px, relative to which we measure the pixel centre.
    let cx = if x < rect.x + r {
        Some((rect.x + r) * FX16)
    } else if x >= rect.right() - r {
        Some((rect.right() - r) * FX16)
    } else {
        None
    };
    let cy = if y < rect.y + r {
        Some((rect.y + r) * FX16)
    } else if y >= rect.bottom() - r {
        Some((rect.bottom() - r) * FX16)
    } else {
        None
    };
    match (cx, cy) {
        (Some(cx), Some(cy)) => disc_coverage(x * FX16 + FX16 / 2 - cx, y * FX16 + FX16 / 2 - cy, r * FX16),
        _ => 255,
    }
}

impl Canvas<'_> {
    /// Fills a rounded rectangle with anti-aliased corners.
    pub fn fill_rounded_rect(&mut self, rect: Rect, radius: i32, paint: impl Into<Paint>) {
        let paint = paint.into();
        let r = radius.clamp(0, rect.w.min(rect.h) / 2);
        if r == 0 {
            self.fill_rect_paint(rect, paint);
            return;
        }
        let vis = self.visible_local_rect(rect);
        if vis.is_empty() {
            return;
        }
        for y in vis.y..vis.bottom() {
            let color = paint.at(y - rect.y, rect.h);
            let in_corner_band = y < rect.y + r || y >= rect.bottom() - r;
            if !in_corner_band {
                self.fill_rect(Rect::new(vis.x, y, vis.w, 1), color);
                continue;
            }
            // Solid middle, anti-aliased ends.
            let solid = Rect::from_ltrb(rect.x + r, y, rect.right() - r, y + 1).intersection(&vis);
            self.fill_rect(solid, color);
            for x in (vis.x..rect.x + r).chain((rect.right() - r).max(vis.x)..vis.right()) {
                let cov = rounded_coverage(rect, r, x, y);
                self.put_coverage(x, y, color, cov);
            }
        }
    }

    /// Strokes a rounded rectangle; the outline lies inside `rect`.
    pub fn stroke_rounded_rect(&mut self, rect: Rect, radius: i32, thickness: i32, color: Color) {
        let t = thickness.clamp(1, rect.w.min(rect.h) / 2);
        let r = radius.clamp(0, rect.w.min(rect.h) / 2);
        let inner = rect.inset(t);
        let inner_r = (r - t).max(0);
        let vis = self.visible_local_rect(rect);
        let band = r.max(t);
        for y in vis.y..vis.bottom() {
            let full_row = y < rect.y + band || y >= rect.bottom() - band;
            let xs: [(i32, i32); 2] = if full_row {
                [(vis.x, vis.right()), (0, 0)]
            } else {
                [(vis.x, (rect.x + t).min(vis.right())), ((rect.right() - t).max(vis.x), vis.right())]
            };
            for (x0, x1) in xs {
                for x in x0..x1 {
                    let outer = rounded_coverage(rect, r, x, y);
                    let hole = rounded_coverage(inner, inner_r, x, y);
                    let cov = outer.saturating_sub(hole);
                    self.put_coverage(x, y, color, cov);
                }
            }
        }
    }

    /// Rounds the corners of a fully drawn window: pixels outside the rounded
    /// rectangle become transparent and edge pixels get partial alpha. The
    /// alpha is *set* (not multiplied), so applying it repeatedly is harmless.
    pub fn mask_rounded_corners(&mut self, rect: Rect, radius: i32) {
        let r = radius.clamp(0, rect.w.min(rect.h) / 2);
        if r == 0 {
            return;
        }
        let corners = [
            Rect::new(rect.x, rect.y, r, r),
            Rect::new(rect.right() - r, rect.y, r, r),
            Rect::new(rect.x, rect.bottom() - r, r, r),
            Rect::new(rect.right() - r, rect.bottom() - r, r, r),
        ];
        for corner in corners {
            let vis = self.visible_local_rect(corner);
            for y in vis.y..vis.bottom() {
                for x in vis.x..vis.right() {
                    let coverage = rounded_coverage(rect, r, x, y);
                    if let Some(old) = self.pixel(x, y) {
                        self.set(x, y, Color((old & 0x00FF_FFFF) | coverage << 24));
                    }
                }
            }
        }
    }

    /// Local-space version of [`Canvas::visible`].
    fn visible_local_rect(&self, local: Rect) -> Rect {
        local.intersection(&self.visible_local())
    }

    /// Fills a disc. `cx16`, `cy16` and `r16` are in 1/16 pixel units, where
    /// pixel `(x, y)`'s centre is at `(x*16 + 8, y*16 + 8)`.
    pub fn fill_circle_fx(&mut self, cx16: i32, cy16: i32, r16: i32, color: Color) {
        let bounds = Rect::from_ltrb(
            (cx16 - r16 - FX16) .div_euclid(FX16),
            (cy16 - r16 - FX16).div_euclid(FX16),
            (cx16 + r16 + FX16).div_euclid(FX16) + 1,
            (cy16 + r16 + FX16).div_euclid(FX16) + 1,
        );
        let vis = self.visible_local_rect(bounds);
        for y in vis.y..vis.bottom() {
            for x in vis.x..vis.right() {
                let cov = disc_coverage(x * FX16 + FX16 / 2 - cx16, y * FX16 + FX16 / 2 - cy16, r16);
                self.put_coverage(x, y, color, cov);
            }
        }
    }

    /// Fills a disc centred on pixel `(cx, cy)` with radius `r` pixels.
    pub fn fill_circle(&mut self, cx: i32, cy: i32, r: i32, color: Color) {
        self.fill_circle_fx(cx * FX16 + FX16 / 2, cy * FX16 + FX16 / 2, r * FX16, color);
    }

    /// Strokes a circle ring of `thickness16` (1/16 px) inside radius `r16`.
    pub fn stroke_circle_fx(&mut self, cx16: i32, cy16: i32, r16: i32, thickness16: i32, color: Color) {
        let bounds = Rect::from_ltrb(
            (cx16 - r16 - FX16).div_euclid(FX16),
            (cy16 - r16 - FX16).div_euclid(FX16),
            (cx16 + r16 + FX16).div_euclid(FX16) + 1,
            (cy16 + r16 + FX16).div_euclid(FX16) + 1,
        );
        let vis = self.visible_local_rect(bounds);
        let inner = (r16 - thickness16).max(0);
        for y in vis.y..vis.bottom() {
            for x in vis.x..vis.right() {
                let (dx, dy) = (x * FX16 + FX16 / 2 - cx16, y * FX16 + FX16 / 2 - cy16);
                let cov = disc_coverage(dx, dy, r16).saturating_sub(disc_coverage(dx, dy, inner));
                self.put_coverage(x, y, color, cov);
            }
        }
    }

    /// Fills a polygon (even-odd rule) with anti-aliasing. Vertices are in
    /// polygon fixed point ([`px`], 1/256 pixel), local coordinates.
    pub fn fill_polygon(&mut self, points: &[(i32, i32)], color: Color) {
        let n = points.len();
        if n < 3 {
            return;
        }
        // Edges as (x0, y0, x1, y1) with y0 < y1; horizontal edges never cross a sample line.
        let mut edges: Vec<(i32, i32, i32, i32)> = Vec::with_capacity(n);
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
        for i in 0..n {
            let (a, b) = (points[i], points[(i + 1) % n]);
            min_x = min_x.min(a.0);
            max_x = max_x.max(a.0);
            min_y = min_y.min(a.1);
            max_y = max_y.max(a.1);
            if a.1 == b.1 {
                continue;
            }
            edges.push(if a.1 < b.1 { (a.0, a.1, b.0, b.1) } else { (b.0, b.1, a.0, a.1) });
        }
        let bounds = Rect::from_ltrb(
            min_x.div_euclid(POLY_ONE),
            min_y.div_euclid(POLY_ONE),
            (max_x + POLY_ONE - 1).div_euclid(POLY_ONE),
            (max_y + POLY_ONE - 1).div_euclid(POLY_ONE),
        );
        let vis = self.visible_local_rect(bounds);
        if vis.is_empty() {
            return;
        }

        let mut acc = vec![0u32; vis.w as usize];
        let mut crossings: Vec<i32> = Vec::with_capacity(8);
        for y in vis.y..vis.bottom() {
            acc.iter_mut().for_each(|a| *a = 0);
            let mut any = false;
            for s in 0..SUBSAMPLES {
                let sample_y = y * POLY_ONE + (2 * s + 1) * POLY_ONE / (2 * SUBSAMPLES);
                crossings.clear();
                for &(x0, y0, x1, y1) in &edges {
                    if sample_y >= y0 && sample_y < y1 {
                        let x = x0 as i64 + (sample_y - y0) as i64 * (x1 - x0) as i64 / (y1 - y0) as i64;
                        crossings.push(x as i32);
                    }
                }
                crossings.sort_unstable();
                for pair in crossings.chunks_exact(2) {
                    // Clip the span to the visible columns, in 1/256 px.
                    let xa = pair[0].max(vis.x * POLY_ONE);
                    let xb = pair[1].min(vis.right() * POLY_ONE);
                    if xb <= xa {
                        continue;
                    }
                    any = true;
                    let first = xa.div_euclid(POLY_ONE);
                    let last = (xb - 1).div_euclid(POLY_ONE);
                    let idx = |px: i32| (px - vis.x) as usize;
                    if first == last {
                        acc[idx(first)] += (xb - xa) as u32;
                    } else {
                        acc[idx(first)] += ((first + 1) * POLY_ONE - xa) as u32;
                        for p in first + 1..last {
                            acc[idx(p)] += POLY_ONE as u32;
                        }
                        acc[idx(last)] += (xb - last * POLY_ONE) as u32;
                    }
                }
            }
            if !any {
                continue;
            }
            for (i, &a) in acc.iter().enumerate() {
                if a != 0 {
                    // a is out of 256 * SUBSAMPLES.
                    let cov = (a * 255 / (POLY_ONE as u32 * SUBSAMPLES as u32)).min(255);
                    self.put_coverage(vis.x + i as i32, y, color, cov);
                }
            }
        }
    }

    /// Draws a line of the given `width` (polygon fixed point) between two
    /// points (also polygon fixed point). With `round_caps` the ends are
    /// semicircles; otherwise they are cut square at the endpoints.
    pub fn stroke_line_fx(&mut self, a: (i32, i32), b: (i32, i32), width: i32, round_caps: bool, color: Color) {
        let (dx, dy) = ((b.0 - a.0) as i64, (b.1 - a.1) as i64);
        let len = isqrt((dx * dx + dy * dy) as u64) as i64;
        let half = (width / 2) as i64;
        if len == 0 {
            if round_caps {
                self.fill_circle_fx(a.0 / 16, a.1 / 16, (width / 2) / 16, color);
            }
            return;
        }
        // Perpendicular offset of half the width.
        let (nx, ny) = ((-dy * half / len) as i32, (dx * half / len) as i32);
        let quad = [(a.0 + nx, a.1 + ny), (b.0 + nx, b.1 + ny), (b.0 - nx, b.1 - ny), (a.0 - nx, a.1 - ny)];
        self.fill_polygon(&quad, color);
        if round_caps {
            // Polygon fixed point is 256/px, circle fixed point 16/px.
            for p in [a, b] {
                self.fill_circle_fx(p.0 / 16, p.1 / 16, (width / 2) / 16, color);
            }
        }
    }

    /// Strokes an arc of a circle centred on pixel `(cx, cy)`. Angles are in
    /// degrees, clockwise from 3 o'clock; the arc runs from `start` to `end`
    /// (both inclusive) with round ends.
    pub fn stroke_arc(&mut self, cx: i32, cy: i32, radius: i32, start: i32, end: i32, width_px: i32, color: Color) {
        let centre = (cx * POLY_ONE + POLY_ONE / 2, cy * POLY_ONE + POLY_ONE / 2);
        let r = radius * POLY_ONE;
        let steps = ((end - start).abs() / 8).max(1);
        let mut prev = crate::trig::polar(centre.0, centre.1, r, start);
        for i in 1..=steps {
            let angle = start + (end - start) * i / steps;
            let next = crate::trig::polar(centre.0, centre.1, r, angle);
            self.stroke_line_fx(prev, next, width_px * POLY_ONE, true, color);
            prev = next;
        }
    }

    /// Draws a line between whole-pixel points with a width in pixels.
    pub fn stroke_line(&mut self, a: Point, b: Point, width_px: i32, color: Color) {
        // Pixel centres, so a 1px horizontal line covers exactly one row.
        let c = |v: i32| v * POLY_ONE + POLY_ONE / 2;
        self.stroke_line_fx((c(a.x), c(a.y)), (c(b.x), c(b.y)), width_px * POLY_ONE, true, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::Surface;

    const WHITE: Color = Color::WHITE;

    fn lum(s: &Surface, x: i32, y: i32) -> u8 {
        Color(s.get(x, y).unwrap()).r()
    }

    fn total_coverage(s: &Surface) -> u32 {
        s.pixels().iter().map(|&p| Color(p).r() as u32).sum::<u32>()
    }

    #[test]
    fn rounded_rect_interior_edges_and_corners() {
        let mut s = Surface::filled(40, 40, Color::BLACK);
        s.canvas().fill_rounded_rect(Rect::new(5, 5, 30, 30), 8, WHITE);
        assert_eq!(lum(&s, 20, 20), 255, "centre is solid");
        assert_eq!(lum(&s, 20, 5), 255, "top edge between corners is solid");
        assert_eq!(lum(&s, 5, 20), 255, "left edge between corners is solid");
        assert_eq!(lum(&s, 5, 5), 0, "the very corner pixel is cut away");
        assert_eq!(lum(&s, 4, 20), 0, "outside stays black");
        // Corner arc pixels exist with intermediate coverage.
        let mut partial = 0;
        for y in 5..13 {
            for x in 5..13 {
                let v = lum(&s, x, y);
                if v > 0 && v < 255 {
                    partial += 1;
                }
            }
        }
        assert!(partial >= 6, "expected an anti-aliased arc, found {partial} partial pixels");
    }

    #[test]
    fn rounded_rect_is_symmetric() {
        let mut s = Surface::filled(32, 32, Color::BLACK);
        s.canvas().fill_rounded_rect(Rect::new(2, 2, 28, 28), 9, WHITE);
        for y in 0..32 {
            for x in 0..32 {
                assert_eq!(lum(&s, x, y), lum(&s, 31 - x, y), "mirror x at ({x},{y})");
                assert_eq!(lum(&s, x, y), lum(&s, x, 31 - y), "mirror y at ({x},{y})");
            }
        }
    }

    #[test]
    fn radius_is_clamped_and_zero_is_a_plain_rect() {
        let mut a = Surface::filled(20, 20, Color::BLACK);
        a.canvas().fill_rounded_rect(Rect::new(0, 0, 20, 20), 0, WHITE);
        assert_eq!(total_coverage(&a), 20 * 20 * 255);
        let mut b = Surface::filled(10, 10, Color::BLACK);
        b.canvas().fill_rounded_rect(Rect::new(0, 0, 10, 10), 100, WHITE); // clamps to a circle
        assert_eq!(lum(&b, 0, 0), 0);
        assert_eq!(lum(&b, 5, 5), 255);
    }

    #[test]
    fn stroke_rounded_rect_leaves_the_inside_untouched() {
        let mut s = Surface::filled(40, 30, Color::BLACK);
        s.canvas().stroke_rounded_rect(Rect::new(2, 2, 36, 26), 6, 2, WHITE);
        assert_eq!(lum(&s, 20, 2), 255);
        assert_eq!(lum(&s, 20, 3), 255, "2px stroke");
        assert_eq!(lum(&s, 20, 4), 0, "inside is untouched");
        assert_eq!(lum(&s, 2, 15), 255);
        assert_eq!(lum(&s, 20, 15), 0);
    }

    #[test]
    fn corner_mask_sets_alpha_and_is_idempotent() {
        let mut s = Surface::filled(30, 30, Color::hex(0x336699));
        let rect = Rect::new(0, 0, 30, 30);
        s.canvas().mask_rounded_corners(rect, 8);
        let corner = Color(s.get(0, 0).unwrap());
        assert_eq!(corner.a(), 0, "the extreme corner is fully transparent");
        assert_eq!(Color(s.get(15, 0).unwrap()).a(), 255, "edges between corners stay opaque");
        assert_eq!(Color(s.get(15, 15).unwrap()).a(), 255);
        let partial = (0..8).flat_map(|y| (0..8).map(move |x| (x, y)))
            .filter(|&(x, y)| { let a = Color(s.get(x, y).unwrap()).a(); a > 0 && a < 255 })
            .count();
        assert!(partial >= 6, "anti-aliased arc expected, got {partial}");
        let before = s.pixels().to_vec();
        s.canvas().mask_rounded_corners(rect, 8);
        assert_eq!(s.pixels(), &before[..], "second application changes nothing");
        // Colour channels are preserved.
        assert_eq!(s.get(15, 0).unwrap() & 0x00FF_FFFF, 0x336699);
    }

    #[test]
    fn circle_area_is_close_to_pi_r_squared() {
        let mut s = Surface::filled(40, 40, Color::BLACK);
        s.canvas().fill_circle(20, 20, 10, WHITE);
        let area = total_coverage(&s) as f64 / 255.0;
        let expected = core::f64::consts::PI * 100.0;
        assert!((area - expected).abs() < 6.0, "area {area} vs {expected}");
        assert_eq!(lum(&s, 20, 20), 255);
        assert_eq!(lum(&s, 0, 0), 0);
    }

    #[test]
    fn circle_ring() {
        let mut s = Surface::filled(40, 40, Color::BLACK);
        s.canvas().stroke_circle_fx(20 * 16 + 8, 20 * 16 + 8, 12 * 16, 2 * 16, WHITE);
        assert_eq!(lum(&s, 20, 20), 0, "hole");
        assert!(lum(&s, 31, 20) > 200, "ring pixel at radius ~11");
    }

    #[test]
    fn polygon_axis_aligned_rectangle_has_exact_coverage() {
        let mut s = Surface::filled(10, 10, Color::BLACK);
        s.canvas().fill_polygon(&[(px(2), px(3)), (px(7), px(3)), (px(7), px(8)), (px(2), px(8))], WHITE);
        assert_eq!(total_coverage(&s) / 255, 25);
        assert_eq!(lum(&s, 2, 3), 255);
        assert_eq!(lum(&s, 6, 7), 255);
        assert_eq!(lum(&s, 7, 7), 0);
    }

    #[test]
    fn polygon_half_pixel_edges_give_partial_coverage() {
        let mut s = Surface::filled(6, 6, Color::BLACK);
        let h = POLY_ONE / 2;
        s.canvas().fill_polygon(&[(px(1) + h, px(1)), (px(4) + h, px(1)), (px(4) + h, px(4)), (px(1) + h, px(4))], WHITE);
        let left = lum(&s, 1, 2) as i32;
        let right = lum(&s, 4, 2) as i32;
        assert!((left - 128).abs() <= 3 && (right - 128).abs() <= 3, "{left} {right}");
        assert_eq!(lum(&s, 2, 2), 255);
    }

    #[test]
    fn triangle_area() {
        let mut s = Surface::filled(40, 40, Color::BLACK);
        s.canvas().fill_polygon(&[(px(5), px(5)), (px(35), px(5)), (px(5), px(35))], WHITE);
        let area = total_coverage(&s) as f64 / 255.0;
        assert!((area - 450.0).abs() < 8.0, "area {area}");
    }

    #[test]
    fn polygon_is_clipped_to_the_canvas() {
        let mut s = Surface::filled(10, 10, Color::BLACK);
        s.canvas().fill_polygon(&[(px(-20), px(-20)), (px(30), px(-20)), (px(30), px(30)), (px(-20), px(30))], WHITE);
        assert_eq!(total_coverage(&s) / 255, 100);
        // Degenerate input must not panic or draw.
        let mut t = Surface::filled(4, 4, Color::BLACK);
        t.canvas().fill_polygon(&[(0, 0), (px(2), px(2))], WHITE);
        assert_eq!(total_coverage(&t), 0);
    }

    #[test]
    fn thick_line_covers_expected_area() {
        let mut s = Surface::filled(40, 20, Color::BLACK);
        s.canvas().stroke_line_fx((px(5), px(10)), (px(35), px(10)), px(4), false, WHITE);
        let area = total_coverage(&s) as f64 / 255.0;
        assert!((area - 120.0).abs() < 3.0, "area {area}");
        let mut t = Surface::filled(40, 20, Color::BLACK);
        t.canvas().stroke_line(Point::new(5, 10), Point::new(34, 10), 1, WHITE);
        assert_eq!(lum(&t, 20, 10), 255);
        assert_eq!(lum(&t, 20, 9), 0);
        assert_eq!(lum(&t, 20, 11), 0);
    }

    #[test]
    fn shapes_respect_the_clip() {
        let mut s = Surface::filled(30, 30, Color::BLACK);
        {
            let mut c = s.canvas();
            let mut sub = c.sub(Rect::new(10, 10, 10, 10));
            sub.fill_circle(0, 0, 20, WHITE);
            sub.fill_rounded_rect(Rect::new(-50, -50, 200, 200), 12, WHITE);
        }
        for y in 0..30 {
            for x in 0..30 {
                let inside = (10..20).contains(&x) && (10..20).contains(&y);
                if !inside {
                    assert_eq!(lum(&s, x, y), 0, "drew outside the sub-canvas at ({x},{y})");
                }
            }
        }
    }
}
