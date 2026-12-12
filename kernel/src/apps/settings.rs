//! Settings: appearance, desktop options and mouse speed.
//!
//! Every control changes the live [`Settings`]; the desktop notices the change,
//! re-renders what depends on it and stores the result in the user's home.
//! Only settings the system really acts on are listed here. The whole page can
//! be used from the keyboard: Tab moves between controls, Space or Enter
//! changes the focused one and the arrow keys move within a group.

use alloc::format;
use alloc::string::String;

use stoat_gfx::canvas::{Canvas, Surface};
use stoat_gfx::color::Color;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_input::{Button, Key, Modifiers, PointerEvent, PointerKind};

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::desktop::settings::{GlassQuality, POINTER_SPEED_RANGE};
use crate::ui::theme::{ACCENT_PRESETS, Fonts, Theme, metrics, palette};
use crate::ui::wallpaper::WallpaperStyle;
use crate::ui::widgets;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Light,
    Accent(usize),
    Wallpaper(usize),
    /// The pointer-only chevrons that page the wallpaper strip. They are not
    /// Tab stops: the keyboard reaches every wallpaper with Left/Right, which
    /// also brings its page into view.
    WallpaperPrev,
    WallpaperNext,
    Glass(usize),
    ReduceMotion,
    DesktopIcons,
    Clock24h,
    Slider,
}

/// Wallpaper cards one page of the picker shows. Paging keeps the Settings
/// layout unchanged as the wallpaper collection grows.
const WALLPAPER_VISIBLE: usize = 5;
const WALLPAPER_ARROW: i32 = 20;

/// A picker entry: one of the compiled-in styles, or the person's own picture.
/// The picture is appended after the built-ins and only listed while its kernel
/// slot exists (or while it is the current selection), so the strip never
/// offers a card that cannot render.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WallpaperChoice {
    Builtin(WallpaperStyle),
    Picture,
}

const PICTURE_CHOICE: usize = WallpaperStyle::ALL.len();
const PICTURE_LABEL: &str = "Your picture";

fn picture_exists(selected: WallpaperStyle) -> bool {
    selected == WallpaperStyle::Picture || crate::fs::with(|fs| fs.metadata(crate::ui::wallpaper::PICTURE_PATH).is_ok())
}

fn choice_count(picture: bool) -> usize {
    WallpaperStyle::ALL.len() + usize::from(picture)
}

fn choice_at(index: usize, picture: bool) -> Option<WallpaperChoice> {
    if let Some(style) = WallpaperStyle::ALL.get(index) {
        Some(WallpaperChoice::Builtin(*style))
    } else if picture && index == PICTURE_CHOICE {
        Some(WallpaperChoice::Picture)
    } else {
        None
    }
}

fn choice_index(style: WallpaperStyle) -> usize {
    if style == WallpaperStyle::Picture {
        PICTURE_CHOICE
    } else {
        WallpaperStyle::ALL.iter().position(|builtin| *builtin == style).unwrap_or(0)
    }
}

fn wallpaper_pages(picture: bool) -> usize {
    choice_count(picture).div_ceil(WALLPAPER_VISIBLE)
}

impl Target {
    /// Every control in reading order, which is also the Tab order.
    fn all(picture: bool) -> impl Iterator<Item = Target> {
        core::iter::once(Target::Light)
            .chain((0..ACCENT_PRESETS.len()).map(Target::Accent))
            .chain((0..choice_count(picture)).map(Target::Wallpaper))
            .chain((0..GlassQuality::ALL.len()).map(Target::Glass))
            .chain([Target::ReduceMotion, Target::DesktopIcons, Target::Clock24h, Target::Slider])
    }

    /// The control `step` places along from this one within its group (the
    /// accent colors, the wallpapers or the transparency levels), for the arrow
    /// keys. `None` for a control that is not part of a group.
    fn neighbor(self, step: i32, picture: bool) -> Option<Target> {
        let shift = |index: usize, count: usize| (index as i32 + step).clamp(0, count as i32 - 1) as usize;
        match self {
            Self::Accent(i) => Some(Self::Accent(shift(i, ACCENT_PRESETS.len()))),
            Self::Wallpaper(i) => Some(Self::Wallpaper(shift(i, choice_count(picture)))),
            Self::Glass(i) => Some(Self::Glass(shift(i, GlassQuality::ALL.len()))),
            _ => None,
        }
    }
}

struct Layout {
    swatches: [Rect; 7],
    cards: [Rect; WALLPAPER_VISIBLE],
    wall_prev: Rect,
    wall_next: Rect,
    glass: [Rect; 5],
    motion_toggle: Rect,
    light_toggle: Rect,
    icons_toggle: Rect,
    clock_toggle: Rect,
    slider: Rect,
    page: usize,
    /// Whether the user picture entry is part of the strip.
    picture: bool,
}

impl Layout {
    // Vertical positions of the labels and sections, top to bottom.
    const ACCENT_LABEL: i32 = 52;
    const WALLPAPER_LABEL: i32 = 122;
    const GLASS_LABEL: i32 = 232;
    const DESKTOP_HEADING: i32 = 344;
    const MOUSE_HEADING: i32 = 456;

    fn new(size: Size, page: usize, picture: bool) -> Self {
        let swatches = core::array::from_fn(|i| Rect::new(metrics::PAGE_MARGIN + i as i32 * 46, 74, 38, 38));
        // Leave a chevron at each end of the strip and keep the same card height.
        let available = size.w - 2 * metrics::PAGE_MARGIN - 2 * (WALLPAPER_ARROW + 6);
        let card_w = ((available - 12 * (WALLPAPER_VISIBLE as i32 - 1)) / WALLPAPER_VISIBLE as i32).clamp(56, 170);
        let start = metrics::PAGE_MARGIN + WALLPAPER_ARROW + 6;
        let cards = core::array::from_fn(|i| Rect::new(start + i as i32 * (card_w + 12), 142, card_w, 76));
        let wall_prev = Rect::new(metrics::PAGE_MARGIN, 142, WALLPAPER_ARROW, 76);
        let wall_next = Rect::new(size.w - metrics::PAGE_MARGIN - WALLPAPER_ARROW, 142, WALLPAPER_ARROW, 76);
        let toggle = |y| Rect::new(size.w - metrics::PAGE_MARGIN - 44, y, 44, 24);
        let gap = metrics::SPACE_2;
        let width = (size.w - 2 * metrics::PAGE_MARGIN - 4 * gap) / 5;
        let glass = core::array::from_fn(|i| Rect::new(metrics::PAGE_MARGIN + i as i32 * (width + gap), 252, width, 30));
        Self {
            swatches,
            cards,
            wall_prev,
            wall_next,
            glass,
            motion_toggle: toggle(296),
            light_toggle: toggle(14),
            icons_toggle: toggle(376),
            clock_toggle: toggle(408),
            slider: Rect::new(metrics::PAGE_MARGIN, 512, size.w - 2 * metrics::PAGE_MARGIN - 70, 20),
            page,
            picture,
        }
    }

    /// The picker index drawn in `slot` of this page, if the collection reaches it.
    fn style_at(&self, slot: usize) -> Option<usize> {
        let index = self.page * WALLPAPER_VISIBLE + slot;
        (index < choice_count(self.picture)).then_some(index)
    }

    /// The area a control occupies, for hit-testing and its focus ring.
    fn rect_of(&self, target: Target) -> Rect {
        match target {
            Target::Light => self.light_toggle.outset(4),
            Target::Accent(i) => self.swatches[i],
            Target::Wallpaper(i) if i / WALLPAPER_VISIBLE == self.page => self.cards[i % WALLPAPER_VISIBLE],
            Target::Wallpaper(_) => Rect::new(0, 0, 0, 0),
            Target::WallpaperPrev => self.wall_prev,
            Target::WallpaperNext => self.wall_next,
            Target::Glass(i) => self.glass[i],
            Target::ReduceMotion => self.motion_toggle.outset(4),
            Target::DesktopIcons => self.icons_toggle.outset(4),
            Target::Clock24h => self.clock_toggle.outset(4),
            Target::Slider => grow_y(self.slider, 8),
        }
    }

    fn target_at(&self, p: Point) -> Option<Target> {
        if self.wall_prev.contains(p) {
            return Some(Target::WallpaperPrev);
        }
        if self.wall_next.contains(p) {
            return Some(Target::WallpaperNext);
        }
        for slot in 0..WALLPAPER_VISIBLE {
            if self.cards[slot].contains(p)
                && let Some(index) = self.style_at(slot)
            {
                return Some(Target::Wallpaper(index));
            }
        }
        Target::all(self.picture).filter(|target| !matches!(target, Target::Wallpaper(_))).find(|&target| self.rect_of(target).contains(p))
    }
}

/// `rect` extended by `d` pixels above and below (a more forgiving hit area).
fn grow_y(rect: Rect, d: i32) -> Rect {
    Rect::new(rect.x, rect.y - d, rect.w, rect.h + 2 * d)
}

pub struct SettingsApp {
    size: Size,
    hover: Option<Target>,
    /// The control the keyboard acts on, once the person has pressed Tab.
    focus: Option<Target>,
    dragging_slider: bool,
    /// Rendered wallpaper thumbnails, invalidated when the card size or accent
    /// changes. Re-rasterising every thumbnail on each repaint is wasted work.
    previews: [Option<Surface>; WallpaperStyle::ALL.len() + 1],
    preview_key: Option<(i32, i32, u32, bool, u64)>,
    /// Whether the strip currently includes the user picture.
    picture: bool,
    /// The page of the wallpaper strip the pointer is looking at.
    page: usize,
    /// The selection seen on the last paint, so an appearance change made
    /// elsewhere (the desktop menu) pages the strip back to it.
    shown_wallpaper: WallpaperStyle,
}

impl Default for SettingsApp {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsApp {
    pub fn new() -> Self {
        Self {
            size: AppKind::Settings.default_size(),
            hover: None,
            focus: None,
            dragging_slider: false,
            previews: core::array::from_fn(|_| None),
            preview_key: None,
            picture: false,
            page: 0,
            shown_wallpaper: WallpaperStyle::Forest,
        }
    }

    /// Turns the strip by `step` pages, wrapping, and focuses its first card.
    fn turn_page(&mut self, step: i32, picture: bool) {
        self.page = (self.page as i32 + step).rem_euclid(wallpaper_pages(picture) as i32) as usize;
        self.focus = Some(Target::Wallpaper(self.page * WALLPAPER_VISIBLE));
    }

    /// Brings the page holding `target` into view.
    fn reveal(&mut self, target: Target, picture: bool) {
        if let Target::Wallpaper(mut index) = target {
            // A card on a page that no longer exists (the picture went away)
            // lands on the last real entry instead of an empty page.
            index = index.min(choice_count(picture).saturating_sub(1));
            self.page = index / WALLPAPER_VISIBLE;
        }
    }

    fn set_slider(&self, x: i32, ctx: &mut AppCtx) {
        let layout = Layout::new(self.size, self.page, self.picture);
        let (lo, hi) = POINTER_SPEED_RANGE;
        let t = (x - layout.slider.x).clamp(0, layout.slider.w) as i64;
        let value = lo + (t * (hi - lo) as i64 / layout.slider.w as i64) as i32;
        if value != ctx.settings.pointer_speed {
            ctx.settings.pointer_speed = value;
        }
    }

    fn activate(&mut self, target: Target, x: i32, ctx: &mut AppCtx) {
        match target {
            Target::Light => ctx.settings.light = !ctx.settings.light,
            Target::Accent(i) => ctx.settings.accent = i,
            Target::Wallpaper(i) => {
                ctx.settings.wallpaper = match choice_at(i, self.picture) {
                    Some(WallpaperChoice::Builtin(style)) => style,
                    Some(WallpaperChoice::Picture) => WallpaperStyle::Picture,
                    None => ctx.settings.wallpaper,
                };
            }
            Target::WallpaperPrev => self.turn_page(-1, self.picture),
            Target::WallpaperNext => self.turn_page(1, self.picture),
            Target::Glass(i) => ctx.settings.glass = GlassQuality::ALL[i],
            Target::DesktopIcons => ctx.settings.show_desktop_icons = !ctx.settings.show_desktop_icons,
            Target::Clock24h => ctx.settings.clock_24h = !ctx.settings.clock_24h,
            Target::ReduceMotion => ctx.settings.reduce_motion = !ctx.settings.reduce_motion,
            Target::Slider => {
                self.dragging_slider = true;
                self.set_slider(x, ctx);
            }
        }
    }

    fn pointer(&mut self, ev: PointerEvent, ctx: &mut AppCtx) {
        let p = Point::new(ev.x, ev.y);
        self.picture = picture_exists(ctx.settings.wallpaper);
        let layout = Layout::new(self.size, self.page, self.picture);
        match ev.kind {
            PointerKind::Move => {
                if self.dragging_slider && ev.buttons.left() {
                    self.set_slider(p.x, ctx);
                }
                let hover = layout.target_at(p);
                if hover != self.hover {
                    self.hover = hover;
                    ctx.invalidate();
                }
            }
            PointerKind::ButtonDown(Button::Left) => {
                if let Some(target) = layout.target_at(p) {
                    self.focus = Some(target);
                    self.activate(target, p.x, ctx);
                }
                ctx.invalidate();
            }
            PointerKind::ButtonUp(Button::Left) => {
                self.dragging_slider = false;
                ctx.invalidate();
            }
            _ => {}
        }
    }

    fn key(&mut self, key: Key, modifiers: Modifiers, ctx: &mut AppCtx) {
        self.picture = picture_exists(ctx.settings.wallpaper);
        let all: alloc::vec::Vec<Target> = Target::all(self.picture).collect();
        let at = self.focus.and_then(|focus| all.iter().position(|&t| t == focus));
        match key {
            Key::Tab => {
                let next = match (at, modifiers.contains(Modifiers::SHIFT)) {
                    (None, false) => 0,
                    (None, true) => all.len() - 1,
                    (Some(i), false) => (i + 1) % all.len(),
                    (Some(i), true) => (i + all.len() - 1) % all.len(),
                };
                self.focus = Some(all[next]);
                self.reveal(all[next], self.picture);
            }
            Key::Space | Key::Enter => {
                if let Some(focus) = self.focus
                    && focus != Target::Slider
                {
                    self.activate(focus, 0, ctx);
                }
            }
            Key::Left | Key::Right => {
                let step = if key == Key::Left { -1 } else { 1 };
                match self.focus {
                    Some(Target::Slider) | None => {
                        let (lo, hi) = POINTER_SPEED_RANGE;
                        ctx.settings.pointer_speed = (ctx.settings.pointer_speed + step).clamp(lo, hi);
                    }
                    Some(focus) => {
                        if let Some(next) = focus.neighbor(step, self.picture) {
                            self.focus = Some(next);
                            self.reveal(next, self.picture);
                            self.activate(next, 0, ctx);
                        }
                    }
                }
            }
            _ => return,
        }
        ctx.invalidate();
    }
}

impl App for SettingsApp {
    fn kind(&self) -> AppKind {
        AppKind::Settings
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match *event {
            AppEvent::Pointer(ev) => self.pointer(ev, ctx),
            AppEvent::PointerLeft => {
                if self.hover.take().is_some() {
                    ctx.invalidate();
                }
            }
            AppEvent::Resized(size) => {
                self.size = size;
                ctx.invalidate();
            }
            AppEvent::Key(key) if key.pressed => self.key(key.key, key.modifiers, ctx),
            _ => {}
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        self.size = canvas.size();
        self.picture = picture_exists(ctx.settings.wallpaper);
        if self.shown_wallpaper != ctx.settings.wallpaper {
            self.shown_wallpaper = ctx.settings.wallpaper;
            self.page = choice_index(ctx.settings.wallpaper) / WALLPAPER_VISIBLE;
            // Selecting a visible card keeps keyboard focus on it. Only a card
            // left behind on another page loses focus, rather than drawing its
            // ring at the origin.
            if let Some(Target::Wallpaper(index)) = self.focus
                && index / WALLPAPER_VISIBLE != self.page
            {
                self.focus = None;
            }
        }
        let layout = Layout::new(self.size, self.page, self.picture);
        let theme = ctx.theme;
        let settings = ctx.settings;
        canvas.clear(palette::surface());

        // Appearance.
        canvas.draw_text(Fonts::TITLE, Point::new(metrics::PAGE_MARGIN, 16), "Appearance", palette::text());
        canvas.draw_text_in(
            Fonts::BODY,
            Rect::new(layout.light_toggle.x - 132, layout.light_toggle.y, 120, layout.light_toggle.h),
            Align::Right,
            "Light appearance",
            palette::text(),
        );
        widgets::toggle(canvas, layout.light_toggle, settings.light, self.hover == Some(Target::Light), theme);
        canvas.draw_text(Fonts::LABEL, Point::new(metrics::PAGE_MARGIN, Layout::ACCENT_LABEL), "Accent color", palette::text_dim());
        for (i, (name, rgb)) in ACCENT_PRESETS.iter().enumerate() {
            let selected = settings.accent == i;
            widgets::swatch(canvas, layout.swatches[i], Theme::from_rgb(*rgb).accent, selected, self.hover == Some(Target::Accent(i)));
            if selected {
                canvas.draw_text(Fonts::SMALL, Point::new(metrics::PAGE_MARGIN + 7 * 46 + 8, 84), name, palette::text());
            }
        }

        canvas.draw_text(Fonts::LABEL, Point::new(metrics::PAGE_MARGIN, Layout::WALLPAPER_LABEL), "Wallpaper", palette::text_dim());
        let pages = wallpaper_pages(self.picture);
        let descriptor =
            if pages > 1 { format!("{} of {} · follows your accent", self.page + 1, pages) } else { String::from("follows your accent") };
        let descriptor_w = Fonts::CAPTION.text_width(&descriptor);
        canvas.draw_text(
            Fonts::CAPTION,
            Point::new(self.size.w - metrics::PAGE_MARGIN - descriptor_w, Layout::WALLPAPER_LABEL + 3),
            &descriptor,
            palette::text_faint(),
        );
        let card = layout.cards[0];
        let preview = Rect::new(card.x, card.y, card.w, card.h - 24);
        let picture_size = crate::fs::with(|fs| fs.metadata(crate::ui::wallpaper::PICTURE_PATH)).map_or(0, |meta| meta.size);
        let key = (preview.w, preview.h, theme.accent.0, self.picture, picture_size);
        if self.preview_key != Some(key) {
            for (i, style) in WallpaperStyle::ALL.into_iter().enumerate() {
                self.previews[i] = Some(crate::ui::wallpaper::render(preview.size(), style, theme, 0));
            }
            self.previews[PICTURE_CHOICE] = if self.picture {
                crate::fs::with(|fs| fs.read_file(crate::ui::wallpaper::PICTURE_PATH))
                    .ok()
                    .and_then(|bytes| crate::ui::wallpaper::render_picture(preview.size(), &bytes).ok().map(|(surface, _, _)| surface))
            } else {
                None
            };
            self.preview_key = Some(key);
        }
        for (slot, card) in layout.cards.into_iter().enumerate() {
            let Some(index) = layout.style_at(slot) else { continue };
            let Some(choice) = choice_at(index, self.picture) else { continue };
            let (label, selected) = match choice {
                WallpaperChoice::Builtin(style) => (style.name(), settings.wallpaper == style),
                WallpaperChoice::Picture => (PICTURE_LABEL, settings.wallpaper == WallpaperStyle::Picture),
            };
            let preview = Rect::new(card.x, card.y, card.w, card.h - 24);
            if let Some(image) = &self.previews[index] {
                canvas.blit_opaque(image, image.bounds(), preview.origin());
            }
            let border = if selected {
                theme.accent
            } else if self.hover == Some(Target::Wallpaper(index)) {
                palette::border_strong()
            } else {
                palette::border()
            };
            canvas.stroke_rounded_rect(preview, metrics::RADIUS_MD, if selected { 2 } else { 1 }, border);
            canvas.draw_text_in(
                Fonts::BODY,
                Rect::new(card.x, card.bottom() - 22, card.w, 22),
                Align::Center,
                label,
                if selected { palette::text() } else { palette::text_dim() },
            );
        }
        if pages > 1 {
            for (rect, target, right) in [(layout.wall_prev, Target::WallpaperPrev, false), (layout.wall_next, Target::WallpaperNext, true)]
            {
                let hovered = self.hover == Some(target);
                if hovered {
                    canvas.fill_rounded_rect(rect, metrics::RADIUS_MD, palette::surface_pressed());
                }
                let (cx, cy) = (rect.x + rect.w / 2, rect.y + rect.h / 2);
                let tip = if right { 3 } else { -3 };
                let points = [(cx - tip, cy - 8), (cx + tip, cy), (cx - tip, cy + 8)];
                canvas.fill_polygon(&points, if hovered { palette::text() } else { palette::text_dim() });
            }
        }

        canvas.draw_text(Fonts::LABEL, Point::new(metrics::PAGE_MARGIN, Layout::GLASS_LABEL), "Transparency", palette::text_dim());
        let hint = "Off makes windows solid, which is easier to read.";
        let hint_w = Fonts::SMALL.text_width(hint);
        canvas.draw_text(
            Fonts::SMALL,
            Point::new(self.size.w - metrics::PAGE_MARGIN - hint_w, Layout::GLASS_LABEL + 2),
            hint,
            palette::text_faint(),
        );
        for (i, quality) in GlassQuality::ALL.into_iter().enumerate() {
            let rect = layout.glass[i];
            let selected = settings.glass == quality;
            let hover = self.hover == Some(Target::Glass(i));
            let kind = if selected { widgets::ButtonKind::Primary } else { widgets::ButtonKind::Normal };
            widgets::button(canvas, rect, quality.label(), kind, widgets::Interaction::new(hover, false), theme);
        }
        self.toggle_row(canvas, &layout, theme, Target::ReduceMotion, "Reduce animations", settings.reduce_motion);

        // Desktop.
        canvas.hline(metrics::PAGE_MARGIN, Layout::DESKTOP_HEADING - 8, self.size.w - 2 * metrics::PAGE_MARGIN, palette::border());
        canvas.draw_text(Fonts::SECTION, Point::new(metrics::PAGE_MARGIN, Layout::DESKTOP_HEADING), "Desktop", palette::text());
        self.toggle_row(canvas, &layout, theme, Target::DesktopIcons, "Show icons on the desktop", settings.show_desktop_icons);
        self.toggle_row(canvas, &layout, theme, Target::Clock24h, "Show time in 24-hour format", settings.clock_24h);

        // Mouse.
        canvas.hline(metrics::PAGE_MARGIN, Layout::MOUSE_HEADING - 8, self.size.w - 2 * metrics::PAGE_MARGIN, palette::border());
        canvas.draw_text(Fonts::SECTION, Point::new(metrics::PAGE_MARGIN, Layout::MOUSE_HEADING), "Mouse", palette::text());
        canvas.draw_text(Fonts::LABEL, Point::new(metrics::PAGE_MARGIN, Layout::MOUSE_HEADING + 30), "Pointer speed", palette::text_dim());
        let (lo, hi) = POINTER_SPEED_RANGE;
        let slider = layout.slider;
        let track = Rect::new(slider.x, slider.y + slider.h / 2 - 3, slider.w, 6);
        canvas.fill_rounded_rect(track, metrics::RADIUS_XS, palette::surface_pressed());
        let t = (settings.pointer_speed - lo) as i64 * slider.w as i64 / (hi - lo) as i64;
        canvas.fill_rounded_rect(Rect::new(track.x, track.y, t as i32, track.h), metrics::RADIUS_XS, theme.accent);
        let hot = self.hover == Some(Target::Slider) || self.dragging_slider;
        canvas.fill_circle(slider.x + t as i32, slider.y + slider.h / 2, if hot { 10 } else { 9 }, Color::WHITE);
        canvas.fill_circle(slider.x + t as i32, slider.y + slider.h / 2, 5, theme.accent);
        let speed = settings.pointer_speed;
        let label: String = format!("{}.{}×", speed / 16, speed % 16 * 10 / 16);
        canvas.draw_text_in(
            Fonts::LABEL,
            Rect::new(slider.right() + metrics::SPACE_3, slider.y, 56, slider.h),
            Align::Right,
            &label,
            palette::text(),
        );

        // The keyboard focus ring, drawn last so nothing covers it.
        if let Some(focus) = self.focus {
            let rect = layout.rect_of(focus);
            let radius = match focus {
                Target::Accent(_) => rect.w / 2,
                Target::Light | Target::Slider | Target::ReduceMotion | Target::DesktopIcons | Target::Clock24h => metrics::RADIUS_SM,
                Target::Wallpaper(_) | Target::WallpaperPrev | Target::WallpaperNext | Target::Glass(_) => metrics::RADIUS_MD,
            };
            widgets::focus_ring(canvas, rect, radius, theme);
        }

        // Say what is true of this boot: /home is only kept when the data disk
        // mounted. Ask about the mount, not the config file, which does not
        // exist until the first change is saved.
        let kept = crate::fs::with(|v| v.space("/home")).is_ok_and(|space| space.persistent);
        let (text, color) = if kept {
            ("Changes take effect immediately and are saved automatically.", palette::text_faint())
        } else {
            ("Changes take effect immediately but won't be kept after a restart (no data disk).", palette::text_dim())
        };
        canvas.draw_text(Fonts::SMALL, Point::new(metrics::PAGE_MARGIN, self.size.h - 26), text, color);
    }
}

impl SettingsApp {
    /// A label on the left and a switch on the right.
    fn toggle_row(&self, canvas: &mut Canvas, layout: &Layout, theme: &Theme, target: Target, label: &str, on: bool) {
        let rect = match target {
            Target::ReduceMotion => layout.motion_toggle,
            Target::DesktopIcons => layout.icons_toggle,
            _ => layout.clock_toggle,
        };
        canvas.draw_text_in(
            Fonts::BODY,
            Rect::new(metrics::PAGE_MARGIN, rect.y, rect.x - metrics::PAGE_MARGIN, rect.h),
            Align::Left,
            label,
            palette::text(),
        );
        widgets::toggle(canvas, rect, on, self.hover == Some(target), theme);
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::*;

    #[test]
    fn tab_order_visits_every_control_once_in_reading_order() {
        let all: Vec<Target> = Target::all(true).collect();
        assert_eq!(all.len(), ACCENT_PRESETS.len() + WallpaperStyle::ALL.len() + 1 + GlassQuality::ALL.len() + 5);
        assert_eq!(all[0], Target::Light);
        assert_eq!(all[1 + ACCENT_PRESETS.len() + WallpaperStyle::ALL.len()], Target::Wallpaper(PICTURE_CHOICE));
        assert_eq!(all[1 + ACCENT_PRESETS.len() + WallpaperStyle::ALL.len() + 1 + GlassQuality::ALL.len()], Target::ReduceMotion);
        assert_eq!(all.last(), Some(&Target::Slider));
        for (i, target) in all.iter().enumerate() {
            assert!(!all[i + 1..].contains(target), "{target:?} appears twice");
        }
        let without: Vec<Target> = Target::all(false).collect();
        assert_eq!(without.len(), all.len() - 1);
        assert!(!without.contains(&Target::Wallpaper(PICTURE_CHOICE)));
    }

    #[test]
    fn arrow_keys_move_within_a_group_and_stop_at_its_ends() {
        assert_eq!(Target::Accent(0).neighbor(-1, false), Some(Target::Accent(0)));
        assert_eq!(Target::Accent(3).neighbor(1, false), Some(Target::Accent(4)));
        assert_eq!(Target::Wallpaper(1).neighbor(1, false), Some(Target::Wallpaper(2)));
        assert_eq!(Target::Wallpaper(8).neighbor(1, false), Some(Target::Wallpaper(8)));
        assert_eq!(Target::Wallpaper(8).neighbor(1, true), Some(Target::Wallpaper(9)));
        assert_eq!(Target::Wallpaper(9).neighbor(1, true), Some(Target::Wallpaper(9)));
        assert_eq!(Target::Wallpaper(0).neighbor(-1, false), Some(Target::Wallpaper(0)));
        assert_eq!(Target::WallpaperPrev.neighbor(1, false), None);
        assert_eq!(Target::WallpaperNext.neighbor(-1, false), None);
        assert_eq!(Target::Glass(4).neighbor(1, false), Some(Target::Glass(4)));
        assert_eq!(Target::ReduceMotion.neighbor(1, false), None);
        assert_eq!(Target::Slider.neighbor(-1, false), None);
    }

    #[test]
    fn controls_do_not_overlap_and_fit_the_smallest_window() {
        for size in [Size::new(560, 560), AppKind::Settings.default_size(), Size::new(1200, 900)] {
            for picture in [false, true] {
                for page in 0..wallpaper_pages(picture) {
                    let layout = Layout::new(size, page, picture);
                    let mut all: Vec<Target> = Target::all(picture)
                        .filter(|target| !matches!(target, Target::Wallpaper(i) if i / WALLPAPER_VISIBLE != page))
                        .collect();
                    all.push(Target::WallpaperPrev);
                    all.push(Target::WallpaperNext);
                    for (i, a) in all.iter().enumerate() {
                        let rect = layout.rect_of(*a);
                        assert!(
                            rect.x >= 0 && rect.right() <= size.w && rect.y >= 0 && rect.bottom() <= size.h - 20,
                            "{a:?} {rect:?} in {size:?}"
                        );
                        for b in &all[i + 1..] {
                            assert!(!rect.intersects(&layout.rect_of(*b)), "{a:?} overlaps {b:?} in {size:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_wallpaper_is_on_exactly_one_page() {
        for (index, _) in WallpaperStyle::ALL.iter().enumerate() {
            let page = index / WALLPAPER_VISIBLE;
            assert!(page < wallpaper_pages(false));
            assert_eq!(Layout::new(AppKind::Settings.default_size(), page, false).style_at(index % WALLPAPER_VISIBLE), Some(index));
        }
        assert_eq!(wallpaper_pages(false), 2);
        assert_eq!(wallpaper_pages(true), 2, "the tenth entry still fits two pages of five");
        let with_picture = Layout::new(AppKind::Settings.default_size(), 1, true);
        assert_eq!(with_picture.style_at(WALLPAPER_VISIBLE - 1), Some(PICTURE_CHOICE));
    }

    #[test]
    fn user_picture_is_a_tenth_entry_only_when_present() {
        assert_eq!(choice_count(false), WallpaperStyle::ALL.len());
        assert_eq!(choice_count(true), WallpaperStyle::ALL.len() + 1);
        assert_eq!(choice_at(PICTURE_CHOICE, false), None);
        assert_eq!(choice_at(PICTURE_CHOICE, true), Some(WallpaperChoice::Picture));
        assert_eq!(choice_at(0, true), Some(WallpaperChoice::Builtin(WallpaperStyle::Forest)));
        assert_eq!(choice_index(WallpaperStyle::Picture), PICTURE_CHOICE);
        assert_eq!(choice_index(WallpaperStyle::Midnight), 2);
        assert_eq!(PICTURE_LABEL, "Your picture");
    }

    #[test]
    fn the_strip_chevrons_and_cards_hit_test_to_the_visible_page() {
        let size = AppKind::Settings.default_size();
        let center = |rect: Rect| Point::new(rect.x + rect.w / 2, rect.y + rect.h / 2);
        let first = Layout::new(size, 0, false);
        assert_eq!(first.target_at(center(first.wall_next)), Some(Target::WallpaperNext));
        assert_eq!(first.target_at(center(first.wall_prev)), Some(Target::WallpaperPrev));
        assert_eq!(first.target_at(center(first.cards[2])), Some(Target::Wallpaper(2)));
        let second = Layout::new(size, 1, false);
        assert_eq!(second.target_at(center(second.cards[0])), Some(Target::Wallpaper(WALLPAPER_VISIBLE)));
        // Without a user picture the last page holds four cards; its empty slot
        // is not a control.
        assert_eq!(second.target_at(center(second.cards[WALLPAPER_VISIBLE - 1])), None);
        let with_picture = Layout::new(size, 1, true);
        assert_eq!(with_picture.target_at(center(with_picture.cards[WALLPAPER_VISIBLE - 1])), Some(Target::Wallpaper(PICTURE_CHOICE)));
    }
}
