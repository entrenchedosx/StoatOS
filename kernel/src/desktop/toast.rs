//! Notification toasts shown above the taskbar's right edge.
//!
//! Policy (how many, how long, deduplication) lives in the host-tested
//! [`stoat_util::notices`] queue; this module only lays the cards out, paints
//! them and maps a click to the card under it.

use stoat_gfx::canvas::Canvas;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect};
use stoat_util::notices::{MAX_VISIBLE, NoticeQueue};

use stoat_gfx::spring::{ONE, ease_out_cubic, to_alpha};

use crate::ui::glass::{self, Touch};
use crate::ui::motion::TOAST_SLIDE_MS;
use crate::ui::theme::{Fonts, Theme, metrics, palette, surfaces};

const WIDTH: i32 = 344;
const HEIGHT: i32 = 74;
const GAP: i32 = 10;
const MARGIN: i32 = 14;
const RADIUS: i32 = metrics::RADIUS_LG;
const ACCENT_BAR: i32 = 4;
/// How long a notification takes to slide in, and to slide away at the end of
/// its life.
const SLIDE_MS: u64 = TOAST_SLIDE_MS;

pub struct Toasts {
    queue: NoticeQueue,
    /// Right edge and taskbar top of the screen the cards are anchored to.
    right: i32,
    anchor_top: i32,
    /// Uptime at the last `expire`, the clock the slide animations run on.
    now_ms: u64,
    /// Reduced motion: notifications appear and disappear without sliding.
    reduce_motion: bool,
}

impl Toasts {
    pub fn new(screen_width: i32, anchor_top: i32) -> Self {
        Self { queue: NoticeQueue::new(), right: screen_width, anchor_top, now_ms: 0, reduce_motion: false }
    }

    pub fn push(&mut self, now_ms: u64, title: &str, message: &str) -> bool {
        crate::log::info!("desktop", "notice: {title}: {message}");
        self.queue.push(now_ms, title, message)
    }

    pub fn expire(&mut self, now_ms: u64) -> bool {
        self.now_ms = now_ms;
        self.queue.expire(now_ms)
    }

    /// How far (0..=ONE) notice `notice` is into appearing or, near the end of
    /// its life, disappearing.
    fn presence(&self, expires_ms: u64) -> i32 {
        if self.reduce_motion {
            return ONE;
        }
        let born = expires_ms.saturating_sub(stoat_util::notices::LIFETIME_MS);
        let age = self.now_ms.saturating_sub(born);
        let left = expires_ms.saturating_sub(self.now_ms);
        let t = age.min(left).min(SLIDE_MS) as i32 * ONE / SLIDE_MS as i32;
        ease_out_cubic(t)
    }

    pub fn set_reduce_motion(&mut self, on: bool) {
        self.reduce_motion = on;
    }

    /// Whether a visible card actually occupies `rect`. Unlike [`extent`](Self::extent),
    /// which covers every position a card may take, this ignores the empty
    /// space between the right edge and a window that ends just short of it.
    pub fn occupies(&self, rect: Rect) -> bool {
        let count = self.queue.visible().len();
        (0..count).any(|index| self.card(index, count).intersects(&rect))
    }

    /// Whether any notification is sliding in or out and needs repainting.
    pub fn is_animating(&self) -> bool {
        self.queue.visible().iter().any(|n| self.presence(n.expires_ms) < ONE)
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
            // Slide in from the right and fade in; the same on the way out.
            let presence = self.presence(notice.expires_ms);
            let card = card.translate((((ONE - presence) as i64 * 44) >> 16) as i32, 0);
            let fade = to_alpha(presence);
            glass::shadow(&mut c, card, RADIUS, surfaces::NOTIFICATION, ((230 * presence as i64) >> 16) as u32);
            glass::frost_faded(&mut c, card, RADIUS, surfaces::NOTIFICATION, fade);
            c.fill_rounded_rect(Rect::new(card.x + 6, card.y + 12, ACCENT_BAR, card.h - 24), 2, theme.accent.fade(fade));

            let text_x = card.x + 6 + ACCENT_BAR + 12;
            let text_w = card.w - (text_x - card.x) - 14;
            let mut title = notice.title.clone();
            if notice.repeats > 1 {
                title.push_str(&alloc::format!("  ×{}", notice.repeats));
            }
            let title = Fonts::BODY_MEDIUM.ellipsize(&title, text_w);
            c.draw_text_in(Fonts::BODY_MEDIUM, Rect::new(text_x, card.y + 10, text_w, 20), Align::Left, &title, palette::text().fade(fade));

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
            c.draw_text_in(
                Fonts::SMALL,
                Rect::new(text_x, card.y + 32, text_w, 18),
                Align::Left,
                first.trim_end(),
                palette::text_dim().fade(fade),
            );
            if !rest.trim().is_empty() {
                let second = Fonts::SMALL.ellipsize(rest.trim(), text_w);
                c.draw_text_in(
                    Fonts::SMALL,
                    Rect::new(text_x, card.y + 50, text_w, 18),
                    Align::Left,
                    &second,
                    palette::text_dim().fade(fade),
                );
            }
            glass::light(&mut c, card, RADIUS, surfaces::NOTIFICATION, Touch { dim: 255 - fade, ..Touch::default() });
        }
    }
}
