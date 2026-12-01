//! Cached desktop landscapes. The procedural styles stay resolution-independent.
//! Applications embed only a small Settings preview; the full asset is shell-only.

use stoat_gfx::canvas::{Paint, Surface};
use stoat_gfx::color::Color;
use stoat_gfx::geom::{Rect, Size};
use stoat_gfx::shape::px;

use super::theme::Theme;

/// Wallpaper choices offered in Stoat Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallpaperStyle {
    Forest,
    Winter,
    Midnight,
    Dunes,
    Graphite,
}

impl WallpaperStyle {
    pub const ALL: [Self; 5] = [Self::Forest, Self::Winter, Self::Midnight, Self::Dunes, Self::Graphite];

    pub fn name(self) -> &'static str {
        match self {
            Self::Graphite => "Coast",
            Self::Forest => "Forest",
            Self::Winter => "Winter",
            Self::Midnight => "Midnight",
            Self::Dunes => "Dunes",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("Ember") {
            return Some(Self::Dunes);
        }
        Self::ALL.into_iter().find(|style| style.name().eq_ignore_ascii_case(name))
    }

    fn colors(self) -> [u32; 6] {
        match self {
            Self::Forest => [0x243a33, 0x7a9583, 0x657f70, 0x425d50, 0x2a463b, 0x192f27],
            Self::Winter => [0x8c9c9b, 0xece9df, 0xcdd7cf, 0xaabbb3, 0x829a91, 0x607d75],
            Self::Midnight => [0x151c20, 0x3e5553, 0x324542, 0x273a36, 0x202f2c, 0x141f1c],
            Self::Dunes => [0x705b50, 0xc7ab8b, 0xb69a7c, 0x9b7f66, 0x806450, 0x644e41],
            Self::Graphite => unreachable!("coast uses its own image"),
        }
    }
}

/// Renders a wallpaper into the compositor's existing background cache.
pub fn render(size: Size, style: WallpaperStyle, _theme: &Theme, _reserved_bottom: i32) -> Surface {
    if style == WallpaperStyle::Graphite {
        return coast(size);
    }
    let mut surface = Surface::new(size.w, size.h);
    paint_landscape(&mut surface.canvas(), Rect::new(0, 0, size.w, size.h), style);
    surface
}

/// Paints the same artwork on the desktop and in the Settings preview.
pub fn paint_landscape(canvas: &mut stoat_gfx::Canvas, bounds: Rect, style: WallpaperStyle) {
    let [sky, mist, far, middle, near, foreground] = style.colors().map(Color::hex);
    canvas.fill_rect_paint(bounds, Paint::Vertical(sky, mist));
    let point = |x, y| (px(bounds.x) + px(bounds.w) * x / 1000, px(bounds.y) + px(bounds.h) * y / 1000);
    for (heights, fill) in [
        ([453, 410, 373, 416, 486, 457, 374, 345, 408, 471, 444], far),
        ([561, 508, 535, 587, 565, 489, 468, 506, 555, 512, 470], middle),
        ([620, 595, 630, 675, 679, 643, 603, 591, 637, 615, 579], near),
        ([678, 721, 735, 799, 842, 808, 753, 736, 709, 744, 713], foreground),
    ] {
        let mut edge = [point(0, 1000); 13];
        for (index, &height) in heights.iter().enumerate() {
            edge[index] = point(index as i32 * 100, height);
        }
        edge[11] = point(1000, 1000);
        canvas.fill_polygon(&edge, fill);
    }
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
