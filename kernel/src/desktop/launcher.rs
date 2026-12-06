//! The launcher (start menu): application list and power actions.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::color::Color;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect};
use stoat_gfx::shadow::BoxShadow;
use stoat_input::{Button, Key, KeyEvent, PointerEvent, PointerKind};
use stoat_util::dockpins::PinRecord;

use crate::apps::AppKind;
use stoat_gfx::spring::{ONE, lerp, to_alpha};

use crate::ui::glass::{self, Touch};
use crate::ui::icons::{self, Glyph};
use crate::ui::theme::{Fonts, Theme, elevation, metrics, palette, surfaces};
use crate::ui::widgets::{ButtonKind, Interaction, button, separator};

const WIDTH: i32 = 352;
const PADDING: i32 = metrics::OVERLAY_PAD;
const HEADER_H: i32 = 64;
const ROW_H: i32 = 39;
const FOOTER_H: i32 = 50;
const RADIUS: i32 = metrics::RADIUS_OVERLAY;
const SHADOW_BLUR: i32 = elevation::OVERLAY_SHADOW_BLUR;
/// Most application rows shown at once. Further entries scroll, so every
/// installed application remains reachable with the pointer alone.
const MAX_VISIBLE_ROWS: usize = 16;

/// A clickable entry of the launcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    App(usize),
    Restart,
    Shutdown,
}

/// What activating the launcher did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Event consumed; nothing else to do.
    Consumed,
    /// Pointer press outside the menu: it closed. Not consumed, so the click
    /// still reaches whatever is underneath (except the launcher button).
    Dismissed,
    Launch(AppKind),
    /// An installed third-party application, by id.
    LaunchInstalled(String),
    StoatMc,
    /// Pin or unpin an entry (Ctrl+P on the highlighted row).
    TogglePin(PinRecord),
    /// Right-click on an entry: the desktop shows its pin menu at the point.
    PinMenu(PinRecord, Point),
    Restart,
    Shutdown,
}

/// Optional independent userspace applications do not acquire a built-in app's
/// capabilities or kernel-hosted implementation merely by appearing here.
#[derive(Clone)]
enum Entry {
    Builtin(AppKind),
    StoatMc,
    Installed { id: String, name: String, description: String, icon: Option<Rc<stoat_pkg::icon::Icon>> },
}
impl Entry {
    fn name(&self) -> &str {
        match self {
            Self::Builtin(kind) => kind.name(),
            Self::StoatMc => "StoatMC",
            Self::Installed { name, .. } => name,
        }
    }
    fn description(&self) -> &str {
        match self {
            Self::Builtin(kind) => kind.description(),
            Self::StoatMc => "Minecraft-style world viewer",
            Self::Installed { description, .. } => description,
        }
    }
    fn icon(&self) -> crate::ui::icons::AppIcon {
        match self {
            Self::Builtin(kind) => kind.icon(),
            Self::StoatMc => crate::ui::icons::AppIcon::Game,
            Self::Installed { .. } => crate::ui::icons::AppIcon::Package,
        }
    }
    /// How the dock stores a pin for this entry (StoatMC cannot be pinned).
    fn record(&self) -> Option<PinRecord> {
        match self {
            Self::Builtin(kind) => Some(PinRecord::App(String::from(kind.name()))),
            Self::StoatMc => None,
            Self::Installed { id, .. } => Some(PinRecord::Installed(id.clone())),
        }
    }
    fn outcome(&self) -> Outcome {
        match self {
            Self::Builtin(kind) => Outcome::Launch(*kind),
            Self::StoatMc => Outcome::StoatMc,
            Self::Installed { id, .. } => Outcome::LaunchInstalled(id.clone()),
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
    /// Index of the first match painted in the list.
    scroll: usize,
    anchor_top: i32,
    /// Built-in entries; `apps` is these plus the installed applications.
    base: Vec<Entry>,
    /// What the dock currently has pinned, shown as a marker on the rows.
    pinned: Vec<PinRecord>,
    /// How far (Q16.16, `ONE` is finished) the panel is into growing out of the
    /// top bar button.
    progress: i32,
}

impl Launcher {
    /// `anchor_top` is the y coordinate of the taskbar's top edge.
    pub fn new(anchor_top: i32, stoatmc_installed: bool) -> Self {
        let mut apps: Vec<_> = AppKind::ALL.into_iter().map(Entry::Builtin).collect();
        if stoatmc_installed {
            apps.push(Entry::StoatMc);
        }
        let mut launcher = Self {
            open: false,
            panel: Rect::new(0, 0, WIDTH, 0),
            hover: None,
            selected: 0,
            shadow: BoxShadow::new(WIDTH, 1, SHADOW_BLUR),
            query: String::new(),
            matches: apps.clone(),
            scroll: 0,
            base: apps.clone(),
            apps,
            anchor_top,
            pinned: Vec::new(),
            progress: ONE,
        };
        launcher.resize();
        launcher
    }

    /// Replaces the installed-application entries and resizes the panel. Called
    /// when the launcher opens, so a package installed a moment ago is listed.
    pub fn set_installed(&mut self, installed: Vec<(String, String, String, Option<stoat_pkg::icon::Icon>)>) {
        // A package-backed built-in and its installed copy are one application.
        // Showing both would make an installed package look like a duplicate,
        // and clicking the stale built-in row would produce a misleading
        // "not installed" error. The installed row is the live one.
        let ids: Vec<&str> = installed.iter().map(|(id, ..)| id.as_str()).collect();
        let mut apps: Vec<Entry> = self
            .base
            .iter()
            .filter(|entry| match entry {
                Entry::Builtin(kind) => kind.package_id().is_none_or(|id| !ids.contains(&id)),
                _ => true,
            })
            .cloned()
            .collect();
        let names: Vec<String> = installed.iter().map(|(_, name, ..)| name.clone()).collect();
        for (id, name, description, icon) in installed {
            apps.push(Entry::Installed { id, name, description, icon: icon.map(Rc::new) });
        }
        self.apps = apps;
        self.matches = self.apps.clone();
        crate::log::info!(
            "desktop",
            "launcher installed entries: {}",
            if names.is_empty() { String::from("none") } else { names.join(", ") }
        );
        self.resize();
    }

    /// How many rows fit between the header and the power actions on this
    /// screen. The panel never grows into the taskbar.
    fn capacity(&self) -> usize {
        let available = self.anchor_top - 48 - 2 * PADDING - HEADER_H - FOOTER_H;
        (available / ROW_H).clamp(3, MAX_VISIBLE_ROWS as i32) as usize
    }

    /// Rows that have something to draw: the matches, capped by the panel. An
    /// empty search still reserves one row for its explanation.
    fn visible_rows(&self) -> usize {
        self.matches.len().min(self.capacity()).max(1)
    }

    fn resize(&mut self) {
        let rows = self.visible_rows();
        self.scroll = self.scroll.min(self.matches.len().saturating_sub(rows));
        let height = PADDING + HEADER_H + rows as i32 * ROW_H + FOOTER_H + PADDING;
        self.panel = Rect::new(8, 38.min((self.anchor_top - height - 10).max(0)), WIDTH, height);
        self.shadow = BoxShadow::new(WIDTH, height, SHADOW_BLUR);
    }

    /// Moves the list just enough that the selected row is visible.
    fn ensure_visible(&mut self) {
        let rows = self.visible_rows();
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + rows {
            self.scroll = self.selected + 1 - rows;
        }
        self.scroll = self.scroll.min(self.matches.len().saturating_sub(rows));
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Sets how far the panel is into opening (the shell drives this from a spring).
    pub fn set_progress(&mut self, progress: i32) {
        self.progress = progress;
    }

    /// Tells the launcher what is pinned so rows can show it.
    pub fn set_pinned(&mut self, pinned: Vec<PinRecord>) {
        self.pinned = pinned;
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
        self.scroll = 0;
        self.selected = 0;
        // The keyboard selection is shown as the highlighted row.
        self.hover = (!self.matches.is_empty()).then_some(Item::App(0));
        self.resize();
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
        (0..self.visible_rows())
            .find(|&row| self.row_rect(row).contains(p))
            .and_then(|row| self.matches.get(self.scroll + row).map(|_| Item::App(self.scroll + row)))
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
            Item::App(i) => self.matches.get(i).map_or(Outcome::Consumed, Entry::outcome),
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
            PointerKind::ButtonDown(Button::Right) => match self.item_at(p) {
                Some(Item::App(i)) => match self.matches.get(i).and_then(Entry::record) {
                    Some(record) => Outcome::PinMenu(record, p),
                    None => Outcome::Consumed,
                },
                _ => Outcome::Consumed,
            },
            PointerKind::Scroll(notches) => {
                let rows = self.visible_rows();
                let max = self.matches.len().saturating_sub(rows);
                let next = (self.scroll as isize - notches as isize).clamp(0, max as isize) as usize;
                if next != self.scroll {
                    self.scroll = next;
                    self.hover = None;
                    damage(self.panel);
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
                self.ensure_visible();
                damage(self.panel);
            }
            Key::Up => {
                if count == 0 {
                    return Outcome::Consumed;
                }
                self.selected = (self.selected + count - 1) % count;
                self.hover = Some(Item::App(self.selected));
                self.ensure_visible();
                damage(self.panel);
            }
            Key::PageDown | Key::PageUp => {
                if count == 0 {
                    return Outcome::Consumed;
                }
                let page = self.visible_rows().saturating_sub(1).max(1);
                let step = page.min(count);
                self.selected =
                    if ev.key == Key::PageDown { (self.selected + step).min(count - 1) } else { self.selected.saturating_sub(step) };
                self.hover = Some(Item::App(self.selected));
                self.ensure_visible();
                damage(self.panel);
            }
            Key::Enter | Key::KeypadEnter => {
                if count == 0 {
                    return Outcome::Consumed;
                }
                damage(self.extent());
                return self.activate(Item::App(self.selected));
            }
            Key::P if ev.modifiers.ctrl() => {
                if let Some(record) = self.matches.get(self.selected).and_then(Entry::record) {
                    return Outcome::TogglePin(record);
                }
            }
            Key::Backspace => {
                let before = self.extent();
                if ev.modifiers.ctrl() {
                    self.query.clear();
                } else {
                    self.query.pop();
                }
                self.filter();
                damage(before.union(&self.extent()));
            }
            _ => {
                if let Some(ch) = ev.character
                    && !ch.is_control()
                    && self.query.len() + ch.len_utf8() <= 48
                {
                    let before = self.extent();
                    self.query.push(ch);
                    self.filter();
                    damage(before.union(&self.extent()));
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
            .filter(|kind| kind.name().to_ascii_lowercase().contains(&query) || kind.description().to_ascii_lowercase().contains(&query))
            .cloned()
            .collect();
        self.scroll = 0;
        self.selected = 0;
        self.hover = (!self.matches.is_empty()).then_some(Item::App(0));
        self.resize();
        crate::log::info!("desktop", "launcher search \"{}\" matches={}", self.query, self.matches.len());
    }

    pub fn paint(&self, canvas: &mut Canvas, clip: Rect, theme: &Theme) {
        if !self.open || !self.extent().intersects(&clip) {
            return;
        }
        let mut outer = canvas.clipped(clip);
        // The panel grows out of the top bar button, its glass fading in; the
        // rows are revealed as it widens and never move.
        let t = self.progress.clamp(0, ONE);
        let shown = if t >= ONE {
            self.panel
        } else {
            let seed = Rect::new(self.panel.x, self.panel.y, 140, 34);
            Rect::new(
                lerp(seed.x, self.panel.x, t),
                lerp(seed.y, self.panel.y, t),
                lerp(seed.w, self.panel.w, t),
                lerp(seed.h, self.panel.h, t),
            )
        };
        let fade = to_alpha(t.max(ONE / 4));
        if t > ONE / 3 {
            let alpha = ((170 * t as i64) >> 16) as u8;
            outer.draw_shadow(
                &self.shadow,
                Point::new(self.panel.x, self.panel.y + 8),
                Color::rgba(0, 0, 0, alpha),
                self.panel.inset(RADIUS),
            );
        }
        glass::frost_faded(&mut outer, shown, RADIUS, surfaces::LAUNCHER, fade);
        {
            let mut c = outer.clipped(shown);

            // Header: the mark and product name on one line, the search field
            // on the next. They must not overlap at any scale, so each gets its
            // own band inside the header.
            let header = Rect::new(self.panel.x + PADDING, self.panel.y + PADDING, WIDTH - 2 * PADDING, HEADER_H - 6);
            icons::draw_logo(&mut c, Rect::new(header.x + 4, header.y + 3, 32, 32), theme);
            c.draw_text(Fonts::TITLE, Point::new(header.x + 46, header.y + 2), "StoatOS", palette::text());
            // A real search field, rather than a line of hint text: the whole
            // header now says what the keyboard does and where typing goes.
            let search = Rect::new(header.x + 4, header.y + 34, header.w - 8, 22);
            c.fill_rounded_rect(search, metrics::CONTROL_RADIUS, Color::BLACK.with_alpha(38));
            c.stroke_rounded_rect(
                search,
                metrics::CONTROL_RADIUS,
                1,
                if self.query.is_empty() { Color::WHITE.with_alpha(18) } else { theme.accent.with_alpha(150) },
            );
            let (cx, cy) = (search.x + 12, search.y + 11);
            c.stroke_circle_fx(cx * 16 + 8, cy * 16 + 8, 5 * 16, 16, palette::text_faint());
            c.stroke_line(Point::new(cx + 4, cy + 4), Point::new(cx + 7, cy + 7), 1, palette::text_faint());
            c.draw_text_in(
                Fonts::SMALL,
                Rect::new(search.x + 24, search.y, search.w - 30, search.h),
                Align::Left,
                if self.query.is_empty() { "Search applications" } else { &self.query },
                if self.query.is_empty() { palette::text_dim() } else { theme.accent },
            );
            separator(&mut c, header.x, header.bottom() + 2, header.w);

            // Application rows. Only the visible window of matches is drawn;
            // `hover` and `selected` index the full match list.
            let rows = self.visible_rows();
            for (visible, (i, kind)) in self.matches.iter().enumerate().skip(self.scroll).take(rows).enumerate() {
                let row = self.row_rect(visible);
                if self.hover == Some(Item::App(i)) {
                    c.fill_rounded_rect(row, metrics::RADIUS_LG, theme.accent.with_alpha(30));
                    c.stroke_rounded_rect(row, metrics::RADIUS_LG, 1, theme.accent.with_alpha(90));
                    c.fill_rounded_rect(Rect::new(row.x, row.y + 7, 3, row.h - 14), 1, theme.accent);
                }
                let icon_rect = Rect::new(row.x + 10, row.y + (row.h - 32) / 2, 32, 32);
                match kind {
                    Entry::Installed { icon: Some(icon), .. } => icons::draw_rgba(&mut c, icon.width, icon.height, &icon.rgba, icon_rect),
                    _ => icons::draw_app_icon(&mut c, kind.icon(), icon_rect, theme),
                }
                let pinned = kind.record().is_some_and(|record| self.pinned.contains(&record));
                // Package descriptions can be any length. Clip them to the
                // space this row actually owns instead of running under the
                // Pinned tag and the panel edge.
                let text_w = (row.right() - (row.x + 54) - if pinned { 58 } else { 4 }).max(40);
                c.draw_text_in(Fonts::BODY_MEDIUM, Rect::new(row.x + 54, row.y + 3, text_w, 16), Align::Left, kind.name(), palette::text());
                c.draw_text_in(
                    Fonts::SMALL,
                    Rect::new(row.x + 54, row.y + 20, text_w, 14),
                    Align::Left,
                    kind.description(),
                    palette::text_dim(),
                );
                if pinned {
                    let tag = Rect::new(row.right() - 54, row.y + (row.h - 18) / 2, 46, 18);
                    c.fill_rounded_rect(tag, metrics::RADIUS_SM, theme.accent.with_alpha(60));
                    c.draw_text_in(Fonts::CAPTION, tag, stoat_gfx::font::Align::Center, "Pinned", palette::text());
                }
            }
            if self.matches.is_empty() {
                let row = self.row_rect(0);
                let (cx, cy) = (row.x + 22, row.y + 17);
                c.stroke_circle_fx(cx * 16 + 8, cy * 16 + 8, 8 * 16, 32, palette::text_faint());
                c.stroke_line(Point::new(cx + 7, cy + 7), Point::new(cx + 12, cy + 12), 2, palette::text_faint());
                c.draw_text(Fonts::BODY_MEDIUM, Point::new(row.x + 44, row.y + 3), "No matching applications", palette::text_dim());
                c.draw_text(Fonts::SMALL, Point::new(row.x + 44, row.y + 20), "Try a different name, or press Esc", palette::text_faint());
            } else if self.matches.len() > rows {
                // A slim scroll thumb says there is more than one screenful.
                let track = Rect::new(self.panel.right() - 5, self.panel.y + PADDING + HEADER_H, 2, rows as i32 * ROW_H - 4);
                c.fill_rect(track, Color::WHITE.with_alpha(22));
                let total = self.matches.len() as i32;
                let thumb_h = (track.h * rows as i32 / total).max(16);
                let travel = (track.h - thumb_h).max(1);
                let thumb_y = track.y + travel * self.scroll as i32 / (total - rows as i32).max(1);
                c.fill_rounded_rect(Rect::new(track.x, thumb_y, track.w, thumb_h), 1, Color::WHITE.with_alpha(96));
            }

            // Power actions.
            let footer = self.footer();
            separator(&mut c, footer.x, footer.y, footer.w);
            let restart = Interaction::new(self.hover == Some(Item::Restart), false);
            let shutdown = Interaction::new(self.hover == Some(Item::Shutdown), false);
            button(&mut c, self.restart_rect(), "Restart", ButtonKind::Normal, restart, theme);
            button(&mut c, self.shutdown_rect(), "Shut down", ButtonKind::Normal, shutdown, theme);
            let (r, s) = (self.restart_rect(), self.shutdown_rect());
            icons::draw_glyph(&mut c, Glyph::Restart, Rect::new(r.x + 12, r.y + 9, 16, 16), palette::text_dim(), theme);
            icons::draw_glyph(&mut c, Glyph::Power, Rect::new(s.x + 12, s.y + 9, 16, 16), palette::danger(), theme);
        }
        glass::light(&mut outer, shown, RADIUS, surfaces::LAUNCHER, Touch { dim: 255 - fade, ..Touch::default() });
    }
}
