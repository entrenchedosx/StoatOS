//! Typed CSS values used by the cascade and layout.
//!
//! The engine never passes raw CSS strings past this module: lengths, colours
//! and display modes are parsed once and kept structured.

/// The CSS `display` values implemented by the engine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Display {
    #[default]
    Inline,
    Block,
    InlineBlock,
    None,
}

impl Display {
    pub fn parse(value: &str) -> Option<Display> {
        match value.to_ascii_lowercase().as_str() {
            "block" => Some(Display::Block),
            "inline" => Some(Display::Inline),
            "inline-block" => Some(Display::InlineBlock),
            "none" => Some(Display::None),
            _ => None,
        }
    }

    pub fn is_block_level(self) -> bool {
        matches!(self, Display::Block)
    }

    pub fn is_inline_level(self) -> bool {
        matches!(self, Display::Inline | Display::InlineBlock)
    }

    pub fn generates_box(self) -> bool {
        self != Display::None
    }
}

/// A CSS length. Percentages stay unresolved until layout has a containing
/// block; `em`/`rem` are resolved against computed font sizes during styling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    Auto,
    Px(f32),
    Em(f32),
    Rem(f32),
    Percent(f32),
}

impl Length {
    pub const ZERO: Length = Length::Px(0.0);

    pub fn is_auto(self) -> bool {
        matches!(self, Length::Auto)
    }

    /// Resolve against a containing-block size and the element's font size.
    ///
    /// `auto` and non-finite results return `None`.
    pub fn resolve(self, containing_block: f32, font_size: f32, root_font_size: f32) -> Option<f32> {
        let value = match self {
            Length::Auto => return None,
            Length::Px(value) => value,
            Length::Em(value) => value * font_size,
            Length::Rem(value) => value * root_font_size,
            Length::Percent(value) => value / 100.0 * containing_block,
        };
        if value.is_finite() {
            Some(value)
        } else {
            None
        }
    }

    /// Resolve font-relative units to CSS pixels, leaving percentages alone.
    pub fn to_px(self, font_size: f32, root_font_size: f32) -> Length {
        match self {
            Length::Em(value) => Length::Px(value * font_size),
            Length::Rem(value) => Length::Px(value * root_font_size),
            other => other,
        }
    }

    /// Resolve a declared `font-size`.
    pub fn resolve_font_size(self, parent_font_size: f32, root_font_size: f32) -> Option<f32> {
        let value = match self {
            Length::Auto => return None,
            Length::Px(value) => value,
            Length::Em(value) => parent_font_size * value,
            Length::Rem(value) => root_font_size * value,
            Length::Percent(value) => parent_font_size * value / 100.0,
        };
        if value.is_finite() {
            Some(value.clamp(0.0, 512.0))
        } else {
            None
        }
    }
}

/// One length per side.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LengthEdges {
    pub top: Option<Length>,
    pub right: Option<Length>,
    pub bottom: Option<Length>,
    pub left: Option<Length>,
}

impl LengthEdges {
    pub fn zero() -> Self {
        LengthEdges { top: Some(Length::ZERO), right: Some(Length::ZERO), bottom: Some(Length::ZERO), left: Some(Length::ZERO) }
    }

    pub fn uniform(length: Length) -> Self {
        LengthEdges { top: Some(length), right: Some(length), bottom: Some(length), left: Some(length) }
    }

    pub fn is_empty(&self) -> bool {
        self.top.is_none() && self.right.is_none() && self.bottom.is_none() && self.left.is_none()
    }
}

/// Text decoration flags supported by the renderer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextDecoration {
    #[default]
    None,
    Underline,
}

impl TextDecoration {
    pub fn parse(value: &str) -> Option<TextDecoration> {
        match value.to_ascii_lowercase().as_str() {
            "none" => Some(TextDecoration::None),
            "underline" => Some(TextDecoration::Underline),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_lengths() {
        assert_eq!(Length::Px(12.0).resolve(100.0, 16.0, 16.0), Some(12.0));
        assert_eq!(Length::Em(2.0).resolve(100.0, 16.0, 16.0), Some(32.0));
        assert_eq!(Length::Rem(1.5).resolve(100.0, 16.0, 20.0), Some(30.0));
        assert_eq!(Length::Percent(50.0).resolve(300.0, 16.0, 16.0), Some(150.0));
        assert_eq!(Length::Auto.resolve(300.0, 16.0, 16.0), None);
        assert_eq!(Length::Px(f32::NAN).resolve(1.0, 1.0, 1.0), None);
    }

    #[test]
    fn font_size_resolution() {
        assert_eq!(Length::Em(2.0).resolve_font_size(16.0, 16.0), Some(32.0));
        assert_eq!(Length::Percent(150.0).resolve_font_size(16.0, 16.0), Some(24.0));
        assert_eq!(Length::Rem(2.0).resolve_font_size(10.0, 16.0), Some(32.0));
    }

    #[test]
    fn display_keywords() {
        assert_eq!(Display::parse("BLOCK"), Some(Display::Block));
        assert_eq!(Display::parse("inline-block"), Some(Display::InlineBlock));
        assert_eq!(Display::parse("flex"), None);
    }
}
