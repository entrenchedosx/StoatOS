//! The taskbar: launcher button, one button per window, and the status tray
//! with the (clearly labelled) uptime and UTC clock.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use tiger_gfx::canvas::Canvas;
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect, Size};
use tiger_util::datetime::{DateTime, MONTH_NAMES};
use tiger_util::dockpins::PinRecord;

use crate::ui::glass::{self, Material};
use crate::ui::icons;
use crate::ui::theme::{Fonts, Theme, palette};
use crate::wm::window::{Window, WindowId};

pub const HEIGHT: i32 = 66;
pub const PANEL_HEIGHT: i32 = crate::ui::theme::metrics::PANEL_HEIGHT;

const BUTTON_H: i32 = 44;
const BUTTON_GAP: i32 = 6;
const MAX_TASK_W: i32 = 48;
const MIN_TASK_W: i32 = 20;
const TRAY_UPTIME_W: i32 = 100;
const TRAY_CLOCK_W: i32 = 104;

/// Where a taskbar click landed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarHit {
    Launcher,
    /// A pinned application, by position in the dock.
    Pin(usize),
    Window(WindowId),
    Tray,
}

/// Upper bound on taskbar buttons. The window server caps an isolated session
/// at eight windows and the compatibility mode has six applications, so this is
/// slack. A fixed array keeps the geometry free of heap traffic: it is
/// recomputed on every hit test, every hover change and every paint (several
/// times per frame), which used to allocate and sort two vectors each time.
const MAX_TASK_BUTTONS: usize = 16;

/// Geometry of the per-window taskbar buttons, computed without allocating.
#[derive(Clone, Copy, Debug)]
pub struct TaskRects {
    items: [(WindowId, Rect); MAX_TASK_BUTTONS],
    len: usize,
    /// Space reserved on the dock's left for the launcher and the pins.
    lead: i32,
}

impl TaskRects {
    const BLANK: (WindowId, Rect) = (0, Rect::new(0, 0, 0, 0));

    fn new(lead: i32) -> Self {
        Self { items: [Self::BLANK; MAX_TASK_BUTTONS], len: 0, lead }
    }

    pub fn first(&self) -> Option<(WindowId, Rect)> {
        if self.len > 0 { Some(self.items[0]) } else { None }
    }

    pub fn last(&self) -> Option<(WindowId, Rect)> {
        self.len.checked_sub(1).map(|index| self.items[index])
    }

    pub fn iter(&self) -> impl Iterator<Item = (WindowId, Rect)> + '_ {
        self.items[..self.len].iter().copied()
    }

    /// Screen rectangle of the button for window `id`, if it has one.
    pub fn rect_of(&self, id: WindowId) -> Option<Rect> {
        self.iter().find(|(window, _)| *window == id).map(|(_, rect)| rect)
    }

    /// Width of the dock's body: the buttons plus the space reserved for the
    /// launcher and the two pinned applications on its left.
    fn dock_total(&self) -> i32 {
        match (self.first(), self.last()) {
            (Some((_, first)), Some((_, last))) => last.right() - first.x + self.lead,
            _ => self.lead,
        }
    }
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

/// One pinned application in the dock.
#[derive(Clone)]
pub struct PinEntry {
    pub record: PinRecord,
    pub name: String,
    /// The built-in application this opens, if it is one.
    pub kind: Option<crate::apps::AppKind>,
    /// The package's icon, if it has a valid one (otherwise a generic icon).
    pub icon: Option<Rc<tiger_pkg::icon::Icon>>,
}

pub struct Taskbar {
    bar: Rect,
    pins: Vec<PinEntry>,
}

impl Taskbar {
    pub fn new(screen: Size) -> Self {
        Self { bar: Rect::new(0, screen.h - HEIGHT, screen.w, HEIGHT), pins: Vec::new() }
    }

    pub fn set_pins(&mut self, pins: Vec<PinEntry>) {
        self.pins = pins;
    }

    pub fn pins(&self) -> &[PinEntry] {
        &self.pins
    }

    /// Width reserved for the launcher button and the pins: 56 for the
    /// launcher plus 54 per pin (164 with the two default pins).
    fn lead(&self) -> i32 {
        56 + 54 * self.pins.len() as i32
    }

    pub fn rect(&self) -> Rect {
        self.bar
    }

    pub fn launcher_button(&self) -> Rect {
        Rect::new(8, 0, 104, PANEL_HEIGHT)
    }

    /// The tray area (uptime + clock), flush right.
    pub fn tray(&self) -> Rect {
        let w = TRAY_UPTIME_W + TRAY_CLOCK_W + 24;
        Rect::new(self.bar.right() - w, 0, w, PANEL_HEIGHT)
    }

    /// Rectangles of the per-window buttons. Buttons stay in creation order
    /// (window id), not stacking order, so they do not jump around when the
    /// focused window changes. Windows beyond [`MAX_TASK_BUTTONS`] get no button
    /// (the window server's own limit is lower than this array).
    pub fn task_rects(&self, windows: &[Window]) -> TaskRects {
        let lead = self.lead();
        let mut rects = TaskRects::new(lead);
        let count = windows.len().min(MAX_TASK_BUTTONS);
        if count == 0 {
            return rects;
        }
        let n = count as i32;
        let start = 12;
        let end = self.bar.w - 12;
        let width = ((end - start - lead + BUTTON_GAP) / n - BUTTON_GAP).clamp(MIN_TASK_W, MAX_TASK_W);
        // Creation order is window id order; the windows themselves are in
        // stacking order, which changes on every focus. Sorting the small stack
        // array avoids the two heap allocations a collected vector needed.
        let mut ids: [WindowId; MAX_TASK_BUTTONS] = [0; MAX_TASK_BUTTONS];
        for (slot, window) in ids.iter_mut().zip(windows) {
            *slot = window.id;
        }
        ids[..count].sort_unstable();
        let start = (self.bar.w - n * (width + BUTTON_GAP) - lead) / 2 + lead;
        let y = self.bar.y + crate::ui::theme::metrics::SPACE;
        for (index, id) in ids[..count].iter().enumerate() {
            rects.items[index] = (*id, Rect::new(start + index as i32 * (width + BUTTON_GAP), y, width, BUTTON_H));
        }
        rects.len = count;
        rects
    }

    fn dock_launcher(&self, windows: &[Window]) -> Rect {
        let total = self.task_rects(windows).dock_total();
        Rect::new((self.bar.w - total) / 2, self.bar.y + crate::ui::theme::metrics::SPACE, 44, 44)
    }

    fn pin_rect(&self, windows: &[Window], i: usize) -> Rect {
        self.dock_launcher(windows).translate(54 * (i as i32 + 1), 0)
    }

    pub fn panel(&self) -> Rect {
        Rect::new(0, 0, self.bar.w, PANEL_HEIGHT)
    }

    pub fn contains(&self, p: Point) -> bool {
        self.bar.contains(p) || self.panel().contains(p)
    }

    pub fn hit_test(&self, p: Point, windows: &[Window]) -> Option<TaskbarHit> {
        if !self.contains(p) {
            return None;
        }
        if self.dock_launcher(windows).contains(p) || Rect::new(0, 0, 120, PANEL_HEIGHT).contains(p) {
            return Some(TaskbarHit::Launcher);
        }
        for i in 0..self.pins.len() {
            if self.pin_rect(windows, i).contains(p) {
                return Some(TaskbarHit::Pin(i));
            }
        }
        if let Some((id, _)) = self.task_rects(windows).iter().find(|(_, r)| r.contains(p)) {
            return Some(TaskbarHit::Window(id));
        }
        self.tray().contains(p).then_some(TaskbarHit::Tray)
    }

    /// Screen rectangle of the hit target (for hover damage).
    pub fn rect_of(&self, hit: TaskbarHit, windows: &[Window]) -> Rect {
        match hit {
            TaskbarHit::Launcher => self.launcher_button(),
            TaskbarHit::Tray => self.tray(),
            TaskbarHit::Pin(i) => self.pin_rect(windows, i),
            TaskbarHit::Window(id) => self.task_rects(windows).rect_of(id).unwrap_or_default(),
        }
    }

    pub fn paint(&self, canvas: &mut Canvas, clip: Rect, state: &TaskbarState, theme: &Theme) {
        // Top panel is independently clipped so normal window damage cannot erase it.
        {
            let mut c = canvas.clipped(clip.intersection(&self.panel()));
            // The panel carries small text over whatever the wallpaper is: dense material.
            glass::frost(&mut c, self.panel(), 0, Material::Dense);
            c.hline(0, PANEL_HEIGHT - 1, self.bar.w, Color::WHITE.with_alpha(30));
            c.hline(0, 0, self.bar.w, Color::WHITE.with_alpha(14));
            if state.hover == Some(TaskbarHit::Launcher) {
                c.fill_rounded_rect(self.launcher_button().inset(2), 5, Color::WHITE.with_alpha(14));
            }
            if state.hover == Some(TaskbarHit::Tray) {
                c.fill_rounded_rect(self.tray().inset(2), 5, Color::WHITE.with_alpha(14));
            }
            icons::draw_logo(&mut c, Rect::new(12, 5, 20, 20), theme);
            c.draw_text_in(Fonts::BODY_MEDIUM, Rect::new(40, 0, 110, PANEL_HEIGHT), Align::Left, "TigerOS", palette::TEXT);
            // The context: the application in front, or the desktop itself.
            let context = state
                .focused
                .and_then(|id| state.windows.iter().find(|w| w.id == id && !w.is_minimized()))
                .map_or("Desktop", |w| w.kind.name());
            c.draw_text_in(Fonts::SMALL, Rect::new(142, 0, 240, PANEL_HEIGHT), Align::Left, context, palette::TEXT_DIM);
            let text = match state.wall_clock {
                Some(now) => {
                    let (time, date) = format_clock(&now, state.clock_24h);
                    format!("{}   {}", date, time)
                }
                None => format!("Uptime {}", format_uptime(state.uptime_secs)),
            };
            c.draw_text_in(Fonts::SMALL, Rect::new(self.bar.w - 285, 0, 265, PANEL_HEIGHT), Align::Right, &text, palette::TEXT);
        }
        let area = clip.intersection(&self.bar);
        if area.is_empty() {
            return;
        }
        let mut c = canvas.clipped(area);
        let tasks = self.task_rects(state.windows);
        let total = tasks.dock_total();
        let dock = Rect::new((self.bar.w - total) / 2 - 8, self.bar.y + 2, total + 16, 58);
        c.fill_rounded_rect(dock.translate(0, 6).outset(2), 20, Color::BLACK.with_alpha(34));
        c.fill_rounded_rect(dock.translate(0, 3).outset(1), 18, Color::BLACK.with_alpha(52));
        glass::frost(&mut c, dock, 18, Material::Clear);
        glass::rim(&mut c, dock, 18, 52);
        let lb = Rect::new(dock.x + 8, self.bar.y + crate::ui::theme::metrics::SPACE, 44, 44);
        if state.launcher_open || state.hover == Some(TaskbarHit::Launcher) {
            c.fill_rounded_rect(lb, 9, palette::SURFACE_HOVER);
        }
        icons::draw_logo(&mut c, lb.inset(6), theme);
        for (i, pin) in self.pins.iter().enumerate() {
            let r = self.pin_rect(state.windows, i);
            if state.hover == Some(TaskbarHit::Pin(i)) {
                c.fill_rounded_rect(r, 8, palette::SURFACE_HOVER);
            }
            match (&pin.kind, &pin.icon) {
                (Some(kind), _) => icons::draw_app_icon(&mut c, kind.icon(), r.centered(32, 32), theme),
                (None, Some(icon)) => icons::draw_rgba(&mut c, icon.width, icon.height, &icon.rgba, r.centered(32, 32)),
                (None, None) => icons::draw_app_icon(&mut c, icons::AppIcon::Package, r.centered(32, 32), theme),
            }
        }
        // Window buttons.
        for (id, rect) in tasks.iter() {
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
            icons::draw_app_icon(
                &mut c,
                w.kind.icon(),
                rect.centered(crate::ui::theme::metrics::ICON_APP, crate::ui::theme::metrics::ICON_APP),
                theme,
            );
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
