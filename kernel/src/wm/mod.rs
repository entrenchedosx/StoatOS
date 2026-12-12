//! Window manager: z-order, focus, dragging, resizing, minimise/maximise/close,
//! and routing of keyboard and pointer input to application windows.
//!
//! The manager keeps every window's pixels in its own surface and tracks which
//! parts of the screen changed ([`take_damage`](WindowManager::take_damage));
//! the desktop compositor repaints only those parts.

pub mod motion;
pub mod occlusion;
pub mod window;

use alloc::boxed::Box;
use alloc::format;
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::geom::{MAX_REGION_RECTS, Point, Rect, Region, Size};
use stoat_input::{Button, KeyEvent, PointerEvent, PointerKind};

use crate::apps::{App, AppEvent, AppKind, Request};
use crate::desktop::settings::Settings;
use crate::ui::cursor::CursorKind;
use crate::ui::theme::{Theme, metrics};
use stoat_gfx::spring::ONE;
use window::{
    Edges, Ghost, Hit, MAX_TOTAL_GLASS_CACHE_BYTES, SnapSide, TITLE_HEIGHT, TitleButton, Window, WindowId, WindowState, glass_depends_on,
};

/// Double-click interval for the title bar (maximise toggle).
const DOUBLE_CLICK_MS: u64 = 450;
/// How much of a window must stay on screen horizontally.
const MIN_VISIBLE_X: i32 = 120;
/// Largest frame a window may have: the surface limit the clients negotiate.
const MAX_FRAME_W: i32 = 1922;
const MAX_FRAME_H: i32 = 1117;
/// Most closing windows kept on screen at once; more are simply removed.
const MAX_GHOSTS: usize = 6;
/// Pointer distance from the press point before a snapped or maximised window
/// is pulled out of its state by dragging its title bar.
const UNSNAP_DRAG: i32 = 6;

/// Where a dragged window will land if the button is released now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SnapTarget {
    Left,
    Right,
    Maximize,
}

/// One Alt+Tab gesture: the stacking order captured when Alt+Tab was first
/// pressed, so that repeated Tab presses walk a stable list even though every
/// step raises a window.
struct SwitchSession {
    order: Vec<WindowId>,
    index: usize,
}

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
    Client {
        window: WindowId,
    },
    /// `pull` is set while the window is maximised or snapped: it only leaves
    /// that state once the pointer has moved far enough to be a real drag.
    Move {
        window: WindowId,
        offset: Point,
        start: Point,
        pull: Option<Point>,
    },
    Resize {
        window: WindowId,
        edges: Edges,
        start_pointer: Point,
        start_frame: Rect,
    },
    Button {
        window: WindowId,
        button: TitleButton,
    },
}

/// Monotonic count of client surface presentations, updated by every present
/// path without taking the window-manager lock. The shell uses it to label a
/// repaint as its own steady-state path.
static PRESENTATIONS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn note_presentation() {
    PRESENTATIONS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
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
    switch: Option<SwitchSession>,
    /// Uptime at the last `update`, for time-based animation while painting.
    clock_ms: u64,
    /// Windows hidden by "show desktop", restored by the next toggle.
    desktop_stash: Vec<WindowId>,
    snap_preview: Option<(SnapTarget, Rect)>,
    opened: u32,
    cursor: CursorKind,
    /// Destination of the kernel-coordinated cross-window drag, if any.
    drag_target: Option<WindowId>,
    /// Source native window, retained after the payload reaches `Dropped`.
    drag_source: Option<WindowId>,
    /// Set when the primary button was released over the desktop: the shell
    /// takes the payload and completes the operation.
    desktop_drop: Option<Point>,
    /// The source of a cross-window drop whose DRAG_END is held until the destination process
    /// reports it finished handling the drop: source window, time of the drop, copy flag.
    pending_end: Option<(WindowId, u64, bool)>,
    /// Set when anything the taskbar shows (window list, focus, titles) changed.
    tasks_changed: bool,
    /// Windows whose focus visuals changed before the next update. Their
    /// damage is recorded once, after every spring has stepped to this frame's
    /// geometry, so exposed pieces from two slightly different animation
    /// extents cannot overlap and merge into a bounding box.
    focus_damage: [Option<WindowId>; 4],
    /// Windows that have been closed and are animating away. They own only a
    /// copy of their last picture, never an application.
    ghosts: Vec<Ghost>,
    /// Reused list of windows whose application tick is due this pass. The
    /// remote client ticks every 16 ms, so collecting into a fresh vector here
    /// allocated from the idle loop even when nothing painted.
    due_scratch: Vec<WindowId>,
    /// Dock buttons, so a minimising window can travel to its own.
    dock_targets: Vec<(WindowId, Rect)>,
    /// Reduced motion: nothing animates.
    reduce_motion: bool,
    /// Frames left in which the last spring snap is still being presented.
    /// The snap frame reports rest, but it is a transitional repaint, not a
    /// settled one; the same-frame cache check waits it out.
    settle_guard: u8,
    /// Frames left in which a title-button hover change is still settling.
    /// The button repaint is a chrome transition, not a stable glass frame.
    hover_guard: u8,
    /// Uptime and position of the last window move, for the light tilt.
    last_move: Option<(u64, Point)>,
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
            switch: None,
            clock_ms: 0,
            desktop_stash: Vec::new(),
            snap_preview: None,
            opened: 0,
            cursor: CursorKind::Arrow,
            drag_target: None,
            drag_source: None,
            desktop_drop: None,
            pending_end: None,
            tasks_changed: false,
            focus_damage: [None; 4],
            ghosts: Vec::new(),
            due_scratch: Vec::new(),
            dock_targets: Vec::new(),
            reduce_motion: false,
            settle_guard: 0,
            hover_guard: 0,
            last_move: None,
            #[cfg(feature = "fault-test-gui-attach")]
            attach_fault_armed: false,
        }
    }

    /// The topmost window whose client contains `rect`, provided nothing is
    /// drawn above that rectangle and the window's retained glass body can be
    /// reused as-is. The compositor can then repaint just that client content
    /// over the body instead of rebuilding the scene around it.
    fn content_window(&self, rect: Rect) -> Option<usize> {
        let index = self.windows.iter().rposition(|w| !w.is_minimized() && w.client_screen_rect().contains_rect(&rect))?;
        if !self.windows[index].cached_glass_ready() {
            return None;
        }
        if self.windows[index + 1..].iter().any(|w| !w.is_minimized() && w.frame.intersects(&rect)) {
            return None;
        }
        if self.ghosts.iter().any(|ghost| ghost.extent().intersects(&rect)) {
            return None;
        }
        Some(index)
    }

    /// Whether `rect` can be repainted as client content only.
    pub fn cached_content(&self, rect: Rect) -> bool {
        self.content_window(rect).is_some()
    }

    /// Repaints `rect` from a retained body plus the window's client surface.
    /// Returns false when the general scene-aware path must be used.
    pub fn paint_content(&mut self, canvas: &mut Canvas, rect: Rect) -> bool {
        let Some(index) = self.content_window(rect) else { return false };
        self.windows[index].paint_content(canvas, rect)
    }

    pub fn windows(&self) -> &[Window] {
        &self.windows
    }

    /// Heap bytes of every window's backing store, for `/sys/memory`.
    pub fn backing_bytes(&self) -> u64 {
        self.windows.iter().map(|w| w.backing_bytes() as u64).sum::<u64>()
            + self.ghosts.iter().map(|g| g.backing_bytes() as u64).sum::<u64>()
    }

    /// Bytes currently held by all retained window glass bodies. Bounded by
    /// [`MAX_TOTAL_GLASS_CACHE_BYTES`].
    pub fn glass_cache_bytes(&self) -> u64 {
        self.windows.iter().map(|w| w.glass_cache_bytes() as u64).sum::<u64>()
    }

    pub fn focused(&self) -> Option<WindowId> {
        self.focus
    }

    /// True while any window or closing ghost is still moving. The same-frame
    /// cache check only compares settled frames: the animated path scales and
    /// clips a whole surface, which is not the retained-body path this test
    /// exists to prove, and comparing it would conflate two different
    /// rasterisers. Also used by the shell paint budget to label a repaint as
    /// settled.
    pub fn is_animating(&self) -> bool {
        self.grab.is_some()
            || self.settle_guard > 0
            || self.hover_guard > 0
            || self.windows.iter().any(|window| window.is_settling() || window.anim_frames > 0)
            || !self.ghosts.is_empty()
    }

    /// Number of client surface presentations since boot.
    pub fn presentations(&self) -> u64 {
        PRESENTATIONS.load(core::sync::atomic::Ordering::Relaxed)
    }

    pub fn cursor(&self) -> CursorKind {
        self.cursor
    }

    /// Computes the cursor for a screen point from the window hit-test and the
    /// application's own control map. Called on move, not on paint, so cursor
    /// changes damage only the old and new cursor rectangles.
    pub fn cursor_for(&self, p: Point) -> CursorKind {
        if crate::drag::is_dragging() {
            return if crate::drag::copy_operation() {
                CursorKind::Copy
            } else if self.drag_target.is_some() {
                CursorKind::Drag
            } else {
                CursorKind::No
            };
        }
        let Some((index, hit)) = self.topmost_at(p) else {
            return CursorKind::Arrow;
        };
        match hit {
            Hit::Title => CursorKind::Move,
            Hit::Button(_) => CursorKind::Hand,
            Hit::Edge(edges) => edge_cursor(edges),
            Hit::Client(local) => self.windows[index].app.cursor_at(local),
        }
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

    /// Copies the accumulated screen damage out and clears it. The region is
    /// inline storage, so collecting damage does not allocate.
    pub fn take_damage(&mut self) -> ([Rect; MAX_REGION_RECTS], usize) {
        let mut out = [Rect::default(); MAX_REGION_RECTS];
        let len = self.damage.rects().len();
        out[..len].copy_from_slice(self.damage.rects());
        self.damage.clear();
        (out, len)
    }

    pub fn damage(&mut self, rect: Rect) {
        self.damage.add(rect.intersection(&self.screen));
    }

    /// Damages the part of window `index` that is not covered by a window
    /// above it. The window above repaints its own extent in the same frame, so
    /// its pixels are not lost. Keeping the pieces disjoint stops `Region`
    /// from merging two overlapping window extents into one wasteful bounding
    /// box: a focus change between a Calculator and the Terminal used to
    /// damage their union box plus the dock, crossing the benchmark's
    /// half-screen threshold even though no whole-screen blit happened.
    fn note_focus_damage(&mut self, id: WindowId) {
        if self.focus_damage.contains(&Some(id)) {
            return;
        }
        if let Some(slot) = self.focus_damage.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(id);
        }
    }

    fn damage_exposed(&mut self, index: usize, rect: Rect) {
        let mut holes = [Rect::default(); 16];
        let mut hole_count = 0;
        for above in &self.windows[index + 1..] {
            let hole = above.damage_extent();
            if hole.intersects(&rect) {
                if hole_count == holes.len() {
                    self.damage(rect);
                    return;
                }
                holes[hole_count] = hole;
                hole_count += 1;
            }
        }
        // Closing ghosts are above every live window too.
        for ghost in &self.ghosts {
            let hole = ghost.damage_extent();
            if hole.intersects(&rect) {
                if hole_count == holes.len() {
                    self.damage(rect);
                    return;
                }
                holes[hole_count] = hole;
                hole_count += 1;
            }
        }
        if hole_count == 0 {
            self.damage(rect);
            return;
        }
        let mut pieces = [Rect::default(); 64];
        pieces[0] = rect;
        let mut piece_count = 1;
        for hole in &holes[..hole_count] {
            let mut next = [Rect::default(); 64];
            let mut next_count = 0;
            for piece in &pieces[..piece_count] {
                let overlap = piece.intersection(hole);
                if overlap.is_empty() {
                    if next_count == next.len() {
                        self.damage(rect);
                        return;
                    }
                    next[next_count] = *piece;
                    next_count += 1;
                    continue;
                }
                let push = |r: Rect, next: &mut [Rect; 64], next_count: &mut usize| {
                    if !r.is_empty() {
                        if *next_count == next.len() {
                            return false;
                        }
                        next[*next_count] = r;
                        *next_count += 1;
                    }
                    true
                };
                if piece.y < hole.y {
                    let h = hole.y - piece.y;
                    if !push(Rect::new(piece.x, piece.y, piece.w, h), &mut next, &mut next_count) {
                        self.damage(rect);
                        return;
                    }
                }
                if hole.bottom() < piece.bottom() {
                    let y = hole.bottom();
                    if !push(Rect::new(piece.x, y, piece.w, piece.bottom() - y), &mut next, &mut next_count) {
                        self.damage(rect);
                        return;
                    }
                }
                let top = piece.y.max(hole.y);
                let h = piece.bottom().min(hole.bottom()) - top;
                if h > 0 {
                    if piece.x < hole.x {
                        let w = hole.x - piece.x;
                        if !push(Rect::new(piece.x, top, w, h), &mut next, &mut next_count) {
                            self.damage(rect);
                            return;
                        }
                    }
                    if hole.right() < piece.right() {
                        let x = hole.right();
                        if !push(Rect::new(x, top, piece.right() - x, h), &mut next, &mut next_count) {
                            self.damage(rect);
                            return;
                        }
                    }
                }
            }
            pieces = next;
            piece_count = next_count;
            if piece_count == 0 {
                return;
            }
        }
        for piece in &pieces[..piece_count] {
            self.damage(*piece);
        }
    }

    /// Every window's cached glass is stale: the scene behind all of them
    /// changed (wallpaper, icons, z-order, a window appeared or disappeared).
    pub fn invalidate_glass(&mut self) {
        for w in &mut self.windows {
            w.bump_backdrop();
        }
    }

    /// The pixels of the window at `index` changed, so windows above it that
    /// sample that rectangle now have a different backdrop. The window itself
    /// is not affected: its own content is composited over its glass, not
    /// under it. Bumping only overlapping windows is exact: a window outside
    /// the changed rectangle, including its 32-pixel lens margin, cannot see
    /// any of those pixels.
    fn invalidate_glass_above(&mut self, index: usize, changed: Rect) {
        if changed.is_empty() {
            return;
        }
        // A bumped body is only rebuilt when its window is painted. The pixels
        // whose backdrop changed must therefore be damaged as well, or the
        // presentation buffer keeps the old blurred composition even though
        // the cache has been marked stale. The reach includes the lens margin
        // around the changed rectangle; outside it the window cannot sample
        // any of the new pixels.
        let reach = changed.outset(crate::ui::glass::MARGIN);
        let mut damaged = Vec::new();
        for above in &mut self.windows[index + 1..] {
            if glass_depends_on(above.frame, changed) {
                above.bump_backdrop();
                // A settling or opening window already presents its whole
                // extent in this frame. Adding its frame here as well would
                // overlap the lower window's exposed pieces and make `Region`
                // collapse them into a half-screen bounding box.
                if above.is_settling() || above.anim_frames > 0 {
                    continue;
                }
                let visible = above.frame.intersection(&reach);
                if !visible.is_empty() {
                    damaged.push(visible);
                }
            }
        }
        for rect in damaged {
            self.damage(rect);
        }
    }

    /// A layer below every window changed (the desktop icon layer). Only the
    /// windows whose glass can sample the rectangle are stale; the rest keep
    /// their bodies.
    pub fn invalidate_glass_at(&mut self, changed: Rect) {
        #[cfg(feature = "glass-cache-check-fault")]
        {
            // Deliberate test-only defect: the same-frame comparator must catch
            // the stale body left after a desktop icon moves under glass.
            let _ = (self, changed);
        }
        #[cfg(not(feature = "glass-cache-check-fault"))]
        {
            if changed.is_empty() {
                return;
            }
            let mut damaged = Vec::new();
            for window in &mut self.windows {
                if glass_depends_on(window.frame, changed) {
                    window.bump_backdrop();
                    // Invalidating the body is not enough: the presentation
                    // buffer still contains the old blurred backdrop. Repaint
                    // the affected window so the visible pixels are rebuilt
                    // too. Only windows whose glass can see the change are
                    // touched.
                    damaged.push(window.paint_extent());
                    #[cfg(feature = "glass-cache-check")]
                    crate::log::info!(
                        "glass-body",
                        "backdrop changed for window {} at {},{} {}x{}",
                        window.id,
                        changed.x,
                        changed.y,
                        changed.w,
                        changed.h
                    );
                }
            }
            for rect in damaged {
                self.damage(rect);
            }
        }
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
        // The OS installer is a trusted system component: its block-write path
        // is not a userspace capability and cannot be requested through the GUI
        // protocol. Open it as a native kernel window regardless of whether the
        // ordinary applications are running in Ring 3. It exists only in the
        // installer live medium.
        #[cfg(feature = "installer-target")]
        if kind == AppKind::OsInstaller {
            return self.open_instance(kind, Box::new(crate::apps::os_installer::OsInstaller::new()), kind.default_size(), env);
        }
        // Reading the installed-package registry and starting a registered
        // executable are trusted desktop actions, so this window is hosted by
        // the kernel rather than by a Ring 3 process. The tools it launches are
        // ordinary unprivileged Ring 3 programs.
        #[cfg(feature = "security-edition")]
        if kind == AppKind::SecurityTools {
            return self.open_instance(kind, Box::new(crate::apps::security_tools::SecurityTools::new()), kind.default_size(), env);
        }
        if !cfg!(feature = "legacy-desktop") {
            match crate::process::spawn_app(kind, arg) {
                Ok(pid) => crate::log::info!("gui", "launch {} pid={pid}; waiting for user window", kind.name()),
                Err(error) => {
                    crate::log::warn!("gui", "cannot launch {}: {error}", kind.name());
                    crate::gui::notify(&format!("Couldn't open {}", kind.name()), &format!("{error}"));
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
        let mut window = window;
        self.reduce_motion = env.settings.reduce_motion;
        window.anim.open(self.reduce_motion);
        self.windows.push(window);
        self.tasks_changed = true;
        // A new window is pushed on top. It is above every existing window,
        // so it cannot appear in their backdrops: only the new window's own
        // (not yet built) glass needs the new scene. The focus change below
        // invalidates the old and new focus blends. Rebuilding every window
        // here made each launch pay a full glass rebuild for windows the new
        // one did not affect.
        self.focus_window(id, env);
        id
    }

    /// Closes a window.
    pub fn close(&mut self, id: WindowId, env: &mut Env) {
        let Some(index) = self.index_of(id) else { return };
        // A window disappearing must not leave the desktop with a live drag or
        // a destination highlight pointing at freed application state.
        let closes_source = self.windows[index].app.gui_handle().is_some_and(|handle| crate::drag::source_handle() == Some(handle));
        let closes_target = self.drag_target == Some(id);
        if closes_source || closes_target {
            self.cancel_external_drag(env);
        }
        let mut window = self.windows.remove(index);
        self.invalidate_glass();
        self.tasks_changed = true;
        crate::log::info!("wm", "close window {id} \"{}\"", window.title);
        let extent = window.paint_extent();
        window.release_surfaces();
        self.damage(extent);
        if self.grab.is_some_and(|g| grab_window(g) == id) {
            // The pointer was captured by a window that no longer exists:
            // release it and drop any snap outline drawn for that drag.
            self.grab = None;
            self.set_snap_preview(None);
            crate::log::info!("wm", "pointer grab released: owner window {id} closed");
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
        // The window is gone, but its last picture stays up while it recedes.
        // `into_ghost` drops the application (releasing its surface and
        // everything else it owned) and keeps only the compositor's own pixel
        // copy, so nothing drawn from here on can reach freed state.
        if !self.reduce_motion && window.is_drawn() && self.ghosts.len() < MAX_GHOSTS {
            let ghost = window.into_ghost(false);
            let extent = ghost.extent();
            self.ghosts.push(ghost);
            self.damage(extent);
            crate::log::info!("wm", "window {id} receding ({} closing)", self.ghosts.len());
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
        if self.minimize_window(id) && self.focus == Some(id) {
            self.set_focus(None, env);
            if let Some(next) = self.windows.iter().rev().find(|w| !w.is_minimized()).map(|w| w.id) {
                self.focus_window(next, env);
            }
        }
    }

    /// Hides a window without choosing a new focus. Returns whether it changed.
    fn minimize_window(&mut self, id: WindowId) -> bool {
        let Some(index) = self.index_of(id) else { return false };
        let window = &mut self.windows[index];
        if window.is_minimized() {
            return false;
        }
        window.minimized_from_maximized = window.is_maximized();
        window.state = WindowState::Minimized;
        window.hover_button = None;
        window.pressed_button = None;
        let dock = self
            .dock_targets
            .iter()
            .find(|(w, _)| *w == id)
            .map(|(_, r)| *r)
            .unwrap_or_else(|| Rect::new(self.screen.w / 2 - 22, self.screen.bottom() - 54, 44, 44));
        let window = &mut self.windows[index];
        window.anim.set_minimized(true, dock, self.reduce_motion);
        let extent = window.paint_extent();
        self.tasks_changed = true;
        crate::log::info!("wm", "minimize window {id}");
        self.damage(extent);
        // A lower window disappearing changes the backdrop of every visible
        // window above it. Reduced motion skips the settling updates that
        // would otherwise catch this, so invalidate here as well.
        self.invalidate_glass_above(index, extent);
        true
    }

    /// Moves a window to `frame` with the given state, repaints what it
    /// uncovers and tells the client its new size. Returns false (leaving the
    /// window untouched) when the new backing surface cannot be allocated.
    fn place(&mut self, id: WindowId, frame: Rect, state: WindowState, snap: Option<SnapSide>, env: &mut Env) -> bool {
        self.place_with(id, frame, state, snap, true, env)
    }

    /// [`place`](Self::place), choosing whether the picture travels to the new
    /// frame (maximise, snap, restore) or jumps (a window pulled out from under
    /// the pointer, which must stay with the pointer).
    fn place_with(&mut self, id: WindowId, frame: Rect, state: WindowState, snap: Option<SnapSide>, animate: bool, env: &mut Env) -> bool {
        let Some(index) = self.index_of(id) else { return false };
        let reduced = self.reduce_motion;
        let window = &mut self.windows[index];
        let old_extent = window.paint_extent();
        let old_state = window.state;
        let (old_frame, shown) = (window.frame, window.visual_frame());
        let resized = window.set_frame(frame);
        if window.frame != frame {
            return false;
        }
        if animate && old_frame != frame {
            let token = match (old_state, state) {
                (_, WindowState::Maximized) => motion::cfg::MAXIMIZE,
                (WindowState::Maximized | WindowState::Minimized, WindowState::Normal) => motion::cfg::RESTORE,
                _ => motion::cfg::GEOMETRY,
            };
            window.anim.move_from_with(old_frame, shown, reduced, token);
        } else {
            window.anim.geo.snap(ONE);
        }
        window.state = state;
        window.snap = snap;
        window.invalidate_all();
        // A same-size move does not pass through `set_frame`'s resize path, so
        // move the retained body to the new place while keeping its surface.
        window.invalidate_glass();
        let new_extent = window.paint_extent();
        let client = window.client_rect().size();
        self.damage(old_extent);
        self.damage(new_extent);
        self.invalidate_glass_above(index, old_extent.union(&new_extent));
        if resized {
            self.deliver_to(id, &AppEvent::Resized(client), env, &mut Vec::new());
        }
        true
    }

    /// Records a window's geometry in the log; the test harness replays these
    /// lines to learn where windows are.
    fn log_frame(&self, id: WindowId) {
        if let Some(index) = self.index_of(id) {
            let f = self.windows[index].frame;
            crate::log::info!("wm", "window {id} now at ({}, {}) {}x{}", f.x, f.y, f.w, f.h);
        }
    }

    fn maximized_frame(&self) -> Rect {
        let work = self.work_area;
        Rect::new(work.x, work.y, work.w.min(MAX_FRAME_W), work.h.min(MAX_FRAME_H))
    }

    fn snap_frame(&self, side: SnapSide) -> Rect {
        let work = self.work_area;
        let width = (work.w / 2).min(MAX_FRAME_W);
        let x = match side {
            SnapSide::Left => work.x,
            SnapSide::Right => work.right() - width,
        };
        Rect::new(x, work.y, width, work.h.min(MAX_FRAME_H))
    }

    /// The geometry a snapped or maximised window returns to. A window that is
    /// already snapped or maximised keeps the size it had before.
    fn remember_restore(window: &mut Window) {
        if window.state == WindowState::Normal && window.snap.is_none() || window.restore.is_none() {
            window.restore = Some(window.frame);
        }
    }

    pub fn toggle_maximize(&mut self, id: WindowId, env: &mut Env) {
        let Some(index) = self.index_of(id) else { return };
        let maximized_frame = self.maximized_frame();
        let window = &mut self.windows[index];
        let (old_state, old_snap, old_restore) = (window.state, window.snap, window.restore);
        let (frame, state) = if window.state == WindowState::Maximized {
            (window.restore.take().unwrap_or(window.frame), WindowState::Normal)
        } else {
            Self::remember_restore(window);
            (maximized_frame, WindowState::Maximized)
        };
        if !self.place(id, frame, state, None, env) {
            if let Some(i) = self.index_of(id) {
                let w = &mut self.windows[i];
                (w.state, w.snap, w.restore) = (old_state, old_snap, old_restore);
            }
            return;
        }
        crate::log::info!("wm", "{} window {id}", if state == WindowState::Maximized { "maximize" } else { "unmaximize" });
        self.log_frame(id);
    }

    /// Fills the left or right half of the work area, remembering the old
    /// geometry. Returns false when the window cannot be that narrow.
    pub fn snap_window(&mut self, id: WindowId, side: SnapSide, env: &mut Env) -> bool {
        let Some(index) = self.index_of(id) else { return false };
        let frame = self.snap_frame(side);
        let window = &mut self.windows[index];
        if frame.w < window.min_frame.w || frame.h < window.min_frame.h {
            crate::log::info!("wm", "snap refused for window {id}: half the work area is below the minimum size");
            return false;
        }
        let old = (window.restore, window.state, window.snap);
        Self::remember_restore(window);
        if !self.place(id, frame, WindowState::Normal, Some(side), env) {
            if let Some(i) = self.index_of(id) {
                (self.windows[i].restore, self.windows[i].state, self.windows[i].snap) = old;
            }
            return false;
        }
        crate::log::info!("wm", "snap window {id} {}", if side == SnapSide::Left { "left" } else { "right" });
        self.log_frame(id);
        true
    }

    /// Returns a snapped or maximised window to the geometry it had before.
    pub fn restore_window(&mut self, id: WindowId, env: &mut Env) -> bool {
        let Some(index) = self.index_of(id) else { return false };
        let window = &self.windows[index];
        if window.state == WindowState::Normal && window.snap.is_none() {
            return false;
        }
        let frame = window.restore.unwrap_or(window.frame);
        let restored = self.place(id, frame, WindowState::Normal, None, env);
        if restored {
            if let Some(i) = self.index_of(id) {
                self.windows[i].restore = None;
            }
            crate::log::info!("wm", "restore window {id} to its previous size");
            self.log_frame(id);
        }
        restored
    }

    /// Super+Left / Super+Right on the focused window.
    pub fn snap_focused(&mut self, side: SnapSide, env: &mut Env) {
        let Some(id) = self.focus else { return };
        let Some(index) = self.index_of(id) else { return };
        let window = &self.windows[index];
        match window.snap {
            // Moving toward the side the window is not on first undoes the snap.
            Some(current) if current != side => {
                self.restore_window(id, env);
            }
            Some(_) => {}
            None if window.is_maximized() => {
                self.restore_window(id, env);
                self.snap_window(id, side, env);
            }
            None => {
                self.snap_window(id, side, env);
            }
        }
    }

    /// Super+Up: maximise. Super+Down: restore, or minimise a normal window.
    pub fn grow_or_shrink_focused(&mut self, up: bool, env: &mut Env) {
        let Some(id) = self.focus else { return };
        let Some(index) = self.index_of(id) else { return };
        let window = &self.windows[index];
        if up {
            if window.state != WindowState::Maximized {
                self.toggle_maximize(id, env);
            }
        } else if !self.restore_window(id, env) {
            self.minimize(id, env);
        }
    }

    /// Super+D: hide every window, or bring back the ones the last call hid.
    pub fn toggle_show_desktop(&mut self, env: &mut Env) {
        let visible: Vec<WindowId> = self.windows.iter().filter(|w| !w.is_minimized()).map(|w| w.id).collect();
        if !visible.is_empty() {
            for &id in &visible {
                self.minimize_window(id);
            }
            self.desktop_stash = visible;
            self.set_focus(None, env);
            crate::log::info!("wm", "show desktop: hid {} window(s)", self.desktop_stash.len());
            return;
        }
        let stash = core::mem::take(&mut self.desktop_stash);
        let mut restored = 0;
        let mut top = None;
        // Restore in stacking order so the previous top window ends up on top.
        let order: Vec<WindowId> = self.windows.iter().map(|w| w.id).filter(|id| stash.contains(id)).collect();
        for id in order {
            let Some(index) = self.index_of(id) else { continue };
            let w = &mut self.windows[index];
            w.state = if w.minimized_from_maximized { WindowState::Maximized } else { WindowState::Normal };
            w.anim.set_minimized(false, Rect::new(0, 0, 0, 0), self.reduce_motion);
            w.invalidate_all();
            let extent = w.paint_extent();
            crate::log::info!("wm", "restore window {id}");
            self.damage(extent);
            // The restored window reappears under any window above it.
            self.invalidate_glass_above(index, extent);
            restored += 1;
            top = Some(id);
        }
        self.tasks_changed = true;
        if let Some(id) = top {
            self.focus_window(id, env);
        }
        crate::log::info!("wm", "show desktop: restored {restored} window(s)");
    }

    /// Brings `id` to the front and gives it keyboard focus, restoring it first
    /// if it was minimised.
    pub fn focus_window(&mut self, id: WindowId, env: &mut Env) {
        let Some(index) = self.index_of(id) else { return };
        if self.windows[index].is_minimized() {
            let w = &mut self.windows[index];
            w.state = if w.minimized_from_maximized { WindowState::Maximized } else { WindowState::Normal };
            w.anim.set_minimized(false, Rect::new(0, 0, 0, 0), self.reduce_motion);
            w.invalidate_all();
            crate::log::info!("wm", "restore window {id}");
        }
        if index + 1 != self.windows.len() {
            let w = self.windows.remove(index);
            self.windows.push(w);
            // The stack order changed: every backdrop changed with it.
            self.invalidate_glass();
        }
        // A focus change queues both windows' damage for `update`, after the
        // springs have stepped. Only a raise that does not change focus needs
        // an immediate extent here.
        if self.focus == Some(id) {
            let top = self.windows.len().saturating_sub(1);
            let extent = self.windows[top].paint_extent();
            self.damage_exposed(top, extent);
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
                self.windows[i].anim.set_focused(false, self.reduce_motion);
                self.windows[i].invalidate_frame();
                // The title sheen and glass focus blend are visible pixels, not
                // just surface bits: the frame is damaged once `update` has
                // stepped the spring to its current geometry.
                self.note_focus_damage(old);
            }
            self.deliver_to(old, &AppEvent::FocusChanged(false), env, &mut Vec::new());
        }
        if let Some(new) = id {
            if let Some(i) = self.index_of(new) {
                self.windows[i].focused = true;
                self.windows[i].anim.set_focused(true, self.reduce_motion);
                self.windows[i].invalidate_all();
                self.note_focus_damage(new);
            }
            crate::log::info!("wm", "focus window {new}");
            self.deliver_to(new, &AppEvent::FocusChanged(true), env, &mut Vec::new());
        }
        #[cfg(feature = "fault-test-gui-attach")]
        if id.is_none() {
            crate::log::info!("wm", "test-only focus cleared: no window holds focus");
        }
    }

    /// Alt+Tab / Alt+Shift+Tab. The first press of a gesture goes to the
    /// previously used window (not the oldest one); further presses while Alt
    /// stays down walk the whole list, minimised windows included.
    pub fn cycle_focus(&mut self, reverse: bool, env: &mut Env) {
        if self.switch.is_none() {
            let order: Vec<WindowId> = self.windows.iter().rev().map(|w| w.id).collect();
            let index = if self.focus.is_some() && self.focus == order.first().copied() { 0 } else { order.len().saturating_sub(1) };
            self.switch = Some(SwitchSession { order, index });
        }
        for _ in 0..self.windows.len().max(1) {
            let Some(session) = self.switch.as_mut() else { return };
            let len = session.order.len();
            if len == 0 {
                return;
            }
            session.index = if reverse { (session.index + len - 1) % len } else { (session.index + 1) % len };
            let id = session.order[session.index];
            if self.index_of(id).is_some() {
                self.focus_window(id, env);
                return;
            }
        }
    }

    /// The windows an Alt+Tab overlay shows, most recently used first, and the
    /// index of the one that has focus. `None` outside a switch gesture. Windows
    /// that closed since the gesture began are dropped, so the list never
    /// refers to one that no longer exists.
    pub fn switch_candidates(&self) -> Option<(Vec<&Window>, usize)> {
        let session = self.switch.as_ref()?;
        let windows: Vec<&Window> = session.order.iter().filter_map(|id| self.windows.iter().find(|w| w.id == *id)).collect();
        if windows.is_empty() {
            return None;
        }
        let selected = windows.iter().position(|w| Some(w.id) == self.focus).unwrap_or(0);
        Some((windows, selected))
    }

    /// The dock changed shape (pins added or removed), so the per-window
    /// buttons moved: have the desktop log and repaint them.
    pub fn touch_tasks(&mut self) {
        self.tasks_changed = true;
    }

    /// Alt was released: the next Alt+Tab starts a fresh gesture.
    pub fn end_switch(&mut self) {
        self.switch = None;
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
                Request::OpenPackage { id, arg } => {
                    if let Ok(pid) = crate::process::spawn_installed(&id, arg.as_deref()) {
                        crate::log::info!("wm", "opened installed package {id} isolated pid={pid}");
                    }
                }
                Request::CloseWindow => self.close(from, env),
                Request::Shutdown => actions.push(SystemAction::Shutdown),
                Request::Reboot => actions.push(SystemAction::Reboot),
                Request::Notify { title, message } => crate::gui::notify(&title, &message),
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

        // A kernel-owned cross-window drag takes precedence over the source's
        // original client grab. The pointer is captured until release, even
        // when it travels outside every window.
        if crate::drag::is_dragging() {
            self.handle_drag_pointer(ev, env, actions);
            return true;
        }

        if let Some(grab) = self.grab {
            self.handle_grab(grab, ev, env, actions);
            return true;
        }

        let hit = self.topmost_at(p);
        match ev.kind {
            PointerKind::Move => {
                self.update_hover(hit, env, actions);
                self.cursor = self.cursor_for(p);
                hit.is_some()
            }
            PointerKind::ButtonDown(button) => {
                self.switch = None;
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
                        // A hand-sized window is no longer snapped: its old
                        // geometry would be meaningless.
                        self.windows[index].snap = None;
                        self.windows[index].restore = None;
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

    fn handle_drag_pointer(&mut self, ev: PointerEvent, env: &mut Env, actions: &mut Vec<SystemAction>) {
        let p = Point::new(ev.x, ev.y);
        let copy = crate::drag::copy_operation();
        if self.drag_source.is_none() {
            self.drag_source = crate::drag::source_handle()
                .and_then(|handle| self.windows.iter().find(|w| w.app.gui_handle() == Some(handle)).map(|w| w.id));
        }
        // A file dragged back over its own window is the legacy in-window
        // gesture. Deliver the pointer to the source application so its parent
        // column and local drop logic keep working; never turn this into a
        // desktop drop or a self-targeted external drag.
        if let Some(source) = self.drag_source
            && let Some((index, hit)) = self.topmost_at(p)
            && self.windows[index].id == source
        {
            let Hit::Client(local) = hit else {
                self.cancel_external_drag(env);
                return;
            };
            if let Some(old) = self.drag_target.take() {
                self.deliver_to(old, &AppEvent::Drag { phase: crate::apps::DragPhase::Leave, x: 0, y: 0, copy }, env, actions);
            }
            crate::drag::set_destination(None);
            let event = PointerEvent { kind: ev.kind, x: local.x, y: local.y, buttons: ev.buttons };
            self.deliver_to(source, &AppEvent::Pointer(event), env, actions);
            if let Some(i) = self.index_of(source) {
                self.cursor = self.windows[i].app.cursor_at(local);
            }
            if matches!(ev.kind, PointerKind::ButtonUp(Button::Left)) {
                crate::drag::clear();
                self.drag_source = None;
                self.grab = None;
            }
            return;
        }
        match ev.kind {
            PointerKind::Move => {
                let target = self.topmost_at(p).and_then(|(index, hit)| {
                    let Hit::Client(local) = hit else { return None };
                    let window = &self.windows[index];
                    let handle = window.app.gui_handle();
                    (handle.is_some() && handle != crate::drag::source_handle()).then_some((window.id, handle, local))
                });
                let target_id = target.map(|(id, _, _)| id);
                if self.drag_target != target_id {
                    if let Some(old) = self.drag_target {
                        self.deliver_to(old, &AppEvent::Drag { phase: crate::apps::DragPhase::Leave, x: 0, y: 0, copy }, env, actions);
                    }
                    if let Some((id, _, _)) = target {
                        let local = target.map(|(_, _, local)| local).unwrap_or_else(|| Point::new(0, 0));
                        self.deliver_to(
                            id,
                            &AppEvent::Drag { phase: crate::apps::DragPhase::Enter, x: local.x, y: local.y, copy },
                            env,
                            actions,
                        );
                        crate::log::info!("wm", "drag entered window {id}");
                        crate::log::info!(
                            "dnd",
                            "#{} target window={id} local=({}, {}) pointer=({}, {}) stack={}",
                            crate::drag::sequence(),
                            local.x,
                            local.y,
                            p.x,
                            p.y,
                            self.stack_summary()
                        );
                    }
                    self.drag_target = target_id;
                }
                crate::drag::set_destination(target.and_then(|(_, handle, _)| handle));
                if let Some((id, _, local)) = target {
                    self.deliver_to(
                        id,
                        &AppEvent::Drag { phase: crate::apps::DragPhase::Over, x: local.x, y: local.y, copy },
                        env,
                        actions,
                    );
                    self.cursor = if copy { CursorKind::Copy } else { CursorKind::Drag };
                } else {
                    self.cursor = CursorKind::No;
                }
            }
            PointerKind::ButtonUp(Button::Left) => {
                // A fast drag can cross the threshold and release over another
                // window without a second move event: the source starts the
                // kernel drag on the same move that reaches the destination.
                // Resolve that destination from the release point so the drop
                // is not mistaken for a desktop drop.
                if self.drag_target.is_none()
                    && let Some((index, Hit::Client(local))) = self.topmost_at(p)
                {
                    let id = self.windows[index].id;
                    let handle = self.windows[index].app.gui_handle();
                    if handle.is_some() && handle != crate::drag::source_handle() {
                        self.deliver_to(
                            id,
                            &AppEvent::Drag { phase: crate::apps::DragPhase::Enter, x: local.x, y: local.y, copy },
                            env,
                            actions,
                        );
                        crate::drag::set_destination(handle);
                        self.drag_target = Some(id);
                        crate::log::info!("wm", "drag destination resolved at release: window {id}");
                    }
                }
                crate::log::info!(
                    "dnd",
                    "#{} release at ({}, {}) target={:?} source={:?} stack={}",
                    crate::drag::sequence(),
                    p.x,
                    p.y,
                    self.drag_target,
                    self.drag_source,
                    self.stack_summary()
                );
                if let Some(target) = self.drag_target.take() {
                    let Some(index) = self.index_of(target) else {
                        self.cancel_external_drag(env);
                        return;
                    };
                    let local = self.windows[index].client_screen_rect();
                    let point = Point::new(p.x - local.x, p.y - local.y);
                    let handle = self.windows[index].app.gui_handle();
                    let source = self.drag_source.take();
                    if let Some(handle) = handle {
                        crate::drag::finish_drop(handle);
                    }
                    self.deliver_to(
                        target,
                        &AppEvent::Drag { phase: crate::apps::DragPhase::Drop, x: point.x, y: point.y, copy },
                        env,
                        actions,
                    );
                    if let Some(source) = source {
                        if handle.is_some() {
                            // The destination is another process: its handler may not have run yet.
                            // Ending the source now let it re-list before the move had happened.
                            self.pending_end = Some((source, env.now_ms, copy));
                        } else {
                            self.deliver_to(source, &AppEvent::Drag { phase: crate::apps::DragPhase::End, x: 0, y: 0, copy }, env, actions);
                        }
                    }
                    self.grab = None;
                    // The destination is a separate Ring 3 process; keep the
                    // busy cursor until the next pointer movement has a new
                    // hit-test result.
                    self.cursor = CursorKind::Busy;
                    crate::log::info!("wm", "drag dropped on window {target}");
                    crate::log::info!(
                        "dnd",
                        "#{} DROP delivered to window {target} at ({}, {})",
                        crate::drag::sequence(),
                        point.x,
                        point.y
                    );
                } else {
                    // The desktop (or the taskbar's cancel path) completes this
                    // after this call. Keep the grab until it does so no stale
                    // button release is delivered to a window underneath.
                    self.desktop_drop = Some(p);
                    self.cursor = CursorKind::No;
                }
            }
            _ => {}
        }
    }

    /// Stacking order, bottom to top, with each frame: the first thing to read when a drop went to
    /// the wrong window. Bounded by the window count.
    fn stack_summary(&self) -> alloc::string::String {
        use alloc::string::String;
        use core::fmt::Write;
        let mut out = String::from("[");
        for (i, w) in self.windows.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            let f = w.frame;
            let _ = write!(out, "{}@{},{} {}x{}{}", w.id, f.x, f.y, f.w, f.h, if w.is_minimized() { " min" } else { "" });
        }
        out.push(']');
        out
    }

    /// Longest the source waits for a destination to report that it finished a drop.
    const DROP_ACK_TIMEOUT_MS: u64 = 1500;

    /// Delivers the held DRAG_END once the destination reports completion, a new drag starts, or the
    /// destination stays silent past the bound (a hung destination must not strand the source).
    fn flush_pending_end(&mut self, env: &mut Env, actions: &mut Vec<SystemAction>) {
        let Some((source, since, copy)) = self.pending_end else { return };
        let acked = crate::drag::take_drop_done();
        let waited = env.now_ms.saturating_sub(since);
        let new_drag = crate::drag::is_dragging();
        if !(acked || new_drag || waited > Self::DROP_ACK_TIMEOUT_MS) {
            return;
        }
        self.pending_end = None;
        crate::log::info!(
            "dnd",
            "#{} DRAG_END to source window {source}: {}",
            crate::drag::sequence(),
            if acked {
                "destination finished the drop"
            } else if new_drag {
                "another drag started"
            } else {
                "destination did not report within the bound"
            }
        );
        self.deliver_to(source, &AppEvent::Drag { phase: crate::apps::DragPhase::End, x: 0, y: 0, copy }, env, actions);
    }

    /// Per-frame drag bookkeeping.
    pub fn poll_drag(&mut self, env: &mut Env, actions: &mut Vec<SystemAction>) {
        self.flush_pending_end(env, actions);
    }

    /// Cancels the kernel drag, notifies both ends and releases pointer capture.
    pub fn cancel_external_drag(&mut self, env: &mut Env) {
        let copy = crate::drag::copy_operation();
        if let Some(target) = self.drag_target.take() {
            self.deliver_to(target, &AppEvent::Drag { phase: crate::apps::DragPhase::Leave, x: 0, y: 0, copy }, env, &mut Vec::new());
        }
        if let Some(source) = self.drag_source.take() {
            self.deliver_to(source, &AppEvent::Drag { phase: crate::apps::DragPhase::Cancel, x: 0, y: 0, copy }, env, &mut Vec::new());
        }
        crate::drag::clear();
        self.grab = None;
        self.desktop_drop = None;
        self.cursor = CursorKind::Arrow;
    }

    pub fn take_desktop_drop(&mut self) -> Option<Point> {
        self.desktop_drop.take()
    }

    /// Called after the shell has consumed a desktop drop.
    pub fn complete_desktop_drop(&mut self, env: &mut Env) {
        let copy = crate::drag::copy_operation();
        if let Some(source) = self.drag_source.take() {
            self.deliver_to(source, &AppEvent::Drag { phase: crate::apps::DragPhase::End, x: 0, y: 0, copy }, env, &mut Vec::new());
        }
        crate::drag::clear();
        self.grab = None;
        self.desktop_drop = None;
        self.cursor = CursorKind::Arrow;
    }

    pub fn drag_highlight(&self) -> Option<Rect> {
        let id = self.drag_target?;
        let index = self.index_of(id)?;
        Some(self.windows[index].client_screen_rect())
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
            let pull = (w.is_maximized() || w.snap.is_some()).then_some(p);
            self.grab =
                Some(Grab::Move { window: id, offset: Point::new(p.x - w.frame.x, p.y - w.frame.y), start: w.frame.origin(), pull });
            self.last_move = None;
        }
    }

    /// Where releasing a dragged window at `p` would put it, if anywhere:
    /// the top edge maximises, the left and right edges snap to a half.
    fn snap_target_at(&self, p: Point) -> Option<(SnapTarget, Rect)> {
        // The pointer has to reach the physical screen edge: with a panel across
        // the top, the work area starts below it, and a window dragged to the
        // top of the work area has not been dragged to an edge.
        if p.y <= self.screen.y + 1 {
            Some((SnapTarget::Maximize, self.maximized_frame()))
        } else if p.x <= self.screen.x + 1 {
            Some((SnapTarget::Left, self.snap_frame(SnapSide::Left)))
        } else if p.x >= self.screen.right() - 2 {
            Some((SnapTarget::Right, self.snap_frame(SnapSide::Right)))
        } else {
            None
        }
    }

    fn set_snap_preview(&mut self, preview: Option<(SnapTarget, Rect)>) {
        if self.snap_preview == preview {
            return;
        }
        if let Some((_, rect)) = self.snap_preview {
            self.damage(rect);
        }
        if let Some((_, rect)) = preview {
            self.damage(rect);
        }
        // Worth a line: while a preview is up the composite pays for a
        // half-screen refraction on every frame it covers, so a preview left
        // behind by a drag is both a visible artefact and a frame cost.
        crate::log::info!("wm", "snap preview {preview:?}");
        self.snap_preview = preview;
    }

    fn update_hover(&mut self, hit: Option<(usize, Hit)>, env: &mut Env, actions: &mut Vec<SystemAction>) {
        // Title-bar button hover highlight.
        let hovered_button = match hit {
            Some((index, Hit::Button(b))) => Some((self.windows[index].id, b)),
            _ => None,
        };
        let mut button_changed = false;
        for w in &mut self.windows {
            let want = hovered_button.and_then(|(id, b)| (id == w.id).then_some(b));
            if w.hover_button != want {
                w.hover_button = want;
                w.invalidate_frame();
                button_changed = true;
                crate::log::info!("wm", "hover window {} button {want:?}", w.id);
            }
        }
        if button_changed {
            self.hover_guard = 2;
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
            let event = PointerEvent { kind: PointerKind::Move, x: local.x, y: local.y, buttons: stoat_input::Buttons::none() };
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
            Grab::Move { window, mut offset, start, mut pull } => {
                self.cursor = CursorKind::Move;
                if matches!(ev.kind, PointerKind::Move) {
                    if let Some(origin) = pull {
                        // A maximised or snapped window stays put until the
                        // pointer has really dragged; then it returns to its
                        // old size under the pointer and the drag continues.
                        if (p.x - origin.x).abs().max((p.y - origin.y).abs()) >= UNSNAP_DRAG {
                            pull = None;
                            if let Some(i) = self.index_of(window) {
                                let old = self.windows[i].frame;
                                let size = self.windows[i].restore.map(|r| r.size()).unwrap_or_else(|| old.size());
                                let size = Size::new(size.w.min(self.work_area.w), size.h.min(self.work_area.h));
                                let held = ((p.x - old.x) * size.w / old.w.max(1)).clamp(0, size.w - 1);
                                let frame = Rect::new(p.x - held, old.y, size.w, size.h);
                                if self.place_with(window, frame, WindowState::Normal, None, false, env) {
                                    if let Some(i) = self.index_of(window) {
                                        self.windows[i].restore = None;
                                    }
                                    crate::log::info!("wm", "pulled window {window} out of its snapped or maximised state");
                                    self.log_frame(window);
                                    offset = Point::new(held, p.y - old.y);
                                }
                            }
                            self.grab = Some(Grab::Move { window, offset, start, pull });
                        }
                    }
                    if pull.is_none() {
                        self.carry(window, offset, true);
                        self.move_window(window, Point::new(p.x - offset.x, p.y - offset.y), env.now_ms);
                        let target = self.snap_target_at(p);
                        self.set_snap_preview(target);
                    }
                }
                if released {
                    self.grab = None;
                    self.carry(window, offset, false);
                    self.last_move = None;
                    let landing = self.snap_preview;
                    self.set_snap_preview(None);
                    if let Some((target, _)) = landing {
                        match target {
                            SnapTarget::Left => {
                                self.snap_window(window, SnapSide::Left, env);
                            }
                            SnapTarget::Right => {
                                self.snap_window(window, SnapSide::Right, env);
                            }
                            SnapTarget::Maximize => {
                                if self.index_of(window).is_some_and(|i| !self.windows[i].is_maximized()) {
                                    self.toggle_maximize(window, env);
                                }
                            }
                        }
                    }
                    if let Some(i) = self.index_of(window) {
                        let f = self.windows[i].frame;
                        if f.origin() != start {
                            crate::log::info!("wm", "moved window {window} to ({}, {})", f.x, f.y);
                            crate::log::info!("wm", "window {window} now at ({}, {}) {}x{}", f.x, f.y, f.w, f.h);
                        }
                    }
                }
            }
            Grab::Resize { window, edges, start_pointer, start_frame } => {
                self.cursor = edge_cursor(edges);
                if matches!(ev.kind, PointerKind::Move) {
                    self.resize_window(window, edges, start_pointer, start_frame, p, env);
                }
                if released {
                    self.grab = None;
                    if let Some(i) = self.index_of(window) {
                        let f = self.windows[i].frame;
                        // The last movement can allocate a fresh backing
                        // surface whose interior has never been presented. The
                        // final edge-only damage from the last pointer move is
                        // not enough: repaint the whole old and new frames, or
                        // the window keeps the previous surface until some
                        // unrelated input happens to touch it.
                        let current = self.windows[i].paint_extent();
                        self.damage(start_frame.outset(64).union(&current));
                        crate::log::info!("wm", "resized window {window} to {}x{}", f.w, f.h);
                        crate::log::info!("wm", "window {window} now at ({}, {}) {}x{}", f.x, f.y, f.w, f.h);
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

    /// Picks a window up (the glass lifts and catches light where it is held)
    /// or puts it down.
    fn carry(&mut self, id: WindowId, offset: Point, carried: bool) {
        let Some(i) = self.index_of(id) else { return };
        let reduced = self.reduce_motion;
        let w = &mut self.windows[i];
        let already = (w.anim.lift.target == ONE) == carried;
        if already {
            return;
        }
        w.anim.set_carried(carried, reduced);
        w.grab_local = carried.then_some(offset);
        let extent = w.paint_extent();
        self.damage(extent);
    }

    fn move_window(&mut self, id: WindowId, desired: Point, now_ms: u64) {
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
        let before = w.frame.origin();
        w.set_frame(Rect::new(x, y, w.frame.w, w.frame.h));
        // How long the pointer waited to move what it is holding.
        crate::latency::note_drag_geometry();
        // Speed of the carry, smoothed: it only tilts the light.
        if let Some((at, _)) = self.last_move {
            let dt = now_ms.saturating_sub(at).clamp(4, 200) as i32;
            let v = ((x - before.x) * 1000 / dt, (y - before.y) * 1000 / dt);
            let (ox, oy) = w.anim.velocity;
            w.anim.velocity = ((ox * 3 + v.0) / 4, (oy * 3 + v.1) / 4);
        }
        self.last_move = Some((now_ms, Point::new(x, y)));
        let new = w.paint_extent();
        self.damage(old);
        self.damage(new);
        // The dragged window refracts a different part of the scene each frame.
        // Windows below it do not sample it, so their bodies stay valid; only
        // windows above it that overlap the old or new footprint are stale.
        self.windows[i].invalidate_glass();
        self.invalidate_glass_above(i, old.union(&new));
    }

    fn resize_window(&mut self, id: WindowId, edges: Edges, start_pointer: Point, start: Rect, p: Point, env: &mut Env) {
        let Some(i) = self.index_of(id) else { return };
        let work = self.work_area;
        let min = self.windows[i].min_frame;
        let (dx, dy) = (p.x - start_pointer.x, p.y - start_pointer.y);
        let mut left = start.x;
        let mut right = start.right();
        let mut top = start.y;
        let mut bottom = start.bottom();
        if edges.left {
            left = (start.x + dx).min(start.right() - min.w).max(work.x - start.w / 2);
            left = left.max(right - MAX_FRAME_W);
        }
        if edges.right {
            right = (start.right() + dx).max(start.x + min.w).min(left + MAX_FRAME_W).min(work.right());
        }
        if edges.bottom {
            bottom = (start.bottom() + dy).max(start.y + min.h).min(work.bottom()).min(start.y + MAX_FRAME_H);
        }
        if edges.top {
            top = (start.y + dy).min(start.bottom() - min.h).max(work.y).max(bottom - MAX_FRAME_H);
        }
        let new = Rect::from_ltrb(left, top, right, bottom);
        if new == self.windows[i].frame {
            return;
        }
        let old_extent = self.windows[i].paint_extent();
        let resized = self.windows[i].set_frame(new);
        // An edge drag can move a frame without changing its size, in which
        // case `set_frame` did not enter its resize path. Move the retained
        // body with the frame; do not discard every other window's body.
        self.windows[i].invalidate_glass();
        let new_extent = self.windows[i].paint_extent();
        let client = self.windows[i].client_rect().size();
        self.damage(old_extent);
        self.damage(new_extent);
        self.invalidate_glass_above(i, old_extent.union(&new_extent));
        if resized {
            self.deliver_to(id, &AppEvent::Resized(client), env, &mut Vec::new());
        }
    }

    /* -------------------------------------------------------------- update */

    /// Runs application timers and repaints dirty windows, recording damage.
    /// Earliest animation deadline among visible windows, in shell uptime
    /// milliseconds. `None` when nothing needs a frame.
    pub fn frame_deadline_ms(&self) -> Option<u64> {
        self.windows.iter().filter(|window| !window.is_minimized()).filter_map(|window| window.app.frame_deadline_ms()).min()
    }

    pub fn update(&mut self, env: &mut Env, actions: &mut Vec<SystemAction>) {
        let now = env.now_ms;
        self.clock_ms = now;
        self.reduce_motion = env.settings.reduce_motion;
        self.hover_guard = self.hover_guard.saturating_sub(1);
        // Motion: every window's springs advance by the real time since the
        // last frame (see `motion`), so a slow frame covers more of the curve
        // instead of stretching it. A window that moved, or just stopped moving,
        // has the area it covered before and after repainted.
        let mut animating: Vec<(usize, Rect)> = Vec::new();
        for (index, w) in self.windows.iter_mut().enumerate() {
            let before = w.paint_extent();
            let was_moving = w.anim_frames > 0;
            let moving = w.anim.step(now);
            w.note_motion_extent(before);
            if moving || was_moving {
                animating.push((index, before.union(&w.paint_extent())));
                if moving {
                    w.anim_frames += 1;
                } else {
                    crate::log::info!("wm", "window {} motion settled after {} frame(s)", w.id, w.anim_frames);
                    w.anim_frames = 0;
                }
            }
        }
        // Closing windows recede, then are released. Ghosts are above every
        // window, so their damage need not be split against the stack.
        let mut ghost_animating: Vec<Rect> = Vec::new();
        for ghost in &mut self.ghosts {
            let before = ghost.extent();
            ghost.anim.step(now);
            ghost.note_motion_extent(before);
            ghost_animating.push(ghost.damage_extent());
        }
        let before = self.ghosts.len();
        self.ghosts.retain(|g| !g.anim.closed());
        if self.ghosts.len() != before {
            crate::log::info!("wm", "{} closing window(s) released", before - self.ghosts.len());
        }
        for (index, extent) in animating {
            self.damage_exposed(index, extent);
        }
        for extent in ghost_animating {
            self.damage(extent);
        }
        // Focus state changed during input handling; damage it now, against
        // the same geometry every other spring in this frame has reached.
        for slot in core::mem::take(&mut self.focus_damage) {
            let Some(id) = slot else { continue };
            let Some(index) = self.index_of(id) else { continue };
            let extent = self.windows[index].paint_extent();
            self.damage_exposed(index, extent);
        }
        let mut due = core::mem::take(&mut self.due_scratch);
        due.clear();
        for w in self.windows.iter_mut() {
            if w.is_minimized() && !w.app.background_ticks() {
                continue;
            }
            let Some(interval) = w.app.tick_interval_ms() else { continue };
            if w.next_tick_ms.is_none_or(|t| now >= t) {
                w.next_tick_ms = Some(now + interval);
                due.push(w.id);
            }
        }
        for &id in &due {
            self.deliver_to(id, &AppEvent::Tick, env, actions);
        }
        due.clear();
        self.due_scratch = due;

        let mut rects = Vec::new();
        let mut settle_transition = false;
        for index in 0..self.windows.len() {
            if self.windows[index].is_minimized() {
                continue;
            }
            let (client, frame) = self.windows[index].render(env.theme, env.settings, env.now_ms);
            rects.extend(client);
            rects.extend(frame);
            let mut changed = Rect::new(0, 0, 0, 0);
            if let Some(rect) = client {
                changed = changed.union(&rect);
            }
            if let Some(rect) = frame {
                changed = changed.union(&rect);
            }
            if !changed.is_empty() {
                // This window's pixels changed. It keeps its own glass body
                // because its content is composited over that, not under it;
                // only the windows above that sample the change are stale.
                self.invalidate_glass_above(index, changed);
            }
            let settling = self.windows[index].is_settling();
            // The frame a spring reaches rest on is not settling any more, but
            // its last snap from near-rest to rest still changes this window's
            // glass by a least-significant bit. Windows above sampled the
            // near-rest frame, so they must be invalidated on this frame too.
            if settling || self.windows[index].settling_last {
                settle_transition = true;
                // A moving, scaling, focusing or lifting window changes the
                // pixels above it while its springs are alive. Its own body is
                // keyed by frame and focus, so it does not need a blanket
                // invalidation here: a lift changes light and shadow only, and
                // a focus change fails the body key on its own.
                let extent = self.windows[index].paint_extent();
                // The focus and lift springs change the title sheen, glass
                // blend and light, but `render` only marks the surface dirty
                // when the client or chrome bitmap changed. Without presenting
                // the window again, the visible pixels keep whatever focus
                // value was current on the last frame that happened to be
                // damaged; a settled window then differs from a clean repaint
                // until some unrelated input touches it. Repaint its exposed
                // extent until every spring is at rest; a window above already
                // presents its own rectangle.
                self.damage_exposed(index, extent);
                self.invalidate_glass_above(index, extent);
            }
            self.windows[index].settling_last = settling;
        }
        self.settle_guard = if settle_transition { 2 } else { self.settle_guard.saturating_sub(1) };
        for r in rects {
            self.damage(r);
        }
    }

    /// Records where each window's dock button is, so a minimising window can
    /// travel to it and a restored one come back from it.
    pub fn set_dock_targets(&mut self, targets: &[(WindowId, Rect)]) {
        self.dock_targets.clear();
        self.dock_targets.extend_from_slice(targets);
    }

    /// Reduced motion changed (Settings). Turning it on settles every live
    /// window and closing ghost immediately, including transitions already in
    /// flight, so the next frame is at rest.
    pub fn set_reduce_motion(&mut self, on: bool) {
        self.reduce_motion = on;
        if on {
            for window in &mut self.windows {
                window.anim.settle();
            }
            for ghost in &mut self.ghosts {
                ghost.anim.settle();
            }
        }
    }

    /// Composites all windows into `canvas`, limited to `clip`.
    pub fn paint(&mut self, canvas: &mut Canvas, clip: Rect, theme: &Theme) {
        self.paint_with(canvas, clip, theme, false);
    }

    /// Composites the same scene without retained glass bodies. This is the
    /// reference half of the same-frame cache check: it does not allocate,
    /// reuse or mutate any body, and every window renders its material
    /// directly over the supplied canvas.
    pub fn paint_reference(&mut self, canvas: &mut Canvas, clip: Rect, theme: &Theme) {
        self.paint_with(canvas, clip, theme, true);
    }

    fn paint_with(&mut self, canvas: &mut Canvas, clip: Rect, theme: &Theme, reference: bool) {
        let per_us = crate::time::tsc_per_us().max(1);
        // A live move or resize only invalidates the grabbed window's body on
        // its next move. Other windows keep their retained bodies; a lower
        // window in particular cannot sample a window above it.
        let live_window = match self.grab {
            Some(Grab::Move { window, .. }) | Some(Grab::Resize { window, .. }) => Some(window),
            _ => None,
        };
        crate::latency::note_paint_rect();
        let stages_before = crate::latency::window_stage_us();
        let mut occlusion_us = 0u64;
        let mut painted_us = 0u64;
        let mut glass_cache_used: usize = if reference { 0 } else { self.windows.iter().map(Window::glass_cache_bytes).sum() };
        let loop_started = crate::time::tsc_now();
        for index in 0..self.windows.len() {
            if self.windows[index].is_minimized() {
                continue;
            }
            // What the windows above leave of this one (geometry only: see
            // `occlusion`), so the glass and the pixels nobody can see are not drawn.
            let building = crate::time::tsc_now();
            let mut above = [(Rect::new(0, 0, 0, 0), false); occlusion::MAX_CANDIDATES];
            let mut n = 0;
            for upper in &self.windows[index + 1..] {
                if let Some(hole) = upper.occluder()
                    && n < above.len()
                {
                    above[n] = hole;
                    n += 1;
                }
            }
            let occlusion = occlusion::Occlusion::from_candidates(&above[..n]);
            occlusion_us += crate::time::tsc_now().saturating_sub(building) / per_us;
            let clock = self.clock_ms;
            let live = live_window == Some(self.windows[index].id);
            let w = &mut self.windows[index];
            let call_started = crate::time::tsc_now();
            if reference {
                w.paint_reference(canvas, clip, theme, clock, &occlusion);
            } else {
                let cache_before = w.glass_cache_bytes();
                w.ensure_glass_cache(MAX_TOTAL_GLASS_CACHE_BYTES.saturating_sub(glass_cache_used));
                glass_cache_used += w.glass_cache_bytes().saturating_sub(cache_before);
                w.paint(canvas, clip, theme, clock, &occlusion, live);
            }
            painted_us += crate::time::tsc_now().saturating_sub(call_started) / per_us;
        }
        let loop_us = crate::time::tsc_now().saturating_sub(loop_started) / per_us;
        let stages_us = crate::latency::window_stage_us().saturating_sub(stages_before);
        crate::latency::note_paint(crate::latency::PAINT_WM_OCCLUSION, occlusion_us);
        // Everything the window loop cost is either a window stage, the
        // occlusion build, the setup inside `Window::paint`, or the loop
        // itself: nothing is left over as "other".
        crate::latency::note_paint(crate::latency::PAINT_WM_SCAN, loop_us.saturating_sub(occlusion_us + painted_us));
        crate::latency::note_paint(crate::latency::PAINT_WM_SETUP, painted_us.saturating_sub(stages_us));
        let extra_started = crate::time::tsc_now();
        // A window travelling to or from the dock stays in front of the others
        // for the whole trip, whichever window took focus when it left.
        for w in &mut self.windows {
            if w.is_minimized() && w.is_drawn() {
                let call_started = crate::time::tsc_now();
                let extent = w.paint_extent();
                if reference {
                    w.paint_reference(canvas, clip, theme, self.clock_ms, &occlusion::Occlusion::NONE);
                } else {
                    w.paint(canvas, clip, theme, self.clock_ms, &occlusion::Occlusion::NONE, false);
                }
                crate::latency::note_paint(crate::latency::PAINT_WM_DOCK, crate::time::tsc_now().saturating_sub(call_started) / per_us);
                crate::latency::note_wm_extra(crate::latency::WM_EXTRA_DOCK, extent.intersection(&clip).area() as u64);
            }
        }
        for ghost in &mut self.ghosts {
            let call_started = crate::time::tsc_now();
            let extent = ghost.extent();
            ghost.paint(canvas, clip);
            crate::latency::note_paint(crate::latency::PAINT_WM_GHOSTS, crate::time::tsc_now().saturating_sub(call_started) / per_us);
            crate::latency::note_wm_extra(crate::latency::WM_EXTRA_GHOST, extent.intersection(&clip).area() as u64);
        }
        if let Some((_, rect)) = self.snap_preview
            && rect.intersects(&clip)
        {
            let call_started = crate::time::tsc_now();
            let area = Rect::new(rect.x + 6, rect.y + 6, rect.w - 12, rect.h - 12);
            crate::ui::glass::frost_faded(canvas, area, 14, crate::ui::glass::Material::Clear, 200);
            canvas.stroke_rounded_rect(area, metrics::RADIUS_OVERLAY, 2, theme.accent.with_alpha(150));
            crate::ui::glass::light(canvas, area, 14, crate::ui::glass::Material::Clear, crate::ui::glass::Touch::default());
            crate::latency::note_paint(crate::latency::PAINT_WM_SNAP, crate::time::tsc_now().saturating_sub(call_started) / per_us);
            crate::latency::note_wm_extra(crate::latency::WM_EXTRA_SNAP, rect.intersection(&clip).area() as u64);
        }
        crate::latency::note_paint(crate::latency::PAINT_WM_EXTRA, crate::time::tsc_now().saturating_sub(extra_started) / per_us);
    }
}

/// Cursor for a resize zone: corners get the diagonal that matches them.
fn edge_cursor(edges: Edges) -> CursorKind {
    let horizontal = edges.left || edges.right;
    let vertical = edges.top || edges.bottom;
    match (horizontal, vertical) {
        (true, true) if edges.left == edges.top => CursorKind::ResizeNwSe,
        (true, true) => CursorKind::ResizeNeSw,
        (true, false) => CursorKind::ResizeH,
        (false, true) => CursorKind::ResizeV,
        (false, false) => CursorKind::Arrow,
    }
}

fn grab_window(grab: Grab) -> WindowId {
    match grab {
        Grab::Client { window } | Grab::Move { window, .. } | Grab::Resize { window, .. } | Grab::Button { window, .. } => window,
    }
}
