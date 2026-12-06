//! Cached desktop landscapes. The procedural styles stay resolution-independent.
//! Applications embed only a small Settings preview; the full asset is shell-only.
//!
//! The drawn scenes share one silhouette model and differ in light: a low sun,
//! layered haze, five receding ridges, stars at night, and aurora ribbons that
//! pick up the user's accent. Painting happens once into the compositor's
//! background cache, so detail here costs memory at boot, not frame time.
//!
//! The photographic styles are embedded baseline JPEGs decoded by the shared
//! `stoat_gfx::jpeg` decoder (the same one the Image Viewer uses), so five
//! photographs cost less boot image than the single RGB565 Coast bitmap they
//! replace. A 160x90 preview decodes for Settings thumbnails; the full 800x450
//! image is shell-only.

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
    Coast,
    Alpine,
    Rainforest,
    Meadow,
    Lagoon,
    /// The person's own picture, copied to [`PICTURE_PATH`] by the Image
    /// Viewer's Set wallpaper action. It is not in [`Self::ALL`]: the picker
    /// only lists it when that file exists.
    Picture,
}

/// The one picture slot. The kernel writes it when the person sets a wallpaper
/// from the Image Viewer; Settings reads it for the entry and its preview.
pub const PICTURE_PATH: &str = "/home/stoat/.wallpaper.jpg";

/// The `(full, preview)` JPEGs for one photographic wallpaper. A build without
/// the shell's full-wallpaper feature embeds the preview twice, which keeps the
/// image small in Settings-only userspace builds.
macro_rules! wallpaper_asset {
    ($name:literal) => {{
        #[cfg(feature = "desktop-wallpaper")]
        const PAIR: (&[u8], &[u8]) = (
            include_bytes!(concat!("../../../assets/wallpapers/", $name, ".jpg")),
            include_bytes!(concat!("../../../assets/wallpapers/", $name, "-preview.jpg")),
        );
        #[cfg(not(feature = "desktop-wallpaper"))]
        const PAIR: (&[u8], &[u8]) = (
            include_bytes!(concat!("../../../assets/wallpapers/", $name, "-preview.jpg")),
            include_bytes!(concat!("../../../assets/wallpapers/", $name, "-preview.jpg")),
        );
        PAIR
    }};
}

/// Width up to which the 160x90 preview is decoded instead of the full image.
const PREVIEW_MAX_WIDTH: i32 = 320;

impl WallpaperStyle {
    pub const ALL: [Self; 9] =
        [Self::Forest, Self::Winter, Self::Midnight, Self::Dunes, Self::Coast, Self::Alpine, Self::Rainforest, Self::Meadow, Self::Lagoon];

    pub fn name(self) -> &'static str {
        match self {
            Self::Forest => "Forest",
            Self::Winter => "Winter",
            Self::Midnight => "Midnight",
            Self::Dunes => "Dunes",
            Self::Coast => "Coast",
            Self::Alpine => "Alpine",
            Self::Rainforest => "Rainforest",
            Self::Meadow => "Meadow",
            Self::Lagoon => "Lagoon",
            Self::Picture => "Picture",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("Ember") {
            return Some(Self::Dunes);
        }
        if name.eq_ignore_ascii_case("Graphite") {
            return Some(Self::Coast);
        }
        if name.eq_ignore_ascii_case("Picture") {
            return Some(Self::Picture);
        }
        Self::ALL.into_iter().find(|style| style.name().eq_ignore_ascii_case(name))
    }

    /// The embedded `(full, preview)` JPEG for a photographic style.
    fn photo(self) -> Option<(&'static [u8], &'static [u8])> {
        Some(match self {
            Self::Coast => wallpaper_asset!("coast"),
            Self::Alpine => wallpaper_asset!("alpine"),
            Self::Rainforest => wallpaper_asset!("rainforest"),
            Self::Meadow => wallpaper_asset!("meadow"),
            Self::Lagoon => wallpaper_asset!("lagoon"),
            _ => return None,
        })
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
            // Photographic styles never reach this path: `render` decodes the
            // embedded JPEG. The Forest scene is the fallback if a decode ever
            // fails, so a damaged asset still paints a complete desktop.
            Self::Coast | Self::Alpine | Self::Rainforest | Self::Meadow | Self::Lagoon | Self::Picture => Self::Forest.scene(),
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
    if let Some((full, preview)) = style.photo() {
        let bytes = if size.w <= PREVIEW_MAX_WIDTH { preview } else { full };
        if let Ok(image) = stoat_gfx::jpeg::decode_jpeg(bytes) {
            return sample(size, &image.surface);
        }
    }
    let mut surface = Surface::new(size.w, size.h);
    paint_landscape(&mut surface.canvas(), Rect::new(0, 0, size.w, size.h), style, theme);
    surface
}

/// Decodes a user picture and samples it into a wallpaper surface, returning the
/// source dimensions so the caller can log what is really on screen. The same
/// bounded decoder the Image Viewer used to show the file handles the copy, so
/// the wallpaper is the exact picture that was opened.
/// Validates a picture without keeping its pixels: the kernel uses this before
/// copying a file into the wallpaper slot, so a bad file never replaces a good
/// wallpaper. Returns the decoded dimensions for the caller's log.
pub fn picture_dimensions(bytes: &[u8]) -> Result<(i32, i32), &'static str> {
    let image = stoat_gfx::jpeg::decode_jpeg(bytes).map_err(|_| "not a baseline JPEG")?;
    Ok((image.width as i32, image.height as i32))
}

pub fn render_picture(size: Size, bytes: &[u8]) -> Result<(Surface, i32, i32), &'static str> {
    let image = stoat_gfx::jpeg::decode_jpeg(bytes).map_err(|_| "not a baseline JPEG")?;
    let width = image.width as i32;
    let height = image.height as i32;
    Ok((sample(size, &image.surface), width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_is_explicit_and_never_a_builtin_style() {
        assert_eq!(WallpaperStyle::from_name("Picture"), Some(WallpaperStyle::Picture));
        assert_eq!(WallpaperStyle::Picture.name(), "Picture");
        assert!(!WallpaperStyle::ALL.contains(&WallpaperStyle::Picture));
        assert_eq!(WallpaperStyle::ALL.len(), 9);
    }

    #[test]
    fn a_user_jpeg_decodes_through_the_shared_decoder_at_desktop_size() {
        let photo = include_bytes!("../../../crates/stoat-gfx/testdata/photo.jpg");
        assert_eq!(picture_dimensions(photo), Ok((32, 24)), "the same bounded decoder the viewer used");
        let (surface, width, height) = render_picture(Size::new(320, 180), photo).expect("decode the user picture");
        assert_eq!((width, height), (32, 24));
        assert_eq!((surface.width(), surface.height()), (320, 180));
        assert!(picture_dimensions(b"not a jpeg").is_err());
    }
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

/// Samples a decoded photograph into the existing wallpaper cache. Fixed-point
/// bilinear centre-fill preserves the aspect ratio without a second buffer, and
/// the decoded surface is dropped as soon as the cache is painted.
fn sample(size: Size, source: &Surface) -> Surface {
    let (w, h) = (i64::from(source.size().w.max(1)), i64::from(source.size().h.max(1)));
    let pixels = source.pixels();
    let mut out = Surface::new(size.w, size.h);
    let step = ((w << 16) / i64::from(size.w.max(1))).min((h << 16) / i64::from(size.h.max(1)));
    let ox = ((w << 16) - i64::from(size.w) * step) / 2;
    let oy = ((h << 16) - i64::from(size.h) * step) / 2;
    let at = |x: i64, y: i64| pixels[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
    let target = out.pixels_mut();
    for y in 0..size.h {
        let sy = (oy + i64::from(y) * step).clamp(0, (h - 1) << 16);
        let iy = sy >> 16;
        let fy = (sy & 65535) as u32;
        for x in 0..size.w {
            let sx = (ox + i64::from(x) * step).clamp(0, (w - 1) << 16);
            let ix = sx >> 16;
            let fx = (sx & 65535) as u32;
            let p00 = at(ix, iy);
            let p10 = at(ix + 1, iy);
            let p01 = at(ix, iy + 1);
            let p11 = at(ix + 1, iy + 1);
            let channel = |shift: u32| {
                let a = (((p00 >> shift) & 255) * (65536 - fx) + ((p10 >> shift) & 255) * fx) >> 16;
                let b = (((p01 >> shift) & 255) * (65536 - fx) + ((p11 >> shift) & 255) * fx) >> 16;
                ((a * (65536 - fy) + b * fy) >> 16) as u8
            };
            target[(y * size.w + x) as usize] = Color::rgba(channel(16), channel(8), channel(0), 255).0;
        }
    }
    out
}
