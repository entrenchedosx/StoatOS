//! Window manager: z-order, focus, dragging, resizing, minimise/maximise/close,
//! and routing of keyboard and pointer input to application windows.
//!
//! The manager keeps every window's pixels in its own surface and tracks which
//! parts of the screen changed ([`take_damage`](WindowManager::take_damage));
//! the desktop compositor repaints only those parts.

pub mod window;

use alloc::boxed::Box;
use alloc::format;
use alloc::vec::Vec;

use tiger_gfx::canvas::Canvas;
use tiger_gfx::geom::{Point, Rect, Region, Size};
use tiger_input::{Button, KeyEvent, PointerEvent, PointerKind};

use crate::apps::{App, AppEvent, AppKind, Request};
use crate::desktop::settings::Settings;
use crate::ui::cursor::CursorKind;
use crate::ui::theme::Theme;
use window::{Edges, Hit, TITLE_HEIGHT, TitleButton, Window, WindowId, WindowState};

/// Double-click interval for the title bar (maximise toggle).
const DOUBLE_CLICK_MS: u64 = 450;
/// How much of a window must stay on screen horizontally.
const MIN_VISIBLE_X: i32 = 120;

/// What the manager needs from the desktop for each call.
pub struct Env<'a> {
    pub now_ms: u64,
    pub theme: &'a Theme,
    pub settings: &'a mut Settings,
}

/// Requests from windows that only the desktop can fulfil.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemAction {
    Shutdown,
    Reboot,
}

#[derive(Clone, Copy, Debug)]
enum Grab {
    Client { window: WindowId },
    Move { window: WindowId, offset: Point, start: Point },
    Resize { window: WindowId, edges: Edges, start_pointer: Point, start_frame: Rect },
    Button { window: WindowId, button: TitleButton },
}

pub struct WindowManager {
    /// Bottom-to-top stacking order; the last window is on top.
    windows: Vec<Window>,
    next_id: WindowId,
    focus: Option<WindowId>,
    grab: Option<Grab>,
    hover_window: Option<WindowId>,
    screen: Rect,
    work_area: Rect,
    damage: Region,
    last_title_press: Option<(WindowId, u64)>,
    opened: u32,
    cursor: CursorKind,
    /// Set when anything the taskbar shows (window list, focus, titles) changed.
    tasks_changed: bool,
    /// Test-only one-shot: the next native window attachment is refused. Only a
    /// `fault-test-gui-attach` build contains this, and only the desktop's
    /// kernel-side key handler can arm it; no syscall, file or window message
    /// reaches this state.
    #[cfg(feature = "fault-test-gui-attach")]
    attach_fault_armed: bool,
}

impl WindowManager {
    /// `work_area` is the part of the screen windows may occupy (above the taskbar).
    pub fn new(screen: Size, work_area: Rect) -> Self {
        Self {
            windows: Vec::new(),
            next_id: 1,
            focus: None,
            grab: None,
            hover_window: None,
            screen: Rect::new(0, 0, screen.w, screen.h),
            work_area,
            damage: Region::new(),
            last_title_press: None,
            opened: 0,
            cursor: CursorKind::Arrow,
            tasks_changed: false,
            #[cfg(feature = "fault-test-gui-attach")]
            attach_fault_armed: false,
        }
    }

    /// Windows in stacking order (bottom first).
    pub fn windows(&self) -> &[Window] {
        &self.windows
    }

    /// Heap bytes of every window's backing store, for `/sys/memory`.
    pub fn backing_bytes(&self) -> u64 {
        self.windows.iter().map(|w| w.backing_bytes() as u64).sum()
    }

    pub fn focused(&self) -> Option<WindowId> {
        self.focus
    }

    pub fn cursor(&self) -> CursorKind {
        self.cursor
    }

    /// Whether a drag, resize or button press currently owns the pointer.
    pub fn is_grabbing(&self) -> bool {
        self.grab.is_some()
    }

    fn index_of(&self, id: WindowId) -> Option<usize> {
        self.windows.iter().position(|w| w.id == id)
    }

    /// Whether the taskbar needs repainting; clears the flag.
    pub fn take_tasks_changed(&mut self) -> bool {
        core::mem::take(&mut self.tasks_changed)
    }

    /// Takes the accumulated screen damage.
    pub fn take_damage(&mut self) -> Vec<Rect> {
        self.damage.take()
    }

    pub fn damage(&mut self, rect: Rect) {
        self.damage.add(rect.intersection(&self.screen));
    }

    /// Test-only: makes the next native window attachment fail exactly as a
    /// refused window or surface allocation would.
    #[cfg(feature = "fault-test-gui-attach")]
    pub fn arm_attach_fault(&mut self) {
        self.attach_fault_armed = true;
        crate::log::warn!("wm", "test-only window attach fault armed; the next attachment will fail");
    }

    /* ----------------------------------------------------------- lifecycle */

    /// Creates and focuses a window for `kind`.
    pub fn open(&mut self, kind: AppKind, arg: Option<&str>, env: &mut Env) -> WindowId {
        if !cfg!(feature = "legacy-desktop") {
            match crate::process::spawn_app(kind, arg) {
                Ok(pid) => crate::log::info!("gui", "launch {} pid={pid}; waiting for user window", kind.name()),
                Err(error) => {
                    crate::log::warn!("gui", "cannot launch {}: {error}", kind.name());
                    crate::gui::notify("Cannot open application", &format!("{}: {error}", kind.name()));
                }
            }
            // Window attachment is asynchronous: the process creates its own
            // surface through validated graphical IPC after reaching Ring 3.
            return 0;
        }
        self.open_instance(kind, kind.create(arg), kind.default_size(), env)
    }

    pub fn open_remote(&mut self, pending: crate::gui::PendingWindow, env: &mut Env) -> WindowId {
        let handle = pending.handle;
        let owner = pending.owner;
        let kind = pending.kind;
        let app = Box::new(crate::apps::remote::RemoteApp::new(&pending));
        let id = self.open_instance(kind, app, pending.size, env);
        if id == 0 {
            // The client already owns a validated GUI surface. Without a native
            // window it would wait for input forever while holding surface
            // quota, so release the surface: its next GUI call fails and the
            // application exits instead of hanging invisibly. `open_instance`
            // drops the adapter, whose Drop already released the surface, so
            // destroy only what is still owned here: never twice.
            if crate::gui::exists(handle) {
                crate::gui::destroy_local(handle);
            }
            crate::log::warn!("gui", "attach failed pid={owner} handle={handle}; released the client surface");
            return 0;
        }
        if let Some(index) = self.index_of(id) {
            let client = self.windows[index].client_rect().size();
            self.deliver_to(id, &AppEvent::Resized(client), env, &mut Vec::new());
        }
        crate::log::info!("gui", "attached pid={owner} handle={handle} window={id} kind={}", kind as u32);
        id
    }

    fn open_instance(&mut self, kind: AppKind, app: Box<dyn App>, client: Size, env: &mut Env) -> WindowId {
        #[cfg(feature = "fault-test-gui-attach")]
        if core::mem::take(&mut self.attach_fault_armed) {
            crate::log::warn!("wm", "test-only injected failure: native window attachment refused");
            return 0;
        }
        if self.windows.try_reserve(1).is_err() {
            crate::log::warn!("wm", "open refused: window list allocation failed");
            return 0;
        }
        let id = self.next_id;
        self.next_id += 1;
        let mut frame_size = Size::new(client.w + 2, client.h + TITLE_HEIGHT + 1);
        frame_size.w = frame_size.w.min(self.work_area.w - 24);
        frame_size.h = frame_size.h.min(self.work_area.h - 24);

        // Cascade new windows so they never hide each other completely.
        let step = (self.opened % 8) as i32;
        let x = (self.work_area.x + 150 + step * 34).min(self.work_area.right() - frame_size.w - 12).max(self.work_area.x + 6);
        let y = (self.work_area.y + 40 + step * 30).min(self.work_area.bottom() - frame_size.h - 12).max(self.work_area.y + 6);
        self.opened += 1;

        let Ok(window) = Window::new(id, kind, app, Rect::new(x, y, frame_size.w, frame_size.h)) else {
            crate::log::warn!("wm", "open refused: backing surface allocation failed");
            return 0;
        };
        crate::log::info!("wm", "open window {id} \"{}\" at ({x}, {y}) {}x{}", window.title, frame_size.w, frame_size.h);
        self.windows.push(window);
        self.tasks_changed = true;
        self.focus_window(id, env);
        id
    }

    /// Closes a window.
    pub fn close(&mut self, id: WindowId, env: &mut Env) {
        let Some(index) = self.index_of(id) else { return };
        let window = self.windows.remove(index);
        self.tasks_changed = true;
        crate::log::info!("wm", "close window {id} \"{}\"", window.title);
        self.damage(window.paint_extent());
        if self.grab.is_some_and(|g| grab_window(g) == id) {
            self.grab = None;
        }
        if self.hover_window == Some(id) {
            self.hover_window = None;
        }
        if self.focus == Some(id) {
            self.focus = None;
            if let Some(top) = self.windows.iter().rev().find(|w| !w.is_minimized()).map(|w| w.id) {
                self.focus_window(top, env);
            }
        }
    }

    /// Closes the native window whose client surface was destroyed. Handles are
    /// unique, so a stale queued handle simply matches nothing.
    pub fn close_gui_handle(&mut self, handle: u64, env: &mut Env) {
        if let Some(id) = self.windows.iter().find(|w| w.app.gui_handle() == Some(handle)).map(|w| w.id) {
            self.close(id, env);
        }
    }

    /// Userspace clients receive a close event and have a bounded grace period
    /// to finish. Actual process exit or WINDOW_DESTROY removes the native view.
    fn request_close(&mut self, id: WindowId, env: &mut Env) {
        let Some(index) = self.index_of(id) else { return };
        if self.windows[index].app.request_close(env.now_ms) {
            self.close(id, env);
        } else {
            self.windows[index].invalidate_all();
        }
    }

    pub fn minimize(&mut self, id: WindowId, env: &mut Env) {
        let Some(index) = self.index_of(id) else { return };
        let window = &mut self.windows[index];
        if window.is_minimized() {
            return;
        }
        window.minimized_from_maximized = window.is_maximized();
        window.state = WindowState::Minimized;
        window.hover_button = None;
        window.pressed_button = None;
        let extent = window.paint_extent();
        self.tasks_changed = true;
        crate::log::info!("wm", "minimize window {id}");
        self.damage(extent);
        if self.focus == Some(id) {
            self.set_focus(None, env);
            if let Some(next) = self.windows.iter().rev().find(|w| !w.is_minimized()).map(|w| w.id) {
                self.focus_window(next, env);
            }
        }
    }

    pub fn toggle_maximize(&mut self, id: WindowId, env: &mut Env) {
        let Some(index) = self.index_of(id) else { return };
        let work = self.work_area;
        let window = &mut self.windows[index];
        let old_extent = window.paint_extent();
        let old_state = window.state;
        let old_restore = window.restore;
        let (new_frame, new_state) = match window.state {
            WindowState::Maximized => (window.restore.take().unwrap_or(window.frame), WindowState::Normal),
            _ => {
                window.restore = Some(window.frame);
                (Rect::new(work.x, work.y, work.w.min(1922), work.h.min(1117)), WindowState::Maximized)
            }
        };
        let resized = window.set_frame(new_frame);
        if window.frame != new_frame {
            window.state = old_state;
            window.restore = old_restore;
            return;
        }
        window.state = new_state;
        window.invalidate_all();
        let new_extent = window.paint_extent();
        let client = window.client_rect().size();
        crate::log::info!("wm", "{} window {id}", if new_state == WindowState::Maximized { "maximize" } else { "unmaximize" });
        self.damage(old_extent);
        self.damage(new_extent);
        if resized {
            self.deliver_to(id, &AppEvent::Resized(client), env, &mut Vec::new());
        }
    }

    /// Brings `id` to the front and gives it keyboard focus, restoring it first
    /// if it was minimised.
    pub fn focus_window(&mut self, id: WindowId, env: &mut Env) {
        let Some(index) = self.index_of(id) else { return };
        if self.windows[index].is_minimized() {
            let w = &mut self.windows[index];
            w.state = if w.minimized_from_maximized { WindowState::Maximized } else { WindowState::Normal };
            w.invalidate_all();
            crate::log::info!("wm", "restore window {id}");
        }
        if index + 1 != self.windows.len() {
            let w = self.windows.remove(index);
            self.windows.push(w);
        }
        let extent = self.windows.last().map(|w| w.paint_extent());
        if let Some(extent) = extent {
            self.damage(extent);
        }
        self.set_focus(Some(id), env);
    }

    fn set_focus(&mut self, id: Option<WindowId>, env: &mut Env) {
        if self.focus == id {
            return;
        }
        self.tasks_changed = true;
        let old = self.focus;
        self.focus = id;
        if let Some(old) = old {
            if let Some(i) = self.index_of(old) {
                self.windows[i].focused = false;
                self.windows[i].invalidate_frame();
            }
            self.deliver_to(old, &AppEvent::FocusChanged(false), env, &mut Vec::new());
        }
        if let Some(new) = id {
            if let Some(i) = self.index_of(new) {
                self.windows[i].focused = true;
                self.windows[i].invalidate_all();
            }
            crate::log::info!("wm", "focus window {new}");
            self.deliver_to(new, &AppEvent::FocusChanged(true), env, &mut Vec::new());
        }
        #[cfg(feature = "fault-test-gui-attach")]
        if id.is_none() {
            crate::log::info!("wm", "test-only focus cleared: no window holds focus");
        }
    }

    /// Alt+Tab: raises the window at the bottom of the stack.
    pub fn cycle_focus(&mut self, env: &mut Env) {
        let visible: Vec<WindowId> = self.windows.iter().filter(|w| !w.is_minimized()).map(|w| w.id).collect();
        if visible.len() >= 2 {
            self.focus_window(visible[0], env);
        } else if let Some(&only) = visible.first() {
            self.focus_window(only, env);
        }
    }

    /// Closes the focused window (Alt+F4).
    pub fn close_focused(&mut self, env: &mut Env) {
        if let Some(id) = self.focus {
            self.request_close(id, env);
        }
    }

    /// Marks every window for repainting (theme change).
    pub fn invalidate_all(&mut self) {
        for w in &mut self.windows {
            w.invalidate_all();
        }
    }

    /* --------------------------------------------------------------- input */

    fn topmost_at(&self, p: Point) -> Option<(usize, Hit)> {
        self.windows.iter().enumerate().rev().filter(|(_, w)| !w.is_minimized()).find_map(|(i, w)| w.hit_test(p).map(|hit| (i, hit)))
    }

    /// Delivers an event to a window's application and handles its requests.
    fn deliver_to(&mut self, id: WindowId, event: &AppEvent, env: &mut Env, actions: &mut Vec<SystemAction>) {
        let Some(index) = self.index_of(id) else { return };
        let requests = self.windows[index].deliver(event, env.now_ms, env.settings);
        if core::mem::take(&mut self.windows[index].title_changed) {
            self.tasks_changed = true;
        }
        self.handle_requests(id, requests, env, actions);
    }

    fn handle_requests(&mut self, from: WindowId, requests: Vec<Request>, env: &mut Env, actions: &mut Vec<SystemAction>) {
        for request in requests {
            match request {
                Request::Open { kind, arg } => {
                    self.open(kind, arg.as_deref(), env);
                }
                Request::CloseWindow => self.close(from, env),
                Request::Shutdown => actions.push(SystemAction::Shutdown),
                Request::Reboot => actions.push(SystemAction::Reboot),
            }
        }
    }

    /// Routes a keyboard event to the focused window. Returns whether a window took it.
    pub fn handle_key(&mut self, event: KeyEvent, env: &mut Env, actions: &mut Vec<SystemAction>) -> bool {
        match self.focus {
            Some(id) => {
                self.deliver_to(id, &AppEvent::Key(event), env, actions);
                true
            }
            None => false,
        }
    }

    /// Routes a pointer event. Returns `true` if the event was used by the
    /// window system (a window, a grab) and `false` if it fell through to the
    /// desktop background.
    pub fn handle_pointer(&mut self, ev: PointerEvent, env: &mut Env, actions: &mut Vec<SystemAction>) -> bool {
        let p = Point::new(ev.x, ev.y);

        if let Some(grab) = self.grab {
            self.handle_grab(grab, ev, env, actions);
            return true;
        }

        let hit = self.topmost_at(p);
        match ev.kind {
            PointerKind::Move => {
                self.update_hover(hit, env, actions);
                hit.is_some()
            }
            PointerKind::ButtonDown(button) => {
                let Some((index, hit)) = hit else { return false };
                let id = self.windows[index].id;
                self.focus_window(id, env);
                // Re-find: focusing raised the window to the end.
                let index = self.index_of(id).unwrap_or(index);
                match (button, hit) {
                    (Button::Left, Hit::Button(b)) => {
                        self.windows[index].pressed_button = Some(b);
                        self.windows[index].invalidate_frame();
                        self.grab = Some(Grab::Button { window: id, button: b });
                    }
                    (Button::Left, Hit::Title) => self.press_title(id, p, env),
                    (Button::Left, Hit::Edge(edges)) => {
                        let frame = self.windows[index].frame;
                        self.grab = Some(Grab::Resize { window: id, edges, start_pointer: p, start_frame: frame });
                    }
                    (button, Hit::Client(local)) => {
                        if button == Button::Left {
                            self.grab = Some(Grab::Client { window: id });
                        }
                        let event = PointerEvent { kind: ev.kind, x: local.x, y: local.y, buttons: ev.buttons };
                        self.deliver_to(id, &AppEvent::Pointer(event), env, actions);
                    }
                    _ => {}
                }
                true
            }
            PointerKind::ButtonUp(_) | PointerKind::Scroll(_) => {
                let Some((index, Hit::Client(local))) = hit else { return hit.is_some() };
                let id = self.windows[index].id;
                let event = PointerEvent { kind: ev.kind, x: local.x, y: local.y, buttons: ev.buttons };
                self.deliver_to(id, &AppEvent::Pointer(event), env, actions);
                true
            }
        }
    }

    fn press_title(&mut self, id: WindowId, p: Point, env: &mut Env) {
        let double = matches!(self.last_title_press, Some((last, at)) if last == id && env.now_ms.saturating_sub(at) <= DOUBLE_CLICK_MS);
        if double {
            self.last_title_press = None;
            self.toggle_maximize(id, env);
            return;
        }
        self.last_title_press = Some((id, env.now_ms));
        if let Some(index) = self.index_of(id) {
            let w = &self.windows[index];
            if !w.is_maximized() {
                self.grab = Some(Grab::Move { window: id, offset: Point::new(p.x - w.frame.x, p.y - w.frame.y), start: w.frame.origin() });
            }
        }
    }

    fn update_hover(&mut self, hit: Option<(usize, Hit)>, env: &mut Env, actions: &mut Vec<SystemAction>) {
        // Title-bar button hover highlight.
        let hovered_button = match hit {
            Some((index, Hit::Button(b))) => Some((self.windows[index].id, b)),
            _ => None,
        };
        for w in &mut self.windows {
            let want = hovered_button.and_then(|(id, b)| (id == w.id).then_some(b));
            if w.hover_button != want {
                w.hover_button = want;
                w.invalidate_frame();
                crate::log::info!("wm", "hover window {} button {want:?}", w.id);
            }
        }

        // Client-area hover: forward moves, and tell the old window the pointer left.
        let target = match hit {
            Some((index, Hit::Client(local))) => Some((self.windows[index].id, local)),
            _ => None,
        };
        if let Some(old) = self.hover_window
            && target.map(|(id, _)| id) != Some(old)
        {
            self.deliver_to(old, &AppEvent::PointerLeft, env, actions);
            self.hover_window = None;
        }
        self.cursor = CursorKind::Arrow;
        if let Some((id, local)) = target {
            self.hover_window = Some(id);
            let event = PointerEvent { kind: PointerKind::Move, x: local.x, y: local.y, buttons: tiger_input::Buttons::none() };
            self.deliver_to(id, &AppEvent::Pointer(event), env, actions);
            if let Some(i) = self.index_of(id) {
                self.cursor = self.windows[i].app.cursor_at(local);
            }
        }
    }

    fn handle_grab(&mut self, grab: Grab, ev: PointerEvent, env: &mut Env, actions: &mut Vec<SystemAction>) {
        let p = Point::new(ev.x, ev.y);
        let released = matches!(ev.kind, PointerKind::ButtonUp(Button::Left));
        match grab {
            Grab::Client { window } => {
                if let Some(i) = self.index_of(window) {
                    let origin = self.windows[i].client_screen_rect().origin();
                    let event = PointerEvent { kind: ev.kind, x: p.x - origin.x, y: p.y - origin.y, buttons: ev.buttons };
                    self.deliver_to(window, &AppEvent::Pointer(event), env, actions);
                    if let Some(i) = self.index_of(window) {
                        self.cursor = self.windows[i].app.cursor_at(Point::new(p.x - origin.x, p.y - origin.y));
                    }
                }
                if released {
                    self.grab = None;
                }
            }
            Grab::Move { window, offset, start } => {
                if matches!(ev.kind, PointerKind::Move) {
                    self.move_window(window, Point::new(p.x - offset.x, p.y - offset.y));
                }
                if released {
                    self.grab = None;
                    if let Some(i) = self.index_of(window) {
                        let f = self.windows[i].frame;
                        if f.origin() != start {
                            crate::log::info!("wm", "moved window {window} to ({}, {})", f.x, f.y);
                        }
                    }
                }
            }
            Grab::Resize { window, edges, start_pointer, start_frame } => {
                if matches!(ev.kind, PointerKind::Move) {
                    self.resize_window(window, edges, start_pointer, start_frame, p, env);
                }
                if released {
                    self.grab = None;
                    if let Some(i) = self.index_of(window) {
                        let f = self.windows[i].frame;
                        crate::log::info!("wm", "resized window {window} to {}x{}", f.w, f.h);
                    }
                }
            }
            Grab::Button { window, button } => {
                let Some(i) = self.index_of(window) else {
                    self.grab = None;
                    return;
                };
                let over = self.windows[i].frame.contains(p)
                    && self.windows[i]
                        .button_rect(button)
                        .contains(Point::new(p.x - self.windows[i].frame.x, p.y - self.windows[i].frame.y));
                let w = &mut self.windows[i];
                let want = over.then_some(button);
                if w.hover_button != want {
                    w.hover_button = want;
                    w.invalidate_frame();
                }
                if released {
                    w.pressed_button = None;
                    w.invalidate_frame();
                    self.grab = None;
                    if over {
                        match button {
                            TitleButton::Close => self.request_close(window, env),
                            TitleButton::Minimize => self.minimize(window, env),
                            TitleButton::Maximize => self.toggle_maximize(window, env),
                        }
                    }
                }
            }
        }
    }

    fn move_window(&mut self, id: WindowId, desired: Point) {
        let Some(i) = self.index_of(id) else { return };
        let work = self.work_area;
        let w = &mut self.windows[i];
        // Keep the title bar reachable: never lose it off-screen or under the taskbar.
        let x = desired.x.clamp(MIN_VISIBLE_X - w.frame.w, self.screen.w - MIN_VISIBLE_X);
        let y = desired.y.clamp(work.y, work.bottom() - TITLE_HEIGHT);
        if (x, y) == (w.frame.x, w.frame.y) {
            return;
        }
        let old = w.paint_extent();
        w.set_frame(Rect::new(x, y, w.frame.w, w.frame.h));
        let new = w.paint_extent();
        self.damage(old);
        self.damage(new);
    }

    fn resize_window(&mut self, id: WindowId, edges: Edges, start_pointer: Point, start: Rect, p: Point, env: &mut Env) {
        let Some(i) = self.index_of(id) else { return };
        let work = self.work_area;
        let min = self.windows[i].min_frame;
        let (dx, dy) = (p.x - start_pointer.x, p.y - start_pointer.y);
        let mut left = start.x;
        let mut right = start.right();
        let mut bottom = start.bottom();
        if edges.left {
            left = (start.x + dx).min(start.right() - min.w).max(work.x - start.w / 2);
            left = left.max(right - 1922);
        }
        if edges.right {
            right = (start.right() + dx).max(start.x + min.w).min(left + 1922).min(work.right());
        }
        if edges.bottom {
            bottom = (start.bottom() + dy).max(start.y + min.h).min(work.bottom()).min(start.y + 1117);
        }
        let new = Rect::from_ltrb(left, start.y, right, bottom);
        if new == self.windows[i].frame {
            return;
        }
        let old_extent = self.windows[i].paint_extent();
        let resized = self.windows[i].set_frame(new);
        let new_extent = self.windows[i].paint_extent();
        let client = self.windows[i].client_rect().size();
        self.damage(old_extent);
        self.damage(new_extent);
        if resized {
            self.deliver_to(id, &AppEvent::Resized(client), env, &mut Vec::new());
        }
    }

    /* -------------------------------------------------------------- update */

    /// Runs application timers and repaints dirty windows, recording damage.
    pub fn update(&mut self, env: &mut Env, actions: &mut Vec<SystemAction>) {
        let now = env.now_ms;
        let due: Vec<WindowId> = self
            .windows
            .iter_mut()
            .filter(|w| !w.is_minimized() || w.app.background_ticks())
            .filter_map(|w| {
                let interval = w.app.tick_interval_ms()?;
                if w.next_tick_ms.is_none_or(|t| now >= t) {
                    w.next_tick_ms = Some(now + interval);
                    Some(w.id)
                } else {
                    None
                }
            })
            .collect();
        for id in due {
            self.deliver_to(id, &AppEvent::Tick, env, actions);
        }

        let mut rects = Vec::new();
        for w in &mut self.windows {
            if w.is_minimized() {
                continue;
            }
            let (client, frame) = w.render(env.theme, env.settings);
            rects.extend(client);
            rects.extend(frame);
        }
        for r in rects {
            self.damage(r);
        }
    }

    /// Composites all windows into `canvas`, limited to `clip`.
    pub fn paint(&self, canvas: &mut Canvas, clip: Rect) {
        for w in &self.windows {
            if !w.is_minimized() {
                w.paint(canvas, clip);
            }
        }
    }
}

fn grab_window(grab: Grab) -> WindowId {
    match grab {
        Grab::Client { window } | Grab::Move { window, .. } | Grab::Resize { window, .. } | Grab::Button { window, .. } => window,
    }
}
