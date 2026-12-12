//! Vector icons: UI glyphs, application icons and the StoatOS logo mark.
//!
//! Everything is drawn procedurally with the anti-aliased shape primitives on a
//! 96-unit design grid, so icons are crisp at every size and cost no image
//! assets.

use stoat_gfx::canvas::Canvas;
use stoat_gfx::color::Color;
use stoat_gfx::geom::Rect;
use stoat_gfx::shape::POLY_ONE;

use super::theme::{Theme, palette};

/// Small monochrome interface glyphs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Close,
    Minimize,
    Maximize,
    Restore,
    ChevronLeft,
    Folder,
    File,
    ArrowUp,
    Home,
    Refresh,
    Trash,
    Power,
    Restart,
}

/// The applications that have icons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppIcon {
    Terminal,
    Files,
    Notes,
    Settings,
    About,
    Processes,
    Browser,
    Package,
    Calculator,
    Help,
    Code,
    /// Only the Security edition has an app that uses it.
    #[cfg(feature = "security-edition")]
    Security,
    Game,
    /// The Image Viewer: a mountain and sun in a frame.
    Image,
    /// StoatSheet: a spreadsheet grid with a formula mark.
    Sheet,
    /// The PDF Reader: a document with a folded corner and text lines.
    Pdf,
}

/// Maps the 96-unit design grid onto a square target rectangle.
#[derive(Clone, Copy)]
struct Grid {
    ox: i32,
    oy: i32,
    size: i32,
}

impl Grid {
    fn new(rect: Rect) -> Self {
        let size = rect.w.min(rect.h);
        Self { ox: rect.x + (rect.w - size) / 2, oy: rect.y + (rect.h - size) / 2, size }
    }

    /// Design unit -> polygon fixed point length.
    fn len(&self, u: i32) -> i32 {
        (u as i64 * self.size as i64 * POLY_ONE as i64 / 96) as i32
    }

    /// Design point -> polygon fixed point position.
    fn p(&self, ux: i32, uy: i32) -> (i32, i32) {
        (self.ox * POLY_ONE + self.len(ux), self.oy * POLY_ONE + self.len(uy))
    }

    /// Design rectangle -> pixel rectangle.
    fn rect(&self, ux: i32, uy: i32, uw: i32, uh: i32) -> Rect {
        let x0 = (self.p(ux, 0).0 + POLY_ONE / 2) / POLY_ONE;
        let y0 = (self.p(0, uy).1 + POLY_ONE / 2) / POLY_ONE;
        let x1 = (self.p(ux + uw, 0).0 + POLY_ONE / 2) / POLY_ONE;
        let y1 = (self.p(0, uy + uh).1 + POLY_ONE / 2) / POLY_ONE;
        Rect::from_ltrb(x0, y0, x1, y1)
    }

    fn line(&self, c: &mut Canvas, a: (i32, i32), b: (i32, i32), width: i32, color: Color) {
        c.stroke_line_fx(self.p(a.0, a.1), self.p(b.0, b.1), self.len(width), true, color);
    }

    fn poly_line(&self, c: &mut Canvas, points: &[(i32, i32)], width: i32, color: Color) {
        for pair in points.windows(2) {
            self.line(c, pair[0], pair[1], width, color);
        }
    }

    fn polygon(&self, c: &mut Canvas, points: &[(i32, i32)], color: Color) {
        // Title bars, the taskbar, the dock and the desktop redraw these icons
        // on every frame, so the path must not touch the heap. Every icon shape
        // is a triangle or a simple quad/hexagon; the array is slack, not tight.
        const MAX_POINTS: usize = 24;
        if points.len() > MAX_POINTS {
            return;
        }
        let mut mapped = [(0i32, 0i32); MAX_POINTS];
        for (slot, &(x, y)) in mapped.iter_mut().zip(points) {
            *slot = self.p(x, y);
        }
        c.fill_polygon(&mapped[..points.len()], color);
    }

    fn center(&self, ux: i32, uy: i32) -> (i32, i32) {
        let (x, y) = self.p(ux, uy);
        (x / (POLY_ONE / 16), y / (POLY_ONE / 16)) // polygon fixed point -> circle fixed point (1/16)
    }

    fn circle(&self, c: &mut Canvas, ux: i32, uy: i32, ur: i32, color: Color) {
        let (cx, cy) = self.center(ux, uy);
        c.fill_circle_fx(cx, cy, self.len(ur) / (POLY_ONE / 16), color);
    }

    fn ring(&self, c: &mut Canvas, ux: i32, uy: i32, ur: i32, uthick: i32, color: Color) {
        let (cx, cy) = self.center(ux, uy);
        c.stroke_circle_fx(cx, cy, self.len(ur) / (POLY_ONE / 16), self.len(uthick) / (POLY_ONE / 16), color);
    }

    /// Strokes an arc of the circle at design point `(ux, uy)` with radius `ur`, from
    /// `angles.0` to `angles.1` degrees (clockwise from 3 o'clock).
    fn arc(&self, c: &mut Canvas, (ux, uy): (i32, i32), ur: i32, (start, end): (i32, i32), width: i32, color: Color) {
        let centre = self.p(ux, uy);
        let r = self.len(ur);
        let steps = ((end - start).abs() / 10).max(1);
        let mut prev = stoat_gfx::trig::polar(centre.0, centre.1, r, start);
        for i in 1..=steps {
            let next = stoat_gfx::trig::polar(centre.0, centre.1, r, start + (end - start) * i / steps);
            c.stroke_line_fx(prev, next, self.len(width), true, color);
            prev = next;
        }
    }
}

/// Draws a monochrome glyph filling `rect` (square-fitted) in `color`.
pub fn draw_glyph(c: &mut Canvas, glyph: Glyph, rect: Rect, color: Color, _theme: &Theme) {
    let g = Grid::new(rect);
    let w = 9; // standard stroke width in design units
    match glyph {
        Glyph::Close => {
            g.line(c, (22, 22), (74, 74), w, color);
            g.line(c, (74, 22), (22, 74), w, color);
        }
        Glyph::Minimize => g.line(c, (20, 66), (76, 66), w, color),
        Glyph::Maximize => c.stroke_rounded_rect(g.rect(20, 20, 56, 56), 3, (g.size / 12).max(1), color),
        Glyph::Restore => {
            g.poly_line(c, &[(34, 36), (34, 20), (76, 20), (76, 62), (60, 62)], w - 2, color);
            c.stroke_rounded_rect(g.rect(18, 34, 44, 44), 3, (g.size / 12).max(1), color);
        }
        Glyph::ChevronLeft => g.poly_line(c, &[(60, 22), (34, 48), (60, 74)], w, color),
        Glyph::ArrowUp => {
            g.line(c, (48, 76), (48, 24), w, color);
            g.poly_line(c, &[(26, 46), (48, 24), (70, 46)], w, color);
        }
        Glyph::Home => {
            g.poly_line(c, &[(16, 50), (48, 20), (80, 50)], w, color);
            g.poly_line(c, &[(26, 46), (26, 76), (70, 76), (70, 46)], w - 1, color);
        }
        Glyph::Refresh => {
            g.arc(c, (48, 50), 26, (-40, 250), w - 1, color);
            g.polygon(c, &[(64, 12), (82, 34), (52, 36)], color);
        }
        Glyph::Trash => {
            g.line(c, (20, 28), (76, 28), w, color);
            g.line(c, (38, 20), (58, 20), w - 2, color);
            g.poly_line(c, &[(26, 36), (30, 76), (66, 76), (70, 36)], w - 1, color);
        }
        Glyph::Power => {
            g.arc(c, (48, 52), 26, (-50, 230), w, color);
            g.line(c, (48, 16), (48, 50), w, color);
        }
        Glyph::Restart => {
            g.arc(c, (48, 50), 28, (-60, 220), w, color);
            g.polygon(c, &[(70, 12), (84, 40), (54, 38)], color);
        }
        Glyph::Folder => {
            g.polygon(c, &[(10, 26), (36, 26), (44, 36), (86, 36), (86, 78), (10, 78)], color.with_alpha(170));
            c.fill_rounded_rect(g.rect(10, 42, 76, 36), (g.size / 14).max(1), color);
        }
        Glyph::File => {
            g.polygon(c, &[(22, 10), (56, 10), (74, 28), (74, 86), (22, 86)], palette::text_dim());
            g.polygon(c, &[(56, 10), (74, 28), (56, 28)], palette::text_faint());
            g.line(c, (32, 48), (64, 48), 6, palette::surface());
            g.line(c, (32, 62), (64, 62), 6, palette::surface());
        }
    }
}

/// Families share a dark field and an accent edge.
fn tile_colors(icon: AppIcon) -> (Color, Color) {
    let (edge, field) = match icon {
        AppIcon::Terminal | AppIcon::Code | AppIcon::Processes => (0x91bda7, 0x29473b),
        AppIcon::Files | AppIcon::Browser | AppIcon::Image => (0x8fb8bd, 0x2a464b),
        AppIcon::Notes | AppIcon::Sheet | AppIcon::Game => (0xcbba90, 0x524632),
        AppIcon::Settings | AppIcon::About | AppIcon::Help => (0xaeb4c3, 0x39444c),
        AppIcon::Package | AppIcon::Calculator | AppIcon::Pdf => (0xd5a895, 0x593c36),
        #[cfg(feature = "security-edition")]
        AppIcon::Security => (0xd5a895, 0x593c36),
    };
    (Color::hex(edge), Color::hex(field))
}

fn app_tile(c: &mut Canvas, rect: Rect, edge: Color, _field: Color) {
    let r = (rect.w.min(rect.h) / 12).clamp(2, 4);
    // One ink ground for every application, with the category carried by the
    // edge and a short index bar. A row of differently coloured squares reads
    // as decoration; a row of stamped keys reads as a system.
    c.fill_rounded_rect(rect, r, Color::hex(0x20261f));
    c.stroke_rounded_rect(rect, r, 1, edge.with_alpha(90));
    let bar = (rect.h / 18).clamp(1, 2);
    c.fill_rounded_rect(Rect::new(rect.x + r, rect.bottom() - bar - 1, rect.w - 2 * r, bar), 1, edge.with_alpha(170));
}

/// Draws an application icon (flat tile plus glyph) filling `rect`.
pub fn draw_app_icon(c: &mut Canvas, icon: AppIcon, rect: Rect, _theme: &Theme) {
    let (edge, field) = tile_colors(icon);
    app_tile(c, rect, edge, field);
    let g = Grid::new(rect);
    let ink = Color::hex(0xf3eee0);
    let soft = edge;
    {
        let (dx, dy, main, back) = (0, 0, ink, soft);
        let o = |x: i32, y: i32| (x + dx, y + dy);
        match icon {
            AppIcon::Terminal => {
                g.poly_line(c, &[o(25, 37), o(43, 50), o(25, 63)], 7, main);
                g.line(c, o(48, 63), o(72, 63), 7, back);
                g.line(c, o(23, 26), o(73, 26), 4, back);
            }
            AppIcon::Files => {
                g.polygon(c, &[o(16, 28), o(38, 28), o(46, 38), o(80, 38), o(80, 74), o(16, 74)], back);
                c.fill_rounded_rect(g.rect(16 + dx, 42 + dy, 64, 34), (g.size / 14).max(1), main);
            }
            AppIcon::Notes => {
                c.fill_rounded_rect(g.rect(27 + dx, 18 + dy, 42, 60), (g.size / 14).max(2), main);
                if dx == 0 {
                    for (y, x1) in [(36, 59), (48, 59), (60, 47)] {
                        g.line(c, (36, y), (x1, y), 5, tile_colors(icon).1.with_alpha(220));
                    }
                }
            }
            AppIcon::Settings => {
                for (y, x) in [(28, 39), (48, 60), (68, 45)] {
                    g.line(c, o(19, y), o(77, y), 5, back);
                    g.circle(c, x + dx, y + dy, 7, main);
                }
            }
            AppIcon::Processes => {
                g.poly_line(c, &[o(20, 58), o(32, 58), o(43, 34), o(55, 68), o(65, 48), o(78, 48)], 6, main);
                g.line(c, o(20, 78), o(78, 78), 4, back);
            }
            AppIcon::Package => {
                // A box with a lid and a downward arrow: something to install.
                c.fill_rounded_rect(g.rect(22 + dx, 40 + dy, 52, 36), (g.size / 16).max(2), main);
                c.fill_rounded_rect(g.rect(18 + dx, 30 + dy, 60, 14), (g.size / 24).max(1), back);
                if dx == 0 {
                    g.line(c, (48, 14), (48, 40), 6, tile_colors(icon).1.with_alpha(230));
                    g.poly_line(c, &[(38, 32), (48, 42), (58, 32)], 6, tile_colors(icon).1.with_alpha(230));
                }
            }
            AppIcon::Browser => {
                g.ring(c, 48 + dx, 48 + dy, 30, 5, back);
                g.polygon(c, &[o(63, 32), o(54, 55), o(33, 65), o(42, 43)], main);
                g.circle(c, 48 + dx, 48 + dy, 3, field);
            }
            AppIcon::Calculator => {
                // A display bar above a grid of keys.
                c.fill_rounded_rect(g.rect(22 + dx, 18 + dy, 52, 16), (g.size / 24).max(1), main);
                for row in 0..3 {
                    for col in 0..3 {
                        g.circle(c, 28 + col * 20 + dx, 48 + row * 14 + dy, 4, if dx == 0 { back } else { main });
                    }
                }
            }
            AppIcon::Help => {
                // A question mark: the hook and the dot.
                g.poly_line(c, &[o(34, 38), o(38, 28), o(50, 24), o(62, 30), o(62, 42), o(50, 52), o(48, 62)], 8, main);
                g.circle(c, 48 + dx, 76 + dy, 5, main);
            }
            AppIcon::Code => {
                // Angle brackets around a slash: source code.
                g.poly_line(c, &[o(38, 28), o(20, 48), o(38, 68)], 8, main);
                g.poly_line(c, &[o(58, 28), o(76, 48), o(58, 68)], 8, main);
                g.line(c, o(53, 24), o(43, 72), 5, back);
            }
            #[cfg(feature = "security-edition")]
            AppIcon::Security => {
                // A shield with a check mark.
                g.polygon(c, &[o(48, 14), o(76, 24), o(76, 50), o(48, 82), o(20, 50), o(20, 24)], main);
                if dx == 0 {
                    g.poly_line(c, &[(35, 46), (45, 57), (63, 35)], 7, tile_colors(icon).1.with_alpha(230));
                }
            }
            AppIcon::Game => {
                // A cube: lit top, two shaded sides.
                g.polygon(c, &[o(48, 14), o(78, 30), o(48, 46), o(18, 30)], back);
                g.polygon(c, &[o(18, 34), o(46, 50), o(46, 82), o(18, 66)], main);
                g.polygon(c, &[o(50, 50), o(78, 34), o(78, 66), o(50, 82)], back);
            }
            AppIcon::Image => {
                // A framed landscape: sun, two hills and a horizon.
                c.stroke_rounded_rect(g.rect(17 + dx, 21 + dy, 62, 54), (g.size / 18).max(2), 4, back);
                g.circle(c, 62 + dx, 36 + dy, 6, main);
                g.poly_line(c, &[o(22, 67), o(39, 49), o(52, 62), o(62, 52), o(76, 67)], 5, main);
            }
            AppIcon::Sheet => {
                // A sheet with a header row, a filled total cell and an equals mark.
                c.fill_rounded_rect(g.rect(18 + dx, 20 + dy, 60, 58), (g.size / 20).max(2), back);
                c.fill_rounded_rect(g.rect(18 + dx, 20 + dy, 60, 14), (g.size / 20).max(2), main);
                if dx == 0 {
                    for y in [46, 60, 74] {
                        g.line(c, (24, y), (72, y), 3, tile_colors(icon).1.with_alpha(190));
                    }
                    for x in [36, 52, 68] {
                        g.line(c, (x, 36), (x, 78), 3, tile_colors(icon).1.with_alpha(190));
                    }
                    g.line(c, (42, 54), (52, 54), 4, main);
                    g.line(c, (42, 65), (52, 65), 4, main);
                }
            }
            AppIcon::Pdf => {
                // A page with a folded corner and three text lines.
                c.fill_rounded_rect(g.rect(24 + dx, 16 + dy, 48, 64), (g.size / 22).max(1), main);
                g.polygon(c, &[o(56, 16), o(72, 32), o(56, 32)], back);
                if dx == 0 {
                    for y in [44, 56, 68] {
                        g.line(c, (32, y), (62, y), 4, tile_colors(icon).1.with_alpha(220));
                    }
                }
            }
            AppIcon::About => {
                g.ring(c, 48 + dx, 48 + dy, 30, 6, main);
                g.circle(c, 48 + dx, 34 + dy, 4, main);
                c.fill_rounded_rect(g.rect(44 + dx, 44 + dy, 8, 24), (g.size / 24).max(1), main);
            }
        }
    }
}

/// Draws the system symbol from the authoritative vector artwork.
pub fn draw_logo(c: &mut Canvas, rect: Rect, _theme: &Theme) {
    let r = (rect.w.min(rect.h) / 12).clamp(2, 4);
    let forest = Color::hex(0x17352b);
    c.fill_rounded_rect(rect, r, forest);
    c.stroke_rounded_rect(rect, r, 1, Color::hex(0x9ab7a3).with_alpha(80));
    let g = Grid::new(rect);
    g.polygon(c, stoat_gfx::brand::BODY, Color::hex(0xf3eee0));
    g.polygon(c, stoat_gfx::brand::TAIL, Color::hex(0x9ab7a3));
    g.polygon(c, stoat_gfx::brand::EYE, forest);
}

/// Draws an RGBA8 image (`width` by `height`, straight alpha) scaled with
/// nearest neighbour into `rect`. The data was validated when it was loaded,
/// but the function still checks lengths itself: a short buffer draws nothing
/// instead of reading out of range. The loop is bounded by `rect`, never by
/// anything inside the image.
pub fn draw_rgba(c: &mut Canvas, width: usize, height: usize, rgba: &[u8], rect: Rect) {
    if rect.w <= 0 || rect.h <= 0 || width == 0 || height == 0 || rgba.len() < width * height * 4 {
        return;
    }
    for y in 0..rect.h as usize {
        let sy = (y * height) / rect.h as usize;
        for x in 0..rect.w as usize {
            let sx = (x * width) / rect.w as usize;
            let at = (sy * width + sx) * 4;
            let [r, g, b, a] = [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]];
            if a != 0 {
                c.put(rect.x + x as i32, rect.y + y as i32, Color::rgba(r, g, b, a));
            }
        }
    }
}
