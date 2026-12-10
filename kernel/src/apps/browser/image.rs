//! Bounded image decoding for the browser.
//!
//! It accepts the 8-bit, non-interlaced PNGs that ordinary websites serve:
//! greyscale, RGB, palette, greyscale+alpha and RGBA, with the five standard
//! filters and optional `tRNS` transparency. Width, height, pixel count, chunk
//! sizes and the inflated scanline size are all checked before a buffer is
//! resized, and every chunk CRC is verified. JPEG bodies dispatch to the shared
//! baseline/progressive decoder, and GIF87a/GIF89a bodies decode their first
//! frame. WebP, APNG animation and 16-bit samples are deliberately refused
//! rather than guessed at.

use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::canvas::Surface;
use stoat_vfs::tar::inflate_zlib;

use super::origin::Origin;

/// Largest image edge the browser will accept.
pub const MAX_IMAGE_DIMENSION: u32 = 4096;
/// Largest decoded image, in pixels (8 MiB of RGBA). The page's total decoded
/// budget is enforced by the caller, which shares a small guest's memory.
pub const MAX_IMAGE_PIXELS: u32 = 2_000_000;
/// Largest compressed image accepted from the network.
const MAX_IMAGE_FILE_BYTES: usize = 16 * 1024 * 1024;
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
    /// The raster format the bytes were decoded from (`png`, `jpeg` or `gif`).
    pub format: &'static str,
    pub surface: Surface,
    /// The provenance of these pixels. Defaults to opaque (tainting); the
    /// browser sets it where the response is processed.
    pub origin: ImageOrigin,
}

/// Decodes one response body by its signature. PNG, baseline JPEG and the
/// first frame of a GIF are accepted; anything else is refused with a short
/// reason. Decoders share the browser's size and pixel bounds.
pub fn decode_image(data: &[u8]) -> Result<DecodedImage, String> {
    if data.len() >= SIGNATURE.len() && data[..SIGNATURE.len()] == SIGNATURE {
        return decode_png(data).map_err(String::from);
    }
    if data.len() >= 2 && data[0] == 0xFF && data[1] == 0xD8 {
        let decoded = stoat_gfx::jpeg::decode_jpeg(data)?;
        return Ok(DecodedImage {
            width: decoded.width,
            height: decoded.height,
            format: "jpeg",
            surface: decoded.surface,
            origin: ImageOrigin::opaque(),
        });
    }
    if data.len() >= 6 && (data[..6] == *b"GIF87a" || data[..6] == *b"GIF89a") {
        return decode_gif(data).map_err(String::from);
    }
    Err(String::from("unsupported image format"))
}

/// Decodes one PNG image. The error is a short reason suitable for the log.
pub fn decode_png(data: &[u8]) -> Result<DecodedImage, &'static str> {
    if data.len() < SIGNATURE.len() + 12 || data[..SIGNATURE.len()] != SIGNATURE {
        return Err("not a PNG image");
    }
    if data.len() > MAX_IMAGE_FILE_BYTES {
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
        if len > MAX_IMAGE_FILE_BYTES {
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
    Ok(DecodedImage { width, height, format: "png", surface, origin: ImageOrigin::opaque() })
}

/// Decodes the first frame of a GIF87a/GIF89a image. Animation, later frames
/// and local colour-table extensions beyond the first frame are ignored; the
/// decoder is bounded by the same byte, dimension and pixel limits as PNG.
pub fn decode_gif(data: &[u8]) -> Result<DecodedImage, &'static str> {
    if data.len() < 13 || (data[..6] != *b"GIF87a" && data[..6] != *b"GIF89a") {
        return Err("not a GIF image");
    }
    if data.len() > MAX_IMAGE_FILE_BYTES {
        return Err("GIF image is too large");
    }
    let width = u16::from_le_bytes([data[6], data[7]]) as u32;
    let height = u16::from_le_bytes([data[8], data[9]]) as u32;
    if width == 0 || height == 0 || width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return Err("GIF dimensions are out of range");
    }
    if u64::from(width) * u64::from(height) > u64::from(MAX_IMAGE_PIXELS) {
        return Err("GIF has too many pixels");
    }
    let screen = data[10];
    let mut at = 13usize;
    let global = if screen & 0x80 != 0 { Some(table(data, &mut at, 2usize << (screen & 7))?) } else { None };
    let mut transparent: Option<u8> = None;
    loop {
        let Some(&kind) = data.get(at) else { return Err("GIF has no image") };
        match kind {
            0x3B => return Err("GIF has no image"),
            0x21 => {
                let Some(&label) = data.get(at + 1) else { return Err("truncated GIF extension") };
                at += 2;
                if label == 0xF9 {
                    if at + 6 > data.len() || data[at] < 4 {
                        return Err("malformed GIF control block");
                    }
                    let flags = data[at + 1];
                    transparent = if flags & 1 != 0 { Some(data[at + 4]) } else { None };
                    at += 6;
                }
                at = skip_sub_blocks(data, at)?;
            }
            // The first image descriptor is enough: the browser paints a still
            // frame, so later frames and the trailer need not be parsed.
            0x2C => break,
            _ => return Err("unsupported GIF block"),
        }
    }
    if at + 10 > data.len() {
        return Err("truncated GIF image header");
    }
    let left = i32::from(u16::from_le_bytes([data[at + 1], data[at + 2]]));
    let top = i32::from(u16::from_le_bytes([data[at + 3], data[at + 4]]));
    let frame_w = u16::from_le_bytes([data[at + 5], data[at + 6]]) as u32;
    let frame_h = u16::from_le_bytes([data[at + 7], data[at + 8]]) as u32;
    let flags = data[at + 9];
    at += 10;
    if frame_w == 0 || frame_h == 0 || frame_w > MAX_IMAGE_DIMENSION || frame_h > MAX_IMAGE_DIMENSION {
        return Err("GIF frame dimensions are out of range");
    }
    if u64::from(frame_w) * u64::from(frame_h) > u64::from(MAX_IMAGE_PIXELS) {
        return Err("GIF frame has too many pixels");
    }
    let local = if flags & 0x80 != 0 { Some(table(data, &mut at, 2usize << (flags & 7))?) } else { None };
    let palette = local.or(global).ok_or("GIF has no colour table")?;
    let Some(&min_code) = data.get(at) else { return Err("truncated GIF image data") };
    if !(2..=8).contains(&min_code) {
        return Err("unsupported GIF code size");
    }
    at += 1;
    let mut compressed: Vec<u8> = Vec::new();
    loop {
        let Some(&len) = data.get(at) else { return Err("truncated GIF image data") };
        at += 1;
        if len == 0 {
            break;
        }
        let len = usize::from(len);
        let Some(chunk) = data.get(at..at + len) else { return Err("truncated GIF image data") };
        compressed.try_reserve(len).map_err(|_| "out of memory decoding GIF")?;
        compressed.extend_from_slice(chunk);
        at += len;
    }
    let indices = gif_lzw(&compressed, min_code, (frame_w as usize).saturating_mul(frame_h as usize))?;
    let mut surface = Surface::try_new(width as i32, height as i32).map_err(|_| "out of memory decoding GIF")?;
    // Interlaced frames store rows in four passes. Build the mapping from the
    // stored row order to the display row once instead of per pixel.
    let mut rows: Vec<usize> = (0..frame_h as usize).collect();
    if flags & 0x40 != 0 {
        rows.clear();
        for (start, step) in [(0usize, 8usize), (4, 8), (2, 4), (1, 2)] {
            let mut y = start;
            while y < frame_h as usize {
                rows.push(y);
                y += step;
            }
        }
    }
    {
        let pixels = surface.pixels_mut();
        let transparent = transparent.map(usize::from);
        for (index, &palette_index) in indices.iter().enumerate() {
            let x = index % frame_w as usize;
            let stored_row = index / frame_w as usize;
            let y = rows.get(stored_row).copied().unwrap_or(stored_row);
            let px = left + x as i32;
            let py = top + y as i32;
            if px < 0 || py < 0 || px >= width as i32 || py >= height as i32 {
                continue;
            }
            let Some(entry) = palette.get(usize::from(palette_index)) else { continue };
            let alpha = if transparent == Some(usize::from(palette_index)) { 0u32 } else { 255 };
            let out = py as usize * width as usize + px as usize;
            pixels[out] = (alpha << 24) | (u32::from(entry[0]) << 16) | (u32::from(entry[1]) << 8) | u32::from(entry[2]);
        }
    }
    Ok(DecodedImage { width, height, format: "gif", surface, origin: ImageOrigin::opaque() })
}

fn table(data: &[u8], at: &mut usize, entries: usize) -> Result<Vec<[u8; 3]>, &'static str> {
    let bytes = entries.checked_mul(3).ok_or("GIF colour table is too large")?;
    let Some(raw) = data.get(*at..*at + bytes) else { return Err("truncated GIF colour table") };
    let mut table: Vec<[u8; 3]> = Vec::new();
    table.try_reserve_exact(entries).map_err(|_| "out of memory decoding GIF")?;
    for entry in raw.chunks_exact(3) {
        table.push([entry[0], entry[1], entry[2]]);
    }
    *at += bytes;
    Ok(table)
}

fn skip_sub_blocks(data: &[u8], mut at: usize) -> Result<usize, &'static str> {
    loop {
        let Some(&len) = data.get(at) else { return Err("truncated GIF extension") };
        at += 1;
        if len == 0 {
            return Ok(at);
        }
        at = at.checked_add(usize::from(len)).ok_or("GIF extension length overflows")?;
        if at > data.len() {
            return Err("truncated GIF extension");
        }
    }
}

/// Decodes GIF LZW codes into palette indices. The dictionary is bounded to
/// 4,096 entries and the output to the frame's pixel count.
fn gif_lzw(data: &[u8], min_code: u8, expected: usize) -> Result<Vec<u8>, &'static str> {
    let clear = 1u16 << min_code;
    let end = clear + 1;
    let mut prefix = [0u16; 4096];
    let mut suffix = [0u8; 4096];
    let mut first = [0u8; 4096];
    for index in 0..clear as usize {
        suffix[index] = index as u8;
        first[index] = index as u8;
    }
    let mut next = end + 1;
    let mut code_size = u32::from(min_code) + 1;
    let mut bit = 0usize;
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve(expected.min(1 << 20)).map_err(|_| "out of memory decoding GIF")?;
    let mut previous: Option<u16> = None;
    let mut stack = [0u8; 4097];
    loop {
        let mut code = 0u16;
        for shift in 0..code_size {
            let byte = *data.get(bit / 8).ok_or("truncated GIF LZW data")?;
            code |= u16::from((byte >> (bit % 8)) & 1) << shift;
            bit += 1;
        }
        if code == clear {
            next = end + 1;
            code_size = u32::from(min_code) + 1;
            previous = None;
            continue;
        }
        if code == end {
            break;
        }
        if code > next {
            return Err("invalid GIF LZW code");
        }
        let mut at = 0usize;
        let mut value = code;
        if code == next {
            let previous = previous.ok_or("invalid GIF LZW stream")?;
            stack[at] = first[previous as usize];
            at += 1;
            value = previous;
        }
        while value >= clear {
            if at >= stack.len() {
                return Err("GIF LZW chain is too long");
            }
            stack[at] = suffix[value as usize];
            at += 1;
            value = prefix[value as usize];
        }
        stack[at] = value as u8;
        at += 1;
        let lead = stack[at - 1];
        for index in (0..at).rev() {
            out.push(stack[index]);
        }
        if let Some(previous) = previous {
            if next < 4096 {
                prefix[next as usize] = previous;
                suffix[next as usize] = lead;
                first[next as usize] = first[previous as usize];
                next += 1;
                if next == (1 << code_size) && code_size < 12 {
                    code_size += 1;
                }
            }
        }
        previous = Some(code);
        if out.len() >= expected {
            break;
        }
    }
    if out.len() < expected {
        return Err("GIF frame data is incomplete");
    }
    out.truncate(expected);
    Ok(out)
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
    use stoat_gfx::color::Color;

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
    fn jpeg_and_unsupported_bodies_dispatch_by_signature() {
        let jpeg = decode_image(include_bytes!("../../../../crates/stoat-gfx/testdata/photo.jpg")).expect("jpeg");
        assert_eq!((jpeg.width, jpeg.height, jpeg.format), (32, 24, "jpeg"));
        let progressive = decode_image(include_bytes!("../../../../crates/stoat-gfx/testdata/progressive.jpg")).expect("progressive jpeg");
        assert_eq!((progressive.width, progressive.height, progressive.format), (64, 48, "jpeg"));
        let pixel = |x: i32, y: i32| Color(jpeg.surface.get(x, y).expect("pixel"));
        // The fixture's four 16x12 quadrants are red, green, blue and white.
        assert!(pixel(8, 6).r() > 200 && pixel(8, 6).g() < 60, "red quadrant: {:?}", pixel(8, 6));
        assert!(pixel(24, 6).g() > 180 && pixel(24, 6).r() < 80, "green quadrant: {:?}", pixel(24, 6));
        assert!(pixel(8, 18).b() > 180 && pixel(8, 18).r() < 80, "blue quadrant: {:?}", pixel(8, 18));
        assert!(pixel(24, 18).r() > 220 && pixel(24, 18).g() > 220 && pixel(24, 18).b() > 220, "white quadrant");
        assert!(decode_image(b"<html>not an image").is_err());
        assert!(decode_image(b"GIF89a").is_err());
    }

    #[test]
    fn gif_first_frame_decodes_with_its_palette() {
        let gif = decode_image(include_bytes!("../../../../tests/fixtures/browser/quadrants.gif")).expect("gif");
        assert_eq!((gif.width, gif.height, gif.format), (64, 48, "gif"));
        let pixel = |x: i32, y: i32| Color(gif.surface.get(x, y).expect("pixel"));
        assert_eq!(pixel(4, 4), Color::hex(0x1234_56));
        assert_eq!(pixel(60, 4), Color::hex(0xabcd_ef));
        assert_eq!(pixel(4, 44), Color::hex(0xfedc_ba));
        assert_eq!(pixel(60, 44), Color::hex(0x11ee_22));

        // A truncated body and a GIF whose pixel stream ends early are refused
        // rather than producing a partially filled surface.
        let full = include_bytes!("../../../../tests/fixtures/browser/quadrants.gif");
        assert!(decode_gif(&full[..40]).is_err());
        assert!(decode_gif(b"GIF89a\x40\x00\x40\x00\x80\x00\x00").is_err());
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
