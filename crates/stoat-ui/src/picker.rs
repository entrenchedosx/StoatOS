//! A file and folder picker for native applications.
//!
//! [`FilePicker`] is a model: it keeps the folder being shown, the selection,
//! the typed name and the last error, and maps keys and clicks to those. The
//! application owns the window and the filesystem (through [`PickerFs`]) and
//! decides where the picker is drawn.
//!
//! The picker only chooses a path. It does not grant access: the kernel's
//! normal permission checks apply when the application opens what was chosen,
//! and a path the picker accepts can still be refused there.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::font::Align;
use stoat_gfx::geom::Rect;
use stoat_input::{Key, KeyEvent, PointerEvent};
use stoat_util::textsel;
use stoat_vfs::path;

use crate::controls::{ListEvent, ListView, TextField, list_row};
use crate::ui::theme::{Fonts, Theme, metrics, palette};
use crate::ui::widgets;

/// The directory operations the picker needs.
pub trait PickerFs {
    fn list(&self, dir: &str) -> Result<Vec<PickerEntry>, String>;
    fn is_dir(&self, path: &str) -> bool;
    fn exists(&self, path: &str) -> bool;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerEntry {
    pub name: String,
    pub is_dir: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerMode {
    /// Choose an existing file.
    OpenFile,
    /// Choose a file name, which may not exist yet.
    SaveFile,
    /// Choose a folder.
    Folder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerEvent {
    /// Nothing for the application to do.
    None,
    /// Repaint.
    Changed,
    /// The user confirmed this absolute path.
    Chosen(String),
    Cancelled,
}

pub const ROW_H: i32 = metrics::ROW_H;

pub struct FilePicker {
    mode: PickerMode,
    dir: String,
    /// Shown entries: folders first, then files that match the filter.
    entries: Vec<PickerEntry>,
    pub list: ListView,
    /// The typed name or path.
    pub name: TextField,
    /// Lower-case extensions without the dot; empty accepts every file.
    filter: Vec<String>,
    error: Option<String>,
    /// A replace-existing-file warning is showing; Enter again confirms.
    overwrite_armed: Option<String>,
}

impl FilePicker {
    /// Opens on `start` (or `/` if it is not a folder). `filter` lists the file
    /// extensions to show, for example `["txt", "md"]`.
    pub fn new(fs: &impl PickerFs, mode: PickerMode, start: &str, filter: &[&str]) -> Self {
        let mut picker = Self {
            mode,
            dir: String::from("/"),
            entries: Vec::new(),
            list: ListView::new(ROW_H),
            name: TextField { focused: true, ..TextField::default() },
            filter: filter.iter().map(|e| e.trim_start_matches('.').to_ascii_lowercase()).collect(),
            error: None,
            overwrite_armed: None,
        };
        let start = if fs.is_dir(start) { start } else { "/" };
        let _ = picker.navigate(fs, start);
        picker
    }

    pub fn dir(&self) -> &str {
        &self.dir
    }

    pub fn entries(&self) -> &[PickerEntry] {
        &self.entries
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn mode(&self) -> PickerMode {
        self.mode
    }

    fn matches_filter(&self, name: &str) -> bool {
        if self.filter.is_empty() {
            return true;
        }
        name.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && self.filter.iter().any(|f| f.eq_ignore_ascii_case(ext)))
    }

    /// Shows `target`. On failure the current folder stays and the error is kept.
    pub fn navigate(&mut self, fs: &impl PickerFs, target: &str) -> bool {
        let Ok(full) = path::normalize(&self.dir, target) else {
            self.error = Some(alloc::format!("\"{target}\" is not a valid path"));
            return false;
        };
        if !fs.is_dir(&full) {
            self.error = Some(alloc::format!("{full} is not a folder"));
            return false;
        }
        let listing = match fs.list(&full) {
            Ok(listing) => listing,
            Err(why) => {
                self.error = Some(alloc::format!("Cannot read {full}: {why}"));
                return false;
            }
        };
        let mut entries: Vec<PickerEntry> = listing
            .into_iter()
            .filter(|e| !e.name.starts_with('.') && (e.is_dir || (self.mode != PickerMode::Folder && self.matches_filter(&e.name))))
            .collect();
        entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        self.dir = full;
        self.entries = entries;
        self.list = ListView::new(ROW_H);
        self.error = None;
        self.overwrite_armed = None;
        true
    }

    pub fn go_up(&mut self, fs: &impl PickerFs) {
        if let Some((parent, _)) = path::split_parent(&self.dir) {
            let parent = parent.to_string();
            self.navigate(fs, &parent);
        }
    }

    /// The absolute path the typed name resolves to, or why it cannot be used.
    fn resolve(&self, typed: &str) -> Result<String, String> {
        let typed = typed.trim();
        if typed.is_empty() {
            return Err(String::from("Type or choose a name first"));
        }
        if typed.chars().any(char::is_control) {
            return Err(String::from("That name contains characters that are not allowed"));
        }
        if !typed.contains('/') {
            path::validate_name(typed).map_err(|_| alloc::format!("\"{typed}\" is not a valid file name"))?;
        }
        path::normalize(&self.dir, typed).map_err(|_| alloc::format!("\"{typed}\" is not a valid path"))
    }

    /// Accepts the typed name (or the selected row) if it is valid for the mode.
    pub fn confirm(&mut self, fs: &impl PickerFs) -> PickerEvent {
        let typed = if self.name.text.trim().is_empty() {
            match (self.mode, self.list.selected.and_then(|i| self.entries.get(i))) {
                (PickerMode::Folder, Some(e)) if e.is_dir => e.name.clone(),
                (PickerMode::Folder, _) => String::from("."),
                (_, Some(e)) if !e.is_dir => e.name.clone(),
                _ => String::new(),
            }
        } else {
            self.name.text.clone()
        };
        let full = match self.resolve(&typed) {
            Ok(full) => full,
            Err(why) => {
                self.error = Some(why);
                return PickerEvent::Changed;
            }
        };
        match self.mode {
            PickerMode::Folder => {
                if !fs.is_dir(&full) {
                    self.error = Some(alloc::format!("{full} is not a folder"));
                    return PickerEvent::Changed;
                }
            }
            PickerMode::OpenFile => {
                if fs.is_dir(&full) {
                    self.error = Some(alloc::format!("{full} is a folder: press Enter again to open it"));
                    let _ = self.navigate(fs, &full);
                    return PickerEvent::Changed;
                }
                if !fs.exists(&full) {
                    self.error = Some(alloc::format!("{full} does not exist"));
                    return PickerEvent::Changed;
                }
                if !self.matches_filter(&full) {
                    self.error = Some(self.filter_message());
                    return PickerEvent::Changed;
                }
            }
            PickerMode::SaveFile => {
                if fs.is_dir(&full) {
                    let _ = self.navigate(fs, &full);
                    self.name.field.set_text("");
                    return PickerEvent::Changed;
                }
                if !self.matches_filter(&full) {
                    self.error = Some(self.filter_message());
                    return PickerEvent::Changed;
                }
                if fs.exists(&full) && self.overwrite_armed.as_deref() != Some(full.as_str()) {
                    self.error = Some(alloc::format!("{full} already exists. Press Enter again to replace it."));
                    self.overwrite_armed = Some(full);
                    return PickerEvent::Changed;
                }
            }
        }
        self.error = None;
        PickerEvent::Chosen(full)
    }

    fn filter_message(&self) -> String {
        let list: Vec<String> = self.filter.iter().map(|e| alloc::format!(".{e}")).collect();
        alloc::format!("Choose a file ending in {}", list.join(", "))
    }

    fn select_row(&mut self, index: usize) {
        self.list.select(index, self.entries.len(), i32::MAX / 2);
        if let Some(entry) = self.entries.get(index)
            && !entry.is_dir
        {
            // Choosing a file puts its name in the box.
            self.name.field.set_text(&entry.name);
        }
        self.overwrite_armed = None;
    }

    /// Handles a key. The name box has the keyboard; arrows move the selection.
    pub fn on_key(&mut self, fs: &impl PickerFs, ev: KeyEvent) -> PickerEvent {
        if !ev.pressed {
            return PickerEvent::None;
        }
        let ctrl = ev.modifiers.ctrl();
        let alt = ev.modifiers.alt();
        match ev.key {
            Key::Escape => return PickerEvent::Cancelled,
            Key::Up if alt => self.go_up(fs),
            Key::Up => {
                let at = self.list.selected.map_or(self.entries.len().saturating_sub(1), |i| i.saturating_sub(1));
                if !self.entries.is_empty() {
                    self.select_row(at);
                }
            }
            Key::Down => {
                let at = self.list.selected.map_or(0, |i| (i + 1).min(self.entries.len().saturating_sub(1)));
                if !self.entries.is_empty() {
                    self.select_row(at);
                }
            }
            Key::Enter | Key::KeypadEnter => {
                // Enter on a highlighted folder (with no typed name) descends.
                if self.name.text.trim().is_empty()
                    && let Some(entry) = self.list.selected.and_then(|i| self.entries.get(i)).filter(|e| e.is_dir).cloned()
                {
                    if self.mode == PickerMode::Folder && ev.modifiers.shift() {
                        return self.confirm(fs);
                    }
                    self.navigate(fs, &entry.name);
                    return PickerEvent::Changed;
                }
                return self.confirm(fs);
            }
            Key::Backspace if self.name.text.is_empty() && !ctrl => self.go_up(fs),
            _ => {
                let before = self.name.text.clone();
                // Ctrl+A/C/X/V and word keys come from the shared field.
                if !self.name.on_key_clip(ev) {
                    return PickerEvent::None;
                }
                if self.name.text != before {
                    self.error = None;
                    self.overwrite_armed = None;
                }
            }
        }
        PickerEvent::Changed
    }

    /// Handles a pointer event over the list area `list_rect`; a double click
    /// opens a folder or confirms a file.
    pub fn on_pointer(&mut self, fs: &impl PickerFs, list_rect: Rect, ev: PointerEvent, now_ms: u64) -> PickerEvent {
        let before = self.list.selected;
        match self.list.on_pointer(list_rect, ev, self.entries.len(), now_ms) {
            ListEvent::Ignored => PickerEvent::None,
            ListEvent::Changed => {
                if self.list.selected != before
                    && let Some(i) = self.list.selected
                {
                    self.select_row(i);
                }
                PickerEvent::Changed
            }
            ListEvent::Activated(i) => {
                self.select_row(i);
                match self.entries.get(i).cloned() {
                    Some(entry) if entry.is_dir => {
                        self.navigate(fs, &entry.name);
                        PickerEvent::Changed
                    }
                    Some(_) => self.confirm(fs),
                    None => PickerEvent::None,
                }
            }
        }
    }

    /// Where the list is drawn inside `bounds` (pass this to [`Self::on_pointer`]).
    pub fn list_rect(&self, bounds: Rect) -> Rect {
        let footer = 34 + if self.error.is_some() { 22 } else { 0 };
        Rect::new(bounds.x, bounds.y + 32, bounds.w, (bounds.h - 32 - footer).max(0))
    }

    /// Draws the folder path, list, name box and error line in `bounds`.
    pub fn paint(&mut self, canvas: &mut Canvas<'_>, bounds: Rect, theme: &Theme) {
        let path_rect = Rect::new(bounds.x, bounds.y, bounds.w, 28);
        canvas.draw_text_in(Fonts::BODY_MEDIUM, path_rect, Align::Left, &self.dir, palette::text());
        let list = self.list_rect(bounds);
        canvas.fill_rounded_rect(list, metrics::CONTROL_RADIUS, palette::surface_sunken());
        self.list.clamp(self.entries.len(), list.h);
        for index in self.list.visible_rows(self.entries.len(), list.h) {
            let entry = &self.entries[index];
            let rect = self.list.row_rect(list, index);
            let label = if entry.is_dir { alloc::format!("{}/", entry.name) } else { entry.name.clone() };
            list_row(canvas, rect, &label, self.list.selected == Some(index), self.list.hover == Some(index), theme);
        }
        if self.entries.is_empty() {
            canvas.draw_text_in(Fonts::BODY, list.inset(10), Align::Left, "This folder has nothing to choose", palette::text_dim());
        }
        let name_rect = Rect::new(bounds.x, list.bottom() + 6, bounds.w, 28);
        self.name.paint(canvas, name_rect, if self.mode == PickerMode::Folder { "Folder (empty = this one)" } else { "File name" }, theme);
        if let Some(error) = &self.error {
            canvas.draw_text_in(
                Fonts::SMALL,
                Rect::new(bounds.x, name_rect.bottom() + 2, bounds.w, 18),
                Align::Left,
                error,
                palette::danger(),
            );
        }
        let _ = widgets::Interaction::default();
        let _ = textsel::ellipsize;
    }
}

/// A [`FilePicker`] in a centred panel with a title and Cancel / confirm
/// buttons, drawn over a dimmed window. It owns the pointer and the keyboard
/// while it is open: the application stops sending events to what is underneath.
pub struct PickerModal {
    pub picker: FilePicker,
    title: String,
    pressed: Option<bool>,
}

impl PickerModal {
    pub fn new(fs: &impl PickerFs, mode: PickerMode, start: &str, filter: &[&str], title: &str) -> Self {
        Self { picker: FilePicker::new(fs, mode, start, filter), title: String::from(title), pressed: None }
    }

    /// The panel, the picker body, the Cancel button and the confirm button for
    /// a window of size `screen`.
    pub fn layout(screen: Rect) -> (Rect, Rect, Rect, Rect) {
        let w = (screen.w - 24).clamp(240, 560);
        let h = (screen.h - 24).clamp(200, 380);
        let panel = Rect::new(screen.x + (screen.w - w) / 2, screen.y + (screen.h - h) / 2, w, h);
        let body = Rect::new(panel.x + 16, panel.y + 44, w - 32, h - 44 - 60);
        let confirm = Rect::new(panel.right() - 16 - 96, panel.bottom() - 16 - 32, 96, 32);
        let cancel = Rect::new(confirm.x - 8 - 96, confirm.y, 96, 32);
        (panel, body, cancel, confirm)
    }

    pub fn on_key(&mut self, fs: &impl PickerFs, ev: KeyEvent) -> PickerEvent {
        self.picker.on_key(fs, ev)
    }

    /// Pointer events: a press and release on the same button chooses it.
    pub fn on_pointer(&mut self, fs: &impl PickerFs, screen: Rect, ev: PointerEvent, now_ms: u64) -> PickerEvent {
        use stoat_gfx::geom::Point;
        use stoat_input::{Button, PointerKind};
        let (_, body, cancel, confirm) = Self::layout(screen);
        let at = Point::new(ev.x, ev.y);
        let over = if cancel.contains(at) {
            Some(false)
        } else if confirm.contains(at) {
            Some(true)
        } else {
            None
        };
        match ev.kind {
            PointerKind::ButtonDown(Button::Left) if over.is_some() => {
                self.pressed = over;
                PickerEvent::Changed
            }
            PointerKind::ButtonUp(Button::Left) if self.pressed.is_some() => {
                let pressed = self.pressed.take();
                match (pressed, over) {
                    (Some(a), Some(b)) if a == b => {
                        if a {
                            self.picker.confirm(fs)
                        } else {
                            PickerEvent::Cancelled
                        }
                    }
                    _ => PickerEvent::Changed,
                }
            }
            _ => {
                let list = self.picker.list_rect(body);
                self.picker.on_pointer(fs, list, ev, now_ms)
            }
        }
    }

    pub fn paint(&mut self, canvas: &mut Canvas<'_>, screen: Rect, theme: &Theme) {
        use stoat_gfx::color::Color;
        use widgets::{ButtonKind, Interaction};
        let (panel, body, cancel, confirm) = Self::layout(screen);
        canvas.fill_rect(screen, Color::BLACK.with_alpha(140));
        canvas.fill_rounded_rect(panel, metrics::RADIUS_LG, palette::surface_raised());
        canvas.stroke_rounded_rect(panel, metrics::RADIUS_LG, 1, palette::border_strong());
        canvas.draw_text_in(
            Fonts::TITLE,
            Rect::new(panel.x + 16, panel.y + 10, panel.w - 32, 28),
            Align::Left,
            &self.title,
            palette::text(),
        );
        self.picker.paint(canvas, body, theme);
        let state = |on: bool| Interaction::new(false, self.pressed == Some(on));
        widgets::button(canvas, cancel, "Cancel", ButtonKind::Normal, state(false), theme);
        let label = if self.picker.mode() == PickerMode::SaveFile { "Save" } else { "Open" };
        widgets::button(canvas, confirm, label, ButtonKind::Primary, state(true), theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stoat_input::Modifiers;

    /// A small fake filesystem.
    struct Fake {
        dirs: Vec<&'static str>,
        files: Vec<&'static str>,
    }

    impl PickerFs for Fake {
        fn list(&self, dir: &str) -> Result<Vec<PickerEntry>, String> {
            if !self.is_dir(dir) {
                return Err(String::from("not found"));
            }
            let prefix = if dir == "/" { String::from("/") } else { alloc::format!("{dir}/") };
            let mut out = Vec::new();
            for (list, is_dir) in [(&self.dirs, true), (&self.files, false)] {
                for p in list.iter() {
                    if let Some(rest) = p.strip_prefix(prefix.as_str())
                        && !rest.is_empty()
                        && !rest.contains('/')
                    {
                        out.push(PickerEntry { name: String::from(rest), is_dir });
                    }
                }
            }
            Ok(out)
        }
        fn is_dir(&self, p: &str) -> bool {
            p == "/" || self.dirs.contains(&p)
        }
        fn exists(&self, p: &str) -> bool {
            self.is_dir(p) || self.files.contains(&p)
        }
    }

    fn fake() -> Fake {
        Fake {
            dirs: alloc::vec!["/home", "/home/stoat", "/home/stoat/Docs", "/tmp"],
            files: alloc::vec![
                "/home/stoat/a.txt",
                "/home/stoat/B.TXT",
                "/home/stoat/c.png",
                "/home/stoat/.hidden.txt",
                "/home/stoat/Docs/n.md",
                "/home/stoat/日本語.txt"
            ],
        }
    }

    fn key(key: Key, c: Option<char>) -> KeyEvent {
        KeyEvent { key, character: c, pressed: true, repeat: false, modifiers: Modifiers::empty() }
    }

    fn type_text(p: &mut FilePicker, fs: &Fake, text: &str) {
        for c in text.chars() {
            p.on_key(fs, key(Key::A, Some(c)));
        }
    }

    fn names(p: &FilePicker) -> Vec<String> {
        p.entries().iter().map(|e| e.name.clone()).collect()
    }

    #[test]
    fn listing_shows_folders_first_and_hides_dotfiles() {
        let fs = fake();
        let p = FilePicker::new(&fs, PickerMode::OpenFile, "/home/stoat", &[]);
        assert_eq!(names(&p), ["Docs", "a.txt", "B.TXT", "c.png", "日本語.txt"]);
        assert_eq!(p.dir(), "/home/stoat");
    }

    #[test]
    fn the_type_filter_hides_other_files_but_keeps_folders() {
        let fs = fake();
        let p = FilePicker::new(&fs, PickerMode::OpenFile, "/home/stoat", &["txt", ".MD"]);
        assert_eq!(names(&p), ["Docs", "a.txt", "B.TXT", "日本語.txt"]);
    }

    #[test]
    fn keyboard_navigation_descends_and_returns() {
        let fs = fake();
        let mut p = FilePicker::new(&fs, PickerMode::OpenFile, "/home/stoat", &[]);
        p.on_key(&fs, key(Key::Down, None));
        assert_eq!(p.list.selected, Some(0), "Docs is selected");
        p.on_key(&fs, key(Key::Enter, None));
        assert_eq!(p.dir(), "/home/stoat/Docs");
        assert_eq!(names(&p), ["n.md"]);
        p.on_key(&fs, key(Key::Backspace, None));
        assert_eq!(p.dir(), "/home/stoat", "Backspace in an empty name box goes up");
        let mut alt_up = key(Key::Up, None);
        alt_up.modifiers = Modifiers::ALT;
        p.on_key(&fs, alt_up);
        assert_eq!(p.dir(), "/home");
    }

    #[test]
    fn open_requires_an_existing_file_and_reports_errors() {
        let fs = fake();
        let mut p = FilePicker::new(&fs, PickerMode::OpenFile, "/home/stoat", &[]);
        assert_eq!(p.confirm(&fs), PickerEvent::Changed);
        assert!(p.error().unwrap().contains("Type or choose"));
        type_text(&mut p, &fs, "nope.txt");
        assert_eq!(p.on_key(&fs, key(Key::Enter, None)), PickerEvent::Changed);
        assert!(p.error().unwrap().contains("does not exist"));
        p.name.field.set_text("a.txt");
        assert_eq!(p.on_key(&fs, key(Key::Enter, None)), PickerEvent::Chosen(String::from("/home/stoat/a.txt")));
        // A UTF-8 name round-trips exactly.
        p.name.field.set_text("日本語.txt");
        assert_eq!(p.confirm(&fs), PickerEvent::Chosen(String::from("/home/stoat/日本語.txt")));
    }

    #[test]
    fn selecting_a_file_fills_the_name_and_enter_chooses_it() {
        let fs = fake();
        let mut p = FilePicker::new(&fs, PickerMode::OpenFile, "/home/stoat", &[]);
        p.on_key(&fs, key(Key::Down, None));
        p.on_key(&fs, key(Key::Down, None));
        assert_eq!(p.name.text, "a.txt");
        assert_eq!(p.on_key(&fs, key(Key::Enter, None)), PickerEvent::Chosen(String::from("/home/stoat/a.txt")));
    }

    #[test]
    fn invalid_paths_are_rejected_safely() {
        let fs = fake();
        let mut p = FilePicker::new(&fs, PickerMode::OpenFile, "/home/stoat", &[]);
        for bad in ["a\u{0}b", "..", "x\ty", "//", "a/../../../../.."] {
            p.name.field.set_text("");
            p.name.field.text = String::from(bad);
            p.name.field.caret = p.name.field.text.len();
            let event = p.confirm(&fs);
            assert!(
                !matches!(event, PickerEvent::Chosen(ref chosen) if !fs.exists(chosen)),
                "{bad:?} must not produce a nonexistent choice"
            );
        }
        // Confirming a folder name navigates into it (above), so use a fresh picker here.
        let mut p = FilePicker::new(&fs, PickerMode::OpenFile, "/home/stoat", &[]);
        assert!(!p.navigate(&fs, "/does/not/exist"));
        assert_eq!(p.dir(), "/home/stoat", "a failed navigation leaves the folder as it was");
        assert!(p.error().unwrap().contains("not a folder"));
        // Climbing past the root is clamped by path normalisation.
        assert!(p.navigate(&fs, "../../../.."));
        assert_eq!(p.dir(), "/");
    }

    #[test]
    fn save_asks_before_replacing_and_checks_the_extension() {
        let fs = fake();
        let mut p = FilePicker::new(&fs, PickerMode::SaveFile, "/home/stoat", &["txt"]);
        p.name.field.set_text("new.png");
        assert_eq!(p.confirm(&fs), PickerEvent::Changed);
        assert!(p.error().unwrap().contains(".txt"));
        p.name.field.set_text("a.txt");
        assert_eq!(p.confirm(&fs), PickerEvent::Changed, "an existing file needs a second Enter");
        assert!(p.error().unwrap().contains("already exists"));
        assert_eq!(p.confirm(&fs), PickerEvent::Chosen(String::from("/home/stoat/a.txt")));
        p.name.field.set_text("fresh.txt");
        assert_eq!(p.confirm(&fs), PickerEvent::Chosen(String::from("/home/stoat/fresh.txt")));
        // Editing the name disarms an earlier overwrite warning.
        p.name.field.set_text("a.txt");
        p.confirm(&fs);
        p.on_key(&fs, key(Key::A, Some('x')));
        p.name.field.set_text("a.txt");
        assert_eq!(p.confirm(&fs), PickerEvent::Changed);
    }

    #[test]
    fn folder_mode_picks_a_folder() {
        let fs = fake();
        let mut p = FilePicker::new(&fs, PickerMode::Folder, "/home/stoat", &[]);
        assert_eq!(names(&p), ["Docs"], "only folders are listed");
        assert_eq!(p.confirm(&fs), PickerEvent::Chosen(String::from("/home/stoat")), "empty name means this folder");
        p.on_key(&fs, key(Key::Down, None));
        let mut shift_enter = key(Key::Enter, None);
        shift_enter.modifiers = Modifiers::SHIFT;
        assert_eq!(p.on_key(&fs, shift_enter), PickerEvent::Chosen(String::from("/home/stoat/Docs")));
        p.name.field.set_text("a.txt");
        assert_eq!(p.confirm(&fs), PickerEvent::Changed);
        assert!(p.error().unwrap().contains("not a folder"));
    }

    #[test]
    fn escape_cancels() {
        let fs = fake();
        let mut p = FilePicker::new(&fs, PickerMode::OpenFile, "/tmp", &[]);
        assert_eq!(p.on_key(&fs, key(Key::Escape, None)), PickerEvent::Cancelled);
    }
}
