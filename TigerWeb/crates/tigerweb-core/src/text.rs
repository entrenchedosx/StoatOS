//! Text measurement abstraction shared by layout and rendering.
//!
//! Layout never depends on a concrete font backend: it measures through this
//! trait. The host renderer supplies its bitmap font today; a TigerOS TTF
//! rasteriser or a font service can implement the same trait later without
//! touching layout code.

/// Measures glyph advances and vertical metrics for a font size in CSS pixels.
pub trait TextMeasurer {
    /// Horizontal advance of `ch` at `font_size`.
    ///
    /// Must be non-negative and finite. Layout validates this defensively.
    fn advance(&self, ch: char, font_size: f32) -> f32;

    /// Total line box height (ascent + descent + leading) at `font_size`.
    fn line_height(&self, font_size: f32) -> f32;

    /// Distance from the top of the line box to the text baseline.
    fn ascent(&self, font_size: f32) -> f32;

    /// Whether the font is fixed-pitch (used only as a hint for tests/tools).
    fn is_monospace(&self) -> bool {
        true
    }
}

/// A simple measurer with fixed advances, useful for deterministic tests.
///
/// Not used by the real renderer; it exists so layout tests can assert exact
/// geometry without depending on font rasterisation.
#[derive(Clone, Copy, Debug)]
pub struct FixedMeasure {
    pub advance_per_char: f32,
    pub line_height: f32,
    pub ascent: f32,
}

impl FixedMeasure {
    pub const fn new(advance_per_char: f32, line_height: f32, ascent: f32) -> Self {
        FixedMeasure { advance_per_char, line_height, ascent }
    }
}

impl Default for FixedMeasure {
    fn default() -> Self {
        FixedMeasure::new(8.0, 16.0, 12.0)
    }
}

impl TextMeasurer for FixedMeasure {
    fn advance(&self, _ch: char, _font_size: f32) -> f32 {
        self.advance_per_char
    }

    fn line_height(&self, _font_size: f32) -> f32 {
        self.line_height
    }

    fn ascent(&self, _font_size: f32) -> f32 {
        self.ascent
    }
}
