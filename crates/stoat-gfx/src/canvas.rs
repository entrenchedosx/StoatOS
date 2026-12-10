//! Pixel surfaces and the clipped, translated [`Canvas`] used for all drawing.

use alloc::vec;
use alloc::vec::Vec;

use crate::color::{Color, blend_over, div255};
use crate::geom::{Point, Rect, Size};

/// An owned ARGB pixel buffer.
#[derive(Clone, Debug)]
pub struct Surface {
    width: i32,
    height: i32,
    pixels: Vec<u32>,
}

impl Surface {
    /// Allocates a surface without invoking the allocation-failure handler.
    /// Callers accepting untrusted dimensions must check their own size quota.
    pub fn try_new(width: i32, height: i32) -> Result<Self, alloc::collections::TryReserveError> {
        let (width, height) = (width.max(0), height.max(0));
        let mut pixels = Vec::new();
        let length = (width as usize).saturating_mul(height as usize);
        pixels.try_reserve_exact(length)?;
        pixels.resize(length, 0);
        Ok(Self { width, height, pixels })
    }

    /// Creates a fully transparent surface. Negative sizes become zero.
    pub fn new(width: i32, height: i32) -> Self {
        Self::filled(width, height, Color::TRANSPARENT)
    }

    pub fn filled(width: i32, height: i32, color: Color) -> Self {
        let (width, height) = (width.max(0), height.max(0));
        Self { width, height, pixels: vec![color.0; width as usize * height as usize] }
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    pub fn size(&self) -> Size {
        Size::new(self.width, self.height)
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    /// Row-major pixels; the stride equals [`width`](Self::width).
    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    pub fn pixels_mut(&mut self) -> &mut [u32] {
        &mut self.pixels
    }

    /// One scan line.
    ///
    /// # Panics
    /// Panics if `y` is out of range.
    pub fn row(&self, y: i32) -> &[u32] {
        let w = self.width as usize;
        &self.pixels[y as usize * w..(y as usize + 1) * w]
    }

    /// Pixel at `(x, y)` or `None` outside the surface.
    pub fn get(&self, x: i32, y: i32) -> Option<u32> {
        (x >= 0 && y >= 0 && x < self.width && y < self.height).then(|| self.pixels[y as usize * self.width as usize + x as usize])
    }

    /// Replaces the contents with a new (transparent) buffer of the given size.
    pub fn resize(&mut self, width: i32, height: i32) {
        *self = Self::new(width, height);
    }

    /// A canvas covering the whole surface.
    pub fn canvas(&mut self) -> Canvas<'_> {
        let (w, h) = (self.width, self.height);
        Canvas::new(&mut self.pixels, w, h, w as usize)
    }
}

/// How a fill chooses its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    Solid(Color),
    /// Linear gradient from the first colour at the top to the second at the bottom.
    Vertical(Color, Color),
}

impl Paint {
    /// Colour for row `row` of a shape that is `height` rows tall.
    pub fn at(&self, row: i32, height: i32) -> Color {
        match *self {
            Paint::Solid(c) => c,
            Paint::Vertical(top, bottom) => {
                if height <= 1 {
                    top
                } else {
                    let t = (row.clamp(0, height - 1) as i64 * 255 / (height - 1) as i64) as u8;
                    top.lerp(bottom, t)
                }
            }
        }
    }
}

impl From<Color> for Paint {
    fn from(c: Color) -> Self {
        Paint::Solid(c)
    }
}

/// A mutable, clipped, origin-translated view onto a pixel buffer.
///
/// All drawing methods take coordinates in the canvas's *local* space, where
/// `(0, 0)` is the top-left of the view; anything outside the clip is silently
/// discarded. [`sub`](Canvas::sub) and [`clipped`](Canvas::clipped) create
/// narrower views without copying pixels.
pub struct Canvas<'a> {
    pixels: &'a mut [u32],
    stride: usize,
    buf_w: i32,
    buf_h: i32,
    /// Local `(0, 0)` in buffer coordinates.
    origin: Point,
    /// Local extent of this view.
    size: Size,
    /// Visible area in buffer coordinates.
    clip: Rect,
}

impl<'a> Canvas<'a> {
    /// Wraps a pixel buffer of `width` x `height` pixels with `stride` pixels per row.
    ///
    /// # Panics
    /// Panics if the buffer is too small for the stated geometry.
    pub fn new(pixels: &'a mut [u32], width: i32, height: i32, stride: usize) -> Self {
        let (width, height) = (width.max(0), height.max(0));
        assert!(stride >= width as usize, "stride smaller than width");
        let needed = if height == 0 { 0 } else { (height as usize - 1) * stride + width as usize };
        assert!(pixels.len() >= needed, "pixel buffer too small");
        Self {
            pixels,
            stride,
            buf_w: width,
            buf_h: height,
            origin: Point::new(0, 0),
            size: Size::new(width, height),
            clip: Rect::new(0, 0, width, height),
        }
    }

    /// Local size of the view.
    pub fn size(&self) -> Size {
        self.size
    }

    /// Local bounds of the view: `(0, 0, w, h)`.
    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.size.w, self.size.h)
    }

    /// A child view covering `local` (clamped by this view's clip). Its local
    /// origin is the top-left of `local`.
    pub fn sub(&mut self, local: Rect) -> Canvas<'_> {
        let view = local.translate(self.origin.x, self.origin.y);
        Canvas {
            pixels: &mut *self.pixels,
            stride: self.stride,
            buf_w: self.buf_w,
            buf_h: self.buf_h,
            origin: view.origin(),
            size: local.size(),
            clip: self.clip.intersection(&view),
        }
    }

    /// A view with the same coordinates but a narrower clip.
    pub fn clipped(&mut self, local: Rect) -> Canvas<'_> {
        let area = local.translate(self.origin.x, self.origin.y);
        Canvas {
            pixels: &mut *self.pixels,
            stride: self.stride,
            buf_w: self.buf_w,
            buf_h: self.buf_h,
            origin: self.origin,
            size: self.size,
            clip: self.clip.intersection(&area),
        }
    }

    /// Buffer geometry for the glass renderer: stride, local origin, clip and
    /// buffer size, all in buffer coordinates.
    pub(crate) fn raw_geometry(&self) -> (usize, Point, Rect, i32, i32) {
        (self.stride, self.origin, self.clip, self.buf_w, self.buf_h)
    }

    /// The whole underlying pixel buffer. The glass renderer reads outside the
    /// clip on purpose (it needs the scene around the area it frosts).
    pub(crate) fn raw_pixels(&mut self) -> &mut [u32] {
        &mut *self.pixels
    }

    /// Raw buffer geometry and pixels for a trusted native rasteriser.
    ///
    /// This is the only public way to write canvas pixels without using the
    /// draw methods. The caller is responsible for honouring `clip` and
    /// `origin` exactly as the drawing methods do; the shaped-text build uses
    /// it to let the FreeType bridge composite glyph coverage in place. It is
    /// feature-gated so the kernel never exposes its framebuffer this way.
    #[cfg(feature = "shaped-text")]
    pub fn raw_canvas(&mut self) -> RawCanvas<'_> {
        RawCanvas {
            pixels: &mut *self.pixels,
            stride: self.stride,
            width: self.buf_w,
            height: self.buf_h,
            origin_x: self.origin.x,
            origin_y: self.origin.y,
            clip: self.clip,
        }
    }

    /// Converts a local rectangle to buffer coordinates, intersected with the clip.
    #[inline]
    pub(crate) fn visible(&self, local: Rect) -> Rect {
        local.translate(self.origin.x, self.origin.y).intersection(&self.clip)
    }

    /// The visible part of the view in local coordinates.
    pub fn visible_local(&self) -> Rect {
        self.clip.translate(-self.origin.x, -self.origin.y)
    }

    #[inline]
    fn index(&self, bx: i32, by: i32) -> usize {
        by as usize * self.stride + bx as usize
    }

    /// Mutable pixels of buffer row `by` over `[bx0, bx1)`. The caller must have
    /// clipped the range with [`visible`](Self::visible).
    #[inline]
    pub(crate) fn span_mut(&mut self, by: i32, bx0: i32, bx1: i32) -> &mut [u32] {
        debug_assert!(by >= 0 && by < self.buf_h && bx0 >= 0 && bx1 <= self.buf_w && bx0 <= bx1);
        let start = self.index(bx0, by);
        &mut self.pixels[start..start + (bx1 - bx0) as usize]
    }

    /// Reads a pixel at a local position (`None` if clipped away).
    pub fn pixel(&self, x: i32, y: i32) -> Option<u32> {
        let (bx, by) = (x + self.origin.x, y + self.origin.y);
        self.clip.contains(Point::new(bx, by)).then(|| self.pixels[self.index(bx, by)])
    }

    /// Writes a pixel, replacing the old value (no blending).
    pub fn set(&mut self, x: i32, y: i32, color: Color) {
        let (bx, by) = (x + self.origin.x, y + self.origin.y);
        if self.clip.contains(Point::new(bx, by)) {
            let i = self.index(bx, by);
            self.pixels[i] = color.0;
        }
    }

    /// Composites a colour over the pixel at a local position.
    pub fn put(&mut self, x: i32, y: i32, color: Color) {
        let (bx, by) = (x + self.origin.x, y + self.origin.y);
        if self.clip.contains(Point::new(bx, by)) {
            let i = self.index(bx, by);
            self.pixels[i] = blend_over(self.pixels[i], color.0);
        }
    }

    /// Composites `color` over a pixel with extra `coverage` (0-255), for
    /// anti-aliased edges.
    pub(crate) fn put_coverage(&mut self, x: i32, y: i32, color: Color, coverage: u32) {
        let (bx, by) = (x + self.origin.x, y + self.origin.y);
        if self.clip.contains(Point::new(bx, by)) {
            let i = self.index(bx, by);
            self.pixels[i] = crate::color::blend_over_coverage(self.pixels[i], color.0, coverage);
        }
    }

    /// Composites `color` through a per-pixel coverage mask. `mask` is one
    /// byte per pixel, row-major, for `rect.w * rect.h`; it is used to paint
    /// anti-aliased vector shapes without exposing the raw pixel buffer.
    pub fn fill_mask(&mut self, rect: Rect, mask: &[u8], color: Color) {
        if rect.w <= 0 || rect.h <= 0 || mask.len() < rect.w as usize * rect.h as usize {
            return;
        }
        let vis = rect.intersection(&self.visible_local());
        if vis.is_empty() {
            return;
        }
        for y in vis.y..vis.bottom() {
            let row = (y - rect.y) as usize * rect.w as usize;
            for x in vis.x..vis.right() {
                let coverage = mask[row + (x - rect.x) as usize] as u32;
                if coverage > 0 {
                    self.put_coverage(x, y, color, coverage);
                }
            }
        }
    }

    /// Replaces the whole visible area with `color` (no blending).
    pub fn clear(&mut self, color: Color) {
        let clip = self.clip;
        for by in clip.y..clip.bottom() {
            self.span_mut(by, clip.x, clip.right()).fill(color.0);
        }
    }

    /// Fills a rectangle, compositing translucent colours.
    pub fn fill_rect(&mut self, rect: Rect, color: Color) {
        self.fill_rect_paint(rect, Paint::Solid(color));
    }

    /// Fills a rectangle with a solid colour or vertical gradient.
    pub fn fill_rect_paint(&mut self, rect: Rect, paint: Paint) {
        let vis = self.visible(rect);
        if vis.is_empty() {
            return;
        }
        let (top, h) = (rect.y + self.origin.y, rect.h);
        for by in vis.y..vis.bottom() {
            let color = paint.at(by - top, h);
            let span = self.span_mut(by, vis.x, vis.right());
            if color.is_opaque() {
                span.fill(color.0);
            } else if color.a() != 0 {
                for px in span {
                    *px = blend_over(*px, color.0);
                }
            }
        }
    }

    /// Horizontal line of `len` pixels starting at `(x, y)`.
    pub fn hline(&mut self, x: i32, y: i32, len: i32, color: Color) {
        self.fill_rect(Rect::new(x, y, len, 1), color);
    }

    /// Vertical line of `len` pixels starting at `(x, y)`.
    pub fn vline(&mut self, x: i32, y: i32, len: i32, color: Color) {
        self.fill_rect(Rect::new(x, y, 1, len), color);
    }

    /// Rectangle outline `thickness` pixels wide, drawn inside `rect`.
    pub fn stroke_rect(&mut self, rect: Rect, thickness: i32, color: Color) {
        let t = thickness.clamp(0, rect.w.min(rect.h) / 2 + 1);
        if t == 0 || rect.is_empty() {
            return;
        }
        let (top, rest) = rect.split_top(t);
        let (middle, bottom) = rest.split_bottom(t);
        self.fill_rect(top, color);
        self.fill_rect(bottom, color);
        let (left, rest) = middle.split_left(t);
        let (_, right) = rest.split_right(t);
        self.fill_rect(left, color);
        self.fill_rect(right, color);
    }

    /// 1-pixel line between two points (Bresenham), composited.
    pub fn line(&mut self, a: Point, b: Point, color: Color) {
        let (mut x, mut y) = (a.x, a.y);
        let dx = (b.x - a.x).abs();
        let dy = -(b.y - a.y).abs();
        let sx = if a.x < b.x { 1 } else { -1 };
        let sy = if a.y < b.y { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            self.put(x, y, color);
            if x == b.x && y == b.y {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    /// Copies `src` (all of it) to `dst`, compositing per pixel alpha.
    pub fn blit(&mut self, src: &Surface, dst: Point) {
        self.blit_rect(src, src.bounds(), dst);
    }

    /// Copies a sub-rectangle of `src` to `dst`, compositing per pixel alpha.
    pub fn blit_rect(&mut self, src: &Surface, src_rect: Rect, dst: Point) {
        self.blit_impl(src, src_rect, dst, false);
    }

    /// Composites a bounded surface with compositor-owned opacity. No temporary
    /// buffer or client-controlled alpha policy is needed.
    pub fn blit_rect_opacity(&mut self, src: &Surface, src_rect: Rect, dst: Point, opacity: u8) {
        let src_rect = src_rect.intersection(&src.bounds());
        let vis = self.visible(Rect::new(dst.x, dst.y, src_rect.w, src_rect.h));
        let dx = src_rect.x - (dst.x + self.origin.x);
        let dy = src_rect.y - (dst.y + self.origin.y);
        for by in vis.y..vis.bottom() {
            let row = src.row(by + dy);
            let from = (vis.x + dx) as usize;
            let out = self.span_mut(by, vis.x, vis.right());
            for (d, &s) in out.iter_mut().zip(&row[from..from + vis.w as usize]) {
                // Effective alpha of this source pixel under the compositor's opacity.
                let alpha = div255((s >> 24) * opacity as u32);
                if alpha == 0 {
                    continue;
                }
                if *d >> 24 == 255 {
                    // Opaque destination (the usual case: the back buffer): the
                    // exact `div255(d * (255 - a) + s * a)` of `blend_over`, with
                    // red and blue computed together in two 16-bit lanes.
                    let ia = 255 - alpha;
                    let t = (*d & 0x00FF_00FF) * ia + (s & 0x00FF_00FF) * alpha + 0x0080_0080;
                    let rb = (t + ((t >> 8) & 0x00FF_00FF)) >> 8 & 0x00FF_00FF;
                    let g = div255(((*d >> 8) & 0xFF) * ia + ((s >> 8) & 0xFF) * alpha);
                    *d = 0xFF00_0000 | rb | g << 8;
                } else {
                    *d = blend_over(*d, Color(s).fade(opacity).0);
                }
            }
        }
    }

    /// Like [`blit_rect`](Self::blit_rect) but treats the source as opaque and
    /// copies rows verbatim (much faster; used for window interiors).
    pub fn blit_opaque(&mut self, src: &Surface, src_rect: Rect, dst: Point) {
        self.blit_impl(src, src_rect, dst, true);
    }

    /// Draws all of `src` into `dst`, scaling with nearest-neighbour sampling.
    /// Pixels are composited, so transparent images keep the background. Used
    /// by the browser for an image whose CSS box differs from its pixel size.
    pub fn blit_image_scaled(&mut self, src: &Surface, dst: Rect) {
        if dst.w <= 0 || dst.h <= 0 || src.width() <= 0 || src.height() <= 0 {
            return;
        }
        let vis = self.visible(dst);
        if vis.is_empty() {
            return;
        }
        let left = dst.x + self.origin.x;
        let top = dst.y + self.origin.y;
        for by in vis.y..vis.bottom() {
            let sy = ((by - top) as i64 * i64::from(src.height()) / i64::from(dst.h)) as i32;
            for bx in vis.x..vis.right() {
                let sx = ((bx - left) as i64 * i64::from(src.width()) / i64::from(dst.w)) as i32;
                if let Some(pixel) = src.get(sx, sy) {
                    let at = self.index(bx, by);
                    self.pixels[at] = blend_over(self.pixels[at], pixel);
                }
            }
        }
    }

    /// Blits `src` through an affine transform. `matrix` maps source-local
    /// pixel coordinates to this canvas's local coordinates as
    /// `(a*x + c*y + e, b*x + d*y + f)`. Sampling is nearest-neighbour and
    /// `opacity` multiplies every source pixel's alpha, which is how the
    /// browser composites a transformed, semi-transparent stacking layer.
    pub fn blit_transformed(&mut self, src: &Surface, matrix: [f32; 6], opacity: u8) {
        let [a, b, c, d, e, f] = matrix;
        let det = a * d - b * c;
        if det.abs() < 1.0e-6 || opacity == 0 || src.width() <= 0 || src.height() <= 0 {
            return;
        }
        let w = src.width() as f32;
        let h = src.height() as f32;
        let corners = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)];
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (x, y) in corners {
            let px = a * x + c * y + e;
            let py = b * x + d * y + f;
            min_x = min_x.min(px);
            min_y = min_y.min(py);
            max_x = max_x.max(px);
            max_y = max_y.max(py);
        }
        let area = Rect::from_ltrb(floor_i32(min_x) - 1, floor_i32(min_y) - 1, ceil_i32(max_x) + 1, ceil_i32(max_y) + 1);
        let vis = self.visible(area);
        if vis.is_empty() {
            return;
        }
        let inv_det = 1.0 / det;
        // Translate + scale is the common compositor case (a CSS animation
        // without rotation or skew). Its inverse matrix maps destination
        // columns straight to source columns, so resolve those once instead of
        // multiplying by the full inverse for every pixel of every frame.
        if b == 0.0 && c == 0.0 && a != 0.0 && d != 0.0 {
            let (inv_a, inv_d) = (1.0 / a, 1.0 / d);
            let mut columns = Vec::with_capacity(vis.w as usize);
            for bx in vis.x..vis.right() {
                columns.push(floor_i32(((bx - self.origin.x) as f32 + 0.5 - e) * inv_a));
            }
            for by in vis.y..vis.bottom() {
                let y = (by - self.origin.y) as f32 + 0.5;
                let sy = floor_i32((y - f) * inv_d);
                if sy < 0 || sy >= src.height() {
                    continue;
                }
                let row = src.row(sy);
                for (index, bx) in (vis.x..vis.right()).enumerate() {
                    let sx = columns[index];
                    if sx < 0 || sx >= src.width() {
                        continue;
                    }
                    let color = Color(row[sx as usize]).fade(opacity);
                    if color.a() == 0 {
                        continue;
                    }
                    let at = self.index(bx, by);
                    self.pixels[at] = blend_over(self.pixels[at], color.0);
                }
            }
            return;
        }
        for by in vis.y..vis.bottom() {
            let y = (by - self.origin.y) as f32 + 0.5;
            for bx in vis.x..vis.right() {
                let x = (bx - self.origin.x) as f32 + 0.5;
                let dx = x - e;
                let dy = y - f;
                let sx = floor_i32((d * dx - c * dy) * inv_det);
                let sy = floor_i32((-b * dx + a * dy) * inv_det);
                let Some(pixel) = src.get(sx, sy) else { continue };
                let color = Color(pixel).fade(opacity);
                if color.a() == 0 {
                    continue;
                }
                let at = self.index(bx, by);
                self.pixels[at] = blend_over(self.pixels[at], color.0);
            }
        }
    }

    /// Copies a rectangle of raw pixels (`src` holds `src_height` rows of
    /// `src_width` pixels) to `dst`, forcing every copied pixel opaque. For
    /// pixels that come from outside the compositor, whose alpha must not be
    /// able to reveal what is beneath a window. Rows or columns outside `src`
    /// are skipped, and a `src` too short for its stated size draws nothing.
    pub fn blit_pixels_opaque(&mut self, src: &[u32], src_width: i32, src_height: i32, src_rect: Rect, dst: Point) {
        if src_width <= 0 || src_height <= 0 || src.len() < src_width as usize * src_height as usize {
            return;
        }
        let src_rect = src_rect.intersection(&Rect::new(0, 0, src_width, src_height));
        let vis = self.visible(Rect::new(dst.x, dst.y, src_rect.w, src_rect.h));
        if vis.is_empty() {
            return;
        }
        let dx = src_rect.x - (dst.x + self.origin.x);
        let dy = src_rect.y - (dst.y + self.origin.y);
        for by in vis.y..vis.bottom() {
            let row = (by + dy) as usize * src_width as usize;
            let from = row + (vis.x + dx) as usize;
            let out = self.span_mut(by, vis.x, vis.right());
            for (d, &s) in out.iter_mut().zip(&src[from..from + vis.w as usize]) {
                *d = s | 0xff00_0000;
            }
        }
    }

    fn blit_impl(&mut self, src: &Surface, src_rect: Rect, dst: Point, opaque: bool) {
        let src_rect = src_rect.intersection(&src.bounds());
        let dst_rect = Rect::new(dst.x, dst.y, src_rect.w, src_rect.h);
        let vis = self.visible(dst_rect);
        if vis.is_empty() {
            return;
        }
        // Offset from buffer coordinates back to the source.
        let dx = src_rect.x - (dst.x + self.origin.x);
        let dy = src_rect.y - (dst.y + self.origin.y);
        for by in vis.y..vis.bottom() {
            let sy = by + dy;
            let sx0 = vis.x + dx;
            let src_row = &src.row(sy)[sx0 as usize..(sx0 + vis.w) as usize];
            let out = self.span_mut(by, vis.x, vis.right());
            if opaque {
                out.copy_from_slice(src_row);
            } else {
                for (d, &s) in out.iter_mut().zip(src_row) {
                    *d = blend_over(*d, s);
                }
            }
        }
    }

    /// The whole underlying buffer in local coordinates. The glass renderer
    /// clamps what it samples to this, so an offscreen body must know it too.
    pub fn buffer_bounds(&self) -> Rect {
        let (_, origin, _, w, h) = self.raw_geometry();
        Rect::new(origin.x, origin.y, w, h)
    }

    /// Copies `src` (buffer coordinates) out of this canvas into `dst` at `at`,
    /// replacing those pixels outright. The inverse of
    /// [`blit_opaque`](Self::blit_opaque): the compositor uses it to capture the
    /// scene under a window into an offscreen surface, so a glass body can be
    /// rendered there from exactly the pixels it would have sampled.
    ///
    /// Returns whether anything was copied.
    pub fn copy_out_rect(&mut self, src: Rect, dst: &mut Surface, at: Point) -> bool {
        let (stride, _origin, _clip, buf_w, buf_h) = self.raw_geometry();
        let src = src.intersection(&Rect::new(0, 0, buf_w, buf_h));
        let dst_rect = Rect::new(at.x, at.y, src.w, src.h).intersection(&dst.bounds());
        if dst_rect.is_empty() {
            return false;
        }
        let dst_stride = dst.width() as usize;
        let pixels = self.raw_pixels();
        let out = dst.pixels_mut();
        let w = dst_rect.w as usize;
        for y in 0..dst_rect.h {
            let sy = (src.y + dst_rect.y + y - at.y) as usize;
            let from = sy * stride + (src.x + dst_rect.x - at.x) as usize;
            let to = (dst_rect.y + y) as usize * dst_stride + dst_rect.x as usize;
            out[to..to + w].copy_from_slice(&pixels[from..from + w]);
        }
        true
    }

    /// Multiplies the alpha of every pixel in `rect` by `factor / 255`.
    pub fn fade_rect(&mut self, rect: Rect, factor: u8) {
        let vis = self.visible(rect);
        for by in vis.y..vis.bottom() {
            for px in self.span_mut(by, vis.x, vis.right()) {
                *px = Color(*px).fade(factor).0;
            }
        }
    }
}

#[inline]
fn floor_i32(value: f32) -> i32 {
    let truncated = value as i32;
    if truncated as f32 > value { truncated - 1 } else { truncated }
}

#[inline]
fn ceil_i32(value: f32) -> i32 {
    let truncated = value as i32;
    if (truncated as f32) < value { truncated + 1 } else { truncated }
}

/// A raw, feature-gated view of a canvas buffer.
///
/// Coordinates accepted by a native rasteriser are canvas-local; buffer
/// coordinates are `local + origin`, and only pixels inside `clip` may be
/// written. `stride` and `height` describe the whole buffer, not the view.
#[cfg(feature = "shaped-text")]
#[derive(Debug)]
pub struct RawCanvas<'a> {
    pub pixels: &'a mut [u32],
    pub stride: usize,
    pub width: i32,
    pub height: i32,
    pub origin_x: i32,
    pub origin_y: i32,
    /// Visible area in buffer coordinates.
    pub clip: Rect,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallible_surface_checks_capacity_and_zero_initializes() {
        let surface = Surface::try_new(17, 11).unwrap();
        assert_eq!(surface.size(), Size::new(17, 11));
        assert_eq!(surface.pixels(), &[0; 187]);
        assert!(Surface::try_new(i32::MAX, i32::MAX).is_err());
        assert!(Surface::try_new(-1, 4).unwrap().pixels().is_empty());
    }

    const RED: Color = Color::rgb(255, 0, 0);
    const BLUE: Color = Color::rgb(0, 0, 255);

    fn count(s: &Surface, color: Color) -> usize {
        s.pixels().iter().filter(|&&p| p == color.0).count()
    }

    #[test]
    fn fill_mask_clips_and_composites_coverage() {
        let mut s = Surface::filled(10, 10, Color::BLACK);
        let mask = [255u8, 255, 255, 255, 255, 255, 255, 255, 255];
        s.canvas().fill_mask(Rect::new(8, 8, 3, 3), &mask, RED);
        // Only the four pixels inside the surface are written.
        assert_eq!(count(&s, RED), 4);
        let mut half = Surface::filled(2, 1, Color::BLACK);
        half.canvas().fill_mask(Rect::new(0, 0, 2, 1), &[0, 128], RED);
        assert_eq!(half.get(0, 0), Some(Color::BLACK.0));
        let blended = half.get(1, 0).expect("pixel");
        let red = (blended >> 16) as u8;
        assert!((100..=155).contains(&red), "coverage blend red={red}");
    }

    #[test]
    fn fill_rect_clips_to_surface() {
        let mut s = Surface::filled(10, 10, Color::BLACK);
        s.canvas().fill_rect(Rect::new(-5, -5, 10, 10), RED);
        assert_eq!(count(&s, RED), 25);
        s.canvas().fill_rect(Rect::new(8, 8, 10, 10), BLUE);
        assert_eq!(count(&s, BLUE), 4);
    }

    #[test]
    fn sub_canvas_translates_and_clips() {
        let mut s = Surface::filled(20, 20, Color::BLACK);
        {
            let mut c = s.canvas();
            let mut sub = c.sub(Rect::new(5, 5, 6, 6));
            assert_eq!(sub.size(), Size::new(6, 6));
            sub.fill_rect(Rect::new(0, 0, 100, 100), RED); // clipped to the 6x6 view
        }
        assert_eq!(count(&s, RED), 36);
        assert_eq!(s.get(5, 5), Some(RED.0));
        assert_eq!(s.get(10, 10), Some(RED.0));
        assert_eq!(s.get(11, 11), Some(Color::BLACK.0));
        assert_eq!(s.get(4, 5), Some(Color::BLACK.0));
    }

    #[test]
    fn nested_sub_canvases_compose() {
        let mut s = Surface::filled(30, 30, Color::BLACK);
        {
            let mut c = s.canvas();
            let mut a = c.sub(Rect::new(10, 10, 15, 15));
            let mut b = a.sub(Rect::new(2, 2, 5, 5));
            b.set(0, 0, RED);
            b.set(-1, 0, BLUE); // clipped
        }
        assert_eq!(s.get(12, 12), Some(RED.0));
        assert_eq!(count(&s, BLUE), 0);
    }

    #[test]
    fn translucent_fill_blends() {
        let mut s = Surface::filled(4, 1, Color::BLACK);
        s.canvas().fill_rect(Rect::new(0, 0, 4, 1), Color::rgba(255, 255, 255, 128));
        let p = Color(s.get(0, 0).unwrap());
        assert!((p.r() as i32 - 128).abs() <= 1 && p.a() == 255);
    }

    #[test]
    fn vertical_gradient_runs_top_to_bottom() {
        let mut s = Surface::new(2, 11);
        s.canvas().fill_rect_paint(Rect::new(0, 0, 2, 11), Paint::Vertical(Color::BLACK, Color::WHITE));
        assert_eq!(Color(s.get(0, 0).unwrap()).r(), 0);
        assert_eq!(Color(s.get(0, 10).unwrap()).r(), 255);
        let mid = Color(s.get(1, 5).unwrap()).r() as i32;
        assert!((mid - 128).abs() <= 2);
        // Monotonic.
        let mut prev = 0;
        for y in 0..11 {
            let v = Color(s.get(0, y).unwrap()).r();
            assert!(v >= prev);
            prev = v;
        }
    }

    #[test]
    fn blit_composites_and_clips() {
        let mut dst = Surface::filled(6, 6, Color::BLACK);
        let mut src = Surface::new(4, 4);
        src.canvas().fill_rect(Rect::new(0, 0, 4, 4), RED);
        src.canvas().set(0, 0, Color::TRANSPARENT);
        dst.canvas().blit(&src, Point::new(4, 4)); // only a 2x2 corner is visible
        assert_eq!(count(&dst, RED), 3, "a 2x2 corner is visible and its top-left source pixel is transparent");
        dst.canvas().blit(&src, Point::new(0, 0));
        assert_eq!(dst.get(0, 0), Some(Color::BLACK.0), "transparent source pixel leaves the background");
        assert_eq!(dst.get(1, 1), Some(RED.0));
    }

    #[test]
    fn blit_opaque_copies_rows() {
        let mut dst = Surface::filled(8, 8, Color::BLACK);
        let src = Surface::filled(3, 3, BLUE);
        dst.canvas().blit_opaque(&src, Rect::new(1, 1, 2, 2), Point::new(-1, 6));
        // Visible part: 1 column x 2 rows at the bottom-left.
        assert_eq!(count(&dst, BLUE), 2);
        assert_eq!(dst.get(0, 6), Some(BLUE.0));
        assert_eq!(dst.get(0, 7), Some(BLUE.0));
    }

    #[test]
    fn raw_pixel_blit_forces_opacity_clips_and_rejects_short_buffers() {
        // 4x3 raw pixels with a transparent alpha channel.
        let raw: alloc::vec::Vec<u32> = (0..12).map(|n| 0x0000_0100 + n).collect();
        let mut dst = Surface::filled(8, 8, Color::BLACK);
        dst.canvas().blit_pixels_opaque(&raw, 4, 3, Rect::new(0, 0, 4, 3), Point::new(2, 2));
        assert_eq!(dst.get(2, 2), Some(0xff00_0100), "alpha is forced opaque");
        assert_eq!(dst.get(5, 4), Some(0xff00_010b));
        assert_eq!(dst.get(1, 2), Some(Color::BLACK.0), "nothing outside the rectangle changes");
        // Clipped at the destination edge: only the left column is visible.
        let mut edge = Surface::filled(8, 8, Color::BLACK);
        edge.canvas().blit_pixels_opaque(&raw, 4, 3, Rect::new(0, 0, 4, 3), Point::new(7, 0));
        assert_eq!(edge.get(7, 0), Some(0xff00_0100));
        assert_eq!(edge.get(7, 2), Some(0xff00_0108));
        // A source rectangle reaching outside the pixels is cut down, and a
        // buffer shorter than its stated size draws nothing.
        let mut cut = Surface::filled(8, 8, Color::BLACK);
        cut.canvas().blit_pixels_opaque(&raw, 4, 3, Rect::new(2, 1, 50, 50), Point::new(0, 0));
        assert_eq!(cut.get(0, 0), Some(0xff00_0106));
        assert_eq!(cut.get(2, 0), Some(Color::BLACK.0));
        let mut none = Surface::filled(8, 8, Color::BLACK);
        none.canvas().blit_pixels_opaque(&raw[..11], 4, 3, Rect::new(0, 0, 4, 3), Point::new(0, 0));
        none.canvas().blit_pixels_opaque(&raw, 0, 3, Rect::new(0, 0, 4, 3), Point::new(0, 0));
        assert_eq!(count(&none, Color::BLACK), 64);
    }

    #[test]
    fn stroke_rect_draws_a_frame() {
        let mut s = Surface::filled(10, 10, Color::BLACK);
        s.canvas().stroke_rect(Rect::new(1, 1, 8, 8), 1, RED);
        assert_eq!(count(&s, RED), 28);
        assert_eq!(s.get(4, 4), Some(Color::BLACK.0));
        assert_eq!(s.get(1, 1), Some(RED.0));
    }

    #[test]
    fn line_hits_endpoints_and_stays_connected() {
        let mut s = Surface::filled(20, 20, Color::BLACK);
        s.canvas().line(Point::new(2, 3), Point::new(17, 11), RED);
        assert_eq!(s.get(2, 3), Some(RED.0));
        assert_eq!(s.get(17, 11), Some(RED.0));
        assert_eq!(count(&s, RED), 16, "one pixel per column for a shallow line");
        s.canvas().line(Point::new(5, 15), Point::new(5, 15), BLUE);
        assert_eq!(s.get(5, 15), Some(BLUE.0));
    }

    #[test]
    fn randomized_ops_match_a_naive_model() {
        // Model operations use 64-bit arithmetic so the test itself cannot
        // overflow while checking the library's clipping.
        fn intersect(a: Rect, b: Rect) -> Option<Rect> {
            let left = a.x.max(b.x) as i64;
            let top = a.y.max(b.y) as i64;
            let right = (a.x as i64 + a.w as i64).min(b.x as i64 + b.w as i64);
            let bottom = (a.y as i64 + a.h as i64).min(b.y as i64 + b.h as i64);
            (right > left && bottom > top).then(|| Rect::new(left as i32, top as i32, (right - left) as i32, (bottom - top) as i32))
        }

        const W: i32 = 23;
        const H: i32 = 17;
        const SW: i32 = 9;
        const SH: i32 = 7;
        const CLEAR: u32 = 0xff10_1010;

        let mut seed = 0x1234_5678u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };

        let mut surface = Surface::filled(W, H, Color(CLEAR));
        let mut model = vec![CLEAR; (W * H) as usize];
        let mut source = Surface::new(SW, SH);
        let mut src_pixels = vec![0u32; (SW * SH) as usize];
        for y in 0..SH {
            for x in 0..SW {
                // Only fully opaque or fully transparent source pixels: blending
                // is then an exact copy, independent of the blend implementation.
                let pixel = if next() & 1 == 0 { 0xff00_0000 | (next() & 0x00ff_ffff) } else { 0 };
                src_pixels[(y * SW + x) as usize] = pixel;
                source.canvas().set(x, y, Color(pixel));
            }
        }

        // Drawing through a translated, clipped child view exercises origin,
        // clip and stride handling, not just the plain surface canvas.
        let view = Rect::new(4, 3, 12, 10);
        let origin = Point::new(view.x, view.y);
        let buffer = Rect::new(0, 0, W, H);
        let mut canvas = surface.canvas();
        let mut child = canvas.sub(view);
        for _ in 0..300 {
            let rect = Rect::new((next() % 40) as i32 - 8, (next() % 40) as i32 - 8, (next() % 20) as i32 + 1, (next() % 20) as i32 + 1);
            if next() & 1 == 0 {
                let color = Color::rgb((next() & 0xff) as u8, (next() & 0xff) as u8, (next() & 0xff) as u8);
                child.fill_rect(rect, color);
                let vis = intersect(rect.translate(origin.x, origin.y), view).and_then(|r| intersect(r, buffer));
                if let Some(vis) = vis {
                    for y in vis.y..vis.y + vis.h {
                        for x in vis.x..vis.x + vis.w {
                            model[(y * W + x) as usize] = color.0;
                        }
                    }
                }
            } else {
                let src_rect =
                    Rect::new((next() % 14) as i32 - 3, (next() % 12) as i32 - 3, (next() % 12) as i32 + 1, (next() % 10) as i32 + 1);
                let dst = Point::new((next() % 30) as i32 - 6, (next() % 30) as i32 - 6);
                child.blit_rect(&source, src_rect, dst);
                let Some(clipped) = intersect(src_rect, Rect::new(0, 0, SW, SH)) else { continue };
                let dst_rect = Rect::new(dst.x, dst.y, clipped.w, clipped.h);
                let vis = intersect(dst_rect.translate(origin.x, origin.y), view).and_then(|r| intersect(r, buffer));
                if let Some(vis) = vis {
                    for by in vis.y..vis.y + vis.h {
                        for bx in vis.x..vis.x + vis.w {
                            let sx = clipped.x + (bx - (dst.x + origin.x));
                            let sy = clipped.y + (by - (dst.y + origin.y));
                            let pixel = src_pixels[(sy * SW + sx) as usize];
                            if pixel >> 24 != 0 {
                                model[(by * W + bx) as usize] = pixel;
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(surface.pixels(), model.as_slice());
    }

    #[test]
    fn zero_sized_and_out_of_range_operations_are_safe() {
        let mut s = Surface::new(0, 0);
        s.canvas().fill_rect(Rect::new(0, 0, 5, 5), RED);
        s.canvas().clear(RED);
        let mut t = Surface::new(5, 5);
        t.canvas().blit(&s, Point::new(0, 0));
        t.canvas().fill_rect(Rect::new(100, 100, 5, 5), RED);
        assert_eq!(count(&t, RED), 0);
    }

    #[test]
    fn opacity_blit_respects_clip_origin_and_source_alpha() {
        let src = Surface::filled(4, 4, RED.with_alpha(128));
        let mut dst = Surface::filled(6, 6, Color::BLACK);
        {
            let mut c = dst.canvas();
            let mut c = c.clipped(Rect::new(2, 2, 2, 2));
            c.blit_rect_opacity(&src, src.bounds(), Point::new(1, 1), 128);
        }
        let expected = blend_over(Color::BLACK.0, RED.with_alpha(128).fade(128).0);
        assert_eq!(dst.get(2, 2), Some(expected));
        assert_eq!(dst.get(1, 1), Some(Color::BLACK.0));
        assert_eq!(dst.get(4, 4), Some(Color::BLACK.0));
        dst.canvas().blit_rect_opacity(&src, src.bounds(), Point::new(0, 0), 0);
        assert_eq!(dst.get(2, 2), Some(expected));
    }

    #[test]
    fn fade_rect_scales_alpha() {
        let mut s = Surface::filled(2, 2, RED);
        s.canvas().fade_rect(Rect::new(0, 0, 1, 2), 128);
        assert!((Color(s.get(0, 0).unwrap()).a() as i32 - 128).abs() <= 1);
        assert_eq!(Color(s.get(1, 0).unwrap()).a(), 255);
    }

    #[test]
    fn axis_aligned_scaled_blit_keeps_the_exact_source_mapping() {
        let mut src = Surface::new(2, 2);
        {
            let mut canvas = src.canvas();
            canvas.fill_rect(Rect::new(0, 0, 1, 1), Color::hex(0xff_0000));
            canvas.fill_rect(Rect::new(1, 0, 1, 1), Color::hex(0x00_ff00));
            canvas.fill_rect(Rect::new(0, 1, 1, 1), Color::hex(0x00_00ff));
            canvas.fill_rect(Rect::new(1, 1, 1, 1), Color::hex(0xff_ff00));
        }
        let mut dst = Surface::filled(8, 8, Color::BLACK);
        // Scale 2x about the origin and translate by (1, 1).
        dst.canvas().blit_transformed(&src, [2.0, 0.0, 0.0, 2.0, 1.0, 1.0], 255);
        assert_eq!(dst.get(1, 1), Some(Color::hex(0xff_0000).0));
        assert_eq!(dst.get(3, 1), Some(Color::hex(0x00_ff00).0));
        assert_eq!(dst.get(1, 3), Some(Color::hex(0x00_00ff).0));
        assert_eq!(dst.get(3, 3), Some(Color::hex(0xff_ff00).0));
        assert_eq!(dst.get(0, 0), Some(Color::BLACK.0), "nothing left of the translation");
        assert_eq!(dst.get(5, 5), Some(Color::BLACK.0), "nothing past the scaled source");
    }

    #[test]
    fn transformed_blit_moves_and_rotates_pixels() {
        let src = Surface::filled(4, 4, RED);
        let mut dst = Surface::filled(16, 16, Color::BLACK);
        dst.canvas().blit_transformed(&src, [1.0, 0.0, 0.0, 1.0, 4.0, 5.0], 255);
        assert_eq!(dst.get(4, 5), Some(RED.0));
        assert_eq!(dst.get(7, 8), Some(RED.0));
        assert_eq!(dst.get(0, 0), Some(Color::BLACK.0));
        let mut rotated = Surface::filled(16, 16, Color::BLACK);
        rotated.canvas().blit_transformed(&src, [0.0, 1.0, -1.0, 0.0, 10.0, 2.0], 255);
        assert_eq!(rotated.get(9, 2), Some(RED.0));
        assert_eq!(rotated.get(2, 2), Some(Color::BLACK.0));
        let mut faded = Surface::filled(8, 8, Color::BLACK);
        faded.canvas().blit_transformed(&src, [1.0, 0.0, 0.0, 1.0, 2.0, 2.0], 128);
        assert!(Color(faded.get(3, 3).unwrap()).r() > 50);
        assert!(Color(faded.get(3, 3).unwrap()).r() < 230);
    }
}
