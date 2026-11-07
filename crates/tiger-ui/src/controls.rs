//! Small application-owned control models, independent from the compositor.
use crate::ui::{
    theme::{Fonts, Theme, palette},
    widgets,
};
use alloc::string::String;
use tiger_gfx::canvas::Canvas;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect};
use tiger_input::{Key, KeyEvent};

pub fn label(canvas: &mut Canvas<'_>, rect: Rect, text: &str) {
    canvas.draw_text_in(Fonts::BODY, rect, Align::Left, text, palette::TEXT);
}

/// UTF-8-safe single-line field model; callers own focus and selection policy.
#[derive(Clone, Debug, Default)]
pub struct TextField {
    pub text: String,
    pub caret: usize,
    pub focused: bool,
}
impl TextField {
    pub fn on_key(&mut self, event: KeyEvent) -> bool {
        if !self.focused || !event.pressed {
            return false;
        }
        self.caret = self.caret.min(self.text.len());
        while !self.text.is_char_boundary(self.caret) {
            self.caret -= 1;
        }
        match event.key {
            Key::Home => self.caret = 0,
            Key::End => self.caret = self.text.len(),
            Key::Left => {
                if self.caret > 0 {
                    self.caret = self.text[..self.caret].char_indices().next_back().map_or(0, |(i, _)| i);
                }
            }
            Key::Right => {
                if self.caret < self.text.len() {
                    self.caret += self.text[self.caret..].chars().next().unwrap().len_utf8();
                }
            }
            Key::Backspace => {
                if self.caret > 0 {
                    let start = self.text[..self.caret].char_indices().next_back().map_or(0, |(i, _)| i);
                    self.text.drain(start..self.caret);
                    self.caret = start;
                }
            }
            Key::Delete => {
                if self.caret < self.text.len() {
                    let end = self.caret + self.text[self.caret..].chars().next().unwrap().len_utf8();
                    self.text.drain(self.caret..end);
                }
            }
            _ => {
                if event.modifiers.ctrl() || event.modifiers.alt() {
                    return false;
                }
                if let Some(ch) = event.character.filter(|ch| !ch.is_control()) {
                    self.text.insert(self.caret, ch);
                    self.caret += ch.len_utf8();
                } else {
                    return false;
                }
            }
        }
        true
    }
    pub fn paint(&self, canvas: &mut Canvas<'_>, rect: Rect, placeholder: &str, theme: &Theme) {
        widgets::text_input(canvas, rect, &self.text, placeholder, self.focused.then_some(self.caret), self.focused, theme);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scroll {
    pub offset: i32,
}
impl Scroll {
    pub fn clamp(&mut self, content: i32, viewport: i32) {
        self.offset = self.offset.clamp(0, (content - viewport).max(0));
    }
    pub fn wheel(&mut self, notches: i32, row_height: i32, content: i32, viewport: i32) {
        self.offset = self.offset.saturating_sub(notches.saturating_mul(row_height).saturating_mul(3));
        self.clamp(content, viewport);
    }
    pub fn visible_rows(&self, row_height: i32, viewport: i32, count: usize) -> core::ops::Range<usize> {
        let height = row_height.max(1);
        let start = (self.offset.max(0) / height) as usize;
        start.min(count)..((self.offset.saturating_add(viewport.max(0)) / height) as usize + 1).min(count)
    }
}

/// Shared row renderer for lists and menus; keyboard selection remains app state.
pub fn list_row(canvas: &mut Canvas<'_>, rect: Rect, text: &str, selected: bool, hover: bool, theme: &Theme) {
    if selected {
        canvas.fill_rounded_rect(rect, 4, theme.accent.with_alpha(40));
    } else if hover {
        canvas.fill_rounded_rect(rect, 4, palette::SURFACE_HOVER);
    }
    canvas.draw_text_in(Fonts::BODY, rect.inset(8), Align::Left, text, palette::TEXT);
}
pub fn menu_item(canvas: &mut Canvas<'_>, rect: Rect, label: &str, shortcut: &str, selected: bool, theme: &Theme) {
    list_row(canvas, rect, label, selected, false, theme);
    canvas.draw_text_in(
        Fonts::SMALL,
        Rect::new(rect.x + rect.w / 2, rect.y, rect.w / 2 - 10, rect.h),
        Align::Right,
        shortcut,
        palette::TEXT_DIM,
    );
}
/// Common toolbar/content/footer layout, clipped by each application's Canvas.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub toolbar: Rect,
    pub content: Rect,
    pub footer: Rect,
}
impl Layout {
    pub fn vertical(bounds: Rect, toolbar_height: i32, footer_height: i32) -> Self {
        let top = toolbar_height.clamp(0, bounds.h);
        let bottom = footer_height.clamp(0, bounds.h - top);
        Self {
            toolbar: Rect::new(bounds.x, bounds.y, bounds.w, top),
            content: Rect::new(bounds.x, bounds.y + top, bounds.w, bounds.h - top - bottom),
            footer: Rect::new(bounds.x, bounds.bottom() - bottom, bounds.w, bottom),
        }
    }
    pub fn content_origin(&self) -> Point {
        self.content.origin()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiger_input::Modifiers;
    fn key(key: Key, ch: Option<char>) -> KeyEvent {
        KeyEvent { key, character: ch, pressed: true, repeat: false, modifiers: Modifiers::empty() }
    }
    #[test]
    fn field_edits_unicode_boundaries() {
        let mut f = TextField { focused: true, ..Default::default() };
        f.on_key(key(Key::E, Some('é')));
        f.on_key(key(Key::A, Some('a')));
        f.on_key(key(Key::Left, None));
        f.on_key(key(Key::Backspace, None));
        assert_eq!(f.text, "a");
        assert_eq!(f.caret, 0);
        f.on_key(key(Key::Delete, None));
        assert!(f.text.is_empty());
    }
    #[test]
    fn scroll_and_layout_clamp() {
        let mut scroll = Scroll::default();
        scroll.wheel(-i32::MAX, 24, 1000, 200);
        assert_eq!(scroll.offset, 800);
        let l = Layout::vertical(Rect::new(0, 0, 30, 20), 50, 30);
        assert_eq!(l.content.h, 0);
        assert_eq!(l.toolbar.h, 20);
        assert_eq!(l.footer.h, 0);
    }
}
