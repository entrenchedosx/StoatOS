//! Cached centre-fill coastline wallpaper and procedural alternate styles.
//! Applications embed only a small Settings preview; the full asset is shell-only.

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
            Self::Graphite => "Coast",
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
    if style == WallpaperStyle::Graphite {
        return coast(size);
    }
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
    let area = Rect::from_ltrb(gx - radius as i32, gy - radius as i32, gx + radius as i32, gy + radius as i32).intersection(&bounds);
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
            &[(px(x0), px(y0)), (px(mx + thick), px(my + thick / 3)), (px(x1), px(y1)), (px(mx - thick / 2), px(my - thick / 3))],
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
    canvas.draw_text(Fonts::LARGE, Point::new(cx - tag_w / 2, word_y + Fonts::DISPLAY.line_height + 4), tag, Color::WHITE.with_alpha(120));

    // The gradient covers every pixel with an opaque colour, so the wallpaper
    // is fully opaque and can be copied row by row.
    surface
}

/// Embedded RGB565 asset is sampled directly into the existing wallpaper cache.
/// Fixed-point bilinear centre-fill preserves aspect ratio without a decode buffer.
fn coast(size: Size) -> Surface {
    #[cfg(feature = "desktop-wallpaper")]
    const IMAGE: (i64, i64, &[u8]) = (800, 450, include_bytes!("../../../assets/wallpapers/coast.565"));
    #[cfg(not(feature = "desktop-wallpaper"))]
    const IMAGE: (i64, i64, &[u8]) = (160, 90, include_bytes!("../../../assets/wallpapers/coast-preview.565"));
    let (w, h, rgb) = IMAGE;
    let mut out = Surface::new(size.w, size.h);
    let step = ((w << 16) / i64::from(size.w.max(1))).min((h << 16) / i64::from(size.h.max(1)));
    let ox = ((w << 16) - i64::from(size.w) * step) / 2;
    let oy = ((h << 16) - i64::from(size.h) * step) / 2;
    for y in 0..size.h {
        let sy = (oy + i64::from(y) * step).clamp(0, (h - 1) << 16);
        let iy = sy >> 16;
        let fy = (sy & 65535) as u32;
        for x in 0..size.w {
            let sx = (ox + i64::from(x) * step).clamp(0, (w - 1) << 16);
            let ix = sx >> 16;
            let fx = (sx & 65535) as u32;
            let sample = |xx: i64, yy: i64, ch: usize| {
                let i = ((yy * w + xx) * 2) as usize;
                let v = u16::from_le_bytes([rgb[i], rgb[i + 1]]) as u32;
                match ch {
                    0 => ((v >> 11) * 255 + 15) / 31,
                    1 => (((v >> 5) & 63) * 255 + 31) / 63,
                    _ => ((v & 31) * 255 + 15) / 31,
                }
            };
            let channel = |ch| {
                let a = (sample(ix, iy, ch) * (65536 - fx) + sample((ix + 1).min(w - 1), iy, ch) * fx) >> 16;
                let b =
                    (sample(ix, (iy + 1).min(h - 1), ch) * (65536 - fx) + sample((ix + 1).min(w - 1), (iy + 1).min(h - 1), ch) * fx) >> 16;
                ((a * (65536 - fy) + b * fy) >> 16) as u8
            };
            out.pixels_mut()[(y * size.w + x) as usize] = Color::rgba(channel(0), channel(1), channel(2), 255).0;
        }
    }
    out
}
