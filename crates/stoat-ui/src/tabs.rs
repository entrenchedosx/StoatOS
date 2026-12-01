//! A tab strip: which tab is selected and how clicks and keys change it.
//! The application paints the page under the strip and owns what each tab shows.

use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect};
use stoat_input::{Button, Key, KeyEvent, PointerEvent, PointerKind};

use crate::ui::theme::{Fonts, Theme, palette};

/// Widest a single tab gets, in pixels.
const MAX_TAB_W: i32 = 168;
const MIN_TAB_W: i32 = 56;

#[derive(Clone, Debug)]
pub struct TabBar {
    labels: Vec<String>,
    selected: usize,
    hover: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabEvent {
    None,
    /// Hover changed; repaint.
    Changed,
    /// The selected tab is now this one.
    Selected(usize),
}

impl TabBar {
    pub fn new(labels: &[&str]) -> Self {
        Self { labels: labels.iter().map(|l| String::from(*l)).collect(), selected: 0, hover: None }
    }

    pub fn len(&self) -> usize {
        self.labels.len()
    }

    pub fn is_empty(&self) -> bool {
        self.labels.is_empty()
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn select(&mut self, index: usize) -> bool {
        if index < self.labels.len() && index != self.selected {
            self.selected = index;
            true
        } else {
            false
        }
    }

    /// Replaces the tabs, keeping the selection on the same index when it still exists.
    pub fn set_labels(&mut self, labels: &[&str]) {
        self.labels = labels.iter().map(|l| String::from(*l)).collect();
        self.selected = self.selected.min(self.labels.len().saturating_sub(1));
        self.hover = None;
    }

    /// One rectangle per tab, left to right inside `strip`. Tabs share the
    /// width equally up to [`MAX_TAB_W`] and never go below [`MIN_TAB_W`];
    /// tabs that do not fit are cut off at the strip's right edge.
    pub fn rects(&self, strip: Rect) -> Vec<Rect> {
        let count = self.labels.len().max(1) as i32;
        let width = (strip.w / count).clamp(MIN_TAB_W, MAX_TAB_W);
        (0..self.labels.len()).map(|i| Rect::new(strip.x + i as i32 * width, strip.y, width, strip.h)).collect()
    }

    fn tab_at(&self, strip: Rect, p: Point) -> Option<usize> {
        if !strip.contains(p) {
            return None;
        }
        self.rects(strip).iter().position(|r| r.contains(p))
    }

    /// Ctrl+Tab / Ctrl+Shift+Tab and Ctrl+PageDown / Ctrl+PageUp cycle through
    /// the tabs; with `focused`, Left and Right do too and Home and End jump.
    pub fn on_key(&mut self, ev: KeyEvent, focused: bool) -> TabEvent {
        if !ev.pressed || self.labels.is_empty() {
            return TabEvent::None;
        }
        let n = self.labels.len();
        let next = |i: usize| (i + 1) % n;
        let prev = |i: usize| (i + n - 1) % n;
        let target = match (ev.key, ev.modifiers.ctrl()) {
            (Key::Tab, true) if ev.modifiers.shift() => prev(self.selected),
            (Key::Tab, true) | (Key::PageDown, true) => next(self.selected),
            (Key::PageUp, true) => prev(self.selected),
            (Key::Right, false) if focused => (self.selected + 1).min(n - 1),
            (Key::Left, false) if focused => self.selected.saturating_sub(1),
            (Key::Home, false) if focused => 0,
            (Key::End, false) if focused => n - 1,
            _ => return TabEvent::None,
        };
        if self.select(target) { TabEvent::Selected(target) } else { TabEvent::None }
    }

    pub fn on_pointer(&mut self, strip: Rect, ev: PointerEvent) -> TabEvent {
        let p = Point::new(ev.x, ev.y);
        match ev.kind {
            PointerKind::Move => {
                let hover = self.tab_at(strip, p);
                if hover == self.hover {
                    TabEvent::None
                } else {
                    self.hover = hover;
                    TabEvent::Changed
                }
            }
            PointerKind::ButtonDown(Button::Left) => match self.tab_at(strip, p) {
                Some(i) if self.select(i) => TabEvent::Selected(i),
                _ => TabEvent::None,
            },
            _ => TabEvent::None,
        }
    }

    pub fn pointer_left(&mut self) -> bool {
        self.hover.take().is_some()
    }

    pub fn paint(&self, canvas: &mut Canvas<'_>, strip: Rect, theme: &Theme) {
        canvas.hline(strip.x, strip.bottom() - 1, strip.w, palette::border());
        for (i, rect) in self.rects(strip).into_iter().enumerate() {
            if rect.x >= strip.right() {
                break;
            }
            let selected = i == self.selected;
            if selected {
                canvas.fill_rect(Rect::new(rect.x, rect.y + 2, rect.w, rect.h - 2), palette::surface_raised());
                canvas.fill_rect(Rect::new(rect.x + 8, rect.bottom() - 3, rect.w - 16, 3), theme.accent);
            } else if self.hover == Some(i) {
                canvas.fill_rect(Rect::new(rect.x, rect.y + 2, rect.w, rect.h - 2), palette::surface_hover());
            }
            let color = if selected { palette::text() } else { palette::text_dim() };
            canvas.draw_text_in(Fonts::BODY, rect.inset_xy(10, 0), Align::Center, &self.labels[i], color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stoat_input::{Buttons, Modifiers};

    fn key(key: Key, modifiers: Modifiers) -> KeyEvent {
        KeyEvent { key, character: None, pressed: true, repeat: false, modifiers }
    }

    fn click(x: i32, y: i32) -> PointerEvent {
        PointerEvent { kind: PointerKind::ButtonDown(Button::Left), x, y, buttons: Buttons::default() }
    }

    #[test]
    fn clicks_select_the_tab_under_the_pointer() {
        let mut tabs = TabBar::new(&["One", "Two", "Three"]);
        let strip = Rect::new(10, 10, 450, 30);
        let rects = tabs.rects(strip);
        assert_eq!(rects.len(), 3);
        assert_eq!(rects[1].x, 10 + 150);
        assert_eq!(tabs.on_pointer(strip, click(rects[1].x + 5, 20)), TabEvent::Selected(1));
        assert_eq!(tabs.selected(), 1);
        assert_eq!(tabs.on_pointer(strip, click(rects[1].x + 5, 20)), TabEvent::None, "already selected");
        assert_eq!(tabs.on_pointer(strip, click(5, 20)), TabEvent::None, "outside the strip");
        assert_eq!(tabs.on_pointer(strip, click(rects[2].x + 1, 60)), TabEvent::None, "below the strip");
    }

    #[test]
    fn keyboard_cycles_and_wraps() {
        let mut tabs = TabBar::new(&["A", "B", "C"]);
        assert_eq!(tabs.on_key(key(Key::Tab, Modifiers::CTRL), false), TabEvent::Selected(1));
        assert_eq!(tabs.on_key(key(Key::PageDown, Modifiers::CTRL), false), TabEvent::Selected(2));
        assert_eq!(tabs.on_key(key(Key::Tab, Modifiers::CTRL), false), TabEvent::Selected(0), "wraps");
        let mut both = Modifiers::CTRL;
        both.insert(Modifiers::SHIFT);
        assert_eq!(tabs.on_key(key(Key::Tab, both), false), TabEvent::Selected(2), "Ctrl+Shift+Tab goes back");
        assert_eq!(tabs.on_key(key(Key::Left, Modifiers::empty()), false), TabEvent::None, "arrows need focus");
        assert_eq!(tabs.on_key(key(Key::Left, Modifiers::empty()), true), TabEvent::Selected(1));
        assert_eq!(tabs.on_key(key(Key::Home, Modifiers::empty()), true), TabEvent::Selected(0));
        assert_eq!(tabs.on_key(key(Key::End, Modifiers::empty()), true), TabEvent::Selected(2));
    }

    #[test]
    fn narrow_strips_keep_a_minimum_width_and_empty_bars_are_safe() {
        let tabs = TabBar::new(&["A", "B", "C", "D", "E", "F", "G", "H"]);
        let rects = tabs.rects(Rect::new(0, 0, 200, 24));
        assert!(rects.iter().all(|r| r.w == MIN_TAB_W));
        let mut empty = TabBar::new(&[]);
        assert!(empty.rects(Rect::new(0, 0, 100, 24)).is_empty());
        assert_eq!(empty.on_key(key(Key::Tab, Modifiers::CTRL), true), TabEvent::None);
        let mut one = TabBar::new(&["Only"]);
        assert_eq!(one.on_key(key(Key::Tab, Modifiers::CTRL), true), TabEvent::None);
        one.set_labels(&[]);
        assert_eq!(one.selected(), 0);
    }

    #[test]
    fn replacing_the_labels_keeps_the_selection_in_range() {
        let mut tabs = TabBar::new(&["A", "B", "C"]);
        tabs.select(2);
        tabs.set_labels(&["A", "B"]);
        assert_eq!(tabs.selected(), 1);
    }
}
