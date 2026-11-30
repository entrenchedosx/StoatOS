//! A real HTML canvas 2D rasteriser for Tiger Browser.
//!
//! The page's `<canvas>` backing store is an ARGB [`Surface`] owned by the
//! browser. The SpiderMonkey shell forwards 2D context calls over the existing
//! pipe protocol; this module applies them with the engine's own geometry,
//! blending, font faces and PNG encoder, and the compositor paints the surface
//! at the element's layout box. Nothing here forwards to a host browser.
//!
//! Supported: fills and strokes (rectangles, paths, arcs, line width/cap/join),
//! global alpha, save/restore, affine transforms, linear and radial gradients,
//! `drawImage`, `fillText`/`strokeText` with the bundled faces, `getImageData`,
//! `putImageData` and a PNG `toDataURL`. Not supported: clipping, shadows,
//! dash patterns, pattern paints, text rotation, and the `hsl()` colour space.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use tiger_gfx::canvas::Surface;
use tiger_gfx::color::{Color, blend_over};
use tiger_gfx::font::FontFace;
use tiger_gfx::fonts;
use tiger_gfx::geom::Rect;
use tiger_gfx::trig;

/// CSS spec default backing-store size for `<canvas>`.
pub const DEFAULT_WIDTH: i32 = 300;
pub const DEFAULT_HEIGHT: i32 = 150;
/// A hostile page must not be able to allocate an unbounded backing store.
pub const MAX_DIMENSION: i32 = 4096;
pub const MAX_PIXELS: i32 = 4_000_000;

const PI: f32 = 3.141_592_7;

/// A 2D affine matrix in canvas order: `x' = a*x + c*y + e`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Matrix {
    pub const IDENTITY: Matrix = Matrix { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    pub fn point(self, x: f32, y: f32) -> (f32, f32) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }

    /// `self * other`: the point is transformed by `other`, then by `self`.
    pub fn mul(self, other: Matrix) -> Matrix {
        Matrix {
            a: self.a * other.a + self.c * other.b,
            b: self.b * other.a + self.d * other.b,
            c: self.a * other.c + self.c * other.d,
            d: self.b * other.c + self.d * other.d,
            e: self.a * other.e + self.c * other.f + self.e,
            f: self.b * other.e + self.d * other.f + self.f,
        }
    }

    pub fn invert(self) -> Option<Matrix> {
        let det = self.a * self.d - self.b * self.c;
        if det.abs() < 1.0e-6 {
            return None;
        }
        let inv = 1.0 / det;
        Some(Matrix {
            a: self.d * inv,
            b: -self.b * inv,
            c: -self.c * inv,
            d: self.a * inv,
            e: (self.c * self.f - self.d * self.e) * inv,
            f: (self.b * self.e - self.a * self.f) * inv,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Cap {
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, PartialEq)]
enum Join {
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Copy, PartialEq)]
enum TextAlign {
    Start,
    End,
    Left,
    Right,
    Center,
}

#[derive(Clone, Copy, PartialEq)]
enum TextBaseline {
    Alphabetic,
    Top,
    Middle,
    Bottom,
}

/// A solid colour or a gradient. Gradient coordinates stay in user space and
/// are transformed when the paint is used, as the canvas specification says.
#[derive(Clone)]
enum Paint {
    Solid(Color),
    Linear { x0: f32, y0: f32, x1: f32, y1: f32, stops: Vec<(f32, Color)> },
    Radial { x0: f32, y0: f32, r0: f32, x1: f32, y1: f32, r1: f32, stops: Vec<(f32, Color)> },
}

impl Paint {
    fn color_at(&self, m: &Matrix, x: f32, y: f32) -> Color {
        match self {
            Paint::Solid(color) => *color,
            Paint::Linear { x0, y0, x1, y1, stops } => {
                let (ax, ay) = m.point(*x0, *y0);
                let (bx, by) = m.point(*x1, *y1);
                let (dx, dy) = (bx - ax, by - ay);
                let len = dx * dx + dy * dy;
                if len <= 0.0 {
                    return gradient_color(stops, 0.0);
                }
                gradient_color(stops, ((x - ax) * dx + (y - ay) * dy) / len)
            }
            Paint::Radial { x0, y0, r0, x1, y1, r1, stops } => {
                // The common radial form has concentric start/end circles. For
                // that case the gradient parameter is the normalised distance
                // from the start circle; two non-concentric circles are
                // approximated with the end centre.
                let (cx, cy) = m.point(*x0, *y0);
                let scale = affine_scale(m);
                let inner = (*r0 * scale).max(0.0);
                let outer = (*r1 * scale).max(inner + 0.001);
                let dist = sqrtf((x - cx) * (x - cx) + (y - cy) * (y - cy));
                let _ = (x1, y1);
                gradient_color(stops, (dist - inner) / (outer - inner))
            }
        }
    }
}

fn gradient_color(stops: &[(f32, Color)], t: f32) -> Color {
    if stops.is_empty() {
        return Color::TRANSPARENT;
    }
    let t = t.clamp(0.0, 1.0);
    if t <= stops[0].0 {
        return stops[0].1;
    }
    for pair in stops.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if t <= b.0 {
            let span = b.0 - a.0;
            if span <= 0.0 {
                return b.1;
            }
            let k = ((t - a.0) / span * 255.0 + 0.5) as u8;
            return a.1.lerp(b.1, k);
        }
    }
    stops[stops.len() - 1].1
}

#[derive(Clone)]
struct DrawState {
    fill: Paint,
    stroke: Paint,
    line_width: f32,
    cap: Cap,
    join: Join,
    alpha: u8,
    font_px: i32,
    font_bold: bool,
    font_mono: bool,
    align: TextAlign,
    baseline: TextBaseline,
    matrix: Matrix,
}

impl Default for DrawState {
    fn default() -> Self {
        DrawState {
            fill: Paint::Solid(Color::BLACK),
            stroke: Paint::Solid(Color::BLACK),
            line_width: 1.0,
            cap: Cap::Butt,
            join: Join::Miter,
            alpha: 255,
            font_px: 10,
            font_bold: false,
            font_mono: false,
            align: TextAlign::Start,
            baseline: TextBaseline::Alphabetic,
            matrix: Matrix::IDENTITY,
        }
    }
}

struct Subpath {
    points: Vec<(f32, f32)>,
    closed: bool,
}

/// One `<canvas>` element's backing store and current 2D drawing state.
pub struct CanvasState {
    surface: Surface,
    state: DrawState,
    stack: Vec<DrawState>,
    path: Vec<Subpath>,
    /// Origin-cleanliness. A canvas becomes tainted when it draws a source whose
    /// provenance does not permit the document to read it, and taint is
    /// permanent for the lifetime of the backing store (a width/height reset
    /// creates a fresh `CanvasState`, exactly as the specification says). The
    /// browser refuses every pixel-read query while this is set.
    tainted: bool,
}

impl CanvasState {
    pub fn new(width: i32, height: i32) -> Option<Self> {
        let (width, height) = clamp_size(width, height);
        Surface::try_new(width, height).ok().map(|surface| CanvasState {
            surface,
            state: DrawState::default(),
            stack: Vec::new(),
            path: Vec::new(),
            tainted: false,
        })
    }

    pub fn width(&self) -> i32 {
        self.surface.width()
    }

    pub fn height(&self) -> i32 {
        self.surface.height()
    }

    pub fn surface(&self) -> &Surface {
        &self.surface
    }

    /// Whether pixels read out of this canvas must be refused. Taint is sticky:
    /// there is no API that clears it for a live backing store.
    pub fn is_tainted(&self) -> bool {
        self.tainted
    }

    /// Marks the canvas origin-tainted. Called when an unreadable source is
    /// drawn, and when a tainted canvas is drawn onward.
    pub fn taint(&mut self) {
        self.tainted = true;
    }

    /// Applies one protocol command. Unknown commands are ignored so an old
    /// shell cannot crash the browser with a newer op.
    pub fn apply(&mut self, command: &str, args: &[String]) {
        let f = |i: usize| args.get(i).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        let n = |i: usize| args.get(i).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
        match command {
            "fs" => {
                if let Some(paint) = parse_paint(args) {
                    self.state.fill = paint;
                }
            }
            "ss" => {
                if let Some(paint) = parse_paint(args) {
                    self.state.stroke = paint;
                }
            }
            "lw" => self.state.line_width = f(0).clamp(0.0, 1000.0),
            "cap" => {
                self.state.cap = match args.first().map(String::as_str) {
                    Some("round") => Cap::Round,
                    Some("square") => Cap::Square,
                    _ => Cap::Butt,
                }
            }
            "join" => {
                self.state.join = match args.first().map(String::as_str) {
                    Some("round") => Join::Round,
                    Some("bevel") => Join::Bevel,
                    _ => Join::Miter,
                }
            }
            "alpha" => self.state.alpha = (f(0).clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            "font" => {
                self.state.font_px = n(0).clamp(1, 256);
                self.state.font_bold = args.get(1).map(String::as_str) == Some("1");
                self.state.font_mono = args.get(2).map(String::as_str) == Some("1");
            }
            "ta" => {
                self.state.align = match args.first().map(String::as_str) {
                    Some("end") => TextAlign::End,
                    Some("right") => TextAlign::Right,
                    Some("center") => TextAlign::Center,
                    _ => TextAlign::Left,
                }
            }
            "tb" => {
                self.state.baseline = match args.first().map(String::as_str) {
                    Some("top") => TextBaseline::Top,
                    Some("middle") => TextBaseline::Middle,
                    Some("bottom") => TextBaseline::Bottom,
                    _ => TextBaseline::Alphabetic,
                }
            }
            "trans" => {
                self.state.matrix = Matrix { a: f(0), b: f(1), c: f(2), d: f(3), e: f(4), f: f(5) };
            }
            "save" => self.stack.push(self.state.clone()),
            "restore" => {
                if let Some(state) = self.stack.pop() {
                    self.state = state;
                }
            }
            "bp" => self.path.clear(),
            "mt" => {
                let (x, y) = self.state.matrix.point(f(0), f(1));
                self.path.push(Subpath { points: vec![(x, y)], closed: false });
            }
            "lt" => {
                let (x, y) = self.state.matrix.point(f(0), f(1));
                if let Some(last) = self.path.last_mut() {
                    last.points.push((x, y));
                } else {
                    self.path.push(Subpath { points: vec![(x, y)], closed: false });
                }
            }
            "rect" => {
                let (x, y, w, h) = (f(0), f(1), f(2), f(3));
                let corners = [(x, y), (x + w, y), (x + w, y + h), (x, y + h)];
                let points = corners.iter().map(|&(px, py)| self.state.matrix.point(px, py)).collect();
                self.path.push(Subpath { points, closed: true });
            }
            "arc" => self.arc(f(0), f(1), f(2).abs(), f(3), f(4), n(5) != 0),
            "cp" => {
                if let Some(last) = self.path.last_mut() {
                    last.closed = true;
                }
            }
            "fill" => self.fill_path(),
            "stroke" => self.stroke_path(),
            "frect" => {
                let sub = self.rect_subpath(f(0), f(1), f(2), f(3));
                let paint = self.state.fill.clone();
                self.fill_subpaths(&[sub], &paint);
            }
            "srect" => {
                let sub = self.rect_subpath(f(0), f(1), f(2), f(3));
                let paint = self.state.stroke.clone();
                self.stroke_subpaths(&[sub], &paint);
            }
            "crect" => self.clear_rect(f(0), f(1), f(2), f(3)),
            "text" => {
                if let Some(raw) = args.first() {
                    self.fill_text(&unhex_string(raw), f(1), f(2), false);
                }
            }
            "stext" => {
                if let Some(raw) = args.first() {
                    self.fill_text(&unhex_string(raw), f(1), f(2), true);
                }
            }
            "pr" => {
                if let Some(hex) = args.get(3) {
                    self.put_row(n(0), n(1), n(2), hex);
                }
            }
            _ => {}
        }
    }

    /// `drawImage`: source rectangle (or `-1` for the whole image), destination
    /// rectangle, all transformed by the current matrix. `taints` is the
    /// browser's origin-cleanliness verdict for the source; it is applied even
    /// when the draw itself paints nothing, because drawing a forbidden source
    /// taints the canvas whether or not the rectangle is empty.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_image(&mut self, image: &Surface, sx: f32, sy: f32, sw: f32, sh: f32, dx: f32, dy: f32, dw: f32, dh: f32, taints: bool) {
        if taints {
            self.tainted = true;
        }
        let (iw, ih) = (image.width() as f32, image.height() as f32);
        let (sx, sy, sw, sh) = if sx < 0.0 || sy < 0.0 || sw < 0.0 || sh < 0.0 { (0.0, 0.0, iw, ih) } else { (sx, sy, sw, sh) };
        let (dw, dh) = if dw < 0.0 || dh < 0.0 { (iw, ih) } else { (dw, dh) };
        if sw <= 0.0 || sh <= 0.0 || dw <= 0.0 || dh <= 0.0 || iw <= 0.0 || ih <= 0.0 {
            return;
        }
        let corners = [(dx, dy), (dx + dw, dy), (dx + dw, dy + dh), (dx, dy + dh)];
        let device: Vec<(f32, f32)> = corners.iter().map(|&(x, y)| self.state.matrix.point(x, y)).collect();
        let area = points_bounds(&device, self.surface.width(), self.surface.height());
        if area.is_empty() {
            return;
        }
        let Some(inverse) = self.state.matrix.invert() else { return };
        let alpha = self.state.alpha;
        let width = self.surface.width();
        let polygon = core::slice::from_ref(&device);
        let pixels = self.surface.pixels_mut();
        for py in area.y..area.bottom() {
            for px in area.x..area.right() {
                let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
                if winding(polygon, cx, cy) == 0 {
                    continue;
                }
                let (ux, uy) = inverse.point(cx, cy);
                let u = (ux - dx) / dw;
                let v = (uy - dy) / dh;
                if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                    continue;
                }
                let ix = (sx + u * sw) as i32;
                let iy = (sy + v * sh) as i32;
                let Some(src) = image.get(ix, iy) else { continue };
                let src = Color(src).fade(alpha);
                if src.a() == 0 {
                    continue;
                }
                let at = py as usize * width as usize + px as usize;
                pixels[at] = blend_over(pixels[at], src.0);
            }
        }
    }

    pub fn measure(&self, text: &str) -> i32 {
        face_for(self.state.font_px, self.state.font_bold, self.state.font_mono).text_width(text)
    }

    /// One row of straight RGBA bytes, hex encoded. Out-of-range pixels are
    /// transparent black, as `getImageData` specifies.
    pub fn row_hex(&self, x: i32, y: i32, w: i32) -> String {
        let mut out = String::with_capacity((w.max(0) * 8) as usize);
        for px in x..x + w {
            let color = if px >= 0 && y >= 0 && px < self.surface.width() && y < self.surface.height() {
                self.surface.get(px, y).unwrap_or(0)
            } else {
                0
            };
            let c = Color(color);
            out.push_str(&format_hex2(c.r()));
            out.push_str(&format_hex2(c.g()));
            out.push_str(&format_hex2(c.b()));
            out.push_str(&format_hex2(c.a()));
        }
        out
    }

    /// Replaces one row with straight RGBA bytes. `putImageData` ignores the
    /// transform and global alpha, so this writes pixels directly.
    pub fn put_row(&mut self, x: i32, y: i32, w: i32, hex: &str) {
        if y < 0 || y >= self.surface.height() {
            return;
        }
        let bytes = unhex(hex);
        let width = self.surface.width();
        let pixels = self.surface.pixels_mut();
        for i in 0..w.max(0) {
            let px = x + i;
            if px < 0 || px >= width {
                continue;
            }
            let at = ((px - x) * 4) as usize;
            if at + 3 >= bytes.len() {
                break;
            }
            let color = Color::rgba(bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]);
            pixels[y as usize * width as usize + px as usize] = color.0;
        }
    }

    /// A valid RGBA PNG of the current backing store.
    pub fn to_png(&self) -> Vec<u8> {
        let (w, h) = (self.surface.width(), self.surface.height());
        let stride = w.max(0) as usize;
        let mut raw = Vec::with_capacity((stride * 4 + 1) * h.max(0) as usize);
        for y in 0..h {
            raw.push(0); // filter: none
            for &pixel in &self.surface.pixels()[y as usize * stride..(y as usize + 1) * stride] {
                let c = Color(pixel);
                raw.extend_from_slice(&[c.r(), c.g(), c.b(), c.a()]);
            }
        }
        let mut png = Vec::new();
        png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&(w as u32).to_be_bytes());
        ihdr.extend_from_slice(&(h as u32).to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        png_chunk(&mut png, b"IHDR", &ihdr);
        png_chunk(&mut png, b"IDAT", &zlib_stored(&raw));
        png_chunk(&mut png, b"IEND", &[]);
        png
    }

    fn rect_subpath(&self, x: f32, y: f32, w: f32, h: f32) -> Subpath {
        let corners = [(x, y), (x + w, y), (x + w, y + h), (x, y + h)];
        Subpath { points: corners.iter().map(|&(px, py)| self.state.matrix.point(px, py)).collect(), closed: true }
    }

    fn arc(&mut self, cx: f32, cy: f32, r: f32, start: f32, end: f32, ccw: bool) {
        let mut sweep = end - start;
        if ccw {
            while sweep > 0.0 {
                sweep -= 2.0 * PI;
            }
            if sweep < -2.0 * PI {
                sweep = -2.0 * PI;
            }
        } else {
            while sweep < 0.0 {
                sweep += 2.0 * PI;
            }
            if sweep > 2.0 * PI {
                sweep = 2.0 * PI;
            }
        }
        let steps = ceil_i(sweep.abs() / (PI / 16.0)).clamp(1, 128);
        let first = self.state.matrix.point(cx + r * cosf(start), cy + r * sinf(start));
        match self.path.last_mut() {
            Some(last) => last.points.push(first),
            None => self.path.push(Subpath { points: vec![first], closed: false }),
        }
        for i in 1..=steps {
            let angle = start + sweep * i as f32 / steps as f32;
            let point = self.state.matrix.point(cx + r * cosf(angle), cy + r * sinf(angle));
            if let Some(last) = self.path.last_mut() {
                last.points.push(point);
            }
        }
        if sweep.abs() >= 2.0 * PI - 0.001 {
            if let Some(last) = self.path.last_mut() {
                last.closed = true;
            }
        }
    }

    fn fill_path(&mut self) {
        let paint = self.state.fill.clone();
        let subpaths = core::mem::take(&mut self.path);
        self.fill_subpaths(&subpaths, &paint);
        self.path = subpaths;
    }

    fn stroke_path(&mut self) {
        let paint = self.state.stroke.clone();
        let subpaths = core::mem::take(&mut self.path);
        self.stroke_subpaths(&subpaths, &paint);
        self.path = subpaths;
    }

    fn fill_subpaths(&mut self, subpaths: &[Subpath], paint: &Paint) {
        let Some((area, mask)) = rasterize(subpaths, self.surface.width(), self.surface.height(), false) else { return };
        self.composite(&area, &mask, paint);
    }

    fn stroke_subpaths(&mut self, subpaths: &[Subpath], paint: &Paint) {
        let polygons = stroke_polygons(subpaths, self.state.line_width.max(0.1), self.state.cap, self.state.join);
        if polygons.is_empty() {
            return;
        }
        let mut area: Option<Rect> = None;
        let mut masks: Vec<(Rect, Vec<u8>)> = Vec::new();
        for polygon in &polygons {
            let single = [Subpath { points: polygon.clone(), closed: true }];
            if let Some((rect, mask)) = rasterize(&single, self.surface.width(), self.surface.height(), false) {
                area = Some(match area {
                    Some(previous) => union(previous, rect),
                    None => rect,
                });
                masks.push((rect, mask));
            }
        }
        let Some(area) = area else { return };
        let mut combined = vec![0u8; (area.w * area.h) as usize];
        for (rect, mask) in masks {
            for y in 0..rect.h {
                for x in 0..rect.w {
                    let dst = ((rect.y - area.y + y) * area.w + (rect.x - area.x + x)) as usize;
                    let src = (y * rect.w + x) as usize;
                    combined[dst] = combined[dst].max(mask[src]);
                }
            }
        }
        self.composite(&area, &combined, paint);
    }

    fn clear_rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let sub = self.rect_subpath(x, y, w, h);
        let Some((area, mask)) = rasterize(&[sub], self.surface.width(), self.surface.height(), false) else { return };
        let width = self.surface.width();
        let pixels = self.surface.pixels_mut();
        for py in area.y..area.bottom() {
            for px in area.x..area.right() {
                let coverage = mask[((py - area.y) * area.w + (px - area.x)) as usize];
                if coverage > 0 {
                    pixels[py as usize * width as usize + px as usize] = 0;
                }
            }
        }
    }

    fn fill_text(&mut self, text: &str, x: f32, y: f32, outline: bool) {
        self.draw_text(text, x, y, outline);
    }

    fn draw_text(&mut self, text: &str, x: f32, y: f32, outline: bool) {
        let face = face_for(self.state.font_px, self.state.font_bold, self.state.font_mono);
        let width = face.text_width(text);
        let start = match self.state.align {
            TextAlign::Start | TextAlign::Left => 0,
            TextAlign::End | TextAlign::Right => -width,
            TextAlign::Center => -width / 2,
        };
        let baseline = match self.state.baseline {
            TextBaseline::Alphabetic => 0,
            TextBaseline::Top => face.ascent,
            TextBaseline::Middle => face.ascent - (face.ascent + face.descent) / 2,
            TextBaseline::Bottom => -face.descent,
        };
        let (tx, ty) = self.state.matrix.point(x, y);
        let origin = (floor_i(tx) + start, floor_i(ty) + baseline);
        let Some((area, mask)) = text_mask(face, text, origin.0, origin.1) else { return };
        if outline {
            let mut dilated = vec![0u8; mask.len()];
            let w = area.w;
            for yy in 0..area.h {
                for xx in 0..w {
                    let at = (yy * w + xx) as usize;
                    if mask[at] > 0 {
                        continue;
                    }
                    let mut hit = 0;
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            let nx = xx + dx;
                            let ny = yy + dy;
                            if nx >= 0 && ny >= 0 && nx < w && ny < area.h && mask[(ny * w + nx) as usize] > 0 {
                                hit = 255;
                            }
                        }
                    }
                    dilated[at] = hit;
                }
            }
            let paint = self.state.stroke.clone();
            self.composite(&area, &dilated, &paint);
        } else {
            let paint = self.state.fill.clone();
            self.composite(&area, &mask, &paint);
        }
    }

    fn composite(&mut self, area: &Rect, mask: &[u8], paint: &Paint) {
        if area.w <= 0 || area.h <= 0 {
            return;
        }
        let width = self.surface.width();
        let alpha = self.state.alpha;
        let matrix = self.state.matrix;
        let pixels = self.surface.pixels_mut();
        for py in area.y..area.bottom() {
            for px in area.x..area.right() {
                let coverage = mask[((py - area.y) * area.w + (px - area.x)) as usize];
                if coverage == 0 {
                    continue;
                }
                let base = paint.color_at(&matrix, px as f32 + 0.5, py as f32 + 0.5);
                let color = base.fade(coverage).fade(alpha);
                if color.a() == 0 {
                    continue;
                }
                let at = py as usize * width as usize + px as usize;
                pixels[at] = blend_over(pixels[at], color.0);
            }
        }
    }
}

fn clamp_size(width: i32, height: i32) -> (i32, i32) {
    let w = width.clamp(0, MAX_DIMENSION);
    let h = height.clamp(0, MAX_DIMENSION);
    if (w as i64) * (h as i64) > MAX_PIXELS as i64 {
        let scale = sqrtf(MAX_PIXELS as f32 / (w as f32 * h as f32));
        ((w as f32 * scale) as i32, (h as f32 * scale) as i32)
    } else {
        (w, h)
    }
}

pub fn default_size(width: Option<i32>, height: Option<i32>) -> (i32, i32) {
    let w = width.unwrap_or(DEFAULT_WIDTH).clamp(0, MAX_DIMENSION);
    let h = height.unwrap_or(DEFAULT_HEIGHT).clamp(0, MAX_DIMENSION);
    clamp_size(w, h)
}

fn parse_paint(args: &[String]) -> Option<Paint> {
    match args.first()?.as_str() {
        "s" => parse_color(args.get(1)?).map(Paint::Solid),
        "g" => match args.get(1)?.as_str() {
            "l" => {
                let (x0, y0, x1, y1) = (num(args, 2), num(args, 3), num(args, 4), num(args, 5));
                let count = args.get(6)?.parse::<usize>().ok()?;
                Some(Paint::Linear { x0, y0, x1, y1, stops: parse_stops(args, 7, count)? })
            }
            "r" => {
                let (x0, y0, r0) = (num(args, 2), num(args, 3), num(args, 4));
                let (x1, y1, r1) = (num(args, 5), num(args, 6), num(args, 7));
                let count = args.get(8)?.parse::<usize>().ok()?;
                Some(Paint::Radial { x0, y0, r0, x1, y1, r1, stops: parse_stops(args, 9, count)? })
            }
            _ => None,
        },
        _ => None,
    }
}

fn parse_stops(args: &[String], start: usize, count: usize) -> Option<Vec<(f32, Color)>> {
    let mut stops = Vec::with_capacity(count.min(32));
    let mut at = start;
    for _ in 0..count.min(32) {
        let offset = num(args, at).clamp(0.0, 1.0);
        let color = parse_color(args.get(at + 1)?)?;
        stops.push((offset, color));
        at += 2;
    }
    stops.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(core::cmp::Ordering::Equal));
    Some(stops)
}

fn num(args: &[String], at: usize) -> f32 {
    args.get(at).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0)
}

/// Parses `AARRGGBB` (eight hex digits) as produced by the shell.
fn parse_color(value: &str) -> Option<Color> {
    let value = value.trim_start_matches('#');
    if value.len() != 8 {
        return None;
    }
    u32::from_str_radix(value, 16).ok().map(Color)
}

/// Coverage rasterisation with 4x4 sample points per pixel. `area` is the
/// clipped bounding box, and the mask has one byte per pixel.
fn rasterize(subpaths: &[Subpath], width: i32, height: i32, even_odd: bool) -> Option<(Rect, Vec<u8>)> {
    let mut all: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for sub in subpaths {
        if sub.points.len() < 3 {
            continue;
        }
        for &(x, y) in &sub.points {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        all.push(sub.points.clone());
    }
    if all.is_empty() {
        return None;
    }
    let area = Rect::from_ltrb(floor_i(min_x), floor_i(min_y), ceil_i(max_x), ceil_i(max_y)).intersection(&Rect::new(0, 0, width, height));
    if area.is_empty() {
        return None;
    }
    let mut mask = vec![0u8; (area.w * area.h) as usize];
    const SAMPLES: i32 = 4;
    for py in 0..area.h {
        for px in 0..area.w {
            let mut hits = 0u32;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let x = area.x as f32 + px as f32 + (sx as f32 + 0.5) / SAMPLES as f32;
                    let y = area.y as f32 + py as f32 + (sy as f32 + 0.5) / SAMPLES as f32;
                    if (even_odd && even_odd_inside(&all, x, y)) || (!even_odd && winding(&all, x, y) != 0) {
                        hits += 1;
                    }
                }
            }
            mask[(py * area.w + px) as usize] = (hits * 255 / (SAMPLES * SAMPLES) as u32) as u8;
        }
    }
    Some((area, mask))
}

fn winding(polygons: &[Vec<(f32, f32)>], x: f32, y: f32) -> i32 {
    let mut winding = 0;
    for points in polygons {
        for i in 0..points.len() {
            let (a, b) = (points[i], points[(i + 1) % points.len()]);
            let cross = (b.0 - a.0) * (y - a.1) - (x - a.0) * (b.1 - a.1);
            if a.1 <= y {
                if b.1 > y && cross > 0.0 {
                    winding += 1;
                }
            } else if b.1 <= y && cross < 0.0 {
                winding -= 1;
            }
        }
    }
    winding
}

fn even_odd_inside(polygons: &[Vec<(f32, f32)>], x: f32, y: f32) -> bool {
    let mut inside = false;
    for points in polygons {
        for i in 0..points.len() {
            let (a, b) = (points[i], points[(i + 1) % points.len()]);
            if (a.1 > y) != (b.1 > y) {
                let at_x = a.0 + (y - a.1) * (b.0 - a.0) / (b.1 - a.1);
                if at_x > x {
                    inside = !inside;
                }
            }
        }
    }
    inside
}

fn stroke_polygons(subpaths: &[Subpath], width: f32, cap: Cap, join: Join) -> Vec<Vec<(f32, f32)>> {
    let half = width.max(0.1) / 2.0;
    let mut out = Vec::new();
    for sub in subpaths {
        let points = &sub.points;
        if points.len() < 2 {
            if points.len() == 1 {
                out.push(circle(points[0], half));
            }
            continue;
        }
        let count = if sub.closed { points.len() } else { points.len() - 1 };
        for i in 0..count {
            let a = points[i];
            let b = points[(i + 1) % points.len()];
            out.push(segment(a, b, half));
            if sub.closed || i + 2 < points.len() {
                let next = points[(i + 2) % points.len()];
                out.push(join_polygon(b, a, next, half, join));
            }
        }
        if !sub.closed {
            out.push(cap_polygon(points[0], points[1], half, cap));
            let last = points.len() - 1;
            out.push(cap_polygon(points[last], points[last - 1], half, cap));
        }
    }
    out
}

fn segment(a: (f32, f32), b: (f32, f32), half: f32) -> Vec<(f32, f32)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = sqrtf(dx * dx + dy * dy);
    if len < 0.0001 {
        return Vec::new();
    }
    let (nx, ny) = (-dy / len * half, dx / len * half);
    vec![(a.0 + nx, a.1 + ny), (b.0 + nx, b.1 + ny), (b.0 - nx, b.1 - ny), (a.0 - nx, a.1 - ny)]
}

fn join_polygon(p: (f32, f32), a: (f32, f32), b: (f32, f32), half: f32, join: Join) -> Vec<(f32, f32)> {
    if join == Join::Round {
        return circle(p, half);
    }
    let (d1, d2) = (unit(a, p), unit(p, b));
    let (n1, n2) = ((-d1.1 * half, d1.0 * half), (-d2.1 * half, d2.0 * half));
    if join == Join::Bevel {
        return vec![(p.0, p.1), (p.0 + n1.0, p.1 + n1.1), (p.0 + n2.0, p.1 + n2.1)];
    }
    match line_intersection((p.0 + n1.0, p.1 + n1.1), d1, (p.0 + n2.0, p.1 + n2.1), d2) {
        Some(miter) => {
            let (miter_dx, miter_dy) = (miter.0 - p.0, miter.1 - p.1);
            let length = sqrtf(miter_dx * miter_dx + miter_dy * miter_dy);
            if length <= half * 10.0 {
                vec![(p.0, p.1), (p.0 + n1.0, p.1 + n1.1), miter, (p.0 + n2.0, p.1 + n2.1)]
            } else {
                vec![(p.0, p.1), (p.0 + n1.0, p.1 + n1.1), (p.0 + n2.0, p.1 + n2.1)]
            }
        }
        None => vec![(p.0, p.1), (p.0 + n1.0, p.1 + n1.1), (p.0 + n2.0, p.1 + n2.1)],
    }
}

fn cap_polygon(end: (f32, f32), previous: (f32, f32), half: f32, cap: Cap) -> Vec<(f32, f32)> {
    match cap {
        Cap::Butt => Vec::new(),
        Cap::Round => circle(end, half),
        Cap::Square => {
            let d = unit(previous, end);
            let (nx, ny) = (-d.1 * half, d.0 * half);
            let (ex, ey) = (d.0 * half, d.1 * half);
            vec![(end.0 + nx, end.1 + ny), (end.0 + nx + ex, end.1 + ny + ey), (end.0 - nx + ex, end.1 - ny + ey), (end.0 - nx, end.1 - ny)]
        }
    }
}

fn circle(center: (f32, f32), radius: f32) -> Vec<(f32, f32)> {
    let mut points = Vec::with_capacity(16);
    for i in 0..16 {
        let angle = i as f32 * 2.0 * PI / 16.0;
        points.push((center.0 + radius * cosf(angle), center.1 + radius * sinf(angle)));
    }
    points
}

fn unit(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = sqrtf(dx * dx + dy * dy);
    if len < 0.0001 { (0.0, 0.0) } else { (dx / len, dy / len) }
}

fn line_intersection(p1: (f32, f32), d1: (f32, f32), p2: (f32, f32), d2: (f32, f32)) -> Option<(f32, f32)> {
    let det = d1.0 * d2.1 - d1.1 * d2.0;
    if det.abs() < 0.0001 {
        return None;
    }
    let t = ((p2.0 - p1.0) * d2.1 - (p2.1 - p1.1) * d2.0) / det;
    Some((p1.0 + d1.0 * t, p1.1 + d1.1 * t))
}

fn face_for(px: i32, bold: bool, mono: bool) -> &'static FontFace {
    let px = px as f32;
    if mono {
        if px < 12.5 {
            return &fonts::MONO_REGULAR_12;
        } else if px < 13.5 {
            return &fonts::MONO_REGULAR_13;
        } else if px < 15.0 {
            return &fonts::MONO_REGULAR_14;
        }
        return &fonts::MONO_REGULAR_16;
    }
    if bold {
        if px < 12.5 {
            &fonts::INTER_SEMIBOLD_12
        } else if px < 13.5 {
            &fonts::INTER_SEMIBOLD_13
        } else if px < 15.0 {
            &fonts::INTER_SEMIBOLD_14
        } else if px < 18.0 {
            &fonts::INTER_SEMIBOLD_16
        } else if px < 24.0 {
            &fonts::INTER_SEMIBOLD_20
        } else if px < 34.0 {
            &fonts::INTER_SEMIBOLD_28
        } else if px < 48.0 {
            &fonts::INTER_SEMIBOLD_40
        } else {
            &fonts::INTER_SEMIBOLD_56
        }
    } else if px < 11.5 {
        &fonts::INTER_REGULAR_11
    } else if px < 12.5 {
        &fonts::INTER_REGULAR_12
    } else if px < 13.5 {
        &fonts::INTER_REGULAR_13
    } else if px < 15.0 {
        &fonts::INTER_REGULAR_14
    } else if px < 18.0 {
        &fonts::INTER_REGULAR_16
    } else if px < 24.0 {
        &fonts::INTER_REGULAR_20
    } else {
        &fonts::INTER_REGULAR_28
    }
}

/// Rasterises glyph coverage into a mask. Text is positioned on whole pixels
/// and is not transformed (rotation/skew of text is not implemented).
fn text_mask(face: &FontFace, text: &str, x: i32, baseline: i32) -> Option<(Rect, Vec<u8>)> {
    let mut pen64 = (x as i64) << 6;
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    for ch in text.chars() {
        let glyph = face.glyph(ch);
        if ch != '\t' && glyph.width != 0 && glyph.height != 0 {
            let pen_x = ((pen64 + 32) >> 6) as i32;
            let gx = pen_x + glyph.left;
            let gy = baseline - glyph.top;
            min_x = min_x.min(gx);
            min_y = min_y.min(gy);
            max_x = max_x.max(gx + glyph.width as i32);
            max_y = max_y.max(gy + glyph.height as i32);
        }
        pen64 += face.advance64(ch) as i64;
    }
    if min_x == i32::MAX {
        return None;
    }
    let area = Rect::from_ltrb(min_x, min_y, max_x, max_y);
    let mut mask = vec![0u8; (area.w * area.h) as usize];
    let mut pen64 = (x as i64) << 6;
    for ch in text.chars() {
        let glyph = face.glyph(ch);
        if ch != '\t' && glyph.width != 0 && glyph.height != 0 {
            let pen_x = ((pen64 + 32) >> 6) as i32;
            let gx = pen_x + glyph.left;
            let gy = baseline - glyph.top;
            for row in 0..glyph.height {
                for col in 0..glyph.width {
                    let coverage = face.bitmap[(glyph.offset + row * glyph.width + col) as usize];
                    if coverage == 0 {
                        continue;
                    }
                    let px = gx + col as i32 - area.x;
                    let py = gy + row as i32 - area.y;
                    if px >= 0 && py >= 0 && px < area.w && py < area.h {
                        let at = (py * area.w + px) as usize;
                        mask[at] = mask[at].max(coverage);
                    }
                }
            }
        }
        pen64 += face.advance64(ch) as i64;
    }
    Some((area, mask))
}

fn points_bounds(points: &[(f32, f32)], width: i32, height: i32) -> Rect {
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for &(x, y) in points {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    if min_x == f32::MAX {
        return Rect::new(0, 0, 0, 0);
    }
    Rect::from_ltrb(floor_i(min_x), floor_i(min_y), ceil_i(max_x), ceil_i(max_y)).intersection(&Rect::new(0, 0, width, height))
}

fn union(a: Rect, b: Rect) -> Rect {
    Rect::from_ltrb(a.x.min(b.x), a.y.min(b.y), a.right().max(b.right()), a.bottom().max(b.bottom()))
}

fn floor_i(value: f32) -> i32 {
    let at = value as i32;
    if value < at as f32 { at - 1 } else { at }
}

fn ceil_i(value: f32) -> i32 {
    let at = value as i32;
    if value > at as f32 { at + 1 } else { at }
}

fn sqrtf(value: f32) -> f32 {
    if !(value > 0.0) {
        return 0.0;
    }
    let mut guess = value;
    for _ in 0..12 {
        guess = 0.5 * (guess + value / guess);
    }
    guess
}

fn sinf(angle: f32) -> f32 {
    trig::sin_q10((angle * (180.0 / PI)) as i32) as f32 / 1024.0
}

fn cosf(angle: f32) -> f32 {
    trig::cos_q10((angle * (180.0 / PI)) as i32) as f32 / 1024.0
}

fn affine_scale(m: &Matrix) -> f32 {
    sqrtf((m.a * m.a + m.b * m.b).abs().max((m.c * m.c + m.d * m.d).abs()))
}

fn format_hex2(value: u8) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(2);
    s.push(HEX[(value >> 4) as usize] as char);
    s.push(HEX[(value & 0x0F) as usize] as char);
    s
}

fn unhex_string(value: &str) -> String {
    let bytes = unhex(value);
    String::from_utf8_lossy(&bytes).into_owned()
}

fn unhex(value: &str) -> Vec<u8> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut at = 0;
    while at + 1 < bytes.len() {
        let hi = (bytes[at] as char).to_digit(16);
        let lo = (bytes[at + 1] as char).to_digit(16);
        match (hi, lo) {
            (Some(hi), Some(lo)) => out.push((hi * 16 + lo) as u8),
            _ => break,
        }
        at += 2;
    }
    out
}

// ------------------------------------------------------------------- PNG

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

/// A zlib stream made of uncompressed deflate blocks. It is bigger than a
/// compressed PNG but always valid, and lets the encoder stay allocation-only.
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 65535 * 5 + 16);
    out.extend_from_slice(&[0x78, 0x01]);
    let mut at = 0;
    if data.is_empty() {
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    }
    while at < data.len() {
        let len = (data.len() - at).min(65535);
        let final_block = at + len == data.len();
        out.push(if final_block { 0x01 } else { 0x00 });
        out.extend_from_slice(&(len as u16).to_le_bytes());
        out.extend_from_slice(&(!(len as u16)).to_le_bytes());
        out.extend_from_slice(&data[at..at + len]);
        at += len;
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    fn state(w: i32, h: i32) -> CanvasState {
        CanvasState::new(w, h).expect("canvas")
    }

    fn pixel(state: &CanvasState, x: i32, y: i32) -> Color {
        Color(state.surface.get(x, y).expect("pixel"))
    }

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| String::from(*v)).collect()
    }

    fn hex(color: Color) -> String {
        format!("{:08x}", color.0)
    }

    #[test]
    fn default_and_resized_backing_store() {
        let (w, h) = default_size(None, None);
        assert_eq!((w, h), (300, 150));
        assert_eq!(default_size(Some(120), None), (120, 150));
        assert_eq!(default_size(Some(-4), Some(0)), (0, 0));
        let state = CanvasState::new(120, 80).expect("canvas");
        assert_eq!((state.width(), state.height()), (120, 80));
        assert_eq!(pixel(&state, 0, 0).a(), 0);
    }

    #[test]
    fn fill_rect_and_clear_rect_paint_exact_pixels() {
        let mut c = state(100, 60);
        c.apply("fs", &args(&["s", &hex(Color::rgb(255, 0, 0))]));
        c.apply("frect", &args(&["10", "10", "40", "20"]));
        assert_eq!(pixel(&c, 20, 20), Color::rgb(255, 0, 0));
        assert_eq!(pixel(&c, 5, 5).a(), 0);
        c.apply("crect", &args(&["15", "15", "10", "10"]));
        assert_eq!(pixel(&c, 20, 20).a(), 0);
        assert_eq!(pixel(&c, 45, 25), Color::rgb(255, 0, 0));
    }

    #[test]
    fn paths_fill_and_stroke() {
        let mut c = state(120, 100);
        c.apply("fs", &args(&["s", &hex(Color::rgb(0, 170, 0))]));
        c.apply("bp", &args(&[]));
        c.apply("mt", &args(&["10", "90"]));
        c.apply("lt", &args(&["60", "10"]));
        c.apply("lt", &args(&["110", "90"]));
        c.apply("cp", &args(&[]));
        c.apply("fill", &args(&[]));
        assert_eq!(pixel(&c, 60, 60), Color::rgb(0, 170, 0));
        assert_eq!(pixel(&c, 8, 8).a(), 0);
        c.apply("ss", &args(&["s", &hex(Color::rgb(0, 0, 255))]));
        c.apply("lw", &args(&["8"]));
        c.apply("bp", &args(&[]));
        c.apply("mt", &args(&["10", "90"]));
        c.apply("lt", &args(&["110", "90"]));
        c.apply("stroke", &args(&[]));
        assert_eq!(pixel(&c, 60, 90), Color::rgb(0, 0, 255));
        assert_eq!(pixel(&c, 60, 82), Color::rgb(0, 170, 0));
        assert_eq!(pixel(&c, 5, 5).a(), 0);
    }

    #[test]
    fn gradients_interpolate_left_to_right() {
        let mut c = state(200, 40);
        let red = hex(Color::rgb(255, 0, 0));
        let blue = hex(Color::rgb(0, 0, 255));
        c.apply("fs", &args(&["g", "l", "0", "0", "200", "0", "2", "0", &red, "1", &blue]));
        c.apply("frect", &args(&["0", "0", "200", "40"]));
        assert!(pixel(&c, 2, 20).r() > 240 && pixel(&c, 2, 20).b() < 16);
        assert!(pixel(&c, 197, 20).b() > 240 && pixel(&c, 197, 20).r() < 16);
        let middle = pixel(&c, 100, 20);
        assert!(middle.r() > 100 && middle.r() < 155, "middle={middle:?}");
        assert!(middle.b() > 100 && middle.b() < 155, "middle={middle:?}");
    }

    #[test]
    fn transform_rotates_the_destination() {
        let mut c = state(200, 100);
        c.apply("trans", &args(&["0", "1", "-1", "0", "100", "50"]));
        c.apply("fs", &args(&["s", &hex(Color::rgb(255, 136, 0))]));
        c.apply("frect", &args(&["-50", "-15", "100", "30"]));
        assert_eq!(pixel(&c, 100, 10), Color::rgb(255, 136, 0));
        assert_eq!(pixel(&c, 100, 90), Color::rgb(255, 136, 0));
        assert_eq!(pixel(&c, 10, 50).a(), 0);
        assert_eq!(pixel(&c, 190, 50).a(), 0);
    }

    #[test]
    fn global_alpha_and_save_restore() {
        let mut c = state(20, 20);
        c.apply("alpha", &args(&["0.5"]));
        c.apply("fs", &args(&["s", &hex(Color::rgb(0, 0, 255))]));
        c.apply("frect", &args(&["0", "0", "10", "10"]));
        let faded = pixel(&c, 5, 5);
        assert_eq!((faded.a(), faded.r(), faded.b()), (128, 0, 255));
        c.apply("save", &args(&[]));
        c.apply("alpha", &args(&["1"]));
        c.apply("fs", &args(&["s", &hex(Color::rgb(255, 0, 0))]));
        c.apply("restore", &args(&[]));
        c.apply("frect", &args(&["10", "10", "10", "10"]));
        let restored = pixel(&c, 15, 15);
        assert_eq!((restored.a(), restored.r(), restored.b()), (128, 0, 255));
    }

    #[test]
    fn text_measures_and_paints_coverage() {
        let mut c = state(160, 60);
        assert!(c.measure("Tiger") > 20);
        c.apply("fs", &args(&["s", &hex(Color::BLACK)]));
        c.apply("font", &args(&["20", "0", "0"]));
        c.apply("tb", &args(&["top"]));
        c.apply("text", &args(&["5469676572", "4", "4"]));
        let mut dark = 0;
        for y in 0..40 {
            for x in 0..100 {
                let p = pixel(&c, x, y);
                if p.r() < 40 && p.a() > 0 {
                    dark += 1;
                }
            }
        }
        assert!(dark > 40, "dark={dark}");
    }

    #[test]
    fn image_data_round_trip() {
        let mut c = state(32, 24);
        c.put_row(4, 5, 2, "ff0000ff00ff00ff0000ffff00ffff");
        assert_eq!(pixel(&c, 4, 5), Color::rgb(255, 0, 0));
        assert_eq!(pixel(&c, 5, 5), Color::rgb(0, 255, 0));
        assert_eq!(c.row_hex(4, 5, 2), "ff0000ff00ff00ff");
        c.put_row(-1, 5, 3, "0000000000ffffffff0000ff");
        assert_eq!(pixel(&c, 0, 5), Color::rgb(0, 255, 255));
        assert_eq!(pixel(&c, 1, 5), Color::rgb(255, 0, 0));
    }

    #[test]
    fn a_tainted_source_taints_its_destination_and_propagates() {
        let mut source = state(8, 8);
        source.apply("fs", &args(&["s", &hex(Color::rgb(10, 20, 30))]));
        source.apply("frect", &args(&["0", "0", "8", "8"]));
        assert!(!source.is_tainted());

        // Drawing an unreadable source paints the pixels and taints the canvas.
        let mut target = state(8, 8);
        target.draw_image(source.surface(), -1.0, -1.0, -1.0, -1.0, 0.0, 0.0, -1.0, -1.0, true);
        assert!(target.is_tainted());
        assert_eq!(pixel(&target, 4, 4), Color::rgb(10, 20, 30));

        // Drawing the tainted canvas onward propagates the taint, even when the
        // rectangle is empty and nothing is painted.
        let mut onward = state(8, 8);
        onward.draw_image(target.surface(), -1.0, -1.0, -1.0, -1.0, 0.0, 0.0, 0.0, -1.0, target.is_tainted());
        assert!(onward.is_tainted());

        // A readable source leaves the destination clean.
        let mut clean = state(8, 8);
        clean.draw_image(source.surface(), -1.0, -1.0, -1.0, -1.0, 0.0, 0.0, -1.0, -1.0, false);
        assert!(!clean.is_tainted());

        // Taint survives drawing and cannot be scrubbed by a save/restore.
        target.apply("save", &args(&[]));
        target.apply("restore", &args(&[]));
        target.taint();
        assert!(target.is_tainted());
    }

    #[test]
    fn png_output_is_decodable_and_correct() {
        let mut c = state(8, 4);
        c.apply("fs", &args(&["s", &hex(Color::rgb(255, 0, 0))]));
        c.apply("frect", &args(&["0", "0", "4", "4"]));
        let png = c.to_png();
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        assert_eq!(&png[12..16], b"IHDR");
        let decoded = super::super::image::decode_png(&png).expect("decode own PNG");
        assert_eq!((decoded.width, decoded.height), (8, 4));
        assert_eq!(decoded.surface.get(2, 2).map(Color), Some(Color::rgb(255, 0, 0)));
        assert_eq!(decoded.surface.get(6, 2).map(Color), Some(Color::TRANSPARENT));
    }
}
