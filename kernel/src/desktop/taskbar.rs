//! The top bar and the dock: launcher button, pinned applications, one button
//! per window, and the status area with the (clearly labelled) uptime and UTC
//! clock.
//!
//! The dock is floating liquid glass. Its icons magnify toward the pointer:
//! each icon owns a spring that chases a scale computed from its distance to
//! the pointer, the neighbours of a growing icon are pushed aside by exactly
//! the width it gained, and the pill grows to hold them, so the motion is one
//! continuous material rather than a row of independently resizing sprites.
//! Hit testing uses the icons' *resting* slots, so a target never moves under
//! the pointer that is aiming at it.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{self, Write as _};

use stoat_gfx::canvas::{Canvas, Surface};
use stoat_gfx::color::Color;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_gfx::liquid::Hotspot;
use stoat_gfx::spring::{ONE, Spring, fx};
use stoat_gfx::trig::cos_q10;

use stoat_util::datetime::{DateTime, MONTH_NAMES};
use stoat_util::dockpins::{self, PinRecord};

use crate::apps::AppKind;
use crate::ui::glass::{self, Touch};
use crate::ui::icons;
use crate::ui::motion::{DOCK_BOUNCE, DOCK_FOLLOW};
use crate::ui::theme::{Fonts, Theme, elevation, metrics, palette, surfaces};
use crate::wm::window::{Window, WindowId};

pub const HEIGHT: i32 = 66;
pub const PANEL_HEIGHT: i32 = crate::ui::theme::metrics::PANEL_HEIGHT;

const BUTTON_H: i32 = 44;
const BUTTON_GAP: i32 = 6;
const MAX_TASK_W: i32 = 48;
const MIN_TASK_W: i32 = 20;
const TRAY_UPTIME_W: i32 = 100;
const TRAY_CLOCK_W: i32 = 104;
/// Corner radius of the dock pill.
const DOCK_RADIUS: i32 = metrics::RADIUS_PILL;
/// Biggest icon scale under the pointer, and how far (pixels) the pointer's
/// influence reaches along the dock.
const MAGNIFY: i32 = ONE * 6 / 10;
const REACH: i32 = 104;
/// Pixels above the bar that magnified icons and their glow can reach.
const POP: i32 = 44;

/// Where a taskbar click landed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarHit {
    Launcher,
    /// A pinned application, by position in the dock.
    Pin(usize),
    Window(WindowId),
    Tray,
    /// The output volume indicator, present only when a sound device exists.
    Volume,
}

/// Upper bound on taskbar buttons. The window server caps an isolated session
/// at eight windows and the compatibility mode has six applications, so this is
/// slack. A fixed array keeps the geometry free of heap traffic: it is
/// recomputed on every hit test, every hover change and every paint (several
/// times per frame), which used to allocate and sort two vectors each time.
const MAX_TASK_BUTTONS: usize = 16;

/// Launcher, every pin, and every window button. The dock is painted and
/// stepped every frame; a fixed array keeps those hot paths allocation-free.
const MAX_SLOTS: usize = 1 + dockpins::MAX_PINS + MAX_TASK_BUTTONS;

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
    /// launcher and the pinned applications on its left.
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
    /// Sound is integrated into the panel only where a device is initialised,
    /// so an image without audio hardware draws exactly the panel it always did.
    pub audio: bool,
    pub volume: u32,
    pub muted: bool,
    /// Window-scene epoch the retained panel body must match. A clock tick
    /// leaves it unchanged, so only the live text needs repainting.
    pub backdrop_epoch: u64,
    /// The body may be built and reused on this paint. False for the
    /// same-frame reference pass and while the glass lab animates the whole
    /// backdrop, which must not read or mutate the retained body.
    pub retained: bool,
}

/// One pinned application in the dock.
#[derive(Clone)]
pub struct PinEntry {
    pub record: PinRecord,
    pub name: String,
    /// The built-in application this opens, if it is one.
    pub kind: Option<crate::apps::AppKind>,
    /// The package's icon, if it has a valid one (otherwise a generic icon).
    pub icon: Option<Rc<stoat_pkg::icon::Icon>>,
}

/// An icon of the dock, in order from the left: the launcher, the pins, then
/// the window buttons.
#[derive(Clone, Copy)]
enum Slot {
    Launcher,
    Pin(usize),
    Task(WindowId),
}

/// Dock slots in display order, built without touching the heap.
#[derive(Clone, Copy)]
struct SlotRects {
    items: [(Slot, Rect); MAX_SLOTS],
    len: usize,
}

impl SlotRects {
    const BLANK: (Slot, Rect) = (Slot::Launcher, Rect::new(0, 0, 0, 0));

    fn new() -> Self {
        Self { items: [Self::BLANK; MAX_SLOTS], len: 0 }
    }

    fn push(&mut self, slot: Slot, rect: Rect) {
        if self.len < MAX_SLOTS {
            self.items[self.len] = (slot, rect);
            self.len += 1;
        }
    }

    fn len(&self) -> usize {
        self.len
    }

    fn iter(&self) -> impl Iterator<Item = (Slot, Rect)> + '_ {
        self.items[..self.len].iter().copied()
    }
}

pub struct Taskbar {
    bar: Rect,
    pins: Vec<PinEntry>,
    /// Pointer x while it is over the dock, which magnifies the icons near it.
    pointer_x: Option<i32>,
    /// Pointer position for the glass highlight.
    pointer: Option<Point>,
    /// One magnification spring per slot (launcher, pins, window buttons).
    scales: Vec<Spring>,
    /// A launching pin's bounce, in pixels (negative is up), one per pin.
    bounces: Vec<Spring>,
    last_ms: Option<u64>,
    reduce_motion: bool,
    /// The panel's static body: elevation shadow, glass, rim light and the
    /// wordmark, rendered once per backdrop epoch. Repainting the panel is what
    /// a clock tick used to cost; only the live text is drawn over this now.
    body: Option<Surface>,
    body_ready: bool,
    /// Window-scene epoch the body was built against.
    body_epoch: u64,
}

impl Taskbar {
    pub fn new(screen: Size) -> Self {
        Self {
            bar: Rect::new(0, screen.h - HEIGHT, screen.w, HEIGHT),
            pins: Vec::new(),
            pointer_x: None,
            pointer: None,
            scales: Vec::new(),
            bounces: Vec::new(),
            last_ms: None,
            reduce_motion: false,
            body: None,
            body_ready: false,
            body_epoch: 0,
        }
    }

    /// Drops the retained panel body. The wallpaper, theme, palette or glass
    /// tier changed, so the glass under the panel's text is no longer valid.
    pub fn invalidate_panel(&mut self) {
        self.body_ready = false;
    }

    /// True when the retained panel body still matches `epoch`, so a repaint
    /// entirely inside the panel can copy it without recomposing the scene.
    pub fn body_current(&self, epoch: u64) -> bool {
        self.body_ready && self.body_epoch == epoch
    }

    pub fn set_pins(&mut self, pins: Vec<PinEntry>) {
        self.pins = pins;
        self.bounces.clear();
    }

    pub fn pins(&self) -> &[PinEntry] {
        &self.pins
    }

    pub fn set_reduce_motion(&mut self, on: bool) {
        self.reduce_motion = on;
        if on {
            // The next painted dock is the resting one: no magnification or
            // bounce spring may continue after the setting changed.
            for scale in &mut self.scales {
                scale.snap(ONE);
            }
            for bounce in &mut self.bounces {
                bounce.snap(0);
            }
        }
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

    /// The resting pill of the dock. A window-list layout change moves only
    /// this compact body and its buttons; the magnified icon travel above it
    /// is not part of the change.
    pub fn pill_rect(&self, windows: &[Window]) -> Rect {
        self.pill(windows)
    }

    /// The resting pill of the dock.
    fn pill(&self, windows: &[Window]) -> Rect {
        let total = self.task_rects(windows).dock_total();
        Rect::new((self.bar.w - total) / 2 - 8, self.bar.y + 2, total + 16, 58)
    }

    pub fn panel(&self) -> Rect {
        Rect::new(0, 0, self.bar.w, PANEL_HEIGHT)
    }

    pub fn contains(&self, p: Point) -> bool {
        self.bar.contains(p) || self.panel().contains(p)
    }

    /// Everything the dock can paint: the bar, the icons that grow above it and
    /// the glow and shadow around the pill. Damaged whenever the dock animates.
    pub fn extent(&self, windows: &[Window]) -> Rect {
        let pill = self.pill(windows);
        Rect::new((pill.x - 90).max(0), self.bar.y - POP, (pill.w + 180).min(self.bar.w), self.bar.h + POP)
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
        if crate::audio::present() && self.volume_button().contains(p) {
            return Some(TaskbarHit::Volume);
        }
        self.tray().contains(p).then_some(TaskbarHit::Tray)
    }

    /// The speaker indicator and its volume, immediately left of the clock.
    pub fn volume_button(&self) -> Rect {
        Rect::new(self.tray().x - 58, 0, 54, PANEL_HEIGHT)
    }

    /// Screen rectangle of the hit target (for hover damage).
    pub fn rect_of(&self, hit: TaskbarHit, windows: &[Window]) -> Rect {
        match hit {
            TaskbarHit::Launcher => self.launcher_button(),
            TaskbarHit::Tray => self.tray(),
            TaskbarHit::Volume => self.volume_button(),
            TaskbarHit::Pin(i) => self.pin_rect(windows, i),
            TaskbarHit::Window(id) => self.task_rects(windows).rect_of(id).unwrap_or_default(),
        }
    }

    /* ------------------------------------------------------------ motion */

    /// Tells the dock where the pointer is. Returns whether the dock needs
    /// repainting (the pointer entered, left or moved along it).
    pub fn pointer(&mut self, p: Point, windows: &[Window]) -> bool {
        let pill = self.pill(windows);
        let over = self.bar.contains(p) && p.x >= pill.x - 80 && p.x < pill.right() + 80;
        let (x, at) = if over { (Some(p.x), Some(p)) } else { (None, None) };
        // Repaint while the pointer is over the dock (the glass highlight follows
        // it) and once more when it leaves.
        let changed = x.is_some() || self.pointer_x.is_some();
        self.pointer_x = x;
        self.pointer = at;
        changed
    }

    /// Starts the bounce of pin `index`: a launch acknowledged in the dock.
    pub fn launch_feedback(&mut self, index: usize) {
        if self.reduce_motion || index >= self.pins.len() {
            return;
        }
        self.bounces.resize(self.pins.len(), Spring::at(0));
        self.bounces[index] = Spring { value: 0, velocity: -fx(210), target: 0 };
    }

    /// The scale an icon centred at `cx` is heading for given the pointer.
    fn target_scale(pointer_x: Option<i32>, cx: i32) -> i32 {
        let Some(px) = pointer_x else { return ONE };
        let d = (cx - px).abs();
        if d >= REACH {
            return ONE;
        }
        // Raised cosine: full under the pointer, none at the edge of its reach.
        let bump = (1024 + cos_q10(180 * d / REACH)) / 2; // 0..=1024
        ONE + (MAGNIFY as i64 * bump as i64 / 1024) as i32
    }

    /// The slots of the dock with their resting rectangles.
    fn slots(&self, windows: &[Window]) -> SlotRects {
        let mut slots = SlotRects::new();
        slots.push(Slot::Launcher, self.dock_launcher(windows));
        for i in 0..self.pins.len().min(dockpins::MAX_PINS) {
            slots.push(Slot::Pin(i), self.pin_rect(windows, i));
        }
        for (id, rect) in self.task_rects(windows).iter() {
            slots.push(Slot::Task(id), rect);
        }
        slots
    }

    /// Advances the magnification and bounce springs to `now_ms`. Returns
    /// whether anything is still moving (the dock must keep being repainted).
    pub fn step(&mut self, now_ms: u64, windows: &[Window]) -> bool {
        let dt = self.last_ms.map_or(0, |last| now_ms.saturating_sub(last).min(250) as u32);
        self.last_ms = Some(now_ms);
        // Idle: no pointer over the dock and nothing moving. This runs on every
        // pass of the desktop loop, so it must not allocate.
        if self.pointer_x.is_none() && self.scales.iter().all(|s| s.at_rest()) && self.bounces.iter().all(|s| s.at_rest()) {
            return false;
        }
        let slots = self.slots(windows);
        if self.scales.len() != slots.len() {
            self.scales = alloc::vec![Spring::at(ONE); slots.len()];
        }
        let mut moving = false;
        let pointer_x = self.pointer_x;
        let reduce_motion = self.reduce_motion;
        for (spring, (_, rect)) in self.scales.iter_mut().zip(slots.iter()) {
            let target = if reduce_motion { ONE } else { Self::target_scale(pointer_x, rect.center().x) };
            spring.set_target(target);
            moving |= spring.step(&DOCK_FOLLOW, dt);
        }
        for bounce in &mut self.bounces {
            moving |= bounce.step(&DOCK_BOUNCE, dt);
        }
        moving
    }

    /* ------------------------------------------------------------- paint */

    pub fn paint(&mut self, canvas: &mut Canvas, clip: Rect, state: &TaskbarState, theme: &Theme) {
        let per_us = crate::time::tsc_per_us().max(1);
        let started = crate::time::tsc_now();
        self.paint_panel(canvas, clip, state, theme);
        crate::latency::note_paint(crate::latency::PAINT_CHROME_PANEL, crate::time::tsc_now().saturating_sub(started) / per_us);
        let area = clip.intersection(&self.extent(state.windows));
        if area.is_empty() {
            return;
        }
        let slots = self.slots(state.windows);
        let scale_of = |index: usize| self.scales.get(index).map_or(ONE, |s| s.value.max(ONE * 9 / 10));
        // The pill grows by the width its icons gained, symmetrically.
        let extra: i32 = slots.iter().enumerate().map(|(i, (_, r))| (((scale_of(i) - ONE) as i64 * r.w as i64) >> 16) as i32).sum();
        let rest = self.pill(state.windows);
        let dock = Rect::new(rest.x - extra / 2, rest.y, rest.w + extra, rest.h);
        // Separator between the pinned applications and the running windows.
        let tasks_exist = slots.iter().any(|(s, _)| matches!(s, Slot::Task(_)));
        let separator = self.separator_x(&slots, extra, tasks_exist);

        // Elevation, then the glass, then what sits on it, then the light.
        let mut c = canvas.clipped(area);
        self.dock_material(&mut c, dock, separator);
        self.paint_items(&mut c, &slots, rest, extra, state, theme, per_us, area);

        let hot = self.pointer.map(|p| Hotspot { x: p.x, y: dock.y, radius: 110, strength: 150 });
        let boost = if self.pointer_x.is_some() { 36 } else { 0 };
        let light_started = crate::time::tsc_now();
        glass::light(&mut c, dock, DOCK_RADIUS, surfaces::DOCK, Touch { boost, hot, ..Touch::default() });
        crate::latency::note_paint(crate::latency::PAINT_CHROME_DOCK_LIGHT, crate::time::tsc_now().saturating_sub(light_started) / per_us);
    }

    /// The dock's buttons: one cell per slot, magnified by its spring, with its
    /// hover fill, icon, running indicator and label.
    #[allow(clippy::too_many_arguments)]
    fn paint_items(
        &self,
        c: &mut Canvas,
        slots: &SlotRects,
        rest: Rect,
        extra: i32,
        state: &TaskbarState,
        theme: &Theme,
        per_us: u64,
        area: Rect,
    ) {
        let started = crate::time::tsc_now();
        let mut shift = -extra / 2;
        for (index, (slot, rect)) in slots.iter().enumerate() {
            let s = self.scales.get(index).map_or(ONE, |s| s.value.max(ONE * 9 / 10));
            let grow = (((s - ONE) as i64 * rect.w as i64) >> 16) as i32;
            let slot_x = rect.x + shift;
            let width = rect.w + grow;
            shift += grow;
            let height = ((rect.h as i64 * s as i64) >> 16) as i32;
            // Icons grow upward from the dock floor.
            let cell = Rect::new(slot_x, rect.bottom() - height, width, height);
            let bounce = match slot {
                Slot::Pin(i) => self.bounces.get(i).map_or(0, |b| b.px()),
                _ => 0,
            };
            let cell = cell.translate(0, bounce);
            // The repaint's clip is this rectangle: a cell entirely outside it
            // contributes no pixels, so its icon, dot and label are not laid out
            // at all. This is what a window's shadow reaching the top of the
            // pill does — it repaints a strip above the buttons, and every
            // button used to be measured and drawn against it.
            if !cell.intersects(&area) {
                continue;
            }
            self.paint_slot(c, slot, cell, &rest, s, state, theme);
        }
        crate::latency::note_paint(crate::latency::PAINT_CHROME_DOCK_ITEMS, crate::time::tsc_now().saturating_sub(started) / per_us);
    }

    /// The dock's material: its elevation shadow, its glass, the gloss across
    /// the upper half and the separators. Everything here depends on the
    /// backdrop under `dock` and on `dock` itself, never on the buttons.
    fn dock_material(&self, c: &mut Canvas, dock: Rect, separator: Option<i32>) {
        let per_us = crate::time::tsc_per_us().max(1);
        let shadow_started = crate::time::tsc_now();
        glass::shadow(c, dock, DOCK_RADIUS, surfaces::DOCK, elevation::OVERLAY);
        let glass_started = crate::time::tsc_now();
        crate::latency::note_paint(crate::latency::PAINT_CHROME_DOCK_SHADOW, glass_started.saturating_sub(shadow_started) / per_us);
        glass::frost(c, dock, DOCK_RADIUS, surfaces::DOCK);
        crate::latency::note_paint(crate::latency::PAINT_CHROME_DOCK_GLASS, crate::time::tsc_now().saturating_sub(glass_started) / per_us);
        // A faint gloss across the upper half, as on a curved surface.
        let gloss = Rect::new(dock.x + 10, dock.y + 3, dock.w - 20, dock.h / 2 - 4);
        c.fill_rounded_rect(
            gloss,
            DOCK_RADIUS - 8,
            stoat_gfx::canvas::Paint::Vertical(Color::WHITE.with_alpha(16), Color::WHITE.with_alpha(0)),
        );
        if let Some(x) = separator {
            c.fill_rect(Rect::new(x, dock.y + 12, 1, dock.h - 24), Color::WHITE.with_alpha(46));
        }
    }

    /// The x of the separator between the pinned applications and the running
    /// windows, if the dock has both.
    fn separator_x(&self, slots: &SlotRects, extra: i32, tasks_exist: bool) -> Option<i32> {
        if !tasks_exist {
            return None;
        }
        let mut shift = -extra / 2;
        for (index, (slot, rect)) in slots.iter().enumerate() {
            let s = self.scales.get(index).map_or(ONE, |s| s.value.max(ONE * 9 / 10));
            let grow = (((s - ONE) as i64 * rect.w as i64) >> 16) as i32;
            let slot_x = rect.x + shift;
            shift += grow;
            if matches!(slot, Slot::Task(_)) {
                return Some(slot_x - 3);
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_slot(&self, c: &mut Canvas, slot: Slot, cell: Rect, rest: &Rect, scale: i32, state: &TaskbarState, theme: &Theme) {
        let size = ((crate::ui::theme::metrics::ICON_APP as i64 * scale as i64) >> 16) as i32;
        let icon = Rect::new(cell.x + (cell.w - size) / 2, cell.bottom() - size - 6 * scale / ONE, size, size);
        // Running indicator under the icon.
        let dot = |c: &mut Canvas, bright: bool, active: bool| {
            let color = if active { theme.accent } else { palette::text().with_alpha(if bright { 210 } else { 120 }) };
            c.fill_circle(cell.x + cell.w / 2, rest.bottom() - 3, if active { 3 } else { 2 }, color);
        };
        match slot {
            Slot::Launcher => {
                if state.launcher_open || state.hover == Some(TaskbarHit::Launcher) {
                    c.fill_rounded_rect(
                        cell.inset(1),
                        metrics::RADIUS_ICON,
                        Color::WHITE.with_alpha(if state.launcher_open { 40 } else { 24 }),
                    );
                }
                icons::draw_logo(c, icon.inset(1), theme);
            }
            Slot::Pin(i) => {
                let Some(pin) = self.pins.get(i) else { return };
                let hovered = state.hover == Some(TaskbarHit::Pin(i));
                if hovered {
                    c.fill_rounded_rect(cell.inset(1), metrics::RADIUS_ICON, Color::WHITE.with_alpha(20));
                }
                match (&pin.kind, &pin.icon) {
                    (Some(kind), _) => icons::draw_app_icon(c, kind.icon(), icon, theme),
                    (None, Some(img)) => icons::draw_rgba(c, img.width, img.height, &img.rgba, icon),
                    (None, None) => icons::draw_app_icon(c, icons::AppIcon::Package, icon, theme),
                }
                if let Some(kind) = pin.kind {
                    let mut running = false;
                    let mut front = false;
                    for w in state.windows.iter().filter(|w| w.kind == kind) {
                        running = true;
                        front |= state.focused == Some(w.id) && !w.is_minimized();
                    }
                    if running {
                        dot(c, true, front);
                    }
                }
            }
            Slot::Task(id) => {
                let Some(w) = state.windows.iter().find(|w| w.id == id) else { return };
                let active = state.focused == Some(w.id) && !w.is_minimized();
                let hovered = state.hover == Some(TaskbarHit::Window(w.id));
                let fill = if active {
                    Color::WHITE.with_alpha(34)
                } else if hovered {
                    Color::WHITE.with_alpha(22)
                } else {
                    Color::WHITE.with_alpha(10)
                };
                c.fill_rounded_rect(cell, metrics::RADIUS_ICON, fill);
                if w.is_minimized() {
                    // A minimised window is drawn dimmer: it is on its way back.
                    icons::draw_app_icon(c, w.kind.icon(), icon, theme);
                    c.fill_rounded_rect(icon, size_radius(size), Color::BLACK.with_alpha(70));
                } else {
                    icons::draw_app_icon(c, w.kind.icon(), icon, theme);
                }
                dot(c, !w.is_minimized(), active);
            }
        }
    }

    /// Builds the panel's retained body if the backdrop or theme changed.
    /// Returns false when it could not be built, in which case the caller
    /// paints the panel directly, exactly as before the body existed.
    fn ensure_panel_body(&mut self, canvas: &mut Canvas, panel: Rect, glass_rect: Rect, theme: &Theme, epoch: u64) -> bool {
        if self.body_ready && self.body_epoch == epoch {
            return true;
        }
        self.body_ready = false;
        // The body includes the pixels just below the panel so the blur at the
        // glass's lower edge samples the real backdrop instead of clamping.
        let region = Rect::new(0, 0, panel.w, panel.h + 40).intersection(&canvas.buffer_bounds());
        if region.is_empty() {
            return false;
        }
        let needs_surface = match self.body.as_ref() {
            Some(body) => body.size().w != region.w || body.size().h != region.h,
            None => true,
        };
        if needs_surface {
            self.body = Surface::try_new(region.w, region.h).ok();
        }
        let Some(body) = self.body.as_mut() else { return false };
        if !canvas.copy_out_rect(region, body, Point::new(0, 0)) {
            return false;
        }
        let mut b = body.canvas();
        let local_glass = glass_rect.translate(-region.x, -region.y);
        let read = region.translate(-region.x, -region.y);
        glass::shadow(&mut b, local_glass, 0, surfaces::PANEL, elevation::RAISED);
        if !glass::render_body(&mut b, local_glass, 0, surfaces::PANEL, read, (0, 0)) {
            return false;
        }
        glass::light(&mut b, local_glass, 0, surfaces::PANEL, Touch::default());
        icons::draw_logo(&mut b, Rect::new(12, 6, 18, 18), theme);
        b.draw_text_in(Fonts::BODY_MEDIUM, Rect::new(40, 0, 110, PANEL_HEIGHT), Align::Left, "StoatOS", palette::text());
        // A quiet accent mark separates the wordmark from the live context and
        // ties the panel to the selected identity color.
        b.fill_rounded_rect(Rect::new(130, PANEL_HEIGHT / 2 - 2, 4, 4), 2, theme.accent);
        self.body_epoch = epoch;
        self.body_ready = true;
        true
    }

    fn paint_panel(&mut self, canvas: &mut Canvas, clip: Rect, state: &TaskbarState, theme: &Theme) {
        let panel = self.panel();
        if !clip.intersects(&panel) {
            return;
        }
        // Repaint the whole panel, not only the damaged intersection: its glass
        // grid and the text over it must be recomputed from one readable
        // region, or a repaint of the focused-application label leaves a seam
        // beside the glyphs. Presentation is still limited to the damage.
        //
        // The glass, shadow, rim light and wordmark never change while the
        // wallpaper and theme hold, so they live in a retained body. A clock
        // tick then copies the body and draws the new text instead of building
        // the whole frosted panel again.
        let glass_rect = Rect::new(-24, -24, self.bar.w + 48, PANEL_HEIGHT + 24);
        let retained = state.retained && self.ensure_panel_body(canvas, panel, glass_rect, theme, state.backdrop_epoch);
        let mut c = canvas.clipped(panel);
        if retained {
            if let Some(body) = self.body.as_ref() {
                c.blit_opaque(body, Rect::new(0, 0, panel.w, panel.h), Point::new(0, 0));
            }
        } else {
            // The glass extends past the screen on three sides, so only its lower
            // edge has a lens and catches light.
            glass::shadow(&mut c, glass_rect, 0, surfaces::PANEL, elevation::RAISED);
            glass::frost(&mut c, glass_rect, 0, surfaces::PANEL);
            glass::light(&mut c, glass_rect, 0, surfaces::PANEL, Touch::default());
            icons::draw_logo(&mut c, Rect::new(12, 6, 18, 18), theme);
            c.draw_text_in(Fonts::BODY_MEDIUM, Rect::new(40, 0, 110, PANEL_HEIGHT), Align::Left, "StoatOS", palette::text());
            c.fill_rounded_rect(Rect::new(130, PANEL_HEIGHT / 2 - 2, 4, 4), 2, theme.accent);
        }
        if state.hover == Some(TaskbarHit::Launcher) {
            c.fill_rounded_rect(self.launcher_button().inset_xy(1, 3), metrics::RADIUS_MD, Color::WHITE.with_alpha(22));
        }
        if state.hover == Some(TaskbarHit::Tray) {
            c.fill_rounded_rect(self.tray().inset_xy(2, 3), metrics::RADIUS_MD, Color::WHITE.with_alpha(22));
        }
        if state.hover == Some(TaskbarHit::Volume) {
            c.fill_rounded_rect(self.volume_button().inset_xy(2, 3), metrics::RADIUS_MD, Color::WHITE.with_alpha(22));
        }
        // The context: the application in front, or the desktop itself.
        let context = state
            .focused
            .and_then(|id| state.windows.iter().find(|w| w.id == id && !w.is_minimized()))
            .map_or("Desktop", |w| if w.kind == AppKind::External { w.title.as_str() } else { w.kind.name() });
        c.draw_text_in(Fonts::SMALL, Rect::new(142, 0, 240, PANEL_HEIGHT), Align::Left, context, palette::text_dim());
        // Format into a stack buffer: the tray changes on every repaint, and
        // the settled paint path must not allocate for its clock string.
        let mut text = TextBuf::<96>::new();
        match state.wall_clock {
            Some(now) => {
                write_clock(&mut text, &now, state.clock_24h).ok();
            }
            None => {
                text.push_str("Uptime ");
                write_uptime(&mut text, state.uptime_secs).ok();
            }
        }
        c.draw_text_in(Fonts::SMALL, Rect::new(self.bar.w - 285, 0, 265, PANEL_HEIGHT), Align::Right, text.as_str(), palette::text());
        // Output level: three bars that fill with the gain, and the value. Only
        // drawn when the machine has a sound device.
        if state.audio {
            let button = self.volume_button();
            let level = if state.muted { 0 } else { state.volume };
            for (index, height) in [4, 8, 12].into_iter().enumerate() {
                let threshold = (index as u32 + 1) * 100 / 3;
                let bar = Rect::new(button.x + 5 + index as i32 * 4, button.y + 22 - height, 3, height);
                let color = if level >= threshold { palette::text() } else { Color::WHITE.with_alpha(46) };
                c.fill_rounded_rect(bar, 1, color);
            }
            let mut label = TextBuf::<8>::new();
            if state.muted {
                label.push_str("mute");
            } else {
                write!(label, "{}%", state.volume).ok();
            }
            let color = if state.muted { palette::text_dim() } else { palette::text() };
            c.draw_text_in(Fonts::SMALL, Rect::new(button.x + 20, 0, button.w - 20, PANEL_HEIGHT), Align::Left, label.as_str(), color);
        }
    }
}

fn size_radius(size: i32) -> i32 {
    size / 4
}

/// A fixed-size text buffer for paint-time labels. It never allocates; the
/// capacity is a compile-time bound, and an overlong write truncates.
struct TextBuf<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> TextBuf<N> {
    const fn new() -> Self {
        Self { bytes: [0; N], len: 0 }
    }

    fn push_str(&mut self, text: &str) {
        let room = N.saturating_sub(self.len);
        let take = text.len().min(room);
        self.bytes[self.len..self.len + take].copy_from_slice(&text.as_bytes()[..take]);
        self.len += take;
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> fmt::Write for TextBuf<N> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.push_str(text);
        Ok(())
    }
}

/// `H:MM:SS` (or `D d HH:MM` once past a day).
fn write_uptime(out: &mut impl fmt::Write, secs: u64) -> fmt::Result {
    let (d, h, m, s) = (secs / 86_400, secs / 3_600 % 24, secs / 60 % 60, secs % 60);
    if d > 0 { write!(out, "{d}d {h:02}:{m:02}") } else { write!(out, "{h}:{m:02}:{s:02}") }
}

fn write_clock(out: &mut impl fmt::Write, now: &DateTime, clock_24h: bool) -> fmt::Result {
    write!(out, "{} {} · UTC   ", MONTH_NAMES[usize::from(now.month - 1)], now.day)?;
    write_clock_time(out, now, clock_24h)
}

fn write_clock_time(out: &mut impl fmt::Write, now: &DateTime, clock_24h: bool) -> fmt::Result {
    if clock_24h {
        write!(out, "{:02}:{:02}", now.hour, now.minute)
    } else {
        let (h12, suffix) = match now.hour {
            0 => (12, "AM"),
            1..=11 => (now.hour, "AM"),
            12 => (12, "PM"),
            h => (h - 12, "PM"),
        };
        write!(out, "{h12}:{:02} {suffix}", now.minute)
    }
}
