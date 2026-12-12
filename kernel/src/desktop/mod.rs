//! Stoat Desktop: the shell that ties the window manager, taskbar, launcher,
//! desktop shortcuts and cursor together and paints the screen.
//!
//! The desktop never draws directly to the display. State changes record
//! *damage* (screen rectangles that need repainting); [`Desktop::paint`]
//! recomposes just those rectangles from back to front: wallpaper, shortcuts,
//! windows, taskbar, launcher, cursor.

#[cfg(feature = "glass-lab")]
mod glass_lab;
/// The StoatGlass comparison scene is a developer diagnostic, not a desktop
/// feature. A product build compiles it out and uses this no-op stand-in, so
/// the rest of the shell does not need a second code path.
#[cfg(not(feature = "glass-lab"))]
mod glass_lab {
    use stoat_gfx::canvas::Canvas;
    use stoat_gfx::geom::Rect;

    use crate::ui::theme::Theme;

    #[derive(Clone, Copy, Debug, Default)]
    pub struct GlassLab;

    impl GlassLab {
        pub fn is_visible(self) -> bool {
            false
        }

        pub fn advance(&mut self) {}

        pub fn motion_extent(self, _screen: Rect) -> Rect {
            Rect::default()
        }

        pub fn paint(&self, _canvas: &mut Canvas, _screen: Rect, _theme: &Theme) {}
    }
}
pub mod launcher;
pub mod settings;
pub mod settings_channel;
pub mod shortcuts;
pub mod switcher;
pub mod taskbar;
pub mod toast;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::canvas::{Canvas, Surface};
use stoat_gfx::font::Align;
use stoat_gfx::geom::{MAX_REGION_RECTS, Point, Rect, Region, Size};
use stoat_gfx::spring::{ONE, Spring};
use stoat_input::{Button, InputEvent, Key, KeyEvent, Modifiers, PointerEvent, PointerKind};
use stoat_util::datetime::DateTime;
use stoat_util::dockpins::{self, PinRecord};
use stoat_vfs::{VfsError, path};

use crate::ui::wallpaper::WallpaperStyle;

use crate::apps::{AppKind, Request};
use crate::drivers::ps2;
use crate::ui::cursor::{CursorKind, Cursors};
use crate::ui::glass::{self};
use crate::ui::menu::{ContextMenu, MenuEvent, MenuItem};
use crate::ui::motion::{self, OVERLAY_OPEN, OVERLAY_SHADOW, TOOLTIP_DELAY_MS};
use crate::ui::theme::{Fonts, Theme, metrics, palette};
use crate::ui::wallpaper;
use crate::ui::widgets;
use crate::wm::window::SnapSide;
use crate::wm::window::{Hit, TitleButton, WindowId};
use crate::wm::{Env, SystemAction, WindowManager};
use glass_lab::GlassLab;
use launcher::{Launcher, Outcome};
use settings::Settings;
use shortcuts::Shortcuts;
use taskbar::{Taskbar, TaskbarHit, TaskbarState};
use toast::Toasts;

/// Quiet time after the last settings change before they are written to disk.
const SETTINGS_PERSIST_DELAY_MS: u64 = 500;
/// Paint passes before the shell paint allocation audit starts. The first
/// passes build retained window bodies and glass caches.
const PAINT_AUDIT_WARMUP: u32 = 3;
/// Paint pass at which the shell reports its post-warm-up allocations.
const PAINT_AUDIT_FRAMES: u32 = 24;
/// Scene reconstruction distance beyond the glass reach, so the last lens or
/// blur sample of every presented pixel has a rebuilt neighbour. A client
/// damage starts below the title bar, so the guard must also cover that offset:
/// the glass of a window whose frame lies above the damage still samples the
/// strip between the frame and the client.
const SCENE_GUARD: i32 = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
enum MenuOwner {
    Desktop,
    Window(WindowId),
    /// A pinned dock entry (by position): its menu offers Unpin.
    Pin(usize),
    /// A launcher row: its menu offers Pin or Unpin.
    Entry(PinRecord),
}

/// Where the dock's pins are saved (plain text, see `stoat_util::dockpins`).
const PINS_FILE: &str = "/home/stoat/.dock-pins";
/// How often installed pins are checked against the installed applications.
const PIN_CHECK_MS: u64 = 1500;

struct Tooltip {
    label: String,
    anchor: Rect,
    since_ms: u64,
    visible: bool,
}

pub struct Desktop {
    screen: Rect,
    settings: Settings,
    applied: Settings,
    /// Picture slot revision last rendered, so replacing the picture while the
    /// style stays `Picture` still repaints the desktop.
    picture_generation: u64,
    theme: Theme,
    wallpaper: Surface,
    cursors: Cursors,
    wm: WindowManager,
    taskbar: Taskbar,
    launcher: Launcher,
    shortcuts: Shortcuts,
    glass_lab: GlassLab,
    /// Uptime at which the comparison scene may advance its animated tile.
    lab_due_ms: u64,
    toasts: Toasts,
    menu: ContextMenu,
    menu_owner: Option<MenuOwner>,
    pointer: Point,
    cursor_kind: CursorKind,
    tooltip: Option<Tooltip>,
    tooltip_suppressed: bool,
    task_hover: Option<TaskbarHit>,
    /// Layout signature of the task buttons: count and creation-order ids.
    /// Focus and title changes keep it; an open, close or restore moves the
    /// buttons and needs the whole dock extent instead of two button rects.
    tasks_layout: u64,
    damage: Region,
    /// Bumped when window damage can change pixels inside the panel body's
    /// backdrop strip. A client that presents below the panel does not bump
    /// it, so the retained body survives a busy terminal's repaint stream.
    panel_epoch: u64,
    last_uptime_secs: u64,
    last_clock_minute: Option<u8>,
    /// Uptime at which changed settings must reach the disk, if any are waiting.
    persist_due: Option<u64>,
    /// Revision of a client submission being applied; announced to clients.
    submission: Option<u64>,
    announce: bool,
    /// Uptime and wall clock last given to `update`, for painting the tray.
    tray_inputs: Option<(u64, Option<DateTime>)>,
    actions: Vec<SystemAction>,
    /// Super was pressed and nothing else has been pressed since: releasing
    /// it now is a tap that toggles the launcher.
    meta_tap: bool,
    /// What the Alt+Tab overlay last showed (its rectangle and a signature of
    /// the windows and selection), so only real changes cause repaints.
    switcher_shown: Option<(Rect, u64)>,
    /// Uptime of the last check that pinned installed applications still exist.
    pins_checked_ms: u64,
    /// Consecutive checks that found a pinned package missing.
    pins_missing: u8,
    /// Opening motion of the context menu, the tooltip and the launcher.
    menu_anim: Spring,
    tooltip_anim: Spring,
    launcher_anim: Spring,
    /// Uptime at the last `update`, for the springs above.
    anim_ms: Option<u64>,
    /// Paint passes since boot and the heap allocations they made after the
    /// warm-up. Read by the headless budget gate.
    paints: u32,
    paint_allocations: u64,
    /// Paint passes taken while no spring or window animation is moving, and
    /// the allocations those settled repaints made. This is the steady-state
    /// hot path the budget gate requires to be allocation-free.
    settled_paints: u32,
    settled_allocations: u64,
    /// Cumulative reports at two settled checkpoints. Equal totals mean the
    /// second window painted without allocating; a larger later total is
    /// per-repaint churn, not one-time cache warm-up.
    settled_audit_at: [u32; 5],
    /// App surface presentations seen by the shell. A repaint immediately after
    /// one includes a window's new pixels, so it is not the pure shell path the
    /// settled audit is meant to measure.
    last_presentations: u64,
    /// Allocation breakdown of the most recent paint, and the settled totals.
    /// The shell figures count only allocations made by the desktop task while
    /// it was painting; `foreign` is the rest, which another task completed
    /// while the desktop was preempted. Keeping both makes the attribution
    /// visible instead of silently hiding cross-task work.
    last_backdrop_alloc: u64,
    last_window_alloc: u64,
    last_chrome_alloc: u64,
    last_taskbar_alloc: u64,
    last_overlay_alloc: u64,
    settled_backdrop_alloc: u64,
    settled_window_alloc: u64,
    settled_chrome_alloc: u64,
    settled_taskbar_alloc: u64,
    settled_overlay_alloc: u64,
    settled_foreign_alloc: u64,
}

/// Builds an [`Env`] borrowing only the fields it needs, so the window manager
/// can be borrowed mutably at the same time.
macro_rules! env {
    ($self:ident, $now:expr) => {
        Env { now_ms: $now, theme: &$self.theme, settings: &mut $self.settings }
    };
}

/// Renders the wallpaper the settings ask for. A user picture is read from the
/// kernel-owned slot, decoded by the same bounded JPEG decoder the Image Viewer
/// used, and logged with its real source dimensions; a missing or damaged file
/// falls back to Forest rather than leaving a blank desktop.
fn wallpaper_surface(size: Size, settings: &Settings, theme: &Theme) -> Surface {
    if settings.wallpaper == WallpaperStyle::Picture {
        match crate::fs::with(|vfs| vfs.read_file(wallpaper::PICTURE_PATH)) {
            Ok(bytes) => match wallpaper::render_picture(size, &bytes) {
                Ok((surface, width, height)) => {
                    crate::log::info!("desktop", "wallpaper picture path={} image={width}x{height}", wallpaper::PICTURE_PATH);
                    return surface;
                }
                Err(error) => crate::log::warn!("desktop", "wallpaper picture refused: {error}"),
            },
            Err(error) => crate::log::warn!("desktop", "wallpaper picture unreadable: {error}"),
        }
        crate::log::warn!("desktop", "wallpaper picture unavailable, using Forest");
        return wallpaper::render(size, WallpaperStyle::Forest, theme, taskbar::HEIGHT);
    }
    wallpaper::render(size, settings.wallpaper, theme, taskbar::HEIGHT)
}

impl Desktop {
    pub fn new(screen: Size, settings: Settings) -> Self {
        // The same-frame cache check is a deterministic fixture: springs that
        // depend on wall-clock time would make the reference and the presented
        // frame compare different points of an animation. Reduced motion also
        // exercises the settled geometry states this test is about; the animated
        // rasteriser is outside the retained-body path.
        #[cfg(feature = "glass-cache-check")]
        let mut settings = settings;
        #[cfg(feature = "glass-cache-check")]
        {
            settings.reduce_motion = true;
        }
        let theme = settings.theme();
        glass::set_tier(settings.glass.tier(crate::memory::stats().usable_bytes));
        crate::log::info!("desktop", "glass quality {} -> {}", settings.glass.name(), glass::tier().name());
        let mut taskbar = Taskbar::new(screen);
        taskbar.set_reduce_motion(settings.reduce_motion);
        let anchor_top = taskbar.rect().y;
        let work_area = Rect::new(0, taskbar::PANEL_HEIGHT, screen.w, anchor_top - taskbar::PANEL_HEIGHT);
        let started = crate::time::uptime_ms();
        let wallpaper = wallpaper_surface(screen, &settings, &theme);
        // The display's back buffer is the same size as the wallpaper.
        crate::accounting::DESKTOP_FIXED_BYTES.store(wallpaper.pixels().len() as u64 * 8, core::sync::atomic::Ordering::Relaxed);
        crate::log::info!("desktop", "wallpaper \"{}\" rendered in {} ms", settings.wallpaper.name(), crate::time::uptime_ms() - started);
        ps2::set_pointer_speed(settings.pointer_speed);
        crate::drivers::xhci::set_pointer_speed(settings.pointer_speed);
        crate::log::info!(
            "desktop",
            "settings in force: accent {}, wallpaper {}, pointer speed {}/16, clock {}, mode {}",
            crate::ui::theme::ACCENT_PRESETS[settings.accent].0,
            settings.wallpaper.name(),
            settings.pointer_speed,
            if settings.clock_24h { "24-hour" } else { "12-hour" },
            if settings.light { "light" } else { "dark" },
        );
        let stoatmc_installed = crate::fs::with(|vfs| vfs.metadata("/bin/stoatmc.elf")).is_ok();
        let mut desktop = Self {
            screen: Rect::new(0, 0, screen.w, screen.h),
            applied: settings.clone(),
            settings,
            picture_generation: settings_channel::picture_generation(),
            theme,
            wallpaper,
            cursors: Cursors::new(),
            wm: WindowManager::new(screen, work_area),
            launcher: Launcher::new(taskbar.rect().y, stoatmc_installed),
            taskbar,
            shortcuts: Shortcuts::new(work_area),
            glass_lab: GlassLab::default(),
            lab_due_ms: 0,
            toasts: Toasts::new(screen.w, anchor_top),
            menu: ContextMenu::default(),
            menu_owner: None,
            pointer: Point::new(screen.w / 2, screen.h / 2),
            cursor_kind: CursorKind::Arrow,
            tooltip: None,
            tooltip_suppressed: false,
            task_hover: None,
            tasks_layout: 0,
            damage: Region::new(),
            panel_epoch: 0,
            last_uptime_secs: u64::MAX,
            last_clock_minute: None,
            persist_due: None,
            submission: None,
            announce: false,
            tray_inputs: None,
            actions: Vec::new(),
            meta_tap: false,
            switcher_shown: None,
            pins_checked_ms: 0,
            pins_missing: 0,
            menu_anim: Spring::at(ONE),
            tooltip_anim: Spring::at(ONE),
            launcher_anim: Spring::at(ONE),
            anim_ms: None,
            paints: 0,
            paint_allocations: 0,
            settled_paints: 0,
            settled_allocations: 0,
            settled_audit_at: [12, 20, 40, 60, 80],
            last_presentations: 0,
            last_backdrop_alloc: 0,
            last_window_alloc: 0,
            last_chrome_alloc: 0,
            last_taskbar_alloc: 0,
            last_overlay_alloc: 0,
            settled_backdrop_alloc: 0,
            settled_window_alloc: 0,
            settled_chrome_alloc: 0,
            settled_taskbar_alloc: 0,
            settled_overlay_alloc: 0,
            settled_foreign_alloc: 0,
        };
        desktop.wm.set_reduce_motion(desktop.settings.reduce_motion);
        desktop.toasts.set_reduce_motion(desktop.settings.reduce_motion);
        settings_channel::publish(&desktop.settings, None);
        desktop.damage(desktop.screen);
        desktop.load_pins();
        desktop.log_layout();
        desktop
    }

    // ---- dock pins ----

    /// The saved pins, or the defaults when there is no (readable) file.
    fn saved_pins(&self) -> Vec<PinRecord> {
        match crate::fs::with(|vfs| vfs.read_file(PINS_FILE)) {
            Ok(bytes) => dockpins::parse(&String::from_utf8_lossy(&bytes)),
            Err(_) => dockpins::defaults(),
        }
    }

    /// A pin as the dock shows it, or `None` if what it names is gone.
    fn resolve_pin(record: &PinRecord) -> Option<taskbar::PinEntry> {
        match record {
            PinRecord::App(name) => {
                let kind = AppKind::ALL.into_iter().find(|kind| kind.name() == name)?;
                Some(taskbar::PinEntry { record: record.clone(), name: name.clone(), kind: Some(kind), icon: None })
            }
            PinRecord::Installed(id) => crate::fs::with(|vfs| {
                let app = stoat_pkg::load(vfs, id)?;
                let icon = stoat_pkg::load_icon(vfs, id).map(alloc::rc::Rc::new);
                Some(taskbar::PinEntry { record: record.clone(), name: app.manifest.name, kind: None, icon })
            }),
        }
    }

    /// Reads the pin file, drops pins whose application is gone (and rewrites
    /// the file without them), and shows the result in the dock.
    fn load_pins(&mut self) {
        let wanted = self.saved_pins();
        let entries: Vec<taskbar::PinEntry> = wanted.iter().filter_map(Self::resolve_pin).collect();
        if entries.len() != wanted.len() {
            let kept: Vec<PinRecord> = entries.iter().map(|e| e.record.clone()).collect();
            crate::log::info!("desktop", "dock: removed {} pin(s) whose application is gone", wanted.len() - kept.len());
            self.write_pins(&kept);
        }
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        crate::log::info!("desktop", "dock pins: {}", names.join(", "));
        self.launcher.set_pinned(entries.iter().map(|e| e.record.clone()).collect());
        self.taskbar.set_pins(entries);
        self.wm.touch_tasks();
        self.damage(self.taskbar.rect());
    }

    fn write_pins(&self, pins: &[PinRecord]) {
        if let Err(error) = crate::fs::with(|vfs| vfs.write_file(PINS_FILE, dockpins::serialize(pins).as_bytes())) {
            crate::log::warn!("desktop", "cannot save the dock pins: {error}");
        }
    }

    /// Pins or unpins and saves at once, so a power cut cannot lose the change.
    fn toggle_pin(&mut self, record: PinRecord, now_ms: u64) {
        let mut pins: Vec<PinRecord> = self.taskbar.pins().iter().map(|p| p.record.clone()).collect();
        match dockpins::toggle(&mut pins, &record) {
            Some(now_pinned) => {
                self.write_pins(&pins);
                crate::log::info!("desktop", "dock: {} {}", if now_pinned { "pinned" } else { "unpinned" }, record.key());
                self.load_pins();
            }
            None => {
                crate::log::info!("desktop", "dock: full, cannot pin {}", record.key());
                self.toasts.push(now_ms, "The dock is full", "Unpin an app to make room.");
                self.damage(self.toasts.extent());
            }
        }
    }

    /// Drops pins of uninstalled applications without waiting for a restart.
    fn check_pins(&mut self, now_ms: u64) {
        if now_ms.saturating_sub(self.pins_checked_ms) < PIN_CHECK_MS {
            return;
        }
        self.pins_checked_ms = now_ms;
        let gone = self.taskbar.pins().iter().any(|pin| match &pin.record {
            PinRecord::Installed(id) => crate::fs::with(|vfs| stoat_pkg::load(vfs, id)).is_none(),
            PinRecord::App(_) => false,
        });
        // An update replaces a package's files, so a check can land while the
        // manifest is briefly absent: the pin goes only after two misses in a row.
        if !gone {
            self.pins_missing = 0;
            return;
        }
        self.pins_missing += 1;
        if self.pins_missing >= 2 {
            self.pins_missing = 0;
            self.load_pins();
        }
    }

    /// Logs the geometry of the shell so external test tooling (and humans
    /// reading the serial log) can locate its controls.
    fn log_layout(&self) {
        let c = |r: Rect| r.center();
        let (lb, panel) = (self.taskbar.launcher_button(), self.launcher.panel());
        let (row0, row1) = (c(self.launcher.row_rect(0)), c(self.launcher.row_rect(1)));
        let (restart, shutdown) = (c(self.launcher.restart_rect()), c(self.launcher.shutdown_rect()));
        let shortcut0 = c(Shortcuts::cell(0));
        crate::log::info!(
            "desktop",
            "layout: screen={}x{} panel_h=30 taskbar_y={} launcher_button={},{} launcher_panel={},{},{},{} launcher_row0={},{} launcher_row_pitch={} launcher_restart={},{} launcher_shutdown={},{} shortcut0={},{} shortcut_pitch={} title_h={} button_w={} button_h={} button_margin={} button_gap={}",
            self.screen.w,
            self.screen.h,
            self.taskbar.rect().y,
            c(lb).x,
            c(lb).y,
            panel.x,
            panel.y,
            panel.w,
            panel.h,
            row0.x,
            row0.y,
            row1.y - row0.y,
            restart.x,
            restart.y,
            shutdown.x,
            shutdown.y,
            shortcut0.x,
            shortcut0.y,
            c(Shortcuts::cell(1)).y - shortcut0.y,
            crate::wm::window::TITLE_HEIGHT,
            crate::wm::window::BUTTON_W,
            crate::wm::window::BUTTON_H,
            crate::wm::window::BUTTON_MARGIN,
            crate::wm::window::BUTTON_GAP,
        );
    }

    /// Logs one line per dock entry for the external harness: the window ids it
    /// owns, whether it is pinned, focused, running, and its real rectangle.
    fn log_dock_entries(&self, rects: &taskbar::TaskRects) {
        let windows = self.wm.windows();
        let focused = self.wm.focused();
        for (index, pin) in self.taskbar.pins().iter().enumerate() {
            let ids: Vec<WindowId> =
                pin.kind.map_or_else(Vec::new, |kind| windows.iter().filter(|w| w.kind == kind).map(|w| w.id).collect());
            let rect = self.taskbar.rect_of(TaskbarHit::Pin(index), windows);
            self.log_dock_entry(&alloc::format!("pin{index}"), &pin.name, true, &ids, rect, focused);
        }
        for (id, rect) in rects.iter() {
            let kind = windows.iter().find(|w| w.id == id).map(|w| w.kind);
            let ids: Vec<WindowId> = kind.map_or_else(Vec::new, |kind| {
                if kind == AppKind::External { Vec::from([id]) } else { windows.iter().filter(|w| w.kind == kind).map(|w| w.id).collect() }
            });
            let app = kind.map_or("Application", |kind| kind.name());
            self.log_dock_entry(&alloc::format!("app{id}"), app, false, &ids, rect, focused);
        }
    }

    fn log_dock_entry(&self, key: &str, app: &str, pinned: bool, ids: &[WindowId], rect: Rect, focused: Option<WindowId>) {
        let is_focused = focused.is_some_and(|id| ids.contains(&id));
        let list = ids.iter().map(|id| alloc::format!("{id}")).collect::<Vec<_>>().join(",");
        crate::log::info!(
            "desktop",
            "dock entry={key} app={app} pinned={} focused={} running={} windows={} rect={},{},{},{}",
            u8::from(pinned),
            u8::from(is_focused),
            u8::from(!ids.is_empty()),
            if list.is_empty() { "-" } else { list.as_str() },
            rect.x,
            rect.y,
            rect.w,
            rect.h
        );
    }

    /// Opens an application window.
    pub fn open_app(&mut self, kind: AppKind, arg: Option<&str>, now_ms: u64) {
        self.wm.open(kind, arg, &mut env!(self, now_ms));
    }

    /// Takes a pending power action requested by the user, if any.
    pub fn take_action(&mut self) -> Option<SystemAction> {
        if self.actions.is_empty() { None } else { Some(self.actions.remove(0)) }
    }

    fn damage(&mut self, rect: Rect) {
        self.damage.add(rect.intersection(&self.screen));
    }

    /// Clamped drag-preview card in screen coordinates. Keeping this in one
    /// place lets pointer handling damage the old and new card, so moving a
    /// drag across window boundaries cannot leave ghost pixels behind.
    fn drag_preview_rect(&self) -> Option<(Rect, String)> {
        let (count, copy) = crate::drag::summary()?;
        let operation = if copy { "Copy" } else { "Move" };
        let label = format!("{count} item{}  ·  {operation}", if count == 1 { "" } else { "s" });
        let width = (Fonts::SMALL.text_width(&label) + 30).clamp(130, 320);
        let mut card = Rect::new(self.pointer.x + 16, self.pointer.y + 16, width, 30);
        card.x = card.x.clamp(6, (self.screen.w - card.w - 6).max(6));
        card.y = card.y.clamp(6, (self.taskbar.rect().y - card.h - 6).max(6));
        Some((card, label))
    }

    fn cursor_rect(&self) -> Rect {
        let sprite = self.cursors.sprite(self.cursor_kind);
        sprite.image.bounds().translate(self.pointer.x - sprite.hotspot.x, self.pointer.y - sprite.hotspot.y)
    }

    /// Returns the control under the pointer and a tooltip label. It reads the
    /// same geometry as painting and hit-testing, so a tooltip cannot be drawn
    /// for a control that is not actually there. No selection or focus changes.
    fn tooltip_target(&self, p: Point) -> Option<(String, Rect)> {
        if self.menu.is_open() || self.launcher.is_open() || self.wm.is_grabbing() || crate::drag::is_dragging() {
            return None;
        }
        if self.taskbar.contains(p) {
            let hit = self.taskbar.hit_test(p, self.wm.windows())?;
            let anchor = self.taskbar.rect_of(hit, self.wm.windows());
            let label = match hit {
                TaskbarHit::Launcher => String::from("Apps · Super"),
                TaskbarHit::Pin(i) => {
                    let pin = self.taskbar.pins().get(i)?;
                    let running = pin.kind.is_some_and(|kind| self.wm.windows().iter().any(|w| w.kind == kind));
                    if running { alloc::format!("Switch to {}", pin.name) } else { alloc::format!("Open {}", pin.name) }
                }
                TaskbarHit::Window(id) => {
                    let window = self.wm.windows().iter().find(|w| w.id == id)?;
                    if self.wm.focused() == Some(id) && !window.is_minimized() {
                        format!("Minimize {}", window.title)
                    } else {
                        format!("Switch to {}", window.title)
                    }
                }
                TaskbarHit::Tray => String::from("Time (UTC) · F1 for shortcuts"),
                TaskbarHit::Volume => {
                    let info = crate::audio::info();
                    if info.muted {
                        String::from("Audio muted · Click to change")
                    } else {
                        alloc::format!("Volume {}% · Click to change", info.volume)
                    }
                }
            };
            return Some((label, anchor));
        }
        for window in self.wm.windows().iter().rev() {
            if !window.frame.contains(p) {
                continue;
            }
            let Some(Hit::Button(button)) = window.hit_test(p) else { return None };
            let action = match button {
                TitleButton::Minimize => "Minimize",
                TitleButton::Maximize if window.is_maximized() => "Restore",
                TitleButton::Maximize => "Maximize",
                TitleButton::Close => "Close",
            };
            let anchor = window.button_rect(button).translate(window.frame.x, window.frame.y);
            return Some((format!("{action} — {}", window.title), anchor));
        }
        if self.settings.show_desktop_icons && !self.glass_lab.is_visible() {
            self.shortcuts.tooltip_at(p).map(|(anchor, label)| (label, anchor))
        } else {
            None
        }
    }

    fn tooltip_card(&self, tooltip: &Tooltip) -> Rect {
        widgets::tooltip_rect(tooltip.anchor, &tooltip.label, self.screen)
    }

    /// Removes a visible tooltip and damages only its card.
    fn clear_tooltip(&mut self) {
        if let Some(tooltip) = self.tooltip.take().filter(|tooltip| tooltip.visible) {
            self.damage(self.tooltip_card(&tooltip).outset(OVERLAY_SHADOW));
            crate::log::info!("desktop", "tooltip hidden");
        }
    }

    /// Updates the delayed hover tooltip. A target change starts a fresh delay;
    /// the timer is not reset while the pointer stays within the same control.
    fn refresh_tooltip(&mut self, now_ms: u64) {
        if self.tooltip_suppressed {
            return;
        }
        let target = self.tooltip_target(self.pointer);
        let same = match (&self.tooltip, &target) {
            (Some(tooltip), Some((label, anchor))) => tooltip.label == *label && tooltip.anchor == *anchor,
            _ => false,
        };
        if !same {
            self.clear_tooltip();
            if let Some((label, anchor)) = target {
                self.tooltip = Some(Tooltip { label, anchor, since_ms: now_ms, visible: false });
            }
            return;
        }
        if self.tooltip.as_ref().is_some_and(|tooltip| !tooltip.visible && now_ms.saturating_sub(tooltip.since_ms) >= TOOLTIP_DELAY_MS)
            && let Some(card) = self.tooltip.as_ref().map(|tooltip| self.tooltip_card(tooltip))
        {
            if let Some(tooltip) = &mut self.tooltip {
                tooltip.visible = true;
            }
            self.tooltip_anim = motion::enter(self.settings.reduce_motion);
            self.damage(card.outset(OVERLAY_SHADOW));
            let label = self.tooltip.as_ref().map_or("", |tooltip| tooltip.label.as_str());
            crate::log::info!("desktop", "tooltip shown: {label}");
            if self.settings.reduce_motion {
                crate::log::info!("desktop", "tooltip settled immediately (reduced motion)");
            }
        }
    }

    /* ---------------------------------------------------------------- input */

    pub fn handle_input(&mut self, event: InputEvent, now_ms: u64) {
        match event {
            InputEvent::Key(key) => self.on_key(key, now_ms),
            InputEvent::Pointer(pointer) => self.on_pointer(pointer, now_ms),
        }
    }

    fn on_key(&mut self, ev: KeyEvent, now_ms: u64) {
        self.on_key_inner(ev, now_ms);
        self.refresh_switcher();
    }

    /// Brings the Alt+Tab overlay up to date: repaints it when the window
    /// list or selection changed, and clears it when the gesture ended.
    fn refresh_switcher(&mut self) {
        let now = self.wm.switch_candidates().map(|(windows, selected)| {
            let mut signature = 0xcbf2_9ce4_8422_2325u64 ^ selected as u64;
            for w in &windows {
                for byte in w.title.bytes().chain(w.id.to_le_bytes()).chain([u8::from(w.is_minimized())]) {
                    signature = (signature ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
                }
            }
            let title = windows.get(selected).map(|w| w.title.clone()).unwrap_or_default();
            (switcher::extent(self.screen, windows.len()), signature, windows.len(), selected, title)
        });
        let shown = now.as_ref().map(|(rect, signature, ..)| (*rect, *signature));
        if shown == self.switcher_shown {
            return;
        }
        if let Some((rect, _)) = self.switcher_shown {
            self.damage(rect);
        }
        if let Some((rect, _)) = shown {
            self.damage(rect);
        }
        match &now {
            Some((_, _, count, selected, title)) => {
                crate::log::info!("desktop", "switcher: {count} window(s), selected {} \"{title}\"", selected + 1)
            }
            None => crate::log::info!("desktop", "switcher closed"),
        }
        self.switcher_shown = shown;
    }

    fn on_key_inner(&mut self, ev: KeyEvent, now_ms: u64) {
        self.clear_tooltip();
        // Test-only: a kernel-side chord arms the window-attach fault. Input
        // arrives from the PS/2 driver, so no userspace application can
        // synthesise it, and the handler itself exists only in a
        // `fault-test-gui-attach` build.
        #[cfg(feature = "fault-test-gui-attach")]
        if ev.pressed && !ev.repeat && ev.key == Key::F10 && ev.modifiers.ctrl() && ev.modifiers.alt() && ev.modifiers.shift() {
            self.wm.arm_attach_fault();
            return;
        }
        // A live drag owns the keyboard as well as the pointer. Escape is the
        // only action; this prevents Alt+Tab or application shortcuts from
        // changing focus underneath the captured gesture.
        if crate::drag::is_dragging() {
            if ev.pressed && !ev.repeat && ev.key == Key::Escape {
                crate::log::info!("desktop", "drag cancelled by Escape");
                let preview = self.drag_preview_rect().map(|(rect, _)| rect);
                let highlight = self.wm.drag_highlight();
                self.wm.cancel_external_drag(&mut env!(self, now_ms));
                if let Some(rect) = preview {
                    self.damage(rect);
                }
                if let Some(rect) = highlight {
                    self.damage(rect);
                }
                self.sync_cursor(false);
            }
            return;
        }
        // An open menu owns the keyboard. Keys it does not use (for example
        // Alt+Tab) dismiss it and still reach the desktop.
        if self.menu.is_open() {
            if !ev.pressed {
                return;
            }
            let outcome = self.menu.on_key(ev);
            if outcome == MenuEvent::Ignored {
                self.dismiss_menu();
            } else {
                self.menu_event(outcome, now_ms);
                return;
            }
        }
        // Releasing Alt ends an Alt+Tab gesture; the next one starts afresh.
        if !ev.pressed && matches!(ev.key, Key::LeftAlt | Key::RightAlt) {
            self.wm.end_switch();
        }
        // Super never reaches an application. Tapped alone it toggles the
        // launcher (on release, so Super+D and the arrows do not open it);
        // with another key it is a window shortcut.
        if matches!(ev.key, Key::LeftMeta | Key::RightMeta) {
            if ev.pressed && !ev.repeat {
                self.meta_tap = true;
            } else if !ev.pressed && core::mem::take(&mut self.meta_tap) {
                self.toggle_launcher();
            }
            return;
        }
        if ev.pressed && !ev.repeat && ev.modifiers.contains(Modifiers::META) {
            self.meta_tap = false;
            let handled = match ev.key {
                Key::D => {
                    self.wm.toggle_show_desktop(&mut env!(self, now_ms));
                    true
                }
                Key::Left => {
                    self.wm.snap_focused(SnapSide::Left, &mut env!(self, now_ms));
                    true
                }
                Key::Right => {
                    self.wm.snap_focused(SnapSide::Right, &mut env!(self, now_ms));
                    true
                }
                Key::Up => {
                    self.wm.grow_or_shrink_focused(true, &mut env!(self, now_ms));
                    true
                }
                Key::Down => {
                    self.wm.grow_or_shrink_focused(false, &mut env!(self, now_ms));
                    true
                }
                _ => false,
            };
            if handled {
                if self.launcher.is_open() {
                    self.toggle_launcher();
                }
                return;
            }
        }
        if ev.pressed && !ev.repeat {
            let m = ev.modifiers;
            match ev.key {
                Key::F1 => {
                    self.open_app(AppKind::Help, Some("shortcuts"), now_ms);
                    return;
                }
                Key::Tab if m.alt() => {
                    self.wm.cycle_focus(m.shift(), &mut env!(self, now_ms));
                    return;
                }
                Key::F4 if m.alt() => {
                    self.wm.close_focused(&mut env!(self, now_ms));
                    return;
                }
                Key::T if m.ctrl() && m.alt() => {
                    self.open_app(AppKind::Terminal, None, now_ms);
                    return;
                }
                #[cfg(feature = "glass-lab")]
                Key::G if m.ctrl() && m.alt() => {
                    self.toggle_glass_lab();
                    return;
                }
                #[cfg(feature = "glass-lab")]
                Key::L if m.ctrl() && m.alt() && self.glass_lab.is_visible() => {
                    self.toggle_glass_lab_light();
                    return;
                }
                _ => {}
            }
        }
        if self.launcher.is_open() {
            let mut dirty = Vec::new();
            let outcome = self.launcher.handle_key(ev, &mut |r| dirty.push(r));
            for r in dirty {
                self.damage(r);
            }
            if !self.launcher.is_open() {
                // Escape (or a launch) closed it: the dock launcher must stop
                // looking pressed, and the log records what happened.
                crate::log::info!("desktop", "launcher closed");
                let button = self.taskbar.launcher_button();
                self.damage(button);
                self.damage(self.taskbar.rect());
            }
            self.run_outcome(outcome, now_ms);
            return;
        }
        self.wm.handle_key(ev, &mut env!(self, now_ms), &mut self.actions);
    }

    fn toggle_launcher(&mut self) {
        if self.launcher.is_open() {
            self.damage(self.launcher.extent());
            self.launcher.close();
            crate::log::info!("desktop", "launcher closed");
        } else {
            let installed = crate::fs::with(|vfs| {
                stoat_pkg::list(vfs)
                    .0
                    .into_iter()
                    .map(|app| {
                        let icon = stoat_pkg::load_icon(vfs, &app.manifest.id);
                        (app.manifest.id, app.manifest.name, app.manifest.description, icon)
                    })
                    .collect()
            });
            self.launcher.set_installed(installed);
            self.launcher.open();
            self.launcher_anim = motion::enter(self.settings.reduce_motion);
            self.launcher.set_progress(self.launcher_anim.value);
            self.damage(self.launcher.extent());
            crate::log::info!("desktop", "launcher opened");
            if self.settings.reduce_motion {
                crate::log::info!("desktop", "launcher settled immediately (reduced motion)");
            }
        }
        let button = self.taskbar.launcher_button();
        self.damage(button);
        self.damage(self.taskbar.rect());
    }

    /// Shows or hides the StoatGlass comparison scene. The scene is painted
    /// below every window, so retained window bodies have to drop their
    /// backdrop cache before the next frame.
    #[cfg(feature = "glass-lab")]
    fn toggle_glass_lab(&mut self) {
        let visible = self.glass_lab.toggle();
        self.clear_tooltip();
        self.wm.invalidate_glass();
        self.damage(self.screen);
        if visible {
            crate::log::info!(
                "desktop",
                "glass lab visible: {} (one background tile drifting)",
                if self.glass_lab.is_light() { "light" } else { "dark" }
            );
        } else {
            crate::log::info!("desktop", "glass lab hidden");
        }
    }

    #[cfg(feature = "glass-lab")]
    fn toggle_glass_lab_light(&mut self) {
        let light = self.glass_lab.toggle_light();
        self.wm.invalidate_glass();
        self.damage(self.screen);
        crate::log::info!("desktop", "glass lab appearance: {}", if light { "light" } else { "dark" });
    }

    fn run_outcome(&mut self, outcome: Outcome, now_ms: u64) {
        match outcome {
            Outcome::Launch(kind) => {
                crate::log::info!("desktop", "launcher: open {}", kind.name());
                self.open_app(kind, None, now_ms);
                let button = self.taskbar.launcher_button();
                self.damage(button);
                self.damage(self.taskbar.rect());
            }
            Outcome::LaunchInstalled(id) => {
                crate::log::info!("desktop", "launcher: open installed app {id}");
                match crate::process::spawn_installed(&id, None) {
                    Ok(pid) => crate::log::info!("desktop", "installed app {id} isolated pid={pid}"),
                    Err(error) => {
                        self.toasts.push(now_ms, "Couldn't open the app", &alloc::format!("{error}"));
                        self.damage(self.toasts.extent());
                    }
                }
                self.damage(self.taskbar.launcher_button());
                self.damage(self.taskbar.rect());
            }
            Outcome::StoatMc => {
                crate::log::info!("desktop", "launcher: open StoatMC");
                match crate::process::spawn_path("/bin/stoatmc.elf") {
                    Ok(pid) => crate::log::info!("desktop", "StoatMC isolated pid={pid}"),
                    Err(error) => {
                        self.toasts.push(now_ms, "Couldn't open StoatMC", &alloc::format!("{error:?}"));
                        self.damage(self.toasts.extent());
                    }
                }
                self.damage(self.taskbar.launcher_button());
            }
            Outcome::TogglePin(record) => {
                self.toggle_pin(record, now_ms);
                self.damage(self.launcher.panel());
            }
            Outcome::PinMenu(record, at) => {
                let pinned = self.taskbar.pins().iter().any(|p| p.record == record);
                let label = if pinned { "Unpin from dock" } else { "Pin to dock" };
                self.open_menu_with(Vec::from([MenuItem::new(label, "")]), at, MenuOwner::Entry(record), "launcher entry");
            }
            Outcome::Restart => self.actions.push(SystemAction::Reboot),
            Outcome::Shutdown => self.actions.push(SystemAction::Shutdown),
            Outcome::Consumed | Outcome::Dismissed => {}
        }
    }

    fn on_pointer(&mut self, ev: PointerEvent, now_ms: u64) {
        if matches!(ev.kind, PointerKind::ButtonDown(_) | PointerKind::ButtonUp(_)) {
            crate::log::info!("desktop", "pointer button event {:?} at ({}, {})", ev.kind, ev.x, ev.y);
        }
        self.route_pointer(ev, now_ms);
        if ev.kind == PointerKind::Move {
            self.tooltip_suppressed = false;
            self.refresh_tooltip(now_ms);
        } else {
            // A click dismisses a tooltip; do not immediately schedule another
            // one under the stationary pointer. The next motion rearms it.
            self.tooltip_suppressed = true;
            self.clear_tooltip();
        }
    }

    fn route_pointer(&mut self, ev: PointerEvent, now_ms: u64) {
        let p = Point::new(ev.x, ev.y);
        crate::drag::note_pointer(
            ev.x,
            ev.y,
            match ev.kind {
                PointerKind::ButtonDown(Button::Left) => Some(true),
                PointerKind::ButtonUp(Button::Left) => Some(false),
                _ => None,
            },
        );
        let old_preview = self.drag_preview_rect();
        let old_highlight = self.wm.drag_highlight();
        if self.taskbar.pointer(p, self.wm.windows()) {
            let extent = self.taskbar.extent(self.wm.windows());
            self.damage(extent);
        }
        if p != self.pointer {
            // The cache-check image never paints the cursor, so it must not
            // report the cursor rectangles as damage either: they would put a
            // hover transition under the pointer into the glass comparison.
            if !cfg!(feature = "glass-cache-check") {
                let old = self.cursor_rect();
                self.damage(old);
            }
            self.pointer = p;
            if !cfg!(feature = "glass-cache-check") {
                let new = self.cursor_rect();
                self.damage(new);
            }
        }

        // A kernel-owned drag is not a window grab. The window manager still
        // routes its events, and the shell is the final desktop-drop handler.
        if crate::drag::is_dragging() {
            self.wm.handle_pointer(ev, &mut env!(self, now_ms), &mut self.actions);
            if let Some((rect, _)) = old_preview {
                self.damage(rect);
            }
            if let Some(rect) = old_highlight {
                self.damage(rect);
            }
            if let Some((rect, _)) = self.drag_preview_rect() {
                self.damage(rect);
            }
            if let Some(rect) = self.wm.drag_highlight() {
                self.damage(rect);
            }
            if let Some(p) = self.wm.take_desktop_drop() {
                self.finish_desktop_drop(p, now_ms);
            }
            return self.sync_cursor(false);
        }

        // 0. An open menu is modal: it sees every pointer event, and an
        // outside press only closes it.
        if self.menu.is_open() {
            let outcome = self.menu.on_pointer(ev);
            self.menu_event(outcome, now_ms);
            return self.sync_cursor(false);
        }

        // 1. An active drag/resize owns the pointer wherever it goes. Desktop
        // icons capture it once the drag threshold is crossed.
        if self.wm.is_grabbing() {
            self.wm.handle_pointer(ev, &mut env!(self, now_ms), &mut self.actions);
            return self.sync_cursor(false);
        }
        if self.settings.show_desktop_icons && !self.glass_lab.is_visible() {
            let mut dirty = Vec::new();
            if self.shortcuts.pointer(ev, &mut |rect| dirty.push(rect)) {
                for rect in dirty {
                    self.damage(rect);
                    // The icon layer is part of every window's backdrop.
                    self.wm.invalidate_glass_at(rect);
                }
                return self.sync_cursor(false);
            }
        }

        // 2a. A press on a notification dismisses it and goes no further.
        if ev.kind == PointerKind::ButtonDown(Button::Left) && self.toasts.press(p) {
            let extent = self.toasts.extent();
            self.damage(extent);
            return self.sync_cursor(false);
        }

        // 2b. The open launcher is modal.
        if self.launcher.is_open() {
            let on_button = self.taskbar.launcher_button().contains(p);
            let mut dirty = Vec::new();
            let outcome = self.launcher.handle_pointer(ev, &mut |r| dirty.push(r));
            for r in dirty {
                self.damage(r);
            }
            if outcome == Outcome::Dismissed {
                let button = self.taskbar.launcher_button();
                self.damage(button);
                self.damage(self.taskbar.rect());
                if on_button {
                    return; // the press that closed it was on its own button: don't reopen
                }
            } else {
                self.run_outcome(outcome, now_ms);
                return self.sync_cursor(false);
            }
        }

        // 3. The taskbar.
        let taskbar_hit = self.taskbar.hit_test(p, self.wm.windows());
        self.set_task_hover(taskbar_hit);
        if self.taskbar.contains(p) {
            if ev.kind == PointerKind::ButtonDown(Button::Left) {
                self.taskbar_click(taskbar_hit, now_ms);
            } else if ev.kind == PointerKind::ButtonDown(Button::Right) {
                match taskbar_hit {
                    Some(TaskbarHit::Window(id)) => self.open_window_menu(id, p),
                    Some(TaskbarHit::Pin(i)) => {
                        self.open_menu_with(Vec::from([MenuItem::new("Unpin from dock", "")]), p, MenuOwner::Pin(i), "dock pin")
                    }
                    _ => {}
                }
            }
            return self.sync_cursor(false);
        }

        // 4. Windows, then the bare desktop.
        let used = self.wm.handle_pointer(ev, &mut env!(self, now_ms), &mut self.actions);
        if ev.kind == PointerKind::ButtonDown(Button::Right) {
            // A right-click that no window claimed belongs to the desktop.
            if !used {
                self.open_desktop_menu(p);
            }
            return self.sync_cursor(used);
        }
        if ev.kind == PointerKind::ButtonDown(Button::Left) {
            let mut dirty = Vec::new();
            if used {
                self.shortcuts.deselect(&mut |r| dirty.push(r));
            } else if self.settings.show_desktop_icons && !self.glass_lab.is_visible() {
                let file = self.shortcuts.press_file(p, now_ms, &mut |r| dirty.push(r));
                if let Some(open) = file {
                    let kind = if open.directory { AppKind::Files } else { AppKind::Notes };
                    crate::log::info!("desktop", "open desktop item {}", open.path);
                    self.open_app(kind, Some(&open.path), now_ms);
                } else if self.shortcuts.file_at_icon(p).is_none()
                    && let Some(kind) = self.shortcuts.press(p, now_ms, &mut |r| dirty.push(r))
                {
                    crate::log::info!("desktop", "shortcut: open {}", kind.name());
                    self.open_app(kind, None, now_ms);
                }
            }
            for r in dirty {
                self.damage(r);
            }
        }
        self.sync_cursor(used);
    }

    fn finish_desktop_drop(&mut self, p: Point, now_ms: u64) {
        if self.taskbar.contains(p) || !self.screen.contains(p) {
            crate::log::info!("desktop", "external drop rejected over the taskbar");
            self.wm.cancel_external_drag(&mut env!(self, now_ms));
            return;
        }
        let destination = match self.shortcuts.drop_target(p) {
            shortcuts::DropTarget::Folder(path) => path,
            shortcuts::DropTarget::Desktop => String::from(shortcuts::DESKTOP_DIR),
            shortcuts::DropTarget::Invalid => {
                crate::log::info!("desktop", "external drop rejected: not a folder");
                self.wm.cancel_external_drag(&mut env!(self, now_ms));
                return;
            }
        };
        let Some(drag) = crate::drag::take_desktop() else {
            self.wm.cancel_external_drag(&mut env!(self, now_ms));
            return;
        };
        let total = drag.paths.len();
        let mut done = 0usize;
        let mut first_error: Option<String> = None;
        for src in &drag.paths {
            let Some((_, name)) = path::split_parent(src) else {
                first_error.get_or_insert_with(|| format!("{src}: invalid path"));
                continue;
            };
            if destination == *src || destination.starts_with(&format!("{src}/")) {
                first_error.get_or_insert_with(|| format!("{name} cannot be moved into itself"));
                continue;
            }
            let target = path::join(&destination, name);
            if target == *src {
                continue;
            }
            if crate::fs::with(|v| v.exists(&target)) {
                first_error.get_or_insert_with(|| format!("{name} already exists"));
                continue;
            }
            let result = if drag.copy { copy_tree(src, &target) } else { crate::fs::with(|v| v.rename(src, &target)) };
            match result {
                Ok(()) => {
                    done += 1;
                    crate::log::info!("desktop", "{} {src} to {target}", if drag.copy { "copied" } else { "moved" });
                }
                Err(error) => {
                    first_error.get_or_insert_with(|| format!("{name}: {error}"));
                }
            }
        }
        self.shortcuts.refresh();
        self.damage(Rect::new(0, 0, self.screen.w, self.taskbar.rect().y));
        self.wm.complete_desktop_drop(&mut env!(self, now_ms));
        crate::log::info!(
            "desktop",
            "external drop {} {done}/{total} item(s) into {destination}",
            if drag.copy { "copied" } else { "moved" }
        );
        let message = match first_error {
            Some(error) => format!("{done}/{total} item(s) to {destination}; {error}"),
            None => format!("{done}/{total} item(s) to {destination}"),
        };
        self.toasts.push(now_ms, if message.contains(';') { "Some items weren't copied" } else { "Files" }, &message);
        self.damage(self.toasts.extent());
    }

    fn taskbar_click(&mut self, hit: Option<TaskbarHit>, now_ms: u64) {
        match hit {
            Some(TaskbarHit::Launcher) => self.toggle_launcher(),
            Some(TaskbarHit::Pin(i)) => {
                if let Some(pin) = self.taskbar.pins().get(i).cloned() {
                    match (pin.kind, &pin.record) {
                        (Some(kind), _) => {
                            // The pin represents the application, not one window.
                            // Raise its most recently focused window; start it only
                            // when it has no window at all.
                            let recent = self.wm.windows().iter().rev().find(|w| w.kind == kind).map(|w| w.id);
                            match recent {
                                Some(id) => self.wm.focus_window(id, &mut env!(self, now_ms)),
                                None => self.open_app(kind, None, now_ms),
                            }
                        }
                        (None, PinRecord::Installed(id)) => self.run_outcome(Outcome::LaunchInstalled(id.clone()), now_ms),
                        (None, PinRecord::App(_)) => {}
                    }
                }
            }
            Some(TaskbarHit::Window(id)) => {
                let (focused, minimized) = self
                    .wm
                    .windows()
                    .iter()
                    .find(|w| w.id == id)
                    .map_or((false, false), |w| (self.wm.focused() == Some(id), w.is_minimized()));
                if focused && !minimized {
                    self.wm.minimize(id, &mut env!(self, now_ms));
                } else {
                    self.wm.focus_window(id, &mut env!(self, now_ms));
                }
            }
            Some(TaskbarHit::Tray) => self.open_app(AppKind::Settings, None, now_ms),
            Some(TaskbarHit::Volume) => {
                // One control, one gesture: each click steps the gain down
                // through 100/66/33/0 and back, and says what it did.
                let volume = crate::audio::cycle_volume();
                if volume == 0 {
                    crate::gui::notify("Audio", "Output muted");
                } else {
                    let text = alloc::format!("Volume {volume}%");
                    crate::gui::notify("Audio", &text);
                }
                self.damage(self.taskbar.volume_button());
            }
            None => {}
        }
    }

    /// Opens the menu for a taskbar window button at `anchor`.
    fn open_window_menu(&mut self, id: WindowId, anchor: Point) {
        let Some(window) = self.wm.windows().iter().find(|w| w.id == id) else { return };
        let minimized = window.is_minimized();
        let maximized = window.is_maximized();
        let restore = MenuItem::new("Restore", "");
        let restore = if minimized || maximized { restore } else { restore.disabled() };
        let minimise = MenuItem::new("Minimize", "");
        let minimise = if minimized { minimise.disabled() } else { minimise };
        let toggle = MenuItem::new(if maximized { "Restore" } else { "Maximize" }, "");
        let toggle = if minimized { toggle.disabled() } else { toggle };
        let items = Vec::from([restore, minimise, toggle, MenuItem::new("Close", "Alt+F4").separated()]);
        let bounds = self.menu_bounds();
        self.menu.open(items, anchor, bounds);
        self.menu_owner = Some(MenuOwner::Window(id));
        self.menu_opened();
        let rect = self.menu.rect();
        crate::log::info!(
            "desktop",
            "context menu: window {id} at ({},{}) rect={},{},{},{}",
            anchor.x,
            anchor.y,
            rect.x,
            rect.y,
            rect.w,
            rect.h
        );
    }

    /// Opens a one-off context menu owned by `owner`.
    fn open_menu_with(&mut self, items: Vec<MenuItem>, anchor: Point, owner: MenuOwner, what: &str) {
        let bounds = Rect::new(0, 0, self.screen.w, self.screen.h);
        self.menu.open(items, anchor, bounds);
        self.menu_owner = Some(owner);
        self.menu_opened();
        let rect = self.menu.rect();
        crate::log::info!(
            "desktop",
            "context menu: {what} at ({},{}) rect={},{},{},{}",
            anchor.x,
            anchor.y,
            rect.x,
            rect.y,
            rect.w,
            rect.h
        );
    }

    /// Opens the context menu for the bare desktop.
    fn open_desktop_menu(&mut self, anchor: Point) {
        let icons = MenuItem::new(if self.settings.show_desktop_icons { "Hide desktop icons" } else { "Show desktop icons" }, "");
        let items = Vec::from([
            MenuItem::new("New folder", ""),
            MenuItem::new("Refresh", ""),
            icons,
            MenuItem::new("Change wallpaper", ""),
            MenuItem::new("Keyboard shortcuts", "F1").separated(),
            MenuItem::new("Open Terminal", "").separated(),
            MenuItem::new("Open Settings", ""),
        ]);
        let bounds = self.menu_bounds();
        self.menu.open(items, anchor, bounds);
        self.menu_owner = Some(MenuOwner::Desktop);
        self.menu_opened();
        let rect = self.menu.rect();
        crate::log::info!(
            "desktop",
            "context menu: desktop at ({},{}) rect={},{},{},{}",
            anchor.x,
            anchor.y,
            rect.x,
            rect.y,
            rect.w,
            rect.h
        );
    }

    /// Menus stay above the taskbar and inside the screen.
    fn menu_bounds(&self) -> Rect {
        Rect::new(0, 0, self.screen.w, self.taskbar.rect().y)
    }

    /// The menu was just opened: start it growing out of its anchor.
    fn menu_opened(&mut self) {
        self.menu_anim = motion::enter(self.settings.reduce_motion);
        let extent = self.menu_extent();
        self.damage(extent);
        if self.settings.reduce_motion {
            crate::log::info!("desktop", "context menu settled immediately (reduced motion)");
        }
    }

    /// Everything the open menu can paint: its rectangle and its shadow.
    fn menu_extent(&self) -> Rect {
        self.menu.rect().outset(OVERLAY_SHADOW)
    }

    fn dismiss_menu(&mut self) {
        if self.menu.is_open() {
            let rect = self.menu_extent();
            self.menu.close();
            self.menu_owner = None;
            self.damage(rect);
            crate::log::info!("desktop", "context menu dismissed");
        }
    }

    fn menu_event(&mut self, event: MenuEvent, now_ms: u64) {
        match event {
            MenuEvent::Ignored => {}
            MenuEvent::Changed => {
                crate::log::info!("desktop", "context menu highlight {:?}", self.menu.highlighted());
                self.damage(self.menu.rect());
            }
            MenuEvent::Dismissed => {
                let rect = self.menu_extent();
                self.menu_owner = None;
                self.damage(rect);
                crate::log::info!("desktop", "context menu dismissed");
            }
            MenuEvent::Chosen(index) => {
                let rect = self.menu_extent();
                let owner = self.menu_owner.take();
                self.damage(rect);
                crate::log::info!("desktop", "context menu: chose entry {index}");
                match owner {
                    Some(MenuOwner::Desktop) => self.activate_desktop_menu(index, now_ms),
                    Some(MenuOwner::Window(id)) => self.activate_window_menu(id, index, now_ms),
                    Some(MenuOwner::Pin(i)) => {
                        if let Some(record) = self.taskbar.pins().get(i).map(|p| p.record.clone()) {
                            self.toggle_pin(record, now_ms);
                        }
                    }
                    Some(MenuOwner::Entry(record)) => self.toggle_pin(record, now_ms),
                    None => {}
                }
            }
        }
    }

    fn activate_desktop_menu(&mut self, index: usize, now_ms: u64) {
        match index {
            0 => match self.shortcuts.new_folder() {
                Ok(path) => {
                    crate::log::info!("desktop", "new folder {path}");
                    self.damage(Rect::new(0, 0, self.screen.w, self.taskbar.rect().y));
                }
                Err(error) => crate::log::warn!("desktop", "cannot create desktop folder: {error}"),
            },
            1 => self.refresh_desktop(),
            2 => {
                self.settings.show_desktop_icons = !self.settings.show_desktop_icons;
                self.apply_settings(now_ms);
            }
            3 => {
                let styles = wallpaper::WallpaperStyle::ALL;
                let current = styles.iter().position(|w| *w == self.settings.wallpaper).unwrap_or(0);
                self.settings.wallpaper = styles[(current + 1) % styles.len()];
                self.apply_settings(now_ms);
            }
            4 => self.open_app(AppKind::Help, Some("shortcuts"), now_ms),
            5 => self.open_app(AppKind::Terminal, None, now_ms),
            6 => self.open_app(AppKind::Settings, None, now_ms),
            _ => {}
        }
    }

    fn activate_window_menu(&mut self, id: WindowId, index: usize, now_ms: u64) {
        match index {
            0 => self.wm.focus_window(id, &mut env!(self, now_ms)),
            1 => self.wm.minimize(id, &mut env!(self, now_ms)),
            2 => self.wm.toggle_maximize(id, &mut env!(self, now_ms)),
            3 => {
                self.wm.focus_window(id, &mut env!(self, now_ms));
                self.wm.close_focused(&mut env!(self, now_ms));
            }
            _ => {}
        }
    }

    /// Re-renders the wallpaper and repaints the whole desktop.
    fn refresh_desktop(&mut self) {
        self.shortcuts.refresh();
        let size = Size::new(self.screen.w, self.screen.h);
        self.wallpaper = wallpaper_surface(size, &self.settings, &self.theme);
        // Everything behind the windows was redrawn: every cached glass body
        // now refracts pixels that no longer exist.
        self.wm.invalidate_glass();
        self.damage(self.screen);
        crate::log::info!("desktop", "desktop refreshed");
    }

    fn set_task_hover(&mut self, hit: Option<TaskbarHit>) {
        if hit == self.task_hover {
            return;
        }
        for old in [self.task_hover, hit].into_iter().flatten() {
            let rect = self.taskbar.rect_of(old, self.wm.windows());
            self.damage(rect);
        }
        self.task_hover = hit;
        self.damage(self.taskbar.rect());
        self.damage(self.taskbar.panel());
        crate::log::info!("desktop", "taskbar hover {hit:?}");
    }

    /// Recomputes the cursor shape after an event.
    fn sync_cursor(&mut self, over_window: bool) {
        let want = if crate::drag::is_dragging() || over_window || self.wm.is_grabbing() {
            self.wm.cursor()
        } else if self.taskbar.contains(self.pointer) || self.settings.show_desktop_icons && self.shortcuts.icon_at(self.pointer) {
            CursorKind::Hand
        } else {
            CursorKind::Arrow
        };
        if want != self.cursor_kind {
            if !cfg!(feature = "glass-cache-check") {
                let old = self.cursor_rect();
                self.damage(old);
            }
            self.cursor_kind = want;
            if !cfg!(feature = "glass-cache-check") {
                let new = self.cursor_rect();
                self.damage(new);
            }
        }
    }

    /* --------------------------------------------------------------- update */

    /// Advances timers, repaints dirty windows and applies changed settings.
    /// The next animation frame deadline any window needs, if one is active.
    pub fn frame_deadline_ms(&self) -> Option<u64> {
        self.wm.frame_deadline_ms()
    }

    pub fn update(&mut self, now_ms: u64, uptime_secs: u64, wall_clock: Option<DateTime>) {
        for request in crate::process::take_shell_requests() {
            match request {
                Request::Open { kind, arg } => self.open_app(kind, arg.as_deref(), now_ms),
                Request::OpenPackage { id, arg } => match crate::process::spawn_installed(&id, arg.as_deref()) {
                    Ok(pid) => crate::log::info!(
                        "desktop",
                        "opened installed package {id} isolated pid={pid} arg={}",
                        arg.as_deref().unwrap_or("")
                    ),
                    Err(error) => {
                        self.toasts.push(now_ms, "Couldn't open the app", &alloc::format!("{error}"));
                        self.damage(self.toasts.extent());
                    }
                },
                Request::Shutdown => self.actions.push(SystemAction::Shutdown),
                Request::Reboot => self.actions.push(SystemAction::Reboot),
                Request::CloseWindow => {}
                Request::Notify { title, message } => crate::gui::notify(&title, &message),
            }
        }
        for pending in crate::gui::take_pending() {
            if crate::process::is_alive(pending.owner) {
                self.wm.open_remote(pending, &mut env!(self, now_ms));
            } else {
                crate::gui::destroy_local(pending.handle);
            }
        }
        // A client may destroy its surface and keep running. Remove the native
        // frame now rather than leaving it visible until the next client tick.
        for handle in crate::gui::take_closed() {
            self.wm.close_gui_handle(handle, &mut env!(self, now_ms));
        }
        // Opening motion of the overlays, by the real time since the last update.
        let dt = self.anim_ms.map_or(0, |at| now_ms.saturating_sub(at).min(250) as u32);
        self.anim_ms = Some(now_ms);
        // One background tile drifts under the frosted group. Only its own
        // union region is repainted, and only window caches that intersect it
        // are dropped; the rest of the desktop keeps its retained glass.
        if self.glass_lab.is_visible() && now_ms >= self.lab_due_ms {
            self.lab_due_ms = now_ms + 80;
            self.glass_lab.advance();
            let area = self.glass_lab.motion_extent(self.screen);
            self.wm.invalidate_glass_at(area);
            self.damage(area);
        }
        if self.menu.is_open() && self.menu_anim.step(&OVERLAY_OPEN, dt) {
            let extent = self.menu_extent();
            self.damage(extent);
        }
        if self.launcher.is_open() && self.launcher_anim.step(&OVERLAY_OPEN, dt) {
            self.launcher.set_progress(self.launcher_anim.value);
            let extent = self.launcher.extent();
            self.damage(extent);
        } else if self.launcher.is_open() {
            self.launcher.set_progress(self.launcher_anim.value);
        }
        if let Some(tooltip) = self.tooltip.as_ref().filter(|t| t.visible) {
            let card = self.tooltip_card(tooltip).outset(OVERLAY_SHADOW);
            if self.tooltip_anim.step(&OVERLAY_OPEN, dt) {
                self.damage(card);
            }
        }
        let mut notices_changed = false;
        for notice in crate::gui::take_notifications() {
            notices_changed |= self.toasts.push(now_ms, &notice.title, &notice.message);
        }
        notices_changed |= self.toasts.expire(now_ms);
        notices_changed |= self.toasts.is_animating();
        if notices_changed {
            let extent = self.toasts.extent();
            self.damage(extent);
        }
        self.wm.poll_drag(&mut env!(self, now_ms), &mut self.actions);
        if let Some(p) = self.wm.take_desktop_drop() {
            self.finish_desktop_drop(p, now_ms);
        }
        #[cfg(feature = "bench")]
        let wm_update_started = crate::time::tsc_now();
        self.wm.update(&mut env!(self, now_ms), &mut self.actions);
        #[cfg(feature = "bench")]
        crate::bench::note_wm_update(crate::time::tsc_now().saturating_sub(wm_update_started) / crate::time::tsc_per_us().max(1));
        if self.taskbar.step(now_ms, self.wm.windows()) {
            let extent = self.taskbar.extent(self.wm.windows());
            self.damage(extent);
        }
        // A pending tooltip is the only thing here that the clock changes: it
        // becomes visible after its delay. Re-resolving the target on every tick
        // rebuilt its label and scanned the taskbar and both icon grids at the
        // 1 kHz timer rate while the pointer was still. New candidates are
        // found by pointer movement, and a tooltip that is already showing is
        // refreshed here so it cannot outlive the control it describes.
        if self.tooltip.is_some() {
            self.refresh_tooltip(now_ms);
        }
        // A menu owned by a window must not outlive it.
        if let Some(MenuOwner::Window(id)) = self.menu_owner
            && !self.wm.windows().iter().any(|w| w.id == id)
        {
            self.dismiss_menu();
        }
        crate::accounting::WM_BACKING_BYTES.store(self.wm.backing_bytes(), core::sync::atomic::Ordering::Relaxed);
        crate::accounting::WM_GLASS_CACHE_BYTES.store(self.wm.glass_cache_bytes(), core::sync::atomic::Ordering::Relaxed);
        if let Some((requested, generation)) = settings_channel::take_pending() {
            self.settings = requested;
            self.submission = Some(generation);
            self.announce = true;
        }
        if self.settings != self.applied || settings_channel::picture_generation() != self.picture_generation {
            self.apply_settings(now_ms);
        }
        if self.announce {
            self.announce = false;
            let generation = settings_channel::publish(&self.settings, self.submission.take());
            crate::gui::broadcast_settings_changed(generation);
        }
        if self.persist_due.is_some_and(|due| now_ms >= due) {
            self.flush_settings();
        }
        let (wm_damage, wm_damage_len) = self.wm.take_damage();
        let panel_body = Rect::new(0, 0, self.screen.w, self.taskbar.panel().h + 40);
        for rect in &wm_damage[..wm_damage_len] {
            self.damage(*rect);
            // Only damage that can reach the panel body's backdrop invalidates
            // it. A terminal presenting below the bar keeps the body current.
            if rect.intersects(&panel_body) {
                self.panel_epoch = self.panel_epoch.wrapping_add(1);
            }
        }
        // A window can close while the overlay is up.
        self.refresh_switcher();
        self.check_pins(now_ms);
        if self.wm.take_tasks_changed() {
            // One row per unpinned application; focus only changes the active
            // dot inside the rows and the context title. Count or id changes move
            // every row, so those frames still need the dock's full extent.
            let rects = self.taskbar.task_rects(self.wm.windows());
            let layout = {
                // Rows are ordered by first-created window, so a focus change
                // does not move them. Fold the set commutatively.
                let mut layout = rects.iter().count() as u64;
                for (id, _) in rects.iter() {
                    layout ^= u64::from(id).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                }
                layout
            };
            let pill = self.taskbar.pill_rect(self.wm.windows());
            if layout != self.tasks_layout {
                self.tasks_layout = layout;
                self.damage(pill);
            } else {
                for (_, rect) in rects.iter() {
                    self.damage(rect);
                }
                // A pinned row is not part of `rects`; its running dot and
                // active fill still change with focus and window lifecycle.
                for index in 0..self.taskbar.pins().len() {
                    let rect = self.taskbar.rect_of(TaskbarHit::Pin(index), self.wm.windows());
                    self.damage(rect);
                }
            }
            let windows = self.wm.windows();
            let targets: Vec<(WindowId, Rect)> =
                windows.iter().filter_map(|window| self.taskbar.entry_rect(window, windows).map(|rect| (window.id, rect))).collect();
            self.wm.set_dock_targets(&targets);
            // The panel names the application in front.
            self.damage(Rect::new(142, 0, 240, taskbar::PANEL_HEIGHT));
            self.log_dock_entries(&rects);
        }
        // Keep the labelled uptime and clock in the tray current.
        let minute = wall_clock.map(|t| t.minute);
        if uptime_secs != self.last_uptime_secs || minute != self.last_clock_minute {
            self.last_uptime_secs = uptime_secs;
            self.last_clock_minute = minute;
            let tray = self.taskbar.tray();
            self.damage(tray);
        }
        self.tray_inputs = Some((uptime_secs, wall_clock));
    }

    fn apply_settings(&mut self, now_ms: u64) {
        let old = core::mem::replace(&mut self.applied, self.settings.clone());
        let new = self.settings.clone();
        let picture = settings_channel::picture_generation();
        let picture_changed = picture != self.picture_generation;
        self.picture_generation = picture;
        if new.accent != old.accent || new.wallpaper != old.wallpaper || new.light != old.light || picture_changed {
            self.theme = new.theme();
            let screen = Size::new(self.screen.w, self.screen.h);
            self.wallpaper = wallpaper_surface(screen, &new, &self.theme);
            self.wm.invalidate_all();
            self.wm.invalidate_glass();
            self.damage(self.screen);
            crate::log::info!(
                "desktop",
                "appearance changed: accent {}, wallpaper {}, mode {}",
                crate::ui::theme::ACCENT_PRESETS[new.accent].0,
                new.wallpaper.name(),
                if new.light { "light" } else { "dark" }
            );
        }
        if new.reduce_motion != old.reduce_motion {
            self.wm.set_reduce_motion(new.reduce_motion);
            self.taskbar.set_reduce_motion(new.reduce_motion);
            self.toasts.set_reduce_motion(new.reduce_motion);
            if new.reduce_motion {
                // Finish anything already in flight. Reduced motion means the
                // next painted frame is the settled one, not a new animation.
                self.menu_anim.snap(ONE);
                self.tooltip_anim.snap(ONE);
                self.launcher_anim.snap(ONE);
                self.launcher.set_progress(ONE);
                self.damage(self.menu_extent());
                self.damage(self.launcher.extent());
                if let Some(tooltip) = self.tooltip.as_ref().filter(|tooltip| tooltip.visible) {
                    self.damage(self.tooltip_card(tooltip).outset(OVERLAY_SHADOW));
                }
                crate::log::info!("desktop", "reduced motion settled overlays, dock and window chrome");
            }
            crate::log::info!("desktop", "reduced motion {}", if new.reduce_motion { "on" } else { "off" });
        }
        if new.glass != old.glass {
            let tier = new.glass.tier(crate::memory::stats().usable_bytes);
            glass::set_tier(tier);
            self.wm.invalidate_all();
            self.damage(self.screen);
            crate::log::info!("desktop", "glass quality {} -> {}", new.glass.name(), tier.name());
        }
        if new.pointer_speed != old.pointer_speed {
            ps2::set_pointer_speed(new.pointer_speed);
            crate::drivers::xhci::set_pointer_speed(new.pointer_speed);
            crate::log::info!("desktop", "pointer speed set to {}/16", new.pointer_speed);
        }
        if new.show_desktop_icons != old.show_desktop_icons {
            // The icon layer is part of the backdrop a window's glass samples.
            self.wm.invalidate_glass();
            self.damage(Rect::new(0, 0, self.screen.w, self.taskbar.rect().y));
        }
        if new.clock_24h != old.clock_24h {
            let tray = self.taskbar.tray();
            self.damage(tray);
            crate::log::info!("desktop", "clock format {}", if new.clock_24h { "24-hour" } else { "12-hour" });
        }
        // Storing is deferred: a slider drag changes settings every frame, and
        // each store is a synchronous disk transaction.
        self.persist_due = Some(now_ms + SETTINGS_PERSIST_DELAY_MS);
        self.announce = true;
    }

    /// Writes settings that changed but have not been stored yet.
    pub fn flush_settings(&mut self) {
        if self.persist_due.take().is_none() {
            return;
        }
        let text = self.applied.to_config_text();
        match crate::fs::with(|vfs| vfs.write_file(settings::CONFIG_PATH, text.as_bytes())) {
            Ok(()) => crate::log::info!("desktop", "settings stored in {}", settings::CONFIG_PATH),
            Err(e) => crate::log::warn!("desktop", "could not store settings: {e}"),
        }
    }

    /// True while a window, closing ghost or focus spring is still settling.
    /// The same-frame cache check compares only settled frames, where the
    /// retained-body path and the direct reference paint the same rasteriser.
    #[cfg(feature = "glass-cache-check")]
    /// Client surface presentations since boot. The same-frame cache check
    /// uses it to reject a frame during which an application published pixels
    /// between its production and reference paints.
    #[cfg(feature = "glass-cache-check")]
    pub fn presentations(&self) -> u64 {
        self.wm.presentations()
    }

    #[cfg(feature = "glass-cache-check")]
    pub fn is_animating(&self) -> bool {
        self.wm.is_animating()
            || !self.menu_anim.at_rest()
            || !self.tooltip_anim.at_rest()
            || !self.launcher_anim.at_rest()
            || self.glass_lab.is_visible()
            || self.taskbar.is_animating()
            || self.toasts.is_animating()
    }

    /// Copies the pending damage out and clears it. The region is inline
    /// storage, so a presented frame does not allocate to collect damage.
    pub fn take_damage(&mut self) -> ([Rect; MAX_REGION_RECTS], usize) {
        let mut out = [Rect::default(); MAX_REGION_RECTS];
        let len = self.damage.rects().len();
        out[..len].copy_from_slice(self.damage.rects());
        self.damage.clear();
        (out, len)
    }

    pub fn has_damage(&self) -> bool {
        !self.damage.is_empty()
    }

    /* ---------------------------------------------------------------- paint */

    /// Paints one raw damage rectangle as a complete scene without retained
    /// glass bodies. The caller uses this for the same-frame cache check. The
    /// rectangle is expanded by the scene guard so that every presented pixel
    /// has its whole glass support rebuilt: the production frame may legally
    /// answer the same damage with a content-only or panel fast path, whose
    /// clip is smaller than the glass reach and therefore is not a valid
    /// reference backdrop.
    #[cfg(feature = "glass-cache-check")]
    pub fn paint_reference(&mut self, canvas: &mut Canvas, damaged: Rect) {
        let damaged = damaged.intersection(&self.screen);
        if damaged.is_empty() {
            return;
        }
        let mut rect = damaged.outset(glass::MARGIN + SCENE_GUARD).intersection(&self.screen);
        if rect.intersects(&self.taskbar.panel()) {
            rect = rect.union(&self.taskbar.panel().outset(glass::MARGIN + SCENE_GUARD)).intersection(&self.screen);
        }
        self.paint_recomposed(canvas, rect, true);
    }

    /// Turns raw damage into whole, non-overlapping recomposition regions.
    ///
    /// Glass samples the scene behind it, so painting only the damaged pixels
    /// is not enough: the pixels in the margin must be rebuilt from the
    /// wallpaper and the lower windows before this frame's window is drawn.
    /// Otherwise the margin still holds this window's *previous* composition
    /// and a direct glass draw blurs the window into itself. Each region is
    /// therefore grown by the glass reach and overlapping regions are merged;
    /// the caller paints every region in full and presents only the raw damage.
    pub fn paint_regions(&self, damage: &[Rect], out: &mut Vec<Rect>) {
        out.clear();
        // A tick inside the panel can be painted from the retained panel body
        // alone: the body already holds the composited backdrop, so there is
        // no wallpaper blit, no window paint and no full panel rebuild. The
        // window-scene epoch guarantees the body still matches what is behind
        // the panel. If the body is missing, fall through to the scene-aware
        // path, which rebuilds it for the next tick.
        let panel = self.taskbar.panel();
        if !damage.is_empty()
            && damage.iter().all(|rect| !rect.is_empty() && panel.contains_rect(rect))
            && damage.iter().all(|rect| self.panel_tick_clear(*rect))
        {
            for rect in damage {
                out.push(rect.intersection(&panel));
            }
            return;
        }
        // The nominal reach is enough for a point sample, but a bilinear read
        // at the last reachable pixel also needs its neighbouring texel. A
        // region that ends exactly at `MARGIN` makes that neighbour unavailable
        // and the edge is clamped, which changes the blur/grid result by one
        // least-significant bit. The small guard band keeps every pixel that
        // will be presented at least one texel away from the region boundary.
        // Window shadows reach 18 px of blur plus up to 20 px of drop beyond
        // the frame, and a desktop-icon shadow is wider still. The guard is
        // therefore twice the glass margin, so every presented pixel has its
        // full blur, lens and shadow support inside the region.
        // A dense scatter of damage rectangles (a focus change plus the strips
        // exposed around a new window) otherwise becomes one guarded scene
        // pass per strip. Painting their bounding box once, while still
        // presenting only the reported damage, removes that repeated setup and
        // keeps the max-rectangle decomposition from leaving an internal seam
        // inside a window's glass reach. A sparse scatter stays split: its
        // expanded regions do not overlap, so no seam can cut a glass support.
        let bounds = damage.iter().fold(Rect::default(), |acc, r| acc.union(r));
        let damaged_px: i64 = damage.iter().map(|r| r.area()).sum();
        let paint_one = damage.len() > 1 && damaged_px * 10 >= bounds.area() * 3;
        let merged = [bounds];
        let damage: &[Rect] = if paint_one { &merged } else { damage };
        let mut regions = Region::new();
        let panel = self.taskbar.panel();
        // The content-only shortcut returns the raw client rectangle. It is
        // valid only when it is the sole kind of work in the frame: mixing it
        // with a scene-expanded region would paint the client twice, and the
        // second pass would sample glass with a clip that has no margin.
        let content_only = !damage.is_empty() && damage.iter().all(|rect| !rect.is_empty() && self.content_only(*rect));
        if content_only {
            for damaged in damage {
                out.push(damaged.intersection(&self.screen));
            }
            return;
        }
        for damaged in damage {
            if damaged.is_empty() {
                continue;
            }
            let mut rect = damaged.outset(glass::MARGIN + SCENE_GUARD).intersection(&self.screen);
            // The taskbar paints its glass panel as one piece regardless of
            // the damaged intersection, so its whole readable backdrop is part
            // of the reconstruction.
            if rect.intersects(&panel) {
                rect = rect.union(&panel.outset(glass::MARGIN + SCENE_GUARD)).intersection(&self.screen);
            }
            regions.add(rect);
        }
        out.extend_from_slice(regions.rects());
    }

    /// Paints one whole region returned by [`paint_regions`]. The region was
    /// already expanded to a glass-safe boundary and merged so regions never
    /// overlap; this is a complete scene reconstruction inside it.
    pub fn paint_region(&mut self, canvas: &mut Canvas, region: Rect) {
        // Bracket the hot paint path with the lock-free kernel counter. The
        // settled report is the budget gate: while no spring or window is
        // moving, a repaint must not allocate. The earlier warm-up line is
        // diagnostic (retained glass bodies are built then) and is not the
        // steady-state claim.
        let presentations = self.wm.presentations();
        let settled = !self.wm.is_animating()
            && self.menu_anim.at_rest()
            && self.tooltip_anim.at_rest()
            && self.launcher_anim.at_rest()
            && !self.glass_lab.is_visible();
        // `presentations` changes only when a client publishes new pixels. The
        // first repaint after that carries the window body, so it is excluded
        // from the pure shell figure.
        let shell_only = settled && presentations == self.last_presentations;
        self.last_presentations = presentations;
        crate::memory::heap::begin_shell_allocation_audit();
        let allocations = crate::memory::heap::allocations();
        let desktop_allocations = crate::memory::heap::desktop_allocations();
        self.paint_recomposed(canvas, region, false);
        let used_global = crate::memory::heap::allocations().saturating_sub(allocations);
        let used = crate::memory::heap::desktop_allocations().saturating_sub(desktop_allocations);
        crate::memory::heap::end_shell_allocation_audit();
        self.paints = self.paints.saturating_add(1);
        if self.paints > PAINT_AUDIT_WARMUP {
            self.paint_allocations = self.paint_allocations.saturating_add(used);
        }
        if self.paints == PAINT_AUDIT_FRAMES {
            crate::log::info!("desktop", "paint warm-up regions={} allocations={}", self.paints, self.paint_allocations);
        }
        if shell_only {
            self.settled_paints = self.settled_paints.saturating_add(1);
            if self.settled_paints > PAINT_AUDIT_WARMUP {
                self.settled_allocations = self.settled_allocations.saturating_add(used);
                self.settled_foreign_alloc = self.settled_foreign_alloc.saturating_add(used_global.saturating_sub(used));
                self.settled_backdrop_alloc = self.settled_backdrop_alloc.saturating_add(self.last_backdrop_alloc);
                self.settled_window_alloc = self.settled_window_alloc.saturating_add(self.last_window_alloc);
                self.settled_chrome_alloc = self.settled_chrome_alloc.saturating_add(self.last_chrome_alloc);
                self.settled_taskbar_alloc = self.settled_taskbar_alloc.saturating_add(self.last_taskbar_alloc);
                self.settled_overlay_alloc = self.settled_overlay_alloc.saturating_add(self.last_overlay_alloc);
            }
            if self.settled_audit_at.contains(&self.settled_paints) {
                crate::log::info!(
                    "desktop",
                    "paint budget settled regions={} allocations={} foreign={} backdrop={} windows={} chrome={} taskbar={} overlays={}",
                    self.settled_paints,
                    self.settled_allocations,
                    self.settled_foreign_alloc,
                    self.settled_backdrop_alloc,
                    self.settled_window_alloc,
                    self.settled_chrome_alloc,
                    self.settled_taskbar_alloc,
                    self.settled_overlay_alloc
                );
            }
        }
    }

    /// Whether `rect` can be repainted from a window's retained body and its
    /// client surface alone. Only true while no overlay or moving UI can be
    /// intersecting the region, so the shortcut never has to draw chrome.
    fn content_only(&self, rect: Rect) -> bool {
        self.wm.cached_content(rect) && !self.taskbar.panel().intersects(&rect) && self.panel_tick_clear(rect)
    }

    /// No overlay that could cover the panel is active, so a repaint inside
    /// the panel can copy the retained body and redraw only the live text.
    fn panel_tick_clear(&self, rect: Rect) -> bool {
        !self.launcher.is_open()
            && !self.menu.is_open()
            && !self.toasts.occupies(rect)
            && self.tooltip.as_ref().map_or(true, |t| !t.visible)
            && self.wm.drag_highlight().is_none()
            && self.wm.switch_candidates().is_none()
            && self.drag_preview_rect().is_none()
            && !self.glass_lab.is_visible()
    }

    /// Paints a panel-only repaint from the retained body plus the live panel
    /// content. The caller has already checked that the body is current and no
    /// overlay covers the rectangle.
    fn paint_panel_tick(&mut self, canvas: &mut Canvas, rect: Rect) {
        glass::begin(rect);
        let mut c = canvas.clipped(rect);
        let (uptime_secs, wall_clock) = self.tray_inputs.unwrap_or((0, None));
        let state = TaskbarState {
            windows: self.wm.windows(),
            focused: self.wm.focused(),
            launcher_open: self.launcher.is_open(),
            hover: self.task_hover,
            uptime_secs,
            wall_clock,
            clock_24h: self.settings.clock_24h,
            audio: crate::audio::present(),
            volume: crate::audio::volume(),
            muted: crate::audio::muted(),
        };
        self.taskbar.paint(&mut c, rect, &state, &self.theme);
        if !cfg!(feature = "glass-cache-check") {
            let cursor = self.cursor_rect();
            if cursor.intersects(&rect) {
                let sprite = self.cursors.sprite(self.cursor_kind);
                c.blit(&sprite.image, cursor.origin());
            }
        }
        glass::end();
    }

    fn paint_recomposed(&mut self, canvas: &mut Canvas, rect: Rect, reference: bool) {
        let rect = rect.intersection(&self.screen);
        if rect.is_empty() {
            return;
        }
        // Fast path: the damage is entirely inside the panel and the retained
        // body still matches the scene behind it. Copying that body and drawing
        // the live text avoids the wallpaper blit and the window pass that a
        // clock tick used to pay for.
        if !reference && self.taskbar.panel().contains_rect(&rect) && self.panel_tick_clear(rect) {
            self.paint_panel_tick(canvas, rect);
            return;
        }
        let content_only = !reference && self.content_only(rect);
        // Nothing outside this region is sampled. Its margin has just been
        // rebuilt from the wallpaper, shortcuts and every window in z-order,
        // so this window cannot be used as its own backdrop.
        glass::begin(rect);
        let mut c = canvas.clipped(rect);
        // Paint is 98% of a frame under emulation, so the three groups a
        // repaint touches are timed separately; a single total cannot say
        // whether the backdrop, the windows or the shell is the cost.
        let per_us = crate::time::tsc_per_us().max(1);
        let alloc_backdrop_desktop = crate::memory::heap::desktop_allocations();
        let backdrop_started = crate::time::tsc_now();
        if content_only {
            // The window's retained body already holds the wallpaper, shadow
            // and glass for these pixels; only the client surface changed.
        } else if self.glass_lab.is_visible() {
            self.glass_lab.paint(&mut c, self.screen, &self.theme);
        } else {
            c.blit_opaque(&self.wallpaper, rect, rect.origin());
            if self.settings.show_desktop_icons {
                self.shortcuts.paint(&mut c, rect, &self.theme);
            }
        }
        let windows_started = crate::time::tsc_now();
        let alloc_windows_desktop = crate::memory::heap::desktop_allocations();
        self.last_backdrop_alloc = alloc_windows_desktop.saturating_sub(alloc_backdrop_desktop);
        crate::latency::note_paint(crate::latency::PAINT_BACKDROP, windows_started.saturating_sub(backdrop_started) / per_us);
        if reference {
            self.wm.paint_reference(&mut c, rect, &self.theme);
        } else if !content_only {
            self.wm.paint(&mut c, rect, &self.theme);
        } else if !self.wm.paint_content(&mut c, rect) {
            // The body stopped being reusable between planning and painting
            // (a presentation landed); reconstruct the whole scene instead.
            c.blit_opaque(&self.wallpaper, rect, rect.origin());
            if self.settings.show_desktop_icons {
                self.shortcuts.paint(&mut c, rect, &self.theme);
            }
            self.wm.paint(&mut c, rect, &self.theme);
        }
        let windows_ended = crate::time::tsc_now();
        self.last_window_alloc = crate::memory::heap::desktop_allocations().saturating_sub(alloc_windows_desktop);
        crate::latency::note_paint(crate::latency::PAINT_WINDOWS, windows_ended.saturating_sub(windows_started) / per_us);
        let chrome_started = windows_ended;

        let (uptime_secs, wall_clock) = self.tray_inputs.unwrap_or((0, None));
        // The panel's retained body bakes the scene behind the panel and the
        // strip its lower lens samples. The window-scene epoch says whether
        // that body is still current; a clock tick leaves it unchanged. The
        // glass lab animates the whole backdrop, so the body is not used while
        // it is visible or while the reference paint is comparing against it.
        let state = TaskbarState {
            windows: self.wm.windows(),
            focused: self.wm.focused(),
            launcher_open: self.launcher.is_open(),
            hover: self.task_hover,
            uptime_secs,
            wall_clock,
            clock_24h: self.settings.clock_24h,
            audio: crate::audio::present(),
            volume: crate::audio::volume(),
            muted: crate::audio::muted(),
        };
        self.taskbar.paint(&mut c, rect, &state, &self.theme);
        let taskbar_done = crate::memory::heap::desktop_allocations();
        self.last_taskbar_alloc = taskbar_done.saturating_sub(alloc_windows_desktop).saturating_sub(self.last_window_alloc);
        let overlays_started = crate::time::tsc_now();
        self.launcher.paint(&mut c, rect, &self.theme);
        self.toasts.paint(&mut c, rect, &self.theme);
        if let Some((windows, selected)) = self.wm.switch_candidates() {
            switcher::paint(&mut c, self.screen, &switcher::View { windows, selected }, &self.theme);
        }
        // Menus are overlays: they paint above windows, taskbar and toasts.
        self.menu.paint_reveal(&mut c, &self.theme, self.menu_anim.value);
        let drag_started = crate::time::tsc_now();
        self.last_overlay_alloc = crate::memory::heap::desktop_allocations().saturating_sub(taskbar_done);
        crate::latency::note_paint(crate::latency::PAINT_CHROME_OVERLAYS, drag_started.saturating_sub(overlays_started) / per_us);

        // Destination outline and the compositor-owned drag preview. Both are
        // clipped to the damaged rectangle and to the screen by the canvas.
        if let Some(rect) = self.wm.drag_highlight() {
            c.stroke_rect(rect, 2, self.theme.accent);
        }
        if let Some((card, label)) = self.drag_preview_rect() {
            c.fill_rounded_rect(card.translate(0, 2), metrics::RADIUS_MD, stoat_gfx::color::Color::BLACK.with_alpha(90));
            c.fill_rounded_rect(card, metrics::RADIUS_MD, palette::surface_raised());
            c.stroke_rounded_rect(
                card,
                metrics::RADIUS_MD,
                1,
                if self.wm.drag_highlight().is_some() { self.theme.accent } else { palette::danger() },
            );
            c.draw_text_in(Fonts::SMALL, card.inset_xy(10, 0), Align::Left, &label, palette::text());
        }

        if let Some(tooltip) = &self.tooltip
            && tooltip.visible
        {
            widgets::tooltip_reveal(&mut c, tooltip.anchor, &tooltip.label, self.screen, &self.theme, self.tooltip_anim.value);
        }

        let cursor_started = crate::time::tsc_now();
        crate::latency::note_paint(crate::latency::PAINT_CHROME_DRAG, cursor_started.saturating_sub(drag_started) / per_us);
        glass::end();
        // The cache-check fixture freezes the scene rather than racing a
        // pointer move between its production and reference paints. The
        // cursor is not part of the glass body and is excluded in that build.
        if !cfg!(feature = "glass-cache-check") {
            let cursor = self.cursor_rect();
            if cursor.intersects(&rect) {
                let sprite = self.cursors.sprite(self.cursor_kind);
                c.blit(&sprite.image, cursor.origin());
            }
        }
        let chrome_ended = crate::time::tsc_now();
        self.last_chrome_alloc =
            crate::memory::heap::desktop_allocations().saturating_sub(alloc_windows_desktop).saturating_sub(self.last_window_alloc);
        crate::latency::note_paint(crate::latency::PAINT_CHROME_CURSOR, chrome_ended.saturating_sub(cursor_started) / per_us);
        crate::latency::note_paint(crate::latency::PAINT_CHROME, chrome_ended.saturating_sub(chrome_started) / per_us);
    }
}

/// Copies a file or directory tree for a desktop drop. The caller has already
/// rejected traversal and self/descendant destinations; each VFS operation is
/// synchronous and reports its own failure, so a partial copy is never reported
/// as a complete move.
fn copy_tree(src: &str, dst: &str) -> Result<(), VfsError> {
    if crate::fs::with(|v| v.is_dir(src)) {
        crate::fs::with(|v| v.create_dir(dst))?;
        let entries = crate::fs::with(|v| v.read_dir(src))?;
        for entry in entries {
            copy_tree(&path::join(src, &entry.name), &path::join(dst, &entry.name))?;
        }
        Ok(())
    } else {
        let data = crate::fs::with(|v| v.read_file(src))?;
        crate::fs::with(|v| v.write_file(dst, &data))
    }
}
