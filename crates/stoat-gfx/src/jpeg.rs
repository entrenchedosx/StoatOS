//! A bounded baseline and progressive JPEG decoder.
//!
//! One decoder serves both image viewers: the Ring 3 Image Viewer and PDF
//! reader call it for user files, and the shell calls it for the embedded
//! wallpaper photographs. It accepts the ordinary 8-bit
//! sequential and progressive JPEG files cameras and web sites emit
//! (SOF0/SOF1/SOF2), with grayscale, YCbCr and RGB components, arbitrary
//! 4:4:4/4:2:2/4:2:0 sampling, spectral selection, successive approximation
//! and restart intervals. Huffman tables, quantization tables and dimensions
//! are checked before allocation. Arithmetic coding, CMYK, 12-bit samples and
//! files over the viewer's image limits are refused with a short reason
//! instead of guessed at.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::canvas::Surface;

pub const MAX_JPEG_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_JPEG_DIMENSION: u32 = 4096;
pub const MAX_JPEG_PIXELS: u32 = 2_000_000;

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56,
    57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

pub struct DecodedJpeg {
    pub surface: Surface,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone)]
struct Huffman {
    values: Vec<u8>,
    min_code: [i32; 17],
    max_code: [i32; 17],
    value_at: [i32; 17],
}

impl Huffman {
    fn new(bits: [u8; 17], values: Vec<u8>) -> Result<Self, &'static str> {
        let mut code = 0i32;
        let mut at = 0i32;
        let mut min_code = [0i32; 17];
        let mut max_code = [-1i32; 17];
        let mut value_at = [0i32; 17];
        for length in 1..=16 {
            let count = i32::from(bits[length]);
            if count > 0 {
                min_code[length] = code;
                value_at[length] = at;
                code += count;
                at += count;
                max_code[length] = code - 1;
            }
            if code > (1 << length) {
                return Err("invalid JPEG Huffman table");
            }
            code <<= 1;
        }
        if at as usize != values.len() {
            return Err("JPEG Huffman table length mismatch");
        }
        let _ = bits;
        Ok(Self { values, min_code, max_code, value_at })
    }
}

struct BitReader<'a> {
    data: &'a [u8],
    at: usize,
    bit: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0, bit: 0 }
    }

    fn read_bit(&mut self) -> Option<u8> {
        if self.at >= self.data.len() {
            return None;
        }
        let value = (self.data[self.at] >> (7 - self.bit)) & 1;
        self.bit += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.at += 1;
        }
        Some(value)
    }

    fn read_bits(&mut self, count: u8) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..count {
            value = (value << 1) | u32::from(self.read_bit()?);
        }
        Some(value)
    }

    fn align(&mut self) {
        self.bit = 0;
    }

    fn restart(&mut self) -> Option<u8> {
        self.align();
        if self.at + 1 >= self.data.len() || self.data[self.at] != 0xFF || !(0xD0..=0xD7).contains(&self.data[self.at + 1]) {
            return None;
        }
        let marker = self.data[self.at + 1];
        self.at += 2;
        Some(marker)
    }

    fn decode(&mut self, table: &Huffman) -> Option<u8> {
        let mut code = 0i32;
        for length in 1..=16 {
            code = (code << 1) | i32::from(self.read_bit()?);
            if code <= table.max_code[length] {
                let index = table.value_at[length] + code - table.min_code[length];
                return table.values.get(index as usize).copied();
            }
        }
        None
    }

    fn receive_extend(&mut self, count: u8) -> Option<i32> {
        if count == 0 {
            return Some(0);
        }
        if count > 16 {
            return None;
        }
        let value = self.read_bits(count)? as i32;
        let threshold = 1i32 << (count - 1);
        Some(if value < threshold { value - (1i32 << count) + 1 } else { value })
    }
}

#[derive(Clone)]
struct Component {
    id: u8,
    h: u32,
    v: u32,
    quant: usize,
    dc: usize,
    ac: usize,
    /// Samples at this component's own resolution.
    plane: Vec<u8>,
    width: u32,
    height: u32,
    /// Quantized coefficients in zigzag order, one 64-entry block after
    /// another. Only a progressive frame fills this; a sequential scan writes
    /// its samples into `plane` directly.
    coeffs: Vec<i32>,
}

struct Frame {
    width: u32,
    height: u32,
    max_h: u32,
    max_v: u32,
    progressive: bool,
    components: Vec<Component>,
}

pub fn decode_jpeg(data: &[u8]) -> Result<DecodedJpeg, String> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err(String::from("not a JPEG image"));
    }
    if data.len() > MAX_JPEG_BYTES {
        return Err(String::from("JPEG image is too large"));
    }
    let mut at = 2usize;
    let mut quant: [Option<[u16; 64]>; 4] = [None; 4];
    let mut dc: [Option<Huffman>; 4] = [None, None, None, None];
    let mut ac: [Option<Huffman>; 4] = [None, None, None, None];
    let mut frame: Option<Frame> = None;
    let mut restart_interval = 0u32;
    let mut adobe_transform: Option<u8> = None;

    while at + 1 < data.len() {
        if data[at] != 0xFF {
            at += 1;
            continue;
        }
        let marker = data[at + 1];
        at += 2;
        if marker == 0xD9 {
            break;
        }
        if marker == 0xDA {
            let frame = frame.as_mut().ok_or("JPEG has no frame header")?;
            if frame.components.iter().any(|c| c.dc >= 4 || c.ac >= 4) {
                return Err(String::from("invalid JPEG component table selector"));
            }
            if frame.progressive {
                at = decode_progressive_scan(data, at, frame, &quant, &dc, &ac, restart_interval)?;
                continue;
            }
            let mut components = core::mem::take(&mut frame.components);
            for component in &mut components {
                component.dc = component.dc.min(3);
                component.ac = component.ac.min(3);
            }
            decode_scan(data, at, frame, &mut components, &quant, &dc, &ac, restart_interval, adobe_transform)?;
            return finish_frame(frame.width, frame.height, components, adobe_transform);
        }
        if (0xE0..=0xEF).contains(&marker) || marker == 0xFE || marker == 0x01 {
            if at + 1 >= data.len() {
                return Err(String::from("truncated JPEG segment"));
            }
            let length = u16::from_be_bytes([data[at], data[at + 1]]) as usize;
            if length < 2 || at + length > data.len() {
                return Err(String::from("truncated JPEG segment"));
            }
            if marker == 0xEE && length >= 14 && &data[at + 2..at + 7] == b"Adobe" {
                adobe_transform = Some(data[at + 13]);
            }
            at += length;
            continue;
        }
        if at + 1 >= data.len() {
            return Err(String::from("truncated JPEG segment"));
        }
        let length = u16::from_be_bytes([data[at], data[at + 1]]) as usize;
        if length < 2 || at + length > data.len() {
            return Err(String::from("truncated JPEG segment"));
        }
        let body = &data[at + 2..at + length];
        match marker {
            0xDB => parse_quantization(body, &mut quant)?,
            0xC0 | 0xC1 | 0xC2 => frame = Some(parse_frame(body, marker)?),
            0xC4 => parse_huffman(body, &mut dc, &mut ac)?,
            0xC3 | 0xC5..=0xCF => return Err(String::from("unsupported JPEG coding process")),
            0xDD => {
                if body.len() != 2 {
                    return Err(String::from("malformed JPEG restart interval"));
                }
                restart_interval = u32::from(u16::from_be_bytes([body[0], body[1]]));
            }
            _ => {}
        }
        at += length;
    }
    if let Some(mut frame) = frame {
        if frame.progressive {
            reconstruct_progressive(&mut frame, &quant)?;
            let Frame { width, height, components, .. } = frame;
            return finish_frame(width, height, components, adobe_transform);
        }
    }
    Err(String::from("JPEG has no image scan"))
}

fn parse_quantization(body: &[u8], quant: &mut [Option<[u16; 64]>; 4]) -> Result<(), String> {
    let mut at = 0usize;
    while at < body.len() {
        let info = body[at];
        at += 1;
        let precision = info >> 4;
        let index = usize::from(info & 15);
        if index >= 4 || precision > 1 {
            return Err(String::from("unsupported JPEG quantization table"));
        }
        let bytes = if precision == 0 { 64 } else { 128 };
        if at + bytes > body.len() {
            return Err(String::from("truncated JPEG quantization table"));
        }
        let mut table = [0u16; 64];
        for (slot, value) in table.iter_mut().enumerate() {
            *value = if precision == 0 {
                u16::from(body[at + slot])
            } else {
                u16::from_be_bytes([body[at + slot * 2], body[at + slot * 2 + 1]])
            };
        }
        quant[index] = Some(table);
        at += bytes;
    }
    Ok(())
}

fn parse_frame(body: &[u8], marker: u8) -> Result<Frame, String> {
    if body.len() < 6 {
        return Err(String::from("truncated JPEG frame header"));
    }
    let precision = body[0];
    let height = u32::from(u16::from_be_bytes([body[1], body[2]]));
    let width = u32::from(u16::from_be_bytes([body[3], body[4]]));
    let count = usize::from(body[5]);
    if precision != 8 || !matches!(marker, 0xC0 | 0xC1 | 0xC2) {
        return Err(String::from("unsupported JPEG sample precision"));
    }
    let progressive = marker == 0xC2;
    if height == 0 || width == 0 || height > MAX_JPEG_DIMENSION || width > MAX_JPEG_DIMENSION {
        return Err(String::from("JPEG dimensions are out of range"));
    }
    if u64::from(width) * u64::from(height) > u64::from(MAX_JPEG_PIXELS) {
        return Err(String::from("JPEG has too many pixels"));
    }
    if !matches!(count, 1 | 3) {
        return Err(String::from("unsupported JPEG colour format"));
    }
    if body.len() != 6 + count * 3 {
        return Err(String::from("malformed JPEG frame header"));
    }
    let mut components = Vec::new();
    components.try_reserve_exact(count).map_err(|_| String::from("out of memory decoding JPEG"))?;
    let mut max_h = 1u32;
    let mut max_v = 1u32;
    for index in 0..count {
        let at = 6 + index * 3;
        let id = body[at];
        let h = u32::from(body[at + 1] >> 4);
        let v = u32::from(body[at + 1] & 15);
        let quant = usize::from(body[at + 2]);
        if h == 0 || v == 0 || h > 4 || v > 4 || quant >= 4 {
            return Err(String::from("unsupported JPEG sampling factor"));
        }
        max_h = max_h.max(h);
        max_v = max_v.max(v);
        components.push(Component { id, h, v, quant, dc: 0, ac: 0, plane: Vec::new(), width: 0, height: 0, coeffs: Vec::new() });
    }
    // Allocate each component plane now, with the exact block-padded size the
    // decoder will fill. This is the only large allocation besides the result.
    let mcu_cols = (width.div_ceil(8 * max_h)) as usize;
    let mcu_rows = (height.div_ceil(8 * max_v)) as usize;
    for component in &mut components {
        component.width = (mcu_cols * component.h as usize * 8) as u32;
        component.height = (mcu_rows * component.v as usize * 8) as u32;
        let length = (component.width as usize)
            .checked_mul(component.height as usize)
            .ok_or_else(|| String::from("JPEG component size overflows"))?;
        component.plane = vec![0u8; length];
    }
    Ok(Frame { width, height, max_h, max_v, progressive, components })
}

fn parse_huffman(body: &[u8], dc: &mut [Option<Huffman>; 4], ac: &mut [Option<Huffman>; 4]) -> Result<(), String> {
    let mut at = 0usize;
    while at < body.len() {
        if at + 17 > body.len() {
            return Err(String::from("truncated JPEG Huffman table"));
        }
        let info = body[at];
        at += 1;
        let class = info >> 4;
        let index = usize::from(info & 15);
        if index >= 4 || class > 1 {
            return Err(String::from("unsupported JPEG Huffman table"));
        }
        let mut bits = [0u8; 17];
        bits[1..].copy_from_slice(&body[at..at + 16]);
        at += 16;
        let total: usize = bits.iter().map(|&v| usize::from(v)).sum();
        if total > 256 || at + total > body.len() {
            return Err(String::from("malformed JPEG Huffman table"));
        }
        let values = body[at..at + total].to_vec();
        at += total;
        let table = Huffman::new(bits, values)?;
        if class == 0 {
            dc[index] = Some(table);
        } else {
            ac[index] = Some(table);
        }
    }
    Ok(())
}

fn decode_scan(
    data: &[u8],
    start: usize,
    frame: &Frame,
    components: &mut [Component],
    quant: &[Option<[u16; 64]>; 4],
    dc: &[Option<Huffman>; 4],
    ac: &[Option<Huffman>; 4],
    restart_interval: u32,
    _adobe_transform: Option<u8>,
) -> Result<(), String> {
    if start + 1 >= data.len() {
        return Err(String::from("truncated JPEG scan"));
    }
    let scan_len = u16::from_be_bytes([data[start], data[start + 1]]) as usize;
    if scan_len < 3 || start + scan_len > data.len() {
        return Err(String::from("truncated JPEG scan header"));
    }
    let scan = &data[start + 2..start + scan_len];
    let count = usize::from(scan[0]);
    if count == 0 || count > components.len() || scan.len() != 1 + count * 2 + 3 {
        return Err(String::from("malformed JPEG scan header"));
    }
    let mut order = Vec::new();
    order.try_reserve_exact(count).map_err(|_| String::from("out of memory decoding JPEG"))?;
    for index in 0..count {
        let id = scan[1 + index * 2];
        let tables = scan[2 + index * 2];
        let component = components.iter().position(|c| c.id == id).ok_or("JPEG scan names an unknown component")?;
        if tables >> 4 >= 4 || tables & 15 >= 4 {
            return Err(String::from("invalid JPEG scan table selector"));
        }
        components[component].dc = usize::from(tables >> 4);
        components[component].ac = usize::from(tables & 15);
        order.push(component);
    }
    let entropy = entropy_bytes(&data[start + scan_len..]);
    let mut bits = BitReader::new(&entropy);
    let mcu_cols = frame.width.div_ceil(8 * frame.max_h) as usize;
    let mcu_rows = frame.height.div_ceil(8 * frame.max_v) as usize;
    let mut predictors = vec![0i32; components.len()];
    let mut decoded = 0u32;
    for my in 0..mcu_rows {
        for mx in 0..mcu_cols {
            if restart_interval > 0 && decoded > 0 && decoded.is_multiple_of(restart_interval) {
                if bits.restart().is_none() {
                    return Err(String::from("JPEG restart marker is missing"));
                }
                predictors.fill(0);
            }
            for &index in &order {
                let (h, v) = (components[index].h as usize, components[index].v as usize);
                for by in 0..v {
                    for bx in 0..h {
                        decode_block(
                            &mut bits,
                            components,
                            index,
                            mcu_cols,
                            mx * h + bx,
                            my * v + by,
                            predictors.get_mut(index).unwrap(),
                            quant,
                            dc,
                            ac,
                        )?;
                    }
                }
            }
            decoded += 1;
        }
    }
    Ok(())
}

/// Decodes one progressive scan into the frame's coefficient blocks and
/// returns the offset of the next marker after the entropy data. Every scan
/// carries a spectral band (`Ss..=Se`) and a successive-approximation pair:
/// `Ah == 0` is a first scan, `Ah == Al + 1` refines the band by one bit.
fn decode_progressive_scan(
    data: &[u8],
    start: usize,
    frame: &mut Frame,
    quant: &[Option<[u16; 64]>; 4],
    dc: &[Option<Huffman>; 4],
    ac: &[Option<Huffman>; 4],
    restart_interval: u32,
) -> Result<usize, String> {
    if start + 1 >= data.len() {
        return Err(String::from("truncated JPEG scan"));
    }
    let scan_len = u16::from_be_bytes([data[start], data[start + 1]]) as usize;
    if scan_len < 3 || start + scan_len > data.len() {
        return Err(String::from("truncated JPEG scan header"));
    }
    let scan = &data[start + 2..start + scan_len];
    let count = usize::from(scan[0]);
    if count == 0 || count > frame.components.len() || scan.len() != 1 + count * 2 + 3 {
        return Err(String::from("malformed JPEG scan header"));
    }
    let ss = usize::from(scan[1 + count * 2]);
    let se = usize::from(scan[2 + count * 2]);
    let ah = scan[3 + count * 2] >> 4;
    let al = scan[3 + count * 2] & 15;
    if ss > 63 || se > 63 || ss > se || (ss == 0 && se != 0) || (ss > 0 && count != 1) {
        return Err(String::from("invalid progressive JPEG spectral selection"));
    }
    if ah > 13 || al > 13 || (ah > 0 && al + 1 != ah) {
        return Err(String::from("invalid progressive JPEG successive approximation"));
    }
    let refine = ah > 0;

    let mut order = Vec::new();
    order.try_reserve_exact(count).map_err(|_| String::from("out of memory decoding JPEG"))?;
    for index in 0..count {
        let id = scan[1 + index * 2];
        let tables = scan[2 + index * 2];
        let component = frame.components.iter().position(|c| c.id == id).ok_or("JPEG scan names an unknown component")?;
        if tables >> 4 >= 4 || tables & 15 >= 4 {
            return Err(String::from("invalid JPEG scan table selector"));
        }
        frame.components[component].dc = usize::from(tables >> 4);
        frame.components[component].ac = usize::from(tables & 15);
        order.push(component);
    }

    for component in &mut frame.components {
        let blocks_x = component.width as usize / 8;
        let blocks_y = component.height as usize / 8;
        let length = blocks_x
            .checked_mul(blocks_y)
            .and_then(|blocks| blocks.checked_mul(64))
            .ok_or_else(|| String::from("JPEG coefficient grid overflows"))?;
        if component.coeffs.len() != length {
            component.coeffs = Vec::new();
            component.coeffs.try_reserve_exact(length).map_err(|_| String::from("out of memory decoding JPEG"))?;
            component.coeffs.resize(length, 0);
        }
    }

    let mcu_cols = frame.width.div_ceil(8 * frame.max_h) as usize;
    let mcu_rows = frame.height.div_ceil(8 * frame.max_v) as usize;
    let entropy_start = start + scan_len;
    let end = scan_end(data, entropy_start);
    let entropy = entropy_bytes(&data[entropy_start..end]);
    let mut bits = BitReader::new(&entropy);
    let component_count = frame.components.len();
    let mut predictors = vec![0i32; component_count];
    let mut eobrun = 0u32;
    let mut decoded = 0u32;
    let components = &mut frame.components;

    if count > 1 {
        for my in 0..mcu_rows {
            for mx in 0..mcu_cols {
                if restart_interval > 0 && decoded > 0 && decoded.is_multiple_of(restart_interval) {
                    if bits.restart().is_none() {
                        return Err(String::from("JPEG restart marker is missing"));
                    }
                    predictors.fill(0);
                    eobrun = 0;
                }
                for &index in &order {
                    let (h, v) = (components[index].h as usize, components[index].v as usize);
                    let blocks_x = components[index].width as usize / 8;
                    for by in 0..v {
                        for bx in 0..h {
                            let block = (my * v + by) * blocks_x + mx * h + bx;
                            decode_progressive_block(
                                &mut bits,
                                components,
                                index,
                                block,
                                ss,
                                se,
                                al,
                                refine,
                                predictors.get_mut(index).unwrap(),
                                &mut eobrun,
                                dc,
                                ac,
                            )?;
                        }
                    }
                }
                decoded += 1;
            }
        }
    } else {
        let index = order[0];
        let blocks_x = components[index].width as usize / 8;
        let blocks_y = components[index].height as usize / 8;
        for by in 0..blocks_y {
            for bx in 0..blocks_x {
                if restart_interval > 0 && decoded > 0 && decoded.is_multiple_of(restart_interval) {
                    if bits.restart().is_none() {
                        return Err(String::from("JPEG restart marker is missing"));
                    }
                    predictors.fill(0);
                    eobrun = 0;
                }
                decode_progressive_block(
                    &mut bits,
                    components,
                    index,
                    by * blocks_x + bx,
                    ss,
                    se,
                    al,
                    refine,
                    predictors.get_mut(index).unwrap(),
                    &mut eobrun,
                    dc,
                    ac,
                )?;
                decoded += 1;
            }
        }
    }

    let _ = quant;
    Ok(end)
}

#[allow(clippy::too_many_arguments)]
fn decode_progressive_block(
    bits: &mut BitReader<'_>,
    components: &mut [Component],
    index: usize,
    block: usize,
    ss: usize,
    se: usize,
    al: u8,
    refine: bool,
    predictor: &mut i32,
    eobrun: &mut u32,
    dc: &[Option<Huffman>; 4],
    ac: &[Option<Huffman>; 4],
) -> Result<(), String> {
    let dc_selector = components[index].dc;
    let ac_selector = components[index].ac;
    let dc_table = dc.get(dc_selector).and_then(Option::as_ref);
    let ac_table = ac.get(ac_selector).and_then(Option::as_ref);
    let base = block.checked_mul(64).ok_or("JPEG coefficient block overflows")?;
    let coeffs = components[index].coeffs.get_mut(base..base + 64).ok_or("JPEG scan exceeds its coefficient grid")?;
    if ss == 0 {
        if refine {
            decode_dc_refine(bits, coeffs, al)
        } else {
            let table = dc_table.ok_or("JPEG scan uses a missing DC table")?;
            decode_dc_first(bits, table, coeffs, predictor, al)
        }
    } else {
        let table = ac_table.ok_or("JPEG scan uses a missing AC table")?;
        if refine {
            decode_ac_refine(bits, table, coeffs, ss, se, al, eobrun)
        } else {
            decode_ac_first(bits, table, coeffs, ss, se, al, eobrun)
        }
    }
}

fn decode_dc_first(bits: &mut BitReader<'_>, table: &Huffman, coeffs: &mut [i32], predictor: &mut i32, al: u8) -> Result<(), String> {
    let category = bits.decode(table).ok_or("truncated JPEG DC coefficient")?;
    if category > 16 {
        return Err(String::from("invalid JPEG DC category"));
    }
    *predictor = predictor.wrapping_add(bits.receive_extend(category).ok_or("truncated JPEG DC value")?);
    coeffs[0] = scale_coefficient(*predictor, al);
    Ok(())
}

fn decode_dc_refine(bits: &mut BitReader<'_>, coeffs: &mut [i32], al: u8) -> Result<(), String> {
    if bits.read_bit().ok_or("truncated JPEG DC refinement")? == 1 {
        coeffs[0] |= 1 << al;
    }
    Ok(())
}

fn decode_ac_first(
    bits: &mut BitReader<'_>,
    table: &Huffman,
    coeffs: &mut [i32],
    ss: usize,
    se: usize,
    al: u8,
    eobrun: &mut u32,
) -> Result<(), String> {
    if *eobrun > 0 {
        *eobrun -= 1;
        return Ok(());
    }
    let mut position = ss;
    while position <= se {
        let symbol = bits.decode(table).ok_or("truncated JPEG AC coefficient")?;
        let run = usize::from(symbol >> 4);
        let size = symbol & 15;
        if size == 0 {
            if run != 15 {
                let extra = if run > 0 { bits.read_bits(run as u8).ok_or("truncated JPEG EOB run")? } else { 0 };
                *eobrun = (1u32 << run) + extra;
                *eobrun -= 1;
                return Ok(());
            }
            position += 16;
            continue;
        }
        if size > 16 {
            return Err(String::from("invalid JPEG AC category"));
        }
        position += run;
        if position > se {
            return Err(String::from("JPEG AC coefficient runs past the band"));
        }
        let value = bits.receive_extend(size).ok_or("truncated JPEG AC value")?;
        coeffs[ZIGZAG[position]] = scale_coefficient(value, al);
        position += 1;
    }
    Ok(())
}

fn decode_ac_refine(
    bits: &mut BitReader<'_>,
    table: &Huffman,
    coeffs: &mut [i32],
    ss: usize,
    se: usize,
    al: u8,
    eobrun: &mut u32,
) -> Result<(), String> {
    let mut position = ss;
    if *eobrun > 0 {
        refine_range(bits, coeffs, ss, se, al)?;
        *eobrun -= 1;
        return Ok(());
    }
    let mut ended = false;
    while position <= se {
        let symbol = bits.decode(table).ok_or("truncated JPEG AC refinement")?;
        let run = usize::from(symbol >> 4);
        let size = symbol & 15;
        if size == 0 {
            if run != 15 {
                let extra = if run > 0 { bits.read_bits(run as u8).ok_or("truncated JPEG EOB run")? } else { 0 };
                *eobrun = (1u32 << run) + extra;
                ended = true;
                break;
            }
            // ZRL: 16 positions pass with correction bits on nonzero values.
            for _ in 0..16 {
                if position > se {
                    break;
                }
                refine_one(bits, coeffs, ZIGZAG[position], al)?;
                position += 1;
            }
            continue;
        }
        if size != 1 {
            return Err(String::from("invalid progressive JPEG AC refinement value"));
        }
        let sign = bits.read_bit().ok_or("truncated JPEG AC refinement sign")?;
        let new_value = if sign == 1 { 1i32 << al } else { -(1i32 << al) };
        let mut zeros = run;
        while position <= se {
            let slot = ZIGZAG[position];
            if coeffs[slot] != 0 {
                refine_one(bits, coeffs, slot, al)?;
            } else if zeros == 0 {
                coeffs[slot] = new_value;
                position += 1;
                break;
            } else {
                zeros -= 1;
            }
            position += 1;
        }
    }
    if ended {
        refine_range(bits, coeffs, position.min(se), se, al)?;
        *eobrun -= 1;
    }
    Ok(())
}

fn refine_one(bits: &mut BitReader<'_>, coeffs: &mut [i32], slot: usize, al: u8) -> Result<(), String> {
    if coeffs[slot] == 0 {
        return Ok(());
    }
    if bits.read_bit().ok_or("truncated JPEG refinement bit")? == 1 {
        let delta = 1i32 << al;
        coeffs[slot] += if coeffs[slot] > 0 { delta } else { -delta };
    }
    Ok(())
}

fn refine_range(bits: &mut BitReader<'_>, coeffs: &mut [i32], from: usize, to: usize, al: u8) -> Result<(), String> {
    for position in from..=to {
        refine_one(bits, coeffs, ZIGZAG[position], al)?;
    }
    Ok(())
}

fn scale_coefficient(value: i32, al: u8) -> i32 {
    (i64::from(value) << al).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Reconstructs each component's sample plane from the coefficients all the
/// progressive scans accumulated. The quantization table is stored in zigzag
/// order, so it is applied while the coefficient moves to its natural index.
fn reconstruct_progressive(frame: &mut Frame, quant: &[Option<[u16; 64]>; 4]) -> Result<(), String> {
    for component in &mut frame.components {
        let table = quant
            .get(component.quant)
            .and_then(Option::as_ref)
            .ok_or("JPEG uses a missing quantization table")?;
        let width = component.width as usize;
        let height = component.height as usize;
        let plane_length = width.checked_mul(height).ok_or("JPEG component size overflows")?;
        component.plane.clear();
        component.plane.try_reserve_exact(plane_length).map_err(|_| String::from("out of memory decoding JPEG"))?;
        component.plane.resize(plane_length, 0);
        let blocks_x = width / 8;
        let blocks_y = height / 8;
        for by in 0..blocks_y {
            for bx in 0..blocks_x {
                let base = (by * blocks_x + bx) * 64;
                let mut coefficients = [0i32; 64];
                for zigzag in 0..64 {
                    coefficients[ZIGZAG[zigzag]] = dequantize(component.coeffs[base + zigzag], table[zigzag]);
                }
                let samples = idct(&coefficients);
                for y in 0..8 {
                    for x in 0..8 {
                        component.plane[(by * 8 + y) * width + bx * 8 + x] = samples[y * 8 + x];
                    }
                }
            }
        }
    }
    Ok(())
}

/// Finds the first byte of the next marker after entropy data. `0xFF 0x00` is
/// a stuffed data byte and `0xFFD0`-`0xFFD7` are restart markers inside the
/// scan; every other `0xFF` followed by a nonzero byte starts a new segment.
fn scan_end(data: &[u8], start: usize) -> usize {
    let mut at = start;
    while at + 1 < data.len() {
        if data[at] != 0xFF {
            at += 1;
            continue;
        }
        match data[at + 1] {
            0x00 | 0xD0..=0xD7 => at += 2,
            _ => return at,
        }
    }
    data.len()
}

/// Removes byte stuffing and keeps restart markers at byte boundaries, so the
/// bit reader can consume entropy data without ever mistaking `0xFF 0x00` for
/// a marker or a marker for image data. A non-restart marker ends the scan.
fn entropy_bytes(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut at = 0usize;
    while at < data.len() {
        if data[at] != 0xFF {
            out.push(data[at]);
            at += 1;
            continue;
        }
        if at + 1 >= data.len() {
            break;
        }
        let next = data[at + 1];
        if next == 0x00 {
            out.push(0xFF);
            at += 2;
        } else if (0xD0..=0xD7).contains(&next) {
            out.push(0xFF);
            out.push(next);
            at += 2;
        } else {
            break;
        }
    }
    out
}

fn decode_block(
    bits: &mut BitReader<'_>,
    components: &mut [Component],
    index: usize,
    _mcu_cols: usize,
    block_x: usize,
    block_y: usize,
    predictor: &mut i32,
    quant: &[Option<[u16; 64]>; 4],
    dc_tables: &[Option<Huffman>; 4],
    ac_tables: &[Option<Huffman>; 4],
) -> Result<(), String> {
    let (dc_selector, ac_selector, quant_selector) = {
        let component = &components[index];
        (component.dc, component.ac, component.quant)
    };
    let dc = dc_tables.get(dc_selector).and_then(Option::as_ref).ok_or("JPEG scan uses a missing DC table")?;
    let ac = ac_tables.get(ac_selector).and_then(Option::as_ref).ok_or("JPEG scan uses a missing AC table")?;
    let table = quant.get(quant_selector).and_then(Option::as_ref).ok_or("JPEG scan uses a missing quantization table")?;
    let mut coefficients = [0i32; 64];
    let category = bits.decode(dc).ok_or("truncated JPEG DC coefficient")?;
    if category > 16 {
        return Err(String::from("invalid JPEG DC category"));
    }
    *predictor = predictor.wrapping_add(bits.receive_extend(category).ok_or("truncated JPEG DC value")?);
    coefficients[0] = dequantize(*predictor, table[0]);
    let mut position = 1usize;
    while position < 64 {
        let symbol = bits.decode(ac).ok_or("truncated JPEG AC coefficient")?;
        if symbol == 0 {
            break;
        }
        let run = usize::from(symbol >> 4);
        let size = symbol & 15;
        if size == 0 {
            if run != 15 {
                return Err(String::from("invalid JPEG zero run"));
            }
            position += 16;
            continue;
        }
        position += run;
        if position >= 64 || size > 16 {
            return Err(String::from("JPEG AC coefficient runs past the block"));
        }
        let value = bits.receive_extend(size).ok_or("truncated JPEG AC value")?;
        coefficients[ZIGZAG[position]] = dequantize(value, table[position]);
        position += 1;
    }
    let samples = idct(&coefficients);
    let component = &mut components[index];
    let plane_width = component.width as usize;
    let x0 = block_x * 8;
    let y0 = block_y * 8;
    for y in 0..8 {
        let py = y0 + y;
        if py >= component.height as usize {
            break;
        }
        for x in 0..8 {
            let px = x0 + x;
            if px < plane_width {
                component.plane[py * plane_width + px] = samples[y * 8 + x];
            }
        }
    }
    Ok(())
}

/// Quantizes one coefficient and bounds it to the range the integer IDCT is
/// specified for. Real 8-bit JPEG coefficients fit this range; a hostile file
/// is clamped instead of overflowing the transform.
fn dequantize(value: i32, quant: u16) -> i32 {
    (i64::from(value) * i64::from(quant)).clamp(-32767, 32767) as i32
}

/// Integer 8x8 inverse DCT derived from the IJG `jpeg_idct_islow` kernel (the
/// same public-domain integer form used by stb_image). It replaces the naive
/// float basis loop: 12 multiplies per 1D pass instead of 64, which is the
/// difference between a 320x240 photo taking 630 ms and tens of milliseconds
/// under TCG. i64 accumulators keep hostile coefficients from overflowing the
/// debug build. The output is level-shifted and clamped to 0..255.
fn idct(coefficients: &[i32; 64]) -> [u8; 64] {
    let mut val = [0i32; 64];
    for column in 0..8 {
        let c = |row: usize| coefficients[row * 8 + column];
        if (1..8).all(|row| c(row) == 0) {
            let dc = c(0).wrapping_mul(4);
            for row in 0..8 {
                val[row * 8 + column] = dc;
            }
        } else {
            let (x0, x1, x2, x3, t0, t1, t2, t3) = idct_1d([c(0), c(1), c(2), c(3), c(4), c(5), c(6), c(7)]);
            let bias = 512i64;
            val[column] = ((x0 + bias + t3) >> 10) as i32;
            val[column + 56] = ((x0 + bias - t3) >> 10) as i32;
            val[column + 8] = ((x1 + bias + t2) >> 10) as i32;
            val[column + 48] = ((x1 + bias - t2) >> 10) as i32;
            val[column + 16] = ((x2 + bias + t1) >> 10) as i32;
            val[column + 40] = ((x2 + bias - t1) >> 10) as i32;
            val[column + 24] = ((x3 + bias + t0) >> 10) as i32;
            val[column + 32] = ((x3 + bias - t0) >> 10) as i32;
        }
    }
    let mut out = [0u8; 64];
    for row in 0..8 {
        let r = &val[row * 8..row * 8 + 8];
        let (x0, x1, x2, x3, t0, t1, t2, t3) = idct_1d([r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7]]);
        // One <<17 total scale and the 128 level shift, rounded.
        let bias = 65536i64 + (128 << 17);
        out[row * 8] = clamp8((x0 + bias + t3) >> 17);
        out[row * 8 + 7] = clamp8((x0 + bias - t3) >> 17);
        out[row * 8 + 1] = clamp8((x1 + bias + t2) >> 17);
        out[row * 8 + 6] = clamp8((x1 + bias - t2) >> 17);
        out[row * 8 + 2] = clamp8((x2 + bias + t1) >> 17);
        out[row * 8 + 5] = clamp8((x2 + bias - t1) >> 17);
        out[row * 8 + 3] = clamp8((x3 + bias + t0) >> 17);
        out[row * 8 + 4] = clamp8((x3 + bias - t0) >> 17);
    }
    out
}

fn clamp8(value: i64) -> u8 {
    value.clamp(0, 255) as u8
}

/// One 8-point pass of the integer IDCT. Constants are `round(f * 4096)` from
/// the IJG/stb_image integer kernel.
#[inline]
fn idct_1d(s: [i32; 8]) -> (i64, i64, i64, i64, i64, i64, i64, i64) {
    const F0541: i64 = 2217;
    const FN1848: i64 = -7568;
    const F0765: i64 = 3134;
    const F1176: i64 = 4816;
    const F0299: i64 = 1223;
    const F2053: i64 = 8410;
    const F3073: i64 = 12586;
    const F1501: i64 = 6149;
    const FN0900: i64 = -3686;
    const FN2563: i64 = -10498;
    const FN1962: i64 = -8035;
    const FN0390: i64 = -1598;
    let s0 = i64::from(s[0]);
    let s1 = i64::from(s[1]);
    let s2 = i64::from(s[2]);
    let s3 = i64::from(s[3]);
    let s4 = i64::from(s[4]);
    let s5 = i64::from(s[5]);
    let s6 = i64::from(s[6]);
    let s7 = i64::from(s[7]);
    let p2 = s2;
    let p3 = s6;
    let p1 = (p2 + p3) * F0541;
    let mut t2 = p1 + p3 * FN1848;
    let mut t3 = p1 + p2 * F0765;
    let p2 = s0;
    let p3 = s4;
    let t0 = (p2 + p3) << 12;
    let t1 = (p2 - p3) << 12;
    let x0 = t0 + t3;
    let x3 = t0 - t3;
    let x1 = t1 + t2;
    let x2 = t1 - t2;
    let t0 = s7;
    let t1 = s5;
    let t2 = s3;
    let t3 = s1;
    let p3 = t0 + t2;
    let p4 = t1 + t3;
    let p1 = t0 + t3;
    let p2 = t1 + t2;
    let p5 = (p3 + p4) * F1176;
    let mut t0 = t0 * F0299;
    let mut t1 = t1 * F2053;
    let mut t2 = t2 * F3073;
    let mut t3 = t3 * F1501;
    let p1 = p5 + p1 * FN0900;
    let p2 = p5 + p2 * FN2563;
    let p3 = p3 * FN1962;
    let p4 = p4 * FN0390;
    t3 += p1 + p4;
    t2 += p2 + p3;
    t1 += p2 + p4;
    t0 += p1 + p3;
    (x0, x1, x2, x3, t0, t1, t2, t3)
}

fn finish_frame(width: u32, height: u32, components: Vec<Component>, adobe_transform: Option<u8>) -> Result<DecodedJpeg, String> {
    let mut surface = Surface::try_new(width as i32, height as i32).map_err(|_| String::from("out of memory decoding JPEG"))?;
    let pixels = surface.pixels_mut();
    let color = components.len() == 3;
    let transform = adobe_transform.unwrap_or(1);
    // Precompute the nearest-sample maps once per component. The per-pixel
    // form paid two integer divisions for every component of every pixel,
    // which was a large part of a 320x240 decode under TCG.
    let maps: Vec<(Vec<usize>, Vec<usize>, usize)> = components
        .iter()
        .map(|component| {
            let width_usize = component.width as usize;
            let height_usize = component.height as usize;
            let xs: Vec<usize> = (0..width as usize).map(|x| x * width_usize / width as usize).collect();
            let ys: Vec<usize> = (0..height as usize).map(|y| y * height_usize / height as usize).collect();
            (xs, ys, width_usize)
        })
        .collect();
    for y in 0..height as usize {
        for x in 0..width as usize {
            let sample = |index: usize| -> u8 {
                let (xs, ys, stride) = &maps[index];
                components[index].plane[ys[y] * stride + xs[x]]
            };
            let pixel = if color {
                let (r, g, b) =
                    if transform == 0 { (sample(0), sample(1), sample(2)) } else { ycbcr_to_rgb(sample(0), sample(1), sample(2)) };
                (0xFFu32 << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
            } else {
                let v = u32::from(sample(0));
                (0xFFu32 << 24) | (v << 16) | (v << 8) | v
            };
            pixels[y * width as usize + x] = pixel;
        }
    }
    Ok(DecodedJpeg { surface, width, height })
}

fn ycbcr_to_rgb(y: u8, cb: u8, cr: u8) -> (u8, u8, u8) {
    // Integer JFIF conversion with 16-bit fixed point. The float form cost
    // three multiplies per pixel (about 230k on a 320x240 image) in a loop that
    // runs under TCG; these are the same BT.601 coefficients rounded.
    let y = i32::from(y);
    let cb = i32::from(cb) - 128;
    let cr = i32::from(cr) - 128;
    let r = y + ((91_881 * cr + 32_768) >> 16);
    let g = y - ((22_555 * cb + 46_803 * cr + 32_768) >> 16);
    let b = y + ((116_130 * cb + 32_768) >> 16);
    (
        r.clamp(0, 255) as u8,
        g.clamp(0, 255) as u8,
        b.clamp(0, 255) as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHOTO: &[u8] = include_bytes!("../testdata/photo.jpg");
    const PROGRESSIVE: &[u8] = include_bytes!("../testdata/progressive.jpg");
    const PROGRESSIVE_GRAY: &[u8] = include_bytes!("../testdata/progressive-gray.jpg");

    fn pixel(image: &DecodedJpeg, x: u32, y: u32) -> (u8, u8, u8) {
        let value = image.surface.get(x as i32, y as i32).expect("pixel");
        (((value >> 16) & 0xff) as u8, ((value >> 8) & 0xff) as u8, (value & 0xff) as u8)
    }

    fn near(actual: (u8, u8, u8), expected: (u8, u8, u8)) -> bool {
        actual.0.abs_diff(expected.0) <= 45 && actual.1.abs_diff(expected.1) <= 45 && actual.2.abs_diff(expected.2) <= 45
    }

    #[test]
    fn real_jpeg_decodes_to_the_source_quadrants() {
        let image = decode_jpeg(PHOTO).expect("decode");
        assert_eq!((image.width, image.height), (32, 24));
        for (x, y, expected) in [(4, 4, (240, 20, 20)), (28, 4, (20, 220, 20)), (4, 20, (20, 20, 230)), (28, 20, (245, 245, 245))] {
            let actual = pixel(&image, x, y);
            assert!(near(actual, expected), "({x},{y}) = {actual:?}, expected {expected:?}");
        }
    }

    #[test]
    fn the_embedded_wallpaper_photographs_decode_at_their_stored_size() {
        // The shell embeds these files: the test proves the assets and the
        // decoder agree on the 800 x 450 contract without booting the kernel.
        for (name, bytes) in [
            ("alpine", &include_bytes!("../../../assets/wallpapers/alpine.jpg")[..]),
            ("coast", &include_bytes!("../../../assets/wallpapers/coast.jpg")[..]),
            ("lagoon", &include_bytes!("../../../assets/wallpapers/lagoon.jpg")[..]),
            ("meadow", &include_bytes!("../../../assets/wallpapers/meadow.jpg")[..]),
            ("rainforest", &include_bytes!("../../../assets/wallpapers/rainforest.jpg")[..]),
        ] {
            let image = decode_jpeg(bytes).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!((image.width, image.height), (800, 450), "{name}");
            assert!(image.surface.pixels().iter().any(|&pixel| pixel != image.surface.pixels()[0]), "{name} is blank");
        }
    }

    #[test]
    fn progressive_jpegs_decode_their_quadrants_and_handle_block_padding() {
        let image = decode_jpeg(PROGRESSIVE).expect("decode progressive colour");
        assert_eq!((image.width, image.height), (64, 48));
        for (x, y, expected) in [(8, 8, (240, 20, 20)), (56, 8, (20, 220, 20)), (8, 40, (20, 20, 230)), (56, 40, (245, 245, 245))] {
            let actual = pixel(&image, x, y);
            assert!(near(actual, expected), "({x},{y}) = {actual:?}, expected {expected:?}");
        }

        let grey = decode_jpeg(PROGRESSIVE_GRAY).expect("decode progressive grey");
        assert_eq!((grey.width, grey.height), (61, 45));
        let dark = pixel(&grey, 30, 5);
        let light = pixel(&grey, 30, 40);
        assert!(dark.0 < 120 && dark.0 == dark.1 && dark.1 == dark.2, "dark half: {dark:?}");
        assert!(light.0 > 170 && light.0 == light.1 && light.1 == light.2, "light half: {light:?}");
    }

    /// The float basis form the integer kernel replaced. It is kept as a
    /// reference in tests: a wrong integer constant or index shows up as a
    /// large disagreement on a block that mixes DC and high-frequency terms.
    fn idct_float_reference(coefficients: &[i32; 64]) -> [u8; 64] {
        const BASIS: [[f32; 8]; 8] = [
            [0.353553, 0.353553, 0.353553, 0.353553, 0.353553, 0.353553, 0.353553, 0.353553],
            [0.490393, 0.415735, 0.277785, 0.097545, -0.097545, -0.277785, -0.415735, -0.490393],
            [0.461940, 0.191342, -0.191342, -0.461940, -0.461940, -0.191342, 0.191342, 0.461940],
            [0.415735, -0.097545, -0.490393, -0.277785, 0.277785, 0.490393, 0.097545, -0.415735],
            [0.353553, -0.353553, -0.353553, 0.353553, 0.353553, -0.353553, -0.353553, 0.353553],
            [0.277785, -0.490393, 0.097545, 0.415735, -0.415735, -0.097545, 0.490393, -0.277785],
            [0.191342, -0.461940, 0.461940, -0.191342, -0.191342, 0.461940, -0.461940, 0.191342],
            [0.097545, -0.277785, 0.415735, -0.490393, 0.490393, -0.415735, 0.277785, -0.097545],
        ];
        let mut temporary = [0f32; 64];
        for y in 0..8 {
            for x in 0..8 {
                let mut sum = 0f32;
                for u in 0..8 {
                    sum += BASIS[u][x] * coefficients[y * 8 + u] as f32;
                }
                temporary[y * 8 + x] = sum;
            }
        }
        let mut out = [0u8; 64];
        for y in 0..8 {
            for x in 0..8 {
                let mut sum = 0f32;
                for v in 0..8 {
                    sum += BASIS[v][y] * temporary[v * 8 + x];
                }
                out[y * 8 + x] = (sum + 128.0).clamp(0.0, 255.0) as u8;
            }
        }
        out
    }

    #[test]
    fn integer_idct_matches_the_float_reference_on_mixed_blocks() {
        let mut case = 1u32;
        for _ in 0..64 {
            let mut coefficients = [0i32; 64];
            for coefficient in coefficients.iter_mut() {
                case = case.wrapping_mul(1664525).wrapping_add(1013904223);
                *coefficient = ((case >> 16) as i32 % 512) - 256;
            }
            coefficients[0] = 1024;
            let integer = idct(&coefficients);
            let reference = idct_float_reference(&coefficients);
            for index in 0..64 {
                assert!(
                    integer[index].abs_diff(reference[index]) <= 3,
                    "coefficient {index}: integer={} reference={}",
                    integer[index],
                    reference[index]
                );
            }
        }
    }

    #[test]
    fn malformed_and_truncated_jpegs_are_refused() {
        assert!(decode_jpeg(b"not a jpeg").is_err());
        assert!(decode_jpeg(&PHOTO[..PHOTO.len() / 2]).is_err());
        assert!(decode_jpeg(&[0xFF, 0xD8, 0xFF, 0xC2, 0, 2, 0xFF, 0xD9]).is_err());
    }
}
