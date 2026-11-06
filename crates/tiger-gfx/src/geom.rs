//! Integer geometry: points, sizes, rectangles and damage regions.

use alloc::vec::Vec;

/// A point in pixel coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    pub const fn offset(self, dx: i32, dy: i32) -> Self {
        Self { x: self.x + dx, y: self.y + dy }
    }
}

/// A width and height in pixels (never negative).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Size {
    pub w: i32,
    pub h: i32,
}

impl Size {
    pub const fn new(w: i32, h: i32) -> Self {
        Self { w: if w < 0 { 0 } else { w }, h: if h < 0 { 0 } else { h } }
    }
}

/// An axis-aligned rectangle: `x, y` is the top-left pixel, `w, h` the extent.
/// Empty when either extent is zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    /// Creates a rectangle; negative extents are clamped to zero.
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w: if w < 0 { 0 } else { w }, h: if h < 0 { 0 } else { h } }
    }

    /// Creates a rectangle from edges (`right`/`bottom` exclusive).
    pub const fn from_ltrb(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self::new(left, top, right - left, bottom - top)
    }

    pub const fn from_origin_size(origin: Point, size: Size) -> Self {
        Self::new(origin.x, origin.y, size.w, size.h)
    }

    /// First column past the right edge.
    pub const fn right(&self) -> i32 {
        self.x + self.w
    }

    /// First row past the bottom edge.
    pub const fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub const fn origin(&self) -> Point {
        Point::new(self.x, self.y)
    }

    pub const fn size(&self) -> Size {
        Size { w: self.w, h: self.h }
    }

    pub const fn center(&self) -> Point {
        Point::new(self.x + self.w / 2, self.y + self.h / 2)
    }

    pub const fn area(&self) -> i64 {
        self.w as i64 * self.h as i64
    }

    /// Whether the pixel at `p` lies inside.
    pub const fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.x + self.w && p.y >= self.y && p.y < self.y + self.h
    }

    /// Whether `other` lies entirely inside (an empty `other` is contained by anything).
    pub fn contains_rect(&self, other: &Rect) -> bool {
        other.is_empty()
            || (other.x >= self.x && other.y >= self.y && other.right() <= self.right() && other.bottom() <= self.bottom())
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        !self.intersection(other).is_empty()
    }

    /// The overlap of two rectangles (empty if they do not overlap).
    pub fn intersection(&self, other: &Rect) -> Rect {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= left || bottom <= top { Rect::default() } else { Rect::from_ltrb(left, top, right, bottom) }
    }

    /// The smallest rectangle containing both; empty rectangles are ignored.
    pub fn union(&self, other: &Rect) -> Rect {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        Rect::from_ltrb(
            self.x.min(other.x),
            self.y.min(other.y),
            self.right().max(other.right()),
            self.bottom().max(other.bottom()),
        )
    }

    pub const fn translate(&self, dx: i32, dy: i32) -> Rect {
        Rect { x: self.x + dx, y: self.y + dy, w: self.w, h: self.h }
    }

    /// Shrinks every side by `d` (grows for negative `d`).
    pub const fn inset(&self, d: i32) -> Rect {
        Rect::new(self.x + d, self.y + d, self.w - 2 * d, self.h - 2 * d)
    }

    /// Shrinks by different amounts on each axis.
    pub const fn inset_xy(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w - 2 * dx, self.h - 2 * dy)
    }

    /// Grows every side by `d`.
    pub const fn outset(&self, d: i32) -> Rect {
        self.inset(-d)
    }

    /// Splits off `height` rows from the top: returns `(top, rest)`.
    pub fn split_top(&self, height: i32) -> (Rect, Rect) {
        let h = height.clamp(0, self.h);
        (Rect::new(self.x, self.y, self.w, h), Rect::new(self.x, self.y + h, self.w, self.h - h))
    }

    /// Splits off `height` rows from the bottom: returns `(rest, bottom)`.
    pub fn split_bottom(&self, height: i32) -> (Rect, Rect) {
        let h = height.clamp(0, self.h);
        (Rect::new(self.x, self.y, self.w, self.h - h), Rect::new(self.x, self.y + self.h - h, self.w, h))
    }

    /// Splits off `width` columns from the left: returns `(left, rest)`.
    pub fn split_left(&self, width: i32) -> (Rect, Rect) {
        let w = width.clamp(0, self.w);
        (Rect::new(self.x, self.y, w, self.h), Rect::new(self.x + w, self.y, self.w - w, self.h))
    }

    /// Splits off `width` columns from the right: returns `(rest, right)`.
    pub fn split_right(&self, width: i32) -> (Rect, Rect) {
        let w = width.clamp(0, self.w);
        (Rect::new(self.x, self.y, self.w - w, self.h), Rect::new(self.x + self.w - w, self.y, w, self.h))
    }

    /// A `w` x `h` rectangle centred inside this one (may extend outside if larger).
    pub fn centered(&self, w: i32, h: i32) -> Rect {
        Rect::new(self.x + (self.w - w) / 2, self.y + (self.h - h) / 2, w, h)
    }
}

/// Maximum number of rectangles a [`Region`] keeps before collapsing to its
/// bounding box.
pub const MAX_REGION_RECTS: usize = 12;

/// A set of damaged (to-be-redrawn) rectangles with cheap merging.
///
/// The region is a *cover*, not an exact set: after merging it may include
/// pixels that were never added, but it never omits one that was.
#[derive(Clone, Debug, Default)]
pub struct Region {
    rects: Vec<Rect>,
}

impl Region {
    pub const fn new() -> Self {
        Self { rects: Vec::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    pub fn rects(&self) -> &[Rect] {
        &self.rects
    }

    pub fn clear(&mut self) {
        self.rects.clear();
    }

    /// Moves the rectangles out, leaving the region empty.
    pub fn take(&mut self) -> Vec<Rect> {
        core::mem::take(&mut self.rects)
    }

    /// Bounding box of everything in the region.
    pub fn bounds(&self) -> Rect {
        self.rects.iter().fold(Rect::default(), |acc, r| acc.union(r))
    }

    /// Adds a rectangle, merging it with existing ones where that wastes little.
    pub fn add(&mut self, rect: Rect) {
        if rect.is_empty() {
            return;
        }
        let mut incoming = rect;
        // Repeatedly absorb overlapping neighbours until stable: merging can
        // make the incoming rect overlap rectangles it previously did not.
        loop {
            let mut merged_any = false;
            let mut i = 0;
            while i < self.rects.len() {
                let existing = self.rects[i];
                if existing.contains_rect(&incoming) {
                    return;
                }
                let overlap = existing.intersection(&incoming);
                let union = existing.union(&incoming);
                // Exact area covered by the two rectangles together.
                let exact = existing.area() + incoming.area() - overlap.area();
                // Merge when the bounding union wastes at most 25% over that.
                if union.area() * 4 <= exact * 5 {
                    incoming = union;
                    self.rects.swap_remove(i);
                    merged_any = true;
                } else {
                    i += 1;
                }
            }
            if !merged_any {
                break;
            }
        }
        self.rects.push(incoming);
        if self.rects.len() > MAX_REGION_RECTS {
            let bounds = self.bounds();
            self.rects.clear();
            self.rects.push(bounds);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_basics() {
        let r = Rect::new(10, 20, 30, 40);
        assert_eq!((r.right(), r.bottom()), (40, 60));
        assert!(r.contains(Point::new(10, 20)));
        assert!(!r.contains(Point::new(40, 20)), "right edge is exclusive");
        assert!(!r.contains(Point::new(10, 60)), "bottom edge is exclusive");
        assert!(Rect::new(0, 0, -5, 3).is_empty());
        assert_eq!(Rect::new(1, 1, -5, 3).w, 0);
    }

    #[test]
    fn intersection_and_union() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 5, 10, 10);
        assert_eq!(a.intersection(&b), Rect::new(5, 5, 5, 5));
        assert_eq!(a.union(&b), Rect::new(0, 0, 15, 15));
        assert!(a.intersection(&Rect::new(10, 0, 5, 5)).is_empty(), "touching edges do not overlap");
        assert_eq!(a.union(&Rect::default()), a, "empty rects do not affect unions");
        assert_eq!(Rect::default().union(&b), b);
    }

    #[test]
    fn insets_and_splits() {
        let r = Rect::new(0, 0, 100, 50);
        assert_eq!(r.inset(5), Rect::new(5, 5, 90, 40));
        assert!(r.inset(30).is_empty());
        assert_eq!(r.outset(2), Rect::new(-2, -2, 104, 54));
        let (top, rest) = r.split_top(10);
        assert_eq!((top.h, rest.y, rest.h), (10, 10, 40));
        let (rest, bottom) = r.split_bottom(12);
        assert_eq!((rest.h, bottom.y, bottom.h), (38, 38, 12));
        let (left, rest) = r.split_left(30);
        assert_eq!((left.w, rest.x, rest.w), (30, 30, 70));
        let (rest, right) = r.split_right(200);
        assert_eq!((rest.w, right.w), (0, 100), "split sizes clamp");
        assert_eq!(r.centered(20, 10), Rect::new(40, 20, 20, 10));
    }

    #[test]
    fn region_ignores_covered_rects() {
        let mut r = Region::new();
        r.add(Rect::new(0, 0, 100, 100));
        r.add(Rect::new(10, 10, 5, 5));
        assert_eq!(r.rects(), &[Rect::new(0, 0, 100, 100)]);
        r.add(Rect::default());
        assert_eq!(r.rects().len(), 1);
    }

    #[test]
    fn region_merges_overlapping_and_keeps_distant_separate() {
        let mut r = Region::new();
        // A window nudged by 2px: the union wastes little, so it is merged.
        r.add(Rect::new(0, 0, 10, 10));
        r.add(Rect::new(2, 2, 10, 10));
        assert_eq!(r.rects(), &[Rect::new(0, 0, 12, 12)]);
        r.add(Rect::new(500, 500, 4, 4));
        assert_eq!(r.rects().len(), 2, "far-apart rects stay separate");
        assert_eq!(r.bounds(), Rect::new(0, 0, 504, 504));
    }

    #[test]
    fn region_keeps_diagonal_overlaps_separate_when_merging_would_waste_area() {
        let mut r = Region::new();
        r.add(Rect::new(0, 0, 10, 10));
        r.add(Rect::new(8, 8, 10, 10)); // union 18x18 = 324 vs exact 198
        assert_eq!(r.rects().len(), 2);
    }

    #[test]
    fn region_absorbs_rects_it_covers() {
        let mut r = Region::new();
        r.add(Rect::new(10, 10, 5, 5));
        r.add(Rect::new(30, 30, 5, 5));
        r.add(Rect::new(0, 0, 100, 100));
        assert_eq!(r.rects(), &[Rect::new(0, 0, 100, 100)]);
    }

    #[test]
    fn region_collapses_when_too_fragmented() {
        let mut r = Region::new();
        for i in 0..40 {
            r.add(Rect::new(i * 100, (i % 3) * 300, 4, 4));
        }
        assert!(r.rects().len() <= MAX_REGION_RECTS);
        // The cover property: every added pixel remains covered.
        for i in 0..40 {
            let probe = Point::new(i * 100, (i % 3) * 300);
            assert!(r.rects().iter().any(|rc| rc.contains(probe)), "lost damage at {probe:?}");
        }
    }

    #[test]
    fn region_cover_property_random_walk() {
        // Deterministic pseudo-random rectangles; the region must always cover them all.
        let mut seed = 0x1234_5678u32;
        let mut next = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as i32
        };
        let mut region = Region::new();
        let mut added = Vec::new();
        for _ in 0..200 {
            let rect = Rect::new(next() % 500, next() % 500, next() % 60 + 1, next() % 60 + 1);
            region.add(rect);
            added.push(rect);
        }
        for rect in &added {
            for p in [rect.origin(), Point::new(rect.right() - 1, rect.bottom() - 1)] {
                assert!(region.rects().iter().any(|r| r.contains(p)), "{p:?} not covered");
            }
        }
    }
}
