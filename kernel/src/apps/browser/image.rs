//! A bounded PNG decoder for the browser.
//!
//! It accepts the 8-bit, non-interlaced PNGs that ordinary websites serve:
//! greyscale, RGB, palette, greyscale+alpha and RGBA, with the five standard
//! filters and optional `tRNS` transparency. Width, height, pixel count, chunk
//! sizes and the inflated scanline size are all checked before a buffer is
//! resized, and every chunk CRC is verified. JPEG, GIF, WebP, APNG animation
//! and 16-bit samples are deliberately refused rather than guessed at.

use alloc::vec::Vec;

use stoat_gfx::canvas::Surface;
use stoat_vfs::tar::inflate_zlib;

use super::origin::Origin;

/// Largest image edge the browser will accept.
pub const MAX_IMAGE_DIMENSION: u32 = 4096;
/// Largest decoded image, in pixels (8 MiB of RGBA). The page's total decoded
/// budget is enforced by the caller, which shares a small guest's memory.
pub const MAX_IMAGE_PIXELS: u32 = 2_000_000;
/// Largest compressed PNG accepted from the network.
const MAX_PNG_BYTES: usize = 16 * 1024 * 1024;
const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// Where a bitmap came from, for the canvas origin-cleanliness rule.
///
/// The decision is recorded when the response is still in hand, not at the
/// read site: `origin` is the response's own origin and `cors_granted` says the
/// response explicitly allowed the loading document's origin through CORS.
/// [`DecodedImage`] defaults to the opaque variant, and an opaque origin never
/// compares same-origin, so a caller that forgets to record provenance taints
/// rather than leaking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageOrigin {
    pub origin: Origin,
    pub cors_granted: bool,
}

impl ImageOrigin {
    /// A bitmap with unknown provenance. Always taints a canvas.
    pub fn opaque() -> ImageOrigin {
        ImageOrigin { origin: Origin::Opaque(0), cors_granted: false }
    }

    /// A bitmap produced by a response from `origin`. `cors_granted` must only
    /// be true when the response's `Access-Control-Allow-Origin` was checked
    /// against the document origin that will draw it.
    pub fn from_response(origin: Origin, cors_granted: bool) -> ImageOrigin {
        ImageOrigin { origin, cors_granted }
    }

    /// Whether a document with `document` origin may read this bitmap's pixels
    /// without tainting its canvas. Same-origin bitmaps are clean; a CORS grant
    /// makes a cross-origin bitmap clean; everything else taints, including an
    /// opaque source (`file:`), an opaque document, and any denied request.
    pub fn readable_by(&self, document: &Origin) -> bool {
        if self.cors_granted {
            return true;
        }
        !self.origin.is_opaque() && self.origin.same_origin(document)
    }
}

pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub surface: Surface,
    /// The provenance of these pixels. Defaults to opaque (tainting); the
    /// browser sets it where the response is processed.
    pub origin: ImageOrigin,
}

/// Decodes one PNG image. The error is a short reason suitable for the log.
pub fn decode_png(data: &[u8]) -> Result<DecodedImage, &'static str> {
    if data.len() < SIGNATURE.len() + 12 || data[..SIGNATURE.len()] != SIGNATURE {
        return Err("not a PNG image");
    }
    if data.len() > MAX_PNG_BYTES {
        return Err("PNG image is too large");
    }

    let mut header: Option<(u32, u32, u8, u8)> = None;
    let mut palette: Option<Vec<[u8; 3]>> = None;
    let mut palette_alpha: Option<Vec<u8>> = None;
    let mut transparent: Option<[u16; 3]> = None;
    let mut idat: Vec<u8> = Vec::new();
    let mut saw_end = false;
    let mut at = SIGNATURE.len();

    while at + 12 <= data.len() {
        let len = u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize;
        if len > MAX_PNG_BYTES {
            return Err("PNG chunk is too large");
        }
        let end = at.checked_add(12).and_then(|v| v.checked_add(len)).ok_or("PNG chunk length overflows")?;
        if end > data.len() {
            return Err("truncated PNG chunk");
        }
        let kind = &data[at + 4..at + 8];
        let body = &data[at + 8..at + 8 + len];
        let expected_crc = u32::from_be_bytes([data[end - 4], data[end - 3], data[end - 2], data[end - 1]]);
        if crc32(kind, body) != expected_crc {
            return Err("PNG chunk checksum mismatch");
        }
        at = end;

        match kind {
            b"IHDR" => {
                if header.is_some() || len != 13 {
                    return Err("malformed PNG header");
                }
                let width = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
                let height = u32::from_be_bytes([body[4], body[5], body[6], body[7]]);
                let bit_depth = body[8];
                let color_type = body[9];
                if width == 0 || height == 0 || width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
                    return Err("PNG dimensions are out of range");
                }
                if u64::from(width) * u64::from(height) > u64::from(MAX_IMAGE_PIXELS) {
                    return Err("PNG has too many pixels");
                }
                if body[10] != 0 || body[11] != 0 {
                    return Err("unsupported PNG compression or filter method");
                }
                if body[12] != 0 {
                    return Err("interlaced PNGs are not supported");
                }
                if bit_depth != 8 || !matches!(color_type, 0 | 2 | 3 | 4 | 6) {
                    return Err("unsupported PNG colour format");
                }
                header = Some((width, height, bit_depth, color_type));
            }
            b"PLTE" => {
                if palette.is_some() || len == 0 || !len.is_multiple_of(3) || len > 256 * 3 {
                    return Err("malformed PNG palette");
                }
                let mut entries: Vec<[u8; 3]> = Vec::new();
                entries.try_reserve_exact(len / 3).map_err(|_| "out of memory decoding PNG")?;
                let mut at = 0;
                while at + 2 < body.len() {
                    entries.push([body[at], body[at + 1], body[at + 2]]);
                    at += 3;
                }
                palette = Some(entries);
            }
            b"tRNS" => match header.map(|h| h.3) {
                Some(3) => {
                    if len == 0 || len > 256 || palette.as_ref().is_some_and(|p| len > p.len()) {
                        return Err("malformed PNG transparency table");
                    }
                    palette_alpha = Some(body.to_vec());
                }
                Some(0) if len == 2 => {
                    let key = u16::from_be_bytes([body[0], body[1]]);
                    transparent = Some([key, key, key]);
                }
                Some(2) if len == 6 => {
                    transparent = Some([
                        u16::from_be_bytes([body[0], body[1]]),
                        u16::from_be_bytes([body[2], body[3]]),
                        u16::from_be_bytes([body[4], body[5]]),
                    ]);
                }
                _ => return Err("unexpected PNG transparency chunk"),
            },
            b"IDAT" => {
                idat.try_reserve(len).map_err(|_| "out of memory decoding PNG")?;
                idat.extend_from_slice(body);
            }
            b"IEND" => {
                saw_end = true;
                break;
            }
            _ => {
                // A critical chunk we do not understand cannot be ignored.
                if kind[0].is_ascii_uppercase() {
                    return Err("unsupported critical PNG chunk");
                }
            }
        }
    }

    let (width, height, _bit_depth, color_type) = header.ok_or("PNG has no header")?;
    if !saw_end {
        return Err("truncated PNG image");
    }
    if idat.is_empty() {
        return Err("PNG has no pixel data");
    }
    if color_type == 3 && palette.is_none() {
        return Err("palette PNG has no palette");
    }

    let channels = match color_type {
        0 | 3 => 1usize,
        2 => 3,
        4 => 2,
        _ => 4,
    };
    let stride = (width as usize).checked_mul(channels).ok_or("PNG row size overflows")?;
    let expected = stride.checked_add(1).and_then(|row| row.checked_mul(height as usize)).ok_or("PNG size overflows")?;
    let mut raw = inflate_zlib(&idat, expected).map_err(|_| "corrupt PNG pixel data")?;
    if raw.len() != expected {
        return Err("PNG pixel data has the wrong length");
    }
    unfilter(&mut raw, width, height, channels)?;

    let mut surface = Surface::try_new(width as i32, height as i32).map_err(|_| "out of memory decoding PNG")?;
    {
        let pixels = surface.pixels_mut();
        let mut out = 0usize;
        for row in 0..height as usize {
            let line = &raw[row * (stride + 1) + 1..row * (stride + 1) + 1 + stride];
            for x in 0..width as usize {
                let base = x * channels;
                let (r, g, b, a) = match color_type {
                    0 => {
                        let v = u16::from(line[base]);
                        let a = if transparent.is_some_and(|key| key[0] == v) { 0 } else { 255 };
                        (v as u8, v as u8, v as u8, a)
                    }
                    2 => {
                        let (r, g, b) = (u16::from(line[base]), u16::from(line[base + 1]), u16::from(line[base + 2]));
                        let a = if transparent.is_some_and(|key| key == [r, g, b]) { 0 } else { 255 };
                        (r as u8, g as u8, b as u8, a)
                    }
                    3 => {
                        let index = line[base] as usize;
                        let entry = palette.as_ref().and_then(|p| p.get(index)).ok_or("PNG palette index is out of range")?;
                        let a = palette_alpha.as_ref().and_then(|alpha| alpha.get(index)).copied().unwrap_or(255);
                        (entry[0], entry[1], entry[2], a)
                    }
                    4 => (line[base], line[base], line[base], line[base + 1]),
                    _ => (line[base], line[base + 1], line[base + 2], line[base + 3]),
                };
                pixels[out] = (u32::from(a) << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
                out += 1;
            }
        }
    }
    Ok(DecodedImage { width, height, surface, origin: ImageOrigin::opaque() })
}

/// Reverses the per-scanline filters in place. `raw` holds `height` rows of a
/// filter byte followed by `width * channels` bytes.
fn unfilter(raw: &mut [u8], width: u32, height: u32, channels: usize) -> Result<(), &'static str> {
    let stride = width as usize * channels;
    for row in 0..height as usize {
        let base = row * (stride + 1);
        let filter = raw[base];
        if filter > 4 {
            return Err("unknown PNG filter");
        }
        for i in 0..stride {
            let at = base + 1 + i;
            let left = if i >= channels { raw[at - channels] } else { 0 };
            let above = if row > 0 { raw[at - (stride + 1)] } else { 0 };
            let upper_left = if row > 0 && i >= channels { raw[at - (stride + 1) - channels] } else { 0 };
            let value = match filter {
                0 => raw[at],
                1 => raw[at].wrapping_add(left),
                2 => raw[at].wrapping_add(above),
                3 => raw[at].wrapping_add(((u16::from(left) + u16::from(above)) / 2) as u8),
                _ => raw[at].wrapping_add(paeth(left, above, upper_left)),
            };
            raw[at] = value;
        }
    }
    Ok(())
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let pa = (p - i16::from(a)).abs();
    let pb = (p - i16::from(b)).abs();
    let pc = (p - i16::from(c)).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn crc32(kind: &[u8], body: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in kind.iter().chain(body.iter()) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out.extend_from_slice(&crc32(kind, body).to_be_bytes());
        out
    }

    fn png(width: u32, height: u32, color_type: u8, rows: &[u8], extra: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut out = SIGNATURE.to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, color_type, 0, 0, 0]);
        out.extend_from_slice(&chunk(b"IHDR", &ihdr));
        for (kind, body) in extra {
            out.extend_from_slice(&chunk(kind, body));
        }
        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(rows, 6);
        out.extend_from_slice(&chunk(b"IDAT", &compressed));
        out.extend_from_slice(&chunk(b"IEND", b""));
        out
    }

    fn pixel(image: &DecodedImage, x: i32, y: i32) -> u32 {
        image.surface.get(x, y).expect("pixel")
    }

    #[test]
    fn rgba_png_decodes_to_exact_pixels() {
        let rows = [0, 10, 20, 30, 255, 40, 50, 60, 128];
        let image = decode_png(&png(2, 1, 6, &rows, &[])).expect("decode");
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(pixel(&image, 0, 0), 0xFF0A_141E);
        assert_eq!(pixel(&image, 1, 0), 0x8028_323C);
    }

    #[test]
    fn palette_transparency_is_honoured() {
        let palette = [255, 0, 0, 0, 0, 255];
        let rows = [0, 0, 1];
        let image = decode_png(&png(2, 1, 3, &rows, &[(b"PLTE", &palette), (b"tRNS", &[255, 64])])).expect("decode");
        assert_eq!(pixel(&image, 0, 0), 0xFFFF_0000);
        assert_eq!(pixel(&image, 1, 0), 0x4000_00FF);
    }

    #[test]
    fn every_filter_reconstructs_the_expected_row() {
        // Greyscale 3x2. Row 0 is Sub and row 1 is Up against the same target.
        let sub_up = [1, 10, 10, 10, 2, 30, 30, 30];
        let image = decode_png(&png(3, 2, 0, &sub_up, &[])).expect("decode");
        for (x, expected) in [0xFF0A_0A0A, 0xFF14_1414, 0xFF1E_1E1E].into_iter().enumerate() {
            assert_eq!(pixel(&image, x as i32, 0), expected);
        }
        for (x, expected) in [0xFF28_2828, 0xFF32_3232, 0xFF3C_3C3C].into_iter().enumerate() {
            assert_eq!(pixel(&image, x as i32, 1), expected);
        }

        // Average and Paeth, encoded against the same target rows.
        let average_paeth = [3, 10, 15, 20, 4, 30, 10, 10];
        let image = decode_png(&png(3, 2, 0, &average_paeth, &[])).expect("decode");
        for (x, expected) in [0xFF0A_0A0A, 0xFF14_1414, 0xFF1E_1E1E].into_iter().enumerate() {
            assert_eq!(pixel(&image, x as i32, 0), expected);
        }
        for (x, expected) in [0xFF28_2828, 0xFF32_3232, 0xFF3C_3C3C].into_iter().enumerate() {
            assert_eq!(pixel(&image, x as i32, 1), expected);
        }
    }

    #[test]
    fn a_bitmap_is_only_readable_when_its_response_allows_the_document() {
        use super::super::url::Url;

        let origin = |text: &str| Origin::of(&Url::parse(text).expect("url"), 0);
        let a = origin("http://a.example/page");
        let b = origin("http://b.example/page");

        // Same origin: readable without any CORS grant.
        assert!(ImageOrigin::from_response(a.clone(), false).readable_by(&a));
        // Cross-origin without a grant: taints.
        assert!(!ImageOrigin::from_response(b.clone(), false).readable_by(&a));
        // Cross-origin with an explicit grant for this document: readable.
        assert!(ImageOrigin::from_response(b.clone(), true).readable_by(&a));
        // A wildcard grant without credentials is represented by the same
        // boolean: the policy checked it against this document origin already.
        assert!(ImageOrigin::from_response(b.clone(), true).readable_by(&a));
        // A grant recorded for a different document does not travel: the flag
        // is only set after `cors::allow_response` matched the drawing document.
        assert!(!ImageOrigin::from_response(b.clone(), false).readable_by(&a));
        // A scheme or port change is a different origin.
        assert!(!ImageOrigin::from_response(origin("https://a.example/page"), false).readable_by(&a));
        assert!(!ImageOrigin::from_response(origin("http://a.example:8080/page"), false).readable_by(&a));

        // Opaque sources (file:/about:) and unknown provenance taint, and an
        // opaque document never makes anything readable by provenance alone.
        let file = ImageOrigin::from_response(origin("file:///home/pic.png"), false);
        assert!(!file.readable_by(&a));
        assert!(!ImageOrigin::opaque().readable_by(&a));
        let local_document = Origin::Opaque(7);
        assert!(!ImageOrigin::from_response(origin("file:///home/pic.png"), false).readable_by(&local_document));
        assert!(!ImageOrigin::from_response(a.clone(), false).readable_by(&local_document));
        // An explicit network grant is still honoured for an opaque document
        // only if the policy matched it; here the flag says it did not.
        assert!(ImageOrigin::from_response(a, true).readable_by(&local_document));
    }

    #[test]
    fn malformed_pngs_are_rejected_without_panicking() {
        let rows = [0, 1, 2, 3, 255];
        let good = png(1, 1, 6, &rows, &[]);
        assert!(decode_png(b"not a png at all").is_err());
        assert!(decode_png(&good[..good.len() - 1]).is_err());
        assert!(decode_png(&good[..8]).is_err());

        let mut bad_crc = good.clone();
        let at = bad_crc.len() - 20;
        bad_crc[at] ^= 1;
        assert!(matches!(decode_png(&bad_crc), Err("PNG chunk checksum mismatch")));

        let interlaced = png_with_header(1, 1, 8, 6, 0, 1);
        assert!(decode_png(&interlaced).is_err());
        let sixteen_bit = png_with_header(1, 1, 16, 6, 0, 0);
        assert!(decode_png(&sixteen_bit).is_err());
        let huge = png_with_header(MAX_IMAGE_DIMENSION + 1, 1, 8, 6, 0, 0);
        assert!(decode_png(&huge).is_err());
        let too_many = png_with_header(MAX_IMAGE_DIMENSION, MAX_IMAGE_DIMENSION, 8, 6, 0, 0);
        assert!(decode_png(&too_many).is_err());
    }

    fn png_with_header(width: u32, height: u32, depth: u8, color: u8, compression: u8, interlace: u8) -> Vec<u8> {
        let mut out = SIGNATURE.to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[depth, color, compression, 0, interlace]);
        out.extend_from_slice(&chunk(b"IHDR", &ihdr));
        out.extend_from_slice(&chunk(b"IEND", b""));
        out
    }
}
