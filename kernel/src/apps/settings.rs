//! Tiger Settings: accent colour, wallpaper, desktop options and pointer speed.
//!
//! Every control changes the live [`Settings`]; the desktop notices the change,
//! re-renders what depends on it and stores the result in the user's home.

use alloc::format;
use alloc::string::String;

use tiger_gfx::canvas::{Canvas, Paint, Surface};
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect, Size};
use tiger_input::{Button, Key, PointerEvent, PointerKind};

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::desktop::settings::{CONFIG_PATH, GlassQuality, POINTER_SPEED_RANGE};
use crate::ui::theme::{ACCENT_PRESETS, Fonts, palette};
use crate::ui::wallpaper::WallpaperStyle;
use crate::ui::widgets;

const MARGIN: i32 = 28;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Accent(usize),
    Wallpaper(usize),
    DesktopIcons,
    Clock24h,
    ReduceMotion,
    Glass(usize),
    Slider,
}

struct Layout {
    swatches: [Rect; 7],
    cards: [Rect; 3],
    icons_toggle: Rect,
    clock_toggle: Rect,
    motion_toggle: Rect,
    slider: Rect,
    glass: [Rect; 5],
}

impl Layout {
    fn new(size: Size) -> Self {
        let swatches = core::array::from_fn(|i| Rect::new(MARGIN + i as i32 * 46, 84, 38, 38));
        let card_w = ((size.w - 2 * MARGIN - 24) / 3).clamp(100, 170);
        let cards = core::array::from_fn(|i| Rect::new(MARGIN + i as i32 * (card_w + 12), 160, card_w, 82));
        let toggle = |y| Rect::new(size.w - MARGIN - 44, y, 44, 24);
        Self {
            swatches,
            cards,
            icons_toggle: toggle(292),
            clock_toggle: toggle(332),
            motion_toggle: toggle(372),
            slider: Rect::new(MARGIN, 448, size.w - 2 * MARGIN - 70, 20),
            glass: {
                let gap = 8;
                let width = (size.w - 2 * MARGIN - 4 * gap) / 5;
                core::array::from_fn(|i| Rect::new(MARGIN + i as i32 * (width + gap), 528, width, 32))
            },
        }
    }

    fn target_at(&self, p: Point) -> Option<Target> {
        self.swatches
            .iter()
            .position(|r| r.contains(p))
            .map(Target::Accent)
            .or_else(|| self.cards.iter().position(|r| r.contains(p)).map(Target::Wallpaper))
            .or_else(|| self.icons_toggle.outset(4).contains(p).then_some(Target::DesktopIcons))
            .or_else(|| self.clock_toggle.outset(4).contains(p).then_some(Target::Clock24h))
            .or_else(|| self.motion_toggle.outset(4).contains(p).then_some(Target::ReduceMotion))
            .or_else(|| self.glass.iter().position(|r| r.contains(p)).map(Target::Glass))
            .or_else(|| grow_y(self.slider, 8).contains(p).then_some(Target::Slider))
    }
}

/// `rect` extended by `d` pixels above and below (a more forgiving hit area).
fn grow_y(rect: Rect, d: i32) -> Rect {
    Rect::new(rect.x, rect.y - d, rect.w, rect.h + 2 * d)
}

pub struct SettingsApp {
    size: Size,
    hover: Option<Target>,
    dragging_slider: bool,
    coast_preview: Option<Surface>,
}

impl Default for SettingsApp {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsApp {
    pub fn new() -> Self {
        Self { size: AppKind::Settings.default_size(), hover: None, dragging_slider: false, coast_preview: None }
    }

    fn set_slider(&self, x: i32, ctx: &mut AppCtx) {
        let layout = Layout::new(self.size);
        let (lo, hi) = POINTER_SPEED_RANGE;
        let t = (x - layout.slider.x).clamp(0, layout.slider.w) as i64;
        let value = lo + (t * (hi - lo) as i64 / layout.slider.w as i64) as i32;
        if value != ctx.settings.pointer_speed {
            ctx.settings.pointer_speed = value;
        }
    }

    fn activate(&mut self, target: Target, x: i32, ctx: &mut AppCtx) {
        match target {
            Target::Accent(i) => ctx.settings.accent = i,
            Target::Wallpaper(i) => ctx.settings.wallpaper = WallpaperStyle::ALL[i],
            Target::DesktopIcons => ctx.settings.show_desktop_icons = !ctx.settings.show_desktop_icons,
            Target::Clock24h => ctx.settings.clock_24h = !ctx.settings.clock_24h,
            Target::ReduceMotion => ctx.settings.reduce_motion = !ctx.settings.reduce_motion,
            Target::Glass(i) => ctx.settings.glass = GlassQuality::ALL[i],
            Target::Slider => {
                self.dragging_slider = true;
                self.set_slider(x, ctx);
            }
        }
    }

    fn pointer(&mut self, ev: PointerEvent, ctx: &mut AppCtx) {
        let p = Point::new(ev.x, ev.y);
        let layout = Layout::new(self.size);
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
            AppEvent::Key(key) if key.pressed => {
                // Keyboard control of the pointer-speed slider.
                let step = match key.key {
                    Key::Left => -1,
                    Key::Right => 1,
                    _ => 0,
                };
                if step != 0 {
                    let (lo, hi) = POINTER_SPEED_RANGE;
                    ctx.settings.pointer_speed = (ctx.settings.pointer_speed + step).clamp(lo, hi);
                    ctx.invalidate();
                }
            }
            _ => {}
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        self.size = canvas.size();
        let layout = Layout::new(self.size);
        let theme = ctx.theme;
        let settings = ctx.settings;
        canvas.clear(palette::SURFACE);

        // Appearance.
        canvas.draw_text(Fonts::HEADING, Point::new(MARGIN, 18), "Appearance", palette::TEXT);
        canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(MARGIN, 58), "Accent colour", palette::TEXT_DIM);
        for (i, (name, rgb)) in ACCENT_PRESETS.iter().enumerate() {
            let selected = settings.accent == i;
            widgets::swatch(canvas, layout.swatches[i], Color::hex(*rgb), selected, self.hover == Some(Target::Accent(i)));
            if selected {
                canvas.draw_text(Fonts::SMALL, Point::new(MARGIN + 7 * 46 + 8, 94), name, palette::TEXT);
            }
        }

        canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(MARGIN, 134), "Wallpaper", palette::TEXT_DIM);
        for (i, style) in WallpaperStyle::ALL.into_iter().enumerate() {
            let card = layout.cards[i];
            let preview = Rect::new(card.x, card.y, card.w, card.h - 24);
            if style == WallpaperStyle::Graphite {
                if self.coast_preview.as_ref().is_none_or(|p| p.size() != preview.size()) {
                    self.coast_preview = Some(crate::ui::wallpaper::render(preview.size(), style, theme, 0));
                }
                if let Some(image) = &self.coast_preview {
                    canvas.blit_opaque(image, image.bounds(), preview.origin());
                }
            } else {
                let (top, bottom, glow, _) = style.colors(theme);
                canvas.fill_rounded_rect(preview, 8, Paint::Vertical(top, bottom));
                canvas.fill_circle(preview.x + preview.w * 3 / 4, preview.y + preview.h / 2, preview.h / 3, glow.with_alpha(70));
            }
            let selected = settings.wallpaper == style;
            let border = if selected {
                theme.accent
            } else if self.hover == Some(Target::Wallpaper(i)) {
                palette::BORDER_STRONG
            } else {
                palette::BORDER
            };
            canvas.stroke_rounded_rect(preview, 8, if selected { 2 } else { 1 }, border);
            canvas.draw_text_in(
                Fonts::BODY,
                Rect::new(card.x, card.bottom() - 22, card.w, 22),
                Align::Center,
                style.name(),
                if selected { palette::TEXT } else { palette::TEXT_DIM },
            );
        }

        // Desktop options.
        canvas.hline(MARGIN, 262, self.size.w - 2 * MARGIN, palette::BORDER);
        canvas.draw_text(Fonts::HEADING, Point::new(MARGIN, 270), "Desktop", palette::TEXT);
        for (rect, label, on, target) in [
            (layout.icons_toggle, "Show desktop shortcuts", settings.show_desktop_icons, Target::DesktopIcons),
            (layout.clock_toggle, "24-hour clock", settings.clock_24h, Target::Clock24h),
            (layout.motion_toggle, "Reduce motion (no animations)", settings.reduce_motion, Target::ReduceMotion),
        ] {
            canvas.draw_text_in(Fonts::BODY, Rect::new(MARGIN, rect.y, rect.x - MARGIN, rect.h), Align::Left, label, palette::TEXT);
            widgets::toggle(canvas, rect, on, self.hover == Some(target), theme);
        }

        // Pointer.
        canvas.hline(MARGIN, 416, self.size.w - 2 * MARGIN, palette::BORDER);
        canvas.draw_text(Fonts::HEADING, Point::new(MARGIN, 424), "Pointer", palette::TEXT);
        let (lo, hi) = POINTER_SPEED_RANGE;
        let slider = layout.slider;
        let track = Rect::new(slider.x, slider.y + slider.h / 2 - 3, slider.w, 6);
        canvas.fill_rounded_rect(track, 3, palette::SURFACE_PRESSED);
        let t = (settings.pointer_speed - lo) as i64 * slider.w as i64 / (hi - lo) as i64;
        canvas.fill_rounded_rect(Rect::new(track.x, track.y, t as i32, track.h), 3, theme.accent);
        let hot = self.hover == Some(Target::Slider) || self.dragging_slider;
        canvas.fill_circle(slider.x + t as i32, slider.y + slider.h / 2, if hot { 10 } else { 9 }, Color::WHITE);
        canvas.fill_circle(slider.x + t as i32, slider.y + slider.h / 2, 5, theme.accent);
        let speed = settings.pointer_speed;
        let label: String = format!("{}.{}×", speed / 16, speed % 16 * 10 / 16);
        canvas.draw_text_in(
            Fonts::BODY_MEDIUM,
            Rect::new(slider.right() + 12, slider.y, 56, slider.h),
            Align::Right,
            &label,
            palette::TEXT,
        );

        // Glass quality.
        canvas.hline(MARGIN, 484, self.size.w - 2 * MARGIN, palette::BORDER);
        canvas.draw_text(Fonts::HEADING, Point::new(MARGIN, 492), "Glass quality", palette::TEXT);
        canvas.draw_text(
            Fonts::SMALL,
            Point::new(MARGIN + 142, 499),
            "Opaque turns transparency off for maximum contrast.",
            palette::TEXT_FAINT,
        );
        for (i, quality) in GlassQuality::ALL.into_iter().enumerate() {
            let rect = layout.glass[i];
            let selected = settings.glass == quality;
            let hover = self.hover == Some(Target::Glass(i));
            let kind = if selected { widgets::ButtonKind::Primary } else { widgets::ButtonKind::Normal };
            widgets::button(canvas, rect, quality.name(), kind, widgets::Interaction::new(hover, false), theme);
        }

        // Say what is true of this boot: /home is only persistent when the data
        // disk mounted. Ask about the mount, not the config file, which does
        // not exist until the first change is saved.
        let storage = if crate::fs::with(|v| v.space("/home")).is_ok_and(|space| space.persistent) {
            "persistent disk"
        } else {
            "volatile this boot"
        };
        canvas.draw_text(
            Fonts::SMALL,
            Point::new(MARGIN, self.size.h - 26),
            &format!("Changes apply immediately and are saved to {CONFIG_PATH} ({storage})."),
            palette::TEXT_FAINT,
        );
    }
}
