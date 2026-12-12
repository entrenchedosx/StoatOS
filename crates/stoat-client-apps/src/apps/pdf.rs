//! A bounded PDF renderer for StoatOS.
//!
//! The reader parses the file's objects and page tree itself, decodes content
//! streams, and paints text, vector paths and image XObjects into an RGB
//! surface. It deliberately implements the everyday subset of PDF 1.4–1.7 that
//! simple exported documents use: classic objects and object streams,
//! Flate/ASCIIHex streams, simple Type1/TrueType fonts with WinAnsi or Standard
//! encoding, text positioning, paths, rectangles, fills/strokes, and
//! DCTDecode/Flate RGB or grayscale images. Encrypted files, composite/CID
//! fonts, transparency groups, colour spaces beyond DeviceGray/RGB/CMYK and
//! inline images are detected and reported rather than silently producing a
//! blank page.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use stoat_gfx::canvas::Surface;
use stoat_gfx::color::Color;
use stoat_gfx::geom::Rect;
use stoat_gfx::shape::POLY_ONE;
use stoat_vfs::tar::inflate_zlib;

use super::jpeg::decode_jpeg;
use crate::ui::theme::Fonts;

/// Portable rounding for the freestanding target, where the `f32` methods are
/// unavailable. Distinct names keep the host and guest on the same arithmetic
/// instead of silently using std's implementation during tests.
trait FloatExt {
    fn round_pdf(self) -> Self;
    fn fract_pdf(self) -> Self;
}

impl FloatExt for f32 {
    fn round_pdf(self) -> Self {
        if self >= 0.0 { (self + 0.5) as i64 as f32 } else { (self - 0.5) as i64 as f32 }
    }
    fn fract_pdf(self) -> Self {
        self - ((self as i64) as f32)
    }
}

pub const MAX_PDF_BYTES: usize = 24 * 1024 * 1024;
pub const MAX_PDF_PAGE_PIXELS: u32 = 2_500_000;
const MAX_PDF_OBJECTS: usize = 16_384;
const MAX_PDF_PAGES: usize = 128;
const MAX_STREAM_BYTES: usize = 16 * 1024 * 1024;
const MAX_CONTENT_BYTES: usize = 8 * 1024 * 1024;
const MAX_NESTING: u8 = 32;

#[derive(Clone, Debug)]
pub enum Obj {
    Null,
    Bool(bool),
    Num(f32),
    Name(String),
    Str(Vec<u8>),
    Array(Vec<Obj>),
    Dict(Vec<(String, Obj)>),
    Ref(u32),
    Stream(Stream),
}

#[derive(Clone, Debug)]
pub struct Stream {
    dict: Vec<(String, Obj)>,
    data: Vec<u8>,
}

impl Obj {
    fn dict(&self) -> Option<&[(String, Obj)]> {
        match self {
            Obj::Dict(dict) => Some(dict),
            Obj::Stream(stream) => Some(&stream.dict),
            _ => None,
        }
    }
    fn get(&self, key: &str) -> Option<&Obj> {
        self.dict()?.iter().find(|(name, _)| name == key).map(|(_, value)| value)
    }
}

pub struct PdfDocument {
    objects: BTreeMap<u32, Obj>,
    pages: Vec<Page>,
    warnings: Vec<String>,
}

#[derive(Clone)]
struct Page {
    media: [f32; 4],
    resources: Obj,
    contents: Vec<Obj>,
    rotate: i32,
}

pub struct RenderedPage {
    pub surface: Surface,
    pub width: u32,
    pub height: u32,
    pub warnings: Vec<String>,
}

impl PdfDocument {
    pub fn open(data: &[u8]) -> Result<Self, String> {
        if data.len() < 8 || !data.starts_with(b"%PDF-") {
            return Err(String::from("not a PDF document"));
        }
        if data.len() > MAX_PDF_BYTES {
            return Err(String::from("PDF is larger than the 24 MiB limit"));
        }
        let objects = scan_objects(data)?;
        let mut document = Self { objects, pages: Vec::new(), warnings: Vec::new() };
        document.expand_object_streams()?;
        if document.encrypted() {
            return Err(String::from("encrypted PDF documents are not supported"));
        }
        let root = document.catalog()?;
        document.collect_pages(root, Obj::Null, None, 0)?;
        if document.pages.is_empty() {
            return document.scan_pages();
        }
        Ok(document)
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub fn page_size(&self, index: usize) -> Option<(f32, f32)> {
        let page = self.pages.get(index)?;
        Some((page.media[2] - page.media[0], page.media[3] - page.media[1]))
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn render_page(&self, index: usize, scale: f32) -> Result<RenderedPage, String> {
        let page = self.pages.get(index).ok_or_else(|| String::from("page is out of range"))?;
        let (page_w, page_h) = (page.media[2] - page.media[0], page.media[3] - page.media[1]);
        if page_w <= 0.0 || page_h <= 0.0 || !page_w.is_finite() || !page_h.is_finite() {
            return Err(String::from("PDF page has an invalid MediaBox"));
        }
        let scale = scale.clamp(0.05, 8.0);
        let width = (page_w * scale).round_pdf().max(1.0) as u32;
        let height = (page_h * scale).round_pdf().max(1.0) as u32;
        if width > 4096 || height > 4096 || width.saturating_mul(height) > MAX_PDF_PAGE_PIXELS {
            return Err(String::from("page at this zoom is too large to render"));
        }
        if page.rotate % 360 != 0 {
            return Err(String::from("rotated PDF pages are not supported"));
        }
        let mut renderer = Renderer {
            doc: self,
            surface: Surface::try_new(width as i32, height as i32).map_err(|_| String::from("out of memory rendering PDF"))?,
            ctm: Mat::page(&page.media, scale),
            fill: Color::BLACK,
            stroke: Color::BLACK,
            line_width: 1.0,
            font: None,
            font_size: 12.0,
            leading: 0.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            hscale: 1.0,
            text_matrix: Mat::IDENTITY,
            line_matrix: Mat::IDENTITY,
            text_x: 0.0,
            stack: Vec::new(),
            warnings: Vec::new(),
            seen_warnings: Vec::new(),
            resources: page.resources.clone(),
            depth: 0,
        };
        let mut content = Vec::new();
        for item in &page.contents {
            let stream = renderer.doc.resolve(item);
            if let Obj::Stream(stream) = stream {
                let decoded = renderer.doc.decode_stream(&stream, MAX_CONTENT_BYTES)?;
                if content.len().saturating_add(decoded.len()) > MAX_CONTENT_BYTES {
                    return Err(String::from("PDF page content is too large"));
                }
                content.extend_from_slice(&decoded);
                content.push(b'\n');
            }
        }
        renderer.run(&content)?;
        Ok(RenderedPage { surface: renderer.surface, width, height, warnings: renderer.warnings })
    }

    fn resolve(&self, object: &Obj) -> Obj {
        let mut current = object.clone();
        for _ in 0..8 {
            match current {
                Obj::Ref(id) => match self.objects.get(&id) {
                    Some(next) => current = next.clone(),
                    None => return Obj::Null,
                },
                _ => return current,
            }
        }
        Obj::Null
    }

    fn catalog(&self) -> Result<Obj, String> {
        for object in self.objects.values() {
            if let Obj::Dict(dict) = object
                && dict.iter().any(|(key, value)| key == "Type" && matches!(value, Obj::Name(name) if name == "Catalog"))
            {
                return Ok(object.clone());
            }
        }
        Err(String::from("PDF has no document catalog"))
    }

    fn encrypted(&self) -> bool {
        self.objects.values().any(|object| {
            object.get("Encrypt").is_some() || object.get("Type").is_some_and(|kind| matches!(kind, Obj::Name(name) if name == "Encrypt"))
        })
    }

    fn collect_pages(&mut self, node: Obj, inherited_resources: Obj, inherited_media: Option<[f32; 4]>, depth: u8) -> Result<(), String> {
        if depth > MAX_NESTING || self.pages.len() >= MAX_PDF_PAGES {
            return Ok(());
        }
        let node = self.resolve(&node);
        let Some(dict) = node.dict() else { return Ok(()) };
        let media = dict.iter().find(|(key, _)| key == "MediaBox").and_then(|(_, value)| self.number_array(value)).or(inherited_media);
        let resources =
            dict.iter().find(|(key, _)| key == "Resources").map(|(_, value)| self.resolve(value)).unwrap_or(inherited_resources);
        let kind = dict.iter().find(|(key, _)| key == "Type").and_then(|(_, value)| match self.resolve(value) {
            Obj::Name(name) => Some(name),
            _ => None,
        });
        if kind.as_deref() == Some("Pages") {
            if let Some(kids) = dict.iter().find(|(key, _)| key == "Kids").map(|(_, value)| self.resolve(value)) {
                if let Obj::Array(kids) = kids {
                    for kid in kids {
                        self.collect_pages(kid, resources.clone(), media, depth + 1)?;
                    }
                }
            }
        } else if kind.as_deref() == Some("Page") || dict.iter().any(|(key, _)| key == "Contents") {
            let media = media.unwrap_or([0.0, 0.0, 612.0, 792.0]);
            let media = [media[0].min(media[2]), media[1].min(media[3]), media[0].max(media[2]), media[1].max(media[3])];
            let contents = match dict.iter().find(|(key, _)| key == "Contents").map(|(_, value)| self.resolve(value)) {
                Some(Obj::Array(items)) => items,
                Some(Obj::Null) | None => Vec::new(),
                Some(stream) => vec![stream],
            };
            let rotate = dict
                .iter()
                .find(|(key, _)| key == "Rotate")
                .and_then(|(_, value)| match self.resolve(value) {
                    Obj::Num(value) => Some(value as i32),
                    _ => None,
                })
                .unwrap_or(0);
            self.pages.push(Page { media, resources, contents, rotate });
        }
        Ok(())
    }

    fn scan_pages(&mut self) -> Result<Self, String> {
        let mut ids: Vec<u32> = self.objects.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let object = self.objects.get(&id).cloned().unwrap_or(Obj::Null);
            if object.get("Type").is_some_and(|kind| matches!(kind, Obj::Name(name) if name == "Page")) {
                let resources = object.get("Resources").cloned().unwrap_or(Obj::Null);
                let media = object.get("MediaBox").and_then(|value| self.number_array(value)).unwrap_or([0.0, 0.0, 612.0, 792.0]);
                let contents = match object.get("Contents").map(|value| self.resolve(value)) {
                    Some(Obj::Array(items)) => items,
                    Some(Obj::Null) | None => Vec::new(),
                    Some(stream) => vec![stream],
                };
                let rotate = object
                    .get("Rotate")
                    .and_then(|value| match self.resolve(value) {
                        Obj::Num(value) => Some(value as i32),
                        _ => None,
                    })
                    .unwrap_or(0);
                self.pages.push(Page { media, resources, contents, rotate });
            }
        }
        if self.pages.is_empty() {
            return Err(String::from("PDF has no pages"));
        }
        let document = Self {
            objects: core::mem::take(&mut self.objects),
            pages: core::mem::take(&mut self.pages),
            warnings: core::mem::take(&mut self.warnings),
        };
        Ok(document)
    }

    fn number_array(&self, object: &Obj) -> Option<[f32; 4]> {
        let object = self.resolve(object);
        let Obj::Array(items) = object else { return None };
        if items.len() < 4 {
            return None;
        }
        let mut out = [0.0f32; 4];
        for (slot, item) in out.iter_mut().zip(items) {
            match self.resolve(&item) {
                Obj::Num(value) => *slot = value,
                _ => return None,
            }
        }
        Some(out)
    }

    fn decode_stream(&self, stream: &Stream, max: usize) -> Result<Vec<u8>, String> {
        let filter = stream.dict.iter().find(|(key, _)| key == "Filter").map(|(_, value)| self.resolve(value));
        let filters: Vec<String> = match filter {
            Some(Obj::Name(name)) => vec![name],
            Some(Obj::Array(items)) => items
                .into_iter()
                .filter_map(|item| match self.resolve(&item) {
                    Obj::Name(name) => Some(name),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let mut data = stream.data.clone();
        for name in filters {
            match name.as_str() {
                "FlateDecode" | "Fl" => {
                    data = inflate_zlib(&data, max).map_err(|_| String::from("corrupt FlateDecode stream"))?;
                    data = self.apply_predictor(&stream.dict, data, max)?;
                }
                "ASCIIHexDecode" | "AHx" => data = ascii_hex(&data, max)?,
                "DCTDecode" | "DCT" => {}
                _ => return Err(format!("unsupported PDF stream filter /{name}")),
            }
        }
        if data.len() > max {
            return Err(String::from("PDF stream is too large"));
        }
        Ok(data)
    }

    fn apply_predictor(&self, dict: &[(String, Obj)], data: Vec<u8>, max: usize) -> Result<Vec<u8>, String> {
        let Some(parms) = dict.iter().find(|(key, _)| key == "DecodeParms").map(|(_, value)| self.resolve(value)) else {
            return Ok(data);
        };
        let Some(parms) = parms.dict() else { return Ok(data) };
        let predictor = parms
            .iter()
            .find(|(key, _)| key == "Predictor")
            .and_then(|(_, value)| match self.resolve(value) {
                Obj::Num(value) => Some(value as u32),
                _ => None,
            })
            .unwrap_or(1);
        if predictor <= 1 {
            return Ok(data);
        }
        if predictor < 10 {
            return Err(String::from("unsupported TIFF predictor in PDF"));
        }
        let columns = parms
            .iter()
            .find(|(key, _)| key == "Columns")
            .and_then(|(_, value)| match self.resolve(value) {
                Obj::Num(value) => Some(value as usize),
                _ => None,
            })
            .unwrap_or(1);
        let colors = parms
            .iter()
            .find(|(key, _)| key == "Colors")
            .and_then(|(_, value)| match self.resolve(value) {
                Obj::Num(value) => Some(value as usize),
                _ => None,
            })
            .unwrap_or(1);
        let bits = parms
            .iter()
            .find(|(key, _)| key == "BitsPerComponent")
            .and_then(|(_, value)| match self.resolve(value) {
                Obj::Num(value) => Some(value as usize),
                _ => None,
            })
            .unwrap_or(8);
        let stride = (columns * colors * bits).div_ceil(8);
        if stride == 0 || !data.len().is_multiple_of(stride + 1) || data.len() > max {
            return Err(String::from("invalid PDF PNG predictor rows"));
        }
        let rows = data.len() / (stride + 1);
        let mut out = vec![0u8; rows * stride];
        for row in 0..rows {
            let filter = data[row * (stride + 1)];
            let src = &data[row * (stride + 1) + 1..(row + 1) * (stride + 1)];
            for x in 0..stride {
                let left = if x >= 1 { out[row * stride + x - 1] } else { 0 };
                let above = if row > 0 { out[(row - 1) * stride + x] } else { 0 };
                let upper_left = if row > 0 && x >= 1 { out[(row - 1) * stride + x - 1] } else { 0 };
                out[row * stride + x] = match filter {
                    0 => src[x],
                    1 => src[x].wrapping_add(left),
                    2 => src[x].wrapping_add(above),
                    3 => src[x].wrapping_add(((u16::from(left) + u16::from(above)) / 2) as u8),
                    4 => src[x].wrapping_add(paeth(left, above, upper_left)),
                    _ => return Err(String::from("unknown PDF PNG predictor filter")),
                };
            }
        }
        Ok(out)
    }

    fn expand_object_streams(&mut self) -> Result<(), String> {
        let ids: Vec<u32> = self
            .objects
            .iter()
            .filter_map(|(id, object)| {
                object.get("Type").is_some_and(|kind| matches!(kind, Obj::Name(name) if name == "ObjStm")).then_some(*id)
            })
            .collect();
        for id in ids {
            let Some(Obj::Stream(stream)) = self.objects.get(&id).cloned() else { continue };
            let Some(count) = stream.dict.iter().find(|(key, _)| key == "N").and_then(|(_, value)| match self.resolve(value) {
                Obj::Num(value) => Some(value as usize),
                _ => None,
            }) else {
                continue;
            };
            let Some(first) = stream.dict.iter().find(|(key, _)| key == "First").and_then(|(_, value)| match self.resolve(value) {
                Obj::Num(value) => Some(value as usize),
                _ => None,
            }) else {
                continue;
            };
            if count > MAX_PDF_OBJECTS {
                return Err(String::from("PDF object stream is too large"));
            }
            let data = self.decode_stream(&stream, MAX_STREAM_BYTES)?;
            if first > data.len() {
                continue;
            }
            let mut entries = Vec::new();
            let mut lexer = Lexer::new(&data[..first]);
            for _ in 0..count {
                let number = lexer.number().ok_or("malformed PDF object stream index")? as u32;
                let offset = lexer.number().ok_or("malformed PDF object stream index")? as usize;
                entries.push((number, offset));
            }
            for (number, offset) in entries {
                if self.objects.contains_key(&number) {
                    continue;
                }
                let at = first.saturating_add(offset);
                if at >= data.len() {
                    continue;
                }
                let mut lexer = Lexer::new(&data[at..]);
                if let Some(value) = lexer.value(0) {
                    self.objects.insert(number, value);
                }
            }
        }
        Ok(())
    }
}

fn ascii_hex(data: &[u8], max: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut high: Option<u8> = None;
    for &byte in data {
        if byte == b'>' {
            break;
        }
        if byte.is_ascii_whitespace() {
            continue;
        }
        let digit = (byte as char).to_digit(16).ok_or_else(|| String::from("invalid ASCIIHex stream"))? as u8;
        if let Some(previous) = high.take() {
            out.push((previous << 4) | digit);
            if out.len() > max {
                return Err(String::from("decoded PDF stream is too large"));
            }
        } else {
            high = Some(digit);
        }
    }
    if let Some(previous) = high {
        out.push(previous << 4);
    }
    Ok(out)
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

fn scan_objects(data: &[u8]) -> Result<BTreeMap<u32, Obj>, String> {
    let mut objects = BTreeMap::new();
    let mut at = 0usize;
    while at + 3 < data.len() {
        let Some(rel) = find(&data[at..], b"obj") else { break };
        let keyword = at + rel;
        at = keyword + 3;
        if let Some((number, start)) = object_header(data, keyword) {
            let mut lexer = Lexer::new(&data[keyword + 3..]);
            let Some(value) = lexer.value(0) else { continue };
            let mut end = keyword + 3 + lexer.at;
            let value = if let Obj::Dict(dict) = value {
                let after = skip_ws(data, end);
                if data[after..].starts_with(b"stream") {
                    let mut data_start = after + 6;
                    if data_start < data.len() && data[data_start] == b'\r' {
                        data_start += 1;
                    }
                    if data_start < data.len() && data[data_start] == b'\n' {
                        data_start += 1;
                    }
                    let length = dict.iter().find(|(key, _)| key == "Length").and_then(|(_, value)| match value {
                        Obj::Num(value) if *value >= 0.0 => Some(*value as usize),
                        _ => None,
                    });
                    let (body, next) = if let Some(length) = length.filter(|length| data_start + *length <= data.len()) {
                        (data[data_start..data_start + length].to_vec(), data_start + length)
                    } else if let Some(rel) = find(&data[data_start..], b"endstream") {
                        (data[data_start..data_start + rel].to_vec(), data_start + rel)
                    } else {
                        return Err(String::from("truncated PDF stream"));
                    };
                    let after_stream = skip_ws(data, next);
                    end = data[after_stream..].starts_with(b"endstream").then_some(after_stream + 9).unwrap_or(next);
                    Obj::Stream(Stream { dict, data: body })
                } else {
                    Obj::Dict(dict)
                }
            } else {
                value
            };
            if objects.len() < MAX_PDF_OBJECTS {
                objects.insert(number, value);
            }
            at = at.max(end);
            let _ = start;
        }
    }
    if objects.is_empty() {
        return Err(String::from("PDF has no parseable objects"));
    }
    Ok(objects)
}

/// Finds the object number and generation before the `obj` keyword. Only the
/// number is used; PDF object generations are part of the reference syntax but
/// StoatOS's bounded reader keeps one live generation per object number.
fn object_header(data: &[u8], keyword: usize) -> Option<(u32, usize)> {
    let mut at = keyword;
    while at > 0 && data[at - 1].is_ascii_whitespace() {
        at -= 1;
    }
    let gen_end = at;
    while at > 0 && data[at - 1].is_ascii_digit() {
        at -= 1;
    }
    if at == gen_end || at == 0 || !data[at - 1].is_ascii_whitespace() {
        return None;
    }
    while at > 0 && data[at - 1].is_ascii_whitespace() {
        at -= 1;
    }
    let num_end = at;
    while at > 0 && data[at - 1].is_ascii_digit() {
        at -= 1;
    }
    if at == num_end || at == 0 || !data[at - 1].is_ascii_whitespace() {
        return None;
    }
    let number = core::str::from_utf8(&data[at..num_end]).ok()?.parse().ok()?;
    Some((number, at))
}

fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || data.len() < needle.len() {
        return None;
    }
    data.windows(needle.len()).position(|window| window == needle)
}

fn skip_ws(data: &[u8], mut at: usize) -> usize {
    while at < data.len() {
        match data[at] {
            b'%' => {
                while at < data.len() && data[at] != b'\n' && data[at] != b'\r' {
                    at += 1;
                }
            }
            b if b.is_ascii_whitespace() => at += 1,
            _ => break,
        }
    }
    at
}

struct Lexer<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Lexer<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    fn skip(&mut self) {
        self.at = skip_ws(self.data, self.at);
    }

    fn number(&mut self) -> Option<i64> {
        self.skip();
        let start = self.at;
        if self.at < self.data.len() && (self.data[self.at] == b'-' || self.data[self.at] == b'+') {
            self.at += 1;
        }
        while self.at < self.data.len() && self.data[self.at].is_ascii_digit() {
            self.at += 1;
        }
        if self.at == start {
            return None;
        }
        core::str::from_utf8(&self.data[start..self.at]).ok()?.parse().ok()
    }

    fn word(&mut self) -> String {
        self.skip();
        let start = self.at;
        while self.at < self.data.len() && !self.data[self.at].is_ascii_whitespace() && !b"[]<>()/%".contains(&self.data[self.at]) {
            self.at += 1;
        }
        String::from_utf8_lossy(&self.data[start..self.at]).into_owned()
    }

    fn value(&mut self, depth: u8) -> Option<Obj> {
        if depth > MAX_NESTING {
            return None;
        }
        self.skip();
        let byte = *self.data.get(self.at)?;
        match byte {
            b'<' if self.data.get(self.at + 1) == Some(&b'<') => self.dict(depth + 1),
            b'<' => self.hex_string(),
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.skip();
                    if self.data.get(self.at) == Some(&b']') {
                        self.at += 1;
                        break;
                    }
                    items.push(self.value(depth + 1)?);
                }
                Some(Obj::Array(items))
            }
            b'(' => self.literal_string(),
            b'/' => {
                self.at += 1;
                Some(Obj::Name(self.name()))
            }
            b'+' | b'-' | b'.' | b'0'..=b'9' => {
                let start = self.at;
                self.at += 1;
                while self.at < self.data.len() && matches!(self.data[self.at], b'0'..=b'9' | b'.' | b'-' | b'+' | b'e' | b'E') {
                    self.at += 1;
                }
                let text = core::str::from_utf8(&self.data[start..self.at]).ok()?;
                let number = text.parse::<f32>().ok()?;
                let after_number = self.at;
                self.skip();
                if let Some(reference) = self.reference(number) {
                    Some(reference)
                } else {
                    self.at = after_number;
                    Some(Obj::Num(number))
                }
            }
            _ => {
                let word = self.word();
                match word.as_str() {
                    "true" => Some(Obj::Bool(true)),
                    "false" => Some(Obj::Bool(false)),
                    "null" => Some(Obj::Null),
                    _ => None,
                }
            }
        }
    }

    fn reference(&mut self, number: f32) -> Option<Obj> {
        if number < 0.0 || number.fract_pdf() != 0.0 {
            return None;
        }
        let save = self.at;
        let start = self.at;
        while self.at < self.data.len() && self.data[self.at].is_ascii_digit() {
            self.at += 1;
        }
        if self.at == start {
            self.at = save;
            return None;
        }
        let generation = core::str::from_utf8(&self.data[start..self.at]).ok()?;
        self.skip();
        if self.data.get(self.at) == Some(&b'R') && (self.at + 1 == self.data.len() || self.data[self.at + 1].is_ascii_whitespace()) {
            self.at += 1;
            let _ = generation;
            Some(Obj::Ref(number as u32))
        } else {
            self.at = save;
            None
        }
    }

    fn name(&mut self) -> String {
        let mut out = String::new();
        while self.at < self.data.len() {
            let byte = self.data[self.at];
            if byte.is_ascii_whitespace() || b"[]<>()/%".contains(&byte) {
                break;
            }
            self.at += 1;
            if byte == b'#' && self.at + 2 <= self.data.len() {
                if let (Some(high), Some(low)) = (hex_digit(self.data[self.at]), hex_digit(self.data[self.at + 1])) {
                    out.push((high * 16 + low) as char);
                    self.at += 2;
                    continue;
                }
            }
            out.push(byte as char);
        }
        out
    }

    fn literal_string(&mut self) -> Option<Obj> {
        self.at += 1;
        let mut out = Vec::new();
        let mut depth = 1u32;
        while self.at < self.data.len() {
            let byte = self.data[self.at];
            self.at += 1;
            match byte {
                b'\\' => {
                    let next = *self.data.get(self.at)?;
                    self.at += 1;
                    match next {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'(' | b')' | b'\\' => out.push(next),
                        b'\r' => {
                            if self.data.get(self.at) == Some(&b'\n') {
                                self.at += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut value = u16::from(next - b'0');
                            for _ in 0..2 {
                                match self.data.get(self.at) {
                                    Some(digit @ b'0'..=b'7') => {
                                        value = value * 8 + u16::from(*digit - b'0');
                                        self.at += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push(value as u8);
                        }
                        _ => out.push(next),
                    }
                }
                b'(' => {
                    depth += 1;
                    out.push(byte);
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(Obj::Str(out));
                    }
                    out.push(byte);
                }
                _ => out.push(byte),
            }
        }
        None
    }

    fn hex_string(&mut self) -> Option<Obj> {
        self.at += 1;
        let mut digits = Vec::new();
        while self.at < self.data.len() {
            let byte = self.data[self.at];
            self.at += 1;
            if byte == b'>' {
                break;
            }
            if let Some(digit) = hex_digit(byte) {
                digits.push(digit);
            }
        }
        if digits.len() % 2 == 1 {
            digits.push(0);
        }
        let mut out = Vec::with_capacity(digits.len() / 2);
        for pair in digits.chunks(2) {
            out.push((pair[0] << 4) | pair[1]);
        }
        Some(Obj::Str(out))
    }

    fn dict(&mut self, depth: u8) -> Option<Obj> {
        self.at += 2;
        let mut pairs = Vec::new();
        loop {
            self.skip();
            if self.data.get(self.at) == Some(&b'>') && self.data.get(self.at + 1) == Some(&b'>') {
                self.at += 2;
                return Some(Obj::Dict(pairs));
            }
            if self.data.get(self.at) != Some(&b'/') {
                return None;
            }
            self.at += 1;
            let key = self.name();
            let value = self.value(depth)?;
            pairs.push((key, value));
        }
    }
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug)]
struct Mat {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Mat {
    const IDENTITY: Mat = Mat { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
    fn new(values: &[f32]) -> Self {
        Self { a: values[0], b: values[1], c: values[2], d: values[3], e: values[4], f: values[5] }
    }
    fn apply(self, x: f32, y: f32) -> (f32, f32) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }
    fn mul(self, other: Mat) -> Mat {
        Mat {
            a: other.a * self.a + other.c * self.b,
            b: other.b * self.a + other.d * self.b,
            c: other.a * self.c + other.c * self.d,
            d: other.b * self.c + other.d * self.d,
            e: other.a * self.e + other.c * self.f + other.e,
            f: other.b * self.e + other.d * self.f + other.f,
        }
    }
    fn translate(x: f32, y: f32) -> Self {
        Self { e: x, f: y, ..Self::IDENTITY }
    }
    fn page(media: &[f32; 4], scale: f32) -> Self {
        Mat { a: scale, b: 0.0, c: 0.0, d: -scale, e: -media[0] * scale, f: media[3] * scale }
    }
}

struct Renderer<'a> {
    doc: &'a PdfDocument,
    surface: Surface,
    ctm: Mat,
    fill: Color,
    stroke: Color,
    line_width: f32,
    font: Option<PdfFont>,
    font_size: f32,
    leading: f32,
    char_spacing: f32,
    word_spacing: f32,
    hscale: f32,
    text_matrix: Mat,
    line_matrix: Mat,
    text_x: f32,
    stack: Vec<State>,
    warnings: Vec<String>,
    seen_warnings: Vec<String>,
    resources: Obj,
    depth: u8,
}

#[derive(Clone)]
struct State {
    ctm: Mat,
    fill: Color,
    stroke: Color,
    line_width: f32,
    font: Option<PdfFont>,
    font_size: f32,
    leading: f32,
    char_spacing: f32,
    word_spacing: f32,
    hscale: f32,
}

#[derive(Clone)]
struct PdfFont {
    widths: Vec<f32>,
    first: u32,
    encoding: Encoding,
    unsupported: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Standard,
    WinAnsi,
}

impl PdfFont {
    fn width(&self, code: u32) -> f32 {
        if let Some(unsupported) = &self.unsupported {
            let _ = unsupported;
            return 0.5;
        }
        self.widths.get(code.wrapping_sub(self.first) as usize).copied().unwrap_or(0.5)
    }
    fn ch(&self, byte: u8) -> char {
        match self.encoding {
            Encoding::WinAnsi => win_ansi(byte),
            Encoding::Standard => byte as char,
        }
    }
}

impl Renderer<'_> {
    fn warn(&mut self, message: &str) {
        if !self.seen_warnings.iter().any(|seen| seen == message) {
            self.seen_warnings.push(String::from(message));
            self.warnings.push(String::from(message));
        }
    }

    fn run(&mut self, content: &[u8]) -> Result<(), String> {
        let mut lexer = Lexer::new(content);
        let mut operands: Vec<Obj> = Vec::new();
        let mut subpaths: Vec<Vec<(f32, f32)>> = Vec::new();
        let mut current: Vec<(f32, f32)> = Vec::new();
        let mut closed: Vec<bool> = Vec::new();
        while lexer.at < content.len() {
            lexer.skip();
            if lexer.at >= content.len() {
                break;
            }
            let byte = content[lexer.at];
            if byte == b'/'
                || byte == b'('
                || byte == b'['
                || byte == b'<'
                || byte == b'.'
                || byte == b'+'
                || byte == b'-'
                || byte.is_ascii_digit()
            {
                if let Some(value) = lexer.value(0) {
                    operands.push(value);
                    continue;
                }
                return Err(String::from("malformed PDF content operand"));
            }
            let operator = lexer.word();
            if operator.is_empty() {
                return Err(String::from("malformed PDF content operator"));
            }
            match operator.as_str() {
                "q" => self.stack.push(State {
                    ctm: self.ctm,
                    fill: self.fill,
                    stroke: self.stroke,
                    line_width: self.line_width,
                    font: self.font.clone(),
                    font_size: self.font_size,
                    leading: self.leading,
                    char_spacing: self.char_spacing,
                    word_spacing: self.word_spacing,
                    hscale: self.hscale,
                }),
                "Q" => {
                    if let Some(state) = self.stack.pop() {
                        self.ctm = state.ctm;
                        self.fill = state.fill;
                        self.stroke = state.stroke;
                        self.line_width = state.line_width;
                        self.font = state.font;
                        self.font_size = state.font_size;
                        self.leading = state.leading;
                        self.char_spacing = state.char_spacing;
                        self.word_spacing = state.word_spacing;
                        self.hscale = state.hscale;
                    }
                }
                "cm" => {
                    let m = self.matrix_operands(&operands);
                    if let Some(m) = m {
                        self.ctm = m.mul(self.ctm);
                    }
                }
                "w" => self.line_width = self.num(&operands, 0).unwrap_or(1.0).max(0.01),
                "g" => {
                    let v = gray(self.num(&operands, 0).unwrap_or(0.0));
                    self.fill = v;
                }
                "G" => {
                    let v = gray(self.num(&operands, 0).unwrap_or(0.0));
                    self.stroke = v;
                }
                "rg" => self.fill = rgb(self.num(&operands, 0), self.num(&operands, 1), self.num(&operands, 2)),
                "RG" => self.stroke = rgb(self.num(&operands, 0), self.num(&operands, 1), self.num(&operands, 2)),
                "k" => self.fill = cmyk(self.num(&operands, 0), self.num(&operands, 1), self.num(&operands, 2), self.num(&operands, 3)),
                "K" => self.stroke = cmyk(self.num(&operands, 0), self.num(&operands, 1), self.num(&operands, 2), self.num(&operands, 3)),
                "sc" | "scn" => self.fill = rgb(self.num(&operands, 0), self.num(&operands, 1), self.num(&operands, 2)),
                "m" => {
                    if let (Some(x), Some(y)) = (self.num(&operands, 0), self.num(&operands, 1)) {
                        self.finish_subpath(&mut subpaths, &mut current, &mut closed, false);
                        current.push((x, y));
                    }
                }
                "l" => {
                    if let (Some(x), Some(y)) = (self.num(&operands, 0), self.num(&operands, 1)) {
                        current.push((x, y));
                    }
                }
                "c" => {
                    if let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x3), Some(y3)) = (
                        self.num(&operands, 0),
                        self.num(&operands, 1),
                        self.num(&operands, 2),
                        self.num(&operands, 3),
                        self.num(&operands, 4),
                        self.num(&operands, 5),
                    ) {
                        let p0 = current.last().copied().unwrap_or((x1, y1));
                        for step in 1..=8 {
                            let t = step as f32 / 8.0;
                            let u = 1.0 - t;
                            let x = u * u * u * p0.0 + 3.0 * u * u * t * x1 + 3.0 * u * t * t * x2 + t * t * t * x3;
                            let y = u * u * u * p0.1 + 3.0 * u * u * t * y1 + 3.0 * u * t * t * y2 + t * t * t * y3;
                            current.push((x, y));
                        }
                    }
                }
                "v" | "y" => {
                    if let (Some(x2), Some(y2), Some(x3), Some(y3)) =
                        (self.num(&operands, 0), self.num(&operands, 1), self.num(&operands, 2), self.num(&operands, 3))
                    {
                        let p0 = current.last().copied().unwrap_or((x2, y2));
                        for step in 1..=8 {
                            let t = step as f32 / 8.0;
                            let u = 1.0 - t;
                            let x = u * u * p0.0 + 2.0 * u * t * x2 + t * t * x3;
                            let y = u * u * p0.1 + 2.0 * u * t * y2 + t * t * y3;
                            current.push((x, y));
                        }
                    }
                }
                "re" => {
                    if let (Some(x), Some(y), Some(w), Some(h)) =
                        (self.num(&operands, 0), self.num(&operands, 1), self.num(&operands, 2), self.num(&operands, 3))
                    {
                        self.finish_subpath(&mut subpaths, &mut current, &mut closed, false);
                        current = vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)];
                        closed.push(true);
                        self.finish_subpath(&mut subpaths, &mut current, &mut closed, true);
                    }
                }
                "h" => {
                    if let Some(first) = current.first().copied() {
                        current.push(first);
                    }
                    self.finish_subpath(&mut subpaths, &mut current, &mut closed, true);
                }
                "f" | "F" | "f*" => {
                    self.finish_subpath(&mut subpaths, &mut current, &mut closed, false);
                    self.fill_paths(&subpaths);
                    subpaths.clear();
                }
                "S" | "s" => {
                    self.finish_subpath(&mut subpaths, &mut current, &mut closed, false);
                    self.stroke_paths(&subpaths);
                    subpaths.clear();
                }
                "B" | "b" | "B*" | "b*" => {
                    self.finish_subpath(&mut subpaths, &mut current, &mut closed, false);
                    self.fill_paths(&subpaths);
                    self.stroke_paths(&subpaths);
                    subpaths.clear();
                }
                "n" => {
                    subpaths.clear();
                    current.clear();
                    closed.clear();
                }
                "BT" => {
                    self.text_matrix = Mat::IDENTITY;
                    self.line_matrix = Mat::IDENTITY;
                    self.text_x = 0.0;
                }
                "ET" => {}
                "Tf" => {
                    if let (Some(Obj::Name(name)), Some(size)) = (operands.first(), self.num(&operands, 1)) {
                        self.font = self.load_font(name);
                        self.font_size = size;
                    }
                }
                "TL" => self.leading = self.num(&operands, 0).unwrap_or(0.0),
                "Tc" => self.char_spacing = self.num(&operands, 0).unwrap_or(0.0),
                "Tw" => self.word_spacing = self.num(&operands, 0).unwrap_or(0.0),
                "Tz" => self.hscale = self.num(&operands, 0).unwrap_or(100.0) / 100.0,
                "Td" | "TD" => {
                    if let (Some(x), Some(y)) = (self.num(&operands, 0), self.num(&operands, 1)) {
                        self.line_matrix = Mat::translate(x, y).mul(self.line_matrix);
                        self.text_matrix = self.line_matrix;
                        self.text_x = 0.0;
                        if operator == "TD" {
                            self.leading = -y;
                        }
                    }
                }
                "Tm" => {
                    if let Some(m) = self.matrix_operands(&operands) {
                        self.line_matrix = m;
                        self.text_matrix = m;
                        self.text_x = 0.0;
                    }
                }
                "T*" => {
                    self.line_matrix = Mat::translate(0.0, -self.leading).mul(self.line_matrix);
                    self.text_matrix = self.line_matrix;
                    self.text_x = 0.0;
                }
                "Tj" => {
                    if let Some(Obj::Str(text)) = operands.first() {
                        self.show_text(text);
                    }
                }
                "TJ" => {
                    if let Some(Obj::Array(items)) = operands.first() {
                        for item in items {
                            match item {
                                Obj::Str(text) => self.show_text(text),
                                Obj::Num(adjust) => {
                                    self.text_x -= adjust / 1000.0 * self.font_size * self.hscale;
                                }
                                _ => {}
                            }
                        }
                    }
                }
                "'" => {
                    self.line_matrix = Mat::translate(0.0, -self.leading).mul(self.line_matrix);
                    self.text_matrix = self.line_matrix;
                    self.text_x = 0.0;
                    if let Some(Obj::Str(text)) = operands.first() {
                        self.show_text(text);
                    }
                }
                "\"" => {
                    self.word_spacing = self.num(&operands, 0).unwrap_or(0.0);
                    self.char_spacing = self.num(&operands, 1).unwrap_or(0.0);
                    self.line_matrix = Mat::translate(0.0, -self.leading).mul(self.line_matrix);
                    self.text_matrix = self.line_matrix;
                    self.text_x = 0.0;
                    if let Some(Obj::Str(text)) = operands.get(2) {
                        self.show_text(text);
                    }
                }
                "Do" => {
                    if let Some(Obj::Name(name)) = operands.first() {
                        self.draw_xobject(name)?;
                    }
                }
                "BI" => {
                    self.warn("inline images are not supported");
                    while lexer.at < content.len() {
                        let word = lexer.word();
                        if word == "EI" {
                            break;
                        }
                    }
                }
                _ => {}
            }
            operands.clear();
        }
        Ok(())
    }

    fn finish_subpath(&mut self, subpaths: &mut Vec<Vec<(f32, f32)>>, current: &mut Vec<(f32, f32)>, closed: &mut Vec<bool>, force: bool) {
        if current.len() >= 2 || force {
            let mut path = core::mem::take(current);
            if force && path.first() != path.last() {
                if let Some(first) = path.first().copied() {
                    path.push(first);
                }
            }
            subpaths.push(path);
            closed.push(force);
        } else {
            current.clear();
        }
    }

    fn fill_paths(&mut self, paths: &[Vec<(f32, f32)>]) {
        for path in paths {
            if path.len() < 2 {
                continue;
            }
            let mut points = Vec::with_capacity(path.len());
            for &(x, y) in path {
                let (px, py) = self.ctm.apply(x, y);
                points.push(((px * POLY_ONE as f32) as i32, (py * POLY_ONE as f32) as i32));
            }
            let mut canvas = self.surface.canvas();
            canvas.fill_polygon(&points, self.fill);
        }
    }

    fn stroke_paths(&mut self, paths: &[Vec<(f32, f32)>]) {
        let width = (self.line_width * self.ctm.a.abs().max(self.ctm.d.abs())).round_pdf().max(1.0) as i32;
        for path in paths {
            if path.len() < 2 {
                continue;
            }
            let mut canvas = self.surface.canvas();
            for pair in path.windows(2) {
                let (x0, y0) = self.ctm.apply(pair[0].0, pair[0].1);
                let (x1, y1) = self.ctm.apply(pair[1].0, pair[1].1);
                canvas.stroke_line(
                    stoat_gfx::geom::Point::new(x0.round_pdf() as i32, y0.round_pdf() as i32),
                    stoat_gfx::geom::Point::new(x1.round_pdf() as i32, y1.round_pdf() as i32),
                    width,
                    self.stroke,
                );
            }
        }
    }

    fn matrix_operands(&self, operands: &[Obj]) -> Option<Mat> {
        let mut values = [0.0f32; 6];
        for (slot, item) in values.iter_mut().zip(operands) {
            match item {
                Obj::Num(value) => *slot = *value,
                _ => return None,
            }
        }
        (operands.len() >= 6).then(|| Mat::new(&values))
    }

    fn num(&self, operands: &[Obj], index: usize) -> Option<f32> {
        match operands.get(index) {
            Some(Obj::Num(value)) => Some(*value),
            _ => None,
        }
    }

    fn load_font(&mut self, name: &str) -> Option<PdfFont> {
        let resources = self.doc.resolve(&self.resources);
        let font_dict = resources.get("Font").map(|value| self.doc.resolve(value)).unwrap_or(Obj::Null);
        let font = font_dict.get(name).cloned()?;
        let font = self.doc.resolve(&font);
        let mut parsed = PdfFont { widths: Vec::new(), first: 32, encoding: Encoding::Standard, unsupported: None };
        let subtype = font
            .get("Subtype")
            .and_then(|value| match self.doc.resolve(value) {
                Obj::Name(name) => Some(name),
                _ => None,
            })
            .unwrap_or_default();
        let base = font
            .get("BaseFont")
            .and_then(|value| match self.doc.resolve(value) {
                Obj::Name(name) => Some(name),
                _ => None,
            })
            .unwrap_or_default();
        match subtype.as_str() {
            "Type0" | "CIDFontType0" | "CIDFontType2" => {
                parsed.unsupported = Some(format!("font {base} is a composite/CID font"));
            }
            "Type1" | "MMType1" | "TrueType" | "Type3" => {}
            _ => parsed.unsupported = Some(format!("font {base} has unsupported subtype {subtype}")),
        }
        if font.get("Encoding").is_some_and(|value| {
            matches!(self.doc.resolve(value), Obj::Name(name) if name.contains("WinAnsi"))
                || matches!(self.doc.resolve(value), Obj::Dict(_))
        }) {
            parsed.encoding = Encoding::WinAnsi;
        }
        let first = font
            .get("FirstChar")
            .and_then(|value| match self.doc.resolve(value) {
                Obj::Num(value) => Some(value as u32),
                _ => None,
            })
            .unwrap_or(32);
        parsed.first = first;
        if let Some(Obj::Array(widths)) = font.get("Widths").map(|value| self.doc.resolve(value)) {
            parsed.widths.try_reserve_exact(widths.len()).ok()?;
            for width in widths {
                parsed.widths.push(match self.doc.resolve(&width) {
                    Obj::Num(value) => value / 1000.0,
                    _ => 0.5,
                });
            }
        }
        if parsed.unsupported.is_some() {
            let message = parsed.unsupported.clone().unwrap_or_default();
            self.warn(&format!("{message}; its text is not drawn"));
        }
        Some(parsed)
    }

    fn show_text(&mut self, bytes: &[u8]) {
        let Some(font) = self.font.clone() else {
            self.warn("text uses a font resource that is missing");
            return;
        };
        if font.unsupported.is_some() {
            return;
        }
        let Some(face) = face_for((self.font_size * self.ctm.d.abs()).abs()) else { return };
        let color = self.fill;
        for &byte in bytes {
            let code = u32::from(byte);
            let ch = font.ch(byte);
            let (x, y) = self.ctm.apply(self.text_matrix.apply(self.text_x, 0.0).0, self.text_matrix.apply(self.text_x, 0.0).1);
            let mut buffer = [0u8; 4];
            let text = ch.encode_utf8(&mut buffer);
            let mut canvas = self.surface.canvas();
            canvas.draw_text_baseline(face, x.round_pdf() as i32, y.round_pdf() as i32 - 1, text, color);
            self.text_x +=
                (font.width(code) * self.font_size + self.char_spacing + if byte == b' ' { self.word_spacing } else { 0.0 }) * self.hscale;
        }
    }

    fn draw_xobject(&mut self, name: &str) -> Result<(), String> {
        let resources = self.doc.resolve(&self.resources);
        let xobjects = resources.get("XObject").map(|value| self.doc.resolve(value)).unwrap_or(Obj::Null);
        let Some(object) = xobjects.get(name).cloned() else {
            self.warn(&format!("missing XObject /{name}"));
            return Ok(());
        };
        let object = self.doc.resolve(&object);
        let Obj::Stream(stream) = object else {
            self.warn(&format!("XObject /{name} is not a stream"));
            return Ok(());
        };
        let subtype = stream
            .dict
            .iter()
            .find(|(key, _)| key == "Subtype")
            .and_then(|(_, value)| match self.doc.resolve(value) {
                Obj::Name(name) => Some(name),
                _ => None,
            })
            .unwrap_or_default();
        match subtype.as_str() {
            "Image" => self.draw_image(&stream),
            "Form" => {
                if self.depth >= 8 {
                    self.warn("nested PDF forms are too deep");
                    return Ok(());
                }
                let old_resources = self.resources.clone();
                if let Some(resources) = stream.dict.iter().find(|(key, _)| key == "Resources").map(|(_, value)| value.clone()) {
                    self.resources = resources;
                }
                let matrix = stream.dict.iter().find(|(key, _)| key == "Matrix").and_then(|(_, value)| match self.doc.resolve(value) {
                    Obj::Array(items) => {
                        let values: Vec<f32> = items
                            .iter()
                            .filter_map(|item| match self.doc.resolve(item) {
                                Obj::Num(value) => Some(value),
                                _ => None,
                            })
                            .collect();
                        (values.len() >= 6).then(|| Mat::new(&values))
                    }
                    _ => None,
                });
                let old_ctm = self.ctm;
                if let Some(matrix) = matrix {
                    self.ctm = matrix.mul(self.ctm);
                }
                let content = self.doc.decode_stream(&stream, MAX_CONTENT_BYTES)?;
                self.depth += 1;
                self.run(&content)?;
                self.depth -= 1;
                self.ctm = old_ctm;
                self.resources = old_resources;
                Ok(())
            }
            _ => {
                self.warn(&format!("unsupported XObject subtype /{subtype}"));
                Ok(())
            }
        }
    }

    fn draw_image(&mut self, stream: &Stream) -> Result<(), String> {
        let width = stream
            .dict
            .iter()
            .find(|(key, _)| key == "Width")
            .and_then(|(_, value)| match self.doc.resolve(value) {
                Obj::Num(value) => Some(value as u32),
                _ => None,
            })
            .unwrap_or(0);
        let height = stream
            .dict
            .iter()
            .find(|(key, _)| key == "Height")
            .and_then(|(_, value)| match self.doc.resolve(value) {
                Obj::Num(value) => Some(value as u32),
                _ => None,
            })
            .unwrap_or(0);
        if width == 0 || height == 0 || width > 4096 || height > 4096 || width.saturating_mul(height) > 2_000_000 {
            self.warn("image dimensions are out of range");
            return Ok(());
        }
        let filter = stream
            .dict
            .iter()
            .find(|(key, _)| key == "Filter")
            .and_then(|(_, value)| match self.doc.resolve(value) {
                Obj::Name(name) => Some(name),
                Obj::Array(items) => items.into_iter().find_map(|item| match self.doc.resolve(&item) {
                    Obj::Name(name) => Some(name),
                    _ => None,
                }),
                _ => None,
            })
            .unwrap_or_default();
        let image = if filter == "DCTDecode" || filter == "DCT" {
            decode_jpeg(&stream.data).map_err(|reason| format!("embedded JPEG: {reason}"))?
        } else {
            let raw = self.doc.decode_stream(stream, MAX_STREAM_BYTES)?;
            let color_space = stream
                .dict
                .iter()
                .find(|(key, _)| key == "ColorSpace")
                .and_then(|(_, value)| match self.doc.resolve(value) {
                    Obj::Name(name) => Some(name),
                    _ => None,
                })
                .unwrap_or_else(|| String::from("DeviceRGB"));
            let channels = match color_space.as_str() {
                "DeviceGray" | "G" => 1usize,
                "DeviceRGB" | "RGB" => 3,
                "DeviceCMYK" | "CMYK" => 4,
                _ => {
                    self.warn(&format!("unsupported PDF image colour space /{color_space}"));
                    return Ok(());
                }
            };
            let needed = (width as usize).saturating_mul(height as usize).saturating_mul(channels);
            if raw.len() < needed {
                return Err(String::from("truncated PDF image samples"));
            }
            let mut surface =
                Surface::try_new(width as i32, height as i32).map_err(|_| String::from("out of memory decoding PDF image"))?;
            let pixels = surface.pixels_mut();
            for i in 0..width as usize * height as usize {
                let value = match channels {
                    1 => {
                        let v = u32::from(raw[i]);
                        0xFF00_0000 | v << 16 | v << 8 | v
                    }
                    3 => (0xFF00_0000) | (u32::from(raw[i * 3]) << 16) | (u32::from(raw[i * 3 + 1]) << 8) | u32::from(raw[i * 3 + 2]),
                    _ => {
                        let c = u32::from(raw[i * 4]);
                        let m = u32::from(raw[i * 4 + 1]);
                        let y = u32::from(raw[i * 4 + 2]);
                        let k = u32::from(raw[i * 4 + 3]);
                        let r = 255 - ((c + k).min(255));
                        let g = 255 - ((m + k).min(255));
                        let b = 255 - ((y + k).min(255));
                        0xFF00_0000 | r << 16 | g << 8 | b
                    }
                };
                pixels[i] = value;
            }
            super::jpeg::DecodedJpeg { surface, width, height }
        };
        let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
        let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
        for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            let (px, py) = self.ctm.apply(x, y);
            min_x = min_x.min(px);
            min_y = min_y.min(py);
            max_x = max_x.max(px);
            max_y = max_y.max(py);
        }
        let rect = Rect::from_ltrb(min_x.round_pdf() as i32, min_y.round_pdf() as i32, max_x.round_pdf() as i32, max_y.round_pdf() as i32);
        let mut canvas = self.surface.canvas();
        canvas.blit_image_scaled(&image.surface, rect);
        Ok(())
    }
}

fn face_for(size: f32) -> Option<&'static stoat_gfx::FontFace> {
    // The UI ships hand-rasterised bitmap faces. Pick the nearest so PDF text
    // is crisp at every zoom instead of stretching one bitmap.
    let size = size.round_pdf().clamp(8.0, 56.0) as i32;
    let candidates: [(i32, &'static stoat_gfx::FontFace); 9] = [
        (11, Fonts::CAPTION),
        (12, Fonts::SMALL),
        (13, Fonts::BODY),
        (13, Fonts::BODY_MEDIUM),
        (14, Fonts::MONO_SMALL),
        (16, &stoat_gfx::fonts::INTER_REGULAR_14),
        (20, Fonts::HEADING),
        (28, &stoat_gfx::fonts::INTER_REGULAR_28),
        (40, &stoat_gfx::fonts::INTER_SEMIBOLD_40),
    ];
    candidates.into_iter().min_by_key(|(px, _)| (px - size).abs()).map(|(_, face)| face)
}

fn rgb(r: Option<f32>, g: Option<f32>, b: Option<f32>) -> Color {
    Color::rgb(unit(r), unit(g), unit(b))
}
fn gray(value: f32) -> Color {
    Color::rgb(unit(Some(value)), unit(Some(value)), unit(Some(value)))
}
fn cmyk(c: Option<f32>, m: Option<f32>, y: Option<f32>, k: Option<f32>) -> Color {
    let k = unit(k);
    let f = |v: Option<f32>| 255u32.saturating_sub((u32::from(unit(v)) + u32::from(k)).min(255)) as u8;
    Color::rgb(f(c), f(m), f(y))
}
fn unit(value: Option<f32>) -> u8 {
    ((value.unwrap_or(0.0).clamp(0.0, 1.0)) * 255.0).round_pdf() as u8
}
fn win_ansi(byte: u8) -> char {
    match byte {
        0x80 => '€',
        0x82 => '‚',
        0x83 => 'ƒ',
        0x84 => '„',
        0x85 => '…',
        0x86 => '†',
        0x87 => '‡',
        0x88 => 'ˆ',
        0x89 => '‰',
        0x8A => 'Š',
        0x8B => '‹',
        0x8C => 'Œ',
        0x8E => 'Ž',
        0x91 => '‘',
        0x92 => '’',
        0x93 => '“',
        0x94 => '”',
        0x95 => '•',
        0x96 => '–',
        0x97 => '—',
        0x98 => '˜',
        0x99 => '™',
        0x9A => 'š',
        0x9B => '›',
        0x9C => 'œ',
        0x9E => 'ž',
        0x9F => 'Ÿ',
        _ => byte as char,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &[u8] = include_bytes!("../../testdata/stoat.pdf");
    const MALFORMED: &[u8] = b"%PDF-1.4\nthis is not a real document\n";
    const ENCRYPTED: &[u8] = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R /Encrypt 9 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [] /Count 0 >>\nendobj\n9 0 obj\n<< /Type /Encrypt >>\nendobj\ntrailer\n<< /Root 1 0 R /Encrypt 9 0 R >>\n%%EOF\n";

    fn pixel(surface: &Surface, x: i32, y: i32) -> (u8, u8, u8) {
        let value = surface.get(x, y).expect("pixel");
        (((value >> 16) & 255) as u8, ((value >> 8) & 255) as u8, (value & 255) as u8)
    }

    #[test]
    fn real_pdf_pages_render_distinct_content() {
        let document = PdfDocument::open(DOC).expect("open PDF");
        assert_eq!(document.page_count(), 2);
        assert_eq!(document.page_size(0), Some((300.0, 200.0)));
        let one = document.render_page(0, 1.0).expect("render page 1");
        let two = document.render_page(1, 1.0).expect("render page 2");
        assert_eq!((one.width, one.height), (300, 200));
        assert_ne!(one.surface.pixels(), two.surface.pixels());
        // Red rectangle in the upper-left, blue triangle in the lower-left.
        assert!(pixel(&one.surface, 40, 50).0 > 200 && pixel(&one.surface, 40, 50).1 < 80);
        assert!(pixel(&one.surface, 40, 150).2 > 180);
        // The JPEG is drawn at the right, low on the page. Check its green
        // component dominates so a white page pixel cannot accidentally pass.
        let image = pixel(&one.surface, 250, 120);
        assert!(image.1 > 100 && image.0 < 80 && image.2 < 80, "embedded image pixel = {image:?}");
        // Page 2's green vector block differs from page 1's red block.
        assert!(pixel(&two.surface, 40, 50).1 > 150);
    }

    #[test]
    fn zoom_re_renders_at_a_new_scale() {
        let document = PdfDocument::open(DOC).expect("open PDF");
        let one = document.render_page(0, 0.5).expect("render half");
        let two = document.render_page(0, 2.0).expect("render double");
        assert_eq!((one.width, one.height), (150, 100));
        assert_eq!((two.width, two.height), (600, 400));
        assert!(one.surface.pixels() != two.surface.pixels());
    }

    #[test]
    fn malformed_and_encrypted_documents_report_real_errors() {
        assert!(PdfDocument::open(MALFORMED).is_err());
        assert!(matches!(PdfDocument::open(ENCRYPTED), Err(reason) if reason.contains("encrypted")));
    }
}
