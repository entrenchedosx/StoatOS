//! Mouse cursor sprites, rendered once at start-up with anti-aliased outlines.

use tiger_gfx::canvas::Surface;
use tiger_gfx::color::Color;
use tiger_gfx::geom::{Point, Rect};
use tiger_gfx::shape::px;

/// Which cursor shape to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorKind {
    Arrow,
    /// Text insertion beam, shown over editable text.
    IBeam,
}

/// A cursor image and the pixel inside it that sits on the pointer position.
pub struct CursorSprite {
    pub image: Surface,
    pub hotspot: Point,
}

/// All cursor shapes.
pub struct Cursors {
    arrow: CursorSprite,
    ibeam: CursorSprite,
}

const OUTLINE: Color = Color::hex(0x0B0C0F);
const FILL: Color = Color::hex(0xF7F8FA);

impl Cursors {
    pub fn new() -> Self {
        Self { arrow: build_arrow(), ibeam: build_ibeam() }
    }

    pub fn sprite(&self, kind: CursorKind) -> &CursorSprite {
        match kind {
            CursorKind::Arrow => &self.arrow,
            CursorKind::IBeam => &self.ibeam,
        }
    }
}

impl Default for Cursors {
    fn default() -> Self {
        Self::new()
    }
}

/// Classic left-pointing arrow with tip at the origin, in whole pixels.
const ARROW: [(i32, i32); 7] = [(0, 0), (0, 17), (4, 13), (7, 20), (10, 19), (7, 12), (12, 12)];

fn build_arrow() -> CursorSprite {
    let (w, h) = (22, 28);
    let origin = (3, 3); // keeps the outline and shadow inside the sprite
    let mut s = Surface::new(w, h);
    let mut c = s.canvas();
    let shape = |dx: i32, dy: i32| -> [(i32, i32); 7] {
        let mut pts = [(0, 0); 7];
        for (i, &(x, y)) in ARROW.iter().enumerate() {
            pts[i] = (px(x + origin.0 + dx) + 64, px(y + origin.1 + dy) + 64);
        }
        pts
    };
    // Soft drop shadow.
    c.fill_polygon(&shape(2, 2), Color::rgba(0, 0, 0, 70));
    c.fill_polygon(&shape(1, 1), Color::rgba(0, 0, 0, 60));
    // 1px outline: the shape stamped around its neighbourhood.
    for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1)] {
        c.fill_polygon(&shape(dx, dy), OUTLINE);
    }
    c.fill_polygon(&shape(0, 0), FILL);
    CursorSprite { image: s, hotspot: Point::new(origin.0, origin.1) }
}

fn build_ibeam() -> CursorSprite {
    let (w, h) = (13, 24);
    let mut s = Surface::new(w, h);
    let mut c = s.canvas();
    let parts = [Rect::new(5, 3, 3, 18), Rect::new(2, 2, 9, 2), Rect::new(2, 20, 9, 2)];
    for part in parts {
        c.fill_rect(part.outset(1), OUTLINE);
    }
    for part in parts {
        c.fill_rect(part, FILL);
    }
    CursorSprite { image: s, hotspot: Point::new(6, 12) }
}
