//! Hardware pixel formats and conversion from the renderer's canonical pixels.
//!
//! The renderer works in `0x??RRGGBB`. Framebuffers described by the bootloader
//! may use other depths and channel orders; [`PixelFormat`] validates such a
//! description and converts rows of canonical pixels into hardware bytes.

#[cfg(not(target_endian = "little"))]
compile_error!("tiger-gfx assumes a little-endian target");

/// Position and width of one colour channel inside a hardware pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channel {
    pub size: u8,
    pub shift: u8,
}

/// Why a framebuffer description was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatError {
    ZeroSize,
    UnsupportedDepth(u16),
    BadChannelLayout,
    PitchTooSmall,
}

impl core::fmt::Display for FormatError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::ZeroSize => f.write_str("framebuffer has zero size"),
            Self::UnsupportedDepth(bpp) => write!(f, "unsupported framebuffer depth: {bpp} bits per pixel"),
            Self::BadChannelLayout => f.write_str("inconsistent colour channel layout"),
            Self::PitchTooSmall => f.write_str("pitch smaller than one scan line"),
        }
    }
}

/// How canonical pixels map to hardware pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// 32 bpp `X8R8G8B8`: identical to the canonical layout, copied verbatim.
    Direct32,
    /// Any other supported layout: 16, 24 or 32 bits with arbitrary channels.
    Packed { bytes_per_pixel: usize, red: Channel, green: Channel, blue: Channel },
}

impl PixelFormat {
    /// Validates a framebuffer description.
    pub fn new(
        width: usize,
        height: usize,
        pitch: usize,
        bits_per_pixel: u16,
        red: Channel,
        green: Channel,
        blue: Channel,
    ) -> Result<Self, FormatError> {
        if width == 0 || height == 0 {
            return Err(FormatError::ZeroSize);
        }
        if !matches!(bits_per_pixel, 16 | 24 | 32) {
            return Err(FormatError::UnsupportedDepth(bits_per_pixel));
        }
        for c in [red, green, blue] {
            if c.size == 0 || c.size > 8 || u16::from(c.shift) + u16::from(c.size) > bits_per_pixel {
                return Err(FormatError::BadChannelLayout);
            }
        }
        let bytes_per_pixel = usize::from(bits_per_pixel) / 8;
        if pitch < width * bytes_per_pixel {
            return Err(FormatError::PitchTooSmall);
        }
        let direct = bits_per_pixel == 32
            && (red.size, red.shift) == (8, 16)
            && (green.size, green.shift) == (8, 8)
            && (blue.size, blue.shift) == (8, 0);
        Ok(if direct { Self::Direct32 } else { Self::Packed { bytes_per_pixel, red, green, blue } })
    }

    pub fn bytes_per_pixel(&self) -> usize {
        match *self {
            Self::Direct32 => 4,
            Self::Packed { bytes_per_pixel, .. } => bytes_per_pixel,
        }
    }

    /// Converts a canonical pixel to the hardware value (little-endian bytes).
    pub fn pack(&self, argb: u32) -> u32 {
        match *self {
            Self::Direct32 => argb & 0x00FF_FFFF,
            Self::Packed { red, green, blue, .. } => {
                let channel = |value: u32, c: Channel| (value >> (8 - u32::from(c.size))) << c.shift;
                channel((argb >> 16) & 0xFF, red) | channel((argb >> 8) & 0xFF, green) | channel(argb & 0xFF, blue)
            }
        }
    }

    /// Converts a row of canonical pixels into hardware bytes.
    ///
    /// # Panics
    /// Panics if `dst` is shorter than `src.len() * bytes_per_pixel`.
    pub fn write_row(&self, dst: &mut [u8], src: &[u32]) {
        match *self {
            Self::Direct32 => {
                let bytes = src.len() * 4;
                // SAFETY: a `[u32]` is valid to view as bytes (no padding, any bit
                // pattern is a valid u8); the length is exactly `size_of_val`.
                let src_bytes = unsafe { core::slice::from_raw_parts(src.as_ptr().cast::<u8>(), bytes) };
                dst[..bytes].copy_from_slice(src_bytes);
            }
            Self::Packed { bytes_per_pixel, .. } => {
                for (chunk, &argb) in dst.chunks_exact_mut(bytes_per_pixel).zip(src) {
                    let value = self.pack(argb).to_le_bytes();
                    chunk.copy_from_slice(&value[..bytes_per_pixel]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ch(size: u8, shift: u8) -> Channel {
        Channel { size, shift }
    }

    fn format(bpp: u16, r: Channel, g: Channel, b: Channel) -> Result<PixelFormat, FormatError> {
        PixelFormat::new(100, 50, 100 * (bpp as usize / 8), bpp, r, g, b)
    }

    #[test]
    fn standard_xrgb_is_direct() {
        assert_eq!(format(32, ch(8, 16), ch(8, 8), ch(8, 0)), Ok(PixelFormat::Direct32));
        let f = PixelFormat::Direct32;
        assert_eq!(f.pack(0xFF12_3456), 0x0012_3456);
        let mut out = [0u8; 8];
        f.write_row(&mut out, &[0xFF11_2233, 0xFF44_5566]);
        assert_eq!(out, [0x33, 0x22, 0x11, 0x00 | 0xFF, 0x66, 0x55, 0x44, 0xFF], "bytes are little-endian words");
    }

    #[test]
    fn bgr_order_is_packed() {
        let f = format(32, ch(8, 0), ch(8, 8), ch(8, 16)).unwrap();
        assert!(matches!(f, PixelFormat::Packed { bytes_per_pixel: 4, .. }));
        assert_eq!(f.pack(0x0011_2233), 0x0033_2211);
    }

    #[test]
    fn rgb565() {
        let f = format(16, ch(5, 11), ch(6, 5), ch(5, 0)).unwrap();
        assert_eq!(f.pack(0x00FF_FFFF), 0xFFFF);
        assert_eq!(f.pack(0x00FF_0000), 0xF800);
        assert_eq!(f.pack(0x0000_FF00), 0x07E0);
        assert_eq!(f.pack(0x0000_00FF), 0x001F);
        let mut out = [0u8; 4];
        f.write_row(&mut out, &[0x00FF_0000, 0x0000_00FF]);
        assert_eq!(out, [0x00, 0xF8, 0x1F, 0x00]);
    }

    #[test]
    fn packed_24_bit() {
        let f = format(24, ch(8, 16), ch(8, 8), ch(8, 0)).unwrap();
        let mut out = [0u8; 6];
        f.write_row(&mut out, &[0x00AA_BBCC, 0x0011_2233]);
        assert_eq!(out, [0xCC, 0xBB, 0xAA, 0x33, 0x22, 0x11]);
    }

    #[test]
    fn rejects_invalid_descriptions() {
        assert_eq!(PixelFormat::new(0, 10, 40, 32, ch(8, 16), ch(8, 8), ch(8, 0)), Err(FormatError::ZeroSize));
        assert_eq!(format(8, ch(3, 5), ch(3, 2), ch(2, 0)), Err(FormatError::UnsupportedDepth(8)));
        assert_eq!(format(32, ch(8, 28), ch(8, 8), ch(8, 0)), Err(FormatError::BadChannelLayout));
        assert_eq!(format(32, ch(0, 16), ch(8, 8), ch(8, 0)), Err(FormatError::BadChannelLayout));
        assert_eq!(
            PixelFormat::new(100, 10, 399, 32, ch(8, 16), ch(8, 8), ch(8, 0)),
            Err(FormatError::PitchTooSmall)
        );
    }
}
