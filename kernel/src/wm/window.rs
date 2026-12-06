//! A top-level window: its application, geometry, backing surface and chrome.

use alloc::boxed::Box;
use alloc::string::String;

use stoat_gfx::canvas::{Canvas, Paint, Surface};
use stoat_gfx::color::Color;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{MAX_PIECES, Point, Rect, Size, subtract_all};
use stoat_gfx::liquid::Hotspot;
use stoat_gfx::shadow::BoxShadow;
use stoat_gfx::spring::{ONE, to_alpha};

use super::motion::WindowAnim;
use super::occlusion::{self, Occlusion};
use crate::apps::{App, AppCtx, AppEvent, AppKind, PaintCtx, Request};
use crate::desktop::settings::Settings;
use crate::ui::glass::{self, Blend, Material, Touch};
use crate::ui::icons::{self, Glyph};
use crate::ui::theme::{Fonts, Theme, chrome, metrics, palette};

pub type WindowId = u32;

/// Padding around a cached glass body: the part of the scene the lens may read
/// at the window's edge, so a cached body refracts exactly what the direct
/// path would. Two extra pixels cover the bilinear neighbour of a sample at
/// the nominal reach; without them the body clamps one texel earlier than the
/// direct path and a rim pixel can differ by one level.
const CACHE_MARGIN: i32 = crate::ui::glass::MARGIN + 2;
/// Ceiling for one cached body. A maximised 1280x800 window needs 4.2 MiB with
/// the margin; anything larger is rendered directly rather than cached.
pub const MAX_GLASS_CACHE_BYTES: usize = 6 * 1024 * 1024;
/// A bound across all windows. The per-window cap alone does not bound a
/// scene with many windows; this keeps retained bodies from growing without
/// limit. Windows that do not fit draw directly instead.
pub const MAX_TOTAL_GLASS_CACHE_BYTES: usize = 32 * 1024 * 1024;

/// Compile-time switch for the controlled A/B: with it off no window keeps a
/// glass body, so the compositor renders every surface as it did before the
/// cache existed. Only a measurement aid — both settings must agree pixel for
/// pixel, and `liquid::tests::offscreen_body_is_pixel_identical` proves it.
const GLASS_BODY_CACHE: bool = !cfg!(feature = "glass-cache-check-off");

/// The screen rectangle a body for `frame` covers: the frame plus the margin
/// the lens samples. Exactly the rectangle the desktop already repaints around
/// damaged windows, so a body can always be rebuilt from a fresh scene.
pub(super) fn glass_region(frame: Rect) -> Rect {
    frame.outset(CACHE_MARGIN)
}

/// Whether a change to `changed` can be seen by the glass of `frame`. The
/// window's lens samples [`CACHE_MARGIN`] pixels around its frame, so a change
/// just outside the frame still invalidates the body.
pub(super) fn glass_depends_on(frame: Rect, changed: Rect) -> bool {
    glass_region(frame).intersects(&changed)
}

/// A window's glass body, kept between frames.
///
/// The body is a function of the backdrop under the window, its geometry and
/// its focus — never of the application's own pixels, which are composited
/// over it afterwards. A client repaint (typing, scrolling, a tick) therefore
/// needs none of the blur, lens or body work: the kept pixels are copied out
/// and the content blended on top. Rendered into a surface the size of the
/// frame plus [`CACHE_MARGIN`], from a copy of the backdrop taken out of the
/// canvas, so `liquid` samples exactly the pixels it would sample on screen.
/// Whether to stop rebuilding the glass body of the window the pointer is
/// actually moving or resizing. A grabbed body is invalidated by its very next
/// move, but **other** windows keep valid bodies: a window above another does
/// not contribute to the lower window's backdrop. Only the grabbed window is
/// forced onto the direct path.
const SKIP_REBUILD_WHILE_GRABBED: bool = true;

struct GlassCache {
    surface: Surface,
    /// The screen rectangle the surface covers: the frame plus the margin the
    /// lens samples, grown to a [`CACHE_ALIGN`] boundary.
    region: Rect,
    /// The screen rectangle the body was built for.
    frame: Rect,
    /// Focus blend (0 = inactive) the material was built with.
    focus: u8,
    /// Elevation whose shadow is baked into the backdrop copy.
    elevation: u32,
    /// The backdrop epoch the body was built against.
    epoch: u64,
    ready: bool,
}

impl GlassCache {
    /// Bytes a body for `frame` would occupy, or `None` when it is too large.
    fn bytes_for(frame: Rect) -> Option<usize> {
        let region = glass_region(frame);
        if region.w <= 0 || region.h <= 0 {
            return None;
        }
        let pixels = (region.w as usize).checked_mul(region.h as usize)?;
        let bytes = pixels.checked_mul(4)?;
        (bytes <= MAX_GLASS_CACHE_BYTES).then_some(bytes)
    }

    /// A body surface for `frame`, or `None` when it would be too large.
    fn new(frame: Rect) -> Option<Self> {
        let bytes = Self::bytes_for(frame)?;
        let region = glass_region(frame);
        let surface = Surface::try_new(region.w, region.h).ok()?;
        debug_assert_eq!(surface.pixels().len() * 4, bytes);
        Some(Self { surface, region, frame, focus: 0, elevation: 0, epoch: u64::MAX, ready: false })
    }

    fn bytes(&self) -> usize {
        self.surface.pixels().len() * 4
    }

    fn matches(&self, frame: Rect, focus: u8, elevation: u32, epoch: u64) -> bool {
        self.ready && self.frame == frame && self.focus == focus && self.elevation == elevation && self.epoch == epoch
    }

    /// Copies the backdrop under `frame` out of `canvas` and renders the body
    /// into this cache. `canvas` must hold the untouched scene across the whole
    /// frame, which the caller guarantees by only rebuilding when the frame is
    /// part of the damage.
    /// `look` is the corner radius, material blend and focus the body is drawn
    /// with; all three are inputs to the material, so any change invalidates it.
    /// Marks the body stale while keeping its surface, moving the region to the
    /// window's new place when the surface is still the right size. Returns
    /// false when it is not and the cache has to be allocated again.
    ///
    /// A drag invalidates every window's body on every pointer move; freeing the
    /// surface there made each of those frames allocate and zero a fresh one.
    fn stale_for(&mut self, frame: Rect) -> bool {
        let region = glass_region(frame);
        if region.size() != self.region.size() {
            return false;
        }
        self.region = region;
        self.ready = false;
        true
    }

    fn rebuild(&mut self, canvas: &mut Canvas<'_>, clip: Rect, frame: Rect, look: (i32, Blend, u8), elevation: u32, epoch: u64) -> bool {
        let (radius, blend, focus) = look;
        let was_ready = self.ready;
        self.ready = false;
        let backdrop = self.region;
        if backdrop != glass_region(frame) {
            return false;
        }
        // Every pixel of the body must have been painted by *this* repaint. A
        // pixel that changed this frame but lies in another damage region is
        // still last frame's in the canvas, and baking it in would leave a body
        // that looks stale for as long as its epoch holds.
        if !clip.contains_rect(&backdrop) {
            return false;
        }
        // Only the part of the backdrop that exists on screen. The direct path
        // clamps its samples to the buffer, so the body must be told the same
        // limit or a window at the screen edge would refract zeros.
        let on_screen = backdrop.intersection(&canvas.buffer_bounds());
        if on_screen.is_empty() {
            return false;
        }
        // Where that part of the scene sits inside the body, which is not the
        // body's origin when the window touches the edge of the screen.
        let at = Point::new(on_screen.x - backdrop.x, on_screen.y - backdrop.y);
        if !canvas.copy_out_rect(on_screen, &mut self.surface, at) {
            return false;
        }
        let shape = Rect::new(frame.x - backdrop.x, frame.y - backdrop.y, frame.w, frame.h);
        let read = on_screen.translate(-backdrop.x, -backdrop.y);
        let mut body = self.surface.canvas();
        if !glass::render_body(&mut body, shape, radius, blend, read, (-backdrop.x, -backdrop.y)) {
            return false;
        }
        self.frame = frame;
        self.focus = focus;
        self.elevation = elevation;
        self.epoch = epoch;
        self.ready = true;
        crate::latency::note_glass_rebuild();
        if !was_ready {
            crate::log::info!(
                "glass-body",
                "built frame={},{},{},{} backdrop={},{},{},{} read={},{},{},{} clip={},{},{},{}",
                frame.x,
                frame.y,
                frame.w,
                frame.h,
                backdrop.x,
                backdrop.y,
                backdrop.w,
                backdrop.h,
                read.x,
                read.y,
                read.w,
                read.h,
                clip.x,
                clip.y,
                clip.w,
                clip.h
            );
        }
        true
    }
}

/// Height of the title bar.
pub const TITLE_HEIGHT: i32 = 36;
/// Corner radius of normal windows.
pub const RADIUS: i32 = crate::ui::theme::metrics::WINDOW_RADIUS;
/// Width of the invisible resize zone along the window edges.
pub const RESIZE_ZONE: i32 = 5;
/// Size of a title-bar button (its hit area; the drawn control is smaller).
pub const BUTTON_W: i32 = 30;
pub const BUTTON_H: i32 = 24;
pub const BUTTON_GAP: i32 = 4;
pub const BUTTON_MARGIN: i32 = 8;
/// Diameter of the drawn window controls.
const CONTROL_SIZE: i32 = 14;
/// Width of the glass border through which the lensed backdrop shows around a
/// window, and how opaque the window is right at its outline.
const EDGE_RING: i32 = 12;
const EDGE_ALPHA: u8 = 56;
/// Elevation (256 is the material's own height) of an inactive window, the
/// extra of a focused one, and the extra lift of one being carried.
const ELEVATION_INACTIVE: u32 = 176;
const ELEVATION_FOCUSED: u32 = 80;
const ELEVATION_CARRIED: u32 = 124;
/// Blur of a window's ambient and of its contact shadow, in pixels, and the
/// furthest the ambient one is ever shifted down.
const SHADOW_BLUR: i32 = 18;
const CONTACT_BLUR: i32 = 5;
const SHADOW_DROP_MAX: i32 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowState {
    Normal,
    Maximized,
    Minimized,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleButton {
    Minimize,
    Maximize,
    Close,
}

/// Which edges a resize grab moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    pub left: bool,
    pub right: bool,
    pub bottom: bool,
    pub top: bool,
}

impl Edges {
    pub fn any(self) -> bool {
        self.left || self.right || self.bottom || self.top
    }
}

/// Which half of the work area a snapped window fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapSide {
    Left,
    Right,
}

/// What lies under a point in screen coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// Client area; the point is relative to the client's top-left.
    Client(Point),
    Title,
    Button(TitleButton),
    Edge(Edges),
}

pub struct Window {
    /// Motion state: opening, closing, minimising, focus and lift.
    pub anim: WindowAnim,
    /// Where in the window the pointer holds it while it is being dragged
    /// (window-local), so the glass can catch light there.
    pub grab_local: Option<Point>,
    /// Frames the current animation has painted, for the timing log.
    pub anim_frames: u32,
    pub id: WindowId,
    pub kind: AppKind,
    pub title: String,
    pub app: Box<dyn App>,
    /// Outer rectangle in screen coordinates (excluding the shadow).
    pub frame: Rect,
    /// Size and position to return to when un-maximising.
    pub restore: Option<Rect>,
    pub state: WindowState,
    /// Set while the window fills the left or right half of the work area.
    pub snap: Option<SnapSide>,
    /// Whether the window was maximised before being minimised.
    pub minimized_from_maximized: bool,
    pub focused: bool,
    pub hover_button: Option<TitleButton>,
    pub pressed_button: Option<TitleButton>,
    pub min_frame: Size,
    surface: Surface,
    shadow: BoxShadow,
    contact: BoxShadow,
    /// The glass body of this window, kept while the backdrop under it, its
    /// geometry and its focus are unchanged.
    glass_cache: Option<GlassCache>,
    /// Set when no body surface could be had for this window: it is composited
    /// directly instead of retrying the allocation on every frame.
    glass_disabled: bool,
    /// Bumped by the window manager whenever the pixels *under* this window
    /// change (a lower window's content, the wallpaper, the icon layer). The
    /// window's own content is never part of its glass, so it does not bump it.
    backdrop_epoch: u64,
    pub(super) dirty_client: bool,
    full_client: bool,
    /// Client-local rectangle a trusted application asked to repaint. Only
    /// meaningful while `dirty_client` is set and `full_client` is false.
    pub(super) client_damage: Rect,
    pub(super) dirty_frame: bool,
    pub(super) next_tick_ms: Option<u64>,
    /// Set when the title changed; the manager clears it and refreshes the taskbar.
    pub(super) title_changed: bool,
    /// Whether the previous update still had a focus or lift spring running.
    /// The first frame at rest must present again too: the spring's last snap
    /// changes this window's glass, and windows above sampled the frame before
    /// it.
    pub(super) settling_last: bool,
    /// The area this window's motion painted on the current update frame: the
    /// union of its extent before and after the springs stepped. A window above
    /// uses the same rectangle as a hole when it splits a lower window's
    /// damage, so the two damage sets cannot overlap and merge into a bounding
    /// box that falsely covers half the screen.
    motion_extent: Rect,
}

impl Window {
    /// Bytes of heap this window's own pixel store uses.
    pub fn backing_bytes(&self) -> usize {
        self.surface.pixels().len() * 4 + self.shadow.profile_bytes() + self.contact.profile_bytes() + self.glass_cache_bytes()
    }

    /// Returns this window's backing surface to the zeroed reuse pool when the
    /// window goes away. The next same-size window can then skip clearing a
    /// fresh allocation on its launch path.
    pub fn release_surfaces(&mut self) {
        if let Ok(empty) = Surface::try_new(0, 0) {
            let surface = core::mem::replace(&mut self.surface, empty);
            crate::gui::recycle_surface(surface);
        }
    }

    pub fn new(id: WindowId, kind: AppKind, app: Box<dyn App>, frame: Rect) -> Result<Self, alloc::collections::TryReserveError> {
        let min = kind.min_size();
        let title = app.title();
        Ok(Self {
            id,
            kind,
            title,
            app,
            frame,
            restore: None,
            state: WindowState::Normal,
            snap: None,
            minimized_from_maximized: false,
            focused: false,
            hover_button: None,
            pressed_button: None,
            min_frame: Size::new(min.w + 2, min.h + TITLE_HEIGHT + 1),
            surface: crate::gui::alloc_surface(frame.w, frame.h)?,
            shadow: BoxShadow::try_new(frame.w, frame.h, SHADOW_BLUR)?,
            contact: BoxShadow::try_new(frame.w, frame.h, CONTACT_BLUR)?,
            glass_cache: None,
            glass_disabled: false,
            backdrop_epoch: 0,
            dirty_client: true,
            full_client: true,
            client_damage: Rect::new(0, 0, 0, 0),
            dirty_frame: true,
            next_tick_ms: None,
            title_changed: false,
            settling_last: false,
            motion_extent: shadowed(frame),
            anim: WindowAnim::at_rest(frame),
            grab_local: None,
            anim_frames: 0,
        })
    }

    /// Client area in window-local coordinates.
    pub fn client_rect(&self) -> Rect {
        Rect::new(1, TITLE_HEIGHT, self.frame.w - 2, self.frame.h - TITLE_HEIGHT - 1)
    }

    /// Client area in screen coordinates.
    pub fn client_screen_rect(&self) -> Rect {
        self.client_rect().translate(self.frame.x, self.frame.y)
    }

    /// Window-local rectangle of a title-bar button.
    pub fn button_rect(&self, button: TitleButton) -> Rect {
        button_rect(self.frame.w, button)
    }

    pub fn is_minimized(&self) -> bool {
        self.state == WindowState::Minimized
    }

    pub fn is_maximized(&self) -> bool {
        self.state == WindowState::Maximized
    }

    /// Everything this window can paint: its frame plus elevation shadow at
    /// rest, or only the rectangle its animation currently draws. Keeping the
    /// final frame in an animation's extent repainted pixels nobody had painted
    /// yet on open, and pixels the shrinking picture had already left on close.
    pub fn paint_extent(&self) -> Rect {
        if self.anim.is_identity() {
            if self.is_maximized() { self.frame } else { shadowed(self.frame) }
        } else {
            shadowed(self.anim.visual(self.frame))
        }
    }

    /// Where the window is drawn right now.
    pub fn visual_frame(&self) -> Rect {
        self.anim.visual(self.frame)
    }

    /// The window's extent including the area its current motion touched this
    /// frame. This is the rectangle higher-level damage must subtract when it
    /// splits a lower window, otherwise a spring that moved the window since
    /// the last frame leaves a strip the two damage sets both cover.
    pub fn damage_extent(&self) -> Rect {
        // A dirty frame repaints the whole frame rectangle (chrome and the
        // rounded silhouette), which can reach outside an opening/scaled
        // visual. Include it in the hole so a lower window's exposed pieces
        // cannot overlap the frame's damage and collapse to a bounding box.
        self.paint_extent().union(&self.motion_extent).union(&self.frame)
    }

    /// Records this update's before/after motion extent. Called by the window
    /// manager after every spring step.
    pub fn note_motion_extent(&mut self, before: Rect) {
        self.motion_extent = before.union(&self.paint_extent());
    }

    /// The part of this window that hides what is beneath it, if it is at rest
    /// and on screen: the whole frame of a maximised window, an opaque page, or
    /// the translucent client area (the `bool` is true when what is beneath is
    /// hidden entirely). A window that is animating covers nothing.
    pub fn occluder(&self) -> Option<(Rect, bool)> {
        if self.is_minimized() || !self.anim.is_identity() {
            return None;
        }
        let hole = if self.is_maximized() {
            (self.frame, true)
        } else if self.kind == AppKind::Browser {
            (occlusion::opaque_part(self.frame, TITLE_HEIGHT, EDGE_RING), true)
        } else {
            (occlusion::covering_part(self.frame, TITLE_HEIGHT), false)
        };
        (!hole.0.is_empty()).then_some(hole)
    }

    /// Whether the window has anything to show: not minimised, or still
    /// travelling to or from the dock.
    pub fn is_drawn(&self) -> bool {
        !self.is_minimized() || self.anim.morph.value > 0
    }

    /// Hit-tests a screen point against this window.
    pub fn hit_test(&self, p: Point) -> Option<Hit> {
        if !self.frame.contains(p) {
            return None;
        }
        let local = Point::new(p.x - self.frame.x, p.y - self.frame.y);
        for button in [TitleButton::Close, TitleButton::Maximize, TitleButton::Minimize] {
            if self.button_rect(button).contains(local) {
                return Some(Hit::Button(button));
            }
        }
        if !self.is_maximized() {
            let edges = Edges {
                left: local.x < RESIZE_ZONE,
                right: local.x >= self.frame.w - RESIZE_ZONE,
                bottom: local.y >= self.frame.h - RESIZE_ZONE,
                top: local.y < RESIZE_ZONE,
            };
            // Inside the title bar only the top strip and a 2-pixel side strip
            // resize; the rest of the bar is reserved for dragging.
            if edges.any()
                && (local.y >= TITLE_HEIGHT || edges.top || edges.left && local.x < 2 || edges.right && local.x >= self.frame.w - 2)
            {
                return Some(Hit::Edge(edges));
            }
        }
        if local.y < TITLE_HEIGHT {
            return Some(Hit::Title);
        }
        let client = self.client_rect();
        Some(Hit::Client(Point::new(local.x - client.x, local.y - client.y)))
    }

    /// Changes the frame rectangle (reallocating the surface if the size changed).
    /// Returns whether the size changed.
    pub fn set_frame(&mut self, frame: Rect) -> bool {
        let resized = frame.size() != self.frame.size();
        if resized {
            let Ok(surface) = crate::gui::alloc_surface(frame.w, frame.h) else {
                crate::log::warn!("wm", "resize window {} refused: surface allocation failed", self.id);
                return false;
            };
            let Ok(shadow) = BoxShadow::try_new(frame.w, frame.h, SHADOW_BLUR) else {
                crate::log::warn!("wm", "resize window {} refused: shadow allocation failed", self.id);
                return false;
            };
            let Ok(contact) = BoxShadow::try_new(frame.w, frame.h, CONTACT_BLUR) else {
                crate::log::warn!("wm", "resize window {} refused: shadow allocation failed", self.id);
                return false;
            };
            let old_surface = core::mem::replace(&mut self.surface, surface);
            crate::gui::recycle_surface(old_surface);
            self.shadow = shadow;
            self.contact = contact;
            // A body built for the old size refracts the wrong backdrop. The new
            // frame has to be visible to `stale_for` here: it compares the body's
            // region with the window's, and with the old frame a same-position
            // resize would wrongly look like a reusable move, leaving the body
            // stale and unavailable until some later geometry change freed it.
            self.frame = frame;
            // A resize allocates a new backing surface; no retained body can be
            // reused across that allocation, even when its margin happens to fit
            // the new frame. Drop it outright and let the next frame allocate a
            // body for the new geometry and backdrop.
            self.glass_cache = None;
            self.glass_disabled = false;
            self.dirty_client = true;
            self.full_client = true;
            self.client_damage = Rect::new(0, 0, 0, 0);
            self.dirty_frame = true;
        }
        self.frame = frame;
        resized
    }

    pub fn invalidate_frame(&mut self) {
        self.dirty_frame = true;
    }

    pub fn invalidate_all(&mut self) {
        self.dirty_client = true;
        self.full_client = true;
        self.client_damage = Rect::new(0, 0, 0, 0);
        self.dirty_frame = true;
    }

    /// Delivers an event to the application. Returns the requests it made;
    /// repaints are noted on the window.
    pub fn deliver(&mut self, event: &AppEvent, now_ms: u64, settings: &mut Settings) -> alloc::vec::Vec<Request> {
        let mut ctx = AppCtx::new(now_ms, settings);
        self.app.on_event(event, &mut ctx);
        if let Some((title, message)) = self.app.take_notice() {
            ctx.notify(&title, &message);
        }
        let (requests, redraw, damage) = ctx.finish();
        if redraw {
            self.dirty_client = true;
            self.full_client = true;
            self.client_damage = Rect::new(0, 0, 0, 0);
        } else if let Some(damage) = damage {
            let damage = damage.intersection(&self.client_rect());
            if !damage.is_empty() {
                self.dirty_client = true;
                self.full_client = false;
                self.client_damage = damage;
            }
        }
        let title = self.app.title();
        if title != self.title {
            self.title = title;
            self.dirty_frame = true;
            self.title_changed = true;
        }
        requests
    }

    /// Repaints whatever is dirty. Returns the screen rectangles that changed.
    pub fn render(&mut self, theme: &Theme, settings: &Settings, now_ms: u64) -> (Option<Rect>, Option<Rect>) {
        if !self.dirty_client && !self.dirty_frame {
            return (None, None);
        }
        let paint_client = self.dirty_client;
        // The chrome is drawn after the client so borders stay crisp, but it
        // only has to be *drawn* when it actually changed. A client repaint
        // writes strictly inside `client_rect()`, which never reaches the title
        // bar, so redrawing the whole title bar, its icons and its text for
        // every client frame was pure compositor waste.
        let paint_frame = self.dirty_frame;
        let client = self.client_rect();
        let maximized = self.is_maximized();
        let focused = self.focused;
        let supplied_damage = if paint_client { self.app.take_paint_damage() } else { None };
        let client_damage = if self.full_client {
            Rect::new(0, 0, client.w, client.h)
        } else {
            supplied_damage
                .or(Some(self.client_damage))
                .unwrap_or(Rect::new(0, 0, client.w, client.h))
                .intersection(&Rect::new(0, 0, client.w, client.h))
        };

        if paint_client {
            let mut canvas = self.surface.canvas();
            canvas.fill_rect(client_damage.translate(client.x, client.y), palette::surface());
            let mut view = canvas.sub(client);
            self.app.paint(&mut view.clipped(client_damage), &PaintCtx { theme, settings, focused, now_ms });
        }
        if paint_frame {
            let chrome = ChromeState {
                kind: self.kind,
                title: &self.title,
                size: self.frame.size(),
                focused,
                maximized,
                hover: self.hover_button,
                pressed: self.pressed_button,
            };
            let mut canvas = self.surface.canvas();
            draw_chrome(&mut canvas, &chrome, theme);
        }
        // The rounded silhouette and the glass border are applied by the
        // compositor when it draws the surface (`Canvas::blit_shaped`), so the
        // surface itself stays a plain rectangle.

        let client_rect = paint_client.then(|| client_damage.translate(self.frame.x + client.x, self.frame.y + client.y));
        let frame_rect = (self.dirty_frame).then_some(self.frame);
        self.dirty_client = false;
        self.full_client = false;
        self.client_damage = Rect::new(0, 0, 0, 0);
        self.dirty_frame = false;
        (client_rect, frame_rect)
    }

    /// Composites this window exactly like [`paint`](Self::paint), but never
    /// reads or writes a retained glass body. Used by the same-frame cache
    /// check and by any caller that needs the uncached reference image.
    pub fn paint_reference(&self, canvas: &mut Canvas, clip: Rect, _theme: &Theme, _now_ms: u64, occlusion: &Occlusion) {
        let subject = Subject {
            surface: &self.surface,
            frame: self.frame,
            kind: self.kind,
            maximized: self.is_maximized(),
            anim: &self.anim,
            grab: self.grab_local,
            extent: self.paint_extent(),
            shadows: Some((&self.shadow, &self.contact)),
            occlusion,
        };
        // A missing cache is the reference path: the glass material renders
        // directly over the same canvas and samples the whole readable area.
        paint_surface(canvas, clip, &subject, None, self.backdrop_epoch, false);
    }

    /// Composites this window (shadow, glass, surface, light) into `canvas`,
    /// limited to `clip`.
    pub fn paint(&mut self, canvas: &mut Canvas, clip: Rect, _theme: &Theme, _now_ms: u64, occlusion: &Occlusion, live: bool) {
        let frame = self.frame;
        let kind = self.kind;
        let maximized = self.is_maximized();
        let grab = self.grab_local;
        let extent = self.paint_extent();
        let epoch = self.backdrop_epoch;
        // Split the borrows: the composited fields are read, the glass cache is
        // written when the body has to be rebuilt.
        let Window { surface, anim, shadow, contact, glass_cache, .. } = self;
        let subject = Subject { surface, frame, kind, maximized, anim, grab, extent, shadows: Some((shadow, contact)), occlusion };
        paint_surface(canvas, clip, &subject, glass_cache.as_mut(), epoch, live);
    }

    /// Whether a cached glass body can be reused for a content-only repaint
    /// right now. Mirrors the reuse test in `paint_surface` exactly, so the
    /// window manager only takes the shortcut when the body blit would also
    /// have been taken by the general path.
    pub fn cached_glass_ready(&self) -> bool {
        if !self.anim.is_identity() || self.is_maximized() {
            return false;
        }
        let Some(slot) = &self.glass_cache else { return false };
        let focus = to_alpha(self.anim.focus.value) as u32;
        let lift = self.anim.lift.value.clamp(0, ONE) as u32;
        let elevation = ELEVATION_INACTIVE + ((ELEVATION_FOCUSED * focus) >> 8) + ((ELEVATION_CARRIED * lift) >> 16);
        slot.matches(self.frame, focus as u8, elevation, self.backdrop_epoch)
    }

    /// Composites only the client content of a window whose glass body is
    /// already in the framebuffer: copies the retained body back over the
    /// damaged client rectangle, blends the application surface and draws the
    /// material light. The caller guarantees `clip` lies inside this window's
    /// client area and that no overlay intersects it, so no wallpaper, shadow
    /// or rounded-edge reconstruction is needed. Returns false if the body is
    /// not reusable, in which case the caller must use the general path.
    pub fn paint_content(&mut self, canvas: &mut Canvas, clip: Rect) -> bool {
        if !self.cached_glass_ready() {
            return false;
        }
        let frame = self.frame;
        let Some(slot) = self.glass_cache.as_mut() else { return false };
        let part = frame.intersection(&clip);
        if part.is_empty() {
            return true;
        }
        let focus = to_alpha(self.anim.focus.value) as u32;
        let lift = self.anim.lift.value.clamp(0, ONE) as u32;
        let blend = Blend::between(Material::Inactive, base_material(self.kind), focus as u8);
        let client_alpha = match self.kind {
            AppKind::Terminal => metrics::ALPHA_TERMINAL,
            AppKind::Browser => 255,
            _ => metrics::ALPHA_WINDOW,
        };
        let (velocity_x, velocity_y) = self.anim.velocity;
        let touch = Touch {
            boost: (((focus * 30) >> 8) + ((lift * 50) >> 16)) as u8,
            hot: None,
            tilt: ((velocity_x / 48).clamp(-60, 60), (velocity_y / 48).clamp(-60, 60)),
            dim: 0,
        };
        let per_us = crate::time::tsc_per_us().max(1);
        let mut view = canvas.clipped(clip);
        let glass_started = crate::time::tsc_now();
        view.blit_opaque(&slot.surface, part.translate(-slot.region.x, -slot.region.y), part.origin());
        crate::latency::note_glass_reuse(part.area() as u64);
        crate::latency::note_paint(crate::latency::PAINT_WINDOW_GLASS, crate::time::tsc_now().saturating_sub(glass_started) / per_us);
        let content_started = crate::time::tsc_now();
        view.blit_shaped(
            &self.surface,
            part.translate(-frame.x, -frame.y),
            part.origin(),
            frame,
            RADIUS,
            EDGE_RING,
            EDGE_ALPHA,
            (TITLE_HEIGHT.min(frame.h), 255, client_alpha),
        );
        crate::latency::note_paint(crate::latency::PAINT_WINDOW_CONTENT, crate::time::tsc_now().saturating_sub(content_started) / per_us);
        let light_started = crate::time::tsc_now();
        glass::light(&mut view, frame, RADIUS, blend, touch);
        crate::latency::note_paint(crate::latency::PAINT_WINDOW_LIGHT, crate::time::tsc_now().saturating_sub(light_started) / per_us);
        true
    }

    /// Allocates the glass-body surface for the current frame if it is worth
    /// keeping and fits in the manager's remaining shared budget. Called by
    /// the window manager before compositing.
    pub fn ensure_glass_cache(&mut self, available: usize) {
        // An opening window needs a body before it settles: the first animated
        // frame builds it once at the final geometry, and every following
        // frame scales that retained body instead of rebuilding shadow and
        // frost. The body is the same one the at-rest path will use, so this is
        // not a second cache.
        if !GLASS_BODY_CACHE || self.glass_cache.is_some() || self.glass_disabled {
            return;
        }
        let Some(bytes) = GlassCache::bytes_for(self.frame) else {
            // Too large to keep: draw directly and do not retry every frame.
            self.glass_disabled = true;
            return;
        };
        if bytes > available {
            // The shared budget is full. This is not a failed allocation and
            // the window may fit later, so leave `glass_disabled` alone and
            // try again after a window with a body closes.
            return;
        }
        match GlassCache::new(self.frame) {
            Some(cache) => self.glass_cache = Some(cache),
            // The allocation itself was refused: draw directly rather than
            // retrying an allocation that is unlikely to succeed next frame.
            None => self.glass_disabled = true,
        }
    }

    /// True while the window's own pixels are still changing: a geometry or
    /// fade animation, or a lift or focus spring that is still settling after a
    /// drag or a focus change. While it is, the windows under it sample pixels
    /// that are not what their cached bodies hold.
    pub fn is_settling(&self) -> bool {
        !self.anim.is_identity() || !self.anim.lift.at_rest() || !self.anim.focus.at_rest()
    }

    /// The scene under this window changed: its glass body is stale.
    pub fn bump_backdrop(&mut self) {
        self.backdrop_epoch = self.backdrop_epoch.wrapping_add(1);
    }

    /// Drops the cached body (geometry, focus or material changed), keeping the
    /// surface it lives in while that surface still fits the window.
    pub fn invalidate_glass(&mut self) {
        let frame = self.frame;
        let fits = match &mut self.glass_cache {
            Some(cache) => cache.stale_for(frame),
            None => false,
        };
        if !fits {
            self.glass_cache = None;
        }
        self.glass_disabled = false;
    }

    /// The cached glass body, if one is being kept.
    pub fn glass_cache_bytes(&self) -> usize {
        self.glass_cache.as_ref().map_or(0, GlassCache::bytes)
    }

    /// Turns this window into the picture of itself that a closing animation
    /// keeps drawing. The application is dropped here, which releases its
    /// surface and everything else it owned; the ghost owns only a pixel copy
    /// that the compositor made, so nothing it draws can reach freed state.
    pub fn into_ghost(self, reduced: bool) -> Ghost {
        let Window { app, surface, frame, kind, state, mut anim, glass_cache, .. } = self;
        drop(app);
        anim.close(reduced);
        let motion_extent = if anim.is_identity() { shadowed(frame) } else { shadowed(anim.visual(frame)) };
        Ghost { surface, frame, kind, maximized: state == WindowState::Maximized, anim, glass_cache, motion_extent }
    }
}

/// A window that has been closed and is animating away: its last picture, no
/// application.
pub struct Ghost {
    surface: Surface,
    frame: Rect,
    kind: AppKind,
    maximized: bool,
    /// The body the window had at rest, retained so the closing frames scale
    /// the already-composited material instead of rebuilding shadow and frost.
    glass_cache: Option<GlassCache>,
    pub anim: WindowAnim,
    /// Before/after extent of the current closing step, so lower-window damage
    /// can subtract exactly what the ghost repaints.
    motion_extent: Rect,
}

impl Ghost {
    pub fn backing_bytes(&self) -> usize {
        self.surface.pixels().len() * 4
    }

    pub fn extent(&self) -> Rect {
        if self.anim.is_identity() { shadowed(self.frame) } else { shadowed(self.anim.visual(self.frame)) }
    }

    pub fn damage_extent(&self) -> Rect {
        self.extent().union(&self.motion_extent)
    }

    pub fn note_motion_extent(&mut self, before: Rect) {
        self.motion_extent = before.union(&self.extent());
    }

    pub fn paint(&mut self, canvas: &mut Canvas, clip: Rect) {
        paint_surface(
            canvas,
            clip,
            &Subject {
                surface: &self.surface,
                frame: self.frame,
                kind: self.kind,
                maximized: self.maximized,
                anim: &self.anim,
                grab: None,
                extent: self.extent(),
                shadows: None,
                occlusion: &Occlusion::NONE,
            },
            self.glass_cache.as_mut(),
            0,
            false,
        );
    }
}

/// What [`paint_surface`] draws: a window or the ghost of one.
struct Subject<'a> {
    surface: &'a Surface,
    frame: Rect,
    kind: AppKind,
    maximized: bool,
    anim: &'a WindowAnim,
    grab: Option<Point>,
    extent: Rect,
    /// Precomputed shadow profiles of a live window; a ghost has none and
    /// draws its shadow from the distance field.
    shadows: Option<(&'a BoxShadow, &'a BoxShadow)>,
    /// What the windows above hide of this one.
    occlusion: &'a Occlusion,
}

/// `frame` plus everything its shadow can touch.
fn shadowed(frame: Rect) -> Rect {
    Rect::new(frame.x - SHADOW_BLUR, frame.y - SHADOW_BLUR, frame.w + 2 * SHADOW_BLUR, frame.h + 2 * SHADOW_BLUR + SHADOW_DROP_MAX)
}

fn base_material(kind: AppKind) -> Material {
    if matches!(kind, AppKind::Terminal | AppKind::Notes | AppKind::Browser) { Material::Dense } else { Material::Regular }
}

fn paint_surface(canvas: &mut Canvas, clip: Rect, w: &Subject<'_>, mut cache: Option<&mut GlassCache>, epoch: u64, live: bool) {
    if !w.extent.intersects(&clip) {
        return;
    }
    let anim = w.anim;
    let opacity = to_alpha(anim.opacity()) as u32;
    if opacity == 0 {
        return;
    }
    let focus = to_alpha(anim.focus.value) as u32;
    let lift = anim.lift.value.clamp(0, ONE) as u32;
    let blend = Blend::between(Material::Inactive, base_material(w.kind), focus as u8);
    // Opacity of the window surface over its glass is chosen here, never taken
    // from application pixels. Browser pages are opaque; the title bar carries
    // its own translucency.
    let client_alpha = match w.kind {
        AppKind::Terminal => metrics::ALPHA_TERMINAL,
        AppKind::Browser => 255,
        _ => metrics::ALPHA_WINDOW,
    };

    // What the windows above leave visible. Only a window at rest is cut up;
    // the pieces depend on geometry alone, so any repaint gives the same pixels.
    let at_rest = anim.is_identity();
    let hidden = if at_rest { w.occlusion.hidden() } else { &[][..] };
    let mut content = [Rect::new(0, 0, 0, 0); MAX_PIECES];
    let content_len = subtract_all(clip, hidden, &mut content);

    if w.maximized && at_rest {
        crate::latency::note_window_maximized();
        let mut view = canvas.clipped(clip);
        for piece in &content[..content_len] {
            let visible = w.frame.intersection(piece);
            if !visible.is_empty() {
                view.clipped(*piece).blit_opaque(w.surface, visible.translate(-w.frame.x, -w.frame.y), visible.origin());
            }
        }
        return;
    }

    // The glass body is a function of the scene under the window, its geometry
    // and its focus — not of the application's own pixels, which are blended
    // over it afterwards. So a client repaint reuses it. Decided before the
    // view borrows the canvas, because rebuilding copies the backdrop out of
    // it; rebuilt only when this repaint covered the whole body.
    let focus_key = focus as u8;
    let elevation = ELEVATION_INACTIVE + ((ELEVATION_FOCUSED * focus) >> 8) + ((ELEVATION_CARRIED * lift) >> 16);
    let mut reuse = false;
    if at_rest && let Some(slot) = cache.as_mut() {
        reuse = slot.matches(w.frame, focus_key, elevation, epoch);
    }
    let (velocity_x, velocity_y) = anim.velocity;
    let hot = w.grab.filter(|_| lift > ONE as u32 / 8).map(|g| Hotspot {
        x: w.frame.x + g.x,
        y: w.frame.y,
        radius: 120,
        strength: ((170 * lift) >> 16) as u8,
    });
    let touch = Touch {
        boost: (((focus * 30) >> 8) + ((lift * 50) >> 16)) as u8,
        hot,
        tilt: ((velocity_x / 48).clamp(-60, 60), (velocity_y / 48).clamp(-60, 60)),
        dim: (255 - opacity) as u8,
    };

    if at_rest {
        let frame = w.frame;
        // The glass (shadow and blur) is skipped under the translucent client
        // areas of the windows above as well as under opaque ones.
        let (holes, hole_count) = w.occlusion.glass_holes();
        let mut glass_pieces = [Rect::new(0, 0, 0, 0); MAX_PIECES];
        let glass_len = subtract_all(clip, &holes[..hole_count], &mut glass_pieces);
        // A body copies the backdrop after the shadow that belongs to its
        // piece. With several pieces, a body built for the first would miss
        // the shadows of the rest, so those windows draw directly. The common
        // unoccluded window has one piece and keeps the retained body.
        // Rebuilding needs the whole body and one piece because the copied
        // backdrop must contain every shadow of the window. Reusing an existing
        // body has no such restriction: the body is complete and valid for this
        // epoch, and it can be copied into however many visible pieces the
        // current expanded recomposition region has.
        let cacheable = glass_len == 1;
        let per_us = crate::time::tsc_per_us().max(1);
        let (mut shadow_us, mut glass_us) = (0u64, 0u64);
        for (piece_index, piece) in glass_pieces[..glass_len].iter().enumerate() {
            {
                let mut part_view = canvas.clipped(*piece);
                let stage_started = crate::time::tsc_now();
                match w.shadows {
                    Some((ambient, contact)) => {
                        let (a, c, drop) = glass::shadow_levels(blend, elevation);
                        let exclude = frame.inset(RADIUS);
                        let (ambient_at, contact_at) =
                            (Point::new(frame.x, frame.y + drop.min(SHADOW_DROP_MAX)), Point::new(frame.x, frame.y + 1 + drop / 4));
                        part_view.draw_shadow(ambient, ambient_at, Color::BLACK.with_alpha(a), exclude);
                        part_view.draw_shadow(contact, contact_at, Color::BLACK.with_alpha(c), exclude);
                    }
                    None => glass::shadow(&mut part_view, frame, RADIUS, blend, elevation),
                }
                shadow_us += crate::time::tsc_now().saturating_sub(stage_started) / per_us;
            }
            // The body must include this frame's shadow: rebuild after drawing
            // it, never before. While a pointer grab is live the next move will
            // invalidate it again, so the direct path is cheaper and identical.
            if piece_index == 0
                && cacheable
                && !reuse
                && !(live && SKIP_REBUILD_WHILE_GRABBED)
                && let Some(slot) = cache.as_mut()
            {
                reuse = slot.rebuild(canvas, clip, frame, (RADIUS, blend, focus_key), elevation, epoch);
            }
            let glass_started = crate::time::tsc_now();
            let mut part_view = canvas.clipped(*piece);
            match cache.as_deref().filter(|_| reuse) {
                Some(slot) => {
                    // Same pixels the material would paint: copied out of the
                    // body rendered over this very backdrop.
                    let part = frame.intersection(piece);
                    if !part.is_empty() {
                        part_view.blit_opaque(&slot.surface, part.translate(-slot.region.x, -slot.region.y), part.origin());
                        crate::latency::note_glass_reuse(part.area() as u64);
                    }
                }
                None => glass::frost(&mut part_view, frame, RADIUS, blend),
            }
            glass_us += crate::time::tsc_now().saturating_sub(glass_started) / per_us;
        }
        let (mut content_us, mut light_us) = (0u64, 0u64);
        for piece in &content[..content_len] {
            let mut part_view = canvas.clipped(*piece);
            let part = frame.intersection(piece);
            let content_started = crate::time::tsc_now();
            if !part.is_empty() {
                part_view.blit_shaped(
                    w.surface,
                    part.translate(-frame.x, -frame.y),
                    part.origin(),
                    frame,
                    RADIUS,
                    EDGE_RING,
                    EDGE_ALPHA,
                    (TITLE_HEIGHT.min(frame.h), 255, client_alpha),
                );
            }
            let light_started = crate::time::tsc_now();
            content_us += light_started.saturating_sub(content_started) / per_us;
            glass::light(&mut part_view, frame, RADIUS, blend, touch);
            light_us += crate::time::tsc_now().saturating_sub(light_started) / per_us;
        }
        crate::latency::note_paint(crate::latency::PAINT_WINDOW_SHADOW, shadow_us);
        crate::latency::note_paint(crate::latency::PAINT_WINDOW_GLASS, glass_us);
        crate::latency::note_paint(crate::latency::PAINT_WINDOW_CONTENT, content_us);
        crate::latency::note_paint(crate::latency::PAINT_WINDOW_LIGHT, light_us);
        return;
    }

    // Animated: the window is drawn scaled into its current rectangle. The
    // glass body is geometry, not animation state: build it once at the final
    // frame, then scale its retained pixels for every animation frame. The
    // application surface is already retained. Only the cheap shadow and light
    // are still evaluated at the moving rectangle; frost and its backdrop copy
    // are not rebuilt per frame.
    crate::latency::note_window_animated();
    let rect = anim.visual(w.frame);
    let radius = if w.maximized { 0 } else { (RADIUS * rect.w / w.frame.w.max(1)).clamp(2, RADIUS + 2) };
    let mut animated_body = false;
    if let Some(slot) = cache.as_mut()
        && slot.frame == w.frame
    {
        if !slot.ready {
            // A moving window's damage is the union of its old and new visual
            // rectangles, which need not contain the whole final shadow body.
            // The canvas still holds that backdrop, so build the one-shot body
            // from the buffer rather than skipping every frame whose clip is
            // clipped to the motion. This is the only frame that copies the
            // backdrop; later frames reuse the body.
            let rebuild_clip = if clip.contains_rect(&glass_region(w.frame)) { clip } else { canvas.buffer_bounds() };
            slot.rebuild(canvas, rebuild_clip, w.frame, (RADIUS, blend, focus_key), elevation, epoch);
        }
        animated_body = slot.ready;
    }
    let per_us = crate::time::tsc_per_us().max(1);
    let mut view = canvas.clipped(clip);
    let shadow_started = crate::time::tsc_now();
    glass::shadow(&mut view, rect, radius, blend, elevation * opacity / 255);
    crate::latency::note_paint(crate::latency::PAINT_WINDOW_SHADOW, crate::time::tsc_now().saturating_sub(shadow_started) / per_us);
    let glass_started = crate::time::tsc_now();
    if animated_body && let Some(slot) = cache.as_deref() {
        // The body carries the final frame's glass and backdrop. Scaling only
        // its frame (not the shadow margin) keeps the moving window from
        // stamping a stale rectangle of backdrop around itself.
        let source = w.frame.translate(-slot.region.x, -slot.region.y);
        view.blit_scaled(&slot.surface, source, rect, opacity as u8, radius);
        crate::latency::note_glass_reuse(rect.area() as u64);
    } else {
        glass::frost_faded(&mut view, rect, radius, blend, opacity as u8);
    }
    crate::latency::note_paint(crate::latency::PAINT_WINDOW_GLASS, crate::time::tsc_now().saturating_sub(glass_started) / per_us);
    let content_started = crate::time::tsc_now();
    view.blit_scaled(w.surface, w.surface.bounds(), rect, (client_alpha as u32 * opacity / 255) as u8, radius);
    crate::latency::note_paint(crate::latency::PAINT_WINDOW_CONTENT, crate::time::tsc_now().saturating_sub(content_started) / per_us);
    let light_started = crate::time::tsc_now();
    glass::light(&mut view, rect, radius, blend, touch);
    crate::latency::note_paint(crate::latency::PAINT_WINDOW_LIGHT, crate::time::tsc_now().saturating_sub(light_started) / per_us);
}

/// Window-local rectangle of a title-bar button for a window of width `width`.
fn button_rect(width: i32, button: TitleButton) -> Rect {
    let index = match button {
        TitleButton::Close => 0,
        TitleButton::Maximize => 1,
        TitleButton::Minimize => 2,
    };
    let x = width - BUTTON_MARGIN - BUTTON_W * (index + 1) - BUTTON_GAP * index;
    Rect::new(x, (TITLE_HEIGHT - BUTTON_H) / 2, BUTTON_W, BUTTON_H)
}

/// The window state the chrome depends on, copied out so the surface can be
/// borrowed mutably while drawing.
struct ChromeState<'a> {
    kind: AppKind,
    title: &'a str,
    size: Size,
    focused: bool,
    maximized: bool,
    hover: Option<TitleButton>,
    pressed: Option<TitleButton>,
}

/// The colour of a window control when its window is active.
fn control_color(button: TitleButton) -> Color {
    match button {
        TitleButton::Close => chrome::CONTROL_CLOSE,
        TitleButton::Maximize => chrome::CONTROL_MAXIMIZE,
        TitleButton::Minimize => chrome::CONTROL_MINIMIZE,
    }
}

/// Draws the title bar and the window controls. The title bar is a translucent
/// sheen over the glass behind it, not an opaque bar: the window's material
/// shows through, and the compositor adds the lens, the light and the shadow.
fn draw_chrome(c: &mut Canvas, w: &ChromeState<'_>, theme: &Theme) {
    let focused = w.focused;
    let bar = Rect::new(0, 0, w.size.w, TITLE_HEIGHT);
    {
        let mut view = c.clipped(bar);
        // A maximised window is copied to the screen as it is, with nothing
        // behind it, so its bar needs a body of its own; any other window's bar
        // is a sheen over the glass the compositor draws behind it.
        view.clear(if w.maximized { chrome::TITLEBAR_MAXIMIZED } else { Color::TRANSPARENT });
        let (top, bottom) = if focused { (34, 10) } else { (16, 5) };
        view.fill_rect_paint(bar, Paint::Vertical(Color::WHITE.with_alpha(top), Color::WHITE.with_alpha(bottom)));
    }
    // A hairline where the bar meets the content.
    c.hline(1, TITLE_HEIGHT - 1, w.size.w - 2, Color::BLACK.with_alpha(if focused { 70 } else { 44 }));
    c.hline(1, TITLE_HEIGHT - 2, w.size.w - 2, Color::WHITE.with_alpha(if focused { 14 } else { 6 }));

    // Icon and title, the title centred between the icon and the controls.
    icons::draw_app_icon(c, w.kind.icon(), Rect::new(14, (TITLE_HEIGHT - 20) / 2, 20, 20), theme);
    let buttons_left = button_rect(w.size.w, TitleButton::Minimize).x;
    let text_area = Rect::new(46, 0, (buttons_left - 46 - 10).max(0), TITLE_HEIGHT);
    let color = if focused { palette::text() } else { palette::text_dim() };
    c.draw_text_in(Fonts::BODY_MEDIUM, text_area, Align::Center, w.title, color);

    // Controls: round, coloured while the window is active, glyphs on hover.
    let group_hover = w.hover.is_some();
    for button in [TitleButton::Minimize, TitleButton::Maximize, TitleButton::Close] {
        let rect = button_rect(w.size.w, button);
        let hovered = w.hover == Some(button);
        let pressed = w.pressed == Some(button) && hovered;
        let center = rect.center();
        let base = if focused || group_hover { control_color(button) } else { chrome::CONTROL_INACTIVE };
        let base = if pressed {
            base.darken(46)
        } else if hovered {
            base.lighten(26)
        } else {
            base
        };
        // A soft halo on the hovered control, then the disc, then its highlight.
        if hovered {
            c.fill_circle(center.x, center.y, CONTROL_SIZE / 2 + 3, base.with_alpha(52));
        }
        c.fill_circle(center.x, center.y, CONTROL_SIZE / 2, base.with_alpha(if focused || group_hover { 255 } else { 190 }));
        c.stroke_circle_fx(center.x * 16 + 8, center.y * 16 + 8, CONTROL_SIZE / 2 * 16, 16, Color::BLACK.with_alpha(54));
        c.fill_rect(Rect::new(center.x - 3, center.y - CONTROL_SIZE / 2 + 2, 6, 1), Color::WHITE.with_alpha(70));
        if group_hover {
            let glyph = match button {
                TitleButton::Minimize => Glyph::Minimize,
                TitleButton::Maximize if w.maximized => Glyph::Restore,
                TitleButton::Maximize => Glyph::Maximize,
                TitleButton::Close => Glyph::Close,
            };
            let target = Rect::new(center.x - 4, center.y - 4, 8, 8);
            icons::draw_glyph(c, glyph, target, Color::BLACK.with_alpha(170), theme);
        }
    }
}
