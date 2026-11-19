//! Safe Rust access to the native FreeType + HarfBuzz text bridge.
//!
//! The font file is read by the application through the VFS and passed here as
//! bytes; the bridge parses it with the genuine ported libraries. Shapes are
//! drawn locked to a caller-supplied character grid: each glyph sits in the
//! cell of the character cluster HarfBuzz reports. This keeps an editor's
//! caret, selection and hit-testing model exact while using real outlines,
//! contextual forms and ligatures.
//!
//! No font parsing, shaping or rasterisation happens in the kernel. The engine
//! owns heap memory and is destroyed by [`Engine::drop`].

#![no_std]

extern crate alloc;

use alloc::vec::Vec;
use core::ffi::{CStr, c_char, c_int, c_uint, c_ulong};
use core::ptr::NonNull;

use tiger_gfx::{Canvas, Color};

/// Opaque bridge object implemented in `userland/programs/tiger_text.c`.
#[repr(C)]
struct TtEngine {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn tt_engine_create(data: *const u8, size: c_int, px: c_int, error: *mut c_int) -> *mut TtEngine;
    fn tt_engine_destroy(engine: *mut TtEngine);
    fn tt_engine_ascent(engine: *const TtEngine) -> c_int;
    fn tt_engine_descent(engine: *const TtEngine) -> c_int;
    fn tt_engine_line_height(engine: *const TtEngine) -> c_int;
    fn tt_engine_cell_width(engine: *const TtEngine) -> c_int;
    fn tt_engine_ft_version(engine: *const TtEngine, major: *mut c_int, minor: *mut c_int, patch: *mut c_int);
    fn tt_engine_hb_version() -> *const c_char;
    fn tt_engine_draw_grid(
        engine: *mut TtEngine,
        text: *const c_char,
        len: c_int,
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
        x: c_int,
        cell: c_int,
        baseline: c_int,
        color: u32,
    ) -> c_int;
    fn tt_engine_cache_stats(
        engine: *const TtEngine,
        hits: *mut c_ulong,
        misses: *mut c_ulong,
        evictions: *mut c_ulong,
        bytes: *mut c_ulong,
    );
}

/// A loaded face at one pixel size, with its glyph cache.
pub struct Engine {
    raw: NonNull<TtEngine>,
    /// The bridge borrows these bytes through `FT_New_Memory_Face`; the heap
    /// allocation is stable while the engine lives and is dropped after the
    /// engine has released the face.
    _font: Vec<u8>,
}

/// Glyph-cache counters since the engine was created.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u32,
    pub misses: u32,
    pub evictions: u32,
    pub bytes: u32,
}

impl Engine {
    /// Loads an in-memory TrueType/OpenType face at `px` pixels.
    ///
    /// The caller bounds the file size before calling; the bridge rejects a
    /// null/empty face, a zero or oversized pixel size, and any FreeType error.
    pub fn new(font: Vec<u8>, px: u32) -> Result<Self, i32> {
        if font.is_empty() || font.len() > i32::MAX as usize || px == 0 || px > 512 {
            return Err(-1);
        }
        let mut error = 0;
        // SAFETY: the pointer/length describe the live `font` allocation for
        // the duration of the call, and `error` is a valid out-parameter.
        let raw = unsafe { tt_engine_create(font.as_ptr(), font.len() as c_int, px as c_int, &mut error) };
        match NonNull::new(raw) {
            Some(raw) => Ok(Self { raw, _font: font }),
            None => Err(error),
        }
    }

    fn get(&self) -> *mut TtEngine {
        self.raw.as_ptr()
    }

    pub fn ascent(&self) -> i32 {
        // SAFETY: `self.raw` is a live engine created above.
        unsafe { tt_engine_ascent(self.get()) }
    }

    pub fn descent(&self) -> i32 {
        // SAFETY: as above.
        unsafe { tt_engine_descent(self.get()) }
    }

    pub fn line_height(&self) -> i32 {
        // SAFETY: as above.
        unsafe { tt_engine_line_height(self.get()) }
    }

    pub fn cell_width(&self) -> i32 {
        // SAFETY: as above.
        unsafe { tt_engine_cell_width(self.get()) }
    }

    /// FreeType version reported by the linked library.
    pub fn ft_version(&self) -> (i32, i32, i32) {
        let (mut major, mut minor, mut patch) = (0, 0, 0);
        // SAFETY: three valid integer out-parameters and a live engine.
        unsafe { tt_engine_ft_version(self.get(), &mut major, &mut minor, &mut patch) };
        (major, minor, patch)
    }

    /// HarfBuzz version string reported by the linked library.
    pub fn hb_version(&self) -> &'static str {
        // SAFETY: HarfBuzz returns a pointer to a static NUL-terminated string.
        let text = unsafe { CStr::from_ptr(tt_engine_hb_version()) };
        text.to_str().unwrap_or("unknown")
    }

    /// Shapes `text` and draws it on the character grid of `canvas`.
    ///
    /// `x` is the left edge of the first cell, `cell` the cell width and
    /// `baseline` the glyph baseline, all in canvas-local coordinates. The
    /// canvas clip and buffer origin are honoured by the bridge. Returns the
    /// number of shaped glyphs, or -1 if shaping failed.
    pub fn draw_grid(&mut self, canvas: &mut Canvas<'_>, text: &str, x: i32, cell: i32, baseline: i32, color: Color) -> i32 {
        if text.is_empty() {
            return 0;
        }
        let target = canvas.raw_canvas();
        let width = target.width;
        let height = target.height;
        let stride = target.stride.min(i32::MAX as usize) as i32;
        let origin_x = target.origin_x;
        let origin_y = target.origin_y;
        let clip = target.clip;
        // SAFETY: the bridge validates every buffer and clip bound before
        // writing, `target.pixels` covers the whole canvas buffer, and the text
        // pointer/length come from a live UTF-8 `&str`.
        unsafe {
            tt_engine_draw_grid(
                self.get(),
                text.as_ptr().cast::<c_char>(),
                text.len() as c_int,
                target.pixels.as_mut_ptr(),
                width,
                height,
                stride,
                origin_x,
                origin_y,
                clip.x,
                clip.y,
                clip.w,
                clip.h,
                x,
                cell,
                baseline,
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
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: the engine is live and is not used after this call; its
        // `_font` bytes are released when the struct's fields drop afterwards.
        unsafe { tt_engine_destroy(self.get()) };
    }
}

impl core::fmt::Debug for Engine {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Engine").field("px", &self.line_height()).field("cell_width", &self.cell_width()).finish_non_exhaustive()
    }
}
