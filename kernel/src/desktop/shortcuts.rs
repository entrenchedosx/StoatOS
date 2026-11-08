//! Desktop icons: application shortcuts plus real files and folders from
//! `/home/tiger/Desktop`. Files are read through the VFS, so creating or
//! deleting one here changes the filesystem and survives reboot.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use tiger_gfx::canvas::Canvas;
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect};
use tiger_vfs::{DirEntry, NodeKind, VfsError, path};

use crate::apps::AppKind;
use crate::ui::icons::{self, Glyph};
use crate::ui::theme::{Fonts, Theme};

pub const DESKTOP_DIR: &str = "/home/tiger/Desktop";
const CELL_W: i32 = 96;
const CELL_H: i32 = 100;
const ICON: i32 = 52;
const MARGIN: i32 = 18;
/// Two clicks on the same icon within this many milliseconds launch it.
const DOUBLE_CLICK_MS: u64 = 500;
const FILE_COL_X: i32 = 140;
const FILE_COLS: usize = 6;
const FILE_ROWS: usize = 6;

/// What a double-clicked desktop item should open.
#[derive(Clone, Debug)]
pub struct DesktopOpen {
    pub path: String,
    pub directory: bool,
}

pub struct Shortcuts {
    selected: Option<usize>,
    last_click: Option<(usize, u64)>,
    files: Vec<DirEntry>,
    selected_file: Option<usize>,
    last_file_click: Option<(usize, u64)>,
}

impl Shortcuts {
    pub fn new() -> Self {
        let _ = crate::fs::with(|v| v.create_dir(DESKTOP_DIR));
        let mut shortcuts = Self { selected: None, last_click: None, files: Vec::new(), selected_file: None, last_file_click: None };
        shortcuts.refresh();
        shortcuts
    }

    pub fn cell(index: usize) -> Rect {
        Rect::new(MARGIN, MARGIN + index as i32 * (CELL_H + 6), CELL_W, CELL_H)
    }

    pub fn file_cell(index: usize) -> Rect {
        let column = index / FILE_ROWS;
        let row = index % FILE_ROWS;
        Rect::new(FILE_COL_X + column as i32 * (CELL_W + 4), MARGIN + row as i32 * (CELL_H + 6), CELL_W, CELL_H)
    }

    fn file_at(p: Point) -> Option<usize> {
        (0..FILE_COLS * FILE_ROWS).find(|&i| Self::file_cell(i).contains(p))
    }

    fn at(p: Point) -> Option<usize> {
        (0..AppKind::ALL.len()).find(|&i| Self::cell(i).contains(p))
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
            self.selected_file = self.files.iter().position(|entry| entry.name == name);
            crate::log::info!("desktop", "created {full}");
            return Ok(full);
        }
        Err(VfsError::AlreadyExists)
    }

    pub fn file_at_icon(&self, p: Point) -> Option<usize> {
        Self::file_at(p).filter(|&i| i < self.files.len())
    }
    /// Handles a primary-button press on the desktop background. Returns the
    /// application to launch on a double click; `damage` receives changed areas.
    pub fn press(&mut self, p: Point, now_ms: u64, damage: &mut impl FnMut(Rect)) -> Option<AppKind> {
        let hit = Self::at(p);
        if hit != self.selected {
            for i in self.selected.into_iter().chain(hit) {
                damage(Self::cell(i));
            }
            self.selected = hit;
        }
        let index = hit?;
        let launch = matches!(self.last_click, Some((last, at)) if last == index && now_ms.saturating_sub(at) <= DOUBLE_CLICK_MS);
        self.last_click = if launch { None } else { Some((index, now_ms)) };
        launch.then_some(AppKind::ALL[index])
    }

    /// Selects a file icon and, on a second click within the double-click
    /// interval, returns what should open. `damage` receives changed cells.
    pub fn press_file(&mut self, p: Point, now_ms: u64, damage: &mut impl FnMut(Rect)) -> Option<DesktopOpen> {
        let hit = Self::file_at(p).filter(|&i| i < self.files.len());
        if hit != self.selected_file {
            for i in self.selected_file.into_iter().chain(hit) {
                damage(Self::file_cell(i));
            }
            self.selected_file = hit;
        }
        let index = hit?;
        let launch = matches!(self.last_file_click, Some((last, at)) if last == index && now_ms.saturating_sub(at) <= DOUBLE_CLICK_MS);
        self.last_file_click = if launch { None } else { Some((index, now_ms)) };
        if !launch {
            return None;
        }
        let entry = &self.files[index];
        Some(DesktopOpen { path: path::join(DESKTOP_DIR, &entry.name), directory: entry.kind == NodeKind::Directory })
    }

    /// Clears all desktop selections when a window takes focus.
    pub fn deselect(&mut self, damage: &mut impl FnMut(Rect)) {
        if let Some(i) = self.selected.take() {
            damage(Self::cell(i));
        }
        if let Some(i) = self.selected_file.take() {
            damage(Self::file_cell(i));
        }
    }

    pub fn paint(&self, canvas: &mut Canvas, clip: Rect, theme: &Theme) {
        let mut c = canvas.clipped(clip);
        for (i, kind) in AppKind::ALL.into_iter().enumerate() {
            let cell = Self::cell(i);
            if !cell.intersects(&clip) {
                continue;
            }
            if self.selected == Some(i) {
                c.fill_rounded_rect(cell, 10, Color::WHITE.with_alpha(34));
                c.stroke_rounded_rect(cell, 10, 1, theme.accent.with_alpha(150));
            }
            let icon = Rect::new(cell.x + (cell.w - ICON) / 2, cell.y + 8, ICON, ICON);
            c.fill_rounded_rect(icon.translate(0, 3).outset(1), 14, Color::BLACK.with_alpha(70));
            icons::draw_app_icon(&mut c, kind.icon(), icon, theme);
            let label = Rect::new(cell.x, cell.y + ICON + 14, cell.w, 18);
            // Drop shadow keeps the label readable on any wallpaper.
            c.draw_text_in(Fonts::SMALL, label.translate(1, 1), Align::Center, kind.name(), Color::BLACK.with_alpha(190));
            c.draw_text_in(Fonts::SMALL, label, Align::Center, kind.name(), Color::WHITE.with_alpha(240));
        }

        for (i, entry) in self.files.iter().enumerate() {
            let cell = Self::file_cell(i);
            if !cell.intersects(&clip) {
                continue;
            }
            if self.selected_file == Some(i) {
                c.fill_rounded_rect(cell, 10, Color::WHITE.with_alpha(34));
                c.stroke_rounded_rect(cell, 10, 1, theme.accent.with_alpha(150));
            }
            let icon = Rect::new(cell.x + (cell.w - 44) / 2, cell.y + 10, 44, 44);
            c.fill_rounded_rect(icon.translate(0, 3).outset(1), 10, Color::BLACK.with_alpha(70));
            let glyph = if entry.kind == NodeKind::Directory { Glyph::Folder } else { Glyph::File };
            icons::draw_glyph(&mut c, glyph, icon, Color::WHITE.with_alpha(235), theme);
            let label = Rect::new(cell.x, cell.y + ICON + 8, cell.w, 30);
            c.draw_text_in(Fonts::SMALL, label.translate(1, 1), Align::Center, &entry.name, Color::BLACK.with_alpha(190));
            c.draw_text_in(Fonts::SMALL, label, Align::Center, &entry.name, Color::WHITE.with_alpha(240));
        }
    }
}
