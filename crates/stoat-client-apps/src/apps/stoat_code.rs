//! Stoat Code: the native Ring 3 C editor.
//!
//! Everything here runs in the application's own address space: the text
//! buffer, undo history, file I/O, the project listing, and the compiler and
//! program processes it starts. The editor never asks the kernel to edit text
//! on its behalf, and Build/Run invoke the compiler installed on the persistent
//! volume (or the SDK in a development image) as an ordinary Ring 3 process.
//!
//! The interface deliberately favours correctness over ornament: monospaced
//! text with line numbers, C syntax colouring, tabbed documents, find and
//! replace, go to line, automatic indentation, mouse selection, explicit save
//! errors and a build/output pane.
//!
//! Build contract: a `Stoatfile` in the active document's directory selects
//! the project builder (`stoatbuild`), which compiles listed sources to objects
//! and links them. Without a manifest, every `*.c` file in that directory is
//! compiled and linked into one executable named after the directory. Both
//! paths are visible in the output pane and program log.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::color::Color;
use stoat_gfx::geom::{Point, Rect};
use stoat_input::{Button, Key, KeyEvent, Modifiers, PointerEvent, PointerKind};
use stoat_util::textbuf::{Pos, TextBuffer, TextHistory};

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::process;
use crate::ui::theme::{Fonts, palette};

const HOME: &str = "/home/stoat";
const DEFAULT_PROJECT: &str = "/home/stoat/Projects";
const APP_DATA: &str = "/home/stoat/AppData/stoatcode";
const SETTINGS: &str = "/home/stoat/AppData/stoatcode/settings.conf";
const INSTALLED_ROOT: &str = "/home/stoat/Applications/stoatdev";
const SYSTEM_COMPILER: &str = "/usr/bin/cc";
const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_OUTPUT_LINES: usize = 200;
const TOP_H: i32 = 30;
const TAB_H: i32 = 28;
const SIDEBAR_W: i32 = 188;
const GUTTER_W: i32 = 46;
const STATUS_H: i32 = 24;
const OUTPUT_H: i32 = 132;
const ROW_H: i32 = 19;
const PROMPT_H: i32 = 30;

fn syntax_color(dark: u32, light: u32) -> Color {
    Color::hex(if palette::is_light() { light } else { dark })
}

fn syntax_comment() -> Color {
    syntax_color(0x7e8b9e, 0x5f6f7d)
}

fn syntax_string() -> Color {
    syntax_color(0x9bd17f, 0x2f6b3a)
}

fn syntax_number() -> Color {
    syntax_color(0xe0a458, 0x8a5a18)
}

fn syntax_keyword() -> Color {
    syntax_color(0x8cb4f0, 0x2e5c9a)
}

fn syntax_preprocessor() -> Color {
    syntax_color(0xc792ea, 0x6b4296)
}

const KEYWORDS: &[&str] = &[
    "auto",
    "break",
    "case",
    "char",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extern",
    "float",
    "for",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "register",
    "restrict",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "struct",
    "switch",
    "typedef",
    "union",
    "unsigned",
    "void",
    "volatile",
    "while",
    "_Bool",
    "_Noreturn",
];

/// One open document. The buffer and history are the same implementation Stoat
/// Notes uses, so cursor/selection/UTF-8 behaviour is shared.
struct Document {
    path: Option<String>,
    name: String,
    buffer: TextBuffer,
    history: TextHistory,
    scroll_line: usize,
    /// A navigation action (open, save-as) is waiting for its confirmation.
    last_saved_bytes: usize,
}

impl Document {
    fn untitled() -> Self {
        let mut buffer = TextBuffer::new();
        let history = TextHistory::new(&buffer);
        buffer.mark_saved();
        Self { path: None, name: String::from("untitled.c"), buffer, history, scroll_line: 0, last_saved_bytes: 0 }
    }

    fn from_file(path: &str, text: &str) -> Self {
        let buffer = TextBuffer::from_text(text);
        let history = TextHistory::new(&buffer);
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        Self { path: Some(path.to_string()), name, buffer, history, scroll_line: 0, last_saved_bytes: text.len() }
    }

    fn title(&self) -> String {
        let mark = if self.buffer.is_modified() { "*" } else { "" };
        format!("{}{}", self.name, mark)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptKind {
    Open,
    SaveAs,
    Find,
    ReplaceFind,
    ReplaceWith,
    Goto,
}

struct Prompt {
    kind: PromptKind,
    text: String,
    caret: usize,
    find_query: String,
}

impl Prompt {
    fn new(kind: PromptKind, text: &str) -> Self {
        let text = String::from(text);
        let caret = text.chars().count();
        Self { kind, text, caret, find_query: String::new() }
    }
}

struct Diagnostic {
    file: String,
    line: usize,
    text: String,
    error: bool,
}

struct FileEntry {
    name: String,
    is_dir: bool,
}

struct BuildState {
    job: Option<process::Job>,
    /// `build` or `run`.
    kind: &'static str,
    output: Vec<u8>,
    log: Vec<String>,
    running: bool,
    last_output_path: Option<String>,
    last_success: bool,
}

impl BuildState {
    fn new() -> Self {
        Self { job: None, kind: "build", output: Vec::new(), log: Vec::new(), running: false, last_output_path: None, last_success: false }
    }
}

pub struct StoatCode {
    docs: Vec<Document>,
    active: usize,
    project_root: String,
    files: Vec<FileEntry>,
    file_scroll: usize,
    prompt: Option<Prompt>,
    diagnostics: Vec<Diagnostic>,
    build: BuildState,
    show_output: bool,
    status: String,
    status_error: bool,
    focused: bool,
    selecting: bool,
    typing_run: bool,
    confirm_close: bool,
    /// A Build/Rebuild is waiting for the Save As prompt of an untitled document.
    pending_build: Option<&'static str>,
    view_w: i32,
    view_h: i32,
    tick_count: u64,
}

impl StoatCode {
    pub fn new(arg: Option<&str>) -> Self {
        let mut project_root = load_project().unwrap_or_else(|| String::from(DEFAULT_PROJECT));
        let mut docs = Vec::new();
        let mut arg_path = arg.map(str::to_string);
        if let Some(candidate) = arg_path.as_deref() {
            if is_dir(candidate) {
                project_root = String::from(candidate);
                arg_path = None;
            }
        }
        if let Some(path) = arg_path.as_deref().filter(|p| !p.is_empty()) {
            match open_text(path) {
                Ok(text) => {
                    if let Some(parent) = parent_dir(path) {
                        project_root = String::from(parent);
                    }
                    docs.push(Document::from_file(path, &text));
                }
                Err(error) => {
                    crate::log::info!("stoatcode", "open failed {path}: {error}");
                }
            }
        }
        if docs.is_empty() {
            docs.push(Document::untitled());
        }
        let mut app = Self {
            docs,
            active: 0,
            project_root,
            files: Vec::new(),
            file_scroll: 0,
            prompt: None,
            diagnostics: Vec::new(),
            build: BuildState::new(),
            show_output: true,
            status: String::from("Ctrl+B builds, Ctrl+R runs, Ctrl+S saves"),
            status_error: false,
            focused: true,
            selecting: false,
            typing_run: false,
            confirm_close: false,
            pending_build: None,
            view_w: 960,
            view_h: 600,
            tick_count: 0,
        };
        // A fresh installation has no `/home/stoat/Projects`. Create the
        // default project before listing it, so the sidebar is usable and
        // Build reports a real source error instead of `read_dir (-2)`.
        if let Err(error) = ensure_dir(&app.project_root) {
            app.set_status(format!("Couldn't create the project folder {}: {error}", app.project_root), true);
        }
        app.refresh_files();
        crate::log::info!("stoatcode", "project root={}", app.project_root);
        app
    }

    // ------------------------------------------------------------ file model

    fn refresh_files(&mut self) {
        self.files.clear();
        let mut page = [stoat_protocol::DirRecord::default(); 8];
        let mut offset = 0u64;
        loop {
            let count = match stoat_rt::read_dir_page(&self.project_root, offset, &mut page) {
                Ok(0) | Err(_) => break,
                Ok(count) => count,
            };
            for record in &page[..count] {
                let Some(name) = record.name() else { continue };
                if name == "." || name == ".." || name.starts_with('.') {
                    continue;
                }
                self.files.push(FileEntry { name: String::from(name), is_dir: record.kind == 1 });
            }
            offset += (count * core::mem::size_of::<stoat_protocol::DirRecord>()) as u64;
            if self.files.len() > 400 {
                break;
            }
        }
        self.files.sort_by(|a, b| match (a.is_dir, b.is_dir) {
            (true, false) => core::cmp::Ordering::Less,
            (false, true) => core::cmp::Ordering::Greater,
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        });
    }

    fn active_doc(&self) -> Option<&Document> {
        self.docs.get(self.active)
    }

    fn active_doc_mut(&mut self) -> Option<&mut Document> {
        self.docs.get_mut(self.active)
    }

    fn project_dir(&self) -> Option<String> {
        self.active_doc()
            .and_then(|doc| doc.path.as_deref())
            .and_then(parent_dir)
            .map(String::from)
            .or_else(|| (!self.project_root.is_empty()).then(|| self.project_root.clone()))
    }

    fn set_status(&mut self, text: impl Into<String>, error: bool) {
        self.status = text.into();
        self.status_error = error;
    }

    fn new_document(&mut self) {
        self.docs.push(Document::untitled());
        self.active = self.docs.len() - 1;
        self.status_error = false;
        self.set_status("New file", false);
        crate::log::info!("stoatcode", "NEW document");
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.docs.len() {
            return;
        }
        if self.docs[index].buffer.is_modified() {
            self.confirm_close = true;
            self.set_status("This document has unsaved changes. Save it, or press Ctrl+W again to discard.", true);
            return;
        }
        self.docs.remove(index);
        if self.docs.is_empty() {
            self.docs.push(Document::untitled());
            self.active = 0;
        } else if self.active >= index {
            self.active = self.active.saturating_sub(1);
        }
        self.confirm_close = false;
        crate::log::info!("stoatcode", "TAB closed index={index}");
    }

    fn open_into_editor(&mut self, path: &str) {
        for (index, doc) in self.docs.iter().enumerate() {
            if doc.path.as_deref() == Some(path) {
                self.active = index;
                let name = self.docs[index].name.clone();
                if self.docs.iter().filter(|doc| doc.name == name).count() > 1 {
                    crate::log::info!("stoatcode", "TAB duplicate name={name} uses project-relative labels");
                }
                crate::log::info!("stoatcode", "FOCUS existing {path}");
                return;
            }
        }
        match open_text(path) {
            Ok(text) => {
                let bytes = text.len();
                self.docs.push(Document::from_file(path, &text));
                self.active = self.docs.len() - 1;
                let name = self.docs[self.active].name.clone();
                if self.docs.iter().filter(|doc| doc.name == name).count() > 1 {
                    crate::log::info!("stoatcode", "TAB duplicate name={name} uses project-relative labels");
                }
                if let Some(parent) = parent_dir(path) {
                    if self.project_root != parent {
                        self.project_root = String::from(parent);
                        self.save_project();
                        self.refresh_files();
                    }
                }
                self.set_status(format!("Opened {path} ({bytes} bytes)"), false);
                crate::log::info!("stoatcode", "OPEN {path} bytes={bytes}");
            }
            Err(error) => {
                self.set_status(format!("Couldn't open {path}: {error}"), true);
                crate::log::info!("stoatcode", "OPEN-FAILED {path} {error}");
            }
        }
    }

    fn save_doc(&mut self, index: usize, path: Option<&str>) -> bool {
        let Some(doc) = self.docs.get(index) else { return false };
        let target = path.map(String::from).or_else(|| doc.path.clone());
        let Some(target) = target else {
            self.set_status("Give this file a name first (Ctrl+Shift+S)", true);
            return false;
        };
        let text = doc.buffer.to_text();
        let result = write_text(&target, &text);
        match result {
            Ok(()) => {
                if let Some(doc) = self.docs.get_mut(index) {
                    doc.path = Some(target.clone());
                    doc.name = target.rsplit('/').next().unwrap_or(&target).to_string();
                    doc.last_saved_bytes = text.len();
                    doc.history.mark_saved(&mut doc.buffer);
                }
                if let Some(parent) = parent_dir(&target) {
                    if self.project_root != parent {
                        self.project_root = String::from(parent);
                        self.save_project();
                        self.refresh_files();
                    }
                }
                self.set_status(format!("Saved {target} ({} bytes)", text.len()), false);
                crate::log::info!("stoatcode", "SAVED {target} bytes={}", text.len());
                true
            }
            Err(error) => {
                self.set_status(format!("Couldn't save {target}: {error}"), true);
                crate::log::info!("stoatcode", "SAVE-FAILED {target} {error}");
                false
            }
        }
    }

    fn save_active(&mut self) -> bool {
        self.save_doc(self.active, None)
    }

    fn save_all(&mut self) -> bool {
        for index in 0..self.docs.len() {
            if self.docs[index].buffer.is_modified() && self.docs[index].path.is_some() && !self.save_doc(index, None) {
                return false;
            }
        }
        true
    }

    fn save_project(&self) {
        let _ = ensure_dir(APP_DATA);
        let text = format!("project={}\n", self.project_root);
        let _ = stoat_rt::write_file(SETTINGS, text.as_bytes());
    }

    // -------------------------------------------------------------- editing

    fn edit<F: FnOnce(&mut TextBuffer)>(&mut self, merge: bool, action: F) {
        let Some(index) = self.docs.get(self.active).map(|_| self.active) else { return };
        let doc = &mut self.docs[index];
        let before = doc.buffer.clone();
        action(&mut doc.buffer);
        doc.history.record_merged(before, &mut doc.buffer, merge);
        self.confirm_close = false;
        self.typing_run = merge;
        self.scroll_to_cursor();
    }

    fn undo(&mut self) {
        let Some(doc) = self.active_doc_mut() else { return };
        if doc.history.undo(&mut doc.buffer) {
            self.set_status("Undo", false);
        }
        self.typing_run = false;
    }

    fn redo(&mut self) {
        let Some(doc) = self.active_doc_mut() else { return };
        if doc.history.redo(&mut doc.buffer) {
            self.set_status("Redo", false);
        }
        self.typing_run = false;
    }

    fn scroll_to_cursor(&mut self) {
        let rows = self.editor_rect().h.max(1) as usize / row_height().max(1) as usize;
        let next = self.active_doc().map(|doc| {
            let line = doc.buffer.cursor().line;
            if line < doc.scroll_line {
                line
            } else if rows > 0 && line >= doc.scroll_line + rows {
                line + 1 - rows
            } else {
                doc.scroll_line
            }
        });
        if let (Some(scroll), Some(doc)) = (next, self.active_doc_mut()) {
            doc.scroll_line = scroll;
        }
    }

    fn auto_indent(&mut self) {
        let Some(doc) = self.active_doc() else { return };
        let cursor = doc.buffer.cursor();
        let indent = indent_after_enter(doc.buffer.line(cursor.line));
        self.edit(false, move |buffer| {
            buffer.delete_selection();
            buffer.insert_char('\n');
            for ch in indent.chars() {
                buffer.insert_char(ch);
            }
        });
    }

    fn tab(&mut self) {
        self.edit(false, |buffer| {
            buffer.delete_selection();
            for _ in 0..4 {
                buffer.insert_char(' ');
            }
        });
    }

    // ------------------------------------------------------------ navigation

    fn open_prompt(&mut self, kind: PromptKind) {
        self.pending_build = None;
        let start = match kind {
            PromptKind::Open => self.project_dir().map(|dir| format!("{dir}/")).unwrap_or_else(|| String::from(DEFAULT_PROJECT)),
            PromptKind::SaveAs => {
                let current = self.active_doc().and_then(|doc| doc.path.clone());
                current.unwrap_or_else(|| {
                    let dir = self.project_dir().unwrap_or_else(|| String::from(DEFAULT_PROJECT));
                    format!("{dir}/untitled.c")
                })
            }
            PromptKind::Find | PromptKind::ReplaceFind => self.prompt.as_ref().map(|p| p.text.clone()).unwrap_or_default(),
            PromptKind::ReplaceWith => String::new(),
            PromptKind::Goto => String::new(),
        };
        self.prompt = Some(Prompt::new(kind, &start));
        self.set_status(prompt_hint(kind), false);
    }

    fn prompt_key(&mut self, ev: KeyEvent) {
        let Some(prompt) = self.prompt.as_mut() else { return };
        if !ev.pressed {
            return;
        }
        match ev.key {
            Key::Escape => {
                self.prompt = None;
                self.pending_build = None;
                self.set_status("", false);
            }
            Key::Enter => {
                let kind = prompt.kind;
                let text = prompt.text.clone();
                let query = prompt.find_query.clone();
                match kind {
                    PromptKind::Open => {
                        self.prompt = None;
                        self.open_into_editor(&text);
                    }
                    PromptKind::SaveAs => {
                        self.prompt = None;
                        let saved = self.save_doc(self.active, Some(&text));
                        if let Some(mode) = self.pending_build.take()
                            && saved
                        {
                            self.start_build(mode);
                        }
                    }
                    PromptKind::Find => {
                        self.prompt = None;
                        self.find_from(&text, self.cursor_pos());
                    }
                    PromptKind::ReplaceFind => {
                        self.prompt = Some(Prompt { kind: PromptKind::ReplaceWith, text: String::new(), caret: 0, find_query: text });
                        self.set_status("Replace with (Enter replaces and finds the next match)", false);
                    }
                    PromptKind::ReplaceWith => {
                        if let Some(prompt) = self.prompt.as_mut() {
                            prompt.kind = PromptKind::ReplaceFind;
                            prompt.text = query.clone();
                            prompt.caret = prompt.text.chars().count();
                        }
                        self.replace_current(&query, &text);
                    }
                    PromptKind::Goto => {
                        self.prompt = None;
                        if let Ok(line) = text.trim().parse::<usize>() {
                            if let Some(doc) = self.active_doc_mut() {
                                let line = line.saturating_sub(1).min(doc.buffer.line_count().saturating_sub(1));
                                doc.buffer.set_cursor(Pos::new(line, 0), false);
                                let target = line.saturating_sub(2);
                                doc.scroll_line = target;
                                crate::log::info!("stoatcode", "GOTO line={}", line + 1);
                            }
                            self.typing_run = false;
                        } else {
                            self.set_status("Go to line: enter a number", true);
                        }
                    }
                }
            }
            Key::Backspace => {
                if prompt.caret > 0 {
                    let byte = byte_for_char(&prompt.text, prompt.caret - 1);
                    let end = byte_for_char(&prompt.text, prompt.caret);
                    prompt.text.replace_range(byte..end, "");
                    prompt.caret -= 1;
                }
            }
            Key::Delete => {
                if prompt.caret < prompt.text.chars().count() {
                    let byte = byte_for_char(&prompt.text, prompt.caret);
                    let end = byte_for_char(&prompt.text, prompt.caret + 1);
                    prompt.text.replace_range(byte..end, "");
                }
            }
            Key::Left => prompt.caret = prompt.caret.saturating_sub(1),
            Key::Right => prompt.caret = (prompt.caret + 1).min(prompt.text.chars().count()),
            Key::Home => prompt.caret = 0,
            Key::End => prompt.caret = prompt.text.chars().count(),
            Key::A if ev.modifiers.contains(Modifiers::CTRL) => {
                prompt.text.clear();
                prompt.caret = 0;
            }
            _ => {
                if let Some(ch) = ev.character {
                    if !ch.is_control() {
                        let byte = byte_for_char(&prompt.text, prompt.caret);
                        prompt.text.insert(byte, ch);
                        prompt.caret += 1;
                    }
                }
            }
        }
    }

    fn cursor_pos(&self) -> Pos {
        self.active_doc().map(|doc| doc.buffer.cursor()).unwrap_or_default()
    }

    fn find_from(&mut self, query: &str, from: Pos) {
        if query.is_empty() {
            self.set_status("Find: enter text", true);
            return;
        }
        let Some(doc) = self.active_doc() else { return };
        match find_in(&doc.buffer, query, from) {
            Some((start, end)) => {
                let index = self.active;
                if let Some(doc) = self.docs.get_mut(index) {
                    doc.buffer.set_cursor(start, false);
                    doc.buffer.set_cursor(end, true);
                }
                self.scroll_to_cursor();
                self.set_status(format!("Found {query:?} at line {}", start.line + 1), false);
                crate::log::info!("stoatcode", "FIND {} line={}", query, start.line + 1);
            }
            None => {
                self.set_status(format!("{query:?} not found"), true);
                crate::log::info!("stoatcode", "FIND-MISS {query}");
            }
        }
    }

    fn replace_current(&mut self, query: &str, replacement: &str) {
        if query.is_empty() {
            return;
        }
        let next = {
            let Some(doc) = self.active_doc() else { return };
            let current = doc.buffer.selection().map(|(start, _)| start).unwrap_or_else(|| doc.buffer.cursor());
            find_in(&doc.buffer, query, current)
        };
        if let Some((start, end)) = next {
            let index = self.active;
            if let Some(doc) = self.docs.get_mut(index) {
                doc.buffer.set_cursor(start, false);
                doc.buffer.set_cursor(end, true);
            }
            let replacement = String::from(replacement);
            self.edit(false, move |buffer| {
                buffer.delete_selection();
                buffer.insert_str(&replacement);
            });
            self.find_from(query, self.cursor_pos());
            crate::log::info!("stoatcode", "REPLACED {} line={}", query, self.cursor_pos().line + 1);
        } else {
            self.set_status(format!("{query:?} not found"), true);
            crate::log::info!("stoatcode", "FIND-MISS {query}");
        }
    }

    // ---------------------------------------------------------------- build

    fn build(&mut self) {
        self.start_build("build");
    }

    fn rebuild(&mut self) {
        self.start_build("rebuild");
    }

    /// Stop a running build before removing anything; then use StoatBuild's own
    /// clean operation when the project has a Stoatfile, or remove the legacy
    /// single-directory output otherwise.
    fn clean(&mut self) {
        if self.build.running {
            self.set_status("A build or program is already running", true);
            return;
        }
        let Some(dir) = self.project_dir() else {
            self.set_status("Save the file in a folder first (Ctrl+Shift+S)", true);
            return;
        };
        self.diagnostics.clear();
        self.build.log.clear();
        self.build.last_success = false;
        self.build.output.clear();
        self.build.last_output_path = None;
        if project_manifest(&dir).is_some() {
            let Some((_, root)) = toolchain() else {
                self.set_status(missing_compiler_message(), true);
                return;
            };
            let builder = format!("{root}/bin/stoatbuild");
            if stoat_rt::stat(&builder).is_err() {
                self.set_status(format!("The developer tools are incomplete ({builder} is missing). Reinstall StoatDev from Apps."), true);
                return;
            }
            let stage = stoat_util::exec::Stage { path: builder.clone(), args: vec![builder.clone(), String::from("clean"), dir.clone()] };
            self.log_output(&format!("$ {builder} clean {dir}"));
            match process::start_job(&[stage], &dir, None, &[]) {
                Ok(job) => {
                    self.build.job = Some(job);
                    self.build.kind = "clean";
                    self.build.running = true;
                    self.show_output = true;
                    self.set_status("Cleaning project...", false);
                }
                Err(error) => self.set_status(format!("Couldn't start the build tool: {error}"), true),
            }
            return;
        }
        let output = format!("{dir}/{}", output_name(&dir));
        match stoat_rt::remove(&output) {
            Ok(()) => {
                self.set_status(format!("Removed {output}"), false);
                self.log_output(&format!("removed {output}"));
            }
            Err(_) => {
                self.set_status("Nothing to clean", false);
                self.log_output("nothing to clean");
            }
        }
        crate::log::info!("stoatcode", "CLEAN dir={dir}");
    }

    fn start_build(&mut self, mode: &'static str) {
        if self.build.running {
            self.set_status("A build or program is already running", true);
            return;
        }
        if !self.save_all() {
            self.set_status("Build stopped: a file could not be saved", true);
            self.set_status_log("BUILD FAILED save");
            return;
        }
        let Some(dir) = self.project_dir() else {
            self.set_status("Save the file in a folder first (Ctrl+Shift+S)", true);
            return;
        };
        // The compiler is a separate signed package. Check it before looking
        // for sources, so a fresh system explains the real blocker rather than
        // failing first on a project folder it has not created yet.
        let Some((compiler, root)) = toolchain() else {
            self.set_status(missing_compiler_message(), true);
            self.log_output("no compiler: install StoatDev from Apps");
            crate::log::info!("stoatcode", "BUILD FAILED no-compiler dir={dir}");
            return;
        };
        if let Err(error) = ensure_dir(&dir) {
            self.set_status(format!("Couldn't create the project folder {dir}: {error}"), true);
            crate::log::info!("stoatcode", "BUILD FAILED mkdir {error}");
            return;
        }
        let uses_manifest = project_manifest(&dir).is_some();
        let sources = if uses_manifest {
            Vec::new()
        } else {
            match collect_sources(&dir) {
                Ok(files) if !files.is_empty() => files,
                Ok(_) => {
                    if self.active_doc().is_some_and(|doc| doc.path.is_none()) {
                        self.open_prompt(PromptKind::SaveAs);
                        // Set after open_prompt, which clears any earlier wait.
                        self.pending_build = Some(mode);
                        self.set_status("Save this file to build it: type a path and press Enter", false);
                        crate::log::info!("stoatcode", "BUILD WAITING for save dir={dir}");
                        return;
                    }
                    self.set_status(format!("No .c files in {dir}; save the document first"), true);
                    crate::log::info!("stoatcode", "BUILD FAILED no-sources dir={dir}");
                    return;
                }
                Err(error) => {
                    self.set_status(format!("Couldn't read the folder {dir}: {error}"), true);
                    crate::log::info!("stoatcode", "BUILD FAILED list {error}");
                    return;
                }
            }
        };
        let (program, args, output, what) = if uses_manifest {
            let builder = format!("{root}/bin/stoatbuild");
            if stoat_rt::stat(&builder).is_err() {
                self.set_status(format!("The developer tools are incomplete ({builder} is missing). Reinstall StoatDev from Apps."), true);
                crate::log::info!("stoatcode", "BUILD FAILED no-stoatbuild");
                return;
            }
            let output = project_output(&dir).unwrap_or_else(|| format!("{dir}/build/app"));
            let args = vec![builder.clone(), String::from(mode), dir.clone()];
            (builder, args, output, String::from("project"))
        } else {
            if mode == "rebuild" {
                let _ = stoat_rt::remove(&format!("{dir}/{}", output_name(&dir)));
            }
            let output = format!("{dir}/{}", output_name(&dir));
            let mut args = vec![
                compiler.clone(),
                String::from("-B"),
                format!("{root}/lib"),
                String::from("-I"),
                format!("{root}/include"),
                String::from("-I"),
                format!("{root}/lib/tcc/include"),
                String::from("-L"),
                format!("{root}/lib"),
                String::from("-o"),
                output.clone(),
            ];
            args.extend(sources.iter().cloned());
            (compiler, args, output, format!("{} source(s)", sources.len()))
        };
        self.diagnostics.clear();
        self.build.output.clear();
        self.build.log.clear();
        self.build.last_success = false;
        self.build.last_output_path = Some(output.clone());
        self.log_output(&format!("$ {} {mode} {dir}", program));
        crate::log::info!("stoatcode", "BUILD ARGS {mode} {}", args.join(" "));
        let stage = stoat_util::exec::Stage { path: program, args };
        match process::start_job(&[stage], &dir, None, &[]) {
            Ok(job) => {
                self.build.job = Some(job);
                self.build.kind = "build";
                self.build.running = true;
                self.show_output = true;
                self.set_status(format!("Building {what}..."), false);
                crate::log::info!("stoatcode", "BUILD START dir={dir} what={what} mode={mode} manifest={uses_manifest} compiler={root}");
            }
            Err(error) => {
                self.set_status(format!("Couldn't start the build: {error}"), true);
                self.log_output(&format!("cannot start the build: {error}"));
                crate::log::info!("stoatcode", "BUILD FAILED spawn {error}");
            }
        }
    }

    fn run(&mut self) {
        if self.build.running {
            self.set_status("A build or program is already running", true);
            return;
        }
        let Some(path) = self.build.last_output_path.clone() else {
            let hint = if self.active_doc().is_some_and(|doc| doc.path.is_none()) {
                "Save this file first (Ctrl+S), then build (Ctrl+B)."
            } else {
                "Build the program first (Ctrl+B)."
            };
            self.set_status(hint, true);
            self.log_output("nothing to run: build first");
            crate::log::info!("stoatcode", "RUN REFUSED no-build");
            return;
        };
        if !self.build.last_success {
            self.set_status("The last build failed, so there is nothing new to run. Fix the errors and build again.", true);
            self.log_output("not running: the last build failed");
            crate::log::info!("stoatcode", "RUN REFUSED stale");
            return;
        }
        if stoat_rt::stat(&path).is_err() {
            self.set_status(format!("{path} is missing; build again"), true);
            crate::log::info!("stoatcode", "RUN REFUSED missing {path}");
            return;
        }
        self.build.output.clear();
        self.show_output = true;
        let stage = stoat_util::exec::Stage { path: path.clone(), args: vec![path.clone()] };
        match process::start_job(&[stage], &self.project_dir().unwrap_or_else(|| String::from(HOME)), None, &[]) {
            Ok(job) => {
                self.build.job = Some(job);
                self.build.kind = "run";
                self.build.running = true;
                self.set_status(format!("Running {path}..."), false);
                crate::log::info!("stoatcode", "RUN START {path}");
            }
            Err(error) => {
                self.set_status(format!("Couldn't run {path}: {error}"), true);
                crate::log::info!("stoatcode", "RUN FAILED {path} {error}");
            }
        }
    }

    fn stop_job(&mut self) {
        if let Some(mut job) = self.build.job.take() {
            job.kill();
            self.build.running = false;
            self.set_status("Stopped", false);
            self.log_output("stopped by the user");
            crate::log::info!("stoatcode", "JOB STOPPED kind={}", self.build.kind);
        }
    }

    fn poll_job(&mut self) {
        let Some(job) = self.build.job.as_mut() else { return };
        let ended = job.read(&mut self.build.output, 8192);
        if !ended {
            return;
        }
        let Some(job) = self.build.job.take() else { return };
        let end = job.finish();
        let status = end.statuses.last().copied().unwrap_or(-1);
        let kind = self.build.kind;
        self.build.running = false;
        let text = String::from_utf8_lossy(&self.build.output).into_owned();
        for line in text.lines().take(MAX_OUTPUT_LINES) {
            self.log_output(line);
        }
        if kind == "build" {
            for line in text.lines().take(20) {
                if !line.trim().is_empty() {
                    crate::log::info!("stoatcode", "BUILD LOG {line}");
                }
            }
            self.diagnostics = parse_diagnostics(&text);
            let success = status == 0;
            self.build.last_success = success;
            if success {
                self.set_status("Build succeeded", false);
                crate::log::info!("stoatcode", "BUILD OK status=0 diagnostics={}", self.diagnostics.len());
            } else {
                self.set_status(format!("Build failed (exit code {status}). See the output below."), true);
                crate::log::info!(
                    "stoatcode",
                    "BUILD FAILED status={status} diagnostics={} output_bytes={}",
                    self.diagnostics.len(),
                    self.build.output.len()
                );
                for diagnostic in self.diagnostics.iter().take(8) {
                    crate::log::info!(
                        "stoatcode",
                        "DIAG {}:{}: {} {}",
                        diagnostic.file,
                        diagnostic.line,
                        if diagnostic.error { "error:" } else { "warning:" },
                        diagnostic.text
                    );
                }
            }
        } else {
            self.set_status(
                if status == 0 { String::from("The program finished") } else { format!("The program stopped with exit code {status}") },
                status != 0,
            );
            crate::log::info!("stoatcode", "RUN EXIT {status}");
            for line in text.lines().take(20) {
                if !line.trim().is_empty() {
                    crate::log::info!("stoatcode", "OUTPUT {line}");
                }
            }
        }
    }

    fn log_output(&mut self, line: &str) {
        if self.build.log.len() >= MAX_OUTPUT_LINES {
            self.build.log.remove(0);
        }
        self.build.log.push(String::from(line));
    }

    fn set_status_log(&mut self, line: &str) {
        self.log_output(line);
    }

    // ------------------------------------------------------------- geometry

    fn editor_rect(&self) -> Rect {
        let top = TOP_H + TAB_H + if self.prompt.is_some() { PROMPT_H } else { 0 };
        let bottom = self.view_h - STATUS_H - if self.show_output { OUTPUT_H } else { 0 };
        Rect::new(SIDEBAR_W, top, (self.view_w - SIDEBAR_W).max(1), (bottom - top).max(1))
    }

    // ------------------------------------------------------------- keyboard

    fn editor_key(&mut self, ev: KeyEvent, ctx: &mut AppCtx) {
        if !ev.pressed {
            return;
        }
        let ctrl = ev.modifiers.contains(Modifiers::CTRL);
        let shift = ev.modifiers.contains(Modifiers::SHIFT);
        if ctrl {
            match ev.key {
                Key::S if shift => {
                    self.open_prompt(PromptKind::SaveAs);
                    return;
                }
                Key::S => {
                    self.save_active();
                    return;
                }
                Key::O => {
                    self.open_prompt(PromptKind::Open);
                    return;
                }
                Key::N => {
                    self.new_document();
                    return;
                }
                Key::W => {
                    self.close_tab(self.active);
                    return;
                }
                Key::B if shift => {
                    self.rebuild();
                    return;
                }
                Key::B => {
                    self.build();
                    return;
                }
                Key::K if shift => {
                    self.clean();
                    return;
                }
                Key::R => {
                    self.run();
                    return;
                }
                Key::Z if shift => {
                    self.redo();
                    ctx.invalidate();
                    return;
                }
                Key::Z => {
                    self.undo();
                    ctx.invalidate();
                    return;
                }
                Key::Y => {
                    self.redo();
                    ctx.invalidate();
                    return;
                }
                Key::F => {
                    self.open_prompt(PromptKind::Find);
                    return;
                }
                Key::H => {
                    self.open_prompt(PromptKind::ReplaceFind);
                    return;
                }
                Key::G => {
                    self.open_prompt(PromptKind::Goto);
                    return;
                }
                Key::A => {
                    if let Some(doc) = self.active_doc_mut() {
                        doc.buffer.select_all();
                    }
                    return;
                }
                Key::C => {
                    if let Some(text) = self.active_doc().and_then(|doc| doc.buffer.selected_text()) {
                        let _ = stoat_rt::clipboard_set(&text);
                    }
                    return;
                }
                Key::X => {
                    if let Some(text) = self.active_doc().and_then(|doc| doc.buffer.selected_text()) {
                        let _ = stoat_rt::clipboard_set(&text);
                        self.edit(false, |buffer| {
                            buffer.delete_selection();
                        });
                    }
                    return;
                }
                Key::V => {
                    let mut buffer = [0u8; 4096];
                    if let Ok(length) = stoat_rt::clipboard_get(&mut buffer) {
                        if let Ok(text) = core::str::from_utf8(&buffer[..length.min(buffer.len())]) {
                            let text = String::from(text);
                            self.edit(false, move |buffer| {
                                buffer.delete_selection();
                                buffer.insert_str(&text);
                            });
                        }
                    }
                    return;
                }
                _ => {}
            }
        }
        match ev.key {
            Key::Left => {
                let word = ctrl;
                self.typing_run = false;
                if let Some(doc) = self.active_doc_mut() {
                    if word {
                        doc.buffer.word_left(shift);
                    } else {
                        doc.buffer.move_left(shift);
                    }
                }
                self.scroll_to_cursor();
            }
            Key::Right => {
                let word = ctrl;
                self.typing_run = false;
                if let Some(doc) = self.active_doc_mut() {
                    if word {
                        doc.buffer.word_right(shift);
                    } else {
                        doc.buffer.move_right(shift);
                    }
                }
                self.scroll_to_cursor();
            }
            Key::Up => {
                self.typing_run = false;
                if let Some(doc) = self.active_doc_mut() {
                    doc.buffer.move_vertical(-1, shift);
                }
                self.scroll_to_cursor();
            }
            Key::Down => {
                self.typing_run = false;
                if let Some(doc) = self.active_doc_mut() {
                    doc.buffer.move_vertical(1, shift);
                }
                self.scroll_to_cursor();
            }
            Key::Home => {
                self.typing_run = false;
                if let Some(doc) = self.active_doc_mut() {
                    if ctrl {
                        doc.buffer.buffer_start(shift);
                    } else {
                        doc.buffer.home(shift);
                    }
                }
                self.scroll_to_cursor();
            }
            Key::End => {
                self.typing_run = false;
                if let Some(doc) = self.active_doc_mut() {
                    if ctrl {
                        doc.buffer.buffer_end(shift);
                    } else {
                        doc.buffer.end(shift);
                    }
                }
                self.scroll_to_cursor();
            }
            Key::PageUp => {
                self.typing_run = false;
                let rows = (self.editor_rect().h / row_height()).max(1) - 1;
                if let Some(doc) = self.active_doc_mut() {
                    doc.buffer.move_vertical(-(rows as isize), shift);
                    doc.scroll_line = doc.scroll_line.saturating_sub(rows as usize);
                }
            }
            Key::PageDown => {
                self.typing_run = false;
                let rows = (self.editor_rect().h / row_height()).max(1) - 1;
                if let Some(doc) = self.active_doc_mut() {
                    doc.buffer.move_vertical(rows as isize, shift);
                    doc.scroll_line = doc.scroll_line.saturating_add(rows as usize);
                }
                self.scroll_to_cursor();
            }
            Key::Backspace => {
                self.typing_run = false;
                self.edit(true, |buffer| buffer.backspace());
            }
            Key::Delete => {
                self.typing_run = false;
                self.edit(true, |buffer| buffer.delete());
            }
            Key::Enter => {
                self.auto_indent();
            }
            Key::Tab => {
                self.tab();
            }
            Key::Escape => {
                self.confirm_close = false;
                self.set_status("", false);
            }
            _ => {
                if let Some(ch) = ev.character {
                    if !ch.is_control() {
                        let merge = self.typing_run && !shift;
                        self.edit(merge, move |buffer| {
                            buffer.delete_selection();
                            buffer.insert_char(ch);
                        });
                    }
                }
            }
        }
    }

    // --------------------------------------------------------------- pointer

    /// A tab label that stays unambiguous when two open files share a name.
    /// Only then does it expand to the project-relative path, so ordinary tabs
    /// keep the compact basename they had before.
    fn tab_title(&self, index: usize) -> String {
        let Some(doc) = self.docs.get(index) else { return String::new() };
        let mark = if doc.buffer.is_modified() { "*" } else { "" };
        let duplicates = self.docs.iter().filter(|other| other.name == doc.name).count() > 1;
        if duplicates && let Some(path) = &doc.path {
            let prefix = format!("{}/", self.project_root.trim_end_matches('/'));
            let label = path.strip_prefix(&prefix).unwrap_or(path.as_str());
            return format!("{label}{mark}");
        }
        format!("{}{mark}", doc.name)
    }

    fn layout_tabs(&self, width: i32) -> Vec<Rect> {
        let mut out = Vec::new();
        let mut x = SIDEBAR_W;
        for index in 0..self.docs.len() {
            let w = ((self.tab_title(index).chars().count() as i32) * 7 + 34).clamp(80, 200);
            if x + w > width - 40 {
                break;
            }
            out.push(Rect::new(x, TOP_H, w, TAB_H));
            x += w;
        }
        out
    }

    fn pointer(&mut self, ev: PointerEvent, ctx: &mut AppCtx) {
        let (width, height) = (self.view_w, self.view_h);
        match ev.kind {
            PointerKind::Scroll(notches) => {
                if let Some(doc) = self.active_doc_mut() {
                    let rows = -notches as isize * 3;
                    let max = doc.buffer.line_count().saturating_sub(1);
                    let next = (doc.scroll_line as isize + rows).clamp(0, max as isize) as usize;
                    doc.scroll_line = next;
                }
                return;
            }
            PointerKind::ButtonDown(Button::Left) => {
                self.selecting = true;
            }
            PointerKind::ButtonUp(Button::Left) => {
                self.selecting = false;
            }
            _ => {}
        }
        // Buttons in the top bar.
        if ev.y < TOP_H {
            if ev.kind == PointerKind::ButtonUp(Button::Left) {
                let buttons = top_buttons(width);
                if buttons[0].contains(Point::new(ev.x, ev.y)) {
                    self.new_document();
                } else if buttons[1].contains(Point::new(ev.x, ev.y)) {
                    self.open_prompt(PromptKind::Open);
                } else if buttons[2].contains(Point::new(ev.x, ev.y)) {
                    self.save_active();
                } else if buttons[3].contains(Point::new(ev.x, ev.y)) {
                    self.build();
                } else if buttons[4].contains(Point::new(ev.x, ev.y)) {
                    if self.build.running {
                        self.stop_job();
                    } else {
                        self.run();
                    }
                } else if buttons[5].contains(Point::new(ev.x, ev.y)) {
                    self.show_output = !self.show_output;
                } else if buttons[6].contains(Point::new(ev.x, ev.y)) {
                    self.rebuild();
                } else if buttons[7].contains(Point::new(ev.x, ev.y)) {
                    self.clean();
                }
                ctx.invalidate();
            }
            return;
        }
        // Tabs.
        if (TOP_H..TOP_H + TAB_H).contains(&ev.y) && ev.x >= SIDEBAR_W {
            if ev.kind == PointerKind::ButtonUp(Button::Left) {
                for (index, rect) in self.layout_tabs(width).into_iter().enumerate() {
                    if rect.contains(Point::new(ev.x, ev.y)) {
                        if ev.x > rect.x + rect.w - 20 {
                            self.close_tab(index);
                        } else {
                            self.active = index;
                            self.confirm_close = false;
                        }
                        ctx.invalidate();
                        return;
                    }
                }
            }
            return;
        }
        // Sidebar.
        if ev.x < SIDEBAR_W && ev.y >= TOP_H {
            if ev.kind == PointerKind::ButtonUp(Button::Left) {
                let list_top = TOP_H + 54;
                if ev.y >= list_top {
                    let row = ((ev.y - list_top) / ROW_H) as usize + self.file_scroll;
                    if let Some(entry) = self.files.get(row) {
                        let path = format!("{}/{}", self.project_root.trim_end_matches('/'), entry.name);
                        if entry.is_dir {
                            self.project_root = path;
                            self.file_scroll = 0;
                            self.save_project();
                            self.refresh_files();
                            crate::log::info!("stoatcode", "PROJECT {}", self.project_root);
                        } else {
                            self.open_into_editor(&path);
                        }
                        ctx.invalidate();
                    }
                }
                return;
            }
            return;
        }
        // Prompt bar.
        if self.prompt.is_some() && (TOP_H + TAB_H..TOP_H + TAB_H + PROMPT_H).contains(&ev.y) {
            if ev.kind == PointerKind::ButtonUp(Button::Left) {
                if let Some(prompt) = self.prompt.as_mut() {
                    let text_x = SIDEBAR_W + 96;
                    let col = ((ev.x - text_x).max(0) / cell_width()) as usize;
                    prompt.caret = col.min(prompt.text.chars().count());
                }
            }
            return;
        }
        let editor = Rect::new(SIDEBAR_W, TOP_H + TAB_H + if self.prompt.is_some() { PROMPT_H } else { 0 }, width - SIDEBAR_W, height);
        if ev.y >= editor.y && ev.x >= SIDEBAR_W {
            let doc_index = self.active;
            let scroll = self.docs.get(doc_index).map(|doc| doc.scroll_line).unwrap_or(0);
            let line = (scroll as i32 + (ev.y - editor.y) / row_height()).max(0) as usize;
            let col = (((ev.x - (SIDEBAR_W + GUTTER_W)).max(0)) / cell_width()) as usize;
            let mut clicked_diagnostic: Option<usize> = None;
            if self.show_output && ev.y >= height - STATUS_H - OUTPUT_H {
                let row = ((ev.y - (height - STATUS_H - OUTPUT_H) - 18).max(0) / ROW_H) as usize;
                if row < self.diagnostics.len() {
                    clicked_diagnostic = Some(row);
                }
            }
            if let Some(index) = clicked_diagnostic {
                if ev.kind == PointerKind::ButtonUp(Button::Left) {
                    let diagnostic = &self.diagnostics[index];
                    let file = diagnostic.file.clone();
                    let line = diagnostic.line;
                    self.open_into_editor(&file);
                    if let Some(doc) = self.active_doc_mut() {
                        doc.buffer.set_cursor(Pos::new(line.saturating_sub(1), 0), false);
                        doc.scroll_line = line.saturating_sub(1);
                    }
                    ctx.invalidate();
                }
                return;
            }
            if ev.kind == PointerKind::ButtonDown(Button::Left) || (self.selecting && matches!(ev.kind, PointerKind::Move)) {
                let extend = self.selecting && ev.kind == PointerKind::Move;
                if let Some(doc) = self.docs.get_mut(doc_index) {
                    let max_line = doc.buffer.line_count().saturating_sub(1);
                    let line = line.min(max_line);
                    let col = col.min(doc.buffer.line(line).len());
                    doc.buffer.set_cursor(Pos::new(line, col), extend);
                }
                self.typing_run = false;
                ctx.invalidate();
            }
            if ev.kind == PointerKind::ButtonUp(Button::Left)
                && let Some(doc) = self.docs.get(doc_index)
                && let Some((start, end)) = doc.buffer.selection()
            {
                crate::log::info!("stoatcode", "SELECT lines={}..{} columns={}..{}", start.line + 1, end.line + 1, start.col, end.col);
            }
        }
    }

    fn paint_editor(&mut self, canvas: &mut Canvas<'_>, width: i32, height: i32, theme: &crate::ui::theme::Theme) {
        let top = TOP_H + TAB_H + if self.prompt.is_some() { PROMPT_H } else { 0 };
        let editor_h = height - STATUS_H - if self.show_output { OUTPUT_H } else { 0 } - top;
        if editor_h <= 0 {
            return;
        }
        let index = self.active;
        let Some(doc) = self.docs.get(index) else { return };
        let line_h = row_height();
        let cell = cell_width();
        let rows = (editor_h / line_h).max(0) as usize;
        let scroll = doc.scroll_line;
        let selection = doc.buffer.selection();
        let cursor = doc.buffer.cursor();
        let mut block_comment = false;
        for line_index in 0..scroll {
            block_comment = scan_block_comment(doc.buffer.line(line_index), block_comment);
        }
        for row in 0..rows {
            let line_index = scroll + row;
            if line_index >= doc.buffer.line_count() {
                break;
            }
            let y = top + row as i32 * line_h;
            if line_index == cursor.line {
                canvas.fill_rect(Rect::new(SIDEBAR_W, y, width - SIDEBAR_W, line_h), palette::surface_hover());
            }
            canvas.fill_rect(Rect::new(SIDEBAR_W, y, GUTTER_W, line_h), palette::surface_sunken());
            let number = format!("{:>4}", line_index + 1);
            canvas.draw_text(
                &Fonts::MONO_SMALL,
                Point::new(SIDEBAR_W + 6, y + 2),
                &number,
                if line_index == cursor.line { theme.accent } else { palette::text_faint() },
            );
            let line = doc.buffer.line(line_index);
            let (runs, next_block) = syntax_runs(line, block_comment);
            block_comment = next_block;
            let mut x = SIDEBAR_W + GUTTER_W + 6;
            let mut col = 0usize;
            for (text, color) in runs {
                // Selection background behind this run.
                if let Some((start, end)) = selection {
                    let run_end = col + text.chars().count();
                    if start.line <= line_index && line_index <= end.line {
                        let from = if line_index == start.line { start.col } else { 0 };
                        let to = if line_index == end.line { end.col } else { line.len() };
                        let (a, b) = (from.max(col), to.min(run_end));
                        if a < b {
                            let sx = x + (a - col) as i32 * cell;
                            canvas.fill_rect(Rect::new(sx, y, (b - a) as i32 * cell, line_h), theme.accent.with_alpha(70));
                        }
                    }
                }
                if line_index == cursor.line {
                    // Caret inside this run.
                    let run_end = col + text.chars().count();
                    if cursor.col >= col && cursor.col <= run_end {
                        let cx = x + (cursor.col - col) as i32 * cell;
                        canvas
                            .fill_rect(Rect::new(cx, y + 1, 2, line_h - 2), if self.focused { theme.accent } else { palette::text_dim() });
                    }
                }
                canvas.draw_text(&Fonts::MONO, Point::new(x, y + 1), &text, color);
                x += text.chars().count() as i32 * cell;
                col += text.chars().count();
            }
            if line_index == cursor.line && cursor.col >= col {
                let cx = x + (cursor.col - col) as i32 * cell;
                canvas.fill_rect(Rect::new(cx, y + 1, 2, line_h - 2), if self.focused { theme.accent } else { palette::text_dim() });
            }
        }
        canvas.vline(SIDEBAR_W + GUTTER_W, top, editor_h.max(0), palette::border());
    }

    fn paint_prompt(&self, canvas: &mut Canvas<'_>, width: i32, theme: &crate::ui::theme::Theme) {
        let Some(prompt) = self.prompt.as_ref() else { return };
        let y = TOP_H + TAB_H;
        canvas.fill_rect(Rect::new(SIDEBAR_W, y, width - SIDEBAR_W, PROMPT_H), palette::surface());
        canvas.hline(SIDEBAR_W, y + PROMPT_H - 1, width - SIDEBAR_W, palette::border());
        let (label, color) = match prompt.kind {
            PromptKind::Open => ("Open:", theme.accent),
            PromptKind::SaveAs => ("Save as:", theme.accent),
            PromptKind::Find => ("Find:", syntax_keyword()),
            PromptKind::ReplaceFind => ("Replace:", syntax_keyword()),
            PromptKind::ReplaceWith => ("With:", syntax_keyword()),
            PromptKind::Goto => ("Line:", syntax_keyword()),
        };
        canvas.draw_text(&Fonts::BODY_MEDIUM, Point::new(SIDEBAR_W + 10, y + 7), label, color);
        let text_x = SIDEBAR_W + 96;
        canvas.draw_text(&Fonts::MONO, Point::new(text_x, y + 7), &prompt.text, palette::text());
        let caret_x = text_x + prompt.caret as i32 * cell_width();
        canvas.fill_rect(Rect::new(caret_x, y + 6, 2, 16), theme.accent);
    }

    fn paint_top(&self, canvas: &mut Canvas<'_>, width: i32, theme: &crate::ui::theme::Theme) {
        canvas.fill_rect(Rect::new(0, 0, width, TOP_H), palette::surface());
        canvas.hline(0, TOP_H - 1, width, palette::border());
        let labels = ["New", "Open", "Save", "Build", "Run", "Output", "Rebuild", "Clean"];
        let buttons = top_buttons(width);
        for (index, rect) in buttons.iter().enumerate() {
            let active = (index == 4 && self.build.running) || (index == 5 && self.show_output);
            if active {
                canvas.fill_rounded_rect(*rect, crate::ui::theme::metrics::RADIUS_SM, theme.accent.with_alpha(28));
            }
            let label = if index == 4 && self.build.running { "Stop" } else { labels[index] };
            let ink = if active { theme.accent } else { palette::text_dim() };
            canvas.draw_text_in(&Fonts::SMALL, *rect, stoat_gfx::font::Align::Center, label, ink);
        }
        if self.build.running {
            let right = "Working...";
            let text_width = Fonts::SMALL.text_width(right);
            canvas.draw_text(&Fonts::SMALL, Point::new(width - text_width - 10, 8), right, palette::text_faint());
        }
    }

    fn paint_tabs(&self, canvas: &mut Canvas<'_>, width: i32, theme: &crate::ui::theme::Theme) {
        canvas.fill_rect(Rect::new(SIDEBAR_W, TOP_H, width - SIDEBAR_W, TAB_H), palette::surface_sunken());
        for (index, rect) in self.layout_tabs(width).into_iter().enumerate() {
            let active = index == self.active;
            canvas.fill_rect(rect, if active { palette::surface() } else { palette::surface_sunken() });
            if active {
                canvas.hline(rect.x, rect.y + rect.h - 2, rect.w, theme.accent);
            }
            canvas.vline(rect.x + rect.w - 1, rect.y + 4, rect.h - 8, palette::border());
            let title = self.tab_title(index);
            let color = if self.docs[index].buffer.is_modified() {
                theme.accent
            } else if active {
                palette::text()
            } else {
                palette::text_dim()
            };
            canvas.draw_text(&Fonts::SMALL, Point::new(rect.x + 8, rect.y + 7), &title, color);
            canvas.draw_text(&Fonts::SMALL, Point::new(rect.x + rect.w - 15, rect.y + 6), "×", palette::text_faint());
        }
    }

    fn paint_sidebar(&self, canvas: &mut Canvas<'_>, height: i32, theme: &crate::ui::theme::Theme) {
        canvas.fill_rect(Rect::new(0, TOP_H, SIDEBAR_W, height - TOP_H), palette::surface());
        canvas.vline(SIDEBAR_W - 1, TOP_H, height - TOP_H, palette::border());
        canvas.draw_text(&Fonts::CAPTION, Point::new(10, TOP_H + 8), "Project", palette::text_faint());
        let shown = fit_text(&self.project_root, (SIDEBAR_W - 20) / 6);
        canvas.draw_text(&Fonts::SMALL, Point::new(10, TOP_H + 26), &shown, palette::text_dim());
        canvas.hline(8, TOP_H + 46, SIDEBAR_W - 16, palette::border());
        let rows = ((height - TOP_H - 54 - STATUS_H) / ROW_H).max(0) as usize;
        for (row, entry) in self.files.iter().enumerate().skip(self.file_scroll).take(rows) {
            let y = TOP_H + 54 + (row - self.file_scroll) as i32 * ROW_H;
            let label = if entry.is_dir { format!("{}/", entry.name) } else { entry.name.clone() };
            let color = if entry.is_dir {
                theme.accent
            } else if is_source(&entry.name) {
                palette::text()
            } else {
                palette::text_dim()
            };
            canvas.draw_text(&Fonts::SMALL, Point::new(12, y + 3), &fit_text(&label, (SIDEBAR_W - 24) / 6), color);
        }
        if self.files.is_empty() {
            canvas.draw_text(&Fonts::SMALL, Point::new(12, TOP_H + 58), "No files yet", palette::text_faint());
        }
    }

    fn paint_output(&self, canvas: &mut Canvas<'_>, width: i32, height: i32, theme: &crate::ui::theme::Theme) {
        if !self.show_output {
            return;
        }
        let top = height - STATUS_H - OUTPUT_H;
        canvas.fill_rect(Rect::new(0, top, width, OUTPUT_H), palette::surface());
        canvas.hline(0, top, width, palette::border());
        let header = if self.build.running {
            format!("{} running...", if self.build.kind == "build" { "Build" } else { "Program" })
        } else if !self.build.log.is_empty() {
            String::from("Output")
        } else {
            String::from("Output · Ctrl+B builds, Ctrl+R runs")
        };
        canvas.draw_text(
            &Fonts::SMALL,
            Point::new(10, top + 5),
            &fit_text(&header, (width - 20) / 6),
            if self.build.running { theme.accent } else { palette::text_dim() },
        );
        let mut y = top + 21;
        if !self.diagnostics.is_empty() {
            for (index, diagnostic) in self.diagnostics.iter().enumerate().take(3) {
                let label = format!(
                    "{}:{}: {} {}",
                    diagnostic.file,
                    diagnostic.line,
                    if diagnostic.error { "error:" } else { "warning:" },
                    diagnostic.text
                );
                canvas.draw_text(
                    &Fonts::MONO_SMALL,
                    Point::new(10, y + index as i32 * ROW_H),
                    &fit_text(&label, (width - 20) / 6),
                    if diagnostic.error { palette::danger() } else { palette::warning() },
                );
            }
            y += self.diagnostics.len().min(3) as i32 * ROW_H + 2;
        }
        for line in self.build.log.iter().rev().take(4).rev() {
            canvas.draw_text(&Fonts::MONO_SMALL, Point::new(10, y), &fit_text(line, (width - 20) / 6), palette::text());
            y += ROW_H;
        }
    }

    fn paint_status(&self, canvas: &mut Canvas<'_>, width: i32, height: i32) {
        let y = height - STATUS_H;
        canvas.fill_rect(Rect::new(0, y, width, STATUS_H), palette::surface_sunken());
        canvas.hline(0, y, width, palette::border());
        let doc = self.active_doc();
        let cursor = doc.map(|doc| doc.buffer.cursor()).unwrap_or_default();
        let lines = doc.map(|doc| doc.buffer.line_count()).unwrap_or(1);
        let position = format!("Ln {}, Col {} / {}", cursor.line + 1, cursor.col + 1, lines);
        canvas.draw_text(&Fonts::SMALL, Point::new(8, y + 5), &position, palette::text_dim());
        let message = fit_text(&self.status, (width - 260).max(20) / 6);
        let status_ink = if self.status_error { palette::danger() } else { palette::text() };
        canvas.draw_text(&Fonts::SMALL, Point::new(190, y + 5), &message, status_ink);
        let available = toolchain().is_some();
        let tool_label = if available { "Compiler ready" } else { "No compiler" };
        let width_used = Fonts::SMALL.text_width(tool_label);
        let tool_ink = if available { palette::success() } else { palette::danger() };
        canvas.draw_text(&Fonts::SMALL, Point::new(width - width_used - 8, y + 5), tool_label, tool_ink);
    }
}

impl App for StoatCode {
    fn kind(&self) -> AppKind {
        AppKind::Code
    }

    fn title(&self) -> String {
        match self.active_doc() {
            Some(doc) => format!("{} — Code", doc.title()),
            None => String::from("Code"),
        }
    }

    fn tick_interval_ms(&self) -> Option<u64> {
        Some(if self.build.running { 80 } else { 400 })
    }

    fn request_close(&mut self, _now_ms: u64) -> bool {
        if self.confirm_close {
            crate::log::info!("stoatcode", "CLOSE discarded");
            return true;
        }
        if self.docs.iter().any(|doc| doc.buffer.is_modified()) {
            self.confirm_close = true;
            self.set_status("Unsaved changes. Ctrl+Q or close again discards them; Ctrl+S saves.", true);
            crate::log::info!("stoatcode", "CLOSE blocked dirty");
            return false;
        }
        crate::log::info!("stoatcode", "CLOSE");
        true
    }

    fn take_notice(&mut self) -> Option<(String, String)> {
        None
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match event {
            AppEvent::Key(ev) => {
                if ev.key == Key::Q && ev.pressed && ev.modifiers.contains(Modifiers::CTRL) {
                    if self.docs.iter().any(|doc| doc.buffer.is_modified()) && !self.confirm_close {
                        self.confirm_close = true;
                        self.set_status("Unsaved changes. Ctrl+Q again discards them.", true);
                        crate::log::info!("stoatcode", "CLOSE blocked dirty key");
                    } else {
                        if self.docs.iter().any(|doc| doc.buffer.is_modified()) {
                            crate::log::info!("stoatcode", "CLOSE discarded");
                        }
                        ctx.request(super::Request::CloseWindow);
                    }
                    return;
                }
                if self.prompt.is_some() {
                    self.prompt_key(*ev);
                } else {
                    self.editor_key(*ev, ctx);
                }
                ctx.invalidate();
            }
            AppEvent::Pointer(ev) => {
                self.pointer(*ev, ctx);
            }
            AppEvent::PointerLeft => self.selecting = false,
            AppEvent::FocusChanged(focused) => {
                self.focused = *focused;
                ctx.invalidate();
            }
            AppEvent::Resized(_) => {
                self.scroll_to_cursor();
                ctx.invalidate();
            }
            AppEvent::Tick => {
                let was_running = self.build.running;
                self.poll_job();
                if was_running && !self.build.running {
                    ctx.invalidate();
                }
                self.tick_count = self.tick_count.wrapping_add(1);
                // Keep the project listing current after a save or an external
                // change; a directory read is cheap and bounded.
                if self.tick_count % 4 == 0 {
                    self.refresh_files();
                }
                if self.build.running {
                    ctx.invalidate();
                }
            }
            AppEvent::Drag { .. } => {}
        }
    }

    fn paint(&mut self, canvas: &mut Canvas<'_>, ctx: &PaintCtx) {
        let size = canvas.size();
        let (width, height) = (size.w, size.h);
        self.view_w = width;
        self.view_h = height;
        canvas.fill_rect(Rect::new(0, 0, width, height), palette::surface_sunken());
        self.paint_editor(canvas, width, height, ctx.theme);
        self.paint_sidebar(canvas, height, ctx.theme);
        self.paint_tabs(canvas, width, ctx.theme);
        self.paint_prompt(canvas, width, ctx.theme);
        self.paint_output(canvas, width, height, ctx.theme);
        self.paint_top(canvas, width, ctx.theme);
        self.paint_status(canvas, width, height);
    }
}

// ------------------------------------------------------------------ helpers

fn row_height() -> i32 {
    Fonts::MONO.line_height.max(10)
}

fn cell_width() -> i32 {
    Fonts::MONO.cell_width().max(1)
}

fn byte_for_char(text: &str, index: usize) -> usize {
    text.char_indices().nth(index).map(|(byte, _)| byte).unwrap_or(text.len())
}

fn is_source(name: &str) -> bool {
    name.ends_with(".c") || name.ends_with(".h")
}

fn parent_dir(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches('/');
    let at = trimmed.rfind('/')?;
    if at == 0 { Some("/") } else { Some(&trimmed[..at]) }
}

fn is_dir(path: &str) -> bool {
    stoat_rt::stat(path).is_ok_and(|info| info.kind == 1)
}

fn open_text(path: &str) -> Result<String, String> {
    match stoat_rt::stat(path) {
        Ok(info) if info.kind == 1 => return Err(String::from("is a directory")),
        Ok(info) if info.size as usize > MAX_FILE_BYTES => return Err(String::from("file is larger than 2 MiB")),
        Ok(_) => {}
        Err(_) => return Err(String::from("not found")),
    }
    let mut bytes = vec![0u8; (stoat_rt::stat(path).map(|info| info.size as usize).unwrap_or(0)).min(MAX_FILE_BYTES)];
    let length = stoat_rt::read_file(path, &mut bytes).map_err(|error| format!("read failed ({})", error.0))?;
    bytes.truncate(length);
    if bytes.contains(&0) {
        return Err(String::from("looks like a binary file"));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Writes text, creating missing parent directories. `/home/stoat/Projects`
/// does not exist on a fresh installation, so a first save must be able to
/// create its project folder through ordinary file calls.
fn write_text(path: &str, text: &str) -> Result<(), String> {
    if let Some(parent) = parent_dir(path) {
        ensure_dir(parent)?;
    }
    let bytes = text.as_bytes();
    if bytes.len() > MAX_FILE_BYTES {
        return Err(String::from("file is larger than 2 MiB"));
    }
    stoat_rt::write_file(path, bytes).map(|_| ()).map_err(|error| match error.0 {
        -28 => String::from("no space left on the volume"),
        -30 => String::from("the volume is read-only"),
        -13 => String::from("permission denied"),
        code => format!("write failed ({code})"),
    })
}

fn ensure_dir(path: &str) -> Result<(), String> {
    if path.is_empty() || path == "/" {
        return Ok(());
    }
    if is_dir(path) {
        return Ok(());
    }
    let mut partial = String::new();
    for component in path.trim_start_matches('/').split('/') {
        if component.is_empty() {
            continue;
        }
        partial.push('/');
        partial.push_str(component);
        if is_dir(&partial) {
            continue;
        }
        match stoat_rt::mkdir(&partial) {
            Ok(()) => {}
            Err(error) if is_dir(&partial) => {
                let _ = error;
            }
            Err(error) => return Err(format!("cannot create {partial} ({})", error.0)),
        }
    }
    Ok(())
}

fn load_project() -> Option<String> {
    let mut bytes = [0u8; 1024];
    let length = stoat_rt::read_file(SETTINGS, &mut bytes).ok()?;
    let text = core::str::from_utf8(&bytes[..length.min(bytes.len())]).ok()?;
    text.lines().find_map(|line| line.strip_prefix("project=")).map(|value| value.trim().to_string()).filter(|value| !value.is_empty())
}

fn toolchain() -> Option<(String, String)> {
    let installed = format!("{INSTALLED_ROOT}/bin/cc");
    if stoat_rt::stat(&installed).is_ok() {
        return Some((installed, String::from(INSTALLED_ROOT)));
    }
    if stoat_rt::stat(SYSTEM_COMPILER).is_ok() {
        return Some((String::from(SYSTEM_COMPILER), String::from("/usr")));
    }
    None
}

/// The compiler lives in the separately installed StoatDev package. When the
/// boot image staged that package, name the exact install command; otherwise
/// point at Apps, which lists packages the image carries.
fn missing_compiler_message() -> String {
    match staged_stoatdev() {
        Some(path) => format!("StoatDev (the C compiler) isn't installed. Open Apps, or run: install {path}"),
        None => String::from("StoatDev (the C compiler) isn't installed. Install it from Apps."),
    }
}

/// The StoatDev `.sapp` staged in this boot image under `/usr/share/packages`,
/// preferring the newest version named there. `None` on a product image.
fn staged_stoatdev() -> Option<String> {
    let mut page = [stoat_protocol::DirRecord::default(); 16];
    let mut offset = 0u64;
    let mut best = String::new();
    loop {
        let count = match stoat_rt::read_dir_page("/usr/share/packages", offset, &mut page) {
            Ok(0) | Err(_) => break,
            Ok(count) => count,
        };
        for record in &page[..count] {
            let Some(name) = record.name() else { continue };
            if name.starts_with("stoatdev-") && name.ends_with(".sapp") {
                let path = format!("/usr/share/packages/{name}");
                if path > best {
                    best = path;
                }
            }
        }
        offset += (count * core::mem::size_of::<stoat_protocol::DirRecord>()) as u64;
        if offset > 256 * 1024 {
            break;
        }
    }
    (!best.is_empty()).then_some(best)
}

fn output_name(dir: &str) -> String {
    let base = dir.trim_end_matches('/').rsplit('/').next().unwrap_or("program");
    let mut name = String::new();
    for ch in base.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            name.push(ch);
        } else {
            name.push('_');
        }
    }
    if name.is_empty() { String::from("program") } else { name }
}

fn project_manifest(dir: &str) -> Option<String> {
    ["Stoatfile", "Tigerfile"].into_iter().map(|name| format!("{dir}/{name}")).find(|path| stoat_rt::stat(path).is_ok())
}

/// The executable a Stoatfile declares, resolved from the project directory.
/// `None` means "no Stoatfile or no output line"; StoatBuild's default is
/// `build/app`, which the editor uses in that case.
fn project_output(dir: &str) -> Option<String> {
    // The manifest is small, but keep even this bound on the heap: the editor's
    // handler stack is shared with its rendering path, and a 64 KiB local array
    // overflowed it on a real save/build sequence.
    let mut bytes = vec![0u8; 16 * 1024];
    let read = stoat_rt::read_file(&project_manifest(dir)?, &mut bytes).ok()?;
    let text = core::str::from_utf8(&bytes[..read]).ok()?;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some(rest) = line.strip_prefix("output") else { continue };
        let rest = rest.trim();
        if rest.is_empty() || rest.split_whitespace().count() != 1 {
            continue;
        }
        return Some(if rest.starts_with('/') { rest.to_string() } else { format!("{dir}/{rest}") });
    }
    None
}

fn collect_sources(dir: &str) -> Result<Vec<String>, String> {
    let mut page = [stoat_protocol::DirRecord::default(); 16];
    let mut offset = 0u64;
    let mut sources = Vec::new();
    loop {
        let count = stoat_rt::read_dir_page(dir, offset, &mut page).map_err(|error| format!("read_dir ({})", error.0))?;
        if count == 0 {
            break;
        }
        for record in &page[..count] {
            if record.kind != 0 {
                continue;
            }
            let Some(name) = record.name() else { continue };
            if name.ends_with(".c") {
                sources.push(format!("{}/{}", dir.trim_end_matches('/'), name));
            }
        }
        offset += (count * core::mem::size_of::<stoat_protocol::DirRecord>()) as u64;
        if sources.len() > 64 {
            break;
        }
    }
    sources.sort();
    Ok(sources)
}

fn parse_diagnostics(text: &str) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((file, rest)) = line.split_once(':') else { continue };
        if file.is_empty() || file.len() > 512 {
            continue;
        }
        let Some((number, rest)) = rest.split_once(':') else { continue };
        let Ok(number) = number.trim().parse::<usize>() else { continue };
        let (error, message) = if let Some(message) = rest.trim_start().strip_prefix("error:") {
            (true, message)
        } else if let Some(message) = rest.trim_start().strip_prefix("warning:") {
            (false, message)
        } else {
            continue;
        };
        out.push(Diagnostic { file: String::from(file), line: number, text: message.trim().to_string(), error });
        if out.len() >= 32 {
            break;
        }
    }
    out
}

/// Finds `query` at or after `from`, wrapping to the start of the document.
fn find_in(buffer: &TextBuffer, query: &str, from: Pos) -> Option<(Pos, Pos)> {
    let needle: Vec<char> = query.chars().collect();
    if needle.is_empty() {
        return None;
    }
    let lines = buffer.line_count();
    for step in 0..lines {
        let line_index = (from.line + step) % lines;
        let line = buffer.line(line_index);
        let start_col = if step == 0 { from.col.min(line.len()) } else { 0 };
        let mut col = start_col;
        while col + needle.len() <= line.len() {
            if line[col..col + needle.len()] == needle[..] {
                return Some((Pos::new(line_index, col), Pos::new(line_index, col + needle.len())));
            }
            col += 1;
        }
    }
    None
}

fn prompt_hint(kind: PromptKind) -> &'static str {
    match kind {
        PromptKind::Open => "Open: type an absolute path and press Enter",
        PromptKind::SaveAs => "Save as: type an absolute path and press Enter",
        PromptKind::Find => "Find: type text and press Enter",
        PromptKind::ReplaceFind => "Replace: type text and press Enter",
        PromptKind::ReplaceWith => "Replace with: type text and press Enter",
        PromptKind::Goto => "Go to line: type a line number and press Enter",
    }
}

fn fit_text(text: &str, columns: i32) -> String {
    let columns = columns.max(4) as usize;
    let count = text.chars().count();
    if count <= columns {
        return String::from(text);
    }
    let mut out: String = text.chars().take(columns.saturating_sub(1)).collect();
    out.push('~');
    out
}

fn top_buttons(_width: i32) -> [Rect; 8] {
    let labels = [4, 5, 4, 5, 4, 6, 7, 5];
    let mut rects = [Rect::new(0, 0, 0, 0); 8];
    let mut x = 8;
    for (index, chars) in labels.into_iter().enumerate() {
        let w = chars * 7 + 16;
        rects[index] = Rect::new(x, 5, w, 20);
        x += w + 4;
    }
    rects
}

fn scan_block_comment(line: &[char], mut inside: bool) -> bool {
    let mut index = 0;
    let mut in_string = false;
    while index < line.len() {
        if inside {
            if line[index] == '*' && line.get(index + 1) == Some(&'/') {
                inside = false;
                index += 2;
                continue;
            }
            index += 1;
            continue;
        }
        let ch = line[index];
        if in_string {
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == '"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
        } else if ch == '/' && line.get(index + 1) == Some(&'/') {
            break;
        } else if ch == '/' && line.get(index + 1) == Some(&'*') {
            inside = true;
            index += 2;
            continue;
        }
        index += 1;
    }
    inside
}

/// Splits one line into coloured runs for C syntax highlighting. The state of
/// a block comment is carried between lines by the caller.
fn syntax_runs(line: &[char], start_in_comment: bool) -> (Vec<(String, Color)>, bool) {
    let mut runs: Vec<(String, Color)> = Vec::new();
    let mut index = 0;
    let mut inside = start_in_comment;
    let preprocessor = line.first().map(|c| *c == '#').unwrap_or(false);
    while index < line.len() {
        let ch = line[index];
        if inside {
            let start = index;
            while index < line.len() {
                if line[index] == '*' && line.get(index + 1) == Some(&'/') {
                    index += 2;
                    inside = false;
                    break;
                }
                index += 1;
            }
            push_run(&mut runs, &line[start..index], syntax_comment());
            continue;
        }
        if ch == '/' && line.get(index + 1) == Some(&'/') {
            push_run(&mut runs, &line[index..], syntax_comment());
            break;
        }
        if ch == '/' && line.get(index + 1) == Some(&'*') {
            push_run(&mut runs, &line[index..index + 2], syntax_comment());
            inside = true;
            index += 2;
            continue;
        }
        if ch == '"' || ch == '\'' {
            let quote = ch;
            let start = index;
            index += 1;
            while index < line.len() {
                if line[index] == '\\' {
                    index += 2;
                    continue;
                }
                if line[index] == quote {
                    index += 1;
                    break;
                }
                index += 1;
            }
            push_run(&mut runs, &line[start..index.min(line.len())], syntax_string());
            continue;
        }
        if ch.is_ascii_digit() {
            let start = index;
            while index < line.len() && (line[index].is_ascii_alphanumeric() || line[index] == '.' || line[index] == '_') {
                index += 1;
            }
            push_run(&mut runs, &line[start..index], syntax_number());
            continue;
        }
        if ch.is_alphabetic() || ch == '_' {
            let start = index;
            while index < line.len() && (line[index].is_alphanumeric() || line[index] == '_') {
                index += 1;
            }
            let word: String = line[start..index].iter().collect();
            let color = if KEYWORDS.contains(&word.as_str()) {
                syntax_keyword()
            } else if preprocessor {
                syntax_preprocessor()
            } else {
                palette::text()
            };
            push_run(&mut runs, &line[start..index], color);
            continue;
        }
        let start = index;
        index += 1;
        let color = if preprocessor { syntax_preprocessor() } else { palette::text() };
        push_run(&mut runs, &line[start..index], color);
    }
    // Collapse adjacent runs of the same colour so painting does not issue a
    // draw call per character.
    let mut merged: Vec<(String, Color)> = Vec::new();
    for (text, color) in runs {
        if let Some((last, last_color)) = merged.last_mut() {
            if *last_color == color {
                last.push_str(&text);
                continue;
            }
        }
        merged.push((text, color));
    }
    (merged, inside)
}

/// The whitespace to insert after Enter: the current line's indentation, plus
/// one level when the line opens a block. This is a pure function so the
/// editing rule is testable without a running guest.
fn indent_after_enter(line: &[char]) -> String {
    let mut indent: String = line.iter().take_while(|c| **c == ' ' || **c == '\t').collect();
    let trimmed: String = line.iter().skip(indent.chars().count()).collect();
    if trimmed.trim_end().ends_with('{') {
        indent.push_str("    ");
    }
    indent
}

fn push_run(runs: &mut Vec<(String, Color)>, chars: &[char], color: Color) {
    if chars.is_empty() {
        return;
    }
    let text: String = chars.iter().collect();
    if let Some((last, last_color)) = runs.last_mut() {
        if *last_color == color {
            last.push_str(&text);
            return;
        }
    }
    runs.push((text, color));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_carry_file_line_and_severity() {
        let log = "main.c:6: error: ';' expected (got \"}\")\nmain.c:9: warning: unused variable 'x'\nnot a diagnostic\n";
        let parsed = parse_diagnostics(log);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].file, "main.c");
        assert_eq!(parsed[0].line, 6);
        assert!(parsed[0].error);
        assert!(!parsed[1].error);
    }

    #[test]
    fn syntax_highlighting_marks_keywords_strings_and_comments() {
        let line: Vec<char> = "int main(void) { /* hi */ return 0; }".chars().collect();
        let (runs, inside) = syntax_runs(&line, false);
        assert!(!inside);
        assert!(runs.iter().any(|(text, color)| text == "int" && *color == syntax_keyword()));
        assert!(runs.iter().any(|(text, color)| text.contains("/* hi */") && *color == syntax_comment()));
        let string: Vec<char> = "\"hello\"".chars().collect();
        let (runs, _) = syntax_runs(&string, false);
        assert!(runs.iter().any(|(_, color)| *color == syntax_string()));
    }

    #[test]
    fn block_comments_carry_across_lines() {
        let first: Vec<char> = "/* start".chars().collect();
        let second: Vec<char> = "still */ int".chars().collect();
        let (_, inside) = syntax_runs(&first, false);
        assert!(inside);
        let (runs, inside) = syntax_runs(&second, inside);
        assert!(!inside);
        assert!(runs.iter().any(|(text, color)| text.contains("int") && *color == syntax_keyword()));
    }

    #[test]
    fn find_wraps_and_returns_character_positions() {
        let buffer = TextBuffer::from_text("alpha\nbeta alpha\n");
        let found = find_in(&buffer, "alpha", Pos::new(1, 0)).unwrap();
        assert_eq!(found.0, Pos::new(1, 5));
        let wrapped = find_in(&buffer, "alpha", Pos::new(1, 9)).unwrap();
        assert_eq!(wrapped.0, Pos::new(0, 0));
    }

    #[test]
    fn auto_indent_copies_indentation_and_opens_a_block() {
        let line: Vec<char> = "    if (x) {".chars().collect();
        assert_eq!(indent_after_enter(&line), "        ");
        let plain: Vec<char> = "return 1;".chars().collect();
        assert_eq!(indent_after_enter(&plain), "");
    }

    #[test]
    fn undoing_an_auto_indented_newline_restores_the_line() {
        let mut buffer = TextBuffer::from_text("if (x) {");
        buffer.set_cursor(Pos::new(0, 8), false);
        let mut history = TextHistory::new(&buffer);
        let before = buffer.clone();
        buffer.insert_char('\n');
        let line: Vec<char> = "if (x) {".chars().collect();
        for ch in indent_after_enter(&line).chars() {
            buffer.insert_char(ch);
        }
        history.record(before, &mut buffer);
        assert_eq!(buffer.to_text(), "if (x) {\n    ");
        assert!(history.undo(&mut buffer));
        assert_eq!(buffer.to_text(), "if (x) {");
        assert!(history.redo(&mut buffer));
        assert_eq!(buffer.to_text(), "if (x) {\n    ");
    }

    #[test]
    fn output_name_is_a_safe_file_name() {
        assert_eq!(output_name("/home/stoat/Projects/hello"), "hello");
        assert_eq!(output_name("/home/stoat/Projects/my app!"), "my_app_");
    }
}
