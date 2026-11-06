//! The taskbar: launcher button, one button per window, and the status tray
//! with the (clearly labelled) uptime and UTC clock.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use tiger_gfx::canvas::{Canvas, Paint};
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect, Size};
use tiger_util::datetime::{DateTime, MONTH_NAMES};

use crate::ui::icons;
use crate::ui::theme::{Fonts, Theme, palette};
use crate::wm::window::{Window, WindowId};

pub const HEIGHT: i32 = 46;
const LAUNCHER_W: i32 = 112;
const BUTTON_H: i32 = 34;
const BUTTON_GAP: i32 = 6;
const MAX_TASK_W: i32 = 176;
const MIN_TASK_W: i32 = 52;
const TRAY_UPTIME_W: i32 = 100;
const TRAY_CLOCK_W: i32 = 104;

/// Where a taskbar click landed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarHit {
    Launcher,
    Window(WindowId),
    Tray,
}

/// What the taskbar needs to know to draw itself.
pub struct TaskbarState<'a> {
    pub windows: &'a [Window],
    pub focused: Option<WindowId>,
    pub launcher_open: bool,
    pub hover: Option<TaskbarHit>,
    pub uptime_secs: u64,
    pub wall_clock: Option<DateTime>,
    pub clock_24h: bool,
}

pub struct Taskbar {
    bar: Rect,
}

impl Taskbar {
    pub fn new(screen: Size) -> Self {
        Self { bar: Rect::new(0, screen.h - HEIGHT, screen.w, HEIGHT) }
    }

    pub fn rect(&self) -> Rect {
        self.bar
    }

    pub fn launcher_button(&self) -> Rect {
        Rect::new(self.bar.x + 8, self.bar.y + (HEIGHT - BUTTON_H) / 2, LAUNCHER_W, BUTTON_H)
    }

    /// The tray area (uptime + clock), flush right.
    pub fn tray(&self) -> Rect {
        let w = TRAY_UPTIME_W + TRAY_CLOCK_W + 24;
        Rect::new(self.bar.right() - w, self.bar.y, w, HEIGHT)
    }

    fn uptime_rect(&self) -> Rect {
        let tray = self.tray();
        Rect::new(tray.x + 8, tray.y, TRAY_UPTIME_W, HEIGHT)
    }

    fn clock_rect(&self) -> Rect {
        let tray = self.tray();
        Rect::new(tray.right() - 8 - TRAY_CLOCK_W, tray.y, TRAY_CLOCK_W, HEIGHT)
    }

    /// Rectangles of the per-window buttons. Buttons stay in creation order
    /// (window id), not stacking order, so they do not jump around when the
    /// focused window changes.
    pub fn task_rects(&self, windows: &[Window]) -> Vec<(WindowId, Rect)> {
        let start = self.launcher_button().right() + 18;
        let end = self.tray().x - 12;
        let n = windows.len() as i32;
        if n == 0 {
            return Vec::new();
        }
        let width = ((end - start + BUTTON_GAP) / n - BUTTON_GAP).clamp(MIN_TASK_W, MAX_TASK_W);
        let mut ids: Vec<WindowId> = windows.iter().map(|w| w.id).collect();
        ids.sort_unstable();
        ids.into_iter()
            .enumerate()
            .map(|(i, id)| (id, Rect::new(start + i as i32 * (width + BUTTON_GAP), self.bar.y + (HEIGHT - BUTTON_H) / 2, width, BUTTON_H)))
            .collect()
    }

    pub fn hit_test(&self, p: Point, windows: &[Window]) -> Option<TaskbarHit> {
        if !self.bar.contains(p) {
            return None;
        }
        if self.launcher_button().contains(p) {
            return Some(TaskbarHit::Launcher);
        }
        if let Some((id, _)) = self.task_rects(windows).into_iter().find(|(_, r)| r.contains(p)) {
            return Some(TaskbarHit::Window(id));
        }
        self.tray().contains(p).then_some(TaskbarHit::Tray)
    }

    /// Screen rectangle of the hit target (for hover damage).
    pub fn rect_of(&self, hit: TaskbarHit, windows: &[Window]) -> Rect {
        match hit {
            TaskbarHit::Launcher => self.launcher_button(),
            TaskbarHit::Tray => self.tray(),
            TaskbarHit::Window(id) => self.task_rects(windows).into_iter().find(|(w, _)| *w == id).map_or(Rect::default(), |(_, r)| r),
        }
    }

    pub fn paint(&self, canvas: &mut Canvas, clip: Rect, state: &TaskbarState, theme: &Theme) {
        let area = clip.intersection(&self.bar);
        if area.is_empty() {
            return;
        }
        let mut c = canvas.clipped(area);
        c.fill_rect_paint(self.bar, Paint::Vertical(Color::rgba(26, 28, 34, 246), Color::rgba(14, 15, 18, 250)));
        c.hline(self.bar.x, self.bar.y, self.bar.w, palette::BORDER_STRONG.with_alpha(200));

        // Launcher button.
        let lb = self.launcher_button();
        let lb_state = if state.launcher_open {
            palette::SURFACE_PRESSED
        } else if state.hover == Some(TaskbarHit::Launcher) {
            palette::SURFACE_HOVER
        } else {
            palette::SURFACE_RAISED
        };
        c.fill_rounded_rect(lb, 8, lb_state);
        c.stroke_rounded_rect(lb, 8, 1, if state.launcher_open { theme.accent } else { palette::BORDER });
        icons::draw_logo(&mut c, Rect::new(lb.x + 6, lb.y + 5, 24, 24), theme);
        c.draw_text_in(Fonts::BODY_MEDIUM, Rect::new(lb.x + 38, lb.y, lb.w - 44, lb.h), Align::Left, "TigerOS", palette::TEXT);

        c.vline(lb.right() + 9, self.bar.y + 11, HEIGHT - 22, palette::BORDER);

        // Window buttons.
        for (id, rect) in self.task_rects(state.windows) {
            let Some(w) = state.windows.iter().find(|w| w.id == id) else { continue };
            let active = state.focused == Some(w.id) && !w.is_minimized();
            let hovered = state.hover == Some(TaskbarHit::Window(w.id));
            let fill = if active {
                palette::SURFACE_PRESSED
            } else if hovered {
                palette::SURFACE_HOVER
            } else {
                palette::SURFACE_RAISED.with_alpha(150)
            };
            c.fill_rounded_rect(rect, 8, fill);
            if active {
                c.fill_rounded_rect(Rect::new(rect.x + 10, rect.bottom() - 3, rect.w - 20, 3), 1, theme.accent);
            }
            icons::draw_app_icon(&mut c, w.kind.icon(), Rect::new(rect.x + 8, rect.y + (rect.h - 20) / 2, 20, 20), theme);
            let text_color = if w.is_minimized() {
                palette::TEXT_FAINT
            } else if active {
                palette::TEXT
            } else {
                palette::TEXT_DIM
            };
            if rect.w > 70 {
                c.draw_text_in(Fonts::BODY, Rect::new(rect.x + 34, rect.y, rect.w - 40, rect.h), Align::Left, &w.title, text_color);
            }
        }

        // Tray: uptime and clock, each labelled.
        let tray = self.tray();
        c.vline(tray.x, self.bar.y + 11, HEIGHT - 22, palette::BORDER);
        let up = self.uptime_rect();
        c.draw_text_in(Fonts::CAPTION, Rect::new(up.x, up.y + 6, up.w, 14), Align::Left, "UPTIME", palette::TEXT_FAINT);
        c.draw_text_in(
            Fonts::BODY_MEDIUM,
            Rect::new(up.x, up.y + 20, up.w, 18),
            Align::Left,
            &format_uptime(state.uptime_secs),
            palette::TEXT_DIM,
        );

        let clock = self.clock_rect();
        match state.wall_clock {
            Some(now) => {
                let (time, date) = format_clock(&now, state.clock_24h);
                c.draw_text_in(Fonts::CAPTION, Rect::new(clock.x, clock.y + 6, clock.w, 14), Align::Right, &date, palette::TEXT_FAINT);
                c.draw_text_in(Fonts::BODY_MEDIUM, Rect::new(clock.x, clock.y + 20, clock.w, 18), Align::Right, &time, palette::TEXT);
            }
            None => {
                c.draw_text_in(Fonts::CAPTION, Rect::new(clock.x, clock.y + 6, clock.w, 14), Align::Right, "CLOCK", palette::TEXT_FAINT);
                c.draw_text_in(
                    Fonts::BODY_MEDIUM,
                    Rect::new(clock.x, clock.y + 20, clock.w, 18),
                    Align::Right,
                    "not set",
                    palette::TEXT_DIM,
                );
            }
        }
    }
}

/// `H:MM:SS` (or `D d HH:MM` once past a day).
pub fn format_uptime(secs: u64) -> String {
    let (d, h, m, s) = (secs / 86_400, secs / 3_600 % 24, secs / 60 % 60, secs % 60);
    if d > 0 { format!("{d}d {h:02}:{m:02}") } else { format!("{h}:{m:02}:{s:02}") }
}

/// Returns `(time, date line)` for the clock. The date line states the zone.
pub fn format_clock(now: &DateTime, clock_24h: bool) -> (String, String) {
    let date = format!("{} {} · UTC", MONTH_NAMES[usize::from(now.month - 1)], now.day);
    let time = if clock_24h {
        format!("{:02}:{:02}", now.hour, now.minute)
    } else {
        let (h12, suffix) = match now.hour {
            0 => (12, "AM"),
            1..=11 => (now.hour, "AM"),
            12 => (12, "PM"),
            h => (h - 12, "PM"),
        };
        format!("{h12}:{:02} {suffix}", now.minute)
    };
    (time, date)
}
