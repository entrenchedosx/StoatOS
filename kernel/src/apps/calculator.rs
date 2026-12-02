//! Stoat Calculator: arithmetic with precedence and parentheses.
//!
//! The window is only a front end for `stoat_util::calc`, which parses a fixed
//! grammar (it never evaluates arbitrary code). Keyboard and mouse edit the
//! same expression text.

use alloc::format;
use alloc::string::String;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_input::{Button, Key, KeyEvent, PointerEvent, PointerKind};
use stoat_util::calc;

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::clipboard;
use crate::ui::theme::{Fonts, metrics, palette};
use crate::ui::widgets::{self, ButtonKind, Interaction};

const PAD: i32 = 14;
const DISPLAY_H: i32 = 104;
const GAP: i32 = 8;
const COLS: i32 = 4;
const ROWS: i32 = 5;

/// What each button does, row by row.
const KEYS: [[&str; 4]; 5] = [["C", "<", "(", ")"], ["7", "8", "9", "/"], ["4", "5", "6", "*"], ["1", "2", "3", "-"], ["0", ".", "=", "+"]];

pub struct Calculator {
    /// The expression being typed.
    text: String,
    /// The last evaluation: its result text, or the error to show.
    outcome: Option<Result<String, String>>,
    size: Size,
    hover: Option<(usize, usize)>,
    pressed: Option<(usize, usize)>,
}

impl Calculator {
    pub fn new(_arg: Option<&str>) -> Self {
        Self { text: String::new(), outcome: None, size: AppKind::Calculator.default_size(), hover: None, pressed: None }
    }

    fn key_rect(&self, row: usize, col: usize) -> Rect {
        let area = Rect::new(PAD, DISPLAY_H + PAD, self.size.w - 2 * PAD, (self.size.h - DISPLAY_H - 2 * PAD).max(0));
        let w = (area.w - (COLS - 1) * GAP) / COLS;
        let h = (area.h - (ROWS - 1) * GAP) / ROWS;
        Rect::new(area.x + col as i32 * (w + GAP), area.y + row as i32 * (h + GAP), w, h)
    }

    fn key_at(&self, p: Point) -> Option<(usize, usize)> {
        (0..KEYS.len()).flat_map(|r| (0..4).map(move |c| (r, c))).find(|&(r, c)| self.key_rect(r, c).contains(p))
    }

    /// Characters an expression may contain; anything else typed is ignored.
    fn accepts(c: char) -> bool {
        c.is_ascii_digit() || matches!(c, '+' | '-' | '*' | '/' | '%' | '(' | ')' | '.' | ' ' | '\u{d7}' | '\u{f7}')
    }

    fn push(&mut self, c: char) {
        // Typing after a result continues from it when an operator follows,
        // and starts over when a digit does.
        if let Some(Ok(result)) = &self.outcome {
            if c.is_ascii_digit() || c == '.' || c == '(' {
                self.text.clear();
            } else {
                self.text = result.clone();
            }
        }
        self.outcome = None;
        if self.text.chars().count() < calc::MAX_LEN {
            self.text.push(match c {
                '\u{d7}' => '*',
                '\u{f7}' => '/',
                other => other,
            });
        }
    }

    fn evaluate(&mut self) {
        if self.text.trim().is_empty() {
            return;
        }
        match calc::evaluate(&self.text) {
            Ok(value) => {
                let shown = calc::format(value);
                crate::log::info!("calculator", "{} = {}", self.text, shown);
                self.outcome = Some(Ok(shown));
            }
            Err(error) => {
                crate::log::info!("calculator", "error: {error}");
                self.outcome = Some(Err(format!("{error}")));
            }
        }
    }

    fn press(&mut self, key: &str) {
        match key {
            "C" => {
                self.text.clear();
                self.outcome = None;
            }
            "<" => {
                self.outcome = None;
                self.text.pop();
            }
            "=" => self.evaluate(),
            other => {
                if let Some(c) = other.chars().next() {
                    self.push(c);
                }
            }
        }
    }

    fn key_event(&mut self, ev: KeyEvent) {
        if !ev.pressed {
            return;
        }
        if ev.modifiers.ctrl() {
            match ev.key {
                Key::C => {
                    let text = match &self.outcome {
                        Some(Ok(result)) => result.clone(),
                        _ => self.text.clone(),
                    };
                    clipboard::set(&text);
                    crate::log::info!("calculator", "copied {text}");
                }
                Key::V => {
                    for c in clipboard::get().chars().filter(|c| Self::accepts(*c)) {
                        self.push(c);
                    }
                }
                _ => {}
            }
            return;
        }
        match ev.key {
            Key::Enter | Key::KeypadEnter => self.evaluate(),
            Key::Backspace => self.press("<"),
            Key::Delete | Key::Escape => self.press("C"),
            _ => {
                if let Some(c) = ev.character {
                    match c {
                        '=' => self.evaluate(),
                        'x' | 'X' => self.push('*'),
                        c if Self::accepts(c) && c != ' ' => self.push(c),
                        _ => {}
                    }
                }
            }
        }
    }
}

impl App for Calculator {
    fn kind(&self) -> AppKind {
        AppKind::Calculator
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match *event {
            AppEvent::Key(ev) => self.key_event(ev),
            AppEvent::Pointer(PointerEvent { kind, x, y, .. }) => {
                let p = Point::new(x, y);
                match kind {
                    PointerKind::Move => self.hover = self.key_at(p),
                    PointerKind::ButtonDown(Button::Left) => self.pressed = self.key_at(p),
                    PointerKind::ButtonUp(Button::Left) => {
                        if let Some((r, c)) = self.pressed.take()
                            && self.key_at(p) == Some((r, c))
                        {
                            self.press(KEYS[r][c]);
                        }
                    }
                    _ => return,
                }
            }
            AppEvent::PointerLeft => self.hover = None,
            AppEvent::Resized(size) => self.size = size,
            _ => return,
        }
        ctx.invalidate();
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        self.size = canvas.size();
        let theme = ctx.theme;
        canvas.clear(palette::surface());
        let display = Rect::new(PAD, PAD, self.size.w - 2 * PAD, DISPLAY_H - PAD);
        canvas.fill_rounded_rect(display, metrics::RADIUS_MD, palette::surface_sunken());
        canvas.stroke_rounded_rect(display, metrics::RADIUS_MD, 1, palette::border());
        // The expression, right-aligned, showing its end when it is long.
        let shown: String = {
            let chars: alloc::vec::Vec<char> = self.text.chars().collect();
            let keep = ((display.w - 24) / Fonts::BODY.cell_width().max(7)).max(4) as usize;
            if chars.len() > keep { chars[chars.len() - keep..].iter().collect() } else { self.text.clone() }
        };
        canvas.draw_text_in(
            Fonts::BODY,
            Rect::new(display.x + 12, display.y + 6, display.w - 24, 24),
            Align::Right,
            &shown,
            palette::text_dim(),
        );
        let (line, color) = match &self.outcome {
            Some(Ok(result)) => (result.clone(), palette::text()),
            Some(Err(message)) => (message.clone(), palette::danger()),
            None => match calc::evaluate(&self.text) {
                Ok(value) if !self.text.trim().is_empty() => (calc::format(value), palette::text_faint()),
                _ => (String::from(if self.text.is_empty() { "0" } else { "" }), palette::text_faint()),
            },
        };
        let font = if matches!(self.outcome, Some(Err(_))) { Fonts::SMALL } else { Fonts::HEADING };
        canvas.draw_text_in(font, Rect::new(display.x + 12, display.y + 34, display.w - 24, 40), Align::Right, &line, color);
        for (r, row) in KEYS.iter().enumerate() {
            for (c, label) in row.iter().enumerate() {
                let rect = self.key_rect(r, c);
                let kind = match *label {
                    "=" => ButtonKind::Primary,
                    "C" | "<" | "(" | ")" | "/" | "*" | "-" | "+" => ButtonKind::Ghost,
                    _ => ButtonKind::Normal,
                };
                let state = Interaction::new(self.hover == Some((r, c)), self.pressed == Some((r, c)) && self.hover == Some((r, c)));
                let text = match *label {
                    "<" => "Del",
                    "/" => "\u{f7}",
                    "*" => "\u{d7}",
                    other => other,
                };
                widgets::button(canvas, rect, text, kind, state, theme);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::settings::Settings;
    use stoat_input::Modifiers;

    fn type_keys(calc: &mut Calculator, text: &str) {
        let mut settings = Settings::default();
        for c in text.chars() {
            let key = match c {
                '\n' => Key::Enter,
                '\u{8}' => Key::Backspace,
                _ => Key::A,
            };
            let event = AppEvent::Key(KeyEvent {
                key,
                character: (!matches!(c, '\n' | '\u{8}')).then_some(c),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::empty(),
            });
            calc.on_event(&event, &mut AppCtx::new(0, &mut settings));
        }
    }

    #[test]
    fn typed_expressions_evaluate_with_precedence() {
        let mut calc = Calculator::new(None);
        type_keys(&mut calc, "2+3*4\n");
        assert_eq!(calc.outcome, Some(Ok(String::from("14"))));
        calc.press("C");
        type_keys(&mut calc, "(2+3)*4=");
        assert_eq!(calc.outcome, Some(Ok(String::from("20"))));
    }

    #[test]
    fn errors_keep_the_expression_so_it_can_be_fixed() {
        let mut calc = Calculator::new(None);
        type_keys(&mut calc, "8/0\n");
        assert_eq!(calc.outcome, Some(Err(String::from("Cannot divide by zero"))));
        assert_eq!(calc.text, "8/0");
        type_keys(&mut calc, "\u{8}2\n");
        assert_eq!(calc.outcome, Some(Ok(String::from("4"))));
    }

    #[test]
    fn an_operator_continues_from_the_result_and_a_digit_starts_over() {
        let mut calc = Calculator::new(None);
        type_keys(&mut calc, "6*7\n+8\n");
        assert_eq!(calc.outcome, Some(Ok(String::from("50"))));
        type_keys(&mut calc, "9\n");
        assert_eq!(calc.outcome, Some(Ok(String::from("9"))));
    }

    #[test]
    fn other_characters_are_ignored_and_the_length_is_bounded() {
        let mut calc = Calculator::new(None);
        type_keys(&mut calc, "1a+;2\n");
        assert_eq!(calc.text, "1+2");
        let mut calc = Calculator::new(None);
        type_keys(&mut calc, &"1".repeat(500));
        assert_eq!(calc.text.chars().count(), calc::MAX_LEN);
    }

    #[test]
    fn buttons_and_clear_work() {
        let mut calc = Calculator::new(None);
        for key in ["1", "2", "+", "3", "="] {
            calc.press(key);
        }
        assert_eq!(calc.outcome, Some(Ok(String::from("15"))));
        calc.press("C");
        assert!(calc.text.is_empty() && calc.outcome.is_none());
    }
}
