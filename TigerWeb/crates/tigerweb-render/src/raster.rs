//! Portable software rasteriser producing RGBA8 pixels.

use tigerweb_core::{Color, Rect};
use tigerweb_css::TextDecoration;

use crate::display_list::{DisplayCommand, DisplayList};
use crate::font::BitmapFont;

/// A CPU-side RGBA8 surface. Row-major, four bytes per pixel.
#[derive(Clone, Debug)]
pub struct Surface {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Surface {
    pub fn new(width: usize, height: usize) -> Self {
        Surface::filled(width, height, Color::WHITE)
    }

    pub fn filled(width: usize, height: usize, color: Color) -> Self {
        let mut pixels = Vec::with_capacity(width.saturating_mul(height).saturating_mul(4));
        for _ in 0..width.saturating_mul(height) {
            pixels.extend_from_slice(&[color.r, color.g, color.b, color.a]);
        }
        Surface { width, height, pixels }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn pixels_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }

    pub fn resize(&mut self, width: usize, height: usize) {
        if self.width == width && self.height == height {
            return;
        }
        *self = Surface::new(width, height);
    }

    pub fn pixel(&self, x: usize, y: usize) -> Option<Color> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let index = (y * self.width + x) * 4;
        Some(Color::rgba(self.pixels[index], self.pixels[index + 1], self.pixels[index + 2], self.pixels[index + 3]))
    }

    pub fn set_pixel(&mut self, x: usize, y: usize, color: Color) {
        if x >= self.width || y >= self.height {
            return;
        }
        let index = (y * self.width + x) * 4;
        self.pixels[index..index + 4].copy_from_slice(&[color.r, color.g, color.b, color.a]);
    }

    pub fn clear(&mut self, color: Color) {
        for pixel in self.pixels.chunks_exact_mut(4) {
            pixel.copy_from_slice(&[color.r, color.g, color.b, color.a]);
        }
    }

    /// Convert to 0x00RRGGBB values for simple host framebuffers (minifb).
    pub fn to_rgb_u32(&self) -> Vec<u32> {
        self.pixels.chunks_exact(4).map(|pixel| ((pixel[0] as u32) << 16) | ((pixel[1] as u32) << 8) | pixel[2] as u32).collect()
    }
}

fn blend_pixel(surface: &mut Surface, x: usize, y: usize, color: Color) {
    if x >= surface.width || y >= surface.height {
        return;
    }
    let index = (y * surface.width + x) * 4;
    let dst = Color::rgba(surface.pixels[index], surface.pixels[index + 1], surface.pixels[index + 2], surface.pixels[index + 3]);
    let out = color.blend_over(dst);
    surface.pixels[index..index + 4].copy_from_slice(&[out.r, out.g, out.b, out.a]);
}

/// Rasterise a display list into a surface. The surface is cleared to the
/// list's background first.
pub fn rasterize(list: &DisplayList, surface: &mut Surface) {
    surface.clear(list.background);
    rasterize_overlay(list, surface);
}

/// Rasterise without clearing the surface, preserving existing pixels.
pub fn rasterize_overlay(list: &DisplayList, surface: &mut Surface) {
    let mut clips = vec![Rect::new(0.0, 0.0, surface.width as f32, surface.height as f32)];
    let mut rasterizer = Rasterizer { surface, clips: &mut clips };
    for command in &list.commands {
        match command {
            DisplayCommand::PushClip { rect } => {
                let current = *rasterizer.clips.last().unwrap_or(&Rect::ZERO);
                let clipped = current.intersection(rect).unwrap_or(Rect::ZERO);
                rasterizer.clips.push(clipped);
            }
            DisplayCommand::PopClip => {
                if rasterizer.clips.len() > 1 {
                    rasterizer.clips.pop();
                }
            }
            DisplayCommand::FillRect { rect, color } => {
                rasterizer.fill_rect(*rect, *color);
            }
            DisplayCommand::DrawText { rect, text, color, font_size, decoration } => {
                rasterizer.draw_text(*rect, text, *color, *font_size, *decoration);
            }
            DisplayCommand::DrawImage { rect, image } => {
                rasterizer.draw_image(*rect, image);
            }
        }
    }
}

struct Rasterizer<'a> {
    surface: &'a mut Surface,
    clips: &'a mut Vec<Rect>,
}

impl Rasterizer<'_> {
    fn fill_rect(&mut self, rect: Rect, color: Color) {
        if color.a == 0 || !rect.width.is_finite() || !rect.height.is_finite() {
            return;
        }
        let clip = match self.clips.last() {
            Some(clip) => *clip,
            None => return,
        };
        let Some(visible) = rect.intersection(&clip) else {
            return;
        };
        let x0 = visible.x.floor().max(0.0) as usize;
        let y0 = visible.y.floor().max(0.0) as usize;
        let x1 = visible.right().ceil().min(self.surface.width as f32).max(0.0) as usize;
        let y1 = visible.bottom().ceil().min(self.surface.height as f32).max(0.0) as usize;
        for y in y0..y1 {
            for x in x0..x1 {
                if color.a == 255 {
                    self.surface.set_pixel(x, y, color);
                } else {
                    blend_pixel(self.surface, x, y, color);
                }
            }
        }
    }

    fn draw_image(&mut self, rect: Rect, image: &tigerweb_core::ImageData) {
        if image.width() == 0
            || image.height() == 0
            || !rect.width.is_finite()
            || !rect.height.is_finite()
            || rect.width <= 0.0
            || rect.height <= 0.0
        {
            return;
        }
        let clip = match self.clips.last() {
            Some(clip) => *clip,
            None => return,
        };
        let Some(visible) = rect.intersection(&clip) else {
            return;
        };
        let x0 = visible.x.floor().max(0.0) as usize;
        let y0 = visible.y.floor().max(0.0) as usize;
        let x1 = visible.right().ceil().min(self.surface.width as f32).max(0.0) as usize;
        let y1 = visible.bottom().ceil().min(self.surface.height as f32).max(0.0) as usize;
        for y in y0..y1 {
            let v = ((y as f32 + 0.5) - rect.y) / rect.height;
            for x in x0..x1 {
                let u = ((x as f32 + 0.5) - rect.x) / rect.width;
                let color = image.sample_normalized(u, v);
                if color.a == 0 {
                    continue;
                }
                if color.a == 255 {
                    self.surface.set_pixel(x, y, color);
                } else {
                    blend_pixel(self.surface, x, y, color);
                }
            }
        }
    }

    fn draw_text(&mut self, rect: Rect, text: &str, color: Color, font_size: f32, decoration: TextDecoration) {
        if color.a == 0 || !rect.y.is_finite() || !rect.x.is_finite() {
            return;
        }
        let viewport_clip = match self.clips.last() {
            Some(clip) => *clip,
            None => return,
        };
        if rect.bottom() < viewport_clip.y || rect.y > viewport_clip.bottom() {
            return;
        }
        let scale = BitmapFont::scale(font_size);
        let advance = BitmapFont::advance_width(font_size);
        let baseline = rect.y + BitmapFont::ascent_for(font_size);
        let glyph_top = baseline - BitmapFont::glyph_height(font_size);
        let mut pen_x = rect.x;

        for ch in text.chars() {
            if ch == '\t' || ch == ' ' {
                pen_x += if ch == '\t' { advance * 4.0 } else { advance };
                continue;
            }
            let glyph = BitmapFont::glyph(ch);
            for (row_index, row_bits) in glyph.iter().enumerate() {
                if *row_bits == 0 {
                    continue;
                }
                for column in 0..5u32 {
                    if row_bits & (1 << (4 - column)) == 0 {
                        continue;
                    }
                    let x = pen_x + (column * scale) as f32;
                    let y = glyph_top + (row_index as u32 * scale) as f32;
                    self.fill_rect(Rect::new(x, y, scale as f32, scale as f32), color);
                }
            }
            pen_x += advance;
        }

        if decoration == TextDecoration::Underline {
            let thickness = (scale as f32 / 2.0).max(1.0);
            self.fill_rect(Rect::new(rect.x, baseline + thickness + 1.0, (pen_x - rect.x).max(0.0), thickness), color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::new(x, y, w, h)
    }

    #[test]
    fn fills_rectangles() {
        let mut surface = Surface::new(10, 10);
        let mut list = DisplayList::new(Color::WHITE);
        list.push(DisplayCommand::FillRect { rect: rect(2.0, 3.0, 4.0, 2.0), color: Color::rgb(255, 0, 0) });
        rasterize(&list, &mut surface);
        assert_eq!(surface.pixel(2, 3), Some(Color::rgb(255, 0, 0)));
        assert_eq!(surface.pixel(5, 4), Some(Color::rgb(255, 0, 0)));
        assert_eq!(surface.pixel(1, 3), Some(Color::WHITE));
        assert_eq!(surface.pixel(2, 5), Some(Color::WHITE));
    }

    #[test]
    fn clip_regions_limit_drawing() {
        let mut surface = Surface::new(10, 10);
        let mut list = DisplayList::new(Color::WHITE);
        list.push(DisplayCommand::PushClip { rect: rect(2.0, 2.0, 3.0, 3.0) });
        list.push(DisplayCommand::FillRect { rect: rect(0.0, 0.0, 10.0, 10.0), color: Color::BLACK });
        list.push(DisplayCommand::PopClip);
        rasterize(&list, &mut surface);
        assert_eq!(surface.pixel(2, 2), Some(Color::BLACK));
        assert_eq!(surface.pixel(4, 4), Some(Color::BLACK));
        assert_eq!(surface.pixel(5, 5), Some(Color::WHITE));
        assert_eq!(surface.pixel(1, 1), Some(Color::WHITE));
    }

    #[test]
    fn later_commands_draw_on_top() {
        let mut surface = Surface::new(4, 4);
        let mut list = DisplayList::new(Color::WHITE);
        list.push(DisplayCommand::FillRect { rect: rect(0.0, 0.0, 4.0, 4.0), color: Color::BLACK });
        list.push(DisplayCommand::FillRect { rect: rect(1.0, 1.0, 2.0, 2.0), color: Color::rgb(0, 255, 0) });
        rasterize(&list, &mut surface);
        assert_eq!(surface.pixel(0, 0), Some(Color::BLACK));
        assert_eq!(surface.pixel(1, 1), Some(Color::rgb(0, 255, 0)));
        assert_eq!(surface.pixel(2, 2), Some(Color::rgb(0, 255, 0)));
    }

    #[test]
    fn alpha_is_composited() {
        let mut surface = Surface::filled(2, 2, Color::WHITE);
        let mut list = DisplayList::new(Color::WHITE);
        list.push(DisplayCommand::FillRect { rect: rect(0.0, 0.0, 2.0, 2.0), color: Color::rgba(0, 0, 0, 128) });
        rasterize(&list, &mut surface);
        let pixel = surface.pixel(0, 0).unwrap();
        assert!(pixel.r > 120 && pixel.r < 135, "got {pixel:?}");
    }

    #[test]
    fn text_produces_pixels_inside_its_box() {
        let mut surface = Surface::filled(100, 40, Color::WHITE);
        let mut list = DisplayList::new(Color::WHITE);
        list.push(DisplayCommand::DrawText {
            rect: rect(4.0, 4.0, 60.0, 20.0),
            text: "Hi".into(),
            color: Color::BLACK,
            font_size: 16.0,
            decoration: TextDecoration::None,
        });
        rasterize(&list, &mut surface);
        let mut dark = 0usize;
        for y in 0..40 {
            for x in 0..100 {
                if surface.pixel(x, y) != Some(Color::WHITE) {
                    dark += 1;
                }
            }
        }
        assert!(dark > 20, "expected visible glyph pixels, got {dark}");
    }

    #[test]
    fn underline_draws_below_text() {
        let mut surface = Surface::filled(60, 30, Color::WHITE);
        let mut list = DisplayList::new(Color::WHITE);
        list.push(DisplayCommand::DrawText {
            rect: rect(0.0, 0.0, 40.0, 20.0),
            text: "l".into(),
            color: Color::BLACK,
            font_size: 16.0,
            decoration: TextDecoration::Underline,
        });
        rasterize(&list, &mut surface);
        let baseline = BitmapFont::ascent_for(16.0);
        let underline_y = (baseline + 2.0) as usize;
        let mut count = 0;
        for y in underline_y.saturating_sub(1)..=(underline_y + 2).min(29) {
            for x in 0..40 {
                if surface.pixel(x, y) == Some(Color::BLACK) {
                    count += 1;
                }
            }
        }
        assert!(count > 0, "underline not drawn");
    }

    #[test]
    fn rgb_conversion_for_host_framebuffers() {
        let surface = Surface::filled(2, 2, Color::rgb(0x12, 0x34, 0x56));
        assert_eq!(surface.to_rgb_u32()[0], 0x0012_3456);
    }
}
