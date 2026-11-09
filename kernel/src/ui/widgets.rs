//! Immediate-mode widgets shared by the desktop shell and applications.
//!
//! Widgets only *draw*; callers keep the rectangles they pass in and do their
//! own hit testing, which keeps application state in one place.

use tiger_gfx::canvas::{Canvas, Paint};
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect};

use super::glass::{self, Material};
use super::icons::{self, Glyph};
use super::theme::{Fonts, Theme, metrics, palette};

/// Pointer and focus state of a widget.
#[derive(Clone, Copy, Debug, Default)]
pub struct Interaction {
    pub hover: bool,
    pub pressed: bool,
    pub focused: bool,
}

impl Interaction {
    pub fn new(hover: bool, pressed: bool) -> Self {
        Self { hover, pressed, focused: false }
    }
}

/// Visual weight of a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// Neutral raised button.
    Normal,
    /// Accent-filled primary action.
    Primary,
    /// No resting background (toolbar buttons).
    Ghost,
}

/// Draws a text button.
pub fn button(c: &mut Canvas, rect: Rect, label: &str, kind: ButtonKind, st: Interaction, theme: &Theme) {
    let (fill, border, text) = match kind {
        ButtonKind::Primary => {
            let base = if st.pressed {
                theme.accent_lo
            } else if st.hover {
                theme.accent_hi
            } else {
                theme.accent
            };
            (Paint::Vertical(base.lighten(14), base), base.darken(40), theme.on_accent)
        }
        ButtonKind::Normal | ButtonKind::Ghost => {
            let base = if st.pressed {
                palette::SURFACE_PRESSED
            } else if st.hover {
                palette::SURFACE_HOVER
            } else if kind == ButtonKind::Ghost {
                Color::TRANSPARENT
            } else {
                palette::SURFACE_RAISED
            };
            let border = if kind == ButtonKind::Ghost && !st.hover { Color::TRANSPARENT } else { palette::BORDER_STRONG };
            (Paint::Solid(base), border, palette::TEXT)
        }
    };
    c.fill_rounded_rect(rect, metrics::CONTROL_RADIUS, fill);
    if border.a() != 0 {
        c.stroke_rounded_rect(rect, metrics::CONTROL_RADIUS, 1, border);
    }
    if st.focused {
        c.stroke_rounded_rect(rect.outset(2), 8, 1, theme.accent.with_alpha(160));
    }
    c.draw_text_in(Fonts::BODY_MEDIUM, rect, Align::Center, label, text);
}

/// Draws a square-ish button containing a vector glyph.
pub fn icon_button(c: &mut Canvas, rect: Rect, glyph: Glyph, st: Interaction, theme: &Theme) {
    if st.hover || st.pressed {
        let fill = if st.pressed { palette::SURFACE_PRESSED } else { palette::SURFACE_HOVER };
        c.fill_rounded_rect(rect, metrics::CONTROL_RADIUS, fill);
    }
    let size = rect.w.min(rect.h) * 5 / 9;
    let target = rect.centered(size, size);
    icons::draw_glyph(c, glyph, target, if st.hover { palette::TEXT } else { palette::TEXT_DIM }, theme);
}

/// Draws a single-line text input. `caret` is a byte offset into `text`.
pub fn text_input(c: &mut Canvas, rect: Rect, text: &str, placeholder: &str, caret: Option<usize>, focused: bool, theme: &Theme) {
    c.fill_rounded_rect(rect, metrics::CONTROL_RADIUS, palette::SURFACE_SUNKEN);
    c.stroke_rounded_rect(rect, metrics::CONTROL_RADIUS, 1, if focused { theme.accent } else { palette::BORDER_STRONG });
    let inner = rect.inset_xy(10, 0);
    let face = Fonts::BODY;
    if text.is_empty() {
        c.draw_text_in(face, inner, Align::Left, placeholder, palette::TEXT_FAINT);
    } else {
        // Keep the caret visible: scroll the text left when it would overflow.
        let caret_x = caret.map_or(0, |i| face.text_width(&text[..i.min(text.len())]));
        let scroll = (caret_x - (inner.w - 4)).max(0);
        let mut view = c.clipped(inner);
        let baseline = rect.y + (rect.h + face.cap_height()) / 2;
        view.draw_text_baseline(face, inner.x - scroll, baseline, text, palette::TEXT);
    }
    if focused && let Some(i) = caret {
        let scroll = (face.text_width(&text[..i.min(text.len())]) - (inner.w - 4)).max(0);
        let x = inner.x + face.text_width(&text[..i.min(text.len())]) - scroll;
        c.fill_rect(Rect::new(x, rect.y + 6, 1, rect.h - 12), theme.accent_hi);
    }
}

/// Draws a vertical scrollbar track with its thumb (`thumb` empty = no thumb).
pub fn scrollbar(c: &mut Canvas, track: Rect, thumb: Rect, hover: bool, theme: &Theme) {
    c.fill_rounded_rect(track, track.w / 2, palette::SURFACE_SUNKEN);
    if !thumb.is_empty() {
        let color = if hover { theme.accent } else { palette::BORDER_STRONG };
        c.fill_rounded_rect(thumb.inset_xy(1, 0), thumb.w / 2, color);
    }
}

/// Computes the clipped screen rectangle of a tooltip. Kept separate from
/// painting so the owning shell can damage exactly the old and new card.
pub fn tooltip_rect(anchor: Rect, text: &str, bounds: Rect) -> Rect {
    let width = (Fonts::SMALL.text_width(text) + 20).clamp(44, (bounds.w - 12).max(44));
    let height = 26;
    let mut x = anchor.x + (anchor.w - width) / 2;
    let mut y = anchor.y - height - 7;
    if y < bounds.y + 6 {
        y = anchor.bottom() + 7;
    }
    x = x.clamp(bounds.x + 6, (bounds.right() - width - 6).max(bounds.x + 6));
    y = y.clamp(bounds.y + 6, (bounds.bottom() - height - 6).max(bounds.y + 6));
    Rect::new(x, y, width, height)
}

/// Draws a delayed tooltip anchored to `anchor`, kept inside `bounds`.
///
/// Callers own the delay and pass the anchor of the control they are hovering;
/// this function performs only clipping, placement and painting. It never
/// changes focus or app state, so it is safe to call from any paint path.
pub fn tooltip(c: &mut Canvas, anchor: Rect, text: &str, bounds: Rect, _theme: &Theme) -> Rect {
    let card = tooltip_rect(anchor, text, bounds);
    c.fill_rounded_rect(card.translate(0, 3).outset(1), 9, Color::BLACK.with_alpha(60));
    glass::frost(c, card, 8, Material::Elevated);
    glass::rim(c, card, 8, 56);
    c.draw_text_in(Fonts::SMALL, card.inset_xy(9, 0), Align::Left, text, palette::TEXT);
    card
}

/// Draws a sunken (inset) panel, e.g. a list or editor background.
pub fn sunken(c: &mut Canvas, rect: Rect, radius: i32) {
    c.fill_rounded_rect(rect, radius, palette::SURFACE_SUNKEN);
    c.stroke_rounded_rect(rect, radius, 1, palette::BORDER);
}

/// Draws a horizontal separator line.
pub fn separator(c: &mut Canvas, x: i32, y: i32, len: i32) {
    c.hline(x, y, len, palette::BORDER);
}

/// Draws a labelled colour swatch (accent chooser).
pub fn swatch(c: &mut Canvas, rect: Rect, color: Color, selected: bool, hover: bool) {
    let r = rect.w.min(rect.h) / 2;
    let center = rect.center();
    if hover || selected {
        c.fill_circle(center.x, center.y, r, if selected { Color::WHITE.with_alpha(230) } else { Color::WHITE.with_alpha(70) });
    }
    c.fill_circle(center.x, center.y, r - 3, color);
}

/// Draws a toggle switch.
pub fn toggle(c: &mut Canvas, rect: Rect, on: bool, hover: bool, theme: &Theme) {
    let track = if on {
        theme.accent
    } else if hover {
        palette::SURFACE_PRESSED
    } else {
        palette::SURFACE_HOVER
    };
    c.fill_rounded_rect(rect, rect.h / 2, track);
    let knob_r = rect.h / 2 - 3;
    let cx = if on { rect.right() - rect.h / 2 } else { rect.x + rect.h / 2 };
    let knob = if on { theme.on_accent } else { palette::TEXT };
    c.fill_circle(cx, rect.y + rect.h / 2, knob_r, knob);
}

/// Draws a small status chip (e.g. "WORKING").
pub fn chip(c: &mut Canvas, pos: Point, text: &str, color: Color) -> Rect {
    let face = Fonts::CAPTION;
    let w = face.text_width(text) + 14;
    let rect = Rect::new(pos.x, pos.y, w, 18);
    c.fill_rounded_rect(rect, 9, color.with_alpha(40));
    c.draw_text_in(face, rect, Align::Center, text, color);
    rect
}
