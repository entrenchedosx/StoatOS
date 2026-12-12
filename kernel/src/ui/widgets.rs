//! Immediate-mode widgets shared by the desktop shell and applications.
//!
//! Widgets only *draw*; callers keep the rectangles they pass in and do their
//! own hit testing, which keeps application state in one place.

use stoat_gfx::canvas::Canvas;
use stoat_gfx::color::Color;
use stoat_gfx::font::Align;
use stoat_gfx::geom::Rect;

use stoat_gfx::spring::{ONE, to_alpha};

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
}

/// Draws a text button. Resting buttons are matte; the primary kind is a flat
/// accent fill, and hover or press changes the ground, not the geometry.
pub fn button(c: &mut Canvas, rect: Rect, label: &str, kind: ButtonKind, st: Interaction, theme: &Theme) {
    let r = metrics::CONTROL_RADIUS;
    let text = match kind {
        ButtonKind::Primary => {
            let base = if st.pressed {
                theme.accent_lo
            } else if st.hover {
                theme.accent_hi
            } else {
                theme.accent
            };
            c.fill_rounded_rect(rect, r, base);
            c.stroke_rounded_rect(rect, r, 1, base.darken(44));
            theme.on_accent
        }
        ButtonKind::Normal => {
            let surface = if st.pressed {
                palette::surface_pressed()
            } else if st.hover {
                palette::surface_hover()
            } else {
                palette::surface_raised()
            };
            c.fill_rounded_rect(rect, r, surface);
            c.stroke_rounded_rect(rect, r, 1, if st.hover { palette::border_strong() } else { palette::border() });
            palette::text()
        }
    };
    if st.focused {
        c.stroke_rounded_rect(rect.outset(2), r + 2, 2, theme.accent.with_alpha(170));
    }
    let label_rect = if st.pressed { rect.translate(0, 1) } else { rect };
    c.draw_text_in(Fonts::BODY_MEDIUM, label_rect, Align::Center, label, text);
}

/// Draws a square-ish button containing a vector glyph.
pub fn icon_button(c: &mut Canvas, rect: Rect, glyph: Glyph, st: Interaction, theme: &Theme) {
    if st.hover || st.pressed {
        let surface = if st.pressed { palette::surface_pressed() } else { palette::surface_hover() };
        c.fill_rounded_rect(rect, metrics::CONTROL_RADIUS, surface);
        c.stroke_rounded_rect(rect, metrics::CONTROL_RADIUS, 1, palette::border_strong());
    }
    let size = rect.w.min(rect.h) * 5 / 9;
    let target = rect.centered(size, size);
    icons::draw_glyph(c, glyph, target, if st.hover { palette::text() } else { palette::text_dim() }, theme);
}

/// Draws a single-line text input: an inset field whose border becomes an
/// accent ring with a soft halo when focused. `caret` and `selection` are byte
/// offsets into `text`; the selection is painted below the text and clipped to
/// the field like the text itself.
pub fn text_input(
    c: &mut Canvas,
    rect: Rect,
    text: &str,
    placeholder: &str,
    caret: Option<usize>,
    selection: Option<(usize, usize)>,
    focused: bool,
    theme: &Theme,
) {
    let r = metrics::CONTROL_RADIUS;
    if focused {
        c.stroke_rounded_rect(rect.outset(2), r + 2, 2, theme.accent.with_alpha(46));
    }
    c.fill_rounded_rect(rect, r, palette::surface_sunken());
    c.hline(rect.x + r, rect.y + 1, rect.w - 2 * r, Color::BLACK.with_alpha(54));
    c.stroke_rounded_rect(rect, r, 1, if focused { theme.accent } else { Color::WHITE.with_alpha(30) });
    let inner = rect.inset_xy(10, 0);
    let face = Fonts::BODY;
    if text.is_empty() {
        c.draw_text_in(face, inner, Align::Left, placeholder, palette::text_faint());
    } else {
        // Keep the caret visible: scroll the text left when it would overflow.
        let caret_x = caret.map_or(0, |i| face.text_width(&text[..i.min(text.len())]));
        let scroll = (caret_x - (inner.w - 4)).max(0);
        let mut view = c.clipped(inner);
        if let Some((lo, hi)) = selection {
            let (lo, hi) = (lo.min(text.len()), hi.min(text.len()));
            if lo < hi {
                let x0 = inner.x + face.text_width(&text[..lo]) - scroll;
                let x1 = inner.x + face.text_width(&text[..hi]) - scroll;
                view.fill_rect(Rect::new(x0, rect.y + 5, x1 - x0, rect.h - 10), theme.accent.with_alpha(80));
            }
        }
        let baseline = rect.y + (rect.h + face.cap_height()) / 2;
        view.draw_text_baseline(face, inner.x - scroll, baseline, text, palette::text());
    }
    if focused && let Some(i) = caret {
        let scroll = (face.text_width(&text[..i.min(text.len())]) - (inner.w - 4)).max(0);
        let x = inner.x + face.text_width(&text[..i.min(text.len())]) - scroll;
        c.fill_rect(Rect::new(x, rect.y + 6, 1, rect.h - 12), theme.accent_hi);
    }
}

/// Draws a vertical scrollbar: a slim pill that widens to the accent on hover
/// (`thumb` empty = no thumb).
pub fn scrollbar(c: &mut Canvas, track: Rect, thumb: Rect, hover: bool, theme: &Theme) {
    if hover {
        c.fill_rounded_rect(track, track.w / 2, Color::WHITE.with_alpha(10));
    }
    if !thumb.is_empty() {
        let thumb = if hover { thumb.inset_xy(1, 0) } else { thumb.inset_xy(track.w / 4 + 1, 0) };
        let color = if hover { theme.accent.with_alpha(210) } else { Color::WHITE.with_alpha(64) };
        c.fill_rounded_rect(thumb, thumb.w / 2, color);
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
pub fn tooltip(c: &mut Canvas, anchor: Rect, text: &str, bounds: Rect, theme: &Theme) -> Rect {
    tooltip_reveal(c, anchor, text, bounds, theme, ONE)
}

/// [`tooltip`] `progress` (Q16.16, `ONE` is finished) of the way through
/// appearing: it rises a few pixels into place as its glass fades in.
pub fn tooltip_reveal(c: &mut Canvas, anchor: Rect, text: &str, bounds: Rect, _theme: &Theme, progress: i32) -> Rect {
    let card = tooltip_rect(anchor, text, bounds);
    let t = progress.clamp(0, ONE);
    let shown = card.translate(0, (((ONE - t) as i64 * 6) >> 16) as i32);
    let fade = to_alpha(t);
    glass::shadow(c, shown, metrics::RADIUS_SM, Material::Regular, ((210 * t as i64) >> 16) as u32);
    c.fill_rounded_rect(shown, metrics::RADIUS_SM, palette::surface_raised().fade(fade));
    c.stroke_rounded_rect(shown, metrics::RADIUS_SM, 1, palette::border_strong().fade(fade));
    c.draw_text_in(Fonts::SMALL, shown.inset_xy(9, 0), Align::Left, text, palette::text().fade(fade));
    card
}

/// Draws a sunken (inset) panel, e.g. a list or editor background.
pub fn sunken(c: &mut Canvas, rect: Rect, radius: i32) {
    c.fill_rounded_rect(rect, radius, palette::surface_sunken());
    c.stroke_rounded_rect(rect, radius, 1, Color::WHITE.with_alpha(20));
}

/// Draws a horizontal separator line.
pub fn separator(c: &mut Canvas, x: i32, y: i32, len: i32) {
    c.hline(x, y, len, Color::WHITE.with_alpha(18));
}

/// Draws the shared keyboard focus ring. Apps use this instead of inventing a
/// per-surface outline, so focus looks the same wherever Tab can reach.
pub fn focus_ring(c: &mut Canvas, rect: Rect, radius: i32, theme: &Theme) {
    c.stroke_rounded_rect(rect.outset(2), radius + 2, 2, theme.accent.with_alpha(190));
}

/// Draws an intentional empty/loading/error state in the shared language: a
/// quiet raised card, an accent rule, a short title and one line of guidance.
/// This is deliberately a text-first surface, not a blank page or a fabricated
/// illustration.
pub fn empty_state(c: &mut Canvas, rect: Rect, title: &str, body: &str, theme: &Theme) {
    let width = rect.w.min(380).max(180);
    let card = Rect::new(rect.x + (rect.w - width) / 2, rect.y + (rect.h - 112) / 2, width, 112);
    c.fill_rounded_rect(card, metrics::RADIUS_LG, palette::surface_raised().with_alpha(220));
    c.stroke_rounded_rect(card, metrics::RADIUS_LG, 1, palette::border().with_alpha(180));
    c.fill_rounded_rect(Rect::new(card.x + 20, card.y + 22, 28, 3), 1, theme.accent);
    c.draw_text_in(Fonts::LABEL, Rect::new(card.x + 20, card.y + 40, card.w - 40, 22), Align::Left, title, palette::text());
    c.draw_text_in(Fonts::SMALL, Rect::new(card.x + 20, card.y + 68, card.w - 40, 28), Align::Left, body, palette::text_dim());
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

/// Draws a toggle switch: the on track fills with the accent, and the knob
/// moves to the trailing edge.
pub fn toggle(c: &mut Canvas, rect: Rect, on: bool, hover: bool, theme: &Theme) {
    // The off track follows the current palette, so a switch stays legible in
    // both light and dark appearance instead of hard-coding a dark surface.
    let track = if on {
        theme.accent
    } else if hover {
        palette::surface_pressed()
    } else {
        palette::surface_sunken()
    };
    c.fill_rounded_rect(rect, metrics::RADIUS_SM, track);
    c.stroke_rounded_rect(rect, metrics::RADIUS_SM, 1, if on { theme.accent_lo.with_alpha(200) } else { palette::border_strong() });
    let knob_w = rect.h - 8;
    let knob = Rect::new(if on { rect.right() - knob_w - 4 } else { rect.x + 4 }, rect.y + 4, knob_w, knob_w);
    c.fill_rounded_rect(knob, metrics::RADIUS_XS, if on { Color::WHITE } else { palette::knob() });
}
