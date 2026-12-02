//! Cached desktop landscapes. The procedural styles stay resolution-independent.
//! Applications embed only a small Settings preview; the full asset is shell-only.
//!
//! The drawn scenes share one silhouette model and differ in light: a low sun,
//! layered haze, five receding ridges, stars at night, and aurora ribbons that
//! pick up the user's accent. Painting happens once into the compositor's
//! background cache, so detail here costs memory at boot, not frame time.

use stoat_gfx::canvas::{Canvas, Paint, Surface};
use stoat_gfx::color::Color;
use stoat_gfx::geom::{Rect, Size};
use stoat_gfx::shape::px;
use stoat_gfx::trig::{cos_q10, sin_q10};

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

    fn scene(self) -> Scene {
        match self {
            // A green dawn with an accent-tinted aurora: the identity wallpaper.
            Self::Forest => Scene {
                sky_top: 0x081714,
                sky_bottom: 0x6f8d79,
                haze: 0xdce9d2,
                sun: 0xf4d7a2,
                sun_at: (748, 392, 38),
                ridges: [0x5d7a6b, 0x49675a, 0x365448, 0x243f36, 0x162e27],
                aurora: true,
                stars: false,
            },
            Self::Winter => Scene {
                sky_top: 0x91a5a8,
                sky_bottom: 0xece9df,
                haze: 0xffffff,
                sun: 0xfff3d2,
                sun_at: (236, 328, 34),
                ridges: [0xc4d1cb, 0xb1c2bb, 0x9cb2aa, 0x839e95, 0x688a80],
                aurora: false,
                stars: false,
            },
            Self::Midnight => Scene {
                sky_top: 0x050b14,
                sky_bottom: 0x203a3d,
                haze: 0xa8c1b9,
                sun: 0xeff4e7,
                sun_at: (742, 246, 30),
                ridges: [0x365254, 0x2d4749, 0x243c3e, 0x1b3032, 0x122628],
                aurora: false,
                stars: true,
            },
            Self::Dunes => Scene {
                sky_top: 0x39242e,
                sky_bottom: 0xd8a477,
                haze: 0xf5d3a0,
                sun: 0xffd9a7,
                sun_at: (714, 426, 74),
                ridges: [0xb58d6e, 0x9d765c, 0x83614b, 0x694b3a, 0x50382c],
                aurora: false,
                stars: false,
            },
            Self::Graphite => unreachable!("coast uses its own image"),
        }
    }
}

struct Scene {
    sky_top: u32,
    sky_bottom: u32,
    haze: u32,
    sun: u32,
    /// Centre `(x, y)` and radius, in the 1000-unit design space.
    sun_at: (i32, i32, i32),
    /// Far to near.
    ridges: [u32; 5],
    aurora: bool,
    stars: bool,
}

/// Five ridgelines in the 1000x1000 design space. The curves are interpolated
/// with a raised cosine below, so the same eleven controls read as broad hills
/// at desktop size and remain smooth in the Settings preview.
const RIDGES: [[i32; 11]; 5] = [
    [402, 366, 351, 388, 421, 398, 354, 338, 369, 412, 390],
    [478, 432, 397, 438, 493, 469, 401, 374, 414, 463, 440],
    [563, 512, 538, 590, 568, 492, 471, 509, 558, 515, 474],
    [632, 607, 642, 688, 692, 654, 614, 602, 649, 626, 590],
    [702, 742, 761, 827, 872, 838, 781, 757, 729, 764, 733],
];

const STARS: [(i32, i32, i32); 28] = [
    (74, 118, 1),
    (142, 52, 1),
    (196, 174, 1),
    (254, 96, 2),
    (318, 205, 1),
    (362, 62, 1),
    (421, 142, 1),
    (468, 84, 2),
    (512, 218, 1),
    (556, 118, 1),
    (611, 66, 1),
    (658, 166, 2),
    (704, 88, 1),
    (758, 190, 1),
    (812, 72, 1),
    (858, 138, 2),
    (902, 226, 1),
    (936, 108, 1),
    (122, 244, 1),
    (292, 274, 1),
    (402, 312, 1),
    (596, 286, 1),
    (676, 326, 1),
    (824, 272, 1),
    (884, 338, 1),
    (526, 34, 1),
    (74, 34, 1),
    (966, 48, 1),
];

/// Renders a wallpaper into the compositor's existing background cache.
pub fn render(size: Size, style: WallpaperStyle, theme: &Theme, _reserved_bottom: i32) -> Surface {
    if style == WallpaperStyle::Graphite {
        return coast(size);
    }
    let mut surface = Surface::new(size.w, size.h);
    paint_landscape(&mut surface.canvas(), Rect::new(0, 0, size.w, size.h), style, theme);
    surface
}

/// Paints the same artwork on the desktop and in the Settings preview.
pub fn paint_landscape(canvas: &mut Canvas, bounds: Rect, style: WallpaperStyle, theme: &Theme) {
    let scene = style.scene();
    canvas.fill_rect_paint(bounds, Paint::Vertical(Color::hex(scene.sky_top), Color::hex(scene.sky_bottom)));
    let point = |x: i32, y: i32| (px(bounds.x) + px(bounds.w) * x / 1000, px(bounds.y) + px(bounds.h) * y / 1000);
    let at = |x: i32, y: i32| point(x, y);

    if scene.stars {
        paint_stars(canvas, bounds);
    }
    if scene.aurora {
        paint_aurora(canvas, bounds, theme);
    }

    // The sun (or moon) sits behind the haze, so ridges cut its lower edge.
    let (sx, sy, sr) = scene.sun_at;
    let sun = at(sx, sy);
    let radius = (bounds.w.max(bounds.h) * sr / 1000).max(2);
    for (scale, alpha) in [(240, 6), (170, 8), (118, 12), (76, 20)] {
        canvas.fill_circle(sun.0 / 256, sun.1 / 256, (radius * scale / 100).max(1), Color::hex(scene.sun).with_alpha(alpha));
    }
    canvas.fill_circle(sun.0 / 256, sun.1 / 256, radius, Color::hex(scene.sun).with_alpha(if scene.stars { 235 } else { 190 }));

    // Warm/cool horizon air, then a thinner mist bank above the middle ridge.
    canvas.fill_rect_paint(
        Rect::new(bounds.x, point(0, 380).1 / 256, bounds.w, (point(0, 620).1 - point(0, 380).1) / 256),
        Paint::Vertical(Color::hex(scene.haze).with_alpha(0), Color::hex(scene.haze).with_alpha(26)),
    );
    canvas.fill_rect_paint(
        Rect::new(bounds.x, point(0, 548).1 / 256, bounds.w, (point(0, 650).1 - point(0, 548).1) / 256),
        Paint::Vertical(Color::hex(scene.haze).with_alpha(0), Color::hex(scene.haze).with_alpha(15)),
    );

    for (layer, color) in scene.ridges.into_iter().enumerate() {
        let mut edge = [(0, 0); 67];
        for i in 0..=64usize {
            let x = i as i32 * 1000 / 64;
            edge[i] = point(x, ridge_y(layer, x));
        }
        edge[65] = point(1000, 1000);
        edge[66] = point(0, 1000);
        let fill = Color::hex(color);
        // Distant ridges carry a little air; near ridges stay solid and anchor
        // the desktop icons against the brightest part of the scene.
        let fill = if layer < 2 { fill.with_alpha(214) } else { fill };
        canvas.fill_polygon(&edge, fill);
    }
}

/// A smooth point between the eleven controls of a ridge.
fn ridge_y(layer: usize, x: i32) -> i32 {
    let heights = &RIDGES[layer.min(RIDGES.len() - 1)];
    let segment = (x / 100).clamp(0, heights.len() as i32 - 2) as usize;
    let local = (x - segment as i32 * 100).clamp(0, 100);
    // Raised cosine: zero slope at every control, so the silhouette never has
    // a visible corner where two segments meet.
    let eased = (1024 - cos_q10(local * 180 / 100)) / 2;
    heights[segment] + (heights[segment + 1] - heights[segment]) * eased / 1024
}

fn paint_stars(canvas: &mut Canvas, bounds: Rect) {
    for (index, &(x, y, radius)) in STARS.iter().enumerate() {
        let sx = bounds.x + bounds.w * x / 1000;
        let sy = bounds.y + bounds.h * y / 1000;
        let alpha = 72 + (index as u32 * 47 % 128) as u8;
        canvas.fill_circle(sx, sy, radius, Color::WHITE.with_alpha(alpha));
    }
}

/// Three translucent ribbons that pick up the selected accent. They are painted
/// before the ridges, so the mountains always remain the horizon.
fn paint_aurora(canvas: &mut Canvas, bounds: Rect, theme: &Theme) {
    let point = |x: i32, y: i32| (px(bounds.x) + px(bounds.w) * x / 1000, px(bounds.y) + px(bounds.h) * y / 1000);
    for (ribbon, (base, amplitude, thickness, phase, alpha)) in
        [(238, 54, 42, 0, 32), (322, 38, 28, 90, 22), (414, 28, 18, 190, 14)].into_iter().enumerate()
    {
        let mut edge = [(0, 0); 40];
        for i in 0..=19usize {
            let x = i as i32 * 1000 / 19;
            let wave = sin_q10(x * 360 / 1000 + phase) + sin_q10(x * 720 / 1000 + phase * 2) / 3;
            edge[i] = point(x, base + amplitude * wave / 1024);
        }
        for i in 0..=19usize {
            let x = (19 - i) as i32 * 1000 / 19;
            let wave = sin_q10(x * 360 / 1000 + phase) + sin_q10(x * 720 / 1000 + phase * 2) / 3;
            let fade = 1 + (ribbon as i32 * 6);
            edge[20 + i] = point(x, base + thickness + fade + amplitude * wave / 1024);
        }
        canvas.fill_polygon(&edge, theme.accent.lighten(52).with_alpha(alpha));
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
