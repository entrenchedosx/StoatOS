//! The Alt+Tab overlay: one card per open window, the one that would receive
//! focus highlighted. It is drawn only while Alt is held during a switch
//! gesture, so it costs nothing at rest and damages only its own rectangle.

use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::color::Color;
use stoat_gfx::font::Align;
use stoat_gfx::geom::Rect;
use stoat_util::textsel;

use crate::ui::icons;
use crate::ui::theme::{Fonts, Theme, metrics, palette};
use crate::wm::window::Window;

const CARD_W: i32 = 138;
const CARD_H: i32 = 108;
const GAP: i32 = 10;
const PAD: i32 = 16;
const MAX_CARDS: usize = 8;

/// The window list for the overlay, most recently used first.
pub struct View<'a> {
    pub windows: Vec<&'a Window>,
    pub selected: usize,
}

/// How many cards fit on a screen of this width.
fn capacity(screen: Rect) -> usize {
    (((screen.w - 2 * PAD - 40) / (CARD_W + GAP)).max(1) as usize).min(MAX_CARDS)
}

/// The panel rectangle for `count` windows centred on the screen.
pub fn extent(screen: Rect, count: usize) -> Rect {
    let shown = count.min(capacity(screen)).max(1) as i32;
    let w = shown * CARD_W + (shown - 1) * GAP + 2 * PAD;
    let h = CARD_H + 2 * PAD;
    Rect::new(screen.x + (screen.w - w) / 2, screen.y + (screen.h - h) / 2, w, h)
}

pub fn paint(c: &mut Canvas, screen: Rect, view: &View, theme: &Theme) {
    let count = view.windows.len();
    if count == 0 {
        return;
    }
    let panel = extent(screen, count);
    c.fill_rounded_rect(panel.translate(0, 3), metrics::RADIUS_OVERLAY, Color::BLACK.with_alpha(90));
    c.fill_rounded_rect(panel, metrics::RADIUS_OVERLAY, palette::surface_raised().with_alpha(240));
    c.stroke_rounded_rect(panel, metrics::RADIUS_OVERLAY, 1, palette::border_strong());
    let cap = capacity(screen);
    let start = textsel::window_start(count, view.selected, cap);
    for (slot, window) in view.windows.iter().enumerate().skip(start).take(cap) {
        let x = panel.x + PAD + (slot - start) as i32 * (CARD_W + GAP);
        let card = Rect::new(x, panel.y + PAD, CARD_W, CARD_H);
        let selected = slot == view.selected;
        c.fill_rounded_rect(
            card,
            metrics::RADIUS_LG,
            if selected { palette::surface_pressed() } else { palette::surface().with_alpha(170) },
        );
        if selected {
            c.stroke_rounded_rect(card, metrics::RADIUS_LG, 2, theme.accent);
        }
        let icon = Rect::new(card.x + (CARD_W - metrics::ICON_APP * 2) / 2, card.y + 12, metrics::ICON_APP * 2, metrics::ICON_APP * 2);
        icons::draw_app_icon(c, window.kind.icon(), icon, theme);
        let minimized = window.is_minimized();
        let label = textsel::ellipsize(&window.title, 17);
        let color = if minimized { palette::text_faint() } else { palette::text() };
        c.draw_text_in(Fonts::SMALL, Rect::new(card.x + 6, card.bottom() - 38, CARD_W - 12, 18), Align::Center, &label, color);
        if minimized {
            c.draw_text_in(
                Fonts::SMALL,
                Rect::new(card.x + 6, card.bottom() - 20, CARD_W - 12, 16),
                Align::Center,
                "minimized",
                palette::text_faint(),
            );
        }
    }
}
