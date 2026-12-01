//! A progress bar for operations that know how far along they are, with an
//! indeterminate form for those that do not. It shows only what the caller
//! reports: it never advances on its own to look busy beyond the moving
//! indeterminate segment, which is labelled as such.

use alloc::format;
use alloc::string::String;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::font::Align;
use stoat_gfx::geom::Rect;

use crate::ui::theme::{Fonts, Theme, palette};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    done: u64,
    /// Zero means the total is not known (indeterminate).
    total: u64,
}

impl Progress {
    pub fn new(total: u64) -> Self {
        Self { done: 0, total }
    }

    pub fn indeterminate() -> Self {
        Self::new(0)
    }

    pub fn is_indeterminate(&self) -> bool {
        self.total == 0
    }

    /// Reports work completed so far. It never goes backwards past zero or
    /// beyond the total.
    pub fn set(&mut self, done: u64) {
        self.done = if self.total == 0 { done } else { done.min(self.total) };
    }

    pub fn advance(&mut self, by: u64) {
        self.set(self.done.saturating_add(by));
    }

    pub fn finished(&self) -> bool {
        self.total != 0 && self.done >= self.total
    }

    /// Completed fraction in thousandths (`None` while indeterminate).
    pub fn permille(&self) -> Option<u32> {
        (self.total != 0).then(|| ((u128::from(self.done) * 1000) / u128::from(self.total)) as u32)
    }

    pub fn label(&self) -> String {
        match self.permille() {
            Some(p) => format!("{}%", p / 10),
            None => String::from("Working..."),
        }
    }

    /// The filled part of `bar`, or for an indeterminate bar a segment that
    /// moves with `time_ms` (a quarter of the width, bouncing).
    pub fn fill(&self, bar: Rect, time_ms: u64) -> Rect {
        match self.permille() {
            Some(p) => Rect::new(bar.x, bar.y, bar.w * p as i32 / 1000, bar.h),
            None => {
                let seg = (bar.w / 4).max(1);
                let span = (bar.w - seg).max(1) as u64;
                let t = (time_ms / 8) % (2 * span);
                let offset = if t < span { t } else { 2 * span - t } as i32;
                Rect::new(bar.x + offset, bar.y, seg, bar.h)
            }
        }
    }

    pub fn paint(&self, canvas: &mut Canvas<'_>, bar: Rect, time_ms: u64, theme: &Theme) {
        canvas.fill_rounded_rect(bar, bar.h / 2, palette::surface_sunken());
        let fill = self.fill(bar, time_ms);
        if fill.w > 0 {
            canvas.fill_rounded_rect(fill, bar.h / 2, theme.accent);
        }
        canvas.stroke_rounded_rect(bar, bar.h / 2, 1, palette::border());
        canvas.draw_text_in(Fonts::SMALL, Rect::new(bar.x, bar.bottom() + 2, bar.w, 16), Align::Right, &self.label(), palette::text_dim());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractions_clamp_and_report_exactly() {
        let mut p = Progress::new(200);
        assert_eq!(p.permille(), Some(0));
        p.set(50);
        assert_eq!(p.permille(), Some(250));
        assert_eq!(p.label(), "25%");
        p.advance(1000);
        assert_eq!(p.permille(), Some(1000));
        assert!(p.finished());
        let mut big = Progress::new(u64::MAX);
        big.set(u64::MAX / 2);
        assert_eq!(big.permille(), Some(499), "no overflow with very large totals");
    }

    #[test]
    fn indeterminate_bars_say_so_and_move_inside_the_bar() {
        let p = Progress::indeterminate();
        assert!(p.is_indeterminate() && !p.finished());
        assert_eq!(p.label(), "Working...");
        let bar = Rect::new(10, 10, 200, 12);
        for t in (0..20_000).step_by(37) {
            let seg = p.fill(bar, t);
            assert!(seg.x >= bar.x && seg.right() <= bar.right(), "t={t}: {seg:?}");
        }
        assert_ne!(p.fill(bar, 0).x, p.fill(bar, 400).x, "it moves");
    }

    #[test]
    fn the_fill_matches_the_fraction() {
        let mut p = Progress::new(10);
        p.set(5);
        assert_eq!(p.fill(Rect::new(0, 0, 100, 10), 0).w, 50);
        p.set(10);
        assert_eq!(p.fill(Rect::new(0, 0, 100, 10), 0).w, 100);
    }
}
