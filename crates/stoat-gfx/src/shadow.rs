//! Soft box shadows.
//!
//! A Gaussian-blurred rectangle is separable, so the shadow of a `w` x `h`
//! box is the product of a horizontal and a vertical 1-D edge profile. Storing
//! just those two profiles makes the shadow of a window cost two small arrays,
//! and moving the window never requires recomputing anything.

use alloc::vec::Vec;

use crate::canvas::Canvas;
use crate::color::{Color, blend_over, div255};
use crate::geom::{Point, Rect};

/// Precomputed shadow for a box of a given size and blur radius.
#[derive(Clone, Debug)]
pub struct BoxShadow {
    width: i32,
    height: i32,
    blur: i32,
    profile_x: Vec<u8>,
    profile_y: Vec<u8>,
}

/// Smooth rising edge: 0 at `t = 0`, 255 at `t >= span` (smoothstep).
fn edge(t: i32, span: i32) -> u32 {
    if span <= 0 || t >= span {
        return 255;
    }
    if t <= 0 {
        return 0;
    }
    let u = t as i64 * 1024 / span as i64;
    let s = (u * u * (3 * 1024 - 2 * u)) >> 20; // 0..=1024
    ((s * 255) >> 10) as u32
}

fn profile(len: i32, blur: i32) -> Vec<u8> {
    let total = len + 2 * blur;
    let span = 2 * blur;
    (0..total).map(|k| div255(edge(k, span) * edge(total - 1 - k, span)) as u8).collect()
}

impl BoxShadow {
    /// Fallible allocation for shadows of windows created by untrusted clients.
    pub fn try_new(width: i32, height: i32, blur: i32) -> Result<Self, alloc::collections::TryReserveError> {
        let (width, height, blur) = (width.max(0), height.max(0), blur.max(0));
        let make_profile = |len: i32| {
            let total = len + 2 * blur;
            let mut values = Vec::new();
            values.try_reserve_exact(total as usize)?;
            values.extend((0..total).map(|k| div255(edge(k, 2 * blur) * edge(total - 1 - k, 2 * blur)) as u8));
            Ok::<_, alloc::collections::TryReserveError>(values)
        };
        Ok(Self { width, height, blur, profile_x: make_profile(width)?, profile_y: make_profile(height)? })
    }

    /// Bytes held by the two edge profiles.
    pub fn profile_bytes(&self) -> usize {
        self.profile_x.len() + self.profile_y.len()
    }

    /// Shadow for a `width` x `height` box blurred by `blur` pixels on every side.
    pub fn new(width: i32, height: i32, blur: i32) -> Self {
        let (width, height, blur) = (width.max(0), height.max(0), blur.max(0));
        Self { width, height, blur, profile_x: profile(width, blur), profile_y: profile(height, blur) }
    }

    pub fn blur(&self) -> i32 {
        self.blur
    }

    /// Rectangle (relative to the box origin) that the shadow can touch.
    pub fn extent(&self) -> Rect {
        Rect::new(-self.blur, -self.blur, self.width + 2 * self.blur, self.height + 2 * self.blur)
    }

    /// Shadow strength 0-255 at `(x, y)` relative to the box's top-left.
    pub fn strength_at(&self, x: i32, y: i32) -> u32 {
        let (kx, ky) = (x + self.blur, y + self.blur);
        if kx < 0 || ky < 0 || kx >= self.profile_x.len() as i32 || ky >= self.profile_y.len() as i32 {
            return 0;
        }
        div255(self.profile_x[kx as usize] as u32 * self.profile_y[ky as usize] as u32)
    }
}

impl Canvas<'_> {
    /// Draws `shadow` for a box whose top-left is at `origin`, tinted with
    /// `color` (whose alpha is the maximum shadow opacity). Pixels inside
    /// `exclude` are skipped — pass the box itself so it is not darkened twice.
    ///
    /// The two 1-D edge profiles are read directly and written through row
    /// spans, so a window shadow costs one blend per covered pixel instead of a
    /// clip test, a profile lookup pair and a temporary colour per pixel. Rows
    /// whose vertical weight is zero are skipped outright; they are the outer
    /// blur band, which is a third of the shadow's area for a typical window.
    pub fn draw_shadow(&mut self, shadow: &BoxShadow, origin: Point, color: Color, exclude: Rect) {
        let area = shadow.extent().translate(origin.x, origin.y);
        let vis = area.intersection(&self.visible_local());
        if vis.is_empty() || color.a() == 0 {
            return;
        }
        let tint = color.0 & 0x00FF_FFFF;
        let strength = color.a() as u32;
        let blur = shadow.blur;
        for y in vis.y..vis.bottom() {
            let Some(&weight) = shadow.profile_y.get((y - origin.y + blur) as usize) else { continue };
            if weight == 0 {
                continue;
            }
            // Split the row around the excluded rectangle.
            let (left, right) = if y >= exclude.y && y < exclude.bottom() {
                ((vis.x, exclude.x.clamp(vis.x, vis.right())), (exclude.right().clamp(vis.x, vis.right()), vis.right()))
            } else {
                ((vis.x, vis.right()), (0, 0))
            };
            for (x0, x1) in [left, right] {
                if x1 <= x0 {
                    continue;
                }
                let first = x0 - origin.x + blur;
                for (index, pixel) in self.span_mut(y, x0, x1).iter_mut().enumerate() {
                    let Some(&column) = shadow.profile_x.get((first + index as i32) as usize) else { continue };
                    if column == 0 {
                        continue;
                    }
                    // Same arithmetic as `strength_at` then `Color::fade`.
                    let alpha = div255(div255(column as u32 * weight as u32) * strength);
                    if alpha != 0 {
                        *pixel = blend_over(*pixel, tint | alpha << 24);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::Surface;

    #[test]
    fn fallible_shadow_preserves_profile() {
        let fallible = BoxShadow::try_new(71, 45, 12).unwrap();
        let original = BoxShadow::new(71, 45, 12);
        for y in -14..60 {
            for x in -14..86 {
                assert_eq!(fallible.strength_at(x, y), original.strength_at(x, y));
            }
        }
    }

    #[test]
    fn profile_is_symmetric_and_monotone_towards_the_middle() {
        let p = profile(40, 8);
        assert_eq!(p.len(), 56);
        for i in 0..p.len() {
            assert_eq!(p[i], p[p.len() - 1 - i], "asymmetric at {i}");
        }
        for i in 1..=p.len() / 2 {
            assert!(p[i] >= p[i - 1], "not monotone at {i}");
        }
        assert_eq!(p[0], 0);
        assert_eq!(p[28], 255);
    }

    #[test]
    fn half_strength_lies_on_the_box_edge() {
        let s = BoxShadow::new(100, 80, 10);
        let on_edge = s.strength_at(0, 40);
        assert!((115..=140).contains(&on_edge), "edge strength {on_edge}");
        assert_eq!(s.strength_at(50, 40), 255);
        assert_eq!(s.strength_at(-11, 40), 0);
        assert!(s.strength_at(-5, 40) < on_edge);
        assert_eq!(s.strength_at(1000, 0), 0);
    }

    #[test]
    fn zero_blur_is_a_hard_box() {
        let s = BoxShadow::new(10, 10, 0);
        assert_eq!(s.strength_at(0, 0), 255);
        assert_eq!(s.strength_at(9, 9), 255);
        assert_eq!(s.strength_at(10, 5), 0);
    }

    #[test]
    fn span_rendering_matches_the_per_pixel_strength() {
        // The span path must produce exactly the pixels the profile lookup and
        // `Color::fade` produced before it, including clipped and translated
        // views and the excluded interior.
        let tint = Color::rgba(0, 0, 0, 170);
        let shadow = BoxShadow::try_new(23, 17, 6).unwrap();
        let origin = Point::new(9, 7);
        let exclude = Rect::new(origin.x, origin.y, 23, 17);
        let mut drawn = Surface::filled(48, 40, Color::hex(0x405060));
        {
            let mut canvas = drawn.canvas();
            let mut view = canvas.sub(Rect::new(3, 2, 40, 34));
            view.draw_shadow(&shadow, origin, tint, exclude);
        }
        let mut model = Surface::filled(48, 40, Color::hex(0x405060));
        for y in 2..36 {
            for x in 3..43 {
                let inside = y >= exclude.y && y < exclude.bottom() && x >= exclude.x && x < exclude.right();
                if inside {
                    continue;
                }
                let s = shadow.strength_at(x - origin.x, y - origin.y);
                if s != 0 {
                    let pixel = blend_over(model.get(x, y).unwrap(), tint.fade(s as u8).0);
                    model.canvas().set(x, y, Color(pixel));
                }
            }
        }
        assert_eq!(drawn.pixels(), model.pixels(), "span shadow differs from the reference blend");
    }

    #[test]
    fn draws_around_but_not_inside_the_excluded_box() {
        let mut surf = Surface::filled(60, 60, Color::WHITE);
        let shadow = BoxShadow::new(30, 30, 8);
        let boxr = Rect::new(15, 15, 30, 30);
        surf.canvas().draw_shadow(&shadow, boxr.origin(), Color::rgba(0, 0, 0, 200), boxr);
        assert_eq!(surf.get(30, 30), Some(Color::WHITE.0), "interior untouched");
        let outside = Color(surf.get(14, 30).unwrap()).r();
        assert!(outside < 200 && outside > 20, "soft shadow just outside the edge: {outside}");
        let far = Color(surf.get(2, 30).unwrap()).r();
        assert!(far > outside, "darkest nearest the box");
    }
}
