//! Tiger Notes: a plain-text editor backed by the virtual file system.

use alloc::format;
use alloc::string::String;

use tiger_gfx::canvas::Canvas;
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect, Size};
use tiger_input::{Button, Key, KeyEvent, PointerEvent, PointerKind};
use tiger_util::scroll;
use tiger_util::textbuf::{Pos, TextBuffer};
use tiger_vfs::path;

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::clipboard;
use crate::ui::cursor::CursorKind;
use crate::ui::theme::{Fonts, palette};
use crate::ui::widgets::{self, ButtonKind, Interaction};

const TOOLBAR_H: i32 = 46;
const STATUS_H: i32 = 26;
const HOME: &str = "/home/tiger";
/// Largest file the editor will load.
const MAX_FILE_BYTES: usize = 1024 * 1024;
const TAB_WIDTH: usize = 4;
const DOUBLE_CLICK_MS: u64 = 450;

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
    /// Text of the path field.
    path_text: String,
    /// Caret in the path field, as a character index.
    path_caret: usize,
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
    discard_armed: bool,
}

impl Notes {
    pub fn new(arg: Option<&str>) -> Self {
        let mut notes = Self {
            buffer: TextBuffer::new(),
            path_text: format!("{HOME}/"),
            path_caret: HOME.len() + 1,
            file: None,
            focus: Focus::Editor,
            status: String::from("Type to edit. Ctrl+S saves to the path above (RAM filesystem)."),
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
            discard_armed: false,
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
    }

    fn resolved_path(&self) -> Result<String, ()> {
        path::normalize(HOME, self.path_text.trim()).map_err(|_| ())
    }

    /// Loads the file named in the path field.
    fn open_path(&mut self) {
        let Ok(full) = self.resolved_path() else {
            return self.set_status(Tone::Error, "That is not a valid path");
        };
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
                self.file = Some(full.clone());
                self.path_text = full.clone();
                self.path_caret = self.path_text.chars().count();
                self.scroll_line = 0;
                self.scroll_col = 0;
                self.focus = Focus::Editor;
                self.discard_armed = false;
                self.set_status(Tone::Ok, format!("Opened {full} ({} bytes)", bytes.len()));
                crate::log::info!("notes", "opened {full} ({} bytes)", bytes.len());
            }
            Err(e) => self.set_status(Tone::Error, format!("Cannot open {full}: {e}")),
        }
    }

    fn save(&mut self) {
        let Ok(full) = self.resolved_path() else {
            return self.set_status(Tone::Error, "Enter a valid file path first");
        };
        let text = self.buffer.to_text();
        match crate::fs::with(|vfs| vfs.write_file(&full, text.as_bytes())) {
            Ok(()) => {
                self.buffer.mark_saved();
                self.file = Some(full.clone());
                self.path_text = full.clone();
                self.path_caret = self.path_text.chars().count();
                self.set_status(Tone::Ok, format!("Saved {full} ({} bytes)", text.len()));
                crate::log::info!("notes", "saved {full} ({} bytes)", text.len());
            }
            Err(e) => self.set_status(Tone::Error, format!("Cannot save {full}: {e}")),
        }
    }

    fn new_document(&mut self) {
        if self.buffer.is_modified() && !self.discard_armed {
            self.discard_armed = true;
            return self.set_status(Tone::Error, "Unsaved changes. Press New again to discard them, or Save first.");
        }
        self.buffer = TextBuffer::new();
        self.file = None;
        self.scroll_line = 0;
        self.scroll_col = 0;
        self.discard_armed = false;
        self.focus = Focus::Editor;
        self.set_status(Tone::Info, "New document");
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
        if !ev.pressed {
            return;
        }
        let m = ev.modifiers;
        // Shortcuts that work in both fields.
        if m.ctrl() {
            match ev.key {
                Key::S => return self.save(),
                Key::N => return self.new_document(),
                Key::O | Key::L => {
                    self.focus = Focus::Path;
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
        let chars: alloc::vec::Vec<char> = self.path_text.chars().collect();
        let mut chars = chars;
        match ev.key {
            Key::Enter | Key::KeypadEnter => return self.open_path(),
            Key::Escape | Key::Tab => self.focus = Focus::Editor,
            Key::Backspace if self.path_caret > 0 => {
                self.path_caret -= 1;
                chars.remove(self.path_caret);
            }
            Key::Delete if self.path_caret < chars.len() => {
                chars.remove(self.path_caret);
            }
            Key::Left => self.path_caret = self.path_caret.saturating_sub(1),
            Key::Right => self.path_caret = (self.path_caret + 1).min(chars.len()),
            Key::Home => self.path_caret = 0,
            Key::End => self.path_caret = chars.len(),
            _ => {
                if let Some(c) = ev.character.filter(|c| !c.is_control()) {
                    chars.insert(self.path_caret, c);
                    self.path_caret += 1;
                }
            }
        }
        self.path_text = chars.into_iter().collect();
        self.blink = true;
    }

    fn editor_key(&mut self, ev: KeyEvent, _ctx: &mut AppCtx) {
        let m = ev.modifiers;
        let extend = m.shift();
        let rows = self.visible_rows() as isize;
        if m.ctrl() {
            match ev.key {
                Key::A => self.buffer.select_all(),
                Key::C => {
                    if let Some(text) = self.buffer.selected_text() {
                        clipboard::set(&text);
                        self.set_status(Tone::Info, format!("Copied {} characters", text.chars().count()));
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
            self.discard_armed = false;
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
        self.discard_armed = false;
        self.ensure_cursor_visible();
    }

    fn pointer(&mut self, ev: PointerEvent, ctx: &mut AppCtx) {
        let p = Point::new(ev.x, ev.y);
        let layout = Layout::new(self.size);
        match ev.kind {
            PointerKind::Move => {
                let hover = layout.target_at(p);
                if hover != self.hover {
                    self.hover = hover;
                }
                if self.selecting && ev.buttons.left() {
                    let pos = self.pos_at(p);
                    self.buffer.set_cursor(pos, true);
                    self.ensure_cursor_visible();
                }
            }
            PointerKind::ButtonDown(Button::Left) => {
                self.pressed = layout.target_at(p);
                match self.pressed {
                    Some(Target::PathField) => {
                        self.focus = Focus::Path;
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
                        let double =
                            matches!(self.last_click, Some((at, last)) if last == pos && ctx.now_ms.saturating_sub(at) <= DOUBLE_CLICK_MS);
                        if double {
                            self.buffer.set_cursor(pos, false);
                            self.buffer.word_left(false);
                            self.buffer.word_right(true);
                            self.last_click = None;
                        } else {
                            self.buffer.set_cursor(pos, false);
                            self.last_click = Some((ctx.now_ms, pos));
                            self.selecting = true;
                        }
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

    fn cursor_at(&self, p: Point) -> CursorKind {
        let layout = Layout::new(self.size);
        if layout.editor.contains(p) || layout.path.contains(p) { CursorKind::IBeam } else { CursorKind::Arrow }
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match *event {
            AppEvent::Key(ev) => self.key(ev, ctx),
            AppEvent::Pointer(ev) => return self.pointer(ev, ctx),
            AppEvent::PointerLeft => self.hover = None,
            AppEvent::FocusChanged(focused) => {
                self.window_focused = focused;
                self.blink = true;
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
        }
        ctx.invalidate();
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        self.size = canvas.size();
        let layout = Layout::new(self.size);
        let theme = ctx.theme;
        canvas.clear(palette::SURFACE);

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
    }
}
