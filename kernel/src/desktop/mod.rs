//! Tiger Desktop: the shell that ties the window manager, taskbar, launcher,
//! desktop shortcuts and cursor together and paints the screen.
//!
//! The desktop never draws directly to the display. State changes record
//! *damage* (screen rectangles that need repainting); [`Desktop::paint`]
//! recomposes just those rectangles from back to front: wallpaper, shortcuts,
//! windows, taskbar, launcher, cursor.

pub mod launcher;
pub mod settings;
pub mod settings_channel;
pub mod shortcuts;
pub mod taskbar;
pub mod toast;

use alloc::vec::Vec;

use tiger_gfx::canvas::{Canvas, Surface};
use tiger_gfx::geom::{Point, Rect, Region, Size};
use tiger_input::{Button, InputEvent, Key, KeyEvent, PointerEvent, PointerKind};
use tiger_util::datetime::DateTime;

use crate::apps::{AppKind, Request};
use crate::drivers::ps2;
use crate::ui::cursor::{CursorKind, Cursors};
use crate::ui::menu::{ContextMenu, MenuEvent, MenuItem};
use crate::ui::theme::Theme;
use crate::ui::wallpaper;
use crate::wm::window::WindowId;
use crate::wm::{Env, SystemAction, WindowManager};
use launcher::{Launcher, Outcome};
use settings::Settings;
use shortcuts::Shortcuts;
use taskbar::{Taskbar, TaskbarHit, TaskbarState};
use toast::Toasts;

/// Quiet time after the last settings change before they are written to disk.
const SETTINGS_PERSIST_DELAY_MS: u64 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuOwner {
    Desktop,
    Window(WindowId),
}

pub struct Desktop {
    screen: Rect,
    settings: Settings,
    applied: Settings,
    theme: Theme,
    wallpaper: Surface,
    cursors: Cursors,
    wm: WindowManager,
    taskbar: Taskbar,
    launcher: Launcher,
    shortcuts: Shortcuts,
    toasts: Toasts,
    menu: ContextMenu,
    menu_owner: Option<MenuOwner>,
    pointer: Point,
    cursor_kind: CursorKind,
    task_hover: Option<TaskbarHit>,
    damage: Region,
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
}

/// Builds an [`Env`] borrowing only the fields it needs, so the window manager
/// can be borrowed mutably at the same time.
macro_rules! env {
    ($self:ident, $now:expr) => {
        Env { now_ms: $now, theme: &$self.theme, settings: &mut $self.settings }
    };
}

impl Desktop {
    pub fn new(screen: Size, settings: Settings) -> Self {
        let theme = settings.theme();
        let taskbar = Taskbar::new(screen);
        let anchor_top = taskbar.rect().y;
        let work_area = Rect::new(0, 0, screen.w, anchor_top);
        let started = crate::time::uptime_ms();
        let wallpaper = wallpaper::render(screen, settings.wallpaper, &theme, taskbar::HEIGHT);
        // The display's back buffer is the same size as the wallpaper.
        crate::accounting::DESKTOP_FIXED_BYTES.store(wallpaper.pixels().len() as u64 * 8, core::sync::atomic::Ordering::Relaxed);
        crate::log::info!("desktop", "wallpaper \"{}\" rendered in {} ms", settings.wallpaper.name(), crate::time::uptime_ms() - started);
        ps2::set_pointer_speed(settings.pointer_speed);
        crate::log::info!(
            "desktop",
            "settings in force: accent {}, wallpaper {}, pointer speed {}/16",
            crate::ui::theme::ACCENT_PRESETS[settings.accent].0,
            settings.wallpaper.name(),
            settings.pointer_speed
        );
        let tigermc_installed = crate::fs::with(|vfs| vfs.metadata("/bin/tigermc.elf")).is_ok();
        let mut desktop = Self {
            screen: Rect::new(0, 0, screen.w, screen.h),
            applied: settings.clone(),
            settings,
            theme,
            wallpaper,
            cursors: Cursors::new(),
            wm: WindowManager::new(screen, work_area),
            launcher: Launcher::new(taskbar.rect().y, tigermc_installed),
            taskbar,
            shortcuts: Shortcuts::new(work_area),
            toasts: Toasts::new(screen.w, anchor_top),
            menu: ContextMenu::default(),
            menu_owner: None,
            pointer: Point::new(screen.w / 2, screen.h / 2),
            cursor_kind: CursorKind::Arrow,
            task_hover: None,
            damage: Region::new(),
            last_uptime_secs: u64::MAX,
            last_clock_minute: None,
            persist_due: None,
            submission: None,
            announce: false,
            tray_inputs: None,
            actions: Vec::new(),
        };
        settings_channel::publish(&desktop.settings, None);
        desktop.damage(desktop.screen);
        desktop.log_layout();
        desktop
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
            "layout: screen={}x{} taskbar_y={} launcher_button={},{} launcher_panel={},{},{},{} launcher_row0={},{} launcher_row_pitch={} launcher_restart={},{} launcher_shutdown={},{} shortcut0={},{} shortcut_pitch={} title_h={} button_w={} button_h={} button_margin={} button_gap={}",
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

    fn cursor_rect(&self) -> Rect {
        let sprite = self.cursors.sprite(self.cursor_kind);
        sprite.image.bounds().translate(self.pointer.x - sprite.hotspot.x, self.pointer.y - sprite.hotspot.y)
    }

    /* ---------------------------------------------------------------- input */

    pub fn handle_input(&mut self, event: InputEvent, now_ms: u64) {
        match event {
            InputEvent::Key(key) => self.on_key(key, now_ms),
            InputEvent::Pointer(pointer) => self.on_pointer(pointer, now_ms),
        }
    }

    fn on_key(&mut self, ev: KeyEvent, now_ms: u64) {
        // Test-only: a kernel-side chord arms the window-attach fault. Input
        // arrives from the PS/2 driver, so no userspace application can
        // synthesise it, and the handler itself exists only in a
        // `fault-test-gui-attach` build.
        #[cfg(feature = "fault-test-gui-attach")]
        if ev.pressed && !ev.repeat && ev.key == Key::F10 && ev.modifiers.ctrl() && ev.modifiers.alt() && ev.modifiers.shift() {
            self.wm.arm_attach_fault();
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
        if ev.pressed && !ev.repeat {
            let m = ev.modifiers;
            match ev.key {
                Key::Tab if m.alt() => {
                    self.wm.cycle_focus(&mut env!(self, now_ms));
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
                Key::LeftMeta | Key::RightMeta if !self.launcher.is_open() => {
                    self.toggle_launcher();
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
            self.launcher.open();
            self.damage(self.launcher.extent());
            crate::log::info!("desktop", "launcher opened");
        }
        let button = self.taskbar.launcher_button();
        self.damage(button);
    }

    fn run_outcome(&mut self, outcome: Outcome, now_ms: u64) {
        match outcome {
            Outcome::Launch(kind) => {
                crate::log::info!("desktop", "launcher: open {}", kind.name());
                self.open_app(kind, None, now_ms);
                let button = self.taskbar.launcher_button();
                self.damage(button);
            }
            Outcome::TigerMc => {
                crate::log::info!("desktop", "launcher: open TigerMC");
                match crate::process::spawn_path("/bin/tigermc.elf") {
                    Ok(pid) => crate::log::info!("desktop", "TigerMC isolated pid={pid}"),
                    Err(error) => {
                        self.toasts.push(now_ms, "TigerMC could not start", &alloc::format!("{error:?}"));
                        self.damage(self.toasts.extent());
                    }
                }
                self.damage(self.taskbar.launcher_button());
            }
            Outcome::Restart => self.actions.push(SystemAction::Reboot),
            Outcome::Shutdown => self.actions.push(SystemAction::Shutdown),
            Outcome::Consumed | Outcome::Dismissed => {}
        }
    }

    fn on_pointer(&mut self, ev: PointerEvent, now_ms: u64) {
        let p = Point::new(ev.x, ev.y);
        if p != self.pointer {
            let old = self.cursor_rect();
            self.damage(old);
            self.pointer = p;
            let new = self.cursor_rect();
            self.damage(new);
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
        if self.settings.show_desktop_icons {
            let mut dirty = Vec::new();
            if self.shortcuts.pointer(ev, &mut |rect| dirty.push(rect)) {
                for rect in dirty {
                    self.damage(rect);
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
        if self.taskbar.rect().contains(p) {
            if ev.kind == PointerKind::ButtonDown(Button::Left) {
                self.taskbar_click(taskbar_hit, now_ms);
            } else if ev.kind == PointerKind::ButtonDown(Button::Right)
                && let Some(TaskbarHit::Window(id)) = taskbar_hit
            {
                self.open_window_menu(id, p);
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
            } else if self.settings.show_desktop_icons {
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

    fn taskbar_click(&mut self, hit: Option<TaskbarHit>, now_ms: u64) {
        match hit {
            Some(TaskbarHit::Launcher) => self.toggle_launcher(),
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
            Some(TaskbarHit::Tray) | None => {}
        }
    }

    /// Opens the menu for a taskbar window button at `anchor`.
    fn open_window_menu(&mut self, id: WindowId, anchor: Point) {
        let Some(window) = self.wm.windows().iter().find(|w| w.id == id) else { return };
        let minimized = window.is_minimized();
        let maximized = window.is_maximized();
        let restore = MenuItem::new("Restore", "");
        let restore = if minimized || maximized { restore } else { restore.disabled() };
        let minimise = MenuItem::new("Minimise", "");
        let minimise = if minimized { minimise.disabled() } else { minimise };
        let toggle = MenuItem::new(if maximized { "Restore" } else { "Maximise" }, "");
        let toggle = if minimized { toggle.disabled() } else { toggle };
        let items = Vec::from([restore, minimise, toggle, MenuItem::new("Close", "Alt+F4").separated()]);
        let bounds = self.menu_bounds();
        self.menu.open(items, anchor, bounds);
        self.menu_owner = Some(MenuOwner::Window(id));
        self.damage(self.menu.rect());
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

    /// Opens the context menu for the bare desktop.
    fn open_desktop_menu(&mut self, anchor: Point) {
        let icons = MenuItem::new(if self.settings.show_desktop_icons { "Hide desktop icons" } else { "Show desktop icons" }, "");
        let items = Vec::from([
            MenuItem::new("New folder", ""),
            MenuItem::new("Refresh", ""),
            icons,
            MenuItem::new("Change wallpaper", ""),
            MenuItem::new("Open Settings", "").separated(),
        ]);
        let bounds = self.menu_bounds();
        self.menu.open(items, anchor, bounds);
        self.menu_owner = Some(MenuOwner::Desktop);
        self.damage(self.menu.rect());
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

    fn dismiss_menu(&mut self) {
        if self.menu.is_open() {
            let rect = self.menu.rect();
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
                let rect = self.menu.rect();
                self.menu_owner = None;
                self.damage(rect);
                crate::log::info!("desktop", "context menu dismissed");
            }
            MenuEvent::Chosen(index) => {
                let rect = self.menu.rect();
                let owner = self.menu_owner.take();
                self.damage(rect);
                crate::log::info!("desktop", "context menu: chose entry {index}");
                match owner {
                    Some(MenuOwner::Desktop) => self.activate_desktop_menu(index, now_ms),
                    Some(MenuOwner::Window(id)) => self.activate_window_menu(id, index, now_ms),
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
            4 => self.open_app(AppKind::Settings, None, now_ms),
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
        self.wallpaper = wallpaper::render(size, self.settings.wallpaper, &self.theme, taskbar::HEIGHT);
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
        crate::log::info!("desktop", "taskbar hover {hit:?}");
    }

    /// Recomputes the cursor shape after an event.
    fn sync_cursor(&mut self, over_window: bool) {
        let want = if over_window || self.wm.is_grabbing() { self.wm.cursor() } else { CursorKind::Arrow };
        if want != self.cursor_kind {
            let old = self.cursor_rect();
            self.damage(old);
            self.cursor_kind = want;
            let new = self.cursor_rect();
            self.damage(new);
        }
    }

    /* --------------------------------------------------------------- update */

    /// Advances timers, repaints dirty windows and applies changed settings.
    pub fn update(&mut self, now_ms: u64, uptime_secs: u64, wall_clock: Option<DateTime>) {
        for request in crate::process::take_shell_requests() {
            match request {
                Request::Open { kind, arg } => self.open_app(kind, arg.as_deref(), now_ms),
                Request::Shutdown => self.actions.push(SystemAction::Shutdown),
                Request::Reboot => self.actions.push(SystemAction::Reboot),
                Request::CloseWindow => {}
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
        let mut notices_changed = false;
        for notice in crate::gui::take_notifications() {
            notices_changed |= self.toasts.push(now_ms, &notice.title, &notice.message);
        }
        notices_changed |= self.toasts.expire(now_ms);
        if notices_changed {
            let extent = self.toasts.extent();
            self.damage(extent);
        }
        self.wm.update(&mut env!(self, now_ms), &mut self.actions);
        // A menu owned by a window must not outlive it.
        if let Some(MenuOwner::Window(id)) = self.menu_owner
            && !self.wm.windows().iter().any(|w| w.id == id)
        {
            self.dismiss_menu();
        }
        crate::accounting::WM_BACKING_BYTES.store(self.wm.backing_bytes(), core::sync::atomic::Ordering::Relaxed);
        if let Some((requested, generation)) = settings_channel::take_pending() {
            self.settings = requested;
            self.submission = Some(generation);
            self.announce = true;
        }
        if self.settings != self.applied {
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
        for rect in self.wm.take_damage() {
            self.damage(rect);
        }
        if self.wm.take_tasks_changed() {
            let bar = self.taskbar.rect();
            self.damage(bar);
            for (id, rect) in self.taskbar.task_rects(self.wm.windows()) {
                crate::log::info!("desktop", "task window={id} rect={},{},{},{}", rect.x, rect.y, rect.w, rect.h);
            }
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
        if new.accent != old.accent || new.wallpaper != old.wallpaper {
            self.theme = new.theme();
            let screen = Size::new(self.screen.w, self.screen.h);
            self.wallpaper = wallpaper::render(screen, new.wallpaper, &self.theme, taskbar::HEIGHT);
            self.wm.invalidate_all();
            self.damage(self.screen);
            crate::log::info!(
                "desktop",
                "appearance changed: accent {}, wallpaper {}",
                crate::ui::theme::ACCENT_PRESETS[new.accent].0,
                new.wallpaper.name()
            );
        }
        if new.pointer_speed != old.pointer_speed {
            ps2::set_pointer_speed(new.pointer_speed);
            crate::log::info!("desktop", "pointer speed set to {}/16", new.pointer_speed);
        }
        if new.show_desktop_icons != old.show_desktop_icons {
            self.damage(Rect::new(0, 0, self.screen.w, self.taskbar.rect().y));
        }
        if new.clock_24h != old.clock_24h {
            let tray = self.taskbar.tray();
            self.damage(tray);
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

    pub fn take_damage(&mut self) -> Vec<Rect> {
        self.damage.take()
    }

    pub fn has_damage(&self) -> bool {
        !self.damage.is_empty()
    }

    /* ---------------------------------------------------------------- paint */

    /// Repaints `rect` of the screen into `canvas`.
    pub fn paint(&mut self, canvas: &mut Canvas, rect: Rect) {
        let rect = rect.intersection(&self.screen);
        if rect.is_empty() {
            return;
        }
        let mut c = canvas.clipped(rect);
        c.blit_opaque(&self.wallpaper, rect, rect.origin());
        if self.settings.show_desktop_icons {
            self.shortcuts.paint(&mut c, rect, &self.theme);
        }
        self.wm.paint(&mut c, rect);

        let (uptime_secs, wall_clock) = self.tray_inputs.unwrap_or((0, None));
        let state = TaskbarState {
            windows: self.wm.windows(),
            focused: self.wm.focused(),
            launcher_open: self.launcher.is_open(),
            hover: self.task_hover,
            uptime_secs,
            wall_clock,
            clock_24h: self.settings.clock_24h,
        };
        self.taskbar.paint(&mut c, rect, &state, &self.theme);
        self.launcher.paint(&mut c, rect, &self.theme);
        self.toasts.paint(&mut c, rect, &self.theme);
        // Menus are overlays: they paint above windows, taskbar and toasts.
        self.menu.paint(&mut c, &self.theme);

        let cursor = self.cursor_rect();
        if cursor.intersects(&rect) {
            let sprite = self.cursors.sprite(self.cursor_kind);
            c.blit(&sprite.image, cursor.origin());
        }
    }
}
