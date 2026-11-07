//! Notification toasts shown above the taskbar's right edge.
//!
//! Policy (how many, how long, deduplication) lives in the host-tested
//! [`tiger_util::notices`] queue; this module only lays the cards out, paints
//! them and maps a click to the card under it.

use tiger_gfx::canvas::{Canvas, Paint};
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect};
use tiger_util::notices::{MAX_VISIBLE, NoticeQueue};

use crate::ui::theme::{Fonts, Theme, palette};

const WIDTH: i32 = 344;
const HEIGHT: i32 = 74;
const GAP: i32 = 10;
const MARGIN: i32 = 14;
const RADIUS: i32 = 10;
const ACCENT_BAR: i32 = 4;

pub struct Toasts {
    queue: NoticeQueue,
    /// Right edge and taskbar top of the screen the cards are anchored to.
    right: i32,
    anchor_top: i32,
}

impl Toasts {
    pub fn new(screen_width: i32, anchor_top: i32) -> Self {
        Self { queue: NoticeQueue::new(), right: screen_width, anchor_top }
    }

    pub fn push(&mut self, now_ms: u64, title: &str, message: &str) -> bool {
        crate::log::info!("desktop", "notice: {title}: {message}");
        self.queue.push(now_ms, title, message)
    }

    pub fn expire(&mut self, now_ms: u64) -> bool {
        self.queue.expire(now_ms)
    }

    /// Screen area every possible card lives in; damaged whenever the set of
    /// notices changes so removals repaint what was underneath.
    pub fn extent(&self) -> Rect {
        let rows = MAX_VISIBLE as i32;
        let height = rows * HEIGHT + (rows - 1) * GAP + 2 * MARGIN;
        Rect::new(self.right - WIDTH - 2 * MARGIN, self.anchor_top - height, WIDTH + 2 * MARGIN, height)
    }

    /// Card `index` of `count`, oldest on top and the newest nearest the taskbar.
    fn card(&self, index: usize, count: usize) -> Rect {
        let from_bottom = (count - 1 - index) as i32;
        Rect::new(self.right - WIDTH - MARGIN, self.anchor_top - MARGIN - HEIGHT - from_bottom * (HEIGHT + GAP), WIDTH, HEIGHT)
    }

    /// Dismisses the card under `p`. Returns true when the press hit a card.
    pub fn press(&mut self, p: Point) -> bool {
        let count = self.queue.visible().len();
        match (0..count).find(|&i| self.card(i, count).contains(p)) {
            Some(index) => self.queue.dismiss(index),
            None => false,
        }
    }

    pub fn paint(&self, canvas: &mut Canvas, clip: Rect, theme: &Theme) {
        let notices = self.queue.visible();
        if notices.is_empty() || !self.extent().intersects(&clip) {
            return;
        }
        let mut c = canvas.clipped(clip);
        for (index, notice) in notices.iter().enumerate() {
            let card = self.card(index, notices.len());
            if !card.intersects(&clip) {
                continue;
            }
            c.fill_rounded_rect(card.outset(1), RADIUS + 1, Color::rgba(0, 0, 0, 120));
            c.fill_rounded_rect(card, RADIUS, Paint::Vertical(palette::SURFACE_RAISED, palette::SURFACE));
            c.stroke_rounded_rect(card, RADIUS, 1, palette::BORDER_STRONG);
            c.fill_rect(Rect::new(card.x + 6, card.y + 12, ACCENT_BAR, card.h - 24), theme.accent);

            let text_x = card.x + 6 + ACCENT_BAR + 12;
            let text_w = card.w - (text_x - card.x) - 14;
            let mut title = notice.title.clone();
            if notice.repeats > 1 {
                title.push_str(&alloc::format!("  ×{}", notice.repeats));
            }
            let title = Fonts::BODY_MEDIUM.ellipsize(&title, text_w);
            c.draw_text_in(Fonts::BODY_MEDIUM, Rect::new(text_x, card.y + 10, text_w, 20), Align::Left, &title, palette::TEXT);

            // Two lines of body text; the second is ellipsized.
            let message = notice.message.as_str();
            let mut split = Fonts::SMALL.fit(message, text_w);
            if split < message.len()
                && let Some(space) = message[..split].rfind(' ')
                && space > split / 2
            {
                split = space;
            }
            let (first, rest) = message.split_at(split);
            c.draw_text_in(Fonts::SMALL, Rect::new(text_x, card.y + 32, text_w, 18), Align::Left, first.trim_end(), palette::TEXT_DIM);
            if !rest.trim().is_empty() {
                let second = Fonts::SMALL.ellipsize(rest.trim(), text_w);
                c.draw_text_in(Fonts::SMALL, Rect::new(text_x, card.y + 50, text_w, 18), Align::Left, &second, palette::TEXT_DIM);
            }
        }
    }
}
