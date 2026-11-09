//! Mouse cursor sprites, rendered once at start-up with anti-aliased outlines.

use tiger_gfx::canvas::Surface;
use tiger_gfx::color::Color;
use tiger_gfx::geom::{Point, Rect};
use tiger_gfx::shape::px;

/// Which cursor shape to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorKind {
    Arrow,
    /// Pointing hand over buttons, links and draggable rows.
    Hand,
    /// Text insertion beam, shown over editable text.
    IBeam,
    ResizeH,
    ResizeV,
    ResizeNwSe,
    ResizeNeSw,
    /// A window title bar is being moved.
    Move,
    /// A file drag is in progress.
    Drag,
    /// A Ctrl-drag will copy.
    Copy,
    /// The current drop target is invalid.
    No,
    /// The desktop is busy with a bounded operation.
    Busy,
}

/// A cursor image and the pixel inside it that sits on the pointer position.
pub struct CursorSprite {
    pub image: Surface,
    pub hotspot: Point,
}

/// All cursor shapes, rendered once. The array keeps cursor switching a branch
/// and a borrow, never a surface allocation.
pub struct Cursors {
    sprites: [CursorSprite; 12],
}

const OUTLINE: Color = Color::hex(0x0B0C0F);
const FILL: Color = Color::hex(0xF7F8FA);

impl Cursors {
    pub fn new() -> Self {
        Self {
            sprites: [
                build_arrow(),
                build_hand(),
                build_ibeam(),
                build_axis(true),
                build_axis(false),
                build_diagonal(false),
                build_diagonal(true),
                build_move(),
                build_drag(),
                build_copy(),
                build_no(),
                build_busy(),
            ],
        }
    }

    pub fn sprite(&self, kind: CursorKind) -> &CursorSprite {
        &self.sprites[kind.index()]
    }
}

impl CursorKind {
    const fn index(self) -> usize {
        match self {
            Self::Arrow => 0,
            Self::Hand => 1,
            Self::IBeam => 2,
            Self::ResizeH => 3,
            Self::ResizeV => 4,
            Self::ResizeNwSe => 5,
            Self::ResizeNeSw => 6,
            Self::Move => 7,
            Self::Drag => 8,
            Self::Copy => 9,
            Self::No => 10,
            Self::Busy => 11,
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

fn outlined_line(c: &mut tiger_gfx::canvas::Canvas<'_>, a: Point, b: Point) {
    for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
        c.line(Point::new(a.x + dx, a.y + dy), Point::new(b.x + dx, b.y + dy), OUTLINE);
    }
    c.line(a, b, FILL);
}

/// Draws a filled polygon with a one-pixel dark outline, in whole-pixel points.
fn outlined_polygon(c: &mut tiger_gfx::canvas::Canvas<'_>, points: &[(i32, i32)]) {
    let shape =
        |dx: i32, dy: i32| -> alloc::vec::Vec<(i32, i32)> { points.iter().map(|&(x, y)| (px(x + dx) + 64, px(y + dy) + 64)).collect() };
    for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1)] {
        c.fill_polygon(&shape(dx, dy), OUTLINE);
    }
    c.fill_polygon(&shape(0, 0), FILL);
}

fn build_hand() -> CursorSprite {
    let (w, h) = (24, 27);
    let mut s = Surface::new(w, h);
    let mut c = s.canvas();
    // A pointing hand: raised index finger, three folded fingers, palm and thumb.
    outlined_polygon(
        &mut c,
        &[
            (6, 4),
            (7, 3),
            (9, 3),
            (10, 4),
            (10, 10),
            (11, 9),
            (13, 9),
            (14, 10),
            (15, 10),
            (16, 9),
            (18, 9),
            (19, 10),
            (20, 10),
            (21, 11),
            (22, 12),
            (22, 17),
            (20, 22),
            (20, 25),
            (9, 25),
            (9, 22),
            (5, 17),
            (4, 14),
            (5, 13),
            (6, 14),
        ],
    );
    CursorSprite { image: s, hotspot: Point::new(8, 3) }
}

fn build_axis(horizontal: bool) -> CursorSprite {
    let (w, h) = (27, 27);
    let mut s = Surface::new(w, h);
    let mut c = s.canvas();
    let (a, b) = if horizontal { (Point::new(4, 13), Point::new(22, 13)) } else { (Point::new(13, 4), Point::new(13, 22)) };
    outlined_line(&mut c, a, b);
    for (x, y) in if horizontal { [(4, 13), (22, 13)] } else { [(13, 4), (13, 22)] } {
        c.fill_rect(Rect::new(x - 3, y - 3, 6, 6), OUTLINE);
        c.fill_rect(Rect::new(x - 2, y - 2, 4, 4), FILL);
    }
    CursorSprite { image: s, hotspot: Point::new(13, 13) }
}

fn build_diagonal(rising: bool) -> CursorSprite {
    let (w, h) = (27, 27);
    let mut s = Surface::new(w, h);
    let mut c = s.canvas();
    let (a, b) = if rising { (Point::new(5, 21), Point::new(21, 5)) } else { (Point::new(5, 5), Point::new(21, 21)) };
    outlined_line(&mut c, a, b);
    for p in [a, b] {
        c.fill_rect(Rect::new(p.x - 2, p.y - 2, 5, 5), OUTLINE);
        c.fill_rect(Rect::new(p.x - 1, p.y - 1, 3, 3), FILL);
    }
    CursorSprite { image: s, hotspot: Point::new(13, 13) }
}

fn build_move() -> CursorSprite {
    let (w, h) = (25, 25);
    let mut s = Surface::new(w, h);
    let mut c = s.canvas();
    // A four-way arrow: one plus-shaped outline with a solid head on each arm.
    outlined_polygon(
        &mut c,
        &[
            (12, 2),
            (16, 7),
            (13, 7),
            (13, 11),
            (17, 11),
            (17, 8),
            (22, 12),
            (17, 16),
            (17, 13),
            (13, 13),
            (13, 17),
            (16, 17),
            (12, 22),
            (8, 17),
            (11, 17),
            (11, 13),
            (7, 13),
            (7, 16),
            (2, 12),
            (7, 8),
            (7, 11),
            (11, 11),
            (11, 7),
            (8, 7),
        ],
    );
    CursorSprite { image: s, hotspot: Point::new(12, 12) }
}

fn build_drag() -> CursorSprite {
    let (w, h) = (24, 28);
    let mut s = Surface::new(w, h);
    let mut c = s.canvas();
    let arrow = build_arrow();
    c.blit(&arrow.image, Point::new(0, 0));
    c.fill_rect(Rect::new(15, 18, 7, 7).outset(1), OUTLINE);
    c.fill_rect(Rect::new(15, 18, 7, 7), FILL);
    CursorSprite { image: s, hotspot: arrow.hotspot }
}

fn build_copy() -> CursorSprite {
    let (w, h) = (25, 25);
    let mut s = Surface::new(w, h);
    let mut c = s.canvas();
    for (rect, fill) in [(Rect::new(4, 4, 11, 13), false), (Rect::new(10, 9, 11, 13), true)] {
        c.fill_rect(rect.outset(1), OUTLINE);
        c.fill_rect(rect, if fill { FILL } else { OUTLINE });
        if fill {
            c.stroke_rect(rect, 1, OUTLINE);
        }
    }
    CursorSprite { image: s, hotspot: Point::new(10, 9) }
}

fn build_no() -> CursorSprite {
    let (w, h) = (25, 25);
    let mut s = Surface::new(w, h);
    let mut c = s.canvas();
    for (a, b) in [
        (Point::new(12, 3), Point::new(12, 22)),
        (Point::new(3, 12), Point::new(22, 12)),
        (Point::new(6, 6), Point::new(18, 18)),
        (Point::new(18, 6), Point::new(6, 18)),
        (Point::new(6, 6), Point::new(18, 6)),
        (Point::new(6, 18), Point::new(18, 18)),
    ] {
        outlined_line(&mut c, a, b);
    }
    CursorSprite { image: s, hotspot: Point::new(12, 12) }
}

fn build_busy() -> CursorSprite {
    let (w, h) = (17, 25);
    let mut s = Surface::new(w, h);
    let mut c = s.canvas();
    for (a, b) in [
        (Point::new(3, 3), Point::new(13, 3)),
        (Point::new(3, 21), Point::new(13, 21)),
        (Point::new(4, 4), Point::new(12, 12)),
        (Point::new(12, 12), Point::new(4, 20)),
        (Point::new(12, 4), Point::new(4, 12)),
        (Point::new(4, 12), Point::new(12, 20)),
    ] {
        outlined_line(&mut c, a, b);
    }
    CursorSprite { image: s, hotspot: Point::new(8, 12) }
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
