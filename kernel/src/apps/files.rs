//! Tiger Files: a graphical file manager over the virtual file system.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use tiger_gfx::canvas::Canvas;
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect, Size};
use tiger_input::{Button, Key, KeyEvent, PointerEvent, PointerKind};
use tiger_util::assoc;
use tiger_util::lineedit::LineEditor;
use tiger_util::textsel;
use tiger_util::{human, scroll};
use tiger_vfs::{DirEntry, NodeKind, VfsError, path};

use super::{App, AppCtx, AppEvent, AppKind, DragPhase, PaintCtx};
use crate::ui::cursor::CursorKind;
use crate::ui::icons::{self, Glyph};
use crate::ui::menu::{ContextMenu, MenuEvent, MenuItem};
use crate::ui::theme::{Fonts, Theme, palette};
use crate::ui::widgets::{self, ButtonKind, Interaction};

const TOOLBAR_H: i32 = 48;
const STATUS_H: i32 = 26;
const SIDEBAR_W: i32 = 164;
const DETAILS_W: i32 = 236;
/// The details panel is hidden when the window is narrower than this.
const DETAILS_MIN_WIDTH: i32 = 960;
const HEADER_H: i32 = 28;
const ROW_H: i32 = 30;
const HOME: &str = "/home/tiger";
const DOUBLE_CLICK_MS: u64 = 450;
const PREVIEW_BYTES: usize = 4096;
const PREVIEW_LINES: usize = 14;

const PLACES: [(&str, &str); 7] = [
    ("Home", HOME),
    ("Desktop", "/home/tiger/Desktop"),
    ("Documents", "/home/tiger/Documents"),
    ("Computer", "/"),
    ("Temporary files", "/tmp"),
    ("System files", "/sys"),
    ("Programs", "/bin"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Back,
    Up,
    Home,
    Refresh,
    NewFolder,
    NewFile,
    Delete,
    Location,
    /// A breadcrumb of the current path (index into `crumb_rects`).
    Crumb(usize),
    Place(usize),
    SortName,
    SortSize,
    SortType,
    Row(usize),
    Scrollbar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SortBy {
    Name,
    Type,
    Size,
}

impl SortBy {
    fn label(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Type => "type",
            Self::Size => "size",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Info,
    Ok,
    Error,
}

enum Mode {
    Browse,
    Location {
        editor: LineEditor,
        selected: bool,
    },
    /// Typing a name for a new folder (`true`) or file (`false`).
    Naming {
        folder: bool,
        editor: LineEditor,
        /// The whole name is selected: the next character replaces it.
        selected: bool,
        rename_from: Option<String>,
    },
}

enum Preview {
    None,
    Directory(usize),
    Text(Vec<String>, bool),
    Binary(Vec<String>),
    Error(String),
}

struct Layout {
    back: Rect,
    up: Rect,
    home: Rect,
    refresh: Rect,
    path: Rect,
    new_folder: Rect,
    new_file: Rect,
    delete: Rect,
    sidebar: Rect,
    list: Rect,
    rows_area: Rect,
    details: Option<Rect>,
    status: Rect,
}

impl Layout {
    fn new(size: Size) -> Self {
        let button = |x| Rect::new(x, 7, 34, 34);
        let actions_w = 3 * 34 + 2 * 6;
        let actions_x = size.w - 10 - actions_w;
        let body_y = TOOLBAR_H;
        let body_h = (size.h - TOOLBAR_H - STATUS_H).max(0);
        let details = (size.w >= DETAILS_MIN_WIDTH).then(|| Rect::new(size.w - DETAILS_W, body_y, DETAILS_W, body_h));
        let list_right = details.map_or(size.w, |d| d.x);
        let list = Rect::new(SIDEBAR_W, body_y, list_right - SIDEBAR_W, body_h);
        Self {
            back: button(10),
            up: button(50),
            home: button(90),
            refresh: button(130),
            path: Rect::new(176, 7, (actions_x - 176 - 12).max(40), 34),
            new_folder: Rect::new(actions_x, 7, 34, 34),
            new_file: Rect::new(actions_x + 40, 7, 34, 34),
            delete: Rect::new(actions_x + 80, 7, 34, 34),
            sidebar: Rect::new(0, body_y, SIDEBAR_W, body_h),
            rows_area: Rect::new(list.x, list.y + HEADER_H, list.w, (list.h - HEADER_H).max(0)),
            list,
            details,
            status: Rect::new(0, size.h - STATUS_H, size.w, STATUS_H),
        }
    }

    fn place_rect(&self, i: usize) -> Rect {
        Rect::new(self.sidebar.x + 8, self.sidebar.y + 36 + i as i32 * 34, self.sidebar.w - 16, 30)
    }

    fn visible_rows(&self) -> usize {
        (self.rows_area.h / ROW_H).max(0) as usize
    }

    fn sort_rects(&self) -> [(Rect, Target); 3] {
        let header = Rect::new(self.list.x, self.list.y, self.list.w, HEADER_H);
        let size_x = self.list.right() - 150;
        let type_x = self.list.right() - 76;
        [
            (Rect::new(self.list.x + 36, header.y, (size_x - (self.list.x + 36) - 6).max(40), HEADER_H), Target::SortName),
            (Rect::new(size_x - 8, header.y, 64, HEADER_H), Target::SortSize),
            (Rect::new(type_x + 2, header.y, 70, HEADER_H), Target::SortType),
        ]
    }
}

#[derive(Clone)]
struct FileClipboard {
    cut: bool,
    paths: Vec<String>,
}

/// A drag in progress. Paths are snapshotted when the threshold is crossed so
/// a directory refresh cannot change what will be moved.
struct Drag {
    pos: Point,
    paths: Vec<String>,
    target: Option<usize>,
    copy: bool,
    /// The kernel owns this gesture; the local path is only for the legacy
    /// in-process desktop and for a refused DRAG_BEGIN fallback.
    external: bool,
}

/// A rubber-band selection started on empty list space.
struct SelectionBox {
    start: Point,
    current: Point,
    reported: bool,
}

pub struct Files {
    cwd: String,
    entries: Vec<DirEntry>,
    /// Primary row used by preview, Open and Rename.
    selected: Option<usize>,
    /// Complete selection; always contains `selected` when non-empty.
    selection: Vec<usize>,
    scroll: usize,
    back_stack: Vec<String>,
    forward_stack: Vec<String>,
    size: Size,
    sort: SortBy,
    sort_desc: bool,
    hover: Option<Target>,
    pressed: Option<Target>,
    last_click: Option<(u64, usize)>,
    mode: Mode,
    status: String,
    storage_label: String,
    tone: Tone,
    preview: Preview,
    dragging_scrollbar: Option<i32>,
    blink: bool,
    menu: ContextMenu,
    /// Row the open menu was opened for; informational and cleared on close.
    menu_row: Option<usize>,
    ctrl_down: bool,
    shift_down: bool,
    /// A Ctrl-click on an already-selected row is resolved on release, so
    /// starting a Ctrl-drag does not remove that row from the payload first.
    pending_toggle: Option<usize>,
    drag_start: Option<(Point, usize)>,
    drag: Option<Drag>,
    /// Folder row under an external drag; painted but never given focus.
    external_target: Option<usize>,
    /// Target and time at which the pointer entered it, for delayed tooltips.
    hover_since: Option<(Target, u64)>,
    tooltip_painted: bool,
    selection_box: Option<SelectionBox>,
    properties: Option<usize>,
    clipboard: Option<FileClipboard>,
    confirm_delete: bool,
    /// A failure to announce as a desktop notification after the current event.
    pending_notice: Option<String>,
    /// Typed characters narrow the listing to names containing them (case
    /// insensitive); Escape clears it and leaving the folder resets it.
    filter: String,
    /// Entries in the folder before filtering, for the status line.
    unfiltered: usize,
    /// The folder whose breadcrumb geometry was last written to the log.
    crumb_logged: String,
}

impl Files {
    pub fn new(arg: Option<&str>) -> Self {
        let start = arg.filter(|p| crate::fs::with(|v| v.is_dir(p))).unwrap_or(HOME);
        let mut files = Self {
            pending_notice: None,
            cwd: String::from(start),
            entries: Vec::new(),
            selected: None,
            selection: Vec::new(),
            scroll: 0,
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            size: AppKind::Files.default_size(),
            sort: SortBy::Name,
            sort_desc: false,
            hover: None,
            pressed: None,
            last_click: None,
            mode: Mode::Browse,
            status: String::new(),
            storage_label: String::new(),
            tone: Tone::Info,
            preview: Preview::None,
            dragging_scrollbar: None,
            blink: true,
            menu: ContextMenu::default(),
            menu_row: None,
            ctrl_down: false,
            shift_down: false,
            pending_toggle: None,
            drag_start: None,
            drag: None,
            external_target: None,
            hover_since: None,
            tooltip_painted: false,
            selection_box: None,
            properties: None,
            clipboard: None,
            confirm_delete: false,
            filter: String::new(),
            unfiltered: 0,
            crumb_logged: String::new(),
        };
        files.refresh();
        files
    }

    /// Queues a desktop notification for a failed file operation; it is posted
    /// when the event that caused it finishes, because only then is the
    /// application context available.
    fn fail_notice(&mut self, summary: &str) {
        self.pending_notice = Some(String::from(summary));
    }

    fn set_status(&mut self, tone: Tone, text: impl Into<String>) {
        self.tone = tone;
        self.status = text.into();
        // Failures are logged too: they are what a user is told, and the
        // automated desktop tests read them back from the serial console.
        if tone == Tone::Error {
            crate::log::info!("files", "error shown: {}", self.status);
        }
    }

    /// Re-reads the current directory.
    fn refresh(&mut self) {
        // If the directory vanished, fall back to the nearest existing parent.
        while !crate::fs::with(|v| v.is_dir(&self.cwd)) {
            match path::split_parent(&self.cwd) {
                Some((parent, _)) => self.cwd = parent.to_string(),
                None => break,
            }
        }
        let previous_selected = self.selected.and_then(|i| self.entries.get(i)).map(|entry| entry.name.clone());
        let previous_selection: Vec<String> =
            self.selection.iter().filter_map(|&i| self.entries.get(i)).map(|entry| entry.name.clone()).collect();
        self.storage_label = match crate::fs::with(|v| v.space(&self.cwd)) {
            Ok(space) => format!(
                "{}{} free",
                if space.persistent { "" } else { "Temporary storage · " },
                human::bytes(space.total_bytes.saturating_sub(space.used_bytes))
            ),
            Err(_) => String::new(),
        };
        match crate::fs::with(|v| v.read_dir(&self.cwd)) {
            Ok(mut entries) => {
                let sort = self.sort;
                let descending = self.sort_desc;
                entries.sort_by(|a, b| {
                    // Folders remain grouped first regardless of direction; the
                    // selected column orders within each group.
                    (b.kind == NodeKind::Directory)
                        .cmp(&(a.kind == NodeKind::Directory))
                        .then_with(|| {
                            let order = match sort {
                                SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                                SortBy::Type => file_type(a).cmp(file_type(b)),
                                SortBy::Size => a.size.cmp(&b.size),
                            };
                            if descending { order.reverse() } else { order }
                        })
                        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                });
                self.unfiltered = entries.len();
                if !self.filter.is_empty() {
                    let needle = self.filter.clone();
                    entries.retain(|entry| !textsel::find_all(&entry.name, &needle, true).is_empty());
                }
                self.entries = entries;
                let names: Vec<&str> = self.entries.iter().map(|entry| entry.name.as_str()).collect();
                crate::log::info!("files", "listed {} ({} items): {}", self.cwd, names.len(), names.join(", "));
            }
            Err(e) => {
                self.entries.clear();
                self.set_status(Tone::Error, format!("Couldn't open this folder because {}.", e.reason()));
            }
        }
        // Selections survive a refresh by path, not by row index: creating,
        // sorting or moving a file must not silently select a different item.
        self.selection = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| previous_selection.iter().any(|name| name == &entry.name))
            .map(|(i, _)| i)
            .collect();
        self.selected = previous_selected.and_then(|name| self.entries.iter().position(|entry| entry.name == name));
        if self.selected.is_none() {
            self.selected = self.selection.last().copied();
        }
        if let Some(selected) = self.selected
            && !self.selection.contains(&selected)
        {
            self.selection.push(selected);
        }
        self.clamp_scroll();
        self.update_preview();
    }

    fn selected_paths(&self) -> Vec<String> {
        self.selection.iter().filter_map(|&i| self.entries.get(i)).map(|entry| path::join(&self.cwd, &entry.name)).collect()
    }

    fn is_selected(&self, index: usize) -> bool {
        self.selection.contains(&index)
    }

    fn log_selection(&self) {
        crate::log::info!("files", "selection {} item(s): {}", self.selection.len(), self.selected_paths().join(", "));
    }

    fn toggle_selection(&mut self, index: usize) {
        if let Some(at) = self.selection.iter().position(|&i| i == index) {
            self.selection.remove(at);
            if self.selected == Some(index) {
                self.selected = self.selection.last().copied();
            }
        } else {
            self.selection.push(index);
            self.selected = Some(index);
        }
        self.ensure_selection_visible();
        self.update_preview();
        self.log_selection();
    }

    fn range_selection(&mut self, index: usize) {
        let anchor = self.selected.unwrap_or(index);
        let (start, end) = if anchor <= index { (anchor, index) } else { (index, anchor) };
        self.selection = (start..=end).collect();
        self.selected = Some(index);
        self.ensure_selection_visible();
        self.update_preview();
        self.log_selection();
    }

    fn navigate(&mut self, target: &str, record: bool) {
        self.properties = None;
        if !crate::fs::with(|v| v.is_dir(target)) {
            return self.set_status(Tone::Error, format!("{target} is not a directory"));
        }
        if record && target != self.cwd {
            if self.back_stack.len() >= 64 {
                self.back_stack.remove(0);
            }
            self.back_stack.push(self.cwd.clone());
            self.forward_stack.clear();
        }
        self.cwd = target.to_string();
        self.filter.clear();
        self.selected = None;
        self.selection.clear();
        self.scroll = 0;
        self.mode = Mode::Browse;
        self.refresh();
        let count = self.entries.len();
        self.set_status(Tone::Info, format!("{count} item{}", if count == 1 { "" } else { "s" }));
        crate::log::info!("files", "navigated to {}", self.cwd);
    }

    fn go_up(&mut self) {
        if let Some((parent, _)) = path::split_parent(&self.cwd) {
            let parent = parent.to_string();
            self.navigate(&parent, true);
        }
    }

    fn go_back(&mut self) {
        if let Some(previous) = self.back_stack.pop() {
            self.forward_stack.push(self.cwd.clone());
            self.navigate(&previous, false);
        }
    }

    fn go_forward(&mut self) {
        if let Some(next) = self.forward_stack.pop() {
            self.back_stack.push(self.cwd.clone());
            self.navigate(&next, false);
        }
    }

    /// Narrows the listing to names containing the typed text and selects the
    /// first match, so Enter opens it.
    fn set_filter(&mut self, text: String) {
        self.filter = text;
        self.properties = None;
        self.confirm_delete = false;
        self.refresh();
        self.scroll = 0;
        if self.filter.is_empty() {
            self.set_status(Tone::Info, format!("{} items", self.entries.len()));
            crate::log::info!("files", "filter cleared: {} items", self.entries.len());
            return;
        }
        let shown = self.entries.len();
        let total = self.unfiltered;
        if shown == 0 {
            self.selected = None;
            self.selection.clear();
            self.update_preview();
            self.set_status(Tone::Error, format!("Nothing matches \"{}\". Backspace edits the filter, Esc clears it.", self.filter));
        } else {
            self.select(Some(0));
            self.set_status(Tone::Info, format!("Filter \"{}\": {shown} of {total}; Esc clears", self.filter));
        }
        crate::log::info!("files", "filter \"{}\": {shown} of {total} items", self.filter);
    }

    /// The breadcrumb buttons for the current path, with the folder each goes to.
    /// When the path is too long the leftmost crumbs are replaced by "...".
    fn crumb_rects(&self, layout: &Layout) -> Vec<(Rect, String, String)> {
        let crumbs = textsel::crumbs(&self.cwd);
        let face = Fonts::BODY;
        let widths: Vec<i32> = crumbs.iter().map(|c| face.text_width(&c.label) + 16).collect();
        let gap = 14;
        let avail = layout.path.w - 16 - 28;
        let start = textsel::first_visible_crumb(&widths, gap, avail);
        let mut out = Vec::new();
        let mut x = layout.path.x + 8;
        if start > 0 {
            out.push((Rect::new(x, layout.path.y + 4, 28, layout.path.h - 8), String::from("..."), crumbs[start - 1].path.clone()));
            x += 28 + gap;
        }
        for (i, crumb) in crumbs.iter().enumerate().skip(start) {
            out.push((Rect::new(x, layout.path.y + 4, widths[i], layout.path.h - 8), crumb.label.clone(), crumb.path.clone()));
            x += widths[i] + gap;
        }
        out
    }

    fn edit_location(&mut self) {
        let mut editor = LineEditor::new();
        editor.insert_str(&self.cwd);
        self.mode = Mode::Location { editor, selected: true };
        self.blink = true;
        self.set_status(Tone::Info, "Type a folder path and press Enter. Esc cancels.");
    }

    fn open_selected(&mut self, ctx: &mut AppCtx) {
        let Some(index) = self.selected else { return };
        let entry = self.entries[index].clone();
        let full = path::join(&self.cwd, &entry.name);
        if entry.kind == NodeKind::Directory {
            return self.navigate(&full, true);
        }
        // The name decides known types; for anything else the first bytes do,
        // so a binary file is never handed to the text editor.
        let handler = assoc::handler_for(&entry.name, || {
            let mut head = alloc::vec![0u8; 512];
            let length = crate::fs::with(|v| v.read_at(&full, &mut head, 0)).ok()?;
            head.truncate(length);
            Some(head)
        });
        match handler {
            assoc::Handler::Program => match crate::process::spawn_path(&full) {
                Ok(pid) => {
                    self.set_status(Tone::Ok, format!("Started {}", entry.name));
                    crate::log::info!("files", "started PID {pid}: {full}");
                }
                Err(error) => self.set_status(Tone::Error, format!("Couldn't start {}: {error}", entry.name)),
            },
            assoc::Handler::WindowsProgram => {
                // TigerWin is an ordinary Ring 3 ELF. Files passes the image as
                // an argument; it never executes the PE directly or grants it
                // any capability the runtime does not already have.
                const RUNTIME: &str = "/bin/tigerwin.elf";
                let argv = alloc::vec![b"tigerwin".to_vec(), full.as_bytes().to_vec()];
                match crate::process::spawn_argv(RUNTIME, argv, Vec::new(), &self.cwd) {
                    Ok(pid) => {
                        self.set_status(Tone::Ok, format!("Started {} (Windows program)", entry.name));
                        crate::log::info!("files", "started Windows PE PID {pid}: {full}");
                    }
                    Err(error) => self.set_status(Tone::Error, format!("Couldn't start {}: {error}", entry.name)),
                }
            }
            assoc::Handler::Package => {
                crate::log::info!("files", "open package {full} in Apps");
                ctx.open(AppKind::Installer, Some(&full));
                self.set_status(Tone::Ok, format!("Opened {} in Apps", entry.name));
            }
            assoc::Handler::TextEditor => {
                crate::log::info!("files", "open {full} in Notes");
                ctx.open(AppKind::Notes, Some(&full));
                self.set_status(Tone::Ok, format!("Opened {} in Notes", entry.name));
            }
            assoc::Handler::Unsupported => {
                crate::log::info!("files", "no application is associated with {}", entry.name);
                self.set_status(Tone::Info, format!("There is no app to open {}", entry.name));
            }
        }
    }

    fn request_delete(&mut self) {
        if self.selection.is_empty() {
            return self.set_status(Tone::Info, "Select something to delete");
        }
        self.confirm_delete = true;
        self.set_status(
            Tone::Error,
            format!("Delete {}? This can't be undone. Press Delete to confirm, Esc to cancel.", human::count(self.selection.len(), "item")),
        );
    }

    fn delete_selected(&mut self) {
        self.confirm_delete = false;
        let paths = self.selected_paths();
        if paths.is_empty() {
            return self.set_status(Tone::Info, "Select something to delete");
        }
        let mut deleted = 0usize;
        let mut first_error = None;
        for full in &paths {
            match crate::fs::with(|v| v.remove(full)) {
                Ok(()) => {
                    deleted += 1;
                    crate::log::info!("files", "deleted {full}");
                }
                Err(error) => {
                    first_error.get_or_insert_with(|| format!("{full}: {}", error.reason()));
                }
            };
        }
        self.selected = None;
        self.selection.clear();
        self.refresh();
        match first_error {
            Some(error) => {
                self.fail_notice(&format!("Deleted {deleted} of {}. {error}", human::count(paths.len(), "item")));
                self.set_status(Tone::Error, format!("Deleted {deleted} of {}. {error}", human::count(paths.len(), "item")))
            }
            None => self.set_status(Tone::Ok, format!("Deleted {}", human::count(deleted, "item"))),
        }
    }

    fn set_clipboard(&mut self, cut: bool) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return self.set_status(Tone::Info, "Select something to copy first");
        }
        let count = paths.len();
        if !crate::clipboard::set_files(cut, &paths) {
            return self.set_status(Tone::Error, "Couldn't copy that selection");
        }
        crate::log::info!("files", "clipboard {} item(s): {}", if cut { "cut" } else { "copied" }, paths.join(", "));
        self.clipboard = Some(FileClipboard { cut, paths });
        self.set_status(Tone::Info, format!("{} {count} item(s)", if cut { "Cut" } else { "Copied" }));
    }

    fn paste(&mut self) {
        // New names must not be hidden by a stale filter.
        self.filter.clear();
        // Always read the central clipboard at paste time: another window may
        // have replaced it, and a stale local cut would delete unrelated files.
        let Some((cut, paths)) = crate::clipboard::get_files() else {
            return self.set_status(Tone::Info, "There is nothing to paste");
        };
        let clip = FileClipboard { cut, paths };
        let mut done = 0usize;
        let mut renamed = 0usize;
        let mut skipped = 0usize;
        let mut first_error = None;
        let mut last_name = None;
        for src in &clip.paths {
            let Some((parent, name)) = path::split_parent(src) else { continue };
            if clip.cut && parent == self.cwd {
                // Moving something into the folder it is already in changes nothing.
                skipped += 1;
                continue;
            }
            if inside(&self.cwd, src) {
                first_error.get_or_insert_with(|| format!("Can't put {name} inside itself"));
                continue;
            }
            // Never overwrite: a name that is taken gets "copy" appended.
            let mut final_name = String::from(name);
            if crate::fs::with(|v| v.exists(&path::join(&self.cwd, name))) {
                final_name = unique_name(&self.cwd, name);
                renamed += 1;
            }
            let destination = path::join(&self.cwd, &final_name);
            let result = if clip.cut { crate::fs::with(|v| v.rename(src, &destination)) } else { copy_path(src, &destination) };
            match result {
                Ok(()) => {
                    done += 1;
                    last_name = Some(final_name);
                    crate::log::info!("files", "{} {src} to {destination}", if clip.cut { "moved" } else { "copied" });
                }
                Err(error) => {
                    first_error.get_or_insert_with(|| format!("{name}: {}", error.reason()));
                }
            }
        }
        if clip.cut && done + skipped == clip.paths.len() {
            // A cut is consumed by a complete paste. Keeping its paths would
            // let a later paste delete an unrelated file created at the same
            // name, so clear the central clipboard as well as the local copy.
            crate::clipboard::clear();
            self.clipboard = None;
        }
        self.selected = None;
        self.selection.clear();
        self.refresh();
        if let Some(name) = last_name {
            self.select(self.entries.iter().position(|entry| entry.name == name));
        }
        let note = if renamed > 0 { format!(" ({renamed} renamed so nothing was overwritten)") } else { String::new() };
        match first_error {
            Some(error) => {
                self.fail_notice(&format!("Pasted {done} of {}. {error}", human::count(clip.paths.len(), "item")));
                self.set_status(Tone::Error, format!("Pasted {done} of {}. {error}", human::count(clip.paths.len(), "item")))
            }
            None if done == 0 && skipped > 0 => self.set_status(Tone::Info, "Already in this folder"),
            None => self.set_status(Tone::Ok, format!("Pasted {}{note}", human::count(done, "item"))),
        }
    }

    /// Makes a copy of each selected item next to the original.
    fn duplicate(&mut self) {
        // New names must not be hidden by a stale filter.
        self.filter.clear();
        let paths = self.selected_paths();
        if paths.is_empty() {
            return self.set_status(Tone::Info, "Select something to duplicate");
        }
        let mut done = 0usize;
        let mut first_error = None;
        let mut last_name = None;
        for src in &paths {
            let Some((parent, name)) = path::split_parent(src) else { continue };
            let copy_name = unique_name(parent, name);
            let destination = path::join(parent, &copy_name);
            match copy_path(src, &destination) {
                Ok(()) => {
                    done += 1;
                    crate::log::info!("files", "duplicated {src} to {destination}");
                    last_name = Some(copy_name);
                }
                Err(error) => {
                    first_error.get_or_insert_with(|| format!("{name}: {}", error.reason()));
                }
            }
        }
        self.refresh();
        if let Some(name) = last_name {
            self.select(self.entries.iter().position(|entry| entry.name == name));
        }
        match first_error {
            Some(error) => {
                self.fail_notice(&format!("Duplicated {done} of {}. {error}", human::count(paths.len(), "item")));
                self.set_status(Tone::Error, format!("Duplicated {done} of {}. {error}", human::count(paths.len(), "item")))
            }
            None => self.set_status(Tone::Ok, format!("Duplicated {}", human::count(done, "item"))),
        }
    }

    fn finish_drag(&mut self, drag: Drag) {
        let Some(index) = drag.target else {
            crate::log::info!("files", "drop ignored: no folder under pointer ({} item(s))", drag.paths.len());
            return self.set_status(Tone::Info, "Drop items on a folder to move them");
        };
        let Some(entry) = self.entries.get(index) else { return };
        if entry.kind != NodeKind::Directory {
            crate::log::info!("files", "drop ignored: destination is not a folder");
            return self.set_status(Tone::Error, "That isn't a folder");
        }
        let folder = entry.name.clone();
        let destination = path::join(&self.cwd, &folder);
        let mut done = 0usize;
        let mut first_error = None;
        for src in &drag.paths {
            let Some((parent, name)) = path::split_parent(src) else { continue };
            if parent == destination {
                continue;
            }
            let target = path::join(&destination, name);
            if crate::fs::with(|v| v.exists(&target)) {
                first_error.get_or_insert_with(|| format!("{name} already exists here"));
                continue;
            }
            let result = if drag.copy { copy_path(src, &target) } else { crate::fs::with(|v| v.rename(src, &target)) };
            match result {
                Ok(()) => {
                    done += 1;
                    crate::log::info!("files", "{} {src} to {target}", if drag.copy { "copied" } else { "moved" });
                }
                Err(error) => {
                    first_error.get_or_insert_with(|| format!("{name}: {}", error.reason()));
                }
            }
        }
        self.refresh();
        crate::log::info!("files", "drop {} {done}/{} item(s) into {folder}", if drag.copy { "copied" } else { "moved" }, drag.paths.len());
        if let Some(i) = self.entries.iter().position(|entry| entry.name == folder) {
            self.selected = Some(i);
            self.selection = alloc::vec![i];
            self.update_preview();
            self.ensure_selection_visible();
        }
        match first_error {
            Some(error) => self.set_status(Tone::Error, format!("Moved {done} of {}. {error}", human::count(drag.paths.len(), "item"))),
            None => self.set_status(
                Tone::Ok,
                format!("{} {} into {folder}", if drag.copy { "Copied" } else { "Moved" }, human::count(done, "item")),
            ),
        }
    }

    fn create_named(&mut self, folder: bool, name: &str) {
        // New names must not be hidden by a stale filter.
        self.filter.clear();
        let name = name.trim();
        if name.is_empty() {
            self.mode = Mode::Browse;
            return;
        }
        if path::validate_name(name).is_err() {
            return self.set_status(Tone::Error, "That isn't a valid name");
        }
        let full = path::join(&self.cwd, name);
        let result = crate::fs::with(|v| {
            if v.exists(&full) {
                Err(VfsError::AlreadyExists)
            } else if folder {
                v.create_dir(&full)
            } else {
                v.write_file(&full, b"")
            }
        });
        match result {
            Ok(()) => {
                crate::log::info!("files", "created {full}");
                self.mode = Mode::Browse;
                self.refresh();
                self.select(self.entries.iter().position(|e| e.name == name));
                self.set_status(Tone::Ok, format!("Created {name}"));
            }
            Err(e) => self.set_status(Tone::Error, format!("Couldn't create {name}: {}.", e.reason())),
        }
    }

    fn rename_named(&mut self, old: &str, name: &str) {
        // New names must not be hidden by a stale filter.
        self.filter.clear();
        let name = name.trim();
        if path::validate_name(name).is_err() {
            return self.set_status(Tone::Error, "That isn't a valid name");
        }
        let new = path::join(&self.cwd, name);
        let result = crate::fs::with(|v| {
            if old != new && v.exists(&new) {
                return Err(VfsError::AlreadyExists);
            }
            v.rename(old, &new)
        });
        match result {
            Ok(()) => {
                crate::log::info!("files", "renamed {old} to {new}");
                self.mode = Mode::Browse;
                self.refresh();
                self.select(self.entries.iter().position(|entry| entry.name == name));
                self.set_status(Tone::Ok, format!("Renamed to {name}"));
            }
            Err(error) => self.set_status(Tone::Error, format!("Couldn't rename: {}.", error.reason())),
        }
    }

    fn begin_rename(&mut self) {
        let Some(index) = self.selected else {
            return self.set_status(Tone::Info, "Select a file or folder to rename");
        };
        let entry = &self.entries[index];
        let mut editor = LineEditor::new();
        editor.insert_str(&entry.name);
        self.mode = Mode::Naming {
            folder: entry.kind == NodeKind::Directory,
            editor,
            selected: true,
            rename_from: Some(path::join(&self.cwd, &entry.name)),
        };
        self.scroll = 0;
        self.set_status(Tone::Info, "Type a new name, then press Enter. Esc cancels.");
    }

    fn update_preview(&mut self) {
        let Some(index) = self.selected else {
            self.preview = Preview::None;
            return;
        };
        let entry = &self.entries[index];
        let full = path::join(&self.cwd, &entry.name);
        self.preview = match entry.kind {
            NodeKind::Directory => match crate::fs::with(|v| v.read_dir(&full)) {
                Ok(items) => Preview::Directory(items.len()),
                Err(e) => Preview::Error(e.to_string()),
            },
            NodeKind::File => match crate::fs::with(|v| {
                let mut head = alloc::vec![0u8; (entry.size as usize).min(PREVIEW_BYTES)];
                let count = v.read_at(&full, &mut head, 0)?;
                head.truncate(count);
                Ok::<_, VfsError>(head)
            }) {
                Ok(bytes) => {
                    let head = &bytes[..bytes.len().min(PREVIEW_BYTES)];
                    if head.contains(&0) {
                        Preview::Binary(
                            head.chunks(8)
                                .take(PREVIEW_LINES)
                                .map(|c| c.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "))
                                .collect(),
                        )
                    } else {
                        let text = String::from_utf8_lossy(head);
                        let lines: Vec<String> = text.lines().take(PREVIEW_LINES).map(|l| l.replace('\t', "    ")).collect();
                        Preview::Text(lines, entry.size > bytes.len() as u64 || text.lines().count() > PREVIEW_LINES)
                    }
                }
                Err(e) => Preview::Error(e.to_string()),
            },
        };
    }

    fn clamp_scroll(&mut self) {
        let rows = Layout::new(self.size).visible_rows() as i32;
        self.scroll = scroll::clamp_offset(self.scroll as i32, self.entries.len() as i32, rows) as usize;
    }

    fn ensure_selection_visible(&mut self) {
        let Some(i) = self.selected else { return };
        let rows = Layout::new(self.size).visible_rows().max(1);
        if i < self.scroll {
            self.scroll = i;
        } else if i >= self.scroll + rows {
            self.scroll = i + 1 - rows;
        }
    }

    fn select(&mut self, index: Option<usize>) {
        let changed = self.selected != index || self.selection.as_slice() != index.as_slice();
        self.selected = index;
        self.selection = index.into_iter().collect();
        if changed {
            self.update_preview();
            self.log_selection();
        }
        self.ensure_selection_visible();
    }

    /* -------------------------------------------------------------- input */

    fn target_at(&self, layout: &Layout, p: Point) -> Option<Target> {
        if let Some((_, target)) = layout.sort_rects().into_iter().find(|(rect, _)| rect.contains(p)) {
            return Some(target);
        }
        if matches!(self.mode, Mode::Browse)
            && layout.path.contains(p)
            && let Some(i) = self.crumb_rects(layout).iter().position(|(rect, ..)| rect.contains(p))
        {
            return Some(Target::Crumb(i));
        }
        let buttons = [
            (layout.back, Target::Back),
            (layout.up, Target::Up),
            (layout.home, Target::Home),
            (layout.refresh, Target::Refresh),
            (layout.new_folder, Target::NewFolder),
            (layout.new_file, Target::NewFile),
            (layout.delete, Target::Delete),
            (layout.path, Target::Location),
        ];
        if let Some((_, t)) = buttons.iter().find(|(r, _)| r.contains(p)) {
            return Some(*t);
        }
        if let Some(i) = (0..PLACES.len()).find(|&i| layout.place_rect(i).contains(p)) {
            return Some(Target::Place(i));
        }
        if let Some((start, len)) = self.thumb(layout) {
            let track = self.scroll_track(layout);
            if Rect::new(track.x - 4, track.y + start, track.w + 8, len).contains(p) {
                return Some(Target::Scrollbar);
            }
        }
        if layout.rows_area.contains(p) {
            let row = ((p.y - layout.rows_area.y) / ROW_H) as usize + self.scroll;
            let naming_offset = usize::from(matches!(self.mode, Mode::Naming { .. }));
            if row >= naming_offset && row - naming_offset < self.entries.len() {
                return Some(Target::Row(row - naming_offset));
            }
        }
        None
    }

    fn scroll_track(&self, layout: &Layout) -> Rect {
        Rect::new(layout.rows_area.right() - 10, layout.rows_area.y + 2, 6, layout.rows_area.h - 4)
    }

    fn thumb(&self, layout: &Layout) -> Option<(i32, i32)> {
        let track = self.scroll_track(layout);
        scroll::thumb(track.h, self.entries.len() as i32, layout.visible_rows() as i32, self.scroll as i32)
    }

    fn selection_rect(selection: &SelectionBox) -> Rect {
        Rect::from_ltrb(
            selection.start.x.min(selection.current.x),
            selection.start.y.min(selection.current.y),
            selection.start.x.max(selection.current.x),
            selection.start.y.max(selection.current.y),
        )
    }

    /// Selects every visible row touched by the rubber band.
    fn select_in_box(&mut self, layout: &Layout, selection: &SelectionBox) {
        let rect = Self::selection_rect(selection).intersection(&layout.rows_area);
        let offset = usize::from(matches!(self.mode, Mode::Naming { .. }));
        let first = self.scroll;
        let last = (first + layout.visible_rows()).min(self.entries.len());
        let mut selected = Vec::new();
        for index in first..last {
            let row =
                Rect::new(layout.rows_area.x, layout.rows_area.y + (index - first + offset) as i32 * ROW_H, layout.rows_area.w, ROW_H);
            if row.intersects(&rect) {
                selected.push(index);
            }
        }
        if selected == self.selection {
            return;
        }
        self.selection = selected;
        self.selected = self.selection.last().copied();
        self.update_preview();
        self.log_selection();
    }

    fn property_rects(&self) -> (Rect, Rect) {
        let dialog = Rect::new((self.size.w - 420) / 2, (self.size.h - 250) / 2, 420, 250);
        (dialog, Rect::new(dialog.right() - 106, dialog.bottom() - 48, 88, 32))
    }

    fn open_properties(&mut self) {
        let Some(index) = self.selected else {
            return self.set_status(Tone::Info, "Select an item to see its properties");
        };
        self.properties = Some(index);
        let (dialog, close) = self.property_rects();
        let name = self.entries.get(index).map_or("", |entry| entry.name.as_str());
        crate::log::info!(
            "files",
            "properties opened for {name} dialog={},{},{},{} close={},{},{},{}",
            dialog.x,
            dialog.y,
            dialog.w,
            dialog.h,
            close.x,
            close.y,
            close.w,
            close.h
        );
    }

    fn close_properties(&mut self, reason: &str) {
        if let Some(index) = self.properties.take() {
            let name = self.entries.get(index).map_or("", |entry| entry.name.as_str());
            crate::log::info!("files", "properties closed for {name} ({reason})");
        }
    }

    fn key(&mut self, ev: KeyEvent, ctx: &mut AppCtx) {
        self.ctrl_down = ev.modifiers.ctrl();
        self.shift_down = ev.modifiers.shift();
        if !ev.pressed {
            return;
        }
        if self.menu.is_open() {
            let outcome = self.menu.on_key(ev);
            if outcome == MenuEvent::Ignored {
                self.menu.close();
            } else {
                self.menu_event(outcome, ctx);
                return;
            }
        }
        if self.properties.is_some() && matches!(ev.key, Key::Escape | Key::Enter | Key::KeypadEnter) {
            self.close_properties("dismissed");
            ctx.invalidate();
            return;
        }
        if ev.key == Key::Escape {
            if let Some(drag) = self.drag.take() {
                self.drag_start = None;
                crate::log::info!("files", "drag cancelled with {} item(s)", drag.paths.len());
                self.set_status(Tone::Info, "Cancelled");
                return;
            }
            if self.confirm_delete {
                self.confirm_delete = false;
                self.set_status(Tone::Info, "Cancelled");
                return;
            }
        }
        if ev.modifiers.ctrl() && ev.key == Key::L {
            return self.edit_location();
        }
        if ev.modifiers.alt() {
            match ev.key {
                Key::Home => return self.navigate(HOME, true),
                Key::Left => return self.go_back(),
                Key::Right => return self.go_forward(),
                Key::Up => return self.go_up(),
                _ => {}
            }
        }
        if matches!(self.mode, Mode::Location { .. }) {
            let mut target = None;
            let mut cancel = false;
            if let Mode::Location { editor, selected } = &mut self.mode {
                if ev.modifiers.ctrl() {
                    match ev.key {
                        Key::A => *selected = true,
                        Key::C => {
                            if *selected {
                                crate::clipboard::set(&editor.text());
                            }
                        }
                        Key::V => {
                            if *selected {
                                editor.cancel();
                                *selected = false;
                            }
                            let paste = crate::clipboard::get();
                            if editor.chars().len() + paste.chars().count() <= 1024 {
                                editor.insert_str(&paste);
                            }
                        }
                        _ => {}
                    }
                } else {
                    match ev.key {
                        Key::Enter | Key::KeypadEnter => target = Some(editor.text()),
                        Key::Escape | Key::Tab => cancel = true,
                        Key::Backspace | Key::Delete if *selected => {
                            editor.cancel();
                            *selected = false;
                        }
                        Key::Backspace => editor.backspace(),
                        Key::Delete => editor.delete(),
                        Key::Left => {
                            editor.left();
                            *selected = false;
                        }
                        Key::Right => {
                            editor.right();
                            *selected = false;
                        }
                        Key::Home => {
                            editor.home();
                            *selected = false;
                        }
                        Key::End => {
                            editor.end();
                            *selected = false;
                        }
                        _ => {
                            if let Some(c) = ev.character.filter(|c| !c.is_control()) {
                                if *selected {
                                    editor.cancel();
                                    *selected = false;
                                }
                                if editor.chars().len() < 1024 {
                                    editor.insert(c);
                                }
                            }
                        }
                    }
                }
            }
            if cancel {
                self.mode = Mode::Browse;
            } else if let Some(target) = target {
                match path::normalize(&self.cwd, &target) {
                    Ok(full) => self.navigate(&full, true),
                    Err(error) => self.set_status(Tone::Error, format!("That isn't a valid path ({error})")),
                }
            }
            self.blink = true;
            return;
        }
        if let Mode::Naming { folder, editor, selected, rename_from } = &mut self.mode {
            let mut commit = false;
            let mut cancel = false;
            if ev.modifiers.ctrl() {
                match ev.key {
                    Key::A => *selected = true,
                    Key::C if *selected => crate::clipboard::set(&editor.text()),
                    Key::V => {
                        if *selected {
                            editor.cancel();
                            *selected = false;
                        }
                        let paste = crate::clipboard::get();
                        if editor.chars().len() + paste.chars().count() <= 255 {
                            editor.insert_str(paste.trim_matches(['\r', '\n']));
                        }
                    }
                    _ => {}
                }
            } else {
                match ev.key {
                    Key::Escape => cancel = true,
                    Key::Enter | Key::KeypadEnter => commit = true,
                    Key::Backspace | Key::Delete if *selected => {
                        editor.cancel();
                        *selected = false;
                    }
                    Key::Backspace => editor.backspace(),
                    Key::Delete => editor.delete(),
                    Key::Left => {
                        editor.left();
                        *selected = false;
                    }
                    Key::Right => {
                        editor.right();
                        *selected = false;
                    }
                    Key::Home => {
                        editor.home();
                        *selected = false;
                    }
                    Key::End => {
                        editor.end();
                        *selected = false;
                    }
                    _ => {
                        if let Some(c) = ev.character.filter(|c| !c.is_control()) {
                            if *selected {
                                editor.cancel();
                                *selected = false;
                            }
                            if editor.chars().len() < 255 {
                                editor.insert(c);
                            }
                        }
                    }
                }
            }
            let (folder, name, rename_from) = (*folder, editor.text(), rename_from.clone());
            self.blink = true;
            if cancel {
                self.mode = Mode::Browse;
                self.set_status(Tone::Info, "Cancelled");
            } else if commit {
                match rename_from {
                    Some(old) => self.rename_named(&old, &name),
                    None => self.create_named(folder, &name),
                }
            }
            return;
        }
        if ev.modifiers.ctrl() {
            match ev.key {
                Key::A => {
                    if !self.entries.is_empty() {
                        self.selection = (0..self.entries.len()).collect();
                        self.selected = self.entries.len().checked_sub(1);
                        self.update_preview();
                        self.set_status(Tone::Info, format!("Selected {} items", self.selection.len()));
                    }
                    return;
                }
                Key::C => return self.set_clipboard(false),
                Key::X => return self.set_clipboard(true),
                Key::V => return self.paste(),
                Key::D => return self.duplicate(),
                Key::N if ev.modifiers.shift() => return self.begin_naming(false),
                _ => {}
            }
        }
        // Typing narrows the listing; Backspace edits it and Escape clears it.
        if !ev.modifiers.ctrl() && !ev.modifiers.alt() {
            if ev.key == Key::Escape && !self.filter.is_empty() {
                return self.set_filter(String::new());
            }
            if ev.key == Key::Backspace && !self.filter.is_empty() {
                let mut text = self.filter.clone();
                text.pop();
                return self.set_filter(text);
            }
            if let Some(c) = ev.character.filter(|c| !c.is_control() && *c != '/') {
                let mut text = self.filter.clone();
                if text.chars().count() < 64 {
                    text.push(c);
                    return self.set_filter(text);
                }
            }
        }
        let rows = Layout::new(self.size).visible_rows().max(1);
        let last = self.entries.len().saturating_sub(1);
        let current = self.selected;
        match ev.key {
            Key::Down | Key::Up | Key::PageDown | Key::PageUp | Key::Home | Key::End if !self.entries.is_empty() => {
                let target = match ev.key {
                    Key::Down => current.map_or(0, |i| (i + 1).min(last)),
                    Key::Up => current.map_or(0, |i| i.saturating_sub(1)),
                    Key::PageDown => current.map_or(0, |i| (i + rows).min(last)),
                    Key::PageUp => current.map_or(0, |i| i.saturating_sub(rows)),
                    Key::Home => 0,
                    _ => last,
                };
                self.select(Some(target));
            }
            Key::Enter | Key::KeypadEnter => self.open_selected(ctx),
            Key::Backspace => self.go_up(),
            Key::F5 => self.refresh(),
            Key::Delete => {
                if self.confirm_delete {
                    self.delete_selected();
                } else {
                    self.request_delete();
                }
            }
            // The bindings the context menu advertises: F2 renames, Ctrl+N makes a
            // folder (Ctrl+Shift+N, handled above, makes a text file).
            Key::F2 => self.begin_rename(),
            Key::R if ev.modifiers.ctrl() => self.begin_rename(),
            Key::N if ev.modifiers.ctrl() => self.begin_naming(true),
            _ => {}
        }
    }

    fn begin_naming(&mut self, folder: bool) {
        // Offer a name that is free here, selected, so Enter accepts it and
        // typing replaces it.
        let mut editor = LineEditor::new();
        editor.insert_str(&unique_name(&self.cwd, if folder { "New folder" } else { "New file.txt" }));
        self.mode = Mode::Naming { folder, editor, selected: true, rename_from: None };
        self.scroll = 0;
        self.set_status(
            Tone::Info,
            if folder { "Name the new folder and press Enter. Esc cancels." } else { "Name the new file and press Enter. Esc cancels." },
        );
    }

    fn press(&mut self, target: Target) {
        match target {
            Target::Back => self.go_back(),
            Target::Up => self.go_up(),
            Target::Home => self.navigate(HOME, true),
            Target::Refresh => {
                self.refresh();
                self.set_status(Tone::Info, "Refreshed");
            }
            Target::NewFolder => self.begin_naming(true),
            Target::NewFile => self.begin_naming(false),
            Target::Delete => self.request_delete(),
            Target::Location => self.edit_location(),
            Target::Crumb(i) => {
                let layout = Layout::new(self.size);
                if let Some((_, _, destination)) = self.crumb_rects(&layout).get(i).cloned() {
                    crate::log::info!("files", "breadcrumb to {destination}");
                    self.navigate(&destination, true);
                }
            }
            Target::Place(i) => self.navigate(PLACES[i].1, true),
            Target::SortName | Target::SortSize | Target::SortType => {
                let sort = match target {
                    Target::SortName => SortBy::Name,
                    Target::SortSize => SortBy::Size,
                    _ => SortBy::Type,
                };
                if self.sort == sort {
                    self.sort_desc = !self.sort_desc;
                } else {
                    self.sort = sort;
                    self.sort_desc = false;
                }
                self.refresh();
                let direction = if self.sort_desc { "descending" } else { "ascending" };
                crate::log::info!("files", "sort {} {direction}", self.sort.label());
                self.set_status(Tone::Info, format!("Sorted by {} {direction}", self.sort.label()));
            }
            Target::Row(_) | Target::Scrollbar => {}
        }
    }

    /// Opens the file context menu; actions are enabled only when they apply.
    fn open_menu(&mut self, anchor: Point) {
        let has_selection = self.selected.is_some();
        let entries = |item: MenuItem| if has_selection { item } else { item.disabled() };
        let paste = MenuItem::new("Paste", "Ctrl+V");
        let paste = if crate::clipboard::get_files().is_some() { paste } else { paste.disabled() };
        let items = Vec::from([
            entries(MenuItem::new("Open", "Enter")),
            entries(MenuItem::new("Rename", "F2")),
            entries(MenuItem::new("Cut", "Ctrl+X")),
            entries(MenuItem::new("Copy", "Ctrl+C")),
            paste,
            entries(MenuItem::new("Duplicate", "Ctrl+D")),
            entries(MenuItem::new("Delete", "Del")),
            MenuItem::new("New folder", "Ctrl+N").separated(),
            MenuItem::new("New text file", "Ctrl+Shift+N"),
            MenuItem::new("Refresh", "F5"),
            entries(MenuItem::new("Properties", "")),
        ]);
        let bounds = Rect::new(0, 0, self.size.w, self.size.h);
        self.menu.open(items, anchor, bounds);
        self.menu_row = self.selected;
        let rect = self.menu.rect();
        crate::log::info!(
            "files",
            "context menu opened row={:?} at ({},{}) rect={},{},{},{}",
            self.menu_row,
            anchor.x,
            anchor.y,
            rect.x,
            rect.y,
            rect.w,
            rect.h
        );
    }

    fn menu_event(&mut self, event: MenuEvent, ctx: &mut AppCtx) {
        match event {
            MenuEvent::Ignored => {}
            MenuEvent::Changed => {
                crate::log::info!("files", "context menu highlight {:?}", self.menu.highlighted());
                ctx.invalidate();
            }
            MenuEvent::Dismissed => {
                self.menu_row = None;
                crate::log::info!("files", "context menu dismissed");
                ctx.invalidate();
            }
            MenuEvent::Chosen(index) => {
                self.menu_row = None;
                crate::log::info!("files", "context menu chose entry {index}");
                match index {
                    0 => self.open_selected(ctx),
                    1 => self.begin_rename(),
                    2 => self.set_clipboard(true),
                    3 => self.set_clipboard(false),
                    4 => self.paste(),
                    5 => self.duplicate(),
                    6 => self.request_delete(),
                    7 => self.begin_naming(true),
                    8 => self.begin_naming(false),
                    9 => {
                        self.refresh();
                        self.set_status(Tone::Info, "Refreshed");
                    }
                    10 => self.open_properties(),
                    _ => {}
                }
                ctx.invalidate();
            }
        }
    }

    fn drag_event(&mut self, phase: DragPhase, p: Point, _copy: bool, ctx: &mut AppCtx) {
        let layout = Layout::new(self.size);
        match phase {
            DragPhase::Enter | DragPhase::Over => {
                if ctx.drag_payload().is_some() {
                    self.external_target = match self.target_at(&layout, p) {
                        Some(Target::Row(i)) if self.entries.get(i).is_some_and(|entry| entry.kind == NodeKind::Directory) => Some(i),
                        _ => None,
                    };
                } else {
                    self.external_target = None;
                }
                if phase == DragPhase::Enter {
                    crate::log::info!("files", "external drag entered, payload={}", ctx.drag_payload().is_some());
                }
            }
            DragPhase::Leave => self.external_target = None,
            DragPhase::Cancel => {
                self.external_target = None;
                if let Some(drag) = self.drag.take() {
                    self.drag_start = None;
                    crate::log::info!("files", "drag cancelled with {} item(s)", drag.paths.len());
                }
                self.set_status(Tone::Info, "Cancelled");
            }
            DragPhase::End => {
                self.external_target = None;
                // The desktop sends this only after the destination finished the drop, so the
                // directory is already in its final state: no deferred refresh, no race.
                if self.drag.take().is_some() {
                    self.refresh();
                }
            }
            DragPhase::Drop => {
                self.external_target = None;
                let Some((copy, paths)) = ctx.drag_payload() else {
                    self.set_status(Tone::Error, "Those items are no longer available");
                    ctx.invalidate();
                    return;
                };
                let folder = match self.target_at(&layout, p) {
                    Some(Target::Row(i)) if self.entries.get(i).is_some_and(|entry| entry.kind == NodeKind::Directory) => {
                        let name = self.entries[i].name.clone();
                        Some((name, path::join(&self.cwd, &self.entries[i].name)))
                    }
                    _ => None,
                };
                let (label, destination) = folder.unwrap_or_else(|| (String::from("this folder"), self.cwd.clone()));
                self.finish_external_drop(&paths, copy, &destination, &label);
            }
        }
        ctx.invalidate();
    }

    fn finish_external_drop(&mut self, paths: &[String], copy: bool, destination: &str, label: &str) {
        let mut done = 0usize;
        let mut first_error = None;
        for src in paths {
            let Some((_, name)) = path::split_parent(src) else {
                first_error.get_or_insert_with(|| String::from("one of the items is no longer there"));
                continue;
            };
            if destination == src || destination.starts_with(&format!("{src}/")) {
                first_error.get_or_insert_with(|| format!("Can't put {name} inside itself"));
                continue;
            }
            let target = path::join(destination, name);
            if target == *src {
                continue;
            }
            if crate::fs::with(|v| v.exists(&target)) {
                first_error.get_or_insert_with(|| format!("{name} already exists here"));
                continue;
            }
            let result = if copy { copy_path(src, &target) } else { crate::fs::with(|v| v.rename(src, &target)) };
            match result {
                Ok(()) => {
                    done += 1;
                    crate::log::info!("files", "{} {src} to {target}", if copy { "copied" } else { "moved" });
                }
                Err(error) => {
                    first_error.get_or_insert_with(|| format!("{name}: {}", error.reason()));
                }
            }
        }
        self.refresh();
        crate::log::info!("files", "external drop {} {done}/{} item(s) into {label}", if copy { "copied" } else { "moved" }, paths.len());
        match first_error {
            Some(error) => self.set_status(Tone::Error, format!("Moved {done} of {}. {error}", human::count(paths.len(), "item"))),
            None => {
                self.set_status(Tone::Ok, format!("{} {} into {label}", if copy { "Copied" } else { "Moved" }, human::count(done, "item")))
            }
        }
    }

    fn pointer(&mut self, ev: PointerEvent, ctx: &mut AppCtx) {
        let layout = Layout::new(self.size);
        let p = Point::new(ev.x, ev.y);
        if self.menu.is_open() {
            let outcome = self.menu.on_pointer(ev);
            self.menu_event(outcome, ctx);
            return;
        }
        if self.properties.is_some() {
            if ev.kind == PointerKind::ButtonDown(Button::Left) {
                let (dialog, close) = self.property_rects();
                if close.contains(p) {
                    self.close_properties("closed");
                } else if !dialog.contains(p) {
                    self.close_properties("dismissed");
                }
                ctx.invalidate();
            }
            return;
        }
        match ev.kind {
            PointerKind::Move => {
                if let Some(selection) = &mut self.selection_box {
                    if !ev.buttons.left() {
                        self.selection_box = None;
                    } else {
                        selection.current = p;
                        let threshold = (p.x - selection.start.x).abs().max((p.y - selection.start.y).abs()) >= 4;
                        if threshold {
                            let first = !selection.reported;
                            selection.reported = true;
                            let selection = SelectionBox { start: selection.start, current: selection.current, reported: true };
                            self.select_in_box(&layout, &selection);
                            if first {
                                let rect = Self::selection_rect(&selection).intersection(&layout.rows_area);
                                crate::log::info!("files", "selection rectangle started {}x{}", rect.w, rect.h);
                            }
                        }
                    }
                } else if self.drag.is_some() {
                    let target = match self.target_at(&layout, p) {
                        Some(Target::Row(i)) if self.entries.get(i).is_some_and(|entry| entry.kind == NodeKind::Directory) => Some(i),
                        _ => None,
                    };
                    if let Some(drag) = &mut self.drag {
                        drag.pos = p;
                        drag.target = target;
                    }
                } else if let Some((start, _)) = self.drag_start
                    && ev.buttons.left()
                    && (p.x - start.x).abs().max((p.y - start.y).abs()) >= 5
                {
                    let paths = self.selected_paths();
                    if !paths.is_empty() {
                        // Resolve the target from this move, not only from a later
                        // one: a fast flick can cross the threshold and release
                        // over the folder without another mouse-move event. The
                        // same applies when the button is released below.
                        let target = match self.target_at(&layout, p) {
                            Some(Target::Row(i)) if self.entries.get(i).is_some_and(|entry| entry.kind == NodeKind::Directory) => Some(i),
                            _ => None,
                        };
                        let external = ctx.begin_file_drag(&paths, self.ctrl_down);
                        self.drag = Some(Drag { pos: p, paths, target, copy: self.ctrl_down, external });
                        self.last_click = None;
                        let drag = self.drag.as_ref().expect("drag was just created");
                        crate::log::info!(
                            "files",
                            "drag started {} item(s){}: {}",
                            drag.paths.len(),
                            if external { " (cross-window)" } else { "" },
                            drag.paths.join(", ")
                        );
                    }
                }
                if self.dragging_scrollbar.is_none() && self.drag.is_none() {
                    let hover = self.target_at(&layout, p);
                    if hover != self.hover {
                        self.hover = hover;
                        self.hover_since = hover.map(|target| (target, ctx.now_ms));
                        self.tooltip_painted = false;
                    }
                }
            }
            PointerKind::ButtonDown(Button::Left) => {
                self.pressed = self.target_at(&layout, p);
                self.pending_toggle = None;
                match self.pressed {
                    Some(Target::Row(i)) => {
                        if self.ctrl_down {
                            if self.is_selected(i) {
                                self.pending_toggle = Some(i);
                            } else {
                                self.toggle_selection(i);
                            }
                        } else if self.shift_down {
                            self.range_selection(i);
                        } else if !self.is_selected(i) {
                            self.select(Some(i));
                        } else {
                            self.selected = Some(i);
                            self.update_preview();
                        }
                        if self.selected.is_some() {
                            self.drag_start = Some((p, i));
                        }
                        let double = !self.ctrl_down
                            && !self.shift_down
                            && matches!(self.last_click, Some((at, last)) if last == i && ctx.now_ms.saturating_sub(at) <= DOUBLE_CLICK_MS);
                        if double {
                            self.last_click = None;
                            self.drag_start = None;
                            self.open_selected(ctx);
                        } else {
                            self.last_click = Some((ctx.now_ms, i));
                        }
                    }
                    Some(Target::Scrollbar) => {
                        if let Some((start, _)) = self.thumb(&layout) {
                            let track = self.scroll_track(&layout);
                            self.dragging_scrollbar = Some(p.y - track.y - start);
                        }
                    }
                    None if layout.rows_area.contains(p) && !self.ctrl_down && !self.shift_down => {
                        self.select(None);
                        self.selection_box = Some(SelectionBox { start: p, current: p, reported: false });
                    }
                    _ => {}
                }
            }
            PointerKind::ButtonDown(Button::Right) if layout.list.contains(p) => {
                if let Some(Target::Row(i)) = self.target_at(&layout, p)
                    && !self.is_selected(i)
                {
                    self.select(Some(i));
                }
                self.open_menu(p);
            }
            PointerKind::ButtonUp(Button::Left) => {
                self.drag_start = None;
                self.selection_box = None;
                if let Some(mut drag) = self.drag.take() {
                    self.pending_toggle = None;
                    // The release itself is authoritative: even if the guest's
                    // input stream contained no move event after the pointer
                    // reached the folder, the button-up coordinates decide the
                    // drop target.
                    drag.target = match self.target_at(&layout, p) {
                        Some(Target::Row(i)) if self.entries.get(i).is_some_and(|entry| entry.kind == NodeKind::Directory) => Some(i),
                        _ => None,
                    };
                    self.finish_drag(drag);
                    ctx.invalidate();
                    return;
                }
                let released = self.target_at(&layout, p);
                if let Some(index) = self.pending_toggle.take()
                    && matches!(released, Some(Target::Row(i)) if i == index)
                {
                    self.toggle_selection(index);
                }
                if let (Some(pressed), Some(released)) = (self.pressed, released)
                    && pressed == released
                    && !matches!(pressed, Target::Row(_) | Target::Scrollbar)
                {
                    self.press(pressed);
                }
                self.pressed = None;
                self.dragging_scrollbar = None;
            }
            PointerKind::Scroll(notches) => {
                let rows = layout.visible_rows() as i32;
                self.scroll = scroll::clamp_offset(self.scroll as i32 - notches * 2, self.entries.len() as i32, rows) as usize;
            }
            _ => {}
        }
        ctx.invalidate();
    }
}

/// Whether `dir` is `folder` itself or lies inside it. Copying or moving a
/// folder there would recurse into its own copy.
fn inside(dir: &str, folder: &str) -> bool {
    let is_dir = crate::fs::with(|v| v.is_dir(folder));
    is_dir && (dir == folder || dir.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/')))
}

/// A name in `dir` that is not taken, derived from `name`: "report.txt"
/// becomes "report copy.txt", then "report copy 2.txt", and so on. A free
/// `name` is returned unchanged.
fn unique_name(dir: &str, name: &str) -> String {
    let taken = |candidate: &str| crate::fs::with(|v| v.exists(&path::join(dir, candidate)));
    if !taken(name) {
        return String::from(name);
    }
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    // Duplicating "x copy" yields "x copy 2", not "x copy copy".
    let stem = stem.strip_suffix(" copy").unwrap_or(stem);
    let first = format!("{stem} copy{extension}");
    if !taken(&first) {
        return first;
    }
    for n in 2..1000 {
        let candidate = format!("{stem} copy {n}{extension}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    String::from(name)
}

fn copy_path(src: &str, dst: &str) -> Result<(), VfsError> {
    if crate::fs::with(|v| v.is_dir(src)) {
        crate::fs::with(|v| v.create_dir(dst))?;
        let entries = crate::fs::with(|v| v.read_dir(src))?;
        for entry in entries {
            copy_path(&path::join(src, &entry.name), &path::join(dst, &entry.name))?;
        }
        Ok(())
    } else {
        let data = crate::fs::with(|v| v.read_file(src))?;
        crate::fs::with(|v| v.write_file(dst, &data))
    }
}

fn tooltip(target: Target) -> Option<&'static str> {
    Some(match target {
        Target::Back => "Back",
        Target::Up => "Up one folder",
        Target::Home => "Go to the home folder",
        Target::Refresh => "Refresh",
        Target::NewFolder => "New folder",
        Target::NewFile => "New file",
        Target::Delete => "Delete the selected item",
        Target::Location => "Go to a folder (Ctrl+L); Alt+Left/Right moves through history",
        Target::Crumb(_) => "Go to this folder; click the empty part of the bar to type a path",
        Target::SortName => "Sort by name",
        Target::SortSize => "Sort by size",
        Target::SortType => "Sort by type",
        _ => return None,
    })
}

impl App for Files {
    fn kind(&self) -> AppKind {
        AppKind::Files
    }

    fn title(&self) -> String {
        let name = path::split_parent(&self.cwd).map_or("/", |(_, n)| n);
        format!("{name} — Files")
    }

    fn cursor_at(&self, p: Point) -> CursorKind {
        if self.menu.is_open() || self.properties.is_some() {
            return CursorKind::Arrow;
        }
        let layout = Layout::new(self.size);
        match self.target_at(&layout, p) {
            Some(Target::Location) => CursorKind::IBeam,
            Some(
                Target::Row(_)
                | Target::Back
                | Target::Up
                | Target::Home
                | Target::Refresh
                | Target::NewFolder
                | Target::NewFile
                | Target::Delete
                | Target::Place(_)
                | Target::Crumb(_)
                | Target::SortName
                | Target::SortSize
                | Target::SortType,
            ) => CursorKind::Hand,
            Some(Target::Scrollbar) | None => CursorKind::Arrow,
        }
    }

    fn tick_interval_ms(&self) -> Option<u64> {
        if !matches!(self.mode, Mode::Browse) {
            Some(530)
        } else if self.hover_since.is_some() && !self.tooltip_painted {
            Some(80)
        } else {
            None
        }
    }

    fn take_notice(&mut self) -> Option<(String, String)> {
        self.pending_notice.take().map(|summary| (String::from("Files"), summary))
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match *event {
            AppEvent::Key(ev) => self.key(ev, ctx),
            AppEvent::Pointer(ev) => return self.pointer(ev, ctx),
            AppEvent::PointerLeft => {
                self.hover = None;
                self.hover_since = None;
                self.tooltip_painted = false;
                self.external_target = None;
            }
            AppEvent::FocusChanged(_) => {}
            AppEvent::Resized(size) => {
                self.size = size;
                self.clamp_scroll();
            }
            AppEvent::Tick => {
                self.blink = !self.blink;
                let due = self.hover_since.is_some_and(|(_, since)| ctx.now_ms.saturating_sub(since) >= 600);
                if !matches!(self.mode, Mode::Browse) || due && !self.tooltip_painted {
                    ctx.invalidate();
                }
                return;
            }
            AppEvent::Drag { phase, x, y, copy } => return self.drag_event(phase, Point::new(x, y), copy, ctx),
        }
        ctx.invalidate();
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        self.size = canvas.size();
        self.clamp_scroll();
        let layout = Layout::new(self.size);
        let theme = ctx.theme;
        canvas.clear(palette::SURFACE);

        // Toolbar.
        canvas.fill_rect(Rect::new(0, 0, self.size.w, TOOLBAR_H), palette::SURFACE_RAISED);
        canvas.hline(0, TOOLBAR_H - 1, self.size.w, palette::BORDER);
        let state = |t: Target| Interaction::new(self.hover == Some(t), self.pressed == Some(t) && self.hover == Some(t));
        let tools = [
            (layout.back, Glyph::ChevronLeft, Target::Back),
            (layout.up, Glyph::ArrowUp, Target::Up),
            (layout.home, Glyph::Home, Target::Home),
            (layout.refresh, Glyph::Refresh, Target::Refresh),
            (layout.new_folder, Glyph::Folder, Target::NewFolder),
            (layout.new_file, Glyph::File, Target::NewFile),
            (layout.delete, Glyph::Trash, Target::Delete),
        ];
        for (rect, glyph, target) in tools {
            let disabled = (target == Target::Back && self.back_stack.is_empty()) || (target == Target::Delete && self.selected.is_none());
            if disabled {
                icons::draw_glyph(canvas, glyph, rect.centered(18, 18), palette::TEXT_FAINT, theme);
            } else {
                widgets::icon_button(canvas, rect, glyph, state(target), theme);
            }
        }
        // Path bar.
        if let Mode::Location { editor, selected } = &self.mode {
            let text = editor.text();
            let caret = text.char_indices().nth(editor.cursor()).map_or(text.len(), |(index, _)| index);
            widgets::text_input(canvas, layout.path, &text, "Folder path", Some(caret), ctx.focused && self.blink, theme);
            if *selected {
                let inner = layout.path.inset_xy(8, 5);
                canvas.fill_rounded_rect(inner, 3, theme.accent.with_alpha(65));
            }
        } else {
            widgets::sunken(canvas, layout.path, 6);
            let crumbs = self.crumb_rects(&layout);
            if self.crumb_logged != self.cwd {
                // Automated desktop tests click the breadcrumbs by these positions.
                let described: Vec<String> =
                    crumbs.iter().map(|(r, label, _)| format!("{label}@{},{},{},{}", r.x, r.y, r.w, r.h)).collect();
                crate::log::info!("files", "crumbs: {}", described.join(" "));
                self.crumb_logged = self.cwd.clone();
            }
            let last = crumbs.len().saturating_sub(1);
            for (i, (rect, label, _)) in crumbs.iter().enumerate() {
                let hovered = self.hover == Some(Target::Crumb(i));
                if hovered {
                    canvas.fill_rounded_rect(*rect, 5, palette::SURFACE_HOVER);
                }
                let color = if i == last { palette::TEXT } else { palette::TEXT_DIM };
                canvas.draw_text_in(Fonts::BODY, *rect, Align::Center, label, color);
                if i != last {
                    canvas.draw_text_in(Fonts::BODY, Rect::new(rect.right(), rect.y, 14, rect.h), Align::Center, ">", palette::TEXT_FAINT);
                }
            }
            if !self.filter.is_empty() {
                let note = format!("filter: {}", self.filter);
                let width = Fonts::SMALL.text_width(&note) + 16;
                let tag = Rect::new(layout.path.right() - width - 6, layout.path.y + 6, width, layout.path.h - 12);
                canvas.fill_rounded_rect(tag, 5, theme.accent.with_alpha(70));
                canvas.draw_text_in(Fonts::SMALL, tag, Align::Center, &note, palette::TEXT);
            }
        }

        // Sidebar.
        canvas.fill_rect(layout.sidebar, palette::SURFACE.darken(18));
        canvas.vline(layout.sidebar.right() - 1, layout.sidebar.y, layout.sidebar.h, palette::BORDER);
        canvas.draw_text(Fonts::CAPTION, Point::new(layout.sidebar.x + 14, layout.sidebar.y + 14), "Places", palette::TEXT_FAINT);
        for (i, (name, target)) in PLACES.iter().enumerate() {
            let rect = layout.place_rect(i);
            let here = if *target == "/" { self.cwd == "/" } else { self.cwd == *target };
            if here {
                canvas.fill_rounded_rect(rect, 6, palette::SURFACE_HOVER);
                canvas.fill_rounded_rect(Rect::new(rect.x, rect.y + 7, 3, rect.h - 14), 1, theme.accent);
            } else if self.hover == Some(Target::Place(i)) {
                canvas.fill_rounded_rect(rect, 6, palette::SURFACE_RAISED);
            }
            icons::draw_glyph(canvas, Glyph::Folder, Rect::new(rect.x + 10, rect.y + 6, 18, 18), palette::TEXT, theme);
            canvas.draw_text_in(
                Fonts::BODY,
                Rect::new(rect.x + 36, rect.y, rect.w - 40, rect.h),
                Align::Left,
                name,
                if here { palette::TEXT } else { palette::TEXT_DIM },
            );
        }

        self.paint_list(canvas, &layout, theme, ctx.focused);
        if let Some(details) = layout.details {
            self.paint_details(canvas, details, theme);
        }

        // Status bar.
        canvas.fill_rect(layout.status, palette::SURFACE_RAISED);
        canvas.hline(0, layout.status.y, layout.status.w, palette::BORDER);
        let (text, color) = match self.hover.and_then(tooltip) {
            Some(tip) => (String::from(tip), palette::TEXT_DIM),
            None if self.status.is_empty() => {
                let text = match self.selection.len() {
                    0 => human::count(self.entries.len(), "item"),
                    n => format!("{n} of {} selected", human::count(self.entries.len(), "item")),
                };
                (text, palette::TEXT_DIM)
            }
            None => (
                self.status.clone(),
                match self.tone {
                    Tone::Info => palette::TEXT_DIM,
                    Tone::Ok => palette::SUCCESS,
                    Tone::Error => palette::DANGER,
                },
            ),
        };
        let free_w = Fonts::SMALL.text_width(&self.storage_label);
        let right = Rect::new(self.size.w - free_w - 12, layout.status.y, free_w, STATUS_H);
        canvas.draw_text_in(Fonts::SMALL, right, Align::Right, &self.storage_label, palette::TEXT_FAINT);
        let left_w = (right.x - 24).max(0);
        canvas.draw_text_in(Fonts::SMALL, Rect::new(12, layout.status.y, left_w, STATUS_H), Align::Left, &text, color);
        self.paint_tooltip(canvas, &layout, ctx.now_ms, theme);
        self.paint_drag(canvas, theme);
        // Menus and the properties dialog are overlays above window content.
        self.menu.paint(canvas, theme);
        if let Some(index) = self.properties
            && let Some(entry) = self.entries.get(index)
        {
            self.paint_properties(canvas, entry, theme);
        }
    }
}

impl Files {
    /// Maps a hover target to the control it belongs to and a short label.
    fn hover_tooltip(&self, layout: &Layout) -> Option<(Rect, String)> {
        let target = self.hover?;
        let (anchor, text) = match target {
            Target::Back => (layout.back, String::from("Back")),
            Target::Up => (layout.up, String::from("Up one folder")),
            Target::Home => (layout.home, String::from("Go to the home folder")),
            Target::Refresh => (layout.refresh, String::from("Refresh")),
            Target::NewFolder => (layout.new_folder, String::from("New folder")),
            Target::NewFile => (layout.new_file, String::from("New file")),
            Target::Delete => (layout.delete, String::from("Delete the selected item")),
            Target::Location => (layout.path, String::from("Go to a folder (Ctrl+L)")),
            Target::Crumb(i) => {
                let (rect, _, destination) = self.crumb_rects(layout).get(i)?.clone();
                (rect, format!("Go to {destination}"))
            }
            Target::Place(i) => (layout.place_rect(i), String::from(PLACES.get(i)?.0)),
            Target::SortName => (layout.sort_rects()[0].0, String::from("Sort by name; click again to reverse")),
            Target::SortSize => (layout.sort_rects()[1].0, String::from("Sort by size; click again to reverse")),
            Target::SortType => (layout.sort_rects()[2].0, String::from("Sort by type; click again to reverse")),
            Target::Scrollbar => return None,
            Target::Row(i) => {
                let entry = self.entries.get(i)?;
                let row = Rect::new(
                    layout.rows_area.x,
                    layout.rows_area.y + i as i32 * ROW_H - self.scroll as i32 * ROW_H,
                    layout.rows_area.w,
                    ROW_H,
                );
                (row, format!("{}  ·  {}", entry.name, file_type(entry)))
            }
        };
        Some((anchor, text))
    }

    fn paint_tooltip(&mut self, canvas: &mut Canvas, layout: &Layout, now_ms: u64, theme: &Theme) {
        if self.menu.is_open() || self.properties.is_some() || self.drag.is_some() {
            return;
        }
        let Some((target, since)) = self.hover_since else { return };
        if self.hover != Some(target) || now_ms.saturating_sub(since) < 600 {
            return;
        }
        if let Some((anchor, text)) = self.hover_tooltip(layout) {
            widgets::tooltip(canvas, anchor, &text, Rect::new(0, 0, self.size.w, self.size.h), theme);
            self.tooltip_painted = true;
        }
    }

    fn paint_properties(&self, canvas: &mut Canvas, entry: &DirEntry, theme: &Theme) {
        canvas.fill_rect(canvas.bounds(), Color::BLACK.with_alpha(130));
        let (dialog, close) = self.property_rects();
        canvas.fill_rect(dialog.translate(0, 3), Color::BLACK.with_alpha(100));
        canvas.fill_rect(dialog, palette::SURFACE_RAISED);
        canvas.stroke_rect(dialog, 1, palette::BORDER_STRONG);
        canvas.fill_rect(Rect::new(dialog.x, dialog.y, dialog.w, 38), palette::SURFACE);
        canvas.draw_text_in(
            Fonts::BODY_MEDIUM,
            Rect::new(dialog.x + 16, dialog.y, dialog.w - 32, 38),
            Align::Left,
            "Properties",
            palette::TEXT,
        );
        let full = path::join(&self.cwd, &entry.name);
        let writable = !(self.cwd == "/sys" || self.cwd.starts_with("/sys/"));
        let mut y = dialog.y + 54;
        let mut row = |label: &str, value: &str, canvas: &mut Canvas| {
            canvas.draw_text_in(Fonts::CAPTION, Rect::new(dialog.x + 18, y, 74, 16), Align::Left, label, palette::TEXT_FAINT);
            canvas.draw_text_in(Fonts::SMALL, Rect::new(dialog.x + 98, y - 1, dialog.w - 116, 18), Align::Left, value, palette::TEXT);
            y += 26;
        };
        row("Name", &entry.name, canvas);
        row("Type", file_type(entry), canvas);
        row("Size", &if entry.kind == NodeKind::Directory { String::from("Folder") } else { human::bytes(entry.size) }, canvas);
        row("LOCATION", &self.cwd, canvas);
        row("ACCESS", if writable { "read / write" } else { "read-only" }, canvas);
        row("PATH", &full, canvas);
        widgets::button(canvas, close, "Close", ButtonKind::Primary, Interaction::new(false, false), theme);
    }

    fn paint_list(&self, canvas: &mut Canvas, layout: &Layout, theme: &Theme, focused: bool) {
        let list = layout.list;
        canvas.fill_rect(list, palette::SURFACE_SUNKEN);
        // Header.
        let header = Rect::new(list.x, list.y, list.w, HEADER_H);
        let size_x = list.right() - 150;
        let type_x = list.right() - 76;
        canvas.fill_rect(header, palette::SURFACE_RAISED.darken(10));
        canvas.hline(header.x, header.bottom() - 1, header.w, palette::BORDER);
        for (rect, target) in layout.sort_rects() {
            if self.hover == Some(target) {
                canvas.fill_rounded_rect(rect, 4, palette::SURFACE_HOVER);
            }
        }
        let name = match self.sort {
            SortBy::Name if self.sort_desc => "Name v",
            SortBy::Name => "Name ^",
            _ => "Name",
        };
        let size = match self.sort {
            SortBy::Size if self.sort_desc => "Size v",
            SortBy::Size => "Size ^",
            _ => "Size",
        };
        let kind = match self.sort {
            SortBy::Type if self.sort_desc => "Type v",
            SortBy::Type => "Type ^",
            _ => "Type",
        };
        let (name_rect, size_rect, type_rect) = (layout.sort_rects()[0].0, layout.sort_rects()[1].0, layout.sort_rects()[2].0);
        canvas.draw_text_in(
            Fonts::CAPTION,
            name_rect,
            Align::Left,
            name,
            if self.sort == SortBy::Name { theme.accent } else { palette::TEXT_FAINT },
        );
        canvas.draw_text_in(
            Fonts::CAPTION,
            size_rect,
            Align::Right,
            size,
            if self.sort == SortBy::Size { theme.accent } else { palette::TEXT_FAINT },
        );
        canvas.draw_text_in(
            Fonts::CAPTION,
            type_rect,
            Align::Left,
            kind,
            if self.sort == SortBy::Type { theme.accent } else { palette::TEXT_FAINT },
        );

        let mut view = canvas.clipped(layout.rows_area);
        let rows = layout.visible_rows() + 1;
        let mut y = layout.rows_area.y;
        let mut skipped_naming = false;
        if let Mode::Naming { folder, editor, selected, .. } = &self.mode {
            let text = editor.text();
            let caret = text.char_indices().nth(editor.cursor()).map_or(text.len(), |(index, _)| index);
            let row = Rect::new(list.x + 6, y + 2, list.w - 24, ROW_H - 4);
            icons::draw_glyph(
                &mut view,
                if *folder { Glyph::Folder } else { Glyph::File },
                Rect::new(row.x + 8, row.y + 4, 18, 18),
                palette::TEXT,
                theme,
            );
            let input = Rect::new(row.x + 36, row.y, row.w - 36, row.h);
            widgets::text_input(
                &mut view,
                input,
                &text,
                if *folder { "New folder name" } else { "New file name" },
                Some(caret),
                self.blink,
                theme,
            );
            if *selected {
                view.fill_rounded_rect(input.inset_xy(8, 5), 3, theme.accent.with_alpha(65));
            }
            y += ROW_H;
            skipped_naming = true;
        }
        let first = self.scroll;
        let visible = if skipped_naming { rows - 1 } else { rows };
        for (n, entry) in self.entries.iter().enumerate().skip(first).take(visible) {
            let row = Rect::new(list.x, y, list.w, ROW_H);
            let selected = self.is_selected(n);
            let hovered = self.hover == Some(Target::Row(n));
            if selected {
                view.fill_rounded_rect(row.inset_xy(5, 2), 5, Color::hex(0x6AA9DA).with_alpha(if focused { 65 } else { 35 }));
                view.fill_rounded_rect(Rect::new(row.x + 5, row.y + 7, 2, row.h - 14), 1, Color::hex(0x8CCBFA));
            } else if hovered {
                view.fill_rounded_rect(row.inset_xy(5, 2), 5, Color::WHITE.with_alpha(10));
            } else if n % 2 == 1 {
                view.fill_rect(row, Color::WHITE.with_alpha(4));
            }
            if self.drag.as_ref().and_then(|drag| drag.target) == Some(n) || self.external_target == Some(n) {
                view.stroke_rounded_rect(row.inset(1), 4, 2, theme.accent);
            }
            let glyph = if entry.kind == NodeKind::Directory { Glyph::Folder } else { Glyph::File };
            icons::draw_glyph(&mut view, glyph, Rect::new(row.x + 14, row.y + 6, 18, 18), palette::TEXT, theme);
            let name_w = (size_x - (row.x + 44) - 8).max(20);
            view.draw_text_in(Fonts::BODY, Rect::new(row.x + 44, row.y, name_w, row.h), Align::Left, &entry.name, palette::TEXT);
            if entry.kind == NodeKind::File {
                view.draw_text_in(
                    Fonts::SMALL,
                    Rect::new(size_x, row.y, 66, row.h),
                    Align::Right,
                    &human::bytes(entry.size),
                    palette::TEXT_DIM,
                );
            }
            let kind = file_type(entry);
            view.draw_text_in(Fonts::SMALL, Rect::new(type_x, row.y, 70, row.h), Align::Left, kind, palette::TEXT_FAINT);
            y += ROW_H;
        }
        if self.entries.is_empty() && !skipped_naming {
            view.draw_text_in(
                Fonts::BODY,
                Rect::new(list.x, layout.rows_area.y + 16, list.w, 24),
                Align::Center,
                "This folder is empty",
                palette::TEXT_FAINT,
            );
        }
        if let Some((start, len)) = self.thumb(layout) {
            let track = self.scroll_track(layout);
            let hover = matches!(self.hover, Some(Target::Scrollbar)) || self.dragging_scrollbar.is_some();
            widgets::scrollbar(&mut view, track, Rect::new(track.x, track.y + start, track.w, len), hover, theme);
        }
        if let Some(selection) = &self.selection_box
            && selection.reported
        {
            let rect = Self::selection_rect(selection).intersection(&layout.rows_area);
            view.fill_rect(rect, theme.accent.with_alpha(28));
            view.stroke_rect(rect, 1, theme.accent.with_alpha(180));
        }
    }

    fn paint_drag(&self, canvas: &mut Canvas, theme: &Theme) {
        let Some(drag) = &self.drag else { return };
        // The compositor paints the cross-window preview above every window;
        // an app-local copy would be clipped at this window's border and
        // flicker as the pointer crosses onto the destination.
        if drag.external {
            return;
        }
        let label = format!("{} item{}", drag.paths.len(), if drag.paths.len() == 1 { "" } else { "s" });
        let width = (Fonts::SMALL.text_width(&label) + 32).clamp(110, self.size.w - 20);
        let mut rect = Rect::new(drag.pos.x + 14, drag.pos.y + 14, width, 28);
        if rect.right() > self.size.w - 6 {
            rect.x = self.size.w - 6 - rect.w;
        }
        if rect.bottom() > self.size.h - 6 {
            rect.y = self.size.h - 6 - rect.h;
        }
        canvas.fill_rounded_rect(rect.translate(0, 2), 8, Color::BLACK.with_alpha(100));
        canvas.fill_rounded_rect(rect, 8, palette::SURFACE_RAISED);
        canvas.stroke_rounded_rect(rect, 8, 1, if drag.target.is_some() { theme.accent } else { palette::DANGER });
        canvas.draw_text_in(Fonts::SMALL, rect.inset_xy(10, 0), Align::Left, &label, palette::TEXT);
        let hint = if drag.copy { "copy" } else { "move" };
        canvas.draw_text_in(Fonts::SMALL, rect.inset_xy(10, 0), Align::Right, hint, palette::TEXT_DIM);
    }

    fn paint_details(&self, canvas: &mut Canvas, rect: Rect, theme: &Theme) {
        canvas.fill_rect(rect, palette::SURFACE);
        canvas.vline(rect.x, rect.y, rect.h, palette::BORDER);
        let mut view = canvas.clipped(rect);
        let Some(index) = self.selected else {
            view.draw_text_in(Fonts::BODY, rect, Align::Center, "Select an item to inspect it", palette::TEXT_FAINT);
            return;
        };
        let entry = &self.entries[index];
        let x = rect.x + 18;
        let glyph = if entry.kind == NodeKind::Directory { Glyph::Folder } else { Glyph::File };
        icons::draw_glyph(&mut view, glyph, Rect::new(x, rect.y + 16, 40, 40), palette::TEXT, theme);
        view.draw_text_in(Fonts::BODY_MEDIUM, Rect::new(x + 52, rect.y + 14, rect.w - 70, 22), Align::Left, &entry.name, palette::TEXT);
        view.draw_text_in(Fonts::SMALL, Rect::new(x + 52, rect.y + 36, rect.w - 70, 18), Align::Left, file_type(entry), palette::TEXT_DIM);

        let mut y = rect.y + 70;
        let mut row = |label: &str, value: &str, view: &mut Canvas| {
            view.draw_text_in(Fonts::CAPTION, Rect::new(x, y, 52, 16), Align::Left, label, palette::TEXT_FAINT);
            view.draw_text_in(Fonts::SMALL, Rect::new(x + 56, y - 1, rect.w - 56 - 22, 18), Align::Left, value, palette::TEXT);
            y += 20;
        };
        row("PATH", &path::join(&self.cwd, &entry.name), &mut view);
        if entry.kind == NodeKind::File {
            row("Size", &format!("{} bytes", entry.size), &mut view);
        }
        let writable = !(self.cwd == "/sys" || self.cwd.starts_with("/sys/"));
        row("ACCESS", if writable { "read / write" } else { "read-only" }, &mut view);

        y += 8;
        view.hline(x, y, rect.w - 36, palette::BORDER);
        y += 10;
        match &self.preview {
            Preview::None => {}
            Preview::Directory(count) => {
                view.draw_text_in(
                    Fonts::SMALL,
                    Rect::new(x, y, rect.w - 36, 18),
                    Align::Left,
                    &format!("{count} item{}", if *count == 1 { "" } else { "s" }),
                    palette::TEXT_DIM,
                );
            }
            Preview::Error(e) => {
                view.draw_text_in(Fonts::SMALL, Rect::new(x, y, rect.w - 36, 18), Align::Left, e, palette::DANGER);
            }
            Preview::Text(lines, truncated) => {
                view.draw_text_in(Fonts::CAPTION, Rect::new(x, y, 120, 14), Align::Left, "PREVIEW", palette::TEXT_FAINT);
                y += 20;
                let face = Fonts::MONO_SMALL;
                let cols = ((rect.w - 36) / face.cell_width()) as usize;
                for line in lines {
                    let shown: String = line.chars().take(cols).collect();
                    view.draw_text_grid(face, x, y + face.ascent, &shown, palette::TEXT_DIM);
                    y += face.line_height + 1;
                    if y + face.line_height > rect.bottom() - 6 {
                        break;
                    }
                }
                if *truncated {
                    view.draw_text_grid(face, x, y + face.ascent, "…", palette::TEXT_FAINT);
                }
            }
            Preview::Binary(rows) => {
                view.draw_text_in(Fonts::CAPTION, Rect::new(x, y, 160, 14), Align::Left, "BINARY DATA (HEX)", palette::TEXT_FAINT);
                y += 20;
                let face = Fonts::MONO_SMALL;
                for line in rows {
                    view.draw_text_grid(face, x, y + face.ascent, line, palette::TEXT_DIM);
                    y += face.line_height + 1;
                    if y + face.line_height > rect.bottom() - 6 {
                        break;
                    }
                }
            }
        }
    }
}

fn file_type(entry: &DirEntry) -> &'static str {
    if entry.kind == NodeKind::Directory {
        return "Folder";
    }
    match path::extension(&entry.name) {
        Some("txt" | "md" | "log") => "Text",
        Some("conf" | "cfg" | "toml" | "ini") => "Config",
        Some("rs" | "c" | "h" | "asm" | "sh") => "Source",
        Some("tar") => "Archive",
        Some(_) => "File",
        None => "File",
    }
}
