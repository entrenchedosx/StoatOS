//! Application icons: a deliberately tiny, bounded raster format.
//!
//! An icon is the optional package file `icon.tico`:
//!
//! ```text
//! offset 0   "TICO"            magic
//! offset 4   u8  version       1
//! offset 5   u8  flags         0 (reserved; any other value is refused)
//! offset 6   u8  width         16..=64
//! offset 7   u8  height        16..=64
//! offset 8   width*height*4    RGBA8, straight alpha, row-major
//! ```
//!
//! The format has no compression, no references to other data and no
//! variable-length fields, so a parser has nothing to expand or follow: the
//! size of the decoded image is known from eight header bytes and must match
//! the file length exactly. That bounds every resource an icon can use (at
//! most 16 KiB encoded, 16 KiB decoded) and leaves no room for decoder bugs
//! to turn data into behaviour. Future versions use a new version byte; a
//! reader refuses versions it does not know, and packages without an icon
//! are unaffected.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// Package-relative path of the icon.
pub const ICON_FILE: &str = "icon.tico";
pub const MAGIC: &[u8; 4] = b"TICO";
pub const VERSION: u8 = 1;
pub const MIN_SIDE: usize = 16;
pub const MAX_SIDE: usize = 64;
/// Largest encoded icon: header plus a 64 by 64 RGBA image.
pub const MAX_BYTES: usize = 8 + MAX_SIDE * MAX_SIDE * 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconError {
    TooLarge,
    TooShort,
    BadMagic,
    UnknownVersion(u8),
    BadFlags(u8),
    BadSize {
        width: usize,
        height: usize,
    },
    /// The pixel data is not exactly `width * height * 4` bytes.
    LengthMismatch {
        expected: usize,
        actual: usize,
    },
}

impl fmt::Display for IconError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => write!(f, "larger than the {MAX_BYTES}-byte limit"),
            Self::TooShort => f.write_str("shorter than the 8-byte header"),
            Self::BadMagic => f.write_str("not a TigerOS icon (wrong signature)"),
            Self::UnknownVersion(v) => write!(f, "icon format version {v} is not supported"),
            Self::BadFlags(flags) => write!(f, "reserved flags are set ({flags:#x})"),
            Self::BadSize { width, height } => {
                write!(f, "{width}x{height} is outside the allowed {MIN_SIDE}..{MAX_SIDE} pixels per side")
            }
            Self::LengthMismatch { expected, actual } => write!(f, "pixel data is {actual} bytes, expected {expected}"),
        }
    }
}

impl core::error::Error for IconError {}

/// A decoded, validated icon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Icon {
    pub width: usize,
    pub height: usize,
    /// `width * height * 4` bytes, RGBA, straight alpha.
    pub rgba: Vec<u8>,
}

impl Icon {
    /// Validates and decodes. Never allocates more than the input is long.
    pub fn parse(bytes: &[u8]) -> Result<Icon, IconError> {
        if bytes.len() > MAX_BYTES {
            return Err(IconError::TooLarge);
        }
        if bytes.len() < 8 {
            return Err(IconError::TooShort);
        }
        if &bytes[..4] != MAGIC {
            return Err(IconError::BadMagic);
        }
        if bytes[4] != VERSION {
            return Err(IconError::UnknownVersion(bytes[4]));
        }
        if bytes[5] != 0 {
            return Err(IconError::BadFlags(bytes[5]));
        }
        let (width, height) = (usize::from(bytes[6]), usize::from(bytes[7]));
        if !(MIN_SIDE..=MAX_SIDE).contains(&width) || !(MIN_SIDE..=MAX_SIDE).contains(&height) {
            return Err(IconError::BadSize { width, height });
        }
        let expected = width * height * 4;
        let actual = bytes.len() - 8;
        if actual != expected {
            return Err(IconError::LengthMismatch { expected, actual });
        }
        Ok(Icon { width, height, rgba: bytes[8..].to_vec() })
    }

    /// Encodes (used by the SDK). Panics are impossible: bad sizes are errors.
    pub fn encode(&self) -> Result<Vec<u8>, IconError> {
        if !(MIN_SIDE..=MAX_SIDE).contains(&self.width) || !(MIN_SIDE..=MAX_SIDE).contains(&self.height) {
            return Err(IconError::BadSize { width: self.width, height: self.height });
        }
        if self.rgba.len() != self.width * self.height * 4 {
            return Err(IconError::LengthMismatch { expected: self.width * self.height * 4, actual: self.rgba.len() });
        }
        let mut out = Vec::with_capacity(8 + self.rgba.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&[VERSION, 0, self.width as u8, self.height as u8]);
        out.extend_from_slice(&self.rgba);
        Ok(out)
    }

    /// The pixel at `(x, y)` as `[r, g, b, a]`.
    pub fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        let at = (y.min(self.height - 1) * self.width + x.min(self.width - 1)) * 4;
        [self.rgba[at], self.rgba[at + 1], self.rgba[at + 2], self.rgba[at + 3]]
    }

    /// A generated placeholder: a rounded square filled with a two-colour
    /// vertical gradient, used by the SDK template.
    pub fn gradient(side: usize, top: [u8; 3], bottom: [u8; 3]) -> Icon {
        let side = side.clamp(MIN_SIDE, MAX_SIDE);
        let mut rgba = Vec::with_capacity(side * side * 4);
        let radius = side as i32 / 5;
        for y in 0..side as i32 {
            for x in 0..side as i32 {
                // Distance outside the rounded corners makes the pixel transparent.
                let cx = if x < radius {
                    radius - x
                } else if x >= side as i32 - radius {
                    x - (side as i32 - radius - 1)
                } else {
                    0
                };
                let cy = if y < radius {
                    radius - y
                } else if y >= side as i32 - radius {
                    y - (side as i32 - radius - 1)
                } else {
                    0
                };
                let inside = cx * cx + cy * cy <= radius * radius;
                let t = y * 255 / (side as i32 - 1);
                let mix = |a: u8, b: u8| (i32::from(a) + (i32::from(b) - i32::from(a)) * t / 255) as u8;
                rgba.extend_from_slice(&[
                    mix(top[0], bottom[0]),
                    mix(top[1], bottom[1]),
                    mix(top[2], bottom[2]),
                    if inside { 255 } else { 0 },
                ]);
            }
        }
        Icon { width: side, height: side, rgba }
    }
}

/// Describes an icon failure for a package error message.
pub fn describe(error: &IconError) -> String {
    alloc::format!("{error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        Icon::gradient(32, [250, 190, 60], [200, 90, 20]).encode().unwrap()
    }

    #[test]
    fn a_valid_icon_round_trips() {
        let bytes = sample();
        let icon = Icon::parse(&bytes).unwrap();
        assert_eq!((icon.width, icon.height), (32, 32));
        assert_eq!(icon.encode().unwrap(), bytes);
        assert_eq!(icon.pixel(16, 16)[3], 255);
        assert_eq!(icon.pixel(0, 0)[3], 0, "the corner is transparent");
    }

    #[test]
    fn every_malformed_header_is_refused() {
        let good = sample();
        assert_eq!(Icon::parse(&[]), Err(IconError::TooShort));
        assert_eq!(Icon::parse(&good[..7]), Err(IconError::TooShort));
        let mut bad = good.clone();
        bad[0] = b'X';
        assert_eq!(Icon::parse(&bad), Err(IconError::BadMagic));
        let mut bad = good.clone();
        bad[4] = 2;
        assert_eq!(Icon::parse(&bad), Err(IconError::UnknownVersion(2)));
        let mut bad = good.clone();
        bad[5] = 1;
        assert_eq!(Icon::parse(&bad), Err(IconError::BadFlags(1)));
        for (w, h) in [(0u8, 32u8), (32, 0), (15, 32), (32, 65), (255, 255)] {
            let mut bad = good.clone();
            bad[6] = w;
            bad[7] = h;
            assert!(matches!(Icon::parse(&bad), Err(IconError::BadSize { .. }) | Err(IconError::LengthMismatch { .. })), "{w}x{h}");
        }
    }

    #[test]
    fn the_declared_size_must_match_the_data_exactly() {
        let good = sample();
        assert!(matches!(Icon::parse(&good[..good.len() - 1]), Err(IconError::LengthMismatch { .. })));
        let mut long = good.clone();
        long.push(0);
        assert!(matches!(Icon::parse(&long), Err(IconError::LengthMismatch { .. })));
        // A header claiming 64x64 followed by a 32x32 body is refused, not read past.
        let mut lie = good.clone();
        lie[6] = 64;
        lie[7] = 64;
        assert!(matches!(Icon::parse(&lie), Err(IconError::LengthMismatch { expected: 16384, .. })));
    }

    #[test]
    fn oversized_input_is_refused_before_any_work() {
        assert_eq!(Icon::parse(&vec![0u8; MAX_BYTES + 1]), Err(IconError::TooLarge));
        let max = Icon::gradient(MAX_SIDE, [0, 0, 0], [255, 255, 255]).encode().unwrap();
        assert_eq!(max.len(), MAX_BYTES);
        assert!(Icon::parse(&max).is_ok());
    }

    #[test]
    fn garbage_never_panics() {
        // A cheap deterministic sweep: every prefix length of varied bytes.
        let mut state = 0x1234_5678u32;
        for len in 0..200usize {
            let bytes: Vec<u8> = (0..len)
                .map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state >> 24) as u8
                })
                .collect();
            let _ = Icon::parse(&bytes);
        }
    }
}
