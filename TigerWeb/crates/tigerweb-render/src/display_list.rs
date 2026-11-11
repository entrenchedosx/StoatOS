//! Backend-independent draw commands.

use std::sync::Arc;

use tigerweb_core::{Color, ImageData, Rect};
use tigerweb_css::TextDecoration;

/// One drawing operation, in CSS pixels, in paint order.
#[derive(Clone, Debug, PartialEq)]
pub enum DisplayCommand {
    /// Fill an axis-aligned rectangle (backgrounds, rules, underlines).
    FillRect { rect: Rect, color: Color },
    /// Draw a single line of text. The baseline is derived from the font's
    /// ascent and the line box top (`rect.y`).
    DrawText { rect: Rect, text: String, color: Color, font_size: f32, decoration: TextDecoration },
    /// Draw a decoded image into `rect`, scaling with nearest-neighbour sampling.
    DrawImage { rect: Rect, image: Arc<ImageData> },
    /// Intersect the clip region with `rect`.
    PushClip { rect: Rect },
    /// Restore the previous clip region.
    PopClip,
}

/// An ordered list of draw commands plus the canvas colour.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayList {
    pub background: Color,
    pub commands: Vec<DisplayCommand>,
}

impl Default for DisplayList {
    fn default() -> Self {
        DisplayList { background: Color::WHITE, commands: Vec::new() }
    }
}

impl DisplayList {
    pub fn new(background: Color) -> Self {
        DisplayList { background, commands: Vec::new() }
    }

    pub fn push(&mut self, command: DisplayCommand) {
        self.commands.push(command);
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub fn clear(&mut self) {
        self.commands.clear();
    }

    /// Number of fill commands (used by tests and diagnostics).
    pub fn fill_count(&self) -> usize {
        self.commands.iter().filter(|command| matches!(command, DisplayCommand::FillRect { .. })).count()
    }

    /// Number of text commands.
    pub fn text_count(&self) -> usize {
        self.commands.iter().filter(|command| matches!(command, DisplayCommand::DrawText { .. })).count()
    }

    /// Number of image commands.
    pub fn image_count(&self) -> usize {
        self.commands.iter().filter(|command| matches!(command, DisplayCommand::DrawImage { .. })).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_command_kinds() {
        let mut list = DisplayList::new(Color::WHITE);
        list.push(DisplayCommand::FillRect { rect: Rect::new(0.0, 0.0, 10.0, 10.0), color: Color::BLACK });
        list.push(DisplayCommand::DrawText {
            rect: Rect::new(0.0, 0.0, 10.0, 10.0),
            text: "x".into(),
            color: Color::BLACK,
            font_size: 16.0,
            decoration: TextDecoration::None,
        });
        list.push(DisplayCommand::PushClip { rect: Rect::new(0.0, 0.0, 5.0, 5.0) });
        assert_eq!(list.fill_count(), 1);
        assert_eq!(list.text_count(), 1);
        assert_eq!(list.len(), 3);
    }
}
