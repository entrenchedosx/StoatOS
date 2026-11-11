//! A top-level window: its application, geometry, backing surface and chrome.

use alloc::boxed::Box;
use alloc::string::String;

use tiger_gfx::canvas::{Canvas, Paint, Surface};
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect, Size};
use tiger_gfx::shadow::BoxShadow;

use crate::apps::{App, AppCtx, AppEvent, AppKind, PaintCtx, Request};
use crate::desktop::settings::Settings;
use crate::ui::glass::{self, Material};
use crate::ui::icons::{self, Glyph};
use crate::ui::theme::{Fonts, Theme, metrics, palette};

pub type WindowId = u32;

/// Height of the title bar.
pub const TITLE_HEIGHT: i32 = 36;
/// Corner radius of normal windows.
pub const RADIUS: i32 = crate::ui::theme::metrics::WINDOW_RADIUS;
/// Shadow blur radius and vertical offset.
pub const SHADOW_BLUR: i32 = 22;
pub const SHADOW_OFFSET_Y: i32 = 9;
/// Width of the invisible resize zone along the window edges.
pub const RESIZE_ZONE: i32 = 5;
/// Size of a title-bar button.
pub const BUTTON_W: i32 = 30;
pub const BUTTON_H: i32 = 24;
pub const BUTTON_GAP: i32 = 4;
pub const BUTTON_MARGIN: i32 = 8;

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

/// How long a new window takes to materialise.
pub const OPEN_ANIMATION_MS: u64 = 160;

pub struct Window {
    /// Uptime at which the open animation started, or `None` when there is none
    /// (finished, or reduced motion).
    pub opened_ms: Option<u64>,
    /// Frames the open animation has painted, for the timing log.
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
    pub(super) dirty_client: bool,
    full_client: bool,
    pub(super) dirty_frame: bool,
    pub(super) next_tick_ms: Option<u64>,
    /// Set when the title changed; the manager clears it and refreshes the taskbar.
    pub(super) title_changed: bool,
}

impl Window {
    /// Bytes of heap this window's own pixel store and shadow profile use.
    pub fn backing_bytes(&self) -> usize {
        self.surface.pixels().len() * 4 + self.shadow.profile_bytes()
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
            dirty_client: true,
            full_client: true,
            dirty_frame: true,
            next_tick_ms: None,
            title_changed: false,
            opened_ms: None,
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

    /// Everything this window can paint: the frame plus its soft shadow.
    pub fn paint_extent(&self) -> Rect {
        if self.is_maximized() {
            return self.frame;
        }
        let shadow = self.shadow.extent().translate(self.frame.x, self.frame.y + SHADOW_OFFSET_Y);
        self.frame.union(&shadow)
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
            self.surface = surface;
            self.shadow = shadow;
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
        // bar, the separator or the one-pixel border, so redrawing the whole
        // title bar, its icons, its text and the frame outline for every client
        // frame was pure compositor waste.
        let paint_frame = self.dirty_frame;
        let client = self.client_rect();
        let bounds = Rect::new(0, 0, self.frame.w, self.frame.h);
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
        if (paint_frame || paint_client) && !maximized {
            // The client area reaches into the two bottom corner arcs, so a
            // client repaint re-applies the corner mask. The mask only visits
            // the four corner squares, so this stays cheap; the chrome above
            // does not.
            self.surface.canvas().mask_rounded_corners(bounds, RADIUS);
        }

        let client_rect = paint_client.then(|| client_damage.translate(self.frame.x + client.x, self.frame.y + client.y));
        let frame_rect = (self.dirty_frame).then_some(self.frame);
        self.dirty_client = false;
        self.full_client = false;
        self.dirty_frame = false;
        (client_rect, frame_rect)
    }

    /// Composites this window (shadow and surface) into `canvas`, limited to `clip`.
    /// Opacity factor of the open animation, 0..=256 (256 = finished).
    pub fn open_progress(&self, now_ms: u64) -> u32 {
        match self.opened_ms {
            None => 256,
            Some(start) => {
                let t = now_ms.saturating_sub(start).min(OPEN_ANIMATION_MS) as u32;
                let p = t * 256 / OPEN_ANIMATION_MS as u32;
                // Ease out: fast at first, settling at the end.
                let inv = 256 - p;
                256 - ((inv * inv * inv) >> 16)
            }
        }
    }

    pub fn paint(&self, canvas: &mut Canvas, clip: Rect, theme: &Theme, now_ms: u64) {
        let extent = self.paint_extent();
        if !extent.intersects(&clip) {
            return;
        }
        let mut view = canvas.clipped(clip);
        if !self.is_maximized() {
            let origin = Point::new(self.frame.x, self.frame.y + SHADOW_OFFSET_Y);
            view.draw_shadow(&self.shadow, origin, Color::rgba(0, 0, 0, 150), self.frame.inset(RADIUS));
        }
        let visible = self.frame.intersection(&clip);
        if visible.is_empty() {
            return;
        }
        // Opacity is selected by the compositor, never by untrusted surface pixels.
        // Maximal windows retain the fast opaque path and full reading contrast.
        let src = visible.translate(-self.frame.x, -self.frame.y);
        if self.is_maximized() {
            view.blit_opaque(&self.surface, src, visible.origin());
            return;
        }
        // The material first: what is really behind the window, blurred and
        // tinted. The window surface then goes over it with a compositor-chosen
        // opacity per region: the title bar is the most transparent part, text
        // surfaces the least.
        let material =
            if matches!(self.kind, AppKind::Terminal | AppKind::Notes | AppKind::Browser) { Material::Dense } else { Material::Frosted };
        glass::frost(&mut view, self.frame, RADIUS, material);
        let title_h = TITLE_HEIGHT.min(self.frame.h);
        let title = Rect::new(self.frame.x, self.frame.y, self.frame.w, title_h);
        let client_alpha = match self.kind {
            AppKind::Terminal => metrics::ALPHA_TERMINAL,
            // Web pages are drawn by the page, not by the desktop theme: opaque.
            AppKind::Browser => 255,
            _ => metrics::ALPHA_WINDOW,
        };
        let title_alpha = if self.focused { metrics::ALPHA_TITLE_ACTIVE } else { metrics::ALPHA_TITLE_INACTIVE };
        let fade = self.open_progress(now_ms);
        let scale = |opacity: u8| ((opacity as u32 * fade) >> 8) as u8;
        for (area, opacity) in [
            (title, scale(title_alpha)),
            (Rect::new(self.frame.x, title.bottom(), self.frame.w, self.frame.h - title_h), scale(client_alpha)),
        ] {
            let part = area.intersection(&visible);
            if !part.is_empty() {
                view.blit_rect_opacity(&self.surface, part.translate(-self.frame.x, -self.frame.y), part.origin(), opacity);
            }
        }
        glass::rim(&mut view, self.frame, RADIUS, if self.focused { 64 } else { 34 });
        if self.focused {
            // A faint accent along the top edge marks the active window.
            let glow = theme.accent.with_alpha(110);
            view.hline(self.frame.x + RADIUS, self.frame.y + 1, self.frame.w - 2 * RADIUS, glow);
        }
    }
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

/// Draws the title bar, border and buttons.
fn draw_chrome(c: &mut Canvas, w: &ChromeState<'_>, theme: &Theme) {
    let size = Rect::new(0, 0, w.size.w, w.size.h);
    let maximized = w.maximized;
    let radius = if maximized { 0 } else { RADIUS };
    let focused = w.focused;

    // Title bar background: rounded at the top, square at the bottom.
    {
        let mut bar = c.clipped(Rect::new(0, 0, size.w, TITLE_HEIGHT));
        let paint = if focused {
            Paint::Vertical(Color::hex(0x3B4457), Color::hex(0x2A303D))
        } else {
            Paint::Vertical(Color::hex(0x2B313D), Color::hex(0x22272F))
        };
        bar.fill_rounded_rect(Rect::new(0, 0, size.w, TITLE_HEIGHT + radius + 2), radius, paint);
    }
    c.hline(1, TITLE_HEIGHT - 1, size.w - 2, Color::WHITE.with_alpha(if focused { 30 } else { 16 }));
    if focused {
        // A thin accent line along the top marks the active window.
        c.hline(radius, 0, size.w - 2 * radius, Color::WHITE.with_alpha(65));
    }

    // Icon and title.
    icons::draw_app_icon(c, w.kind.icon(), Rect::new(12, (TITLE_HEIGHT - 20) / 2, 20, 20), theme);
    let buttons_left = button_rect(w.size.w, TitleButton::Minimize).x;
    let text_area = Rect::new(42, 0, (buttons_left - 42 - 8).max(0), TITLE_HEIGHT);
    let color = if focused { palette::TEXT } else { palette::TEXT_DIM };
    c.draw_text_in(Fonts::BODY_MEDIUM, text_area, Align::Left, w.title, color);

    // Buttons.
    for button in [TitleButton::Minimize, TitleButton::Maximize, TitleButton::Close] {
        let rect = button_rect(w.size.w, button);
        let hovered = w.hover == Some(button);
        let pressed = w.pressed == Some(button) && hovered;
        if hovered {
            let fill = match (button, pressed) {
                (TitleButton::Close, false) => palette::DANGER,
                (TitleButton::Close, true) => palette::DANGER.darken(60),
                (_, false) => Color::WHITE.with_alpha(34),
                (_, true) => Color::WHITE.with_alpha(58),
            };
            c.fill_rounded_rect(rect, 6, fill);
        }
        let glyph = match button {
            TitleButton::Minimize => Glyph::Minimize,
            TitleButton::Maximize if maximized => Glyph::Restore,
            TitleButton::Maximize => Glyph::Maximize,
            TitleButton::Close => Glyph::Close,
        };
        let ink = if hovered && button == TitleButton::Close {
            Color::WHITE
        } else if focused || hovered {
            palette::TEXT
        } else {
            palette::TEXT_DIM
        };
        let target = Rect::new(rect.x + (rect.w - 14) / 2, rect.y + (rect.h - 14) / 2, 14, 14);
        icons::draw_glyph(c, glyph, target, ink, theme);
    }

    // Outline (does not touch the interior).
    let border = if focused { palette::BORDER_STRONG.lighten(24) } else { palette::BORDER };
    if maximized {
        c.stroke_rect(size, 1, border);
    } else {
        c.stroke_rounded_rect(size, radius, 1, border);
    }
}
