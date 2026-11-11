//! Geometry types for layout and rendering.

/// The unit used throughout the engine: CSS pixels.
///
/// Kept as a flat `f32` alias rather than a newtype so layout arithmetic stays
/// readable; layout code never mixes in device pixels or physical units.
pub type CssPx = f32;

/// A 2D point in CSS pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: CssPx,
    pub y: CssPx,
}

impl Point {
    pub const ORIGIN: Point = Point { x: 0.0, y: 0.0 };

    pub const fn new(x: CssPx, y: CssPx) -> Self {
        Point { x, y }
    }
}

/// A width/height pair in CSS pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: CssPx,
    pub height: CssPx,
}

impl Size {
    pub const ZERO: Size = Size { width: 0.0, height: 0.0 };

    pub const fn new(width: CssPx, height: CssPx) -> Self {
        Size { width, height }
    }

    /// Clamp negative components to zero (layouts never produce negative sizes).
    pub fn non_negative(self) -> Self {
        Size { width: self.width.max(0.0), height: self.height.max(0.0) }
    }
}

/// An axis-aligned rectangle in CSS pixels.
///
/// `width`/`height` are expected to be non-negative after layout; helper
/// methods tolerate negative values by reporting empty intersection.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: CssPx,
    pub y: CssPx,
    pub width: CssPx,
    pub height: CssPx,
}

impl Rect {
    pub const ZERO: Rect = Rect { x: 0.0, y: 0.0, width: 0.0, height: 0.0 };

    pub const fn new(x: CssPx, y: CssPx, width: CssPx, height: CssPx) -> Self {
        Rect { x, y, width, height }
    }

    pub const fn from_size(size: Size) -> Self {
        Rect { x: 0.0, y: 0.0, width: size.width, height: size.height }
    }

    pub fn right(&self) -> CssPx {
        self.x + self.width
    }

    pub fn bottom(&self) -> CssPx {
        self.y + self.height
    }

    pub fn size(&self) -> Size {
        Size::new(self.width, self.height)
    }

    pub fn is_empty(&self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }

    pub fn contains_point(&self, point: Point) -> bool {
        point.x >= self.x && point.x < self.right() && point.y >= self.y && point.y < self.bottom()
    }

    /// Intersection of two rectangles, or `None` if they do not overlap.
    pub fn intersection(&self, other: &Rect) -> Option<Rect> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        if x1 <= x0 || y1 <= y0 {
            None
        } else {
            Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
        }
    }

    pub fn translate(&self, dx: CssPx, dy: CssPx) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.width, self.height)
    }

    pub fn offset_by(&self, offset: Point) -> Rect {
        self.translate(offset.x, offset.y)
    }

    /// Shrink (positive insets) or grow (negative) the rectangle.
    pub fn inset(&self, edges: Edges) -> Rect {
        Rect::new(
            self.x + edges.left,
            self.y + edges.top,
            (self.width - edges.horizontal()).max(0.0),
            (self.height - edges.vertical()).max(0.0),
        )
    }
}

/// Four-sided spacing (margins, padding, borders) in CSS pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    pub top: CssPx,
    pub right: CssPx,
    pub bottom: CssPx,
    pub left: CssPx,
}

impl Edges {
    pub const ZERO: Edges = Edges { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0 };

    pub const fn new(top: CssPx, right: CssPx, bottom: CssPx, left: CssPx) -> Self {
        Edges { top, right, bottom, left }
    }

    pub const fn uniform(value: CssPx) -> Self {
        Edges { top: value, right: value, bottom: value, left: value }
    }

    pub fn horizontal(&self) -> CssPx {
        self.left + self.right
    }

    pub fn vertical(&self) -> CssPx {
        self.top + self.bottom
    }

    pub fn is_zero(&self) -> bool {
        self.top == 0.0 && self.right == 0.0 && self.bottom == 0.0 && self.left == 0.0
    }
}

/// The viewport in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub width: CssPx,
    pub height: CssPx,
}

impl Viewport {
    pub const fn new(width: CssPx, height: CssPx) -> Self {
        Viewport { width, height }
    }

    pub fn size(&self) -> Size {
        Size::new(self.width, self.height)
    }
}

impl Default for Viewport {
    fn default() -> Self {
        Viewport { width: 1024.0, height: 768.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_edges_and_containment() {
        let rect = Rect::new(10.0, 20.0, 100.0, 50.0);
        assert_eq!(rect.right(), 110.0);
        assert_eq!(rect.bottom(), 70.0);
        assert!(rect.contains_point(Point::new(10.0, 20.0)));
        assert!(!rect.contains_point(Point::new(110.0, 20.0)));
    }

    #[test]
    fn intersection_requires_overlap() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(5.0, 5.0, 10.0, 10.0);
        assert_eq!(a.intersection(&b), Some(Rect::new(5.0, 5.0, 5.0, 5.0)));
        let c = Rect::new(20.0, 20.0, 1.0, 1.0);
        assert_eq!(a.intersection(&c), None);
    }

    #[test]
    fn edges_sum() {
        let edges = Edges::new(1.0, 2.0, 3.0, 4.0);
        assert_eq!(edges.horizontal(), 6.0);
        assert_eq!(edges.vertical(), 4.0);
    }

    #[test]
    fn inset_clamps_to_zero() {
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
        let inset = rect.inset(Edges::uniform(8.0));
        assert_eq!(inset.width, 0.0);
        assert_eq!(inset.height, 0.0);
    }
}
