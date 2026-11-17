//! A top-level window: its application, geometry, backing surface and chrome.

use alloc::boxed::Box;
use alloc::string::String;

use tiger_gfx::canvas::{Canvas, Paint, Surface};
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{MAX_PIECES, Point, Rect, Size, subtract_all};
use tiger_gfx::liquid::Hotspot;
use tiger_gfx::shadow::BoxShadow;
use tiger_gfx::spring::{ONE, to_alpha};

use super::motion::WindowAnim;
use super::occlusion::{self, Occlusion};
use crate::apps::{App, AppCtx, AppEvent, AppKind, PaintCtx, Request};
use crate::desktop::settings::Settings;
use crate::ui::glass::{self, Blend, Material, Touch};
use crate::ui::icons::{self, Glyph};
use crate::ui::theme::{Fonts, Theme, metrics, palette};

pub type WindowId = u32;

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
    pub(super) dirty_client: bool,
    full_client: bool,
    pub(super) dirty_frame: bool,
    pub(super) next_tick_ms: Option<u64>,
    /// Set when the title changed; the manager clears it and refreshes the taskbar.
    pub(super) title_changed: bool,
}

impl Window {
    /// Bytes of heap this window's own pixel store uses.
    pub fn backing_bytes(&self) -> usize {
        self.surface.pixels().len() * 4 + self.shadow.profile_bytes() + self.contact.profile_bytes()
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
            surface: Surface::try_new(frame.w, frame.h)?,
            shadow: BoxShadow::try_new(frame.w, frame.h, SHADOW_BLUR)?,
            contact: BoxShadow::try_new(frame.w, frame.h, CONTACT_BLUR)?,
            dirty_client: true,
            full_client: true,
            dirty_frame: true,
            next_tick_ms: None,
            title_changed: false,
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

    /// Everything this window can paint: the frame plus its elevation shadow,
    /// and wherever its animation currently draws it.
    pub fn paint_extent(&self) -> Rect {
        let base = if self.is_maximized() && self.anim.is_identity() { self.frame } else { shadowed(self.frame) };
        if self.anim.is_identity() { base } else { base.union(&shadowed(self.anim.visual(self.frame))) }
    }

    /// Where the window is drawn right now.
    pub fn visual_frame(&self) -> Rect {
        self.anim.visual(self.frame)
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
            let Ok(surface) = Surface::try_new(frame.w, frame.h) else {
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
            self.surface = surface;
            self.shadow = shadow;
            self.contact = contact;
            self.dirty_client = true;
            self.full_client = true;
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
        let (requests, redraw) = ctx.finish();
        if redraw {
            self.dirty_client = true;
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
            supplied_damage.unwrap_or(Rect::new(0, 0, client.w, client.h)).intersection(&Rect::new(0, 0, client.w, client.h))
        };

        if paint_client {
            let mut canvas = self.surface.canvas();
            canvas.fill_rect(client_damage.translate(client.x, client.y), palette::SURFACE);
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
        self.dirty_frame = false;
        (client_rect, frame_rect)
    }

    /// Composites this window (shadow, glass, surface, light) into `canvas`,
    /// limited to `clip`.
    pub fn paint(&self, canvas: &mut Canvas, clip: Rect, _theme: &Theme, _now_ms: u64, occlusion: &Occlusion) {
        paint_surface(
            canvas,
            clip,
            &Subject {
                surface: &self.surface,
                frame: self.frame,
                kind: self.kind,
                maximized: self.is_maximized(),
                anim: &self.anim,
                grab: self.grab_local,
                extent: self.paint_extent(),
                shadows: Some((&self.shadow, &self.contact)),
                occlusion,
            },
        );
    }

    /// Turns this window into the picture of itself that a closing animation
    /// keeps drawing. The application is dropped here, which releases its
    /// surface and everything else it owned; the ghost owns only a pixel copy
    /// that the compositor made, so nothing it draws can reach freed state.
    pub fn into_ghost(self, reduced: bool) -> Ghost {
        let Window { app, surface, frame, kind, state, mut anim, .. } = self;
        drop(app);
        anim.close(reduced);
        Ghost { surface, frame, kind, maximized: state == WindowState::Maximized, anim }
    }
}

/// A window that has been closed and is animating away: its last picture, no
/// application.
pub struct Ghost {
    surface: Surface,
    frame: Rect,
    kind: AppKind,
    maximized: bool,
    pub anim: WindowAnim,
}

impl Ghost {
    pub fn backing_bytes(&self) -> usize {
        self.surface.pixels().len() * 4
    }

    pub fn extent(&self) -> Rect {
        shadowed(self.frame).union(&shadowed(self.anim.visual(self.frame)))
    }

    pub fn paint(&self, canvas: &mut Canvas, clip: Rect) {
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
    if matches!(kind, AppKind::Terminal | AppKind::Notes | AppKind::Browser) { Material::Dense } else { Material::Standard }
}

fn paint_surface(canvas: &mut Canvas, clip: Rect, w: &Subject<'_>) {
    if !w.extent.intersects(&clip) {
        return;
    }
    let anim = w.anim;
    let opacity = to_alpha(anim.opacity()) as u32;
    if opacity == 0 {
        return;
    }
    let mut view = canvas.clipped(clip);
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
        for piece in &content[..content_len] {
            let visible = w.frame.intersection(piece);
            if !visible.is_empty() {
                view.clipped(*piece).blit_opaque(w.surface, visible.translate(-w.frame.x, -w.frame.y), visible.origin());
            }
        }
        return;
    }

    let elevation = ELEVATION_INACTIVE + ((ELEVATION_FOCUSED * focus) >> 8) + ((ELEVATION_CARRIED * lift) >> 16);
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
        let per_us = crate::time::tsc_per_us().max(1);
        let (mut shadow_us, mut glass_us) = (0u64, 0u64);
        for piece in &glass_pieces[..glass_len] {
            let mut part_view = view.clipped(*piece);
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
            let glass_started = crate::time::tsc_now();
            shadow_us += glass_started.saturating_sub(stage_started) / per_us;
            glass::frost(&mut part_view, frame, RADIUS, blend);
            glass_us += crate::time::tsc_now().saturating_sub(glass_started) / per_us;
        }
        let (mut content_us, mut light_us) = (0u64, 0u64);
        for piece in &content[..content_len] {
            let mut part_view = view.clipped(*piece);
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

    // Animated: the window is drawn scaled into its current rectangle, and
    // everything about it (shadow, glass, light) follows that rectangle.
    let rect = anim.visual(w.frame);
    let radius = if w.maximized { 0 } else { (RADIUS * rect.w / w.frame.w.max(1)).clamp(2, RADIUS + 2) };
    glass::shadow(&mut view, rect, radius, blend, elevation * opacity / 255);
    glass::frost_faded(&mut view, rect, radius, blend, opacity as u8);
    view.blit_scaled(w.surface, w.surface.bounds(), rect, (client_alpha as u32 * opacity / 255) as u8, radius);
    glass::light(&mut view, rect, radius, blend, touch);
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
        TitleButton::Close => Color::hex(0xFF5F57),
        TitleButton::Maximize => Color::hex(0x2ACB42),
        TitleButton::Minimize => Color::hex(0xFEBC2E),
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
        view.clear(if w.maximized { Color::hex(0x242A34) } else { Color::TRANSPARENT });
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
    let color = if focused { palette::TEXT } else { palette::TEXT_DIM };
    c.draw_text_in(Fonts::BODY_MEDIUM, text_area, Align::Center, w.title, color);

    // Controls: round, coloured while the window is active, glyphs on hover.
    let group_hover = w.hover.is_some();
    for button in [TitleButton::Minimize, TitleButton::Maximize, TitleButton::Close] {
        let rect = button_rect(w.size.w, button);
        let hovered = w.hover == Some(button);
        let pressed = w.pressed == Some(button) && hovered;
        let center = rect.center();
        let base = if focused || group_hover { control_color(button) } else { Color::hex(0x7D8594) };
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
