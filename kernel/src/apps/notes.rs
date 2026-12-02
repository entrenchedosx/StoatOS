//! Stoat Notes: a plain-text editor backed by the virtual file system.

use alloc::format;
use alloc::string::String;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::color::Color;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_input::{Button, Key, KeyEvent, Modifiers, PointerEvent, PointerKind};
use stoat_util::field::Field;
use stoat_util::scroll;
use stoat_util::textbuf::{Pos, TextBuffer, TextHistory};
use stoat_util::textsel;
use stoat_vfs::path;

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::clipboard;
use crate::dialog::{Dialog, DialogEvent};
use crate::picker::{PickerEntry, PickerEvent, PickerFs, PickerModal, PickerMode};
use crate::ui::cursor::CursorKind;
use crate::ui::menu::{ContextMenu, MenuEvent, MenuItem};
use crate::ui::theme::{Fonts, metrics, palette};
use crate::ui::widgets::{self, ButtonKind, Interaction};

const TOOLBAR_H: i32 = 46;
const STATUS_H: i32 = 26;
const HOME: &str = "/home/stoat";
/// Largest file the editor will load.
const MAX_FILE_BYTES: usize = 1024 * 1024;
const TAB_WIDTH: usize = 4;
const DOUBLE_CLICK_MS: u64 = 450;
/// Typing pauses longer than this start a new undo step.
const UNDO_PAUSE_MS: u64 = 1200;

/// Byte offset of character column `col` (or the end of the string).
#[cfg(feature = "shaped-notes")]
fn byte_at_char(text: &str, col: usize) -> usize {
    text.char_indices().nth(col).map_or(text.len(), |(index, _)| index)
}

/// Character column containing byte offset `byte`.
#[cfg(feature = "shaped-notes")]
fn char_at_byte(text: &str, byte: usize) -> usize {
    text.char_indices().take_while(|(index, _)| *index < byte).count()
}

/// The file system as the shared picker sees it.
struct NotesFs;

impl PickerFs for NotesFs {
    fn list(&self, dir: &str) -> Result<alloc::vec::Vec<PickerEntry>, String> {
        crate::fs::with(|vfs| vfs.read_dir(dir))
            .map(|entries| {
                entries.into_iter().map(|e| PickerEntry { name: e.name, is_dir: e.kind == stoat_vfs::NodeKind::Directory }).collect()
            })
            .map_err(|e| format!("Cannot read {dir}: {e}"))
    }
    fn is_dir(&self, path: &str) -> bool {
        crate::fs::with(|vfs| vfs.is_dir(path))
    }
    fn exists(&self, path: &str) -> bool {
        crate::fs::with(|vfs| vfs.exists(path))
    }
}

/// A modal window layer over the editor: the file picker or a confirmation.
enum Modal {
    Picker {
        picker: PickerModal,
        save: bool,
    },
    /// Opening `path` would discard unsaved edits.
    Discard {
        dialog: Dialog,
        path: String,
    },
}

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
    /// The Find, Replace-with and Go-to-line fields of the bar above the editor.
    Find,
    Replace,
    Goto,
}

/// Which bar is open above the editor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Bar {
    Closed,
    Find,
    Replace,
    Goto,
}

/// Where the controls of the bar are.
struct BarRects {
    find: Rect,
    replace: Rect,
    prev: Rect,
    next: Rect,
    case: Rect,
    close: Rect,
    replace_one: Rect,
    replace_all: Rect,
}

/// One display row of the editor: a slice of a line.
#[derive(Clone, Copy)]
struct RowDraw {
    line: usize,
    /// First and last-plus-one character drawn.
    start: usize,
    end: usize,
    /// First display row of its line (the line number is drawn here).
    first: bool,
    /// Last display row of its line.
    last: bool,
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
    /// The Find / Replace / Go to line bar (empty when closed).
    bar: Rect,
    editor: Rect,
    status: Rect,
}

impl Layout {
    fn new(size: Size, bar_h: i32) -> Self {
        let y = 7;
        let top = TOOLBAR_H + bar_h;
        Self {
            new: Rect::new(10, y, 62, 32),
            open: Rect::new(78, y, 62, 32),
            save: Rect::new(146, y, 62, 32),
            path: Rect::new(220, y, (size.w - 230).max(60), 32),
            bar: Rect::new(0, TOOLBAR_H, size.w, bar_h),
            editor: Rect::new(0, top, size.w, (size.h - top - STATUS_H).max(0)),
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
    modal: Option<Modal>,
    menu: ContextMenu,
    last_edit: Option<EditRun>,
    /// A failure to announce as a desktop notification after the current event.
    pending_notice: Option<String>,
    /// Shift state as of the last key event; the pointer carries no modifiers.
    shift_down: bool,
    /// Consecutive clicks on the same position (double click selects a word,
    /// triple click a line).
    click_run: u8,
    /// Long lines wrap at the window edge instead of scrolling sideways. This
    /// changes only how the document is drawn, never its text.
    wrap: bool,
    /// Display row within `scroll_line` at the top of a wrapped view.
    scroll_sub: usize,
    bar: Bar,
    find: Field,
    replace: Field,
    goto: Field,
    match_case: bool,
    /// Last Find outcome shown in the bar, e.g. "3 of 12".
    find_note: String,
    /// Native FreeType/HarfBuzz engine for the editor text. Present only in the
    /// shaped-notes userspace build and only when the mono face loaded.
    #[cfg(feature = "shaped-notes")]
    text: Option<stoat_text::FontSet>,
    /// The first shaped row's glyph/cache report has been logged.
    #[cfg(feature = "shaped-notes")]
    text_reported: bool,
    /// A right-to-left row has reported its bidi resolution.
    #[cfg(feature = "shaped-notes")]
    bidi_reported: bool,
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
            modal: None,
            close_discard: false,
            menu: ContextMenu::default(),
            last_edit: None,
            pending_notice: None,
            shift_down: false,
            click_run: 0,
            wrap: false,
            scroll_sub: 0,
            bar: Bar::Closed,
            find: Field::new(),
            replace: Field::new(),
            goto: Field::new(),
            match_case: false,
            find_note: String::new(),
            #[cfg(feature = "shaped-notes")]
            text: None,
            #[cfg(feature = "shaped-notes")]
            text_reported: false,
            #[cfg(feature = "shaped-notes")]
            bidi_reported: false,
        };
        #[cfg(feature = "shaped-notes")]
        notes.init_text_engine();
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

    /// Loads the native text engine in the shaped-notes build. A missing or
    /// malformed font is not fatal: the editor keeps the bitmap path.
    #[cfg(feature = "shaped-notes")]
    fn init_text_engine(&mut self) {
        const MONO: &str = "/usr/share/fonts/stoat/JetBrainsMono-Regular.ttf";
        /// An installed Arabic face for fallback; absent on a system without it,
        /// in which case Arabic text reports missing glyphs rather than vanishing.
        const ARABIC: &str = "/usr/share/fonts/stoat/NotoNaskhArabic-Regular.ttf";
        /// The packaged build carries its faces in the application's own
        /// `share/` directory, so an installed copy works on a system whose
        /// read-only font directory has no scalable faces at all.
        const PACKAGED: &str = "/home/stoat/Applications/stoat.notes.text/share";
        /// The same bound the typography fixture and fontdemo use.
        const MAX_FONT_BYTES: usize = 16 * 1024 * 1024;
        let read = |path: &str| -> Option<alloc::vec::Vec<u8>> {
            crate::fs::with(|vfs| {
                let meta = vfs.metadata(path).ok()?;
                if meta.kind != stoat_vfs::NodeKind::File || meta.size as usize > MAX_FONT_BYTES {
                    return None;
                }
                vfs.read_file(path).ok()
            })
        };
        let mono = read(MONO).or_else(|| read(&format!("{PACKAGED}/JetBrainsMono-Regular.ttf")));
        let Some(mono) = mono else {
            return crate::log::info!("notes", "shaped text unavailable: cannot read {MONO}; using bitmap glyphs");
        };
        let mut engine = match stoat_text::FontSet::new(Fonts::MONO.px) {
            Ok(engine) => engine,
            Err(error) => return crate::log::info!("notes", "shaped text unavailable: engine error {error}; using bitmap glyphs"),
        };
        if let Err(error) = engine.add_face(mono) {
            return crate::log::info!("notes", "shaped text unavailable: FreeType rejected {MONO} (error {error}); using bitmap glyphs");
        }
        let mut fallback = 0;
        if let Some(arabic) = read(ARABIC).or_else(|| read(&format!("{PACKAGED}/NotoNaskhArabic-Regular.ttf")))
            && engine.add_face(arabic).is_ok()
        {
            fallback = 1;
        }
        let (major, minor, patch) = engine.ft_version();
        crate::log::info!(
            "notes",
            "shaped text engine: FreeType {}.{}.{} HarfBuzz {} ICU {} px={} cell={} faces={} fallback={}",
            major,
            minor,
            patch,
            engine.hb_version(),
            engine.icu_version(),
            Fonts::MONO.px,
            engine.cell_width(),
            engine.face_count(),
            fallback
        );
        self.text = Some(engine);
    }

    fn resolved_path(&self) -> Result<String, ()> {
        path::normalize(HOME, self.path_text.trim()).map_err(|_| ())
    }

    /// Loads the file named in the path field.
    fn open_path(&mut self) {
        let Ok(full) = self.resolved_path() else {
            return self.set_status(Tone::Error, "That isn't a valid path");
        };
        // Opening replaces the document: unsaved edits would be lost, so ask first.
        if self.buffer.is_modified() && self.armed.as_ref() != Some(&Armed::Open(full.clone())) {
            self.armed = Some(Armed::Open(full.clone()));
            return self.set_status(Tone::Error, "Unsaved changes. Press Open again to discard them and open the file, or Save first.");
        }
        let result = crate::fs::with(|vfs| {
            let meta = vfs.metadata(&full)?;
            if meta.kind == stoat_vfs::NodeKind::Directory {
                return Err(stoat_vfs::VfsError::IsADirectory);
            }
            if meta.size as usize > MAX_FILE_BYTES {
                return Err(stoat_vfs::VfsError::NoSpace);
            }
            vfs.read_file(&full)
        });
        match result {
            Ok(bytes) if bytes.contains(&0) => self.set_status(Tone::Error, format!("{full} isn't a text file, so it wasn't opened")),
            Ok(bytes) => {
                self.buffer = TextBuffer::from_text(&String::from_utf8_lossy(&bytes));
                self.history = TextHistory::new(&self.buffer);
                self.file = Some(full.clone());
                self.path_text = full.clone();
                self.path_caret = self.path_text.chars().count();
                self.scroll_line = 0;
                self.scroll_col = 0;
                self.scroll_sub = 0;
                self.focus = Focus::Editor;
                self.armed = None;
                self.set_status(Tone::Ok, format!("Opened {full}"));
                crate::log::info!("notes", "opened {full} ({} bytes) hash={:#x}", bytes.len(), content_hash(&bytes));
            }
            Err(e) => self.set_status(Tone::Error, format!("Couldn't open {full}: {}", e.reason())),
        }
    }

    fn save(&mut self) {
        let Ok(full) = self.resolved_path() else {
            return self.set_status(Tone::Error, "Type a file name in the box at the top first");
        };
        if self.path_text.trim().ends_with('/') || crate::fs::with(|vfs| vfs.is_dir(&full)) {
            // No file name yet: choose one in the picker rather than failing.
            return self.open_picker(true);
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
                self.set_status(Tone::Ok, format!("Saved {full}"));
                crate::log::info!("notes", "saved {full} ({} bytes) hash={:#x}", text.len(), content_hash(text.as_bytes()));
            }
            Err(e) => {
                // Unsaved work is at risk: make sure it is noticed.
                self.pending_notice = Some(format!("{full}: {}.", e.reason()));
                self.set_status(Tone::Error, format!("Couldn't save {full}: {}", e.reason()))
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
        self.scroll_sub = 0;
        self.armed = None;
        self.focus = Focus::Editor;
        self.set_status(Tone::Info, "New file. To save it, type a file name in the box at the top and press Ctrl+S");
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
        let layout = self.layout();
        let (_, line_h, _) = self.metrics();
        ((layout.editor.h - 8) / line_h).max(1) as usize
    }

    fn visible_cols(&self) -> usize {
        let layout = self.layout();
        let (cell, _, gutter) = self.metrics();
        ((layout.editor.w - gutter - 24) / cell).max(1) as usize
    }

    fn layout(&self) -> Layout {
        Layout::new(self.size, self.bar_height())
    }

    fn bar_height(&self) -> i32 {
        match self.bar {
            Bar::Closed => 0,
            Bar::Find | Bar::Goto => 42,
            Bar::Replace => 78,
        }
    }

    fn bar_rects(&self) -> BarRects {
        let b = self.layout().bar;
        let right = self.size.w - 10;
        let close = Rect::new(right - 28, b.y + 6, 28, 30);
        let case = Rect::new(close.x - 6 - 40, b.y + 6, 40, 30);
        let next = Rect::new(case.x - 6 - 58, b.y + 6, 58, 30);
        let prev = Rect::new(next.x - 6 - 58, b.y + 6, 58, 30);
        let replace_all = Rect::new(right - 52, b.y + 42, 52, 30);
        let replace_one = Rect::new(replace_all.x - 6 - 72, b.y + 42, 72, 30);
        let width = (prev.x.min(replace_one.x) - 16 - 10).max(60);
        let goto_width = width.min(220);
        BarRects {
            find: Rect::new(10, b.y + 5, if self.bar == Bar::Goto { goto_width } else { width }, 32),
            replace: Rect::new(10, b.y + 41, width, 32),
            prev,
            next,
            case,
            close,
            replace_one,
            replace_all,
        }
    }

    /// The display rows of one line: one row per wrapped piece, or one row
    /// holding the whole line when wrapping is off.
    fn line_rows(&self, line: usize, cols: usize) -> alloc::vec::Vec<(usize, usize)> {
        if !self.wrap {
            return alloc::vec![(0, self.buffer.line(line).len())];
        }
        let text: String = self.buffer.line(line).iter().collect();
        textsel::wrap_rows(&text, cols)
    }

    /// The display row after `(line, sub)`, if any.
    fn row_below(&self, (line, sub): (usize, usize), cols: usize) -> Option<(usize, usize)> {
        if sub + 1 < self.line_rows(line, cols).len() {
            Some((line, sub + 1))
        } else if line + 1 < self.buffer.line_count() {
            Some((line + 1, 0))
        } else {
            None
        }
    }

    /// The display row before `(line, sub)`, if any.
    fn row_above(&self, (line, sub): (usize, usize), cols: usize) -> Option<(usize, usize)> {
        if sub > 0 {
            Some((line, sub - 1))
        } else if line > 0 {
            Some((line - 1, self.line_rows(line - 1, cols).len() - 1))
        } else {
            None
        }
    }

    /// Display row and offset within it of the caret.
    fn cursor_row(&self, cols: usize) -> (usize, usize, usize) {
        let cursor = self.buffer.cursor();
        let rows = self.line_rows(cursor.line, cols);
        let (sub, offset) = textsel::locate(&rows, cursor.col);
        (cursor.line, sub, offset)
    }

    /// What each visible display row shows, top to bottom.
    fn visible_row_list(&self, rows: usize, cols: usize) -> alloc::vec::Vec<RowDraw> {
        let mut list = alloc::vec::Vec::new();
        let mut at = Some((self.scroll_line.min(self.buffer.line_count() - 1), self.scroll_sub));
        while let Some((line, sub)) = at {
            if list.len() >= rows {
                break;
            }
            let pieces = self.line_rows(line, cols);
            let sub = sub.min(pieces.len() - 1);
            let (start, end) = pieces[sub];
            let (start, end) = if self.wrap { (start, end) } else { (self.scroll_col, self.scroll_col + cols + 1) };
            list.push(RowDraw { line, start, end, first: sub == 0, last: sub + 1 == pieces.len() });
            at = if sub + 1 < pieces.len() {
                Some((line, sub + 1))
            } else if line + 1 < self.buffer.line_count() {
                Some((line + 1, 0))
            } else {
                None
            };
        }
        list
    }

    /// Moves the top of the view by `rows` display rows (negative = up).
    fn scroll_rows(&mut self, rows: i32) {
        let cols = self.visible_cols();
        if !self.wrap {
            let max = scroll::max_offset(self.buffer.line_count() as i32, self.visible_rows() as i32);
            self.scroll_line = (self.scroll_line as i32 + rows).clamp(0, max) as usize;
            return;
        }
        let mut top = (self.scroll_line, self.scroll_sub);
        for _ in 0..rows.unsigned_abs() {
            let step = if rows > 0 { self.row_below(top, cols) } else { self.row_above(top, cols) };
            match step {
                Some(next) => top = next,
                None => break,
            }
        }
        (self.scroll_line, self.scroll_sub) = top;
    }

    fn ensure_cursor_visible(&mut self) {
        let rows = self.visible_rows();
        let cols = self.visible_cols();
        let cur = self.buffer.cursor();
        if self.wrap {
            self.scroll_col = 0;
            let (line, sub, _) = self.cursor_row(cols);
            let target = (line, sub);
            let top = (self.scroll_line, self.scroll_sub);
            if target < top {
                (self.scroll_line, self.scroll_sub) = target;
            } else {
                // Walk up from the caret by one view; if the current top is
                // above that point the caret is below the view.
                let mut new_top = target;
                for _ in 1..rows {
                    match self.row_above(new_top, cols) {
                        Some(up) => new_top = up,
                        None => break,
                    }
                }
                if new_top > top {
                    (self.scroll_line, self.scroll_sub) = new_top;
                }
            }
            self.blink = true;
            return;
        }
        self.scroll_sub = 0;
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

    fn pos_at(&mut self, p: Point) -> Pos {
        let layout = self.layout();
        let (cell, line_h, gutter) = self.metrics();
        let row = ((p.y - layout.editor.y - 4).max(0) / line_h) as usize;
        let cols = self.visible_cols();
        let list = self.visible_row_list(row + 1, cols);
        let Some(shown) = list.get(row).or(list.last()).copied() else { return Pos::new(0, 0) };
        let col = ((p.x - gutter - 10 + cell / 2).max(0) / cell) as usize;
        let len = self.buffer.line(shown.line).len();
        // A caret at the end of a wrapped row would belong to the next row.
        let end = if self.wrap && !shown.last { shown.end.saturating_sub(1).max(shown.start) } else { len };
        // Shaped rows are in visual order: map the clicked character cell back
        // to the logical column of the cluster drawn there, so a click on an
        // Arabic run puts the caret at the document position it displays.
        #[cfg(feature = "shaped-notes")]
        {
            let take = if self.wrap { shown.end.saturating_sub(shown.start) } else { cols + 1 };
            let visible: String = self.buffer.line(shown.line).iter().skip(shown.start).take(take).collect();
            if let Some(engine) = self.text.as_mut()
                && let Ok(layout) = engine.shape(&visible, -1)
            {
                let visual = col.min(layout.cluster_count());
                let byte = layout.byte_of_visual(visual);
                let chars = char_at_byte(&visible, byte);
                return Pos::new(shown.line, (shown.start + chars).min(end).min(len));
            }
        }
        Pos::new(shown.line, (shown.start + col).min(end).min(len))
    }

    /* ------------------------------------------------------ find / replace */

    fn open_bar(&mut self, bar: Bar) {
        self.bar = bar;
        self.focus = match bar {
            Bar::Replace | Bar::Find => Focus::Find,
            Bar::Goto => Focus::Goto,
            Bar::Closed => Focus::Editor,
        };
        if matches!(bar, Bar::Find | Bar::Replace)
            && let Some(selected) = self.buffer.selected_text().filter(|t| !t.contains('\n') && !t.is_empty())
        {
            self.find.set_text(&selected);
        }
        self.find.select_all();
        if bar == Bar::Goto {
            self.goto.set_text("");
        }
        self.find_note.clear();
        self.ensure_cursor_visible();
        crate::log::info!(
            "notes",
            "{} bar opened",
            match bar {
                Bar::Find => "find",
                Bar::Replace => "replace",
                Bar::Goto => "go to line",
                Bar::Closed => "no",
            }
        );
    }

    fn close_bar(&mut self) {
        if self.bar != Bar::Closed {
            crate::log::info!("notes", "find bar closed");
        }
        self.bar = Bar::Closed;
        self.focus = Focus::Editor;
        self.ensure_cursor_visible();
    }

    fn matches_in_line(&self, line: usize) -> alloc::vec::Vec<(usize, usize)> {
        if self.find.is_empty() {
            return alloc::vec::Vec::new();
        }
        let text: String = self.buffer.line(line).iter().collect();
        textsel::find_all(&text, &self.find.text, !self.match_case)
    }

    fn all_matches(&self) -> alloc::vec::Vec<(Pos, Pos)> {
        let mut out = alloc::vec::Vec::new();
        for line in 0..self.buffer.line_count() {
            out.extend(self.matches_in_line(line).into_iter().map(|(s, e)| (Pos::new(line, s), Pos::new(line, e))));
        }
        out
    }

    fn select_match(&mut self, (start, end): (Pos, Pos), index: usize, total: usize) {
        self.buffer.set_cursor(start, false);
        self.buffer.set_cursor(end, true);
        self.find_note = format!("{} of {}", index + 1, total);
        self.last_edit = None;
        self.ensure_cursor_visible();
        crate::log::info!("notes", "find: match {} of {} at line={} col={}", index + 1, total, start.line + 1, start.col + 1);
    }

    /// Selects the first match that starts at or after `from`, wrapping to the first.
    fn find_from(&mut self, from: Pos) {
        let matches = self.all_matches();
        if self.find.is_empty() {
            self.find_note.clear();
            return;
        }
        if matches.is_empty() {
            self.find_note = String::from("No matches");
            crate::log::info!("notes", "find: no matches for {:?}", self.find.text);
            return;
        }
        let index = matches.iter().position(|(s, _)| *s >= from).unwrap_or(0);
        self.select_match(matches[index], index, matches.len());
    }

    fn find_step(&mut self, forward: bool) {
        let cursor = self.buffer.cursor();
        let (start, end) = self.buffer.selection().unwrap_or((cursor, cursor));
        if forward {
            self.find_from(end);
        } else {
            let matches = self.all_matches();
            if matches.is_empty() {
                return self.find_from(start);
            }
            let index = matches.iter().rposition(|(_, e)| *e <= start).unwrap_or(matches.len() - 1);
            self.select_match(matches[index], index, matches.len());
        }
    }

    /// Whether the selection is exactly one match of the current query.
    fn selection_is_match(&self) -> bool {
        self.buffer.selection().is_some_and(|(s, e)| s.line == e.line && self.matches_in_line(s.line).contains(&(s.col, e.col)))
    }

    fn replace_current(&mut self) {
        if !self.selection_is_match() {
            return self.find_step(true);
        }
        let before = self.buffer.clone();
        self.buffer.insert_str(&self.replace.text.clone());
        self.history.record(before, &mut self.buffer);
        self.last_edit = None;
        self.armed = None;
        crate::log::info!("notes", "replaced one match");
        self.find_from(self.buffer.cursor());
    }

    fn replace_all(&mut self) {
        if self.find.is_empty() {
            return;
        }
        let before = self.buffer.clone();
        let mut total = 0;
        let mut lines = alloc::vec::Vec::with_capacity(self.buffer.line_count());
        for line in 0..self.buffer.line_count() {
            let text: String = self.buffer.line(line).iter().collect();
            let (new, count) = textsel::replace_all(&text, &self.find.text, &self.replace.text, !self.match_case);
            total += count;
            lines.push(new);
        }
        if total == 0 {
            self.find_note = String::from("No matches");
            return self.set_status(Tone::Info, "Replace all: no matches");
        }
        let cursor = self.buffer.cursor();
        self.buffer = TextBuffer::from_text(&lines.join("\n"));
        self.buffer.set_cursor(cursor, false);
        // The whole operation is one undo step.
        self.history.record(before, &mut self.buffer);
        self.last_edit = None;
        self.armed = None;
        self.find_note = format!("{total} replaced");
        self.set_status(Tone::Ok, format!("Replaced {}", stoat_util::human::count(total, "match")));
        crate::log::info!("notes", "replace all: {total} replacement(s)");
        self.ensure_cursor_visible();
    }

    fn go_to_line(&mut self) {
        let text = self.goto.text.trim();
        let total = self.buffer.line_count();
        match text.parse::<usize>() {
            Ok(n) if (1..=total).contains(&n) => {
                self.buffer.set_cursor(Pos::new(n - 1, 0), false);
                self.close_bar();
                self.set_status(Tone::Info, format!("Line {n}"));
                crate::log::info!("notes", "go to line {n}");
            }
            _ => {
                self.set_status(Tone::Error, format!("Enter a line number from 1 to {total}"));
            }
        }
    }

    /// Editing keys shared by the bar's fields. Returns whether the key was used.
    fn field_key(field: &mut Field, ev: KeyEvent) -> bool {
        let m = ev.modifiers;
        let extend = m.shift();
        if m.ctrl() {
            match ev.key {
                Key::A => field.select_all(),
                Key::C => {
                    if let Some(text) = field.selected_text() {
                        clipboard::set(text);
                    }
                }
                Key::X => {
                    if let Some(text) = field.cut() {
                        clipboard::set(&text);
                    }
                }
                Key::V => field.insert_str(&clipboard::get()),
                Key::Left => field.word_left(extend),
                Key::Right => field.word_right(extend),
                Key::Backspace => {
                    field.word_left(true);
                    field.delete_selection();
                }
                _ => return false,
            }
            return true;
        }
        match ev.key {
            Key::Left => field.left(extend),
            Key::Right => field.right(extend),
            Key::Home => field.home(extend),
            Key::End => field.end(extend),
            Key::Backspace => field.backspace(),
            Key::Delete => field.delete(),
            _ => {
                if m.alt() {
                    return false;
                }
                match ev.character.filter(|c| !c.is_control()) {
                    Some(c) => field.insert_char(c),
                    None => return false,
                }
            }
        }
        true
    }

    fn bar_key(&mut self, ev: KeyEvent) {
        let m = ev.modifiers;
        match ev.key {
            Key::Escape => return self.close_bar(),
            Key::Tab if self.bar == Bar::Replace => {
                self.focus = if self.focus == Focus::Find { Focus::Replace } else { Focus::Find };
                return;
            }
            Key::C if m.alt() => {
                self.match_case = !self.match_case;
                let from = self.buffer.selection().map_or(self.buffer.cursor(), |(s, _)| s);
                return self.find_from(from);
            }
            Key::Enter | Key::KeypadEnter => {
                return match self.focus {
                    Focus::Goto => self.go_to_line(),
                    Focus::Replace if m.ctrl() => self.replace_all(),
                    Focus::Replace => self.replace_current(),
                    _ => self.find_step(!m.shift()),
                };
            }
            Key::F3 => return self.find_step(!m.shift()),
            _ => {}
        }
        let before = self.find.text.clone();
        let used = match self.focus {
            Focus::Replace => Self::field_key(&mut self.replace, ev),
            Focus::Goto => {
                // Only digits make sense here.
                if ev.character.is_some_and(|c| !c.is_ascii_digit()) && !m.ctrl() {
                    return;
                }
                Self::field_key(&mut self.goto, ev)
            }
            _ => Self::field_key(&mut self.find, ev),
        };
        if used && self.focus == Focus::Find && self.find.text != before {
            // Incremental search: keep the current match while the query still matches there.
            let from = self.buffer.selection().map_or(self.buffer.cursor(), |(s, _)| s);
            self.find_from(from);
        }
    }

    fn bar_click(&mut self, p: Point) {
        let r = self.bar_rects();
        if r.close.contains(p) {
            return self.close_bar();
        }
        if self.bar == Bar::Goto {
            if r.find.contains(p) {
                self.focus = Focus::Goto;
            } else if r.next.contains(p) {
                self.go_to_line();
            }
            return;
        }
        if r.find.contains(p) {
            self.focus = Focus::Find;
        } else if self.bar == Bar::Replace && r.replace.contains(p) {
            self.focus = Focus::Replace;
        } else if r.next.contains(p) {
            self.find_step(true);
        } else if r.prev.contains(p) {
            self.find_step(false);
        } else if r.case.contains(p) {
            self.match_case = !self.match_case;
            let from = self.buffer.selection().map_or(self.buffer.cursor(), |(s, _)| s);
            self.find_from(from);
        } else if self.bar == Bar::Replace && r.replace_one.contains(p) {
            self.replace_current();
        } else if self.bar == Bar::Replace && r.replace_all.contains(p) {
            self.replace_all();
        }
    }

    /// Up, down, page and line-edge movement by display row while wrapping.
    fn move_visual(&mut self, delta: isize, extend: bool) {
        let cols = self.visible_cols();
        let (line, sub, offset) = self.cursor_row(cols);
        let mut at = (line, sub);
        for _ in 0..delta.unsigned_abs() {
            let step = if delta > 0 { self.row_below(at, cols) } else { self.row_above(at, cols) };
            match step {
                Some(next) => at = next,
                None => break,
            }
        }
        let rows = self.line_rows(at.0, cols);
        let (start, end) = rows[at.1.min(rows.len() - 1)];
        let last = at.1 + 1 >= rows.len();
        let max = if last { end } else { end.saturating_sub(1).max(start) };
        self.buffer.set_cursor(Pos::new(at.0, (start + offset).min(max)), extend);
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
                Key::S if m.shift() => return self.open_picker(true),
                Key::S => return self.save(),
                Key::N => return self.new_document(),
                Key::O if m.shift() => return self.open_picker(false),
                Key::O | Key::L => {
                    self.focus = Focus::Path;
                    self.path_selected = true;
                    self.path_caret = self.path_text.chars().count();
                    return;
                }
                Key::F => return self.open_bar(Bar::Find),
                Key::H => return self.open_bar(Bar::Replace),
                Key::G => return self.open_bar(Bar::Goto),
                _ => {}
            }
        }
        // Alt+Z toggles word wrap (the text itself is unchanged).
        if m.alt() && ev.key == Key::Z && matches!(self.focus, Focus::Editor | Focus::Find | Focus::Replace | Focus::Goto) {
            return self.toggle_wrap();
        }
        match self.focus {
            Focus::Path => self.path_key(ev),
            Focus::Editor => self.editor_key(ev, ctx),
            Focus::Find | Focus::Replace | Focus::Goto => self.bar_key(ev),
        }
    }

    fn toggle_wrap(&mut self) {
        self.wrap = !self.wrap;
        self.scroll_col = 0;
        self.scroll_sub = 0;
        self.ensure_cursor_visible();
        let cols = self.visible_cols();
        let line = self.buffer.cursor().line;
        crate::log::info!(
            "notes",
            "word wrap {}: line {} spans {} display row(s) at {cols} columns",
            if self.wrap { "on" } else { "off" },
            line + 1,
            self.line_rows(line, cols).len()
        );
        self.set_status(Tone::Info, if self.wrap { "Word wrap on" } else { "Word wrap off" });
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
            Key::Up if self.wrap => self.move_visual(-1, extend),
            Key::Down if self.wrap => self.move_visual(1, extend),
            Key::PageUp if self.wrap => self.move_visual(-rows, extend),
            Key::PageDown if self.wrap => self.move_visual(rows, extend),
            Key::Home if self.wrap => {
                let cols = self.visible_cols();
                let (line, sub, _) = self.cursor_row(cols);
                let start = self.line_rows(line, cols)[sub].0;
                self.buffer.set_cursor(Pos::new(line, start), extend);
            }
            Key::End if self.wrap => {
                let cols = self.visible_cols();
                let (line, sub, _) = self.cursor_row(cols);
                let rows_of = self.line_rows(line, cols);
                let (start, end) = rows_of[sub];
                let stop = if sub + 1 == rows_of.len() { end } else { end.saturating_sub(1).max(start) };
                self.buffer.set_cursor(Pos::new(line, stop), extend);
            }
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
            MenuItem::new(if self.wrap { "Word wrap: on" } else { "Word wrap: off" }, "Alt+Z").separated(),
            MenuItem::new("Find", "Ctrl+F"),
            MenuItem::new("Replace", "Ctrl+H"),
            MenuItem::new("Go to line", "Ctrl+G"),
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
                match index {
                    6 => {
                        return {
                            self.toggle_wrap();
                            ctx.invalidate();
                        };
                    }
                    7 => {
                        return {
                            self.open_bar(Bar::Find);
                            ctx.invalidate();
                        };
                    }
                    8 => {
                        return {
                            self.open_bar(Bar::Replace);
                            ctx.invalidate();
                        };
                    }
                    9 => {
                        return {
                            self.open_bar(Bar::Goto);
                            ctx.invalidate();
                        };
                    }
                    _ => {}
                }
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
        let layout = self.layout();
        if self.menu.is_open() {
            let outcome = self.menu.on_pointer(ev);
            return self.menu_event(outcome, ctx);
        }
        if layout.bar.contains(p) && self.bar != Bar::Closed {
            if ev.kind == PointerKind::ButtonDown(Button::Left) {
                self.bar_click(p);
                self.blink = true;
            }
            return ctx.invalidate();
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
                    if p.y < layout.editor.y {
                        self.scroll_rows(-1);
                    } else if p.y > layout.editor.bottom() - line_h / 2 {
                        self.scroll_rows(1);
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
                        Some(Target::Open) if self.path_text.trim().ends_with('/') => self.open_picker(false),
                        Some(Target::Open) => self.open_path(),
                        Some(Target::Save) => self.save(),
                        _ => {}
                    }
                }
                self.pressed = None;
            }
            PointerKind::Scroll(notches) => self.scroll_rows(-notches * 3),
            _ => {}
        }
        ctx.invalidate();
    }
}

fn content_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(14_695_981_039_346_656_037u64, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(1_099_511_628_211))
}

impl Notes {
    /* ------------------------------------------------------ modal layer */

    fn screen(&self) -> Rect {
        Rect::new(0, 0, self.size.w, self.size.h)
    }

    /// Opens the shared file picker: "Open" or "Save As".
    fn open_picker(&mut self, save: bool) {
        let start = self
            .file
            .as_deref()
            .and_then(|f| path::split_parent(f).map(|(dir, _)| String::from(dir)))
            .unwrap_or_else(|| String::from(HOME));
        let mode = if save { PickerMode::SaveFile } else { PickerMode::OpenFile };
        let mut picker = PickerModal::new(&NotesFs, mode, &start, &[], if save { "Save As" } else { "Open file" });
        if save && let Some((_, name)) = self.file.as_deref().and_then(path::split_parent) {
            picker.picker.name.set_text(name);
        }
        self.menu.close();
        self.selecting = false;
        let (_, body, cancel, _) = PickerModal::layout(self.screen());
        let list = picker.picker.list_rect(body);
        let names: alloc::vec::Vec<String> =
            picker.picker.entries().iter().take(40).map(|e| if e.is_dir { format!("{}/", e.name) } else { e.name.clone() }).collect();
        crate::log::info!(
            "notes",
            "picker opened: {} in {} cancel={},{},{},{} list={},{},{},{} entries=[{}]",
            if save { "save" } else { "open" },
            picker.picker.dir(),
            cancel.x,
            cancel.y,
            cancel.w,
            cancel.h,
            list.x,
            list.y,
            list.w,
            list.h,
            names.join("|")
        );
        self.modal = Some(Modal::Picker { picker, save });
    }

    fn modal_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        let Some(modal) = self.modal.take() else { return };
        let screen = self.screen();
        match modal {
            Modal::Picker { mut picker, save } => {
                let outcome = match *event {
                    AppEvent::Key(ev) => picker.on_key(&NotesFs, ev),
                    AppEvent::Pointer(ev) => picker.on_pointer(&NotesFs, screen, ev, ctx.now_ms),
                    _ => PickerEvent::None,
                };
                match outcome {
                    PickerEvent::Cancelled => {
                        crate::log::info!("notes", "picker cancelled: document unchanged");
                        self.set_status(Tone::Info, "Cancelled: nothing was opened or saved");
                    }
                    PickerEvent::Chosen(full) => {
                        crate::log::info!("notes", "picker chose {full} ({})", if save { "save" } else { "open" });
                        self.picker_chosen(full, save);
                    }
                    PickerEvent::Changed | PickerEvent::None => self.modal = Some(Modal::Picker { picker, save }),
                }
            }
            Modal::Discard { mut dialog, path } => {
                let outcome = match *event {
                    AppEvent::Key(ev) => dialog.on_key(ev),
                    AppEvent::Pointer(ev) => dialog.on_pointer(screen, ev),
                    _ => DialogEvent::None,
                };
                match outcome {
                    DialogEvent::Chosen(1) => {
                        crate::log::info!("notes", "discard dialog: discard and open");
                        self.armed = Some(Armed::Open(path));
                        self.open_path();
                    }
                    DialogEvent::Chosen(_) => {
                        crate::log::info!("notes", "discard dialog: kept editing");
                        self.set_status(Tone::Info, "Kept your unsaved changes");
                    }
                    DialogEvent::Changed | DialogEvent::None => self.modal = Some(Modal::Discard { dialog, path }),
                }
            }
        }
        ctx.invalidate();
    }

    fn picker_chosen(&mut self, full: String, save: bool) {
        self.path_text = full.clone();
        self.path_caret = full.chars().count();
        self.path_selected = false;
        if save {
            // The picker already warned before replacing an existing file.
            if self.file.as_deref() != Some(full.as_str()) && crate::fs::with(|vfs| vfs.exists(&full)) {
                self.armed = Some(Armed::Overwrite(full));
            }
            return self.save();
        }
        if self.buffer.is_modified() {
            let name = full.rsplit('/').next().unwrap_or("the file");
            let message = format!("Opening {name} replaces the document you are editing.");
            let dialog = Dialog::confirm("Discard unsaved changes?", &message, "Discard and open", "Keep editing");
            self.modal = Some(Modal::Discard { dialog, path: full });
        } else {
            self.open_path();
        }
    }

    fn paint_modal(&mut self, canvas: &mut Canvas, theme: &crate::ui::theme::Theme) {
        let screen = self.screen();
        match self.modal.as_mut() {
            Some(Modal::Picker { picker, .. }) => picker.paint(canvas, screen, theme),
            Some(Modal::Discard { dialog, .. }) => dialog.paint(canvas, screen, theme),
            None => {}
        }
    }
}

impl App for Notes {
    fn kind(&self) -> AppKind {
        AppKind::Notes
    }

    fn title(&self) -> String {
        let name = self.file.as_deref().and_then(|f| path::split_parent(f).map(|(_, n)| n)).unwrap_or("Untitled");
        format!("{}{} — Notes", name, if self.buffer.is_modified() { " •" } else { "" })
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
        if self.close_dialog || self.modal.is_some() {
            return CursorKind::Arrow;
        }
        let layout = self.layout();
        if layout.editor.contains(p) || layout.path.contains(p) { CursorKind::IBeam } else { CursorKind::Arrow }
    }

    fn take_notice(&mut self) -> Option<(String, String)> {
        self.pending_notice.take().map(|summary| (String::from("Your changes haven't been saved"), summary))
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
        if self.modal.is_some() {
            match *event {
                AppEvent::Key(_) | AppEvent::Pointer(_) => return self.modal_event(event, ctx),
                AppEvent::PointerLeft | AppEvent::Drag { .. } => return,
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
        let layout = self.layout();
        let theme = ctx.theme;
        canvas.clear(palette::surface());
        self.paint_content(canvas, ctx, &layout);
        self.menu.paint(canvas, theme);
        self.paint_modal(canvas, theme);
    }
}

impl Notes {
    fn paint_content(&mut self, canvas: &mut Canvas, ctx: &PaintCtx, layout: &Layout) {
        let theme = ctx.theme;

        // Toolbar.
        canvas.fill_rect(Rect::new(0, 0, self.size.w, TOOLBAR_H), palette::surface_raised());
        canvas.hline(0, TOOLBAR_H - 1, self.size.w, palette::border());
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
            canvas.fill_rounded_rect(
                layout.path.inset_xy(metrics::SPACE_2, metrics::SPACE_1),
                metrics::RADIUS_XS,
                theme.accent.with_alpha(65),
            );
        }

        // Editor.
        let editor = layout.editor;
        let (cell, line_h, gutter) = self.metrics();
        canvas.fill_rect(editor, palette::surface_sunken());
        canvas.fill_rect(Rect::new(editor.x, editor.y, gutter, editor.h), palette::surface().darken(20));
        canvas.vline(gutter, editor.y, editor.h, palette::border());

        let face = Fonts::MONO;
        let rows = self.visible_rows();
        let cols = self.visible_cols();
        let cursor = self.buffer.cursor();
        let selection = self.buffer.selection();
        let (_, cursor_sub, _) = self.cursor_row(cols);
        let shown = self.visible_row_list(rows, cols);
        let text_x = gutter + 10;
        let mut view = canvas.clipped(editor);
        let mut caret: Option<(i32, i32)> = None;
        let mut sub_of_line = 0usize;
        for (row, draw) in shown.iter().enumerate() {
            let line = draw.line;
            let y = editor.y + 4 + row as i32 * line_h;
            let baseline = y + (line_h + face.cap_height()) / 2;
            let len = self.buffer.line(line).len();
            sub_of_line = if draw.first { 0 } else { sub_of_line + 1 };
            let x_of = |col: usize| text_x + (col as i32 - draw.start as i32) * cell;
            let take = if self.wrap { draw.end - draw.start } else { cols + 1 };
            let visible: String = self.buffer.line(line).iter().skip(draw.start).take(take).collect();
            #[cfg(feature = "shaped-notes")]
            let shaped = match self.text.as_mut().map(|engine| engine.shape(&visible, -1)) {
                Some(Ok(layout)) => Some(layout),
                Some(Err(error)) => {
                    if !self.text_reported {
                        crate::log::info!("notes", "shaped row failed: {error}; using bitmap glyphs for this row");
                        self.text_reported = true;
                    }
                    None
                }
                None => None,
            };

            if line == cursor.line && selection.is_none() && (!self.wrap || sub_of_line == cursor_sub) {
                view.fill_rect(Rect::new(gutter + 1, y, editor.w - gutter - 1, line_h), Color::WHITE.with_alpha(9));
            }
            // Other matches of the search, in the rows on screen only.
            if self.bar != Bar::Closed && !self.find.is_empty() {
                for (from, to) in self.matches_in_line(line) {
                    let (from, to) = (from.max(draw.start), to.min(draw.end.min(len)));
                    if from < to {
                        let rect = Rect::new(x_of(from).max(gutter + 1), y, (to - from) as i32 * cell, line_h);
                        view.fill_rect(rect, Color::rgb(227, 179, 65).with_alpha(80));
                    }
                }
            }
            // Selection highlight for this row.
            if let Some((start, end)) = selection
                && line >= start.line
                && line <= end.line
            {
                let from = if line == start.line { start.col } else { 0 };
                let to = if line == end.line { end.col } else { len + 1 }; // +1: also mark the line break
                let row_end = if draw.last { draw.end.max(len + 1) } else { draw.end };
                let (from, to) = (from.max(draw.start), to.min(row_end));
                if from < to {
                    // A selection is a logical range but is painted in visual
                    // order: a right-to-left run occupies the cells to the left
                    // of its logical start. `visual_range` returns the span.
                    #[cfg(feature = "shaped-notes")]
                    let (v0, v1) = match &shaped {
                        Some(layout) => {
                            let rel_from = byte_at_char(&visible, from.saturating_sub(draw.start));
                            let rel_to = byte_at_char(&visible, to.saturating_sub(draw.start));
                            layout.visual_range(rel_from, rel_to)
                        }
                        None => (from - draw.start, to - draw.start),
                    };
                    #[cfg(not(feature = "shaped-notes"))]
                    let (v0, v1) = (from - draw.start, to - draw.start);
                    if v0 < v1 {
                        let rect = Rect::from_ltrb(text_x + v0 as i32 * cell, y, text_x + v1 as i32 * cell, y + line_h);
                        view.fill_rect(rect, theme.accent.with_alpha(78));
                    }
                }
            }
            // Line number, once per line.
            if draw.first {
                let number = format!("{}", line + 1);
                let nx = gutter - 12 - number.len() as i32 * cell;
                let num_color = if line == cursor.line { palette::text_dim() } else { palette::text_faint() };
                view.draw_text_grid(face, nx, baseline, &number, num_color);
            }
            // Text, clipped to the editor so long lines do not spill into the gutter.
            let mut text_view = view.clipped(Rect::new(gutter + 1, editor.y, editor.w - gutter - 1, editor.h));
            #[cfg(feature = "shaped-notes")]
            {
                let mut drawn = false;
                if let Some(layout) = &shaped
                    && let Some(engine) = self.text.as_mut()
                {
                    engine.draw(&mut text_view, layout, text_x, baseline, cell, palette::text());
                    let stats = engine.cache_stats();
                    drawn = true;
                    if !self.text_reported {
                        crate::log::info!(
                            "notes",
                            "shaped-text first row: glyphs={} clusters={} runs={} missing={} base={} chars={} cache_hits={} misses={} bytes={}",
                            layout.glyph_count(),
                            layout.cluster_count(),
                            layout.info.runs,
                            layout.info.missing,
                            layout.info.base_level,
                            visible.chars().count(),
                            stats.hits,
                            stats.misses,
                            stats.bytes
                        );
                        self.text_reported = true;
                    }
                    if layout.info.base_level == 1 && !self.bidi_reported {
                        crate::log::info!(
                            "notes",
                            "bidi row: base=1 max_level={} runs={} glyphs={} clusters={} missing={}",
                            layout.info.max_level,
                            layout.info.runs,
                            layout.glyph_count(),
                            layout.cluster_count(),
                            layout.info.missing
                        );
                        self.bidi_reported = true;
                    }
                }
                if !drawn {
                    text_view.draw_text_grid(face, text_x, baseline, &visible, palette::text());
                }
            }
            #[cfg(not(feature = "shaped-notes"))]
            text_view.draw_text_grid(face, text_x, baseline, &visible, palette::text());

            if line == cursor.line && caret.is_none() {
                let in_row = if self.wrap { sub_of_line == cursor_sub } else { cursor.col >= draw.start && cursor.col <= draw.end };
                if in_row {
                    // The caret follows the cluster's visual cell, so it sits on
                    // the glyph the document position actually displays.
                    #[cfg(feature = "shaped-notes")]
                    let shaped_x = shaped.as_ref().map(|layout| {
                        let rel = byte_at_char(&visible, cursor.col.saturating_sub(draw.start));
                        text_x + layout.visual_of_byte(rel) as i32 * cell
                    });
                    #[cfg(feature = "shaped-notes")]
                    let x = shaped_x.unwrap_or_else(|| x_of(cursor.col));
                    #[cfg(not(feature = "shaped-notes"))]
                    let x = x_of(cursor.col);
                    caret = Some((x, y));
                }
            }
        }
        // Caret.
        if ctx.focused
            && self.focus == Focus::Editor
            && self.blink
            && let Some((x, y)) = caret
            && x > gutter
        {
            view.fill_rect(Rect::new(x, y + 1, 2, line_h - 2), theme.accent_hi);
        }
        // Scrollbar.
        if let Some((start, len)) = scroll::thumb(editor.h - 8, self.buffer.line_count() as i32, rows as i32, self.scroll_line as i32) {
            let track = Rect::new(editor.right() - 10, editor.y + 4, 6, editor.h - 8);
            widgets::scrollbar(&mut view, track, Rect::new(track.x, track.y + start, track.w, len), false, theme);
        }

        if self.bar != Bar::Closed {
            self.paint_bar(canvas, ctx, layout);
        }

        // Status bar.
        let status = layout.status;
        canvas.fill_rect(status, palette::surface_raised());
        canvas.hline(0, status.y, status.w, palette::border());
        let tone_color = match self.tone {
            Tone::Info => palette::text_dim(),
            Tone::Ok => palette::success(),
            Tone::Error => palette::danger(),
        };
        let position = format!(
            "Ln {}, Col {}   {} chars   {}{}",
            cursor.line + 1,
            cursor.col + 1,
            self.buffer.char_count(),
            if self.wrap { "wrap   " } else { "" },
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
            palette::text_faint(),
        );
        if self.close_dialog {
            canvas.fill_rect(canvas.bounds(), Color::BLACK.with_alpha(150));
            let (dialog, buttons) = self.close_dialog_rects();
            canvas.fill_rect(dialog, palette::surface_raised());
            canvas.stroke_rect(dialog, 1, palette::border_strong());
            canvas.draw_text_in(
                Fonts::BODY,
                Rect::new(dialog.x + 18, dialog.y + 14, 304, 28),
                Align::Left,
                "Save changes before closing?",
                palette::text(),
            );
            canvas.draw_text_in(
                Fonts::SMALL,
                Rect::new(dialog.x + 18, dialog.y + 48, 304, 40),
                Align::Left,
                "S: Save   D: Discard   Esc: Cancel",
                palette::text_dim(),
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

impl Notes {
    fn paint_bar(&self, canvas: &mut Canvas, ctx: &PaintCtx, layout: &Layout) {
        let theme = ctx.theme;
        let r = self.bar_rects();
        canvas.fill_rect(layout.bar, palette::surface_raised());
        canvas.hline(0, layout.bar.bottom() - 1, layout.bar.w, palette::border());
        let field = |canvas: &mut Canvas, rect: Rect, f: &Field, placeholder: &str, focused: bool| {
            if let Some((lo, hi)) = f.selection() {
                let face = Fonts::BODY;
                let x0 = rect.x + 10 + face.text_width(&f.text[..lo]);
                let x1 = rect.x + 10 + face.text_width(&f.text[..hi]);
                canvas.fill_rect(Rect::new(x0, rect.y + 6, (x1 - x0).min(rect.w - 20).max(0), rect.h - 12), theme.accent.with_alpha(70));
            }
            widgets::text_input(canvas, rect, &f.text, placeholder, Some(f.caret), focused && ctx.focused && self.blink, theme);
        };
        let plain = Interaction::new(false, false);
        match self.bar {
            Bar::Goto => {
                field(canvas, r.find, &self.goto, "Line number", self.focus == Focus::Goto);
                widgets::button(canvas, r.next, "Go", ButtonKind::Primary, plain, theme);
            }
            Bar::Find | Bar::Replace => {
                field(canvas, r.find, &self.find, "Find", self.focus == Focus::Find);
                widgets::button(canvas, r.prev, "Prev", ButtonKind::Normal, plain, theme);
                widgets::button(canvas, r.next, "Next", ButtonKind::Normal, plain, theme);
                let case_kind = if self.match_case { ButtonKind::Primary } else { ButtonKind::Normal };
                widgets::button(canvas, r.case, "Aa", case_kind, plain, theme);
                if self.bar == Bar::Replace {
                    field(canvas, r.replace, &self.replace, "Replace with", self.focus == Focus::Replace);
                    widgets::button(canvas, r.replace_one, "Replace", ButtonKind::Normal, plain, theme);
                    widgets::button(canvas, r.replace_all, "All", ButtonKind::Normal, plain, theme);
                }
                if !self.find_note.is_empty() {
                    let note = Rect::new(r.find.right() - 110, r.find.y, 104, r.find.h);
                    canvas.draw_text_in(Fonts::SMALL, note, Align::Right, &self.find_note, palette::text_dim());
                }
            }
            Bar::Closed => {}
        }
        widgets::button(canvas, r.close, "x", ButtonKind::Normal, plain, theme);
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
    fn word_wrap_changes_the_layout_and_never_the_text() {
        let mut notes = Notes::new(None);
        let text = "the quick brown fox jumps over the lazy dog ".repeat(12);
        notes.buffer.insert_str(&text);
        notes.buffer.insert_str("\n\nunicode ünï 日本語 line\n");
        let before = notes.buffer.to_text();
        notes.size = Size::new(420, 320);
        notes.toggle_wrap();
        assert!(notes.wrap);
        let cols = notes.visible_cols();
        let rows = notes.line_rows(0, cols);
        assert!(rows.len() > 1, "a long line wraps into several rows");
        assert!(rows.iter().all(|(a, b)| b - a <= cols));
        assert_eq!(rows.first().unwrap().0, 0);
        assert_eq!(rows.last().unwrap().1, notes.buffer.line(0).len());
        assert_eq!(notes.buffer.to_text(), before, "wrapping must not touch the document");
        notes.toggle_wrap();
        assert!(notes.line_rows(0, cols).len() == 1);
        assert_eq!(notes.buffer.to_text(), before);
    }

    #[test]
    fn wrapped_view_follows_the_caret_and_moves_by_display_row() {
        let mut notes = Notes::new(None);
        notes.size = Size::new(420, 220);
        notes.toggle_wrap();
        let paragraph = "alpha beta gamma delta epsilon zeta eta theta iota kappa ".repeat(8);
        for _ in 0..30 {
            notes.buffer.insert_str(&paragraph);
            notes.buffer.insert_str("\n");
        }
        notes.buffer.set_cursor(Pos::new(0, 0), false);
        notes.ensure_cursor_visible();
        let cols = notes.visible_cols();
        notes.move_visual(1, false);
        assert_eq!(notes.buffer.cursor().line, 0, "Down inside a wrapped line stays on that line");
        assert!(notes.buffer.cursor().col > 0 && notes.buffer.cursor().col <= cols);
        notes.buffer.set_cursor(Pos::new(29, 40), false);
        notes.ensure_cursor_visible();
        let shown = notes.visible_row_list(notes.visible_rows(), cols);
        let (line, sub, _) = notes.cursor_row(cols);
        let shown_here = shown.iter().any(|row| row.line == line && row.first == (sub == 0));
        assert!(shown_here, "the caret's row is on screen");
        notes.scroll_rows(-1000);
        assert_eq!((notes.scroll_line, notes.scroll_sub), (0, 0));
    }

    #[test]
    fn find_steps_through_matches_and_wraps_around() {
        let mut notes = Notes::new(None);
        notes.buffer.insert_str("Foo bar foo\nbaz FOO");
        notes.open_bar(Bar::Find);
        notes.find.set_text("foo");
        notes.find_from(Pos::new(0, 0));
        assert_eq!(notes.buffer.selected_text().as_deref(), Some("Foo"));
        assert_eq!(notes.find_note, "1 of 3");
        notes.find_step(true);
        assert_eq!(notes.buffer.cursor(), Pos::new(0, 11));
        notes.find_step(true);
        assert_eq!(notes.buffer.cursor(), Pos::new(1, 7));
        notes.find_step(true);
        assert_eq!(notes.find_note, "1 of 3", "wraps to the first match");
        notes.find_step(false);
        assert_eq!(notes.find_note, "3 of 3", "and back to the last");
        notes.match_case = true;
        notes.find_from(Pos::new(0, 0));
        assert_eq!(notes.find_note, "1 of 1");
        notes.find.set_text("absent");
        notes.find_from(Pos::new(0, 0));
        assert_eq!(notes.find_note, "No matches");
    }

    #[test]
    fn replace_one_and_all_are_undoable_single_steps() {
        let mut notes = Notes::new(None);
        let mut settings = Settings::default();
        notes.buffer.insert_str("one two one\ntwo one");
        notes.history = TextHistory::new(&TextBuffer::new());
        notes.open_bar(Bar::Replace);
        notes.find.set_text("one");
        notes.replace.set_text("1");
        notes.find_from(Pos::new(0, 0));
        notes.replace_current();
        assert_eq!(notes.buffer.to_text(), "1 two one\ntwo one");
        notes.replace_all();
        assert_eq!(notes.buffer.to_text(), "1 two 1\ntwo 1");
        assert!(notes.buffer.is_modified());
        press(&mut notes, &mut settings, 0, Key::Escape, None, Modifiers::empty());
        assert_eq!(notes.bar, Bar::Closed);
        press(&mut notes, &mut settings, 10, Key::Z, None, Modifiers::CTRL);
        assert_eq!(notes.buffer.to_text(), "1 two one\ntwo one", "Replace all undoes in one step");
        press(&mut notes, &mut settings, 20, Key::Z, None, Modifiers::CTRL);
        assert_eq!(notes.buffer.to_text(), "one two one\ntwo one");
    }

    #[test]
    fn go_to_line_validates_the_number() {
        let mut notes = Notes::new(None);
        notes.buffer.insert_str("a\nb\nc");
        notes.open_bar(Bar::Goto);
        notes.goto.set_text("9");
        notes.go_to_line();
        assert_eq!(notes.bar, Bar::Goto, "an invalid line keeps the bar open");
        assert!(notes.tone == Tone::Error);
        notes.goto.set_text("2");
        notes.go_to_line();
        assert_eq!(notes.bar, Bar::Closed);
        assert_eq!(notes.buffer.cursor().line, 1);
    }

    #[test]
    fn a_new_document_forgets_the_old_file_name() {
        let mut notes = Notes::new(None);
        notes.file = Some(String::from("/home/stoat/old.txt"));
        notes.path_text = String::from("/home/stoat/old.txt");
        notes.new_document();
        assert!(notes.file.is_none());
        assert_eq!(notes.path_text, "/home/stoat/", "Save must ask for a new name, not reuse the old one");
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
