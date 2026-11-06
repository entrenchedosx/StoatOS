//! Vector icons: UI glyphs, application icons and the TigerOS logo mark.
//!
//! Everything is drawn procedurally with the anti-aliased shape primitives on a
//! 96-unit design grid, so icons are crisp at every size and cost no image
//! assets.

use tiger_gfx::canvas::{Canvas, Paint, Surface};
use tiger_gfx::color::Color;
use tiger_gfx::geom::{Point, Rect};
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
    ChevronRight,
    ChevronUp,
    ChevronDown,
    Plus,
    Folder,
    File,
    ArrowUp,
    Home,
    Refresh,
    Trash,
    Save,
    Power,
    Restart,
    Check,
}

/// The applications that have icons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppIcon {
    Terminal,
    Files,
    Notes,
    Settings,
    About,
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
        let mapped: alloc::vec::Vec<(i32, i32)> = points.iter().map(|&(x, y)| self.p(x, y)).collect();
        c.fill_polygon(&mapped, color);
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

    fn arc(&self, c: &mut Canvas, ux: i32, uy: i32, ur: i32, start: i32, end: i32, width: i32, color: Color) {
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
pub fn draw_glyph(c: &mut Canvas, glyph: Glyph, rect: Rect, color: Color, theme: &Theme) {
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
        Glyph::ChevronRight => g.poly_line(c, &[(36, 22), (62, 48), (36, 74)], w, color),
        Glyph::ChevronUp => g.poly_line(c, &[(22, 60), (48, 34), (74, 60)], w, color),
        Glyph::ChevronDown => g.poly_line(c, &[(22, 36), (48, 62), (74, 36)], w, color),
        Glyph::Plus => {
            g.line(c, (48, 20), (48, 76), w, color);
            g.line(c, (20, 48), (76, 48), w, color);
        }
        Glyph::ArrowUp => {
            g.line(c, (48, 76), (48, 24), w, color);
            g.poly_line(c, &[(26, 46), (48, 24), (70, 46)], w, color);
        }
        Glyph::Home => {
            g.poly_line(c, &[(16, 50), (48, 20), (80, 50)], w, color);
            g.poly_line(c, &[(26, 46), (26, 76), (70, 76), (70, 46)], w - 1, color);
        }
        Glyph::Refresh => {
            g.arc(c, 48, 50, 26, -40, 250, w - 1, color);
            g.polygon(c, &[(64, 12), (82, 34), (52, 36)], color);
        }
        Glyph::Trash => {
            g.line(c, (20, 28), (76, 28), w, color);
            g.line(c, (38, 20), (58, 20), w - 2, color);
            g.poly_line(c, &[(26, 36), (30, 76), (66, 76), (70, 36)], w - 1, color);
        }
        Glyph::Save => {
            c.stroke_rounded_rect(g.rect(18, 18, 60, 60), 5, (g.size / 11).max(1), color);
            c.fill_rect(g.rect(32, 18, 30, 18), color);
            c.stroke_rounded_rect(g.rect(30, 52, 36, 26), 2, (g.size / 14).max(1), color);
        }
        Glyph::Power => {
            g.arc(c, 48, 52, 26, -50, 230, w, color);
            g.line(c, (48, 16), (48, 50), w, color);
        }
        Glyph::Restart => {
            g.arc(c, 48, 50, 28, -60, 220, w, color);
            g.polygon(c, &[(70, 12), (84, 40), (54, 38)], color);
        }
        Glyph::Check => g.poly_line(c, &[(20, 50), (40, 70), (76, 28)], w + 1, color),
        Glyph::Folder => {
            g.polygon(c, &[(10, 26), (36, 26), (44, 36), (86, 36), (86, 78), (10, 78)], theme.accent_lo);
            c.fill_rounded_rect(g.rect(10, 42, 76, 36), (g.size / 14).max(1), Paint::Vertical(theme.accent_hi, theme.accent));
        }
        Glyph::File => {
            g.polygon(c, &[(22, 10), (56, 10), (74, 28), (74, 86), (22, 86)], palette::TEXT_DIM);
            g.polygon(c, &[(56, 10), (74, 28), (56, 28)], palette::TEXT_FAINT);
            g.line(c, (32, 48), (64, 48), 6, palette::SURFACE);
            g.line(c, (32, 62), (64, 62), 6, palette::SURFACE);
        }
    }
}

/// The dark rounded tile behind application glyphs.
fn app_tile(c: &mut Canvas, rect: Rect) {
    let r = (rect.w.min(rect.h) * 22 / 100).max(2);
    c.fill_rounded_rect(rect, r, Paint::Vertical(Color::hex(0x31353E), Color::hex(0x1C1E24)));
    c.stroke_rounded_rect(rect, r, 1, Color::hex(0x434956));
}

/// Draws an application icon (tile plus glyph) filling `rect`.
pub fn draw_app_icon(c: &mut Canvas, icon: AppIcon, rect: Rect, theme: &Theme) {
    app_tile(c, rect);
    let g = Grid::new(rect);
    let accent = theme.accent;
    match icon {
        AppIcon::Terminal => {
            g.poly_line(c, &[(24, 30), (46, 48), (24, 66)], 10, accent);
            g.line(c, (52, 68), (74, 68), 10, palette::TEXT);
        }
        AppIcon::Files => {
            g.polygon(c, &[(16, 28), (38, 28), (46, 38), (80, 38), (80, 74), (16, 74)], theme.accent_lo);
            c.fill_rounded_rect(g.rect(16, 42, 64, 34), (g.size / 14).max(1), Paint::Vertical(theme.accent_hi, accent));
        }
        AppIcon::Notes => {
            c.fill_rounded_rect(g.rect(26, 16, 44, 64), (g.size / 14).max(2), palette::TEXT);
            c.fill_rounded_rect(g.rect(26, 16, 44, 16), (g.size / 14).max(2), accent);
            c.fill_rect(g.rect(26, 24, 44, 8), accent);
            g.line(c, (35, 46), (61, 46), 5, palette::TEXT_FAINT);
            g.line(c, (35, 58), (61, 58), 5, palette::TEXT_FAINT);
            g.line(c, (35, 70), (51, 70), 5, palette::TEXT_FAINT);
        }
        AppIcon::Settings => {
            for i in 0..8 {
                let angle = i * 45;
                let inner = tiger_gfx::trig::polar(0, 0, 21, angle);
                let outer = tiger_gfx::trig::polar(0, 0, 31, angle);
                g.line(c, (48 + inner.0, 48 + inner.1), (48 + outer.0, 48 + outer.1), 10, accent);
            }
            g.ring(c, 48, 48, 24, 12, accent);
        }
        AppIcon::About => {
            g.ring(c, 48, 48, 30, 6, accent);
            g.circle(c, 48, 34, 4, palette::TEXT);
            c.fill_rounded_rect(g.rect(44, 44, 8, 24), (g.size / 24).max(1), palette::TEXT);
        }
    }
}

/// Draws the TigerOS logo mark: an accent tile with three tiger-stripe slashes.
pub fn draw_logo(c: &mut Canvas, rect: Rect, theme: &Theme) {
    let r = (rect.w.min(rect.h) * 24 / 100).max(2);
    c.fill_rounded_rect(rect, r, Paint::Vertical(theme.accent_hi, theme.accent_lo));
    let g = Grid::new(rect);
    let ink = theme.on_accent.with_alpha(235);
    // Three tapered claw marks, the outer two shorter.
    for (dx, top, bottom) in [(-24, 24, 76), (0, 14, 84), (24, 24, 76)] {
        let span = bottom - top;
        g.polygon(
            c,
            &[
                (58 + dx, top),
                (64 + dx, top + span * 36 / 100),
                (38 + dx, bottom),
                (47 + dx, top + span * 44 / 100),
            ],
            ink,
        );
    }
}

/// Renders an application icon into a fresh surface of `size` x `size` pixels.
pub fn render_app_icon(icon: AppIcon, size: i32, theme: &Theme) -> Surface {
    let mut s = Surface::new(size, size);
    draw_app_icon(&mut s.canvas(), icon, Rect::new(0, 0, size, size), theme);
    s
}

/// Renders the logo into a fresh surface.
pub fn render_logo(size: i32, theme: &Theme) -> Surface {
    let mut s = Surface::new(size, size);
    draw_logo(&mut s.canvas(), Rect::new(0, 0, size, size), theme);
    s
}

/// Convenience: centre of a rectangle as a [`Point`].
pub fn centre_of(rect: Rect) -> Point {
    rect.center()
}
