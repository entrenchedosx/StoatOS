//! The launcher (start menu): application list and power actions.

use alloc::string::String;
use alloc::vec::Vec;

use tiger_gfx::canvas::{Canvas, Paint};
use tiger_gfx::color::Color;
use tiger_gfx::geom::{Point, Rect};
use tiger_gfx::shadow::BoxShadow;
use tiger_input::{Button, Key, KeyEvent, PointerEvent, PointerKind};

use crate::apps::AppKind;
use crate::ui::icons::{self, Glyph};
use crate::ui::theme::{Fonts, Theme, palette};
use crate::ui::widgets::{ButtonKind, Interaction, button, separator};

const WIDTH: i32 = 352;
const PADDING: i32 = 10;
const HEADER_H: i32 = 62;
const ROW_H: i32 = 52;
const FOOTER_H: i32 = 56;
const RADIUS: i32 = 14;
const SHADOW_BLUR: i32 = 24;

/// A clickable entry of the launcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    App(usize),
    Restart,
    Shutdown,
}

/// What activating the launcher did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Event consumed; nothing else to do.
    Consumed,
    /// Pointer press outside the menu: it closed. Not consumed, so the click
    /// still reaches whatever is underneath (except the launcher button).
    Dismissed,
    Launch(AppKind),
    TigerMc,
    Restart,
    Shutdown,
}

/// Optional independent userspace applications do not acquire a built-in app's
/// capabilities or kernel-hosted implementation merely by appearing here.
#[derive(Clone, Copy)]
enum Entry {
    Builtin(AppKind),
    TigerMc,
}
impl Entry {
    fn name(self) -> &'static str {
        match self {
            Self::Builtin(kind) => kind.name(),
            Self::TigerMc => "TigerMC",
        }
    }
    fn description(self) -> &'static str {
        match self {
            Self::Builtin(kind) => kind.description(),
            Self::TigerMc => "Native world viewer (partial port)",
        }
    }
    fn icon(self) -> crate::ui::icons::AppIcon {
        match self {
            Self::Builtin(kind) => kind.icon(),
            Self::TigerMc => crate::ui::icons::AppIcon::Files,
        }
    }
    fn outcome(self) -> Outcome {
        match self {
            Self::Builtin(kind) => Outcome::Launch(kind),
            Self::TigerMc => Outcome::TigerMc,
        }
    }
}

pub struct Launcher {
    open: bool,
    panel: Rect,
    hover: Option<Item>,
    selected: usize,
    shadow: BoxShadow,
    query: String,
    apps: Vec<Entry>,
    matches: Vec<Entry>,
}

impl Launcher {
    /// `anchor_top` is the y coordinate of the taskbar's top edge.
    pub fn new(anchor_top: i32, tigermc_installed: bool) -> Self {
        let mut apps: Vec<_> = AppKind::ALL.into_iter().map(Entry::Builtin).collect();
        if tigermc_installed {
            apps.push(Entry::TigerMc);
        }
        let height = PADDING + HEADER_H + apps.len() as i32 * ROW_H + FOOTER_H + PADDING;
        let panel = Rect::new(8, 38.min((anchor_top - height - 10).max(0)), WIDTH, height);
        Self {
            open: false,
            panel,
            hover: None,
            selected: 0,
            shadow: BoxShadow::new(WIDTH, height, SHADOW_BLUR),
            query: String::new(),
            matches: apps.clone(),
            apps,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The menu panel (without its shadow).
    pub fn panel(&self) -> Rect {
        self.panel
    }

    /// Screen area the open launcher can paint (panel + shadow).
    pub fn extent(&self) -> Rect {
        self.shadow.extent().translate(self.panel.x, self.panel.y + 8).union(&self.panel)
    }

    pub fn open(&mut self) {
        self.open = true;
        self.query.clear();
        self.matches = self.apps.clone();
        self.selected = 0;
        // The keyboard selection is shown as the highlighted row.
        self.hover = Some(Item::App(0));
    }

    pub fn close(&mut self) {
        self.open = false;
        self.hover = None;
    }

    /// Rectangle of the `index`-th application row.
    pub fn row_rect(&self, index: usize) -> Rect {
        Rect::new(self.panel.x + PADDING, self.panel.y + PADDING + HEADER_H + index as i32 * ROW_H, WIDTH - 2 * PADDING, ROW_H - 4)
    }

    fn footer(&self) -> Rect {
        Rect::new(self.panel.x + PADDING, self.panel.bottom() - PADDING - FOOTER_H + 8, WIDTH - 2 * PADDING, FOOTER_H - 8)
    }

    pub fn restart_rect(&self) -> Rect {
        let f = self.footer();
        Rect::new(f.x, f.y + 8, (f.w - 8) / 2, 34)
    }

    pub fn shutdown_rect(&self) -> Rect {
        let f = self.footer();
        let w = (f.w - 8) / 2;
        Rect::new(f.right() - w, f.y + 8, w, 34)
    }

    fn item_at(&self, p: Point) -> Option<Item> {
        (0..self.matches.len())
            .find(|&i| self.row_rect(i).contains(p))
            .map(Item::App)
            .or_else(|| self.restart_rect().contains(p).then_some(Item::Restart))
            .or_else(|| self.shutdown_rect().contains(p).then_some(Item::Shutdown))
    }

    fn item_rect(&self, item: Item) -> Rect {
        match item {
            Item::App(i) => self.row_rect(i),
            Item::Restart => self.restart_rect(),
            Item::Shutdown => self.shutdown_rect(),
        }
    }

    fn activate(&mut self, item: Item) -> Outcome {
        self.close();
        match item {
            Item::App(i) => self.matches.get(i).copied().map_or(Outcome::Consumed, Entry::outcome),
            Item::Restart => Outcome::Restart,
            Item::Shutdown => Outcome::Shutdown,
        }
    }

    /// Handles a pointer event while open. `damage` receives rectangles to repaint.
    pub fn handle_pointer(&mut self, ev: PointerEvent, damage: &mut impl FnMut(Rect)) -> Outcome {
        let p = Point::new(ev.x, ev.y);
        match ev.kind {
            PointerKind::Move => {
                let item = self.item_at(p);
                if item != self.hover {
                    for old in self.hover.into_iter().chain(item) {
                        damage(self.item_rect(old).outset(2));
                    }
                    self.hover = item;
                    if let Some(Item::App(i)) = item {
                        self.selected = i;
                    }
                }
                Outcome::Consumed
            }
            PointerKind::ButtonDown(Button::Left) => match self.item_at(p) {
                Some(item) => {
                    damage(self.extent());
                    self.activate(item)
                }
                None if self.panel.contains(p) => Outcome::Consumed,
                None => {
                    damage(self.extent());
                    self.close();
                    Outcome::Dismissed
                }
            },
            _ => Outcome::Consumed,
        }
    }

    /// Handles a key press while open.
    pub fn handle_key(&mut self, ev: KeyEvent, damage: &mut impl FnMut(Rect)) -> Outcome {
        if !ev.pressed {
            return Outcome::Consumed;
        }
        let count = self.matches.len();
        match ev.key {
            Key::Escape | Key::LeftMeta | Key::RightMeta => {
                damage(self.extent());
                self.close();
            }
            Key::Down => {
                if count == 0 {
                    return Outcome::Consumed;
                }
                self.selected = (self.selected + 1) % count;
                self.hover = Some(Item::App(self.selected));
                damage(self.panel);
            }
            Key::Up => {
                if count == 0 {
                    return Outcome::Consumed;
                }
                self.selected = (self.selected + count - 1) % count;
                self.hover = Some(Item::App(self.selected));
                damage(self.panel);
            }
            Key::Enter | Key::KeypadEnter => {
                if count == 0 {
                    return Outcome::Consumed;
                }
                damage(self.extent());
                return self.activate(Item::App(self.selected));
            }
            Key::Backspace => {
                if ev.modifiers.ctrl() {
                    self.query.clear();
                } else {
                    self.query.pop();
                }
                self.filter();
                damage(self.panel);
            }
            _ => {
                if let Some(ch) = ev.character
                    && !ch.is_control()
                    && self.query.len() + ch.len_utf8() <= 48
                {
                    self.query.push(ch);
                    self.filter();
                    damage(self.panel);
                }
            }
        }
        Outcome::Consumed
    }

    fn filter(&mut self) {
        let query = self.query.to_ascii_lowercase();
        self.matches = self
            .apps
            .iter()
            .copied()
            .filter(|kind| kind.name().to_ascii_lowercase().contains(&query) || kind.description().to_ascii_lowercase().contains(&query))
            .collect();
        self.selected = 0;
        self.hover = (!self.matches.is_empty()).then_some(Item::App(0));
        crate::log::info!("desktop", "launcher search \"{}\" matches={}", self.query, self.matches.len());
    }

    pub fn paint(&self, canvas: &mut Canvas, clip: Rect, theme: &Theme) {
        if !self.open || !self.extent().intersects(&clip) {
            return;
        }
        let mut c = canvas.clipped(clip);
        c.draw_shadow(&self.shadow, Point::new(self.panel.x, self.panel.y + 8), Color::rgba(0, 0, 0, 170), self.panel.inset(RADIUS));
        c.fill_rounded_rect(self.panel, RADIUS, Paint::Vertical(palette::SURFACE_RAISED, palette::SURFACE));
        c.stroke_rounded_rect(self.panel, RADIUS, 1, palette::BORDER_STRONG);

        // Header.
        let header = Rect::new(self.panel.x + PADDING, self.panel.y + PADDING, WIDTH - 2 * PADDING, HEADER_H - 6);
        icons::draw_logo(&mut c, Rect::new(header.x + 4, header.y + 8, 40, 40), theme);
        c.draw_text(Fonts::HEADING, Point::new(header.x + 56, header.y + 6), "Tiger Desktop", palette::TEXT);
        let hint = if self.query.is_empty() { "Type to search applications" } else { &self.query };
        c.draw_text(
            Fonts::SMALL,
            Point::new(header.x + 56, header.y + 32),
            hint,
            if self.query.is_empty() { palette::TEXT_DIM } else { theme.accent },
        );
        separator(&mut c, header.x, header.bottom() + 2, header.w);

        // Application rows.
        for (i, kind) in self.matches.iter().copied().enumerate() {
            let row = self.row_rect(i);
            if self.hover == Some(Item::App(i)) {
                c.fill_rounded_rect(row, 8, palette::SURFACE_HOVER);
                c.fill_rounded_rect(Rect::new(row.x, row.y + 10, 3, row.h - 20), 1, theme.accent);
            }
            icons::draw_app_icon(&mut c, kind.icon(), Rect::new(row.x + 10, row.y + (row.h - 36) / 2, 36, 36), theme);
            c.draw_text(Fonts::BODY_MEDIUM, Point::new(row.x + 58, row.y + 8), kind.name(), palette::TEXT);
            c.draw_text(Fonts::SMALL, Point::new(row.x + 58, row.y + 26), kind.description(), palette::TEXT_DIM);
        }
        if self.matches.is_empty() {
            let row = self.row_rect(0);
            c.draw_text(Fonts::BODY, Point::new(row.x + 12, row.y + 16), "No matching applications", palette::TEXT_DIM);
        }

        // Power actions.
        let footer = self.footer();
        separator(&mut c, footer.x, footer.y, footer.w);
        let restart = Interaction::new(self.hover == Some(Item::Restart), false);
        let shutdown = Interaction::new(self.hover == Some(Item::Shutdown), false);
        button(&mut c, self.restart_rect(), "Restart", ButtonKind::Normal, restart, theme);
        button(&mut c, self.shutdown_rect(), "Shut down", ButtonKind::Normal, shutdown, theme);
        let (r, s) = (self.restart_rect(), self.shutdown_rect());
        icons::draw_glyph(&mut c, Glyph::Restart, Rect::new(r.x + 12, r.y + 9, 16, 16), palette::TEXT_DIM, theme);
        icons::draw_glyph(&mut c, Glyph::Power, Rect::new(s.x + 12, s.y + 9, 16, 16), palette::DANGER, theme);
    }
}
