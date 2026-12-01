//! Which parts of a window the windows above it make invisible, so the
//! compositor does not spend time drawing them.
//!
//! Two kinds of part, both rectangles taken from the windows stacked above:
//!
//! * **hidden**: an opaque window lies over it (a maximised window, a page in
//!   the browser). Nothing of this window can be seen there, so none of it is
//!   drawn.
//! * **covered**: the translucent client area of another window lies over it.
//!   The window's own content is still drawn (it shows through at about 17 %),
//!   but its *glass* is not: what the glass adds is seen through two layers of
//!   75 % opaque content, about 5 % of the pixel, a few levels of brightness.
//!
//! The result depends only on the windows' geometry, never on the rectangle
//! being repainted, so repainting any part of the screen produces exactly the
//! pixels that repainting all of it would. That is what keeps a partial repaint
//! from leaving a seam. At most [`MAX_HOLES`] rectangles are used (the largest),
//! which also bounds the pieces a window is cut into.

use stoat_gfx::geom::Rect;

/// Most occluding rectangles a window uses.
pub const MAX_HOLES: usize = 3;
/// Most windows considered above one window.
pub const MAX_CANDIDATES: usize = 16;
/// How far inside the edges of a translucent window its covering part starts:
/// the glass border of the upper window (see `EDGE_RING`) lets what is beneath
/// show through, so it is not covered.
pub const COVER_INSET: i32 = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Occlusion {
    hidden: [Rect; MAX_HOLES],
    hidden_len: usize,
    covered: [Rect; MAX_HOLES],
    covered_len: usize,
}

impl Occlusion {
    pub const NONE: Occlusion = Occlusion {
        hidden: [Rect::new(0, 0, 0, 0); MAX_HOLES],
        hidden_len: 0,
        covered: [Rect::new(0, 0, 0, 0); MAX_HOLES],
        covered_len: 0,
    };

    /// Picks the [`MAX_HOLES`] largest of `candidates` (each a rectangle and
    /// whether it hides what is under it entirely).
    pub fn from_candidates(candidates: &[(Rect, bool)]) -> Self {
        let mut best: [(i64, Rect, bool); MAX_CANDIDATES] = [(0, Rect::new(0, 0, 0, 0), false); MAX_CANDIDATES];
        let mut n = 0;
        for &(rect, hides) in candidates.iter().take(MAX_CANDIDATES) {
            if !rect.is_empty() {
                best[n] = (rect.area(), rect, hides);
                n += 1;
            }
        }
        // Largest first; ties keep their order (a stable choice).
        best[..n].sort_by_key(|entry| core::cmp::Reverse(entry.0));
        let mut out = Self::NONE;
        for &(_, rect, hides) in best[..n.min(MAX_HOLES)].iter() {
            if hides {
                out.hidden[out.hidden_len] = rect;
                out.hidden_len += 1;
            } else {
                out.covered[out.covered_len] = rect;
                out.covered_len += 1;
            }
        }
        out
    }

    /// Parts under an opaque window: drawn not at all.
    pub fn hidden(&self) -> &[Rect] {
        &self.hidden[..self.hidden_len]
    }

    /// Parts under a translucent client area: drawn without their glass.
    #[cfg(test)]
    pub fn covered(&self) -> &[Rect] {
        &self.covered[..self.covered_len]
    }

    /// Every hole, for the parts that skip glass.
    pub fn glass_holes(&self) -> ([Rect; MAX_HOLES], usize) {
        let mut all = [Rect::new(0, 0, 0, 0); MAX_HOLES];
        let n = self.hidden_len + self.covered_len;
        all[..self.hidden_len].copy_from_slice(&self.hidden[..self.hidden_len]);
        all[self.hidden_len..n].copy_from_slice(&self.covered[..self.covered_len]);
        (all, n)
    }
}

/// The rectangle of a translucent window's client area that covers what is
/// beneath it: below the title bar, inside the glass border.
pub fn covering_part(frame: Rect, title_height: i32) -> Rect {
    Rect::new(frame.x + COVER_INSET, frame.y + title_height, frame.w - 2 * COVER_INSET, frame.h - title_height - COVER_INSET)
}

/// The rectangle of an opaque window's client area that hides what is beneath
/// it: below the title bar, inside the glass border (`edge`), where the window is
/// drawn at full opacity.
pub fn opaque_part(frame: Rect, title_height: i32, edge: i32) -> Rect {
    Rect::new(frame.x + edge, frame.y + title_height, frame.w - 2 * edge, frame.h - title_height - edge)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_largest_rectangles_are_chosen_and_split_by_kind() {
        let candidates = [
            (Rect::new(0, 0, 10, 10), false),
            (Rect::new(0, 0, 100, 100), true),
            (Rect::new(0, 0, 50, 50), false),
            (Rect::new(0, 0, 60, 60), false),
            (Rect::new(0, 0, 0, 40), true),
        ];
        let o = Occlusion::from_candidates(&candidates);
        assert_eq!(o.hidden(), &[Rect::new(0, 0, 100, 100)]);
        assert_eq!(o.covered(), &[Rect::new(0, 0, 60, 60), Rect::new(0, 0, 50, 50)]);
        let (all, n) = o.glass_holes();
        assert_eq!(n, 3);
        assert_eq!(all[0], Rect::new(0, 0, 100, 100));
    }

    #[test]
    fn the_choice_depends_only_on_the_geometry() {
        let a = [(Rect::new(0, 0, 30, 30), false), (Rect::new(5, 5, 40, 40), true)];
        let b = [(Rect::new(5, 5, 40, 40), true), (Rect::new(0, 0, 30, 30), false)];
        assert_eq!(Occlusion::from_candidates(&a), Occlusion::from_candidates(&b));
        assert_eq!(Occlusion::from_candidates(&[]), Occlusion::NONE);
    }

    #[test]
    fn covering_parts_stay_inside_the_glass_border_and_below_the_title() {
        let frame = Rect::new(100, 100, 400, 300);
        let c = covering_part(frame, 36);
        assert_eq!((c.x, c.y, c.right(), c.bottom()), (116, 136, 484, 384));
        let o = opaque_part(frame, 36, 12);
        assert_eq!((o.x, o.y, o.right(), o.bottom()), (112, 136, 488, 388));
        // A window too small to have an interior covers nothing.
        assert!(covering_part(Rect::new(0, 0, 20, 40), 36).is_empty());
    }
}
