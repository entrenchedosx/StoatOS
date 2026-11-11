//! Decoded RGBA8 image pixels shared by layout and paint.

use crate::Color;

/// A decoded image in row-major, non-premultiplied RGBA8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageData {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl ImageData {
    /// Build image data, returning `None` for empty, mis-sized or overflowing
    /// buffers. The caller owns decoding and resource limits.
    pub fn from_rgba(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        if pixels.len() != expected {
            return None;
        }
        Some(ImageData { width, height, pixels })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Read one pixel; out-of-bounds coordinates return `None`.
    pub fn pixel(&self, x: u32, y: u32) -> Option<Color> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let index = ((y as usize * self.width as usize) + x as usize) * 4;
        Some(Color::rgba(self.pixels[index], self.pixels[index + 1], self.pixels[index + 2], self.pixels[index + 3]))
    }

    /// Nearest-neighbour sample in normalised image coordinates, used by the
    /// software rasteriser when an image is scaled.
    pub fn sample_normalized(&self, u: f32, v: f32) -> Color {
        let x = (u.clamp(0.0, 1.0) * self.width as f32).floor() as u32;
        let y = (v.clamp(0.0, 1.0) * self.height as f32).floor() as u32;
        self.pixel(x.min(self.width - 1), y.min(self.height - 1)).unwrap_or(Color::TRANSPARENT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_dimensions_and_reads_pixels() {
        let image = ImageData::from_rgba(1, 2, vec![1, 2, 3, 255, 4, 5, 6, 128]).unwrap();
        assert_eq!(image.width(), 1);
        assert_eq!(image.height(), 2);
        assert_eq!(image.pixel(0, 1), Some(Color::rgba(4, 5, 6, 128)));
        assert_eq!(image.pixel(1, 0), None);
        assert!(ImageData::from_rgba(0, 1, Vec::new()).is_none());
        assert!(ImageData::from_rgba(1, 1, vec![0; 3]).is_none());
    }
}
