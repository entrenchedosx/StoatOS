//! Vector icons: UI glyphs, application icons and the TigerOS logo mark.
//!
//! Everything is drawn procedurally with the anti-aliased shape primitives on a
//! 96-unit design grid, so icons are crisp at every size and cost no image
//! assets.

use tiger_gfx::canvas::{Canvas, Paint};
use tiger_gfx::color::Color;
use tiger_gfx::geom::Rect;
use tiger_gfx::shape::POLY_ONE;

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
    #[allow(dead_code)]
    Security,
    Game,
    /// The Image Viewer: a mountain and sun in a frame.
    Image,
    /// TigerSheet: a spreadsheet grid with a formula mark.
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
        const MAX_POINTS: usize = 16;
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
        let mut prev = tiger_gfx::trig::polar(centre.0, centre.1, r, start);
        for i in 1..=steps {
            let next = tiger_gfx::trig::polar(centre.0, centre.1, r, start + (end - start) * i / steps);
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
            g.polygon(c, &[(10, 26), (36, 26), (44, 36), (86, 36), (86, 78), (10, 78)], Color::hex(0x3979AB));
            c.fill_rounded_rect(g.rect(10, 42, 76, 36), (g.size / 14).max(1), Paint::Vertical(Color::hex(0x83C5F1), Color::hex(0x4A96D1)));
        }
        Glyph::File => {
            g.polygon(c, &[(22, 10), (56, 10), (74, 28), (74, 86), (22, 86)], palette::TEXT_DIM);
            g.polygon(c, &[(56, 10), (74, 28), (56, 28)], palette::TEXT_FAINT);
            g.line(c, (32, 48), (64, 48), 6, palette::SURFACE);
            g.line(c, (32, 62), (64, 62), 6, palette::SURFACE);
        }
    }
}

/// Hue pair (top, bottom) of an application's glass tile. One family of
/// saturated but not neon colours, so the set reads as one language.
fn tile_colors(icon: AppIcon) -> (Color, Color) {
    match icon {
        AppIcon::Terminal => (Color::hex(0x3CCFB4), Color::hex(0x127C78)),
        AppIcon::Files => (Color::hex(0x62B8FA), Color::hex(0x2766C2)),
        AppIcon::Notes => (Color::hex(0xFFD36E), Color::hex(0xDF8F26)),
        AppIcon::Settings => (Color::hex(0x9AA7C6), Color::hex(0x4A5575)),
        AppIcon::Processes => (Color::hex(0x6FDDA3), Color::hex(0x1F9361)),
        AppIcon::About => (Color::hex(0xB39CFF), Color::hex(0x5B43C6)),
        AppIcon::Browser => (Color::hex(0x5CC8FF), Color::hex(0x1F5FD6)),
        AppIcon::Package => (Color::hex(0xF58FB4), Color::hex(0xB42E6B)),
        AppIcon::Calculator => (Color::hex(0xFF9E6B), Color::hex(0xC24B1A)),
        AppIcon::Help => (Color::hex(0xB6E86A), Color::hex(0x4F9A1C)),
        AppIcon::Code => (Color::hex(0x8E9BFF), Color::hex(0x3B3FC4)),
        AppIcon::Security => (Color::hex(0xFF8A80), Color::hex(0xB02A37)),
        AppIcon::Game => (Color::hex(0xD9A877), Color::hex(0x7A4F2A)),
        AppIcon::Image => (Color::hex(0x76D6C6), Color::hex(0x247A78)),
        AppIcon::Sheet => (Color::hex(0x7FCF8A), Color::hex(0x237A45)),
        AppIcon::Pdf => (Color::hex(0xF08A8A), Color::hex(0xA92F45)),
    }
}

/// A glossy rounded tile: a colour gradient, a soft highlight over the upper
/// half, a bright inner rim and a faint dark outer edge.
fn glass_tile(c: &mut Canvas, rect: Rect, top: Color, bottom: Color) {
    let r = (rect.w.min(rect.h) * 24 / 100).max(2);
    c.fill_rounded_rect(rect.outset(1), r + 1, Color::BLACK.with_alpha(70));
    c.fill_rounded_rect(rect, r, Paint::Vertical(top, bottom));
    let gloss = Rect::new(rect.x + 1, rect.y + 1, rect.w - 2, rect.h * 52 / 100);
    c.fill_rounded_rect(gloss, (r - 1).max(1), Paint::Vertical(Color::WHITE.with_alpha(78), Color::WHITE.with_alpha(6)));
    c.stroke_rounded_rect(rect, r, 1, Color::WHITE.with_alpha(84));
}

/// Draws an application icon (glass tile plus glyph) filling `rect`.
pub fn draw_app_icon(c: &mut Canvas, icon: AppIcon, rect: Rect, _theme: &Theme) {
    let (top, bottom) = tile_colors(icon);
    glass_tile(c, rect, top, bottom);
    let g = Grid::new(rect);
    let ink = Color::WHITE;
    let soft = Color::WHITE.with_alpha(150);
    let shade = bottom.darken(30).with_alpha(120);
    // Every glyph is drawn twice: a dark offset copy for depth, then the glyph.
    for (dx, dy, main, back) in [(1, 2, shade, shade), (0, 0, ink, soft)] {
        let o = |x: i32, y: i32| (x + dx, y + dy);
        match icon {
            AppIcon::Terminal => {
                g.poly_line(c, &[o(26, 32), o(46, 48), o(26, 64)], 10, main);
                g.line(c, o(52, 66), o(72, 66), 10, main);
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
                for i in 0..8 {
                    let angle = i * 45;
                    let inner = tiger_gfx::trig::polar(0, 0, 21, angle);
                    let outer = tiger_gfx::trig::polar(0, 0, 31, angle);
                    g.line(c, (48 + inner.0 + dx, 48 + inner.1 + dy), (48 + outer.0 + dx, 48 + outer.1 + dy), 10, main);
                }
                g.ring(c, 48 + dx, 48 + dy, 24, 12, main);
            }
            AppIcon::Processes => {
                for (x, height) in [(23, 24), (43, 48), (63, 36)] {
                    c.fill_rounded_rect(g.rect(x + dx, 76 - height + dy, 12, height), 2, main);
                }
                g.line(c, o(20, 80), o(80, 80), 3, back);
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
                // A globe: outer ring, the equator, and two meridian arcs.
                g.ring(c, 48 + dx, 48 + dy, 30, 6, main);
                g.line(c, o(18, 48), o(78, 48), 5, back);
                g.line(c, o(48, 18), o(48, 78), 5, back);
                g.ring(c, 48 + dx, 48 + dy, 14, 4, back);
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

/// Draws the TigerOS logo mark: an accent tile with three tiger-stripe slashes.
pub fn draw_logo(c: &mut Canvas, rect: Rect, theme: &Theme) {
    let r = (rect.w.min(rect.h) * 24 / 100).max(2);
    c.fill_rounded_rect(rect, r, Paint::Vertical(theme.accent_hi, theme.accent_lo));
    let gloss = Rect::new(rect.x + 1, rect.y + 1, rect.w - 2, rect.h * 50 / 100);
    c.fill_rounded_rect(gloss, (r - 1).max(1), Paint::Vertical(Color::WHITE.with_alpha(70), Color::WHITE.with_alpha(4)));
    c.stroke_rounded_rect(rect, r, 1, Color::WHITE.with_alpha(76));
    let g = Grid::new(rect);
    let ink = theme.on_accent.with_alpha(235);
    // Three tapered claw marks, the outer two shorter.
    for (dx, top, bottom) in [(-24, 24, 76), (0, 14, 84), (24, 24, 76)] {
        let span = bottom - top;
        g.polygon(c, &[(58 + dx, top), (64 + dx, top + span * 36 / 100), (38 + dx, bottom), (47 + dx, top + span * 44 / 100)], ink);
    }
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
