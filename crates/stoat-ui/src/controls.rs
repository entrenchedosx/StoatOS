//! Small application-owned control models, independent from the compositor.
use crate::ui::{
    theme::{Fonts, Theme, metrics, palette},
    widgets,
};
use alloc::string::String;
use alloc::vec::Vec;
use stoat_gfx::canvas::Canvas;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect};
use stoat_input::{Button as PointerButton, Key, KeyEvent, PointerEvent, PointerKind};
use stoat_util::field::Field;

pub fn label(canvas: &mut Canvas<'_>, rect: Rect, text: &str) {
    canvas.draw_text_in(Fonts::BODY, rect, Align::Left, text, palette::text());
}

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
    /// Handles a key without touching the clipboard. Returns whether the key
    /// was used (so the caller can pass unused keys on).
    pub fn on_key(&mut self, event: KeyEvent) -> bool {
        self.handle(event, false)
    }

    /// Like [`on_key`](Self::on_key), and also handles Ctrl+C, Ctrl+X and
    /// Ctrl+V through the system clipboard.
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
        if let Some((lo, hi)) = self.field.selection() {
            let face = Fonts::BODY;
            let x0 = rect.x + 10 + face.text_width(&self.field.text[..lo]);
            let x1 = rect.x + 10 + face.text_width(&self.field.text[..hi]);
            canvas.fill_rect(Rect::new(x0, rect.y + 6, (x1 - x0).min(rect.w - 20).max(0), rect.h - 12), theme.accent.with_alpha(70));
        }
        widgets::text_input(canvas, rect, &self.field.text, placeholder, self.focused.then_some(self.field.caret), self.focused, theme);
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
pub fn menu_item(canvas: &mut Canvas<'_>, rect: Rect, label: &str, shortcut: &str, selected: bool, theme: &Theme) {
    list_row(canvas, rect, label, selected, false, theme);
    canvas.draw_text_in(
        Fonts::SMALL,
        Rect::new(rect.x + rect.w / 2, rect.y, rect.w / 2 - 10, rect.h),
        Align::Right,
        shortcut,
        palette::text_dim(),
    );
}
/// A button's pointer state machine. The owner supplies the rectangle at each
/// event, so layout stays in the application.
#[derive(Clone, Debug)]
pub struct Button {
    pub label: String,
    pub kind: widgets::ButtonKind,
    pub enabled: bool,
    hover: bool,
    pressed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonEvent {
    /// Nothing visible changed.
    None,
    /// Hover or pressed state changed; repaint.
    Changed,
    /// The primary button was pressed and released over the button.
    Clicked,
}

impl Button {
    pub fn new(label: &str, kind: widgets::ButtonKind) -> Self {
        Self { label: String::from(label), kind, enabled: true, hover: false, pressed: false }
    }

    pub fn on_pointer(&mut self, rect: Rect, event: PointerEvent) -> ButtonEvent {
        let inside = self.enabled && rect.contains(Point::new(event.x, event.y));
        let (hover, pressed) = (self.hover, self.pressed);
        let mut clicked = false;
        match event.kind {
            PointerKind::Move => self.hover = inside,
            PointerKind::ButtonDown(PointerButton::Left) if inside => {
                self.hover = true;
                self.pressed = true;
            }
            PointerKind::ButtonUp(PointerButton::Left) => {
                clicked = self.pressed && inside;
                self.pressed = false;
                self.hover = inside;
            }
            _ => {}
        }
        if !self.enabled {
            self.pressed = false;
            self.hover = false;
        }
        if clicked {
            ButtonEvent::Clicked
        } else if (hover, pressed) != (self.hover, self.pressed) {
            ButtonEvent::Changed
        } else {
            ButtonEvent::None
        }
    }

    /// Drops hover/pressed state (pointer left the window or focus moved).
    pub fn cancel(&mut self) -> bool {
        let changed = self.hover || self.pressed;
        self.hover = false;
        self.pressed = false;
        changed
    }

    pub fn paint(&self, canvas: &mut Canvas<'_>, rect: Rect, theme: &Theme, focused: bool) {
        if self.enabled {
            let state = widgets::Interaction { hover: self.hover, pressed: self.pressed && self.hover, focused };
            widgets::button(canvas, rect, &self.label, self.kind, state, theme);
        } else {
            canvas.fill_rounded_rect(rect, metrics::RADIUS_MD, palette::surface());
            canvas.stroke_rounded_rect(rect, metrics::RADIUS_MD, 1, stoat_gfx::color::Color::WHITE.with_alpha(16));
            canvas.draw_text_in(Fonts::BODY_MEDIUM, rect, Align::Center, &self.label, palette::text_faint());
        }
    }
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

    pub fn on_key(&mut self, event: KeyEvent, count: usize, viewport_height: i32) -> ListEvent {
        if !event.pressed || count == 0 {
            return ListEvent::Ignored;
        }
        let page = (viewport_height / self.row_height).max(1) as usize;
        let current = self.selected;
        let target = match event.key {
            Key::Up => current.map_or(count - 1, |i| i.saturating_sub(1)),
            Key::Down => current.map_or(0, |i| (i + 1).min(count - 1)),
            Key::PageUp => current.map_or(0, |i| i.saturating_sub(page)),
            Key::PageDown => current.map_or(0, |i| (i + page).min(count - 1)),
            Key::Home => 0,
            Key::End => count - 1,
            Key::Enter | Key::KeypadEnter => return current.map_or(ListEvent::Ignored, ListEvent::Activated),
            _ => return ListEvent::Ignored,
        };
        self.select(target, count, viewport_height);
        if self.selected == current { ListEvent::Ignored } else { ListEvent::Changed }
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

    pub fn pointer_left(&mut self) -> bool {
        self.hover.take().is_some()
    }
}

/// One entry of a [`ContextMenu`].
#[derive(Clone, Debug)]
pub struct MenuItem {
    pub label: String,
    pub shortcut: String,
    pub enabled: bool,
    /// Draw a separator line above this entry.
    pub separator: bool,
}

impl MenuItem {
    pub fn new(label: &str, shortcut: &str) -> Self {
        Self { label: String::from(label), shortcut: String::from(shortcut), enabled: true, separator: false }
    }
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
    pub fn separated(mut self) -> Self {
        self.separator = true;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuEvent {
    /// Event not used by the menu (it is closed).
    Ignored,
    /// Highlight moved; repaint.
    Changed,
    /// An enabled entry was chosen; the menu has closed.
    Chosen(usize),
    /// The menu closed without a choice.
    Dismissed,
}

const MENU_ITEM_HEIGHT: i32 = metrics::MENU_ROW_H;
const MENU_SEPARATOR_HEIGHT: i32 = metrics::MENU_SEPARATOR_H;
const MENU_PADDING: i32 = metrics::MENU_PAD;
const MENU_MIN_WIDTH: i32 = metrics::MENU_MIN_W;

/// A popup menu anchored at a point and kept inside a bounding rectangle. It
/// is modal while open: the owner routes every pointer and key event to it
/// first and acts on [`MenuEvent::Chosen`].
#[derive(Clone, Debug, Default)]
pub struct ContextMenu {
    items: Vec<MenuItem>,
    rect: Rect,
    highlight: Option<usize>,
    open: bool,
}

impl ContextMenu {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// Opens the menu with its corner at `anchor`, flipping to stay inside
    /// `bounds` when it would overflow the right or bottom edge.
    pub fn open(&mut self, items: Vec<MenuItem>, anchor: Point, bounds: Rect) {
        let label_width = items.iter().map(|item| Fonts::BODY.text_width(&item.label)).max().unwrap_or(0);
        let shortcut_width = items.iter().map(|item| Fonts::SMALL.text_width(&item.shortcut)).max().unwrap_or(0);
        let gap = if shortcut_width > 0 { 28 } else { 0 };
        let width = (label_width + gap + shortcut_width + 2 * 12 + 2 * MENU_PADDING).max(MENU_MIN_WIDTH).min(bounds.w);
        let height = (items.iter().map(Self::item_height).sum::<i32>() + 2 * MENU_PADDING).min(bounds.h);
        let mut x = anchor.x;
        let mut y = anchor.y;
        if x + width > bounds.right() {
            x = anchor.x - width;
        }
        if y + height > bounds.bottom() {
            y = anchor.y - height;
        }
        x = x.clamp(bounds.x, (bounds.right() - width).max(bounds.x));
        y = y.clamp(bounds.y, (bounds.bottom() - height).max(bounds.y));
        self.rect = Rect::new(x, y, width, height);
        self.highlight = None;
        self.items = items;
        self.open = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.items.clear();
    }

    fn item_height(item: &MenuItem) -> i32 {
        MENU_ITEM_HEIGHT + if item.separator { MENU_SEPARATOR_HEIGHT } else { 0 }
    }

    /// Rectangle of the clickable part of item `index`.
    fn item_rect(&self, index: usize) -> Rect {
        let above: i32 = self.items[..index].iter().map(Self::item_height).sum();
        let separator = if self.items[index].separator { MENU_SEPARATOR_HEIGHT } else { 0 };
        Rect::new(
            self.rect.x + MENU_PADDING,
            self.rect.y + MENU_PADDING + above + separator,
            self.rect.w - 2 * MENU_PADDING,
            MENU_ITEM_HEIGHT,
        )
    }

    fn item_at(&self, p: Point) -> Option<usize> {
        (0..self.items.len()).find(|&i| self.item_rect(i).contains(p))
    }

    pub fn on_pointer(&mut self, event: PointerEvent) -> MenuEvent {
        if !self.open {
            return MenuEvent::Ignored;
        }
        let p = Point::new(event.x, event.y);
        match event.kind {
            PointerKind::Move => {
                let hover = self.item_at(p).filter(|&i| self.items[i].enabled);
                if hover == self.highlight {
                    MenuEvent::Ignored
                } else {
                    self.highlight = hover;
                    MenuEvent::Changed
                }
            }
            PointerKind::ButtonDown(_) if !self.rect.contains(p) => {
                self.close();
                MenuEvent::Dismissed
            }
            PointerKind::ButtonDown(PointerButton::Left) | PointerKind::ButtonUp(PointerButton::Left) => match self.item_at(p) {
                Some(index) if self.items[index].enabled => {
                    self.close();
                    MenuEvent::Chosen(index)
                }
                _ => MenuEvent::Ignored,
            },
            _ => MenuEvent::Ignored,
        }
    }

    pub fn on_key(&mut self, event: KeyEvent) -> MenuEvent {
        if !self.open || !event.pressed {
            return MenuEvent::Ignored;
        }
        let count = self.items.len();
        match event.key {
            Key::Escape => {
                self.close();
                MenuEvent::Dismissed
            }
            Key::Down | Key::Up if count > 0 => {
                let forward = event.key == Key::Down;
                self.highlight = (1..=count)
                    .map(|n| match (self.highlight, forward) {
                        (Some(i), true) => (i + n) % count,
                        (Some(i), false) => (i + count - n % count) % count,
                        (None, true) => n - 1,
                        (None, false) => count - n,
                    })
                    .find(|&i| self.items[i].enabled);
                MenuEvent::Changed
            }
            Key::Enter | Key::KeypadEnter => match self.highlight {
                Some(index) => {
                    self.close();
                    MenuEvent::Chosen(index)
                }
                None => MenuEvent::Ignored,
            },
            _ => MenuEvent::Ignored,
        }
    }

    pub fn paint(&self, canvas: &mut Canvas<'_>, theme: &Theme) {
        if !self.open {
            return;
        }
        // An application menu lives inside the application's own surface, where
        // there is no backdrop to sample: it is drawn as a dense glass tint with
        // the same shadow, rim and light as the desktop's menus.
        crate::ui::glass::shadow(canvas, self.rect, 12, crate::ui::glass::Material::Smoked, 200);
        canvas.fill_rounded_rect(self.rect, 12, palette::surface_raised());
        canvas.fill_rounded_rect(
            self.rect,
            12,
            stoat_gfx::canvas::Paint::Vertical(stoat_gfx::color::Color::WHITE.with_alpha(18), stoat_gfx::color::Color::WHITE.with_alpha(4)),
        );
        crate::ui::glass::light(canvas, self.rect, 12, crate::ui::glass::Material::Smoked, crate::ui::glass::Touch::default());
        for (index, item) in self.items.iter().enumerate() {
            let rect = self.item_rect(index);
            if item.separator {
                canvas.hline(rect.x + 8, rect.y - MENU_SEPARATOR_HEIGHT / 2, rect.w - 16, palette::border());
            }
            if item.enabled {
                menu_item(canvas, rect, &item.label, &item.shortcut, self.highlight == Some(index), theme);
            } else {
                canvas.draw_text_in(Fonts::BODY, rect.inset(8), Align::Left, &item.label, palette::text_faint());
            }
        }
    }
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
    use stoat_input::Modifiers;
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

    fn press(key: Key) -> KeyEvent {
        KeyEvent { key, character: None, pressed: true, repeat: false, modifiers: Modifiers::empty() }
    }
    fn pointer(kind: PointerKind, x: i32, y: i32) -> PointerEvent {
        PointerEvent { kind, x, y, buttons: stoat_input::Buttons::none() }
    }
    const LEFT: PointerButton = PointerButton::Left;

    #[test]
    fn list_keyboard_selection_scrolls_and_clamps() {
        let mut list = ListView::new(20);
        // 100 rows, viewport shows 5.
        assert_eq!(list.on_key(press(Key::Down), 100, 100), ListEvent::Changed);
        assert_eq!(list.selected, Some(0));
        for _ in 0..10 {
            list.on_key(press(Key::Down), 100, 100);
        }
        assert_eq!(list.selected, Some(10));
        assert!(list.scroll.offset + 100 >= 11 * 20, "selected row must be visible");
        assert_eq!(list.on_key(press(Key::End), 100, 100), ListEvent::Changed);
        assert_eq!(list.selected, Some(99));
        assert_eq!(list.scroll.offset, 100 * 20 - 100);
        assert_eq!(list.on_key(press(Key::Down), 100, 100), ListEvent::Ignored, "already at the last row");
        assert_eq!(list.on_key(press(Key::Home), 100, 100), ListEvent::Changed);
        assert_eq!((list.selected, list.scroll.offset), (Some(0), 0));
        assert_eq!(list.on_key(press(Key::PageDown), 100, 100), ListEvent::Changed);
        assert_eq!(list.selected, Some(5));
        assert_eq!(list.on_key(press(Key::Enter), 100, 100), ListEvent::Activated(5));
        assert_eq!(list.on_key(press(Key::Down), 0, 100), ListEvent::Ignored, "empty lists ignore navigation");
    }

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

    #[test]
    fn button_clicks_only_when_pressed_and_released_inside() {
        let rect = Rect::new(10, 10, 80, 30);
        let mut button = Button::new("OK", widgets::ButtonKind::Normal);
        assert_eq!(button.on_pointer(rect, pointer(PointerKind::Move, 20, 20)), ButtonEvent::Changed, "hover");
        assert_eq!(button.on_pointer(rect, pointer(PointerKind::ButtonDown(LEFT), 20, 20)), ButtonEvent::Changed);
        assert_eq!(button.on_pointer(rect, pointer(PointerKind::ButtonUp(LEFT), 20, 20)), ButtonEvent::Clicked);
        // Pressed inside, released outside: no click.
        button.on_pointer(rect, pointer(PointerKind::ButtonDown(LEFT), 20, 20));
        assert_ne!(button.on_pointer(rect, pointer(PointerKind::ButtonUp(LEFT), 200, 200)), ButtonEvent::Clicked);
        // Pressed outside, released inside: no click.
        button.on_pointer(rect, pointer(PointerKind::ButtonDown(LEFT), 200, 200));
        assert_ne!(button.on_pointer(rect, pointer(PointerKind::ButtonUp(LEFT), 20, 20)), ButtonEvent::Clicked);
        // The right button never clicks.
        button.on_pointer(rect, pointer(PointerKind::ButtonDown(PointerButton::Right), 20, 20));
        assert_ne!(button.on_pointer(rect, pointer(PointerKind::ButtonUp(PointerButton::Right), 20, 20)), ButtonEvent::Clicked);
    }

    #[test]
    fn disabled_button_never_reacts_and_cancel_clears_state() {
        let rect = Rect::new(0, 0, 50, 20);
        let mut button = Button::new("Delete", widgets::ButtonKind::Primary);
        button.on_pointer(rect, pointer(PointerKind::ButtonDown(LEFT), 5, 5));
        assert!(button.cancel(), "was pressed");
        assert!(!button.cancel(), "already idle");
        button.enabled = false;
        assert_eq!(button.on_pointer(rect, pointer(PointerKind::ButtonDown(LEFT), 5, 5)), ButtonEvent::None);
        assert_eq!(button.on_pointer(rect, pointer(PointerKind::ButtonUp(LEFT), 5, 5)), ButtonEvent::None);
    }

    fn menu_items() -> Vec<MenuItem> {
        alloc::vec![MenuItem::new("Open", "Enter"), MenuItem::new("Rename", "F2").disabled(), MenuItem::new("Delete", "Del").separated()]
    }

    #[test]
    fn context_menu_stays_inside_bounds() {
        let bounds = Rect::new(0, 0, 400, 300);
        let mut menu = ContextMenu::default();
        menu.open(menu_items(), Point::new(10, 10), bounds);
        assert_eq!((menu.rect().x, menu.rect().y), (10, 10));
        assert!(bounds.contains_rect(&menu.rect()));
        // Near the bottom-right corner the menu flips to the other side.
        menu.open(menu_items(), Point::new(395, 295), bounds);
        assert!(bounds.contains_rect(&menu.rect()), "{:?}", menu.rect());
        assert!(menu.rect().right() <= 395 && menu.rect().bottom() <= 295);
        // A bounding rectangle smaller than the menu still contains it.
        let tiny = Rect::new(0, 0, 100, 60);
        menu.open(menu_items(), Point::new(50, 30), tiny);
        assert!(tiny.contains_rect(&menu.rect()));
    }

    #[test]
    fn context_menu_pointer_choice_and_dismissal() {
        let bounds = Rect::new(0, 0, 600, 400);
        let mut menu = ContextMenu::default();
        menu.open(menu_items(), Point::new(100, 100), bounds);
        let first = menu.item_rect(0).center();
        let disabled = menu.item_rect(1).center();
        let third = menu.item_rect(2).center();
        assert_eq!(menu.on_pointer(pointer(PointerKind::Move, first.x, first.y)), MenuEvent::Changed);
        assert_eq!(menu.on_pointer(pointer(PointerKind::Move, first.x + 1, first.y)), MenuEvent::Ignored);
        assert_eq!(menu.on_pointer(pointer(PointerKind::ButtonUp(LEFT), disabled.x, disabled.y)), MenuEvent::Ignored);
        assert!(menu.is_open(), "disabled entries do not close the menu");
        assert_eq!(menu.on_pointer(pointer(PointerKind::ButtonUp(LEFT), third.x, third.y)), MenuEvent::Chosen(2));
        assert!(!menu.is_open());
        assert_eq!(menu.on_pointer(pointer(PointerKind::ButtonDown(LEFT), 0, 0)), MenuEvent::Ignored, "closed menus ignore input");
        menu.open(menu_items(), Point::new(100, 100), bounds);
        assert_eq!(menu.on_pointer(pointer(PointerKind::ButtonDown(PointerButton::Right), 500, 350)), MenuEvent::Dismissed);
        assert!(!menu.is_open());
    }

    #[test]
    fn context_menu_keyboard_skips_disabled_entries() {
        let mut menu = ContextMenu::default();
        menu.open(menu_items(), Point::new(0, 0), Rect::new(0, 0, 600, 400));
        assert_eq!(menu.on_key(press(Key::Enter)), MenuEvent::Ignored, "nothing highlighted yet");
        assert_eq!(menu.on_key(press(Key::Down)), MenuEvent::Changed);
        assert_eq!(menu.highlight, Some(0));
        menu.on_key(press(Key::Down));
        assert_eq!(menu.highlight, Some(2), "the disabled entry is skipped");
        menu.on_key(press(Key::Down));
        assert_eq!(menu.highlight, Some(0), "wraps around");
        menu.on_key(press(Key::Up));
        assert_eq!(menu.highlight, Some(2));
        assert_eq!(menu.on_key(press(Key::Enter)), MenuEvent::Chosen(2));
        menu.open(menu_items(), Point::new(0, 0), Rect::new(0, 0, 600, 400));
        assert_eq!(menu.on_key(press(Key::Escape)), MenuEvent::Dismissed);
        assert!(!menu.is_open());
    }
}
