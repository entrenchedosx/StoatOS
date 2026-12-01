//! Safe Rust access to the shared StoatOS text library.
//!
//! [`FontSet`] owns a native engine (FreeType, HarfBuzz, ICU bidi) and one glyph
//! cache. Applications read font files themselves and add them as faces; the
//! engine never opens a path and never parses a font in the kernel. A shaped
//! paragraph is a [`Layout`], a plain owned array of glyphs plus its cluster
//! map, so caret placement, selection and hit testing are ordinary Rust code
//! over data the library returned.
//!
//! Bundled with the engine are the operations Phase 28 lacked: UAX #9 paragraph
//! levels and visual ordering (ICU), per-cluster font fallback, grapheme-cluster
//! caret stops, logical-to-visual mapping and visual-to-logical hit testing.
//! HarfBuzz's monotone-grapheme clustering means a caret never lands inside a
//! combining sequence; a ligature is one cluster, so positions inside it snap to
//! its boundary rather than splitting a glyph.

#![no_std]

extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;
use core::ffi::{CStr, c_char, c_int, c_uint, c_ulong};
use core::ptr::NonNull;

use stoat_gfx::{Canvas, Color};

/// Opaque native engine implemented in `userland/text/stoat_text.c`.
#[repr(C)]
struct TtEngine {
    _private: [u8; 0],
}

/// One shaped glyph in visual order; the C ABI struct has the same layout.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Glyph {
    pub glyph: u32,
    pub face: u16,
    pub flags: u16,
    /// Byte offset of the glyph's cluster in the shaped UTF-8 text.
    pub cluster: i32,
    /// Advance in 26.6 fixed point.
    pub advance: i32,
    pub x_offset: i32,
    pub y_offset: i32,
    /// Visual pen position in 26.6 fixed point.
    pub x: i32,
    /// Cluster index in visual order (0 is leftmost).
    pub visual: i16,
    /// Resolved bidi embedding level.
    pub level: u8,
    pub reserved: u8,
}

/// No installed face covers this glyph; it is `.notdef`, not a dropped char.
pub const GLYPH_MISSING: u16 = 0x0001;

/// Summary of one shaped paragraph; mirrors `tt_shape_info`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShapeInfo {
    pub glyph_count: i32,
    pub cluster_count: i32,
    /// Total advance in 26.6 fixed point.
    pub advance: i32,
    pub ascent: i32,
    pub descent: i32,
    pub line_height: i32,
    pub missing: i32,
    pub runs: i32,
    /// Resolved paragraph direction: 0 LTR, 1 RTL.
    pub base_level: i32,
    pub byte_length: i32,
    pub max_level: i32,
}

unsafe extern "C" {
    fn tt_engine_create_empty(out: *mut *mut TtEngine, px: c_int) -> c_int;
    fn tt_engine_add_face(engine: *mut TtEngine, data: *const u8, size: c_int, name: *const c_char) -> c_int;
    fn tt_engine_destroy(engine: *mut TtEngine);
    fn tt_engine_face_count(engine: *const TtEngine) -> c_int;
    fn tt_engine_face_name(engine: *const TtEngine, face: c_int) -> *const c_char;
    fn tt_engine_face_covers(engine: *const TtEngine, face: c_int, codepoint: u32) -> c_int;
    fn tt_engine_face_for(engine: *const TtEngine, codepoint: u32) -> c_int;
    fn tt_engine_ascent(engine: *const TtEngine) -> c_int;
    fn tt_engine_descent(engine: *const TtEngine) -> c_int;
    fn tt_engine_line_height(engine: *const TtEngine) -> c_int;
    fn tt_engine_cell_width(engine: *const TtEngine) -> c_int;
    fn tt_engine_cap_height(engine: *const TtEngine) -> c_int;
    fn tt_engine_ft_version(engine: *const TtEngine, major: *mut c_int, minor: *mut c_int, patch: *mut c_int);
    fn tt_engine_hb_version() -> *const c_char;
    fn tt_engine_icu_version() -> *const c_char;
    fn tt_engine_shape(
        engine: *mut TtEngine,
        text: *const c_char,
        len: c_int,
        base_level: c_int,
        out: *mut Glyph,
        capacity: c_int,
        info: *mut ShapeInfo,
    ) -> c_int;
    fn tt_engine_draw(
        engine: *mut TtEngine,
        glyphs: *const Glyph,
        count: c_int,
        pen_x: c_int,
        pen_y: c_int,
        cell: c_int,
        pixels: *mut u32,
        width: c_int,
        height: c_int,
        stride: c_int,
        origin_x: c_int,
        origin_y: c_int,
        clip_x: c_int,
        clip_y: c_int,
        clip_w: c_int,
        clip_h: c_int,
        color: u32,
    ) -> c_int;
    fn tt_engine_caret_x(glyphs: *const Glyph, count: c_int, byte_length: c_int, byte_index: c_int) -> c_int;
    fn tt_engine_index_at_x(glyphs: *const Glyph, count: c_int, byte_length: c_int, x: c_int) -> c_int;
    fn tt_engine_visual_of_byte(glyphs: *const Glyph, count: c_int, byte_length: c_int, byte_index: c_int) -> c_int;
    fn tt_engine_byte_of_visual(glyphs: *const Glyph, count: c_int, byte_length: c_int, visual: c_int) -> c_int;
    fn tt_engine_cluster_end(glyphs: *const Glyph, count: c_int, byte_length: c_int, byte_index: c_int) -> c_int;
    fn tt_engine_cache_stats(
        engine: *const TtEngine,
        hits: *mut c_ulong,
        misses: *mut c_ulong,
        evictions: *mut c_ulong,
        bytes: *mut c_ulong,
    );
    fn tt_engine_set_cache_budget(engine: *mut TtEngine, entries: c_int, bytes: c_int);
}

/// Glyph-cache counters since the engine was created.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u32,
    pub misses: u32,
    pub evictions: u32,
    pub bytes: u32,
}

/// Maximum glyphs in one shaped paragraph, matching the C library.
pub const MAX_GLYPHS: usize = 4096;

/// A native text engine with a font set and a bounded glyph cache.
pub struct FontSet {
    raw: NonNull<TtEngine>,
    /// Font bytes are borrowed by FreeType through `FT_New_Memory_Face`. Each
    /// face owns one `Vec`, whose heap buffer does not move when this outer Vec
    /// grows; the engine is destroyed before these are dropped.
    fonts: Vec<Vec<u8>>,
}

impl FontSet {
    /// Creates an engine at `px` pixels with no faces yet.
    pub fn new(px: u32) -> Result<Self, i32> {
        if px == 0 || px > 512 {
            return Err(-1);
        }
        let mut raw = core::ptr::null_mut();
        // SAFETY: `raw` is a valid out-parameter.
        let status = unsafe { tt_engine_create_empty(&mut raw, px as c_int) };
        match NonNull::new(raw) {
            Some(raw) if status == 0 => Ok(Self { raw, fonts: Vec::new() }),
            _ => Err(status),
        }
    }

    /// Adds an in-memory TrueType/OpenType face and returns its index.
    ///
    /// The bytes are kept alive for as long as the engine. A face that FreeType
    /// rejects is not added and `Err` carries FreeType's error code.
    pub fn add_face(&mut self, font: Vec<u8>) -> Result<usize, i32> {
        if font.is_empty() || font.len() > 16 * 1024 * 1024 || font.len() > i32::MAX as usize {
            return Err(-1);
        }
        // SAFETY: the pointer/length describe a live allocation for the call;
        // the allocation is stable afterwards because it is a separate heap
        // buffer and is moved into `self.fonts` without copying it.
        let index = unsafe { tt_engine_add_face(self.get(), font.as_ptr(), font.len() as c_int, core::ptr::null()) };
        if index < 0 {
            return Err(index);
        }
        self.fonts.push(font);
        Ok(index as usize)
    }

    fn get(&self) -> *mut TtEngine {
        self.raw.as_ptr()
    }

    pub fn face_count(&self) -> usize {
        // SAFETY: `self.raw` is a live engine.
        unsafe { tt_engine_face_count(self.get()).max(0) as usize }
    }

    /// Family name the face reports, or an empty string.
    pub fn face_name(&self, face: usize) -> &str {
        // SAFETY: the engine returns a pointer to its own NUL-terminated name
        // buffer, valid while the engine lives.
        let text = unsafe { tt_engine_face_name(self.get(), face as c_int) };
        if text.is_null() {
            return "";
        }
        unsafe { CStr::from_ptr(text) }.to_str().unwrap_or("")
    }

    pub fn face_covers(&self, face: usize, codepoint: char) -> bool {
        // SAFETY: a live engine and an in-range face index (checked in C).
        unsafe { tt_engine_face_covers(self.get(), face as c_int, codepoint as u32) != 0 }
    }

    /// Index of the face that would be chosen for a character (fallback chain).
    pub fn face_for(&self, codepoint: char) -> Option<usize> {
        // SAFETY: a live engine.
        let index = unsafe { tt_engine_face_for(self.get(), codepoint as u32) };
        (index >= 0).then_some(index as usize)
    }

    pub fn ascent(&self) -> i32 {
        // SAFETY: a live engine.
        unsafe { tt_engine_ascent(self.get()) }
    }

    pub fn descent(&self) -> i32 {
        unsafe { tt_engine_descent(self.get()) }
    }

    pub fn line_height(&self) -> i32 {
        unsafe { tt_engine_line_height(self.get()) }
    }

    /// Advance of 'M' in the primary face, used for monospace editor grids.
    pub fn cell_width(&self) -> i32 {
        unsafe { tt_engine_cell_width(self.get()) }
    }

    pub fn cap_height(&self) -> i32 {
        unsafe { tt_engine_cap_height(self.get()) }
    }

    /// FreeType version reported by the linked library.
    pub fn ft_version(&self) -> (i32, i32, i32) {
        let (mut major, mut minor, mut patch) = (0, 0, 0);
        // SAFETY: three valid out-parameters and a live engine.
        unsafe { tt_engine_ft_version(self.get(), &mut major, &mut minor, &mut patch) };
        (major, minor, patch)
    }

    pub fn hb_version(&self) -> &'static str {
        // SAFETY: HarfBuzz returns a pointer to a static NUL-terminated string.
        unsafe { CStr::from_ptr(tt_engine_hb_version()) }.to_str().unwrap_or("unknown")
    }

    pub fn icu_version(&self) -> &'static str {
        // SAFETY: ICU's version macro expands to a static string literal.
        unsafe { CStr::from_ptr(tt_engine_icu_version()) }.to_str().unwrap_or("unknown")
    }

    /// Shapes one paragraph: bidi levels, visual order, script runs and font
    /// fallback. `base_level` is 0 (LTR), 1 (RTL) or -1 (from the text).
    pub fn shape(&mut self, text: &str, base_level: i8) -> Result<Layout, i32> {
        let mut glyphs = vec![Glyph::default(); MAX_GLYPHS];
        let mut info = ShapeInfo::default();
        // SAFETY: the buffer covers `MAX_GLYPHS` writable glyphs, the text
        // pointer/length describe a live UTF-8 `&str`, and `info` is a valid
        // out-parameter.
        let count = unsafe {
            tt_engine_shape(
                self.get(),
                text.as_ptr().cast::<c_char>(),
                text.len() as c_int,
                base_level as c_int,
                glyphs.as_mut_ptr(),
                MAX_GLYPHS as c_int,
                &mut info,
            )
        };
        if count < 0 {
            return Err(count);
        }
        glyphs.truncate(count as usize);
        Ok(Layout { glyphs, info })
    }

    /// Shapes and measures without keeping the glyphs.
    pub fn measure(&mut self, text: &str, base_level: i8) -> Result<ShapeInfo, i32> {
        self.shape(text, base_level).map(|layout| layout.info)
    }

    /// Draws a layout. `baseline` is the glyph baseline in canvas coordinates;
    /// `cell > 0` places each glyph in its visual character cell (monospace
    /// editor grid), `cell <= 0` uses the shaped proportional advances.
    pub fn draw(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, x: i32, baseline: i32, cell: i32, color: Color) -> i32 {
        if layout.glyphs.is_empty() {
            return 0;
        }
        let target = canvas.raw_canvas();
        let width = target.width;
        let height = target.height;
        let stride = target.stride.min(i32::MAX as usize) as i32;
        let clip = target.clip;
        // SAFETY: the bridge validates every buffer and clip bound before
        // writing; the glyph array is a live Rust slice.
        unsafe {
            tt_engine_draw(
                self.get(),
                layout.glyphs.as_ptr(),
                layout.glyphs.len() as c_int,
                x,
                baseline,
                cell,
                target.pixels.as_mut_ptr(),
                width,
                height,
                stride,
                target.origin_x,
                target.origin_y,
                clip.x,
                clip.y,
                clip.w,
                clip.h,
                color.0,
            )
        }
    }

    /// Reads the glyph-cache counters.
    pub fn cache_stats(&self) -> CacheStats {
        let (mut hits, mut misses, mut evictions, mut bytes) = (0, 0, 0, 0);
        // SAFETY: four valid out-parameters and a live engine.
        unsafe { tt_engine_cache_stats(self.get(), &mut hits, &mut misses, &mut evictions, &mut bytes) };
        let clamp = |value: c_ulong| value.min(c_uint::MAX as c_ulong) as u32;
        CacheStats { hits: clamp(hits), misses: clamp(misses), evictions: clamp(evictions), bytes: clamp(bytes) }
    }

    /// Bounds the cache (1..=512 entries, 64 KiB..2 MiB). Shrinking evicts.
    pub fn set_cache_budget(&mut self, entries: u32, bytes: u32) {
        // SAFETY: a live engine; the C side clamps both values.
        unsafe { tt_engine_set_cache_budget(self.get(), entries as c_int, bytes as c_int) }
    }
}

impl Drop for FontSet {
    fn drop(&mut self) {
        // SAFETY: the engine is live and is not used after this call. It
        // releases its faces before the font buffers below are dropped.
        unsafe { tt_engine_destroy(self.get()) }
    }
}

impl core::fmt::Debug for FontSet {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("FontSet")
            .field("faces", &self.face_count())
            .field("line_height", &self.line_height())
            .field("cell_width", &self.cell_width())
            .finish_non_exhaustive()
    }
}

/// A shaped paragraph: glyphs in visual order plus the measurements and maps
/// needed by an editor.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub glyphs: Vec<Glyph>,
    pub info: ShapeInfo,
}

impl Layout {
    pub fn is_empty(&self) -> bool {
        self.glyphs.is_empty()
    }

    pub fn glyph_count(&self) -> usize {
        self.glyphs.len()
    }

    /// Width of the paragraph in pixels, rounded from 26.6.
    pub fn width(&self) -> i32 {
        (self.info.advance + 32) >> 6
    }

    /// Caret x in pixels for a logical byte offset in the shaped text.
    pub fn caret_x(&self, byte_index: usize) -> i32 {
        let x = unsafe {
            tt_engine_caret_x(
                self.glyphs.as_ptr(),
                self.glyphs.len() as c_int,
                self.info.byte_length,
                byte_index.min(i32::MAX as usize) as c_int,
            )
        };
        (x + 32) >> 6
    }

    /// Nearest logical byte offset for a visual x in pixels.
    pub fn index_at_x(&self, x: i32) -> usize {
        let index = unsafe { tt_engine_index_at_x(self.glyphs.as_ptr(), self.glyphs.len() as c_int, self.info.byte_length, x << 6) };
        index.max(0).min(self.info.byte_length) as usize
    }

    /// Visual cluster index (character cell in a monospace editor) containing a
    /// logical byte offset. One past the last cluster at end of text.
    pub fn visual_of_byte(&self, byte_index: usize) -> usize {
        let visual = unsafe {
            tt_engine_visual_of_byte(
                self.glyphs.as_ptr(),
                self.glyphs.len() as c_int,
                self.info.byte_length,
                byte_index.min(i32::MAX as usize) as c_int,
            )
        };
        visual.max(0) as usize
    }

    /// Logical byte offset at the start of a visual cell.
    pub fn byte_of_visual(&self, visual: usize) -> usize {
        let index = unsafe {
            tt_engine_byte_of_visual(
                self.glyphs.as_ptr(),
                self.glyphs.len() as c_int,
                self.info.byte_length,
                visual.min(i32::MAX as usize) as c_int,
            )
        };
        index.max(0) as usize
    }

    /// Byte offset just past the cluster containing `byte_index`.
    pub fn cluster_end(&self, byte_index: usize) -> usize {
        let end = unsafe {
            tt_engine_cluster_end(
                self.glyphs.as_ptr(),
                self.glyphs.len() as c_int,
                self.info.byte_length,
                byte_index.min(i32::MAX as usize) as c_int,
            )
        };
        end.max(0) as usize
    }

    /// Visual span `(first, one past last)` covered by the logical byte range.
    /// Used for selection rectangles in both directions.
    pub fn visual_range(&self, from: usize, to: usize) -> (usize, usize) {
        let (from, to) = (from.min(to), from.max(to));
        let mut low = usize::MAX;
        let mut high = 0usize;
        for glyph in &self.glyphs {
            let cluster = glyph.cluster.max(0) as usize;
            if cluster >= from && cluster < to {
                let visual = glyph.visual.max(0) as usize;
                low = low.min(visual);
                high = high.max(visual + 1);
            }
        }
        if low == usize::MAX {
            let visual = self.visual_of_byte(from);
            (visual, visual)
        } else {
            (low, high)
        }
    }

    /// Number of grapheme clusters in the shaped paragraph.
    pub fn cluster_count(&self) -> usize {
        self.info.cluster_count.max(0) as usize
    }
}
