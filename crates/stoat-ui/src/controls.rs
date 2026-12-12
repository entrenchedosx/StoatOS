//! Small application-owned control models, independent from the compositor.
use crate::ui::theme::{Fonts, Theme, metrics, palette};
use crate::ui::widgets;
use stoat_gfx::canvas::Canvas;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect};
use stoat_input::{Button as PointerButton, Key, KeyEvent, PointerEvent, PointerKind};
use stoat_util::field::Field;

/// A single-line text field: UTF-8 text with a caret, selection, word
/// movement and clipboard shortcuts. The editing lives in
/// [`stoat_util::field::Field`] (shared with the system applications and unit
/// tested there); this adds keyboard handling, the system clipboard and
/// painting. `text`, `caret` and `anchor` are reachable through `Deref`.
#[derive(Clone, Debug, Default)]
pub struct TextField {
    pub field: Field,
    pub focused: bool,
}

impl core::ops::Deref for TextField {
    type Target = Field;
    fn deref(&self) -> &Field {
        &self.field
    }
}

impl core::ops::DerefMut for TextField {
    fn deref_mut(&mut self) -> &mut Field {
        &mut self.field
    }
}

impl TextField {
    /// Handles a key, including Ctrl+C, Ctrl+X and Ctrl+V through the system
    /// clipboard. Returns whether the key was used (so the caller can pass
    /// unused keys on).
    pub fn on_key_clip(&mut self, event: KeyEvent) -> bool {
        self.handle(event, true)
    }

    fn handle(&mut self, event: KeyEvent, clipboard: bool) -> bool {
        if !self.focused || !event.pressed {
            return false;
        }
        let extend = event.modifiers.shift();
        if event.modifiers.ctrl() {
            match event.key {
                Key::A => self.field.select_all(),
                Key::Left => self.field.word_left(extend),
                Key::Right => self.field.word_right(extend),
                Key::Backspace => {
                    self.field.word_left(true);
                    self.field.delete_selection();
                }
                Key::C if clipboard => {
                    if let Some(text) = self.field.selected_text() {
                        crate::clip_set(text);
                    }
                }
                Key::X if clipboard => {
                    if let Some(text) = self.field.cut() {
                        crate::clip_set(&text);
                    }
                }
                Key::V if clipboard => {
                    let mut buffer = [0u8; 1024];
                    {
                        let n = crate::clip_get(&mut buffer).min(buffer.len());
                        // A clipboard cut in the middle of a character is trimmed, never trusted.
                        let text = match core::str::from_utf8(&buffer[..n]) {
                            Ok(text) => text,
                            Err(error) => core::str::from_utf8(&buffer[..error.valid_up_to()]).unwrap_or(""),
                        };
                        self.field.insert_str(text);
                    }
                }
                _ => return false,
            }
            return true;
        }
        match event.key {
            Key::Home => self.field.home(extend),
            Key::End => self.field.end(extend),
            Key::Left => self.field.left(extend),
            Key::Right => self.field.right(extend),
            Key::Backspace => self.field.backspace(),
            Key::Delete => self.field.delete(),
            _ => {
                if event.modifiers.alt() {
                    return false;
                }
                match event.character.filter(|ch| !ch.is_control()) {
                    Some(ch) => self.field.insert_char(ch),
                    None => return false,
                }
            }
        }
        true
    }

    pub fn paint(&self, canvas: &mut Canvas<'_>, rect: Rect, placeholder: &str, theme: &Theme) {
        let selection = self.focused.then(|| self.field.selection()).flatten();
        widgets::text_input(
            canvas,
            rect,
            &self.field.text,
            placeholder,
            self.focused.then_some(self.field.caret),
            selection,
            self.focused,
            theme,
        );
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
        canvas.fill_rounded_rect(rect, metrics::RADIUS_MD, theme.accent.with_alpha(62));
        canvas.stroke_rounded_rect(rect, metrics::RADIUS_MD, 1, stoat_gfx::color::Color::WHITE.with_alpha(26));
    } else if hover {
        canvas.fill_rounded_rect(rect, metrics::RADIUS_MD, stoat_gfx::color::Color::WHITE.with_alpha(18));
    }
    canvas.draw_text_in(Fonts::BODY, rect.inset(metrics::SPACE_2), Align::Left, text, palette::text());
}
/// Selection, hover, scrolling and hit testing for a vertical list of
/// equal-height rows. The application paints the rows (see [`list_row`]) and
/// owns the data; the model only maps events to row indices.
#[derive(Clone, Debug)]
pub struct ListView {
    pub row_height: i32,
    pub selected: Option<usize>,
    pub hover: Option<usize>,
    pub scroll: Scroll,
    last_click: Option<(usize, u64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListEvent {
    /// Event not used by the list.
    Ignored,
    /// Selection, hover or scroll position changed; repaint.
    Changed,
    /// Enter pressed, or a row double-clicked.
    Activated(usize),
}

/// Two clicks on one row within this many milliseconds activate it.
const DOUBLE_CLICK_MS: u64 = 450;

impl ListView {
    pub fn new(row_height: i32) -> Self {
        Self { row_height: row_height.max(1), selected: None, hover: None, scroll: Scroll::default(), last_click: None }
    }

    fn content(&self, count: usize) -> i32 {
        (count as i32).saturating_mul(self.row_height)
    }

    /// Re-clamps selection and scroll after the data or viewport changed.
    pub fn clamp(&mut self, count: usize, viewport_height: i32) {
        if self.selected.is_some_and(|i| i >= count) {
            self.selected = count.checked_sub(1);
        }
        if self.hover.is_some_and(|i| i >= count) {
            self.hover = None;
        }
        self.scroll.clamp(self.content(count), viewport_height);
    }

    pub fn row_at(&self, viewport: Rect, p: Point, count: usize) -> Option<usize> {
        if !viewport.contains(p) {
            return None;
        }
        let index = (p.y - viewport.y + self.scroll.offset) / self.row_height;
        (index >= 0 && (index as usize) < count).then_some(index as usize)
    }

    /// Rectangle of row `index` inside `viewport`; it can lie partly or fully
    /// outside the viewport, so paint it through a clipped canvas.
    pub fn row_rect(&self, viewport: Rect, index: usize) -> Rect {
        Rect::new(viewport.x, viewport.y + index as i32 * self.row_height - self.scroll.offset, viewport.w, self.row_height)
    }

    pub fn visible_rows(&self, count: usize, viewport_height: i32) -> core::ops::Range<usize> {
        self.scroll.visible_rows(self.row_height, viewport_height, count)
    }

    pub fn select(&mut self, index: usize, count: usize, viewport_height: i32) {
        if index < count {
            self.selected = Some(index);
            self.ensure_visible(index, count, viewport_height);
        }
    }

    pub fn ensure_visible(&mut self, index: usize, count: usize, viewport_height: i32) {
        let top = index as i32 * self.row_height;
        if top < self.scroll.offset {
            self.scroll.offset = top;
        } else if top + self.row_height > self.scroll.offset + viewport_height {
            self.scroll.offset = top + self.row_height - viewport_height;
        }
        self.scroll.clamp(self.content(count), viewport_height);
    }

    pub fn on_pointer(&mut self, viewport: Rect, event: PointerEvent, count: usize, now_ms: u64) -> ListEvent {
        let p = Point::new(event.x, event.y);
        match event.kind {
            PointerKind::Move => {
                let hover = self.row_at(viewport, p, count);
                if hover == self.hover {
                    ListEvent::Ignored
                } else {
                    self.hover = hover;
                    ListEvent::Changed
                }
            }
            PointerKind::ButtonDown(PointerButton::Left) => {
                let Some(index) = self.row_at(viewport, p, count) else { return ListEvent::Ignored };
                let double = self.last_click.is_some_and(|(row, at)| row == index && now_ms.saturating_sub(at) <= DOUBLE_CLICK_MS);
                self.last_click = if double { None } else { Some((index, now_ms)) };
                self.select(index, count, viewport.h);
                if double { ListEvent::Activated(index) } else { ListEvent::Changed }
            }
            PointerKind::Scroll(notches) if viewport.contains(p) => {
                let before = self.scroll.offset;
                self.scroll.wheel(notches, self.row_height, self.content(count), viewport.h);
                if self.scroll.offset == before { ListEvent::Ignored } else { ListEvent::Changed }
            }
            _ => ListEvent::Ignored,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stoat_input::Modifiers;
    fn key(key: Key, ch: Option<char>) -> KeyEvent {
        KeyEvent { key, character: ch, pressed: true, repeat: false, modifiers: Modifiers::empty() }
    }
    #[test]
    fn field_edits_unicode_boundaries() {
        let mut f = TextField { focused: true, ..Default::default() };
        f.on_key_clip(key(Key::E, Some('é')));
        f.on_key_clip(key(Key::A, Some('a')));
        f.on_key_clip(key(Key::Left, None));
        f.on_key_clip(key(Key::Backspace, None));
        assert_eq!(f.text, "a");
        assert_eq!(f.caret, 0);
        f.on_key_clip(key(Key::Delete, None));
        assert!(f.text.is_empty());
    }
    #[test]
    fn scroll_and_layout_clamp() {
        let mut scroll = Scroll::default();
        scroll.wheel(-i32::MAX, 24, 1000, 200);
        assert_eq!(scroll.offset, 800);
    }

    fn pointer(kind: PointerKind, x: i32, y: i32) -> PointerEvent {
        PointerEvent { kind, x, y, buttons: stoat_input::Buttons::none() }
    }
    const LEFT: PointerButton = PointerButton::Left;

    #[test]
    fn list_shrinking_data_reclamps_selection_and_scroll() {
        let mut list = ListView::new(20);
        list.select(50, 100, 100);
        list.hover = Some(60);
        list.clamp(10, 100);
        assert_eq!(list.selected, Some(9));
        assert_eq!(list.hover, None);
        assert_eq!(list.scroll.offset, 100);
        list.clamp(0, 100);
        assert_eq!(list.selected, None);
        assert_eq!(list.scroll.offset, 0);
    }

    #[test]
    fn list_pointer_hit_testing_follows_scroll() {
        let mut list = ListView::new(20);
        let view = Rect::new(10, 30, 200, 100);
        list.scroll.offset = 40;
        assert_eq!(list.row_at(view, Point::new(15, 30), 50), Some(2));
        assert_eq!(list.row_at(view, Point::new(15, 129), 50), Some(6));
        assert_eq!(list.row_at(view, Point::new(15, 130), 50), None, "below the viewport");
        assert_eq!(list.row_at(view, Point::new(9, 50), 50), None, "left of the viewport");
        assert_eq!(list.row_at(view, Point::new(15, 50), 3), None, "past the last row");
        assert_eq!(list.row_rect(view, 2).y, 30);
        assert_eq!(list.on_pointer(view, pointer(PointerKind::ButtonDown(LEFT), 20, 50), 50, 1000), ListEvent::Changed);
        assert_eq!(list.selected, Some(3));
        assert_eq!(list.on_pointer(view, pointer(PointerKind::Move, 20, 70), 50, 1010), ListEvent::Changed);
        assert_eq!(list.hover, Some(4));
        assert_eq!(list.on_pointer(view, pointer(PointerKind::Move, 21, 71), 50, 1020), ListEvent::Ignored);
    }

    #[test]
    fn list_double_click_needs_same_row_and_time() {
        let mut list = ListView::new(20);
        let view = Rect::new(0, 0, 100, 100);
        let click = |list: &mut ListView, y, at| list.on_pointer(view, pointer(PointerKind::ButtonDown(LEFT), 5, y), 10, at);
        assert_eq!(click(&mut list, 5, 1000), ListEvent::Changed);
        assert_eq!(click(&mut list, 45, 1100), ListEvent::Changed, "different row");
        assert_eq!(click(&mut list, 45, 1200), ListEvent::Activated(2));
        assert_eq!(click(&mut list, 45, 1250), ListEvent::Changed, "a third click starts over");
        assert_eq!(click(&mut list, 45, 1250 + 451), ListEvent::Changed, "too slow");
    }

    #[test]
    fn list_wheel_scroll_is_bounded() {
        let mut list = ListView::new(20);
        let view = Rect::new(0, 0, 100, 100);
        assert_eq!(list.on_pointer(view, pointer(PointerKind::Scroll(1), 5, 5), 100, 0), ListEvent::Ignored, "already at the top");
        assert_eq!(list.on_pointer(view, pointer(PointerKind::Scroll(-1), 5, 5), 100, 0), ListEvent::Changed);
        assert_eq!(list.scroll.offset, 60);
        for _ in 0..100 {
            list.on_pointer(view, pointer(PointerKind::Scroll(-1), 5, 5), 100, 0);
        }
        assert_eq!(list.scroll.offset, 100 * 20 - 100);
        assert_eq!(list.on_pointer(view, pointer(PointerKind::Scroll(-1), 500, 5), 100, 0), ListEvent::Ignored, "outside the view");
    }
}
