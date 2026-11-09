//! Reusable popup context menu shared by the desktop shell and kernel apps.
//!
//! A menu is modal while open: its owner routes pointer and key events to it
//! first and performs the action named by [`MenuEvent::Chosen`]. The widget
//! itself owns no operating-system state, so the same implementation is used
//! for desktop, taskbar and file-manager menus.

use alloc::vec::Vec;

use tiger_gfx::canvas::Canvas;
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect};
use tiger_input::{Button, Key, KeyEvent, PointerEvent, PointerKind};

use crate::ui::glass::{self, Material};
use crate::ui::theme::{Fonts, Theme, palette};

const ITEM_H: i32 = 28;
const SEP_H: i32 = 9;
const PAD: i32 = 4;
const MIN_W: i32 = 168;

/// One entry of a [`ContextMenu`].
#[derive(Clone, Copy, Debug)]
pub struct MenuItem {
    pub label: &'static str,
    pub shortcut: &'static str,
    pub enabled: bool,
    /// Draw a separator line above this entry.
    pub separator: bool,
}

impl MenuItem {
    pub fn new(label: &'static str, shortcut: &'static str) -> Self {
        Self { label, shortcut, enabled: true, separator: false }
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
    /// The menu is closed or the event does not concern it.
    Ignored,
    /// The highlighted entry changed; repaint the menu.
    Changed,
    /// An enabled entry was chosen. The menu is already closed, so the action
    /// can only run once.
    Chosen(usize),
    /// The menu was dismissed without a choice.
    Dismissed,
}

/// A popup menu anchored at a point and kept inside a bounding rectangle.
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

    /// Index currently highlighted by hover or keyboard navigation.
    pub fn highlighted(&self) -> Option<usize> {
        self.highlight
    }

    /// Screen rectangle of the menu, valid while open (and immediately after
    /// closing, so the owner can damage the vacated area).
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// Opens the menu with its corner at `anchor`, flipping or clamping it to
    /// stay inside `bounds` near the right and bottom edges.
    pub fn open(&mut self, items: Vec<MenuItem>, anchor: Point, bounds: Rect) {
        let label_width = items.iter().map(|item| Fonts::BODY.text_width(item.label)).max().unwrap_or(0);
        let shortcut_width = items.iter().map(|item| Fonts::SMALL.text_width(item.shortcut)).max().unwrap_or(0);
        let gap = if shortcut_width > 0 { 28 } else { 0 };
        let width = (label_width + gap + shortcut_width + 2 * 12 + 2 * PAD).max(MIN_W).min(bounds.w);
        let height = (items.iter().map(Self::item_height).sum::<i32>() + 2 * PAD).min(bounds.h);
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
        self.highlight = None;
    }

    fn item_height(item: &MenuItem) -> i32 {
        ITEM_H + if item.separator { SEP_H } else { 0 }
    }

    /// Clickable part of item `index`, excluding its separator.
    fn item_rect(&self, index: usize) -> Rect {
        let above: i32 = self.items[..index].iter().map(Self::item_height).sum();
        let separator = if self.items[index].separator { SEP_H } else { 0 };
        Rect::new(self.rect.x + PAD, self.rect.y + PAD + above + separator, self.rect.w - 2 * PAD, ITEM_H)
    }

    fn item_at(&self, p: Point) -> Option<usize> {
        (0..self.items.len()).find(|&i| self.item_rect(i).contains(p))
    }

    fn next_enabled(&self, from: Option<usize>, forward: bool) -> Option<usize> {
        let n = self.items.len();
        if n == 0 {
            return None;
        }
        let start = match from {
            Some(i) => i,
            None if forward => n - 1,
            None => 0,
        };
        for step in 1..=n {
            let i = if forward { (start + step) % n } else { (start + n - step) % n };
            if self.items[i].enabled {
                return Some(i);
            }
        }
        None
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
            // Any press outside dismisses the menu. The press is consumed so a
            // click meant to close a menu never also activates what is beneath.
            PointerKind::ButtonDown(_) if !self.rect.contains(p) => {
                self.close();
                MenuEvent::Dismissed
            }
            PointerKind::ButtonDown(Button::Left) | PointerKind::ButtonUp(Button::Left) => match self.item_at(p) {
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
        match event.key {
            Key::Escape => {
                self.close();
                MenuEvent::Dismissed
            }
            Key::Down | Key::Up => {
                let next = self.next_enabled(self.highlight, event.key == Key::Down);
                if next != self.highlight {
                    self.highlight = next;
                    MenuEvent::Changed
                } else {
                    MenuEvent::Ignored
                }
            }
            Key::Enter | Key::KeypadEnter => match self.highlight {
                Some(index) if self.items[index].enabled => {
                    self.close();
                    MenuEvent::Chosen(index)
                }
                _ => MenuEvent::Ignored,
            },
            _ => MenuEvent::Ignored,
        }
    }

    pub fn paint(&self, canvas: &mut Canvas, theme: &Theme) {
        if !self.open {
            return;
        }
        canvas.fill_rounded_rect(self.rect.translate(0, 4).outset(2), 12, Color::BLACK.with_alpha(46));
        canvas.fill_rounded_rect(self.rect.translate(0, 2).outset(1), 10, Color::BLACK.with_alpha(70));
        glass::frost(canvas, self.rect, 10, Material::Elevated);
        glass::rim(canvas, self.rect, 10, 58);
        for (index, item) in self.items.iter().enumerate() {
            let rect = self.item_rect(index);
            if item.separator {
                canvas.hline(rect.x + 8, rect.y - SEP_H / 2, rect.w - 16, palette::BORDER);
            }
            if self.highlight == Some(index) && item.enabled {
                canvas.fill_rounded_rect(rect, 5, theme.accent.with_alpha(48));
                canvas.fill_rounded_rect(Rect::new(rect.x, rect.y + 6, 3, rect.h - 12), 1, theme.accent);
            }
            let color = if item.enabled { palette::TEXT } else { palette::TEXT_FAINT };
            canvas.draw_text_in(Fonts::BODY, rect.inset_xy(12, 0), Align::Left, item.label, color);
            if !item.shortcut.is_empty() {
                canvas.draw_text_in(Fonts::SMALL, rect.inset_xy(12, 0), Align::Right, item.shortcut, palette::TEXT_FAINT);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiger_input::{Buttons, Modifiers};

    fn items() -> Vec<MenuItem> {
        Vec::from([
            MenuItem::new("One", ""),
            MenuItem::new("Two", "Ctrl+2").disabled(),
            MenuItem::new("Three", "").separated(),
            MenuItem::new("Four", ""),
        ])
    }

    fn open_at(anchor: Point, bounds: Rect) -> ContextMenu {
        let mut menu = ContextMenu::default();
        menu.open(items(), anchor, bounds);
        menu
    }

    fn pointer(kind: PointerKind, x: i32, y: i32) -> PointerEvent {
        PointerEvent { kind, x, y, buttons: Buttons::none() }
    }

    fn press(key: Key) -> KeyEvent {
        KeyEvent { key, character: None, pressed: true, repeat: false, modifiers: Modifiers::empty() }
    }

    #[test]
    fn placement_flips_and_clamps_inside_bounds() {
        let bounds = Rect::new(0, 0, 400, 300);
        let menu = open_at(Point::new(395, 295), bounds);
        let r = menu.rect();
        assert!(r.right() <= bounds.right() && r.bottom() <= bounds.bottom());
        assert!(r.x < 395 && r.y < 295, "menu flips rather than covering the anchor");

        let tiny = Rect::new(10, 10, 20, 20);
        let menu = open_at(Point::new(12, 14), tiny);
        let r = menu.rect();
        assert!(r.x >= tiny.x && r.y >= tiny.y);
        assert!(r.w <= tiny.w && r.h <= tiny.h);
    }

    #[test]
    fn hover_skips_disabled_items() {
        let mut menu = open_at(Point::new(20, 20), Rect::new(0, 0, 400, 300));
        let disabled = menu.item_rect(1).center();
        assert_eq!(menu.on_pointer(pointer(PointerKind::Move, disabled.x, disabled.y)), MenuEvent::Ignored);
        assert_eq!(menu.highlight, None, "disabled entries never highlight");
        let enabled = menu.item_rect(0).center();
        assert_eq!(menu.on_pointer(pointer(PointerKind::Move, enabled.x, enabled.y)), MenuEvent::Changed);
        assert_eq!(menu.highlight, Some(0));
    }

    #[test]
    fn outside_press_and_escape_dismiss_exactly_once() {
        let bounds = Rect::new(0, 0, 400, 300);
        let mut menu = open_at(Point::new(20, 20), bounds);
        assert_eq!(menu.on_pointer(pointer(PointerKind::ButtonDown(Button::Right), 390, 290)), MenuEvent::Dismissed);
        assert!(!menu.is_open());
        assert_eq!(menu.on_pointer(pointer(PointerKind::ButtonDown(Button::Left), 390, 290)), MenuEvent::Ignored);

        let mut menu = open_at(Point::new(20, 20), bounds);
        assert_eq!(menu.on_key(press(Key::Escape)), MenuEvent::Dismissed);
        assert!(!menu.is_open());
    }

    #[test]
    fn click_chooses_enabled_item_once() {
        let mut menu = open_at(Point::new(20, 20), Rect::new(0, 0, 400, 300));
        let disabled = menu.item_rect(1).center();
        assert_eq!(menu.on_pointer(pointer(PointerKind::ButtonDown(Button::Left), disabled.x, disabled.y)), MenuEvent::Ignored);
        assert!(menu.is_open(), "a disabled entry does not close the menu");
        let four = menu.item_rect(3).center();
        assert_eq!(menu.on_pointer(pointer(PointerKind::ButtonDown(Button::Left), four.x, four.y)), MenuEvent::Chosen(3));
        assert!(!menu.is_open());
        assert_eq!(menu.on_pointer(pointer(PointerKind::ButtonDown(Button::Left), four.x, four.y)), MenuEvent::Ignored);
    }

    #[test]
    fn keyboard_navigation_skips_disabled_and_activates() {
        let mut menu = open_at(Point::new(20, 20), Rect::new(0, 0, 400, 300));
        assert_eq!(menu.on_key(press(Key::Down)), MenuEvent::Changed);
        assert_eq!(menu.highlight, Some(0));
        assert_eq!(menu.on_key(press(Key::Down)), MenuEvent::Changed);
        assert_eq!(menu.highlight, Some(2), "disabled item 1 is skipped");
        assert_eq!(menu.on_key(press(Key::Down)), MenuEvent::Changed);
        assert_eq!(menu.highlight, Some(3));
        assert_eq!(menu.on_key(press(Key::Down)), MenuEvent::Changed);
        assert_eq!(menu.highlight, Some(0), "navigation wraps");
        assert_eq!(menu.on_key(press(Key::Enter)), MenuEvent::Chosen(0));
        assert_eq!(menu.on_key(press(Key::Enter)), MenuEvent::Ignored);
    }

    #[test]
    fn all_disabled_menu_has_no_highlight() {
        let mut menu = ContextMenu::default();
        menu.open(
            Vec::from([MenuItem::new("A", "").disabled(), MenuItem::new("B", "").disabled()]),
            Point::new(10, 10),
            Rect::new(0, 0, 200, 200),
        );
        assert_eq!(menu.on_key(press(Key::Down)), MenuEvent::Ignored);
        assert_eq!(menu.highlight, None);
        assert_eq!(menu.on_key(press(Key::Enter)), MenuEvent::Ignored);
    }
}
