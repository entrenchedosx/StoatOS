//! A modal dialog: a title, a message and a row of buttons, one of which is
//! the default (Enter) and one the cancel choice (Escape). While it is open it
//! owns the keyboard and the pointer; the application stops sending events to
//! the controls underneath and paints [`Dialog::paint`] on top of them.

use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::color::Color;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect};
use stoat_input::{Button, Key, KeyEvent, PointerEvent, PointerKind};
use stoat_util::textsel;

use crate::ui::theme::{Fonts, Theme, metrics, palette};
use crate::ui::widgets::{self, ButtonKind, Interaction};

const WIDTH: i32 = 380;
const BUTTON_H: i32 = metrics::CONTROL_H;
const PAD: i32 = metrics::DIALOG_PAD;
const GAP: i32 = metrics::SPACE_2;
/// Characters per message line (the dialog uses a proportional face, so this
/// is a conservative estimate).
const MESSAGE_COLS: usize = 46;

#[derive(Clone, Debug)]
pub struct Dialog {
    pub title: String,
    pub message: String,
    buttons: Vec<String>,
    /// Pressed by Enter and drawn as the primary button.
    default: usize,
    /// Chosen by Escape, if the dialog can be dismissed.
    cancel: Option<usize>,
    focus: usize,
    pressed: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogEvent {
    /// The dialog stays open; repaint if needed.
    None,
    Changed,
    /// The user chose button `i` (the dialog should close).
    Chosen(usize),
}

impl Dialog {
    /// `buttons` must not be empty. `default` is clamped into range.
    pub fn new(title: &str, message: &str, buttons: &[&str], default: usize, cancel: Option<usize>) -> Self {
        let buttons: Vec<String> =
            if buttons.is_empty() { alloc::vec![String::from("OK")] } else { buttons.iter().map(|b| String::from(*b)).collect() };
        let default = default.min(buttons.len() - 1);
        let cancel = cancel.filter(|c| *c < buttons.len());
        Self { title: String::from(title), message: String::from(message), buttons, default, cancel, focus: default, pressed: None }
    }

    /// A Yes/No style question: `confirm` is default, `cancel` dismisses.
    pub fn confirm(title: &str, message: &str, confirm: &str, cancel: &str) -> Self {
        Self::new(title, message, &[cancel, confirm], 1, Some(0))
    }

    fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for paragraph in self.message.lines() {
            let chars: Vec<char> = paragraph.chars().collect();
            for (start, end) in textsel::wrap_rows(paragraph, MESSAGE_COLS) {
                out.push(chars[start..end].iter().collect::<String>().trim_end().into());
            }
        }
        out
    }

    /// The dialog box centred in `screen`, and its button rectangles.
    pub fn layout(&self, screen: Rect) -> (Rect, Vec<Rect>) {
        let body = self.lines().len() as i32 * 20;
        let height = PAD + 26 + 8 + body + 20 + BUTTON_H + PAD;
        let rect = Rect::new(screen.x + (screen.w - WIDTH) / 2, screen.y + (screen.h - height) / 2, WIDTH, height);
        let n = self.buttons.len() as i32;
        let each = ((WIDTH - 2 * PAD - (n - 1) * GAP) / n).clamp(60, 140);
        let total = n * each + (n - 1) * GAP;
        let x0 = rect.right() - PAD - total;
        let y = rect.bottom() - PAD - BUTTON_H;
        (rect, (0..n).map(|i| Rect::new(x0 + i * (each + GAP), y, each, BUTTON_H)).collect())
    }

    pub fn on_key(&mut self, ev: KeyEvent) -> DialogEvent {
        if !ev.pressed {
            return DialogEvent::None;
        }
        let n = self.buttons.len();
        match ev.key {
            Key::Enter | Key::KeypadEnter | Key::Space => DialogEvent::Chosen(
                if ev.key == Key::Space { self.focus } else { self.default.min(self.focus.max(self.default)) }.min(n - 1),
            ),
            Key::Escape => self.cancel.map_or(DialogEvent::None, DialogEvent::Chosen),
            Key::Tab | Key::Right | Key::Down => {
                let back = ev.modifiers.shift() && ev.key == Key::Tab;
                self.focus = if back { (self.focus + n - 1) % n } else { (self.focus + 1) % n };
                DialogEvent::Changed
            }
            Key::Left | Key::Up => {
                self.focus = (self.focus + n - 1) % n;
                DialogEvent::Changed
            }
            _ => DialogEvent::None,
        }
    }

    /// The dialog is modal: every pointer event is consumed, and only a press
    /// and release on the same button chooses it.
    pub fn on_pointer(&mut self, screen: Rect, ev: PointerEvent) -> DialogEvent {
        let (_, buttons) = self.layout(screen);
        let at = buttons.iter().position(|b| b.contains(Point::new(ev.x, ev.y)));
        match ev.kind {
            PointerKind::ButtonDown(Button::Left) => {
                self.pressed = at;
                if let Some(i) = at {
                    self.focus = i;
                }
                DialogEvent::Changed
            }
            PointerKind::ButtonUp(Button::Left) => {
                let pressed = self.pressed.take();
                match (pressed, at) {
                    (Some(a), Some(b)) if a == b => DialogEvent::Chosen(a),
                    _ => DialogEvent::Changed,
                }
            }
            _ => DialogEvent::None,
        }
    }

    pub fn paint(&self, canvas: &mut Canvas<'_>, screen: Rect, theme: &Theme) {
        canvas.fill_rect(screen, Color::BLACK.with_alpha(130));
        let (rect, buttons) = self.layout(screen);
        canvas.fill_rounded_rect(rect.translate(0, 4).outset(1), metrics::RADIUS_XL, Color::BLACK.with_alpha(80));
        canvas.fill_rounded_rect(rect, metrics::RADIUS_LG, palette::surface_raised());
        canvas.stroke_rounded_rect(rect, metrics::RADIUS_LG, 1, palette::border_strong());
        canvas.draw_text_in(
            Fonts::TITLE,
            Rect::new(rect.x + PAD, rect.y + PAD, rect.w - 2 * PAD, 26),
            Align::Left,
            &self.title,
            palette::text(),
        );
        for (i, line) in self.lines().iter().enumerate() {
            let y = rect.y + PAD + 34 + i as i32 * 20;
            canvas.draw_text_in(Fonts::BODY, Rect::new(rect.x + PAD, y, rect.w - 2 * PAD, 20), Align::Left, line, palette::text_dim());
        }
        for (i, (label, r)) in self.buttons.iter().zip(&buttons).enumerate() {
            let kind = if i == self.default { ButtonKind::Primary } else { ButtonKind::Normal };
            let state = Interaction { hover: false, pressed: self.pressed == Some(i), focused: self.focus == i };
            widgets::button(canvas, *r, label, kind, state, theme);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stoat_input::{Buttons, Modifiers};

    fn key(key: Key) -> KeyEvent {
        KeyEvent { key, character: None, pressed: true, repeat: false, modifiers: Modifiers::empty() }
    }

    fn pointer(kind: PointerKind, p: (i32, i32)) -> PointerEvent {
        PointerEvent { kind, x: p.0, y: p.1, buttons: Buttons::default() }
    }

    const SCREEN: Rect = Rect::new(0, 0, 800, 600);

    #[test]
    fn enter_chooses_the_default_and_escape_the_cancel_button() {
        let mut d = Dialog::confirm("Delete?", "This cannot be undone.", "Delete", "Keep");
        assert_eq!(d.on_key(key(Key::Escape)), DialogEvent::Chosen(0));
        assert_eq!(d.on_key(key(Key::Enter)), DialogEvent::Chosen(1));
        let mut no_cancel = Dialog::new("Wait", "Working", &["OK"], 0, None);
        assert_eq!(no_cancel.on_key(key(Key::Escape)), DialogEvent::None, "a dialog without a cancel choice ignores Escape");
    }

    #[test]
    fn tab_moves_focus_and_space_chooses_the_focused_button() {
        let mut d = Dialog::new("Save?", "Save changes?", &["Save", "Discard", "Cancel"], 0, Some(2));
        assert_eq!(d.on_key(key(Key::Tab)), DialogEvent::Changed);
        assert_eq!(d.on_key(key(Key::Space)), DialogEvent::Chosen(1));
        let mut shift_tab = key(Key::Tab);
        shift_tab.modifiers = Modifiers::SHIFT;
        d.on_key(shift_tab);
        assert_eq!(d.on_key(key(Key::Space)), DialogEvent::Chosen(0));
    }

    #[test]
    fn a_click_chooses_only_if_it_starts_and_ends_on_the_same_button() {
        let mut d = Dialog::confirm("Delete?", "Sure?", "Delete", "Keep");
        let (_, buttons) = d.layout(SCREEN);
        let on = |i: usize| (buttons[i].x + 4, buttons[i].y + 4);
        d.on_pointer(SCREEN, pointer(PointerKind::ButtonDown(Button::Left), on(0)));
        assert_eq!(d.on_pointer(SCREEN, pointer(PointerKind::ButtonUp(Button::Left), on(0))), DialogEvent::Chosen(0));
        d.on_pointer(SCREEN, pointer(PointerKind::ButtonDown(Button::Left), on(0)));
        assert_eq!(
            d.on_pointer(SCREEN, pointer(PointerKind::ButtonUp(Button::Left), on(1))),
            DialogEvent::Changed,
            "dragged off: nothing chosen"
        );
        assert_eq!(d.on_pointer(SCREEN, pointer(PointerKind::ButtonUp(Button::Left), (5, 5))), DialogEvent::Changed);
        assert_eq!(d.on_pointer(SCREEN, pointer(PointerKind::Move, on(1))), DialogEvent::None);
    }

    #[test]
    fn the_box_stays_centred_and_inside_the_screen() {
        let d = Dialog::new("A long title", &"word ".repeat(80), &["One", "Two", "Three"], 0, None);
        let (rect, buttons) = d.layout(SCREEN);
        assert!(SCREEN.contains(Point::new(rect.x, rect.y)) && SCREEN.contains(Point::new(rect.right() - 1, rect.bottom() - 1)));
        assert_eq!(buttons.len(), 3);
        assert!(buttons.iter().all(|b| b.x >= rect.x && b.right() <= rect.right() && b.bottom() <= rect.bottom()));
        assert!(buttons.windows(2).all(|w| w[0].right() <= w[1].x));
    }

    #[test]
    fn bad_arguments_are_clamped() {
        let d = Dialog::new("T", "M", &[], 9, Some(9));
        assert_eq!(d.buttons, ["OK"]);
        assert_eq!((d.default, d.cancel), (0, None));
    }
}
