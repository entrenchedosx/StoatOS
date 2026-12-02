//! Desktop icons: application shortcuts plus real files and folders from
//! `/home/stoat/Desktop`. Files are read through the VFS, so creating or
//! deleting one here changes the filesystem and survives reboot.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::color::Color;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect};
use stoat_input::{Button, PointerEvent, PointerKind};
use stoat_vfs::{DirEntry, NodeKind, VfsError, path};

use crate::apps::AppKind;
use crate::ui::icons::{self, Glyph};
use crate::ui::theme::{Fonts, Theme, metrics};

fn encode_name(name: &str) -> String {
    let mut encoded = String::with_capacity(name.len() * 2);
    for byte in name.as_bytes() {
        encoded.push_str(&format!("{byte:02x}"));
    }
    encoded
}

fn decode_name(encoded: &str) -> Option<String> {
    if !encoded.len().is_multiple_of(2) {
        return None;
    }
    let bytes =
        (0..encoded.len()).step_by(2).map(|index| u8::from_str_radix(&encoded[index..index + 2], 16).ok()).collect::<Option<Vec<_>>>()?;
    String::from_utf8(bytes).ok()
}

pub const DESKTOP_DIR: &str = "/home/stoat/Desktop";
/// Icon positions chosen by dragging, stored separately from display settings
/// so changing wallpaper/accent cannot overwrite them.
pub const LAYOUT_PATH: &str = "/home/stoat/stoat-desktop-layout.conf";
const CELL_W: i32 = 96;
const CELL_H: i32 = 92;
/// Vertical distance between the tops of two icons in a column.
const PITCH: i32 = CELL_H + 2;
const ICON: i32 = 52;
const MARGIN: i32 = 18;
/// The first icon starts below the top panel, which would otherwise cover it.
const TOP: i32 = super::taskbar::PANEL_HEIGHT + 12;
/// Two clicks on the same icon within this many milliseconds launch it.
const DOUBLE_CLICK_MS: u64 = 500;
const FILE_COL_X: i32 = 140;
const FILE_ROWS: usize = 6;
const DRAG_THRESHOLD: i32 = 5;

#[derive(Clone, Copy)]
enum Icon {
    App(usize),
    File(usize),
}

struct IconDrag {
    icon: Icon,
    start: Point,
    origin: Point,
    moved: bool,
}

/// What a double-clicked desktop item should open.
#[derive(Clone, Debug)]
pub struct DesktopOpen {
    pub path: String,
    pub directory: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropTarget {
    Folder(String),
    Desktop,
    Invalid,
}

pub struct Shortcuts {
    selected: Option<usize>,
    last_click: Option<(usize, u64)>,
    files: Vec<DirEntry>,
    selected_file: Option<usize>,
    last_file_click: Option<(usize, u64)>,
    /// Position overrides for application shortcuts and the current files.
    app_positions: Vec<Option<Point>>,
    file_positions: Vec<Option<Point>>,
    /// Positions are keyed by file name so sorting and recreation preserve them.
    saved_files: Vec<(String, Point)>,
    work_area: Rect,
    drag: Option<IconDrag>,
}

impl Shortcuts {
    pub fn new(work_area: Rect) -> Self {
        let _ = crate::fs::with(|v| v.create_dir(DESKTOP_DIR));
        let mut shortcuts = Self {
            selected: None,
            last_click: None,
            files: Vec::new(),
            selected_file: None,
            last_file_click: None,
            app_positions: alloc::vec![None; AppKind::DESKTOP.len()],
            file_positions: Vec::new(),
            saved_files: Vec::new(),
            work_area,
            drag: None,
        };
        shortcuts.load_layout();
        shortcuts.refresh();
        let names: Vec<&str> = shortcuts.files.iter().map(|entry| entry.name.as_str()).collect();
        let placed = shortcuts.saved_files.iter().filter(|(name, _)| names.contains(&name.as_str())).count();
        crate::log::info!(
            "desktop",
            "desktop folder has {} item(s): {}; restored {placed} icon position(s)",
            names.len(),
            names.join(", ")
        );
        shortcuts
    }

    pub fn cell(index: usize) -> Rect {
        Rect::new(MARGIN, TOP + index as i32 * PITCH, CELL_W, CELL_H)
    }

    pub fn file_cell(index: usize) -> Rect {
        let column = index / FILE_ROWS;
        let row = index % FILE_ROWS;
        Rect::new(FILE_COL_X + column as i32 * (CELL_W + 4), TOP + row as i32 * PITCH, CELL_W, CELL_H)
    }

    fn app_rect(&self, index: usize) -> Rect {
        let default = Self::cell(index);
        let position = self.app_positions.get(index).copied().flatten().unwrap_or(default.origin());
        Rect::new(position.x, position.y, CELL_W, CELL_H)
    }

    fn file_rect(&self, index: usize) -> Rect {
        let default = Self::file_cell(index);
        let position = self.file_positions.get(index).copied().flatten().unwrap_or(default.origin());
        Rect::new(position.x, position.y, CELL_W, CELL_H)
    }

    fn clamp_position(&self, mut position: Point) -> Point {
        position.x = position.x.clamp(0, (self.work_area.w - CELL_W).max(0));
        position.y = position.y.clamp(self.work_area.y, (self.work_area.bottom() - CELL_H).max(self.work_area.y));
        position
    }

    fn file_at(&self, p: Point) -> Option<usize> {
        // Empty grid cells remain part of the desktop background, not an icon,
        // even when a custom layout leaves holes.
        (0..self.files.len()).find(|&i| self.file_rect(i).contains(p))
    }

    fn at(&self, p: Point) -> Option<usize> {
        (0..AppKind::DESKTOP.len()).find(|&i| self.app_rect(i).contains(p))
    }

    fn load_layout(&mut self) {
        let text = match crate::fs::with(|v| v.read_to_string(LAYOUT_PATH)) {
            Ok(text) => text,
            Err(_) => return,
        };
        for line in text.lines() {
            let mut fields = line.split('\t');
            match fields.next() {
                Some("app") => {
                    let (Some(index), Some(x), Some(y)) = (
                        fields.next().and_then(|v| v.parse::<usize>().ok()),
                        fields.next().and_then(|v| v.parse::<i32>().ok()),
                        fields.next().and_then(|v| v.parse::<i32>().ok()),
                    ) else {
                        continue;
                    };
                    let position = self.clamp_position(Point::new(x, y));
                    if let Some(slot) = self.app_positions.get_mut(index) {
                        *slot = Some(position);
                    }
                }
                Some("file") => {
                    let (Some(name), Some(x), Some(y)) = (
                        fields.next().and_then(decode_name),
                        fields.next().and_then(|v| v.parse::<i32>().ok()),
                        fields.next().and_then(|v| v.parse::<i32>().ok()),
                    ) else {
                        continue;
                    };
                    let position = self.clamp_position(Point::new(x, y));
                    if let Some(entry) = self.saved_files.iter_mut().find(|(saved, _)| saved == &name) {
                        entry.1 = position;
                    } else {
                        self.saved_files.push((name, position));
                    }
                }
                _ => {}
            }
        }
    }

    fn save_layout(&self) {
        let mut text = String::from("# Stoat desktop icon layout\n");
        for (index, position) in self.app_positions.iter().enumerate() {
            if let Some(position) = position {
                text.push_str(&format!("app\t{index}\t{}\t{}\n", position.x, position.y));
            }
        }
        for (name, position) in &self.saved_files {
            text.push_str(&format!("file\t{}\t{}\t{}\n", encode_name(name), position.x, position.y));
        }
        match crate::fs::with(|v| v.write_file(LAYOUT_PATH, text.as_bytes())) {
            Ok(()) => crate::log::info!("desktop", "icon layout stored in {LAYOUT_PATH}"),
            Err(error) => crate::log::warn!("desktop", "could not store icon layout: {error}"),
        }
    }

    /// Reloads the desktop folder. Returns true when the visible list changed.
    pub fn refresh(&mut self) -> bool {
        let mut entries = crate::fs::with(|v| v.read_dir(DESKTOP_DIR)).unwrap_or_default();
        entries.sort_by(|a, b| {
            (b.kind == NodeKind::Directory)
                .cmp(&(a.kind == NodeKind::Directory))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        let changed =
            entries.len() != self.files.len() || entries.iter().zip(&self.files).any(|(a, b)| a.name != b.name || a.kind != b.kind);
        self.files = entries;
        self.file_positions = self
            .files
            .iter()
            .map(|entry| self.saved_files.iter().find(|(name, _)| name == &entry.name).map(|(_, position)| *position))
            .collect();
        if self.selected_file.is_some_and(|i| i >= self.files.len()) {
            self.selected_file = None;
        }
        changed
    }

    /// Creates a uniquely named folder on the desktop and selects it.
    pub fn new_folder(&mut self) -> Result<String, VfsError> {
        for number in 1..100 {
            let name = if number == 1 { String::from("New Folder") } else { format!("New Folder {number}") };
            let full = path::join(DESKTOP_DIR, &name);
            if crate::fs::with(|v| v.exists(&full)) {
                continue;
            }
            crate::fs::with(|v| v.create_dir(&full))?;
            self.refresh();
            // Creating a folder selects it, so any shortcut highlight goes away.
            self.selected = None;
            self.selected_file = self.files.iter().position(|entry| entry.name == name);
            crate::log::info!("desktop", "created {full}");
            return Ok(full);
        }
        Err(VfsError::AlreadyExists)
    }

    pub fn file_at_icon(&self, p: Point) -> Option<usize> {
        self.file_at(p)
    }

    /// Whether a pointer is over any desktop icon (application or file).
    pub fn icon_at(&self, p: Point) -> bool {
        self.at(p).is_some() || self.file_at(p).is_some()
    }

    /// Label and anchor for the desktop-icon tooltip. This does not mutate
    /// selection or focus, so it is safe to call from the shell's pointer path.
    pub fn tooltip_at(&self, p: Point) -> Option<(Rect, String)> {
        if let Some(index) = self.at(p) {
            let kind = AppKind::DESKTOP[index];
            return Some((self.app_rect(index), format!("{} — {}", kind.name(), kind.description())));
        }
        let index = self.file_at(p)?;
        let entry = self.files.get(index)?;
        let kind = if entry.kind == NodeKind::Directory { "Folder" } else { "File" };
        Some((self.file_rect(index), format!("{} — {kind}", entry.name)))
    }

    /// Resolves a cross-window drop to a real desktop folder. A file icon is
    /// explicitly invalid; empty desktop space means the desktop folder.
    pub fn drop_target(&self, p: Point) -> DropTarget {
        let Some(index) = self.file_at(p) else { return DropTarget::Desktop };
        let Some(entry) = self.files.get(index) else { return DropTarget::Invalid };
        if entry.kind == NodeKind::Directory { DropTarget::Folder(path::join(DESKTOP_DIR, &entry.name)) } else { DropTarget::Invalid }
    }

    /// Tracks a press that may become an icon drag. Returns true while the
    /// pointer belongs to an icon drag and must not reach the windows below.
    pub fn pointer(&mut self, ev: PointerEvent, damage: &mut impl FnMut(Rect)) -> bool {
        let p = Point::new(ev.x, ev.y);
        let Some(drag) = self.drag.as_ref() else { return false };
        let (icon, start, origin, moved) = (drag.icon, drag.start, drag.origin, drag.moved);
        match ev.kind {
            PointerKind::Move => {
                if !moved && (p.x - start.x).abs().max((p.y - start.y).abs()) < DRAG_THRESHOLD {
                    return false;
                }
                let old = self.icon_rect(icon);
                if !moved {
                    if let Some(drag) = &mut self.drag {
                        drag.moved = true;
                    }
                    match icon {
                        Icon::App(index) => {
                            crate::log::info!(
                                "desktop",
                                "started dragging shortcut {} at {},{}",
                                AppKind::DESKTOP[index].name(),
                                old.x,
                                old.y
                            )
                        }
                        Icon::File(index) => {
                            crate::log::info!("desktop", "started dragging file icon {} at {},{}", self.files[index].name, old.x, old.y)
                        }
                    }
                }
                let position = self.clamp_position(Point::new(origin.x + p.x - start.x, origin.y + p.y - start.y));
                self.set_icon_position(icon, position);
                damage(old);
                damage(self.icon_rect(icon));
                true
            }
            PointerKind::ButtonUp(Button::Left) => {
                self.drag = None;
                if moved {
                    self.last_click = None;
                    self.last_file_click = None;
                    let rect = self.icon_rect(icon);
                    match icon {
                        Icon::App(index) => {
                            crate::log::info!("desktop", "moved shortcut {} to ({}, {})", AppKind::DESKTOP[index].name(), rect.x, rect.y)
                        }
                        Icon::File(index) => {
                            let name = self.files.get(index).map_or("", |entry| entry.name.as_str());
                            crate::log::info!("desktop", "moved file icon {name} to ({}, {})", rect.x, rect.y);
                        }
                    }
                    self.save_layout();
                    damage(rect);
                    return true;
                }
                false
            }
            PointerKind::ButtonDown(_) => true,
            _ => false,
        }
    }

    fn icon_rect(&self, icon: Icon) -> Rect {
        match icon {
            Icon::App(index) => self.app_rect(index),
            Icon::File(index) => self.file_rect(index),
        }
    }

    fn set_icon_position(&mut self, icon: Icon, position: Point) {
        match icon {
            Icon::App(index) => {
                if let Some(slot) = self.app_positions.get_mut(index) {
                    *slot = Some(position);
                }
            }
            Icon::File(index) => {
                if let Some(slot) = self.file_positions.get_mut(index) {
                    *slot = Some(position);
                }
                let Some(name) = self.files.get(index).map(|entry| entry.name.clone()) else { return };
                if let Some(entry) = self.saved_files.iter_mut().find(|(saved, _)| saved == &name) {
                    entry.1 = position;
                } else {
                    self.saved_files.push((name, position));
                }
            }
        }
    }

    /// Handles a primary-button press on the desktop background. Returns the
    /// application to launch on a double click; `damage` receives changed areas.
    pub fn press(&mut self, p: Point, now_ms: u64, damage: &mut impl FnMut(Rect)) -> Option<AppKind> {
        let hit = self.at(p);
        // The desktop keeps a single selection, so pressing an application
        // shortcut drops the highlight from any selected file icon.
        if let Some(i) = self.selected_file.take() {
            damage(self.file_rect(i));
        }
        if hit != self.selected {
            for i in self.selected.into_iter().chain(hit) {
                damage(self.app_rect(i));
            }
            self.selected = hit;
        }
        let index = hit?;
        let launch = matches!(self.last_click, Some((last, at)) if last == index && now_ms.saturating_sub(at) <= DOUBLE_CLICK_MS);
        self.last_click = if launch { None } else { Some((index, now_ms)) };
        self.drag = if launch {
            None
        } else {
            Some(IconDrag { icon: Icon::App(index), start: p, origin: self.app_rect(index).origin(), moved: false })
        };
        launch.then_some(AppKind::DESKTOP[index])
    }

    /// Selects a file icon and, on a second click within the double-click
    /// interval, returns what should open. `damage` receives changed cells.
    pub fn press_file(&mut self, p: Point, now_ms: u64, damage: &mut impl FnMut(Rect)) -> Option<DesktopOpen> {
        let hit = self.file_at(p);
        // Pressing the desktop or a file icon clears any selected application
        // shortcut, so a shortcut and a file can never highlight together.
        if let Some(i) = self.selected.take() {
            damage(self.app_rect(i));
        }
        if hit != self.selected_file {
            for i in self.selected_file.into_iter().chain(hit) {
                damage(self.file_rect(i));
            }
            self.selected_file = hit;
        }
        let index = hit?;
        let launch = matches!(self.last_file_click, Some((last, at)) if last == index && now_ms.saturating_sub(at) <= DOUBLE_CLICK_MS);
        self.last_file_click = if launch { None } else { Some((index, now_ms)) };
        self.drag = if launch {
            None
        } else {
            Some(IconDrag { icon: Icon::File(index), start: p, origin: self.file_rect(index).origin(), moved: false })
        };
        if !launch {
            return None;
        }
        let entry = &self.files[index];
        Some(DesktopOpen { path: path::join(DESKTOP_DIR, &entry.name), directory: entry.kind == NodeKind::Directory })
    }

    /// Clears all desktop selections when a window takes focus.
    pub fn deselect(&mut self, damage: &mut impl FnMut(Rect)) {
        self.drag = None;
        if let Some(i) = self.selected.take() {
            damage(self.app_rect(i));
        }
        if let Some(i) = self.selected_file.take() {
            damage(self.file_rect(i));
        }
    }

    pub fn paint(&self, canvas: &mut Canvas, clip: Rect, theme: &Theme) {
        let mut c = canvas.clipped(clip);
        for (i, kind) in AppKind::DESKTOP.into_iter().enumerate() {
            let cell = self.app_rect(i);
            if !cell.intersects(&clip) {
                continue;
            }
            if self.selected == Some(i) {
                c.fill_rounded_rect(cell, metrics::RADIUS_LG, Color::WHITE.with_alpha(34));
                c.stroke_rounded_rect(cell, metrics::RADIUS_LG, 1, theme.accent.with_alpha(150));
            }
            let icon = Rect::new(cell.x + (cell.w - ICON) / 2, cell.y + 8, ICON, ICON);
            c.fill_rounded_rect(icon.translate(0, 3).outset(1), metrics::RADIUS_OVERLAY, Color::BLACK.with_alpha(70));
            icons::draw_app_icon(&mut c, kind.icon(), icon, theme);
            let label = Rect::new(cell.x, cell.y + ICON + 14, cell.w, 18);
            // Drop shadow keeps the label readable on any wallpaper.
            c.draw_text_in(Fonts::SMALL, label.translate(1, 1), Align::Center, kind.desktop_label(), Color::BLACK.with_alpha(190));
            c.draw_text_in(Fonts::SMALL, label, Align::Center, kind.desktop_label(), Color::WHITE.with_alpha(240));
        }

        for (i, entry) in self.files.iter().enumerate() {
            let cell = self.file_rect(i);
            if !cell.intersects(&clip) {
                continue;
            }
            if self.selected_file == Some(i) {
                c.fill_rounded_rect(cell, metrics::RADIUS_LG, Color::WHITE.with_alpha(34));
                c.stroke_rounded_rect(cell, metrics::RADIUS_LG, 1, theme.accent.with_alpha(150));
            }
            let icon = Rect::new(cell.x + (cell.w - 44) / 2, cell.y + 10, 44, 44);
            c.fill_rounded_rect(icon.translate(0, 3).outset(1), metrics::RADIUS_LG, Color::BLACK.with_alpha(70));
            let glyph = if entry.kind == NodeKind::Directory { Glyph::Folder } else { Glyph::File };
            icons::draw_glyph(&mut c, glyph, icon, Color::WHITE.with_alpha(235), theme);
            let label = Rect::new(cell.x, cell.y + ICON + 8, cell.w, 30);
            c.draw_text_in(Fonts::SMALL, label.translate(1, 1), Align::Center, &entry.name, Color::BLACK.with_alpha(190));
            c.draw_text_in(Fonts::SMALL, label, Align::Center, &entry.name, Color::WHITE.with_alpha(240));
        }
    }
}
