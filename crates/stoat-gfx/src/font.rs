//! Bitmap font faces and text rendering.
//!
//! Faces are generated at build time (see `build.rs`) from the TrueType files in
//! `assets/fonts/`: 8-bit anti-aliased coverage bitmaps plus per-glyph metrics.
//! Proportional text keeps a 26.6 fixed-point pen so spacing is even despite
//! whole-pixel glyph bitmaps.

use alloc::borrow::Cow;
use alloc::string::String;

use crate::canvas::Canvas;
use crate::color::Color;
use crate::geom::{Point, Rect};

/// Metrics and bitmap location of one glyph.
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub ch: u32,
    /// Horizontal advance in 1/64 pixel.
    pub advance: u32,
    /// Offset of the bitmap's left edge from the pen position, pixels.
    pub left: i32,
    /// Height of the bitmap's top edge above the baseline, pixels.
    pub top: i32,
    pub width: u32,
    pub height: u32,
    /// Byte offset of the `width * height` coverage bitmap in the face's bitmap blob.
    pub offset: u32,
}

/// One font at one pixel size.
#[derive(Debug)]
pub struct FontFace {
    pub name: &'static str,
    pub px: u32,
    pub ascent: i32,
    pub descent: i32,
    pub line_height: i32,
    /// Sorted by code point.
    pub glyphs: &'static [Glyph],
    pub bitmap: &'static [u8],
}

/// Horizontal text alignment within a rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Coverage boost for light-on-dark text, which otherwise looks thin: a mild
/// concave curve applied to glyph coverage.
const COVERAGE_BOOST: [u8; 256] = {
    let mut table = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        let v = i + (i * (255 - i)) / 900;
        table[i] = if v > 255 { 255 } else { v as u8 };
        i += 1;
    }
    table
};

impl FontFace {
    /// The glyph for `ch`, falling back to `?` and then to the first glyph.
    pub fn glyph(&self, ch: char) -> &Glyph {
        let find = |c: u32| self.glyphs.binary_search_by_key(&c, |g| g.ch).ok();
        let index = find(ch as u32).or_else(|| find('?' as u32)).unwrap_or(0);
        &self.glyphs[index]
    }

    /// Advance of one character in 1/64 pixel (tabs count as four spaces).
    pub fn advance64(&self, ch: char) -> u32 {
        if ch == '\t' { self.glyph(' ').advance * 4 } else { self.glyph(ch).advance }
    }

    /// Width of `text` in whole pixels (rounded from the 26.6 sum).
    pub fn text_width(&self, text: &str) -> i32 {
        // A text run from a web page or file is untrusted and can be megabytes
        // long. Saturating here keeps measurement from panicking on overflow
        // and keeps the result a valid (clamped) pixel width.
        let total = text.chars().fold(0u32, |total, c| total.saturating_add(self.advance64(c)));
        (total.saturating_add(32) >> 6).min(i32::MAX as u32) as i32
    }

    /// Cell width of a monospaced face (the advance of `M`, rounded).
    pub fn cell_width(&self) -> i32 {
        ((self.glyph('M').advance + 32) >> 6) as i32
    }

    /// Approximate cap height in pixels, for optical vertical centring.
    pub fn cap_height(&self) -> i32 {
        (self.px as i32 * 73 + 50) / 100
    }

    /// Number of leading bytes of `text` whose width does not exceed `max_width`.
    pub fn fit(&self, text: &str, max_width: i32) -> usize {
        let mut total = 0u32;
        for (i, c) in text.char_indices() {
            total = total.saturating_add(self.advance64(c));
            if (total.saturating_add(32) >> 6).min(i32::MAX as u32) as i32 > max_width {
                return i;
            }
        }
        text.len()
    }

    /// `text` shortened with a trailing ellipsis so that it fits in `max_width`.
    pub fn ellipsize(&self, text: &str, max_width: i32) -> String {
        if self.text_width(text) <= max_width {
            return String::from(text);
        }
        let dots = if self.glyph('…').ch == '…' as u32 { "…" } else { "..." };
        let room = max_width.saturating_sub(self.text_width(dots));
        if room <= 0 {
            return String::from(dots);
        }
        let end = self.fit(text, room);
        let mut out = String::from(text[..end].trim_end());
        out.push_str(dots);
        out
    }

    fn coverage(&self, glyph: &Glyph, x: u32, y: u32) -> u32 {
        COVERAGE_BOOST[self.bitmap[(glyph.offset + y * glyph.width + x) as usize] as usize] as u32
    }
}

impl Canvas<'_> {
    /// Draws one glyph bitmap with its bearing origin at `(pen_x, baseline)`.
    fn draw_glyph(&mut self, face: &FontFace, glyph: &Glyph, pen_x: i32, baseline: i32, color: Color) {
        if glyph.width == 0 || glyph.height == 0 {
            return;
        }
        let gx = pen_x + glyph.left;
        let gy = baseline - glyph.top;
        let area = Rect::new(gx, gy, glyph.width as i32, glyph.height as i32);
        let vis = area.intersection(&self.visible_local());
        for y in vis.y..vis.bottom() {
            for x in vis.x..vis.right() {
                let cov = face.coverage(glyph, (x - gx) as u32, (y - gy) as u32);
                if cov != 0 {
                    self.put_coverage(x, y, color, cov);
                }
            }
        }
    }

    /// Draws `text` with the top-left of its line box at `pos`. Returns the x
    /// coordinate just past the text. Newlines are not interpreted.
    pub fn draw_text(&mut self, face: &FontFace, pos: Point, text: &str, color: Color) -> i32 {
        self.draw_text_baseline(face, pos.x, pos.y + face.ascent, text, color)
    }

    /// Draws `text` using a gradient sampled in absolute pixel coordinates
    /// across `box`. Only glyph coverage is painted, so the result is text
    /// clipped to its glyphs rather than a filled rectangle. Returns the x
    /// coordinate just past the text.
    pub fn draw_text_gradient(
        &mut self,
        face: &FontFace,
        pos: Point,
        text: &str,
        kind: crate::shape::Gradient,
        stops: &[(f32, Color)],
        box_rect: Rect,
        phase: f32,
    ) -> i32 {
        let baseline = pos.y + face.ascent;
        let mut pen64 = (pos.x as i64) << 6;
        for ch in text.chars() {
            let glyph = face.glyph(ch);
            if ch != '\t' {
                let pen_x = ((pen64 + 32) >> 6) as i32;
                if glyph.width != 0 && glyph.height != 0 {
                    let gx = pen_x + glyph.left;
                    let gy = baseline - glyph.top;
                    let area = Rect::new(gx, gy, glyph.width as i32, glyph.height as i32);
                    let vis = area.intersection(&self.visible_local());
                    for y in vis.y..vis.bottom() {
                        for x in vis.x..vis.right() {
                            let cov = face.coverage(glyph, (x - gx) as u32, (y - gy) as u32);
                            if cov != 0 {
                                let t = crate::shape::gradient_t(kind, box_rect, x, y, phase);
                                let color = crate::shape::gradient_color(stops, t);
                                if color.a() != 0 {
                                    self.put_coverage(x, y, color, cov);
                                }
                            }
                        }
                    }
                }
            }
            pen64 += face.advance64(ch) as i64;
        }
        ((pen64 + 32) >> 6) as i32
    }

    /// Draws `text` on a given baseline starting at `x`. Returns the end x.
    pub fn draw_text_baseline(&mut self, face: &FontFace, x: i32, baseline: i32, text: &str, color: Color) -> i32 {
        let mut pen64 = (x as i64) << 6;
        for ch in text.chars() {
            let glyph = face.glyph(ch);
            if ch != '\t' {
                let pen_x = ((pen64 + 32) >> 6) as i32;
                self.draw_glyph(face, glyph, pen_x, baseline, color);
            }
            pen64 += face.advance64(ch) as i64;
        }
        ((pen64 + 32) >> 6) as i32
    }

    /// Draws monospaced text on a character grid: character `i` is placed at
    /// `x + i * cell_width`.
    pub fn draw_text_grid(&mut self, face: &FontFace, x: i32, baseline: i32, text: &str, color: Color) {
        let cell = face.cell_width();
        for (i, ch) in text.chars().enumerate() {
            let glyph = face.glyph(ch);
            self.draw_glyph(face, glyph, x + i as i32 * cell, baseline, color);
        }
    }

    /// Draws `text` inside `rect`: vertically centred on the cap height,
    /// horizontally aligned, shortened with an ellipsis if too wide.
    pub fn draw_text_in(&mut self, face: &FontFace, rect: Rect, align: Align, text: &str, color: Color) {
        // The common case is a label that already fits. Borrow it instead of
        // building an owned String for every drawn control: this is the shared
        // app and shell paint path, and a label that fits must not allocate.
        let natural = face.text_width(text);
        let fitted = if natural <= rect.w { Cow::Borrowed(text) } else { Cow::Owned(face.ellipsize(text, rect.w)) };
        let width = if natural <= rect.w { natural } else { face.text_width(&fitted) };
        let x = match align {
            Align::Left => rect.x,
            Align::Center => rect.x + (rect.w - width) / 2,
            Align::Right => rect.right() - width,
        };
        let baseline = rect.y + (rect.h + face.cap_height()) / 2;
        let mut clipped = self.clipped(rect);
        clipped.draw_text_baseline(face, x, baseline, &fitted, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::Surface;
    use crate::fonts::{INTER_REGULAR_13, INTER_SEMIBOLD_20, MONO_REGULAR_13, MONO_REGULAR_14};

    #[test]
    fn glyph_tables_are_sorted_and_bitmaps_in_bounds() {
        for face in [&INTER_REGULAR_13, &INTER_SEMIBOLD_20, &MONO_REGULAR_13] {
            assert!(face.glyphs.windows(2).all(|w| w[0].ch < w[1].ch), "{} not sorted", face.name);
            for g in face.glyphs {
                assert!((g.offset + g.width * g.height) as usize <= face.bitmap.len(), "glyph {} out of bounds", g.ch);
            }
            assert!(face.ascent > 0 && face.line_height >= face.ascent);
        }
    }

    #[test]
    fn measures_text() {
        let f = &INTER_REGULAR_13;
        assert_eq!(f.text_width(""), 0);
        let w1 = f.text_width("Stoat");
        let w2 = f.text_width("StoatOS");
        assert!(w1 > 20 && w2 > w1);
        assert_eq!(f.text_width("a\tb"), f.text_width("a    b"), "tab is four spaces");
        // Larger sizes are wider.
        assert!(INTER_SEMIBOLD_20.text_width("Stoat") > w1);
    }

    #[test]
    fn enormous_text_runs_do_not_overflow() {
        let f = &INTER_REGULAR_13;
        let advance = f.advance64('M').max(1);
        let count = (u32::MAX / advance) as usize + 1;
        let huge = "M".repeat(count);
        assert!(f.text_width(&huge) > 0);
        assert_eq!(f.fit(&huge, i32::MAX), huge.len());
    }

    #[test]
    fn monospace_faces_have_uniform_advances() {
        let f = &MONO_REGULAR_14;
        let cell = f.cell_width();
        for ch in ['i', 'M', 'w', '.', ' '] {
            assert_eq!(((f.glyph(ch).advance + 32) >> 6) as i32, cell, "{ch:?}");
        }
        assert!((7..=10).contains(&cell));
    }

    #[test]
    fn unknown_characters_fall_back_to_question_mark() {
        let f = &INTER_REGULAR_13;
        assert_eq!(f.glyph('\u{4e2d}').ch, '?' as u32);
        assert_eq!(f.glyph('A').ch, 'A' as u32);
    }

    #[test]
    fn fit_and_ellipsize() {
        let f = &INTER_REGULAR_13;
        let text = "A reasonably long file name.txt";
        let full = f.text_width(text);
        assert_eq!(f.fit(text, full), text.len());
        let cut = f.fit(text, full / 2);
        assert!(cut > 0 && cut < text.len());
        let short = f.ellipsize(text, full / 2);
        assert!(f.text_width(&short) <= full / 2, "{} > {}", f.text_width(&short), full / 2);
        assert!(short.ends_with('…') || short.ends_with("..."));
        assert_eq!(f.ellipsize("ok", 100), "ok");
        assert_eq!(f.ellipsize(text, 1), if f.glyph('…').ch == '…' as u32 { "…" } else { "..." });
    }

    #[test]
    fn drawing_produces_ink_inside_the_line_box_only() {
        let f = &INTER_REGULAR_13;
        let mut s = Surface::filled(120, 30, Color::BLACK);
        let end = s.canvas().draw_text(f, Point::new(4, 4), "Hello", Color::WHITE);
        assert_eq!(end, 4 + f.text_width("Hello"));
        let ink: u32 = s.pixels().iter().map(|&p| Color(p).r() as u32).sum();
        assert!(ink > 2000, "text rendered too faintly: {ink}");
        // Nothing above the line box or past the end of the text.
        for y in 0..3 {
            assert!((0..120).all(|x| Color(s.get(x, y).unwrap()).r() == 0));
        }
        for x in end + 2..120 {
            assert!((0..30).all(|y| Color(s.get(x, y).unwrap()).r() == 0));
        }
    }

    #[test]
    fn grid_drawing_places_cells_exactly() {
        let f = &MONO_REGULAR_13;
        let cell = f.cell_width();
        let mut s = Surface::filled(cell * 6, 20, Color::BLACK);
        s.canvas().draw_text_grid(f, 0, 14, "I I", Color::WHITE);
        let column_has_ink = |col: i32| (0..20).any(|y| Color(s.get(col, y).unwrap()).r() > 0);
        assert!((0..cell).any(column_has_ink), "first cell has ink");
        assert!((cell * 2..cell * 3).any(column_has_ink), "third cell has ink");
        assert!(!(cell * 3..cell * 6).any(column_has_ink), "nothing past the text");
    }

    #[test]
    fn draw_text_in_clips_and_aligns() {
        let f = &INTER_REGULAR_13;
        let mut s = Surface::filled(100, 30, Color::BLACK);
        let area = Rect::new(10, 5, 60, 20);
        s.canvas().draw_text_in(f, area, Align::Right, "A very long label that cannot fit", Color::WHITE);
        // No ink outside the rectangle.
        for y in 0..30 {
            for x in 0..100 {
                if !area.contains(Point::new(x, y)) {
                    assert_eq!(Color(s.get(x, y).unwrap()).r(), 0, "ink outside at ({x},{y})");
                }
            }
        }
        let ink: u32 = s.pixels().iter().map(|&p| Color(p).r() as u32).sum();
        assert!(ink > 500);
    }
}
