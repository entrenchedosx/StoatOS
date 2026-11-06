//! Procedural desktop wallpapers.
//!
//! No image assets: each wallpaper is a gradient, a soft radial glow, a few
//! large translucent tiger-stripe bands and the TigerOS brand mark, rendered
//! once at the screen size.

use tiger_gfx::canvas::{Paint, Surface};
use tiger_gfx::color::Color;
use tiger_gfx::geom::{Point, Rect, Size};
use tiger_gfx::shape::px;

use super::icons;
use super::theme::{Fonts, Theme};

/// Wallpaper choices offered in Tiger Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallpaperStyle {
    Graphite,
    Ember,
    Midnight,
}

impl WallpaperStyle {
    pub const ALL: [WallpaperStyle; 3] = [WallpaperStyle::Graphite, WallpaperStyle::Ember, WallpaperStyle::Midnight];

    pub fn name(self) -> &'static str {
        match self {
            Self::Graphite => "Graphite",
            Self::Ember => "Ember",
            Self::Midnight => "Midnight",
        }
    }

    /// (gradient top, gradient bottom, glow colour, glow strength 0-255)
    pub fn colors(self, theme: &Theme) -> (Color, Color, Color, u32) {
        match self {
            Self::Graphite => (Color::hex(0x1A1D23), Color::hex(0x0A0B0E), theme.accent, 70),
            Self::Ember => (Color::hex(0x24150F), Color::hex(0x0B0706), Color::hex(0xFF6A1A), 105),
            Self::Midnight => (Color::hex(0x121A27), Color::hex(0x07090E), Color::hex(0x4DA3FF), 80),
        }
    }
}

/// Renders a wallpaper for a screen of `size`; `reserved_bottom` pixels (the
/// taskbar) are kept free of the brand block.
pub fn render(size: Size, style: WallpaperStyle, theme: &Theme, reserved_bottom: i32) -> Surface {
    let (top, bottom, glow, strength) = style.colors(theme);
    let mut surface = Surface::new(size.w, size.h);
    let bounds = Rect::new(0, 0, size.w, size.h);
    let mut canvas = surface.canvas();
    canvas.fill_rect_paint(bounds, Paint::Vertical(top, bottom));

    // Radial glow behind the brand block (right of centre).
    let usable_h = size.h - reserved_bottom;
    let (gx, gy) = (size.w * 70 / 100, usable_h * 46 / 100);
    let radius = (size.w.max(size.h) * 55 / 100) as i64;
    let r2 = radius * radius;
    let area = Rect::from_ltrb(gx - radius as i32, gy - radius as i32, gx + radius as i32, gy + radius as i32)
        .intersection(&bounds);
    for y in area.y..area.bottom() {
        let dy = (y - gy) as i64;
        for x in area.x..area.right() {
            let dx = (x - gx) as i64;
            let d2 = dx * dx + dy * dy;
            if d2 >= r2 {
                continue;
            }
            // (1 - d²/R²)² falls off smoothly without a square root.
            let t = ((r2 - d2) * 256 / r2) as u32; // 0..=256
            let alpha = (t * t * strength) >> 16;
            if alpha != 0 {
                canvas.put(x, y, glow.with_alpha(alpha.min(255) as u8));
            }
        }
    }

    // Tiger-stripe bands: long tapered diagonals, barely lighter than the base.
    let band_color = Color::WHITE.with_alpha(7);
    let accent_band = glow.with_alpha(16);
    let h = size.h;
    for i in 0..9i32 {
        let base_x = size.w * (i * 11 - 6) / 100;
        let lean = h * 62 / 100;
        let thick = 26 + (i * 17) % 34;
        let (x0, y0) = (base_x, h + 30);
        let (x1, y1) = (base_x + lean, -30);
        let (mx, my) = ((x0 * 42 + x1 * 58) / 100, (y0 * 42 + y1 * 58) / 100);
        let color = if i % 4 == 1 { accent_band } else { band_color };
        canvas.fill_polygon(
            &[
                (px(x0), px(y0)),
                (px(mx + thick), px(my + thick / 3)),
                (px(x1), px(y1)),
                (px(mx - thick / 2), px(my - thick / 3)),
            ],
            color,
        );
    }

    // Brand block: logo mark, wordmark and tagline.
    let logo = (size.h / 7).clamp(72, 120);
    let cx = gx;
    let cy = gy - logo / 4;
    let mark = Rect::new(cx - logo / 2, cy - logo / 2, logo, logo);
    canvas.fill_rounded_rect(mark.outset(8), logo / 4 + 8, Color::BLACK.with_alpha(46));
    icons::draw_logo(&mut canvas, mark, theme);

    let word = "TigerOS";
    let word_w = Fonts::DISPLAY.text_width(word);
    let word_y = mark.bottom() + 22;
    canvas.draw_text(Fonts::DISPLAY, Point::new(cx - word_w / 2, word_y), word, Color::WHITE.with_alpha(228));
    let tag = "Tiger Desktop";
    let tag_w = Fonts::LARGE.text_width(tag);
    canvas.draw_text(
        Fonts::LARGE,
        Point::new(cx - tag_w / 2, word_y + Fonts::DISPLAY.line_height + 4),
        tag,
        Color::WHITE.with_alpha(120),
    );

    // The gradient covers every pixel with an opaque colour, so the wallpaper
    // is fully opaque and can be copied row by row.
    drop(canvas);
    surface
}
