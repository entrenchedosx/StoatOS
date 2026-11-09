//! Tiger Notes: a plain-text editor backed by the virtual file system.

use alloc::format;
use alloc::string::String;

use tiger_gfx::canvas::Canvas;
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect, Size};
use tiger_input::{Button, Key, KeyEvent, Modifiers, PointerEvent, PointerKind};
use tiger_util::scroll;
use tiger_util::textbuf::{Pos, TextBuffer, TextHistory};
use tiger_vfs::path;

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::clipboard;
use crate::ui::cursor::CursorKind;
use crate::ui::menu::{ContextMenu, MenuEvent, MenuItem};
use crate::ui::theme::{Fonts, palette};
use crate::ui::widgets::{self, ButtonKind, Interaction};

const TOOLBAR_H: i32 = 46;
const STATUS_H: i32 = 26;
const HOME: &str = "/home/tiger";
/// Largest file the editor will load.
const MAX_FILE_BYTES: usize = 1024 * 1024;
const TAB_WIDTH: usize = 4;
const DOUBLE_CLICK_MS: u64 = 450;
/// Typing pauses longer than this start a new undo step.
const UNDO_PAUSE_MS: u64 = 1200;

/// An action that needs a second press because it would lose data.
#[derive(Clone, PartialEq, Eq)]
enum Armed {
    New,
    Open(String),
    Overwrite(String),
}

/// The kind of the last text edit, for grouping edits into undo steps.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Typing,
    Backspace,
    Delete,
}

/// The previous edit: a following edit of the same kind at the position where
/// it left the cursor, soon enough, joins its undo step.
#[derive(Clone, Copy)]
struct EditRun {
    kind: EditKind,
    at_ms: u64,
    cursor: Pos,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Focus {
    Editor,
    Path,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    New,
    Open,
    Save,
    PathField,
    Editor,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Info,
    Ok,
    Error,
}

struct Layout {
    new: Rect,
    open: Rect,
    save: Rect,
    path: Rect,
    editor: Rect,
    status: Rect,
}

impl Layout {
    fn new(size: Size) -> Self {
        let y = 7;
        Self {
            new: Rect::new(10, y, 62, 32),
            open: Rect::new(78, y, 62, 32),
            save: Rect::new(146, y, 62, 32),
            path: Rect::new(220, y, (size.w - 230).max(60), 32),
            editor: Rect::new(0, TOOLBAR_H, size.w, (size.h - TOOLBAR_H - STATUS_H).max(0)),
            status: Rect::new(0, size.h - STATUS_H, size.w, STATUS_H),
        }
    }

    fn target_at(&self, p: Point) -> Option<Target> {
        [
            (self.new, Target::New),
            (self.open, Target::Open),
            (self.save, Target::Save),
            (self.path, Target::PathField),
            (self.editor, Target::Editor),
        ]
        .into_iter()
        .find(|(r, _)| r.contains(p))
        .map(|(_, t)| t)
    }
}

pub struct Notes {
    buffer: TextBuffer,
    history: TextHistory,
    /// Text of the path field.
    path_text: String,
    /// Caret in the path field, as a character index.
    path_caret: usize,
    /// The whole path is selected: typing or pasting replaces it.
    path_selected: bool,
    /// File the buffer was loaded from / last saved to.
    file: Option<String>,
    focus: Focus,
    status: String,
    tone: Tone,
    scroll_line: usize,
    scroll_col: usize,
    size: Size,
    blink: bool,
    window_focused: bool,
    selecting: bool,
    hover: Option<Target>,
    pressed: Option<Target>,
    last_click: Option<(u64, Pos)>,
    /// A second press of the same action confirms it: replacing the document
    /// with another, starting a new one, or overwriting a different file.
    armed: Option<Armed>,
    close_dialog: bool,
    close_discard: bool,
    menu: ContextMenu,
    last_edit: Option<EditRun>,
    /// A failure to announce as a desktop notification after the current event.
    pending_notice: Option<String>,
    /// Shift state as of the last key event; the pointer carries no modifiers.
    shift_down: bool,
    /// Consecutive clicks on the same position (double click selects a word,
    /// triple click a line).
    click_run: u8,
}

impl Notes {
    pub fn new(arg: Option<&str>) -> Self {
        let mut notes = Self {
            buffer: TextBuffer::new(),
            history: TextHistory::new(&TextBuffer::new()),
            path_text: format!("{HOME}/"),
            path_caret: HOME.len() + 1,
            path_selected: false,
            file: None,
            focus: Focus::Editor,
            status: String::from("Ctrl+S saves to the path above. Ctrl+Z undoes; Ctrl+Y redoes."),
            tone: Tone::Info,
            scroll_line: 0,
            scroll_col: 0,
            size: AppKind::Notes.default_size(),
            blink: true,
            window_focused: true,
            selecting: false,
            hover: None,
            pressed: None,
            last_click: None,
            armed: None,
            close_dialog: false,
            close_discard: false,
            menu: ContextMenu::default(),
            last_edit: None,
            pending_notice: None,
            shift_down: false,
            click_run: 0,
        };
        if let Some(arg) = arg {
            notes.path_text = String::from(arg);
            notes.path_caret = arg.chars().count();
            notes.open_path();
        }
        notes
    }

    fn set_status(&mut self, tone: Tone, text: impl Into<String>) {
        self.tone = tone;
        self.status = text.into();
        // Failures are logged too: they are what a user is told, and the
        // automated desktop tests read them back from the serial console.
        if tone == Tone::Error {
            crate::log::info!("notes", "error shown: {}", self.status);
        }
    }

    fn resolved_path(&self) -> Result<String, ()> {
        path::normalize(HOME, self.path_text.trim()).map_err(|_| ())
    }

    /// Loads the file named in the path field.
    fn open_path(&mut self) {
        let Ok(full) = self.resolved_path() else {
            return self.set_status(Tone::Error, "That is not a valid path");
        };
        // Opening replaces the document: unsaved edits would be lost, so ask first.
        if self.buffer.is_modified() && self.armed.as_ref() != Some(&Armed::Open(full.clone())) {
            self.armed = Some(Armed::Open(full.clone()));
            return self.set_status(Tone::Error, "Unsaved changes. Press Open again to discard them and open the file, or Save first.");
        }
        let result = crate::fs::with(|vfs| {
            let meta = vfs.metadata(&full)?;
            if meta.kind == tiger_vfs::NodeKind::Directory {
                return Err(tiger_vfs::VfsError::IsADirectory);
            }
            if meta.size as usize > MAX_FILE_BYTES {
                return Err(tiger_vfs::VfsError::NoSpace);
            }
            vfs.read_file(&full)
        });
        match result {
            Ok(bytes) if bytes.contains(&0) => self.set_status(Tone::Error, format!("{full} looks like a binary file; not opened")),
            Ok(bytes) => {
                self.buffer = TextBuffer::from_text(&String::from_utf8_lossy(&bytes));
                self.history = TextHistory::new(&self.buffer);
                self.file = Some(full.clone());
                self.path_text = full.clone();
                self.path_caret = self.path_text.chars().count();
                self.scroll_line = 0;
                self.scroll_col = 0;
                self.focus = Focus::Editor;
                self.armed = None;
                self.set_status(Tone::Ok, format!("Opened {full} ({} bytes)", bytes.len()));
                crate::log::info!("notes", "opened {full} ({} bytes) hash={:#x}", bytes.len(), content_hash(&bytes));
            }
            Err(e) => self.set_status(Tone::Error, format!("Cannot open {full}: {e}")),
        }
    }

    fn save(&mut self) {
        let Ok(full) = self.resolved_path() else {
            return self.set_status(Tone::Error, "Enter a valid file path first");
        };
        if self.path_text.trim().ends_with('/') || crate::fs::with(|vfs| vfs.is_dir(&full)) {
            self.focus = Focus::Path;
            return self.set_status(Tone::Error, "Type a file name after the folder path, then save");
        }
        // Saving under a different name must not silently replace another file.
        let other_file_exists = self.file.as_deref() != Some(full.as_str()) && crate::fs::with(|vfs| vfs.exists(&full));
        if other_file_exists && self.armed.as_ref() != Some(&Armed::Overwrite(full.clone())) {
            self.armed = Some(Armed::Overwrite(full.clone()));
            return self.set_status(Tone::Error, format!("{full} already exists. Press Save again to replace it."));
        }
        let text = self.buffer.to_text();
        match crate::fs::with(|vfs| vfs.write_file(&full, text.as_bytes())) {
            Ok(()) => {
                self.history.mark_saved(&mut self.buffer);
                self.armed = None;
                self.focus = Focus::Editor;
                self.path_selected = false;
                self.file = Some(full.clone());
                self.path_text = full.clone();
                self.path_caret = self.path_text.chars().count();
                self.set_status(Tone::Ok, format!("Saved {full} ({} bytes)", text.len()));
                crate::log::info!("notes", "saved {full} ({} bytes) hash={:#x}", text.len(), content_hash(text.as_bytes()));
            }
            Err(e) => {
                // Unsaved work is at risk: make sure it is noticed.
                self.pending_notice = Some(format!("Cannot save {full}: {e}"));
                self.set_status(Tone::Error, format!("Cannot save {full}: {e}"))
            }
        }
    }

    fn new_document(&mut self) {
        if self.buffer.is_modified() && self.armed != Some(Armed::New) {
            self.armed = Some(Armed::New);
            return self.set_status(Tone::Error, "Unsaved changes. Press New again to discard them, or Save first.");
        }
        self.buffer = TextBuffer::new();
        self.history = TextHistory::new(&self.buffer);
        self.file = None;
        // The new document has no file yet: saving must ask for a name instead of
        // silently overwriting the previous document.
        self.path_text = format!("{HOME}/");
        self.path_caret = self.path_text.chars().count();
        self.last_edit = None;
        self.scroll_line = 0;
        self.scroll_col = 0;
        self.armed = None;
        self.focus = Focus::Editor;
        self.set_status(Tone::Info, "New document. To save it, type a file name in the path box and press Ctrl+S");
    }

    fn close_dialog_rects(&self) -> (Rect, [Rect; 3]) {
        let rect = Rect::new((self.size.w - 340) / 2, (self.size.h - 156) / 2, 340, 156);
        let buttons = [
            Rect::new(rect.x + 18, rect.y + 106, 92, 32),
            Rect::new(rect.x + 124, rect.y + 106, 92, 32),
            Rect::new(rect.x + 230, rect.y + 106, 92, 32),
        ];
        (rect, buttons)
    }

    fn close_action(&mut self, action: usize, ctx: &mut AppCtx) {
        match action {
            0 => {
                self.save();
                if !self.buffer.is_modified() {
                    self.close_dialog = false;
                    ctx.request(super::Request::CloseWindow);
                } else {
                    self.close_dialog = false;
                }
            }
            1 => {
                self.close_discard = true;
                self.close_dialog = false;
                ctx.request(super::Request::CloseWindow);
            }
            _ => {
                self.close_dialog = false;
                self.set_status(Tone::Info, "Close cancelled; document remains open");
            }
        }
    }

    /* ----------------------------------------------------------- geometry */

    fn metrics(&self) -> (i32, i32, i32) {
        let face = Fonts::MONO;
        (face.cell_width(), face.line_height + 3, self.gutter_width())
    }

    fn gutter_width(&self) -> i32 {
        let digits = format!("{}", self.buffer.line_count()).len().max(2) as i32;
        digits * Fonts::MONO.cell_width() + 22
    }

    fn visible_rows(&self) -> usize {
        let layout = Layout::new(self.size);
        let (_, line_h, _) = self.metrics();
        ((layout.editor.h - 8) / line_h).max(1) as usize
    }

    fn visible_cols(&self) -> usize {
        let layout = Layout::new(self.size);
        let (cell, _, gutter) = self.metrics();
        ((layout.editor.w - gutter - 24) / cell).max(1) as usize
    }

    fn ensure_cursor_visible(&mut self) {
        let rows = self.visible_rows();
        let cols = self.visible_cols();
        let cur = self.buffer.cursor();
        if cur.line < self.scroll_line {
            self.scroll_line = cur.line;
        } else if cur.line >= self.scroll_line + rows {
            self.scroll_line = cur.line + 1 - rows;
        }
        if cur.col < self.scroll_col {
            self.scroll_col = cur.col;
        } else if cur.col >= self.scroll_col + cols {
            self.scroll_col = cur.col + 1 - cols;
        }
        self.blink = true;
    }

    fn pos_at(&self, p: Point) -> Pos {
        let layout = Layout::new(self.size);
        let (cell, line_h, gutter) = self.metrics();
        let row = ((p.y - layout.editor.y - 4).max(0) / line_h) as usize;
        let line = (self.scroll_line + row).min(self.buffer.line_count() - 1);
        let col = (p.x - gutter - 10 + cell / 2).max(0) / cell;
        Pos::new(line, (self.scroll_col + col as usize).min(self.buffer.line(line).len()))
    }

    /* -------------------------------------------------------------- input */

    fn key(&mut self, ev: KeyEvent, ctx: &mut AppCtx) {
        self.shift_down = ev.modifiers.shift();
        if !ev.pressed {
            return;
        }
        if self.menu.is_open() {
            let outcome = self.menu.on_key(ev);
            if outcome == MenuEvent::Ignored {
                self.menu.close();
            } else {
                return self.menu_event(outcome, ctx);
            }
        }
        let m = ev.modifiers;
        // Shortcuts that work in both fields.
        if m.ctrl() {
            match ev.key {
                Key::S if m.shift() => {
                    // Save As: choose the path, then save to it.
                    self.focus = Focus::Path;
                    self.path_selected = false;
                    self.path_caret = self.path_text.chars().count();
                    self.set_status(Tone::Info, "Save As: edit the path above, then press Ctrl+S");
                    return;
                }
                Key::S => return self.save(),
                Key::N => return self.new_document(),
                Key::O | Key::L => {
                    self.focus = Focus::Path;
                    self.path_selected = true;
                    self.path_caret = self.path_text.chars().count();
                    return;
                }
                _ => {}
            }
        }
        match self.focus {
            Focus::Path => self.path_key(ev),
            Focus::Editor => self.editor_key(ev, ctx),
        }
    }

    fn path_key(&mut self, ev: KeyEvent) {
        let mut chars: alloc::vec::Vec<char> = self.path_text.chars().collect();
        // Replaces the selection (if any) before an edit.
        let replace_selection = |chars: &mut alloc::vec::Vec<char>, caret: &mut usize, selected: &mut bool| {
            if core::mem::take(selected) {
                chars.clear();
                *caret = 0;
            }
        };
        if ev.modifiers.ctrl() {
            match ev.key {
                Key::A => {
                    self.path_selected = true;
                    self.path_caret = chars.len();
                }
                Key::C if self.path_selected => clipboard::set(&self.path_text),
                Key::X if self.path_selected => {
                    clipboard::set(&self.path_text);
                    replace_selection(&mut chars, &mut self.path_caret, &mut self.path_selected);
                }
                Key::V => {
                    replace_selection(&mut chars, &mut self.path_caret, &mut self.path_selected);
                    for c in clipboard::get().chars().filter(|c| !c.is_control()) {
                        if chars.len() < 1024 {
                            chars.insert(self.path_caret, c);
                            self.path_caret += 1;
                        }
                    }
                }
                _ => {}
            }
            self.path_text = chars.into_iter().collect();
            self.blink = true;
            return;
        }
        match ev.key {
            Key::Enter | Key::KeypadEnter => return self.open_path(),
            Key::Escape | Key::Tab => {
                self.focus = Focus::Editor;
                self.path_selected = false;
            }
            Key::Backspace | Key::Delete if self.path_selected => {
                replace_selection(&mut chars, &mut self.path_caret, &mut self.path_selected)
            }
            Key::Backspace if self.path_caret > 0 => {
                self.path_caret -= 1;
                chars.remove(self.path_caret);
            }
            Key::Delete if self.path_caret < chars.len() => {
                chars.remove(self.path_caret);
            }
            Key::Left => {
                self.path_caret = self.path_caret.saturating_sub(1);
                self.path_selected = false;
            }
            Key::Right => {
                self.path_caret = (self.path_caret + 1).min(chars.len());
                self.path_selected = false;
            }
            Key::Home => {
                self.path_caret = 0;
                self.path_selected = false;
            }
            Key::End => {
                self.path_caret = chars.len();
                self.path_selected = false;
            }
            _ => {
                if let Some(c) = ev.character.filter(|c| !c.is_control()) {
                    replace_selection(&mut chars, &mut self.path_caret, &mut self.path_selected);
                    if chars.len() < 1024 {
                        chars.insert(self.path_caret, c);
                        self.path_caret += 1;
                    }
                }
            }
        }
        self.path_text = chars.into_iter().collect();
        self.blink = true;
    }

    fn editor_key(&mut self, ev: KeyEvent, ctx: &mut AppCtx) {
        let m = ev.modifiers;
        let extend = m.shift();
        let rows = self.visible_rows() as isize;
        if m.ctrl() && matches!(ev.key, Key::Z | Key::Y) {
            let redo = ev.key == Key::Y || extend;
            let changed = if redo { self.history.redo(&mut self.buffer) } else { self.history.undo(&mut self.buffer) };
            let action = if redo { "redo" } else { "undo" };
            self.set_status(Tone::Info, if changed { format!("{action}: restored document") } else { format!("Nothing to {action}") });
            if changed {
                crate::log::info!(
                    "notes",
                    "{action}: {} bytes hash={:#x}",
                    self.buffer.to_text().len(),
                    content_hash(self.buffer.to_text().as_bytes())
                );
            }
            self.armed = None;
            self.last_edit = None;
            return self.ensure_cursor_visible();
        }
        // Keep a snapshot only for keys which can edit. One key action (such
        // as indentation or replacing a selection) becomes one undo step.
        let editing = if m.ctrl() {
            matches!(ev.key, Key::X | Key::V)
        } else {
            matches!(ev.key, Key::Backspace | Key::Delete | Key::Enter | Key::KeypadEnter | Key::Tab)
                || ev.character.is_some_and(|c| !c.is_control())
        };
        let before = editing.then(|| self.buffer.clone());
        let cursor_before = self.buffer.cursor();
        let had_selection = self.buffer.selection().is_some();
        if m.ctrl() {
            match ev.key {
                Key::A => self.buffer.select_all(),
                Key::C => {
                    if let Some(text) = self.buffer.selected_text() {
                        clipboard::set(&text);
                        self.set_status(Tone::Info, format!("Copied {} characters", text.chars().count()));
                    } else {
                        let pos = self.buffer.cursor();
                        crate::log::info!("notes", "copy ignored: no selection at line={} col={}", pos.line, pos.col);
                    }
                }
                Key::X => {
                    if let Some(text) = self.buffer.selected_text() {
                        clipboard::set(&text);
                        self.buffer.delete_selection();
                    }
                }
                Key::V => {
                    let text = clipboard::get();
                    self.buffer.insert_str(&text);
                }
                Key::Left => self.buffer.word_left(extend),
                Key::Right => self.buffer.word_right(extend),
                Key::Home => self.buffer.buffer_start(extend),
                Key::End => self.buffer.buffer_end(extend),
                _ => {}
            }
            if let Some(before) = before {
                self.history.record(before, &mut self.buffer);
            }
            self.last_edit = None;
            self.armed = None;
            return self.ensure_cursor_visible();
        }
        match ev.key {
            Key::Left => self.buffer.move_left(extend),
            Key::Right => self.buffer.move_right(extend),
            Key::Up => self.buffer.move_vertical(-1, extend),
            Key::Down => self.buffer.move_vertical(1, extend),
            Key::PageUp => self.buffer.move_vertical(-rows, extend),
            Key::PageDown => self.buffer.move_vertical(rows, extend),
            Key::Home => self.buffer.home(extend),
            Key::End => self.buffer.end(extend),
            Key::Backspace => self.buffer.backspace(),
            Key::Delete => self.buffer.delete(),
            Key::Enter | Key::KeypadEnter => {
                // Auto-indent: carry the current line's leading spaces over.
                let indent = self.buffer.line(self.buffer.cursor().line).iter().take_while(|c| **c == ' ').count();
                self.buffer.insert_char('\n');
                for _ in 0..indent {
                    self.buffer.insert_char(' ');
                }
            }
            Key::Tab => {
                let col = self.buffer.cursor().col;
                for _ in 0..(TAB_WIDTH - col % TAB_WIDTH) {
                    self.buffer.insert_char(' ');
                }
            }
            Key::Escape => {}
            _ => {
                if let Some(c) = ev.character.filter(|c| !c.is_control()) {
                    self.buffer.insert_char(c);
                }
            }
        }
        if let Some(before) = before {
            // Plain typing, and runs of Backspace or Delete, are grouped: one
            // undo step per word or burst, not per keystroke.
            let kind = match ev.key {
                Key::Backspace => Some(EditKind::Backspace),
                Key::Delete => Some(EditKind::Delete),
                _ if ev.character.is_some_and(|c| !c.is_control()) && ev.key != Key::Tab => Some(EditKind::Typing),
                _ => None,
            };
            let starts_word = ev.character.is_some_and(|c| !c.is_whitespace())
                && cursor_before.col > 0
                && self.buffer.line(cursor_before.line).get(cursor_before.col - 1).is_some_and(|c| c.is_whitespace());
            let merge = !had_selection
                && !starts_word
                && matches!((kind, self.last_edit), (Some(k), Some(run))
                    if run.kind == k && run.cursor == cursor_before && ctx.now_ms.saturating_sub(run.at_ms) <= UNDO_PAUSE_MS);
            self.history.record_merged(before, &mut self.buffer, merge);
            self.last_edit = kind.map(|kind| EditRun { kind, at_ms: ctx.now_ms, cursor: self.buffer.cursor() });
        } else {
            self.last_edit = None;
        }
        self.armed = None;
        self.ensure_cursor_visible();
    }

    /// Context menu for the editor: what can be done with the selection and history.
    fn open_menu(&mut self, anchor: Point) {
        let has_selection = self.buffer.selection().is_some();
        let selected = |item: MenuItem| if has_selection { item } else { item.disabled() };
        let undo = MenuItem::new("Undo", "Ctrl+Z");
        let redo = MenuItem::new("Redo", "Ctrl+Y");
        let items = alloc::vec![
            if self.history.can_undo() { undo } else { undo.disabled() },
            if self.history.can_redo() { redo } else { redo.disabled() },
            selected(MenuItem::new("Cut", "Ctrl+X")).separated(),
            selected(MenuItem::new("Copy", "Ctrl+C")),
            MenuItem::new("Paste", "Ctrl+V"),
            MenuItem::new("Select all", "Ctrl+A").separated(),
        ];
        self.menu.open(items, anchor, Rect::new(0, 0, self.size.w, self.size.h));
        let rect = self.menu.rect();
        crate::log::info!("notes", "context menu opened at ({},{}) rect={},{},{},{}", anchor.x, anchor.y, rect.x, rect.y, rect.w, rect.h);
    }

    fn menu_event(&mut self, event: MenuEvent, ctx: &mut AppCtx) {
        match event {
            MenuEvent::Chosen(index) => {
                crate::log::info!("notes", "context menu chose entry {index}");
                let (key, modifiers) = match index {
                    0 => (Key::Z, Modifiers::CTRL),
                    1 => (Key::Y, Modifiers::CTRL),
                    2 => (Key::X, Modifiers::CTRL),
                    3 => (Key::C, Modifiers::CTRL),
                    4 => (Key::V, Modifiers::CTRL),
                    _ => (Key::A, Modifiers::CTRL),
                };
                self.focus = Focus::Editor;
                self.editor_key(KeyEvent { key, pressed: true, repeat: false, modifiers, character: None }, ctx);
            }
            MenuEvent::Dismissed => crate::log::info!("notes", "context menu dismissed"),
            MenuEvent::Ignored | MenuEvent::Changed => {}
        }
        ctx.invalidate();
    }

    fn pointer(&mut self, ev: PointerEvent, ctx: &mut AppCtx) {
        let p = Point::new(ev.x, ev.y);
        let layout = Layout::new(self.size);
        if self.menu.is_open() {
            let outcome = self.menu.on_pointer(ev);
            return self.menu_event(outcome, ctx);
        }
        match ev.kind {
            PointerKind::Move => {
                let hover = layout.target_at(p);
                if hover != self.hover {
                    self.hover = hover;
                }
                if self.selecting && ev.buttons.left() {
                    // Dragging past the top or bottom edge scrolls while extending.
                    let (_, line_h, _) = self.metrics();
                    if p.y < layout.editor.y && self.scroll_line > 0 {
                        self.scroll_line -= 1;
                    } else if p.y > layout.editor.bottom() - line_h / 2 {
                        let max = scroll::max_offset(self.buffer.line_count() as i32, self.visible_rows() as i32);
                        self.scroll_line = (self.scroll_line + 1).min(max as usize);
                    }
                    let pos = self.pos_at(p);
                    self.buffer.set_cursor(pos, true);
                    self.blink = true;
                }
            }
            PointerKind::ButtonDown(Button::Right) if layout.editor.contains(p) => {
                self.focus = Focus::Editor;
                self.selecting = false;
                self.open_menu(p);
            }
            PointerKind::ButtonDown(Button::Left) => {
                self.pressed = layout.target_at(p);
                match self.pressed {
                    Some(Target::PathField) => {
                        self.focus = Focus::Path;
                        self.path_selected = false;
                        let face = Fonts::BODY;
                        let rel = p.x - layout.path.x - 10;
                        let mut caret = 0;
                        let mut width = 0;
                        for (i, c) in self.path_text.chars().enumerate() {
                            let w = face.text_width(&alloc::string::ToString::to_string(&c));
                            if rel < width + w / 2 {
                                break;
                            }
                            width += w;
                            caret = i + 1;
                        }
                        self.path_caret = caret;
                    }
                    Some(Target::Editor) => {
                        self.focus = Focus::Editor;
                        let pos = self.pos_at(p);
                        let repeated =
                            matches!(self.last_click, Some((at, last)) if last == pos && ctx.now_ms.saturating_sub(at) <= DOUBLE_CLICK_MS);
                        self.click_run = if repeated { (self.click_run + 1).min(3) } else { 1 };
                        self.last_click = Some((ctx.now_ms, pos));
                        match self.click_run {
                            2 => {
                                self.buffer.set_cursor(pos, false);
                                self.buffer.word_left(false);
                                self.buffer.word_right(true);
                            }
                            3 => {
                                // Triple click selects the whole line.
                                self.buffer.set_cursor(Pos::new(pos.line, 0), false);
                                self.buffer.end(true);
                                self.click_run = 0;
                            }
                            _ => {
                                // Shift+click extends the selection from the caret.
                                self.buffer.set_cursor(pos, self.shift_down);
                                self.selecting = true;
                            }
                        }
                        self.last_edit = None;
                        self.ensure_cursor_visible();
                    }
                    _ => {}
                }
            }
            PointerKind::ButtonUp(Button::Left) => {
                self.selecting = false;
                let released_on = layout.target_at(p);
                if self.pressed == released_on {
                    match released_on {
                        Some(Target::New) => self.new_document(),
                        Some(Target::Open) => self.open_path(),
                        Some(Target::Save) => self.save(),
                        _ => {}
                    }
                }
                self.pressed = None;
            }
            PointerKind::Scroll(notches) => {
                let max = scroll::max_offset(self.buffer.line_count() as i32, self.visible_rows() as i32);
                self.scroll_line = (self.scroll_line as i32 - notches * 3).clamp(0, max) as usize;
            }
            _ => {}
        }
        ctx.invalidate();
    }
}

fn content_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(14_695_981_039_346_656_037u64, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(1_099_511_628_211))
}

impl App for Notes {
    fn kind(&self) -> AppKind {
        AppKind::Notes
    }

    fn title(&self) -> String {
        let name = self.file.as_deref().and_then(|f| path::split_parent(f).map(|(_, n)| n)).unwrap_or("Untitled");
        format!("{}{} — Tiger Notes", name, if self.buffer.is_modified() { " •" } else { "" })
    }

    fn tick_interval_ms(&self) -> Option<u64> {
        Some(530)
    }

    fn request_close(&mut self, _now_ms: u64) -> bool {
        if self.buffer.is_modified() && !self.close_discard {
            self.close_dialog = true;
            self.selecting = false;
            self.set_status(Tone::Error, "Unsaved document: choose Save, Discard or Cancel");
            false
        } else {
            true
        }
    }

    fn cursor_at(&self, p: Point) -> CursorKind {
        if self.close_dialog {
            return CursorKind::Arrow;
        }
        let layout = Layout::new(self.size);
        if layout.editor.contains(p) || layout.path.contains(p) { CursorKind::IBeam } else { CursorKind::Arrow }
    }

    fn take_notice(&mut self) -> Option<(String, String)> {
        self.pending_notice.take().map(|summary| (String::from("Document not saved"), summary))
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        if self.close_dialog {
            match *event {
                AppEvent::Key(ev) => {
                    if ev.pressed {
                        match ev.key {
                            Key::S | Key::Enter | Key::KeypadEnter => self.close_action(0, ctx),
                            Key::D => self.close_action(1, ctx),
                            Key::C | Key::Escape => self.close_action(2, ctx),
                            _ => {}
                        }
                    }
                    ctx.invalidate();
                    return;
                }
                AppEvent::Pointer(ev) => {
                    if ev.kind == PointerKind::ButtonUp(Button::Left)
                        && let Some(action) = self.close_dialog_rects().1.iter().position(|rect| rect.contains(Point::new(ev.x, ev.y)))
                    {
                        self.close_action(action, ctx);
                    }
                    ctx.invalidate();
                    return;
                }
                _ => {}
            }
        }
        match *event {
            AppEvent::Key(ev) => self.key(ev, ctx),
            AppEvent::Pointer(ev) => return self.pointer(ev, ctx),
            AppEvent::PointerLeft => self.hover = None,
            AppEvent::FocusChanged(focused) => {
                self.window_focused = focused;
                self.blink = true;
                // Modifier releases seen elsewhere never reach this window, and a
                // context menu must not stay open over a window that lost focus.
                self.shift_down = false;
                self.selecting = false;
                self.menu.close();
            }
            AppEvent::Resized(size) => {
                self.size = size;
                self.ensure_cursor_visible();
            }
            AppEvent::Tick => {
                if self.window_focused {
                    self.blink = !self.blink;
                } else if !self.blink {
                    self.blink = true;
                } else {
                    return;
                }
            }
            AppEvent::Drag { .. } => {}
        }
        ctx.invalidate();
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        self.size = canvas.size();
        let layout = Layout::new(self.size);
        let theme = ctx.theme;
        canvas.clear(palette::SURFACE);
        self.paint_content(canvas, ctx, &layout);
        self.menu.paint(canvas, theme);
    }
}

impl Notes {
    fn paint_content(&mut self, canvas: &mut Canvas, ctx: &PaintCtx, layout: &Layout) {
        let theme = ctx.theme;

        // Toolbar.
        canvas.fill_rect(Rect::new(0, 0, self.size.w, TOOLBAR_H), palette::SURFACE_RAISED);
        canvas.hline(0, TOOLBAR_H - 1, self.size.w, palette::BORDER);
        let state = |t: Target| Interaction::new(self.hover == Some(t), self.pressed == Some(t) && self.hover == Some(t));
        widgets::button(canvas, layout.new, "New", ButtonKind::Normal, state(Target::New), theme);
        widgets::button(canvas, layout.open, "Open", ButtonKind::Normal, state(Target::Open), theme);
        widgets::button(canvas, layout.save, "Save", ButtonKind::Primary, state(Target::Save), theme);
        let caret_byte = self.path_text.char_indices().nth(self.path_caret).map_or(self.path_text.len(), |(i, _)| i);
        widgets::text_input(
            canvas,
            layout.path,
            &self.path_text,
            "/path/to/file",
            Some(caret_byte),
            self.focus == Focus::Path && ctx.focused && self.blink,
            theme,
        );
        if self.path_selected && self.focus == Focus::Path {
            canvas.fill_rounded_rect(layout.path.inset_xy(8, 5), 3, theme.accent.with_alpha(65));
        }

        // Editor.
        let editor = layout.editor;
        let (cell, line_h, gutter) = self.metrics();
        canvas.fill_rect(editor, palette::SURFACE_SUNKEN);
        canvas.fill_rect(Rect::new(editor.x, editor.y, gutter, editor.h), palette::SURFACE.darken(20));
        canvas.vline(gutter, editor.y, editor.h, palette::BORDER);

        let face = Fonts::MONO;
        let rows = self.visible_rows();
        let cols = self.visible_cols();
        let cursor = self.buffer.cursor();
        let selection = self.buffer.selection();
        let mut view = canvas.clipped(editor);
        for row in 0..rows {
            let line = self.scroll_line + row;
            if line >= self.buffer.line_count() {
                break;
            }
            let y = editor.y + 4 + row as i32 * line_h;
            let baseline = y + (line_h + face.cap_height()) / 2;
            let text_x = gutter + 10;

            if line == cursor.line && selection.is_none() {
                view.fill_rect(Rect::new(gutter + 1, y, editor.w - gutter - 1, line_h), Color::WHITE.with_alpha(9));
            }
            // Selection highlight for this line.
            if let Some((start, end)) = selection
                && line >= start.line
                && line <= end.line
            {
                let len = self.buffer.line(line).len();
                let from = if line == start.line { start.col } else { 0 };
                let to = if line == end.line { end.col } else { len + 1 }; // +1: also mark the line break
                let x0 = text_x + (from as i32 - self.scroll_col as i32) * cell;
                let x1 = text_x + (to as i32 - self.scroll_col as i32) * cell;
                view.fill_rect(Rect::from_ltrb(x0.max(gutter + 1), y, x1.max(gutter + 1), y + line_h), theme.accent.with_alpha(78));
            }
            // Line number.
            let number = format!("{}", line + 1);
            let nx = gutter - 12 - number.len() as i32 * cell;
            let num_color = if line == cursor.line { palette::TEXT_DIM } else { palette::TEXT_FAINT };
            view.draw_text_grid(face, nx, baseline, &number, num_color);
            // Text, clipped to the editor so long lines do not spill into the gutter.
            let chars = self.buffer.line(line);
            let visible: String = chars.iter().skip(self.scroll_col).take(cols + 1).collect();
            let mut text_view = view.clipped(Rect::new(gutter + 1, editor.y, editor.w - gutter - 1, editor.h));
            text_view.draw_text_grid(face, text_x, baseline, &visible, palette::TEXT);
        }
        // Caret.
        if ctx.focused
            && self.focus == Focus::Editor
            && self.blink
            && cursor.line >= self.scroll_line
            && cursor.line < self.scroll_line + rows
        {
            let x = gutter + 10 + (cursor.col as i32 - self.scroll_col as i32) * cell;
            let y = editor.y + 4 + (cursor.line - self.scroll_line) as i32 * line_h;
            if x > gutter {
                view.fill_rect(Rect::new(x, y + 1, 2, line_h - 2), theme.accent_hi);
            }
        }
        // Scrollbar.
        if let Some((start, len)) = scroll::thumb(editor.h - 8, self.buffer.line_count() as i32, rows as i32, self.scroll_line as i32) {
            let track = Rect::new(editor.right() - 10, editor.y + 4, 6, editor.h - 8);
            widgets::scrollbar(&mut view, track, Rect::new(track.x, track.y + start, track.w, len), false, theme);
        }

        // Status bar.
        let status = layout.status;
        canvas.fill_rect(status, palette::SURFACE_RAISED);
        canvas.hline(0, status.y, status.w, palette::BORDER);
        let tone_color = match self.tone {
            Tone::Info => palette::TEXT_DIM,
            Tone::Ok => palette::SUCCESS,
            Tone::Error => palette::DANGER,
        };
        let position = format!(
            "Ln {}, Col {}   {} chars   {}",
            cursor.line + 1,
            cursor.col + 1,
            self.buffer.char_count(),
            if self.buffer.is_modified() { "modified" } else { "saved" }
        );
        let pos_w = Fonts::SMALL.text_width(&position) + 24;
        canvas.draw_text_in(
            Fonts::SMALL,
            Rect::new(status.x + 12, status.y, status.w - pos_w - 12, status.h),
            Align::Left,
            &self.status,
            tone_color,
        );
        canvas.draw_text_in(
            Fonts::SMALL,
            Rect::new(status.right() - pos_w, status.y, pos_w - 12, status.h),
            Align::Right,
            &position,
            palette::TEXT_FAINT,
        );
        if self.close_dialog {
            canvas.fill_rect(canvas.bounds(), Color::BLACK.with_alpha(150));
            let (dialog, buttons) = self.close_dialog_rects();
            canvas.fill_rect(dialog, palette::SURFACE_RAISED);
            canvas.stroke_rect(dialog, 1, palette::BORDER_STRONG);
            canvas.draw_text_in(
                Fonts::BODY,
                Rect::new(dialog.x + 18, dialog.y + 14, 304, 28),
                Align::Left,
                "Save changes before closing?",
                palette::TEXT,
            );
            canvas.draw_text_in(
                Fonts::SMALL,
                Rect::new(dialog.x + 18, dialog.y + 48, 304, 40),
                Align::Left,
                "S: Save   D: Discard   Esc: Cancel",
                palette::TEXT_DIM,
            );
            for (i, label) in ["Save", "Discard", "Cancel"].into_iter().enumerate() {
                widgets::button(
                    canvas,
                    buttons[i],
                    label,
                    if i == 0 { ButtonKind::Primary } else { ButtonKind::Normal },
                    Interaction::new(false, false),
                    theme,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::settings::Settings;

    fn press(notes: &mut Notes, settings: &mut Settings, now: u64, key: Key, character: Option<char>, modifiers: Modifiers) {
        let event = AppEvent::Key(KeyEvent { key, character, pressed: true, repeat: false, modifiers });
        notes.on_event(&event, &mut AppCtx::new(now, settings));
    }

    fn type_text(notes: &mut Notes, settings: &mut Settings, start: u64, text: &str) -> u64 {
        let mut now = start;
        for c in text.chars() {
            let key = if c == ' ' { Key::Space } else { Key::A };
            press(notes, settings, now, key, Some(c), Modifiers::empty());
            now += 30;
        }
        now
    }

    #[test]
    fn typing_is_undone_a_word_at_a_time() {
        let mut notes = Notes::new(None);
        let mut settings = Settings::default();
        let now = type_text(&mut notes, &mut settings, 0, "one two");
        assert_eq!(notes.buffer.to_text(), "one two");
        press(&mut notes, &mut settings, now, Key::Z, None, Modifiers::CTRL);
        assert_eq!(notes.buffer.to_text(), "one ", "the last word goes first");
        press(&mut notes, &mut settings, now, Key::Z, None, Modifiers::CTRL);
        assert_eq!(notes.buffer.to_text(), "");
    }

    #[test]
    fn a_pause_in_typing_starts_a_new_undo_step() {
        let mut notes = Notes::new(None);
        let mut settings = Settings::default();
        let now = type_text(&mut notes, &mut settings, 0, "abc");
        type_text(&mut notes, &mut settings, now + 5_000, "def");
        press(&mut notes, &mut settings, now + 6_000, Key::Z, None, Modifiers::CTRL);
        assert_eq!(notes.buffer.to_text(), "abc");
    }

    #[test]
    fn redo_follows_a_grouped_undo() {
        let mut notes = Notes::new(None);
        let mut settings = Settings::default();
        let now = type_text(&mut notes, &mut settings, 0, "hello");
        press(&mut notes, &mut settings, now, Key::Z, None, Modifiers::CTRL);
        assert_eq!(notes.buffer.to_text(), "");
        press(&mut notes, &mut settings, now, Key::Y, None, Modifiers::CTRL);
        assert_eq!(notes.buffer.to_text(), "hello");
        press(&mut notes, &mut settings, now, Key::Z, None, Modifiers::CTRL);
        let mut both = Modifiers::CTRL;
        both.insert(Modifiers::SHIFT);
        press(&mut notes, &mut settings, now, Key::Z, None, both);
        assert_eq!(notes.buffer.to_text(), "hello", "Ctrl+Shift+Z also redoes");
    }

    #[test]
    fn moving_the_caret_between_words_ends_a_group() {
        let mut notes = Notes::new(None);
        let mut settings = Settings::default();
        let mut now = type_text(&mut notes, &mut settings, 0, "ab");
        press(&mut notes, &mut settings, now, Key::Left, None, Modifiers::empty());
        now += 30;
        type_text(&mut notes, &mut settings, now, "X");
        assert_eq!(notes.buffer.to_text(), "aXb");
        press(&mut notes, &mut settings, now + 40, Key::Z, None, Modifiers::CTRL);
        assert_eq!(notes.buffer.to_text(), "ab");
    }

    #[test]
    fn a_new_document_forgets_the_old_file_name() {
        let mut notes = Notes::new(None);
        notes.file = Some(String::from("/home/tiger/old.txt"));
        notes.path_text = String::from("/home/tiger/old.txt");
        notes.new_document();
        assert!(notes.file.is_none());
        assert_eq!(notes.path_text, "/home/tiger/", "Save must ask for a new name, not reuse the old one");
    }

    #[test]
    fn unsaved_changes_are_not_replaced_by_one_press_of_new() {
        let mut notes = Notes::new(None);
        let mut settings = Settings::default();
        type_text(&mut notes, &mut settings, 0, "keep me");
        notes.new_document();
        assert_eq!(notes.buffer.to_text(), "keep me");
        assert!(notes.armed == Some(Armed::New));
        notes.new_document();
        assert_eq!(notes.buffer.to_text(), "");
    }
}
