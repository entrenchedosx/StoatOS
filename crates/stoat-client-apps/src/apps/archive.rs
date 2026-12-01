//! Stoat Archive: list a ZIP archive and extract it into a chosen folder.
//!
//! The window is opened by Files for an associated `.zip` file. It uses the
//! same bounded parser as Files' archive creation (`stoat_vfs::zip`), so what
//! the window lists is exactly what extraction will write. Every control here
//! performs a real operation; an unreadable archive shows an error instead of
//! pretending to have contents.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_input::{Button, Key, KeyEvent, PointerEvent, PointerKind};
use stoat_util::human;
use stoat_util::lineedit::LineEditor;
use stoat_vfs::path;
use stoat_vfs::zip::{self, ExtractLimits, Zip};
use stoat_vfs::{DirEntry, FileSystem, Metadata, SpaceInfo, VfsError};

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::fs::UserFs;
use crate::ui::cursor::CursorKind;
use crate::ui::icons::{self, Glyph};
use crate::ui::menu::{ContextMenu, MenuEvent, MenuItem};
use crate::ui::theme::{Fonts, palette};
use crate::ui::widgets::{self, ButtonKind, Interaction};

/// The archive extractor writes through the same VFS facade as Files. The impl
/// lives in this module so the ZIP path only enters the archive application,
/// not every program that shares `fs`.
impl FileSystem for UserFs {
    fn name(&self) -> &str {
        "stoat-user"
    }
    fn metadata(&self, path: &str) -> Result<Metadata, VfsError> {
        UserFs::metadata(self, path)
    }
    fn read_dir(&self, path: &str) -> Result<Vec<DirEntry>, VfsError> {
        UserFs::read_dir(self, path)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>, VfsError> {
        UserFs::read_file(self, path)
    }
    fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), VfsError> {
        UserFs::write_file(self, path, data)
    }
    fn create_dir(&mut self, path: &str) -> Result<(), VfsError> {
        UserFs::create_dir(self, path)
    }
    fn remove(&mut self, path: &str) -> Result<(), VfsError> {
        UserFs::remove(self, path)
    }
    fn rename(&mut self, old: &str, new: &str) -> Result<(), VfsError> {
        UserFs::rename(self, old, new)
    }
    fn sync(&mut self) -> Result<(), VfsError> {
        UserFs::sync(self)
    }
    fn space(&self) -> Result<SpaceInfo, VfsError> {
        UserFs::space(self, "/home")
    }
}

const PAD: i32 = 16;
const HEADER_H: i32 = 58;
const ROW_H: i32 = 27;
const FOOTER_H: i32 = 116;
const DEST_H: i32 = 32;
const BUTTON_W: i32 = 104;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    List,
    Destination,
    Extract,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Destination,
    Extract,
    Row(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Info,
    Ok,
    Error,
}

pub struct Archive {
    name: String,
    zip: Option<Zip>,
    error: Option<String>,
    destination: LineEditor,
    destination_selected: bool,
    focus: Focus,
    status: String,
    tone: Tone,
    hover: Option<Target>,
    pressed: Option<Target>,
    selected: Option<usize>,
    scroll: usize,
    size: Size,
    blink: bool,
    menu: ContextMenu,
    entry_bytes: u64,
}

impl Archive {
    /// `argument` is `archive:<absolute path>`; Files supplies it when a `.zip`
    /// row is opened. A missing or unreadable path becomes a visible error
    /// window rather than an empty archive.
    pub fn new(argument: Option<&str>) -> Self {
        let raw = argument.and_then(|arg| arg.strip_prefix("archive:")).unwrap_or("");
        let path = path::normalize("/", raw).unwrap_or_else(|_| String::from(raw));
        let name = path::split_parent(&path).map_or_else(|| String::from(&path), |(_, name)| String::from(name));
        let mut archive = Self {
            name,
            zip: None,
            error: None,
            destination: LineEditor::new(),
            destination_selected: false,
            focus: Focus::List,
            status: String::new(),
            tone: Tone::Info,
            hover: None,
            pressed: None,
            selected: None,
            scroll: 0,
            size: AppKind::Files.default_size(),
            blink: true,
            menu: ContextMenu::default(),
            entry_bytes: 0,
        };
        if raw.is_empty() {
            archive.fail("No archive was chosen");
            return archive;
        }
        let destination = default_destination(&path);
        archive.destination.insert_str(&destination);
        match crate::fs::with(|fs| fs.read_file(&path)) {
            Ok(bytes) => match Zip::open(bytes) {
                Ok(zip) => {
                    archive.entry_bytes = zip.entries().iter().map(|entry| entry.size).sum();
                    archive.status = format!(
                        "{} · {}",
                        human::count(zip.entries().len(), "entry"),
                        human::bytes(archive.entry_bytes)
                    );
                    crate::log::info!(
                        "archive",
                        "opened {path} ({} entries, {} bytes, {} unsafe)",
                        zip.entries().len(),
                        archive.entry_bytes,
                        zip.unsafe_entries()
                    );
                    if zip.unsafe_entries() > 0 {
                        archive.tone = Tone::Error;
                        archive.status = format!(
                            "{} entry(s) would be refused: unsafe paths or size limits",
                            zip.unsafe_entries()
                        );
                    }
                    archive.zip = Some(zip);
                }
                Err(error) => archive.fail(&format!("This isn't a usable ZIP archive: {}", error.detail())),
            },
            Err(error) => archive.fail(&format!("Couldn't read {}: {}", path, error.reason())),
        }
        archive
    }

    fn fail(&mut self, message: &str) {
        crate::log::info!("archive", "error: {message}");
        self.error = Some(String::from(message));
        self.status = String::from(message);
        self.tone = Tone::Error;
    }

    fn list_rect(&self) -> Rect {
        Rect::new(PAD, HEADER_H, self.size.w - 2 * PAD, (self.size.h - HEADER_H - FOOTER_H).max(40))
    }

    fn destination_rect(&self) -> Rect {
        Rect::new(PAD, self.size.h - FOOTER_H + 32, self.size.w - 2 * PAD - BUTTON_W - 10, DEST_H)
    }

    fn button_rect(&self) -> Rect {
        Rect::new(self.size.w - PAD - BUTTON_W, self.size.h - FOOTER_H + 32, BUTTON_W, DEST_H)
    }

    fn row_rect(&self, index: usize) -> Rect {
        let list = self.list_rect();
        Rect::new(list.x + 4, list.y + 4 + index as i32 * ROW_H - self.scroll as i32 * ROW_H, list.w - 8, ROW_H)
    }

    fn target_at(&self, point: Point) -> Option<Target> {
        if self.destination_rect().contains(point) {
            return Some(Target::Destination);
        }
        if self.button_rect().contains(point) && self.zip.is_some() {
            return Some(Target::Extract);
        }
        if self.list_rect().contains(point)
            && let Some(index) = self.row_at(point)
        {
            return Some(Target::Row(index));
        }
        None
    }

    fn row_at(&self, point: Point) -> Option<usize> {
        let list = self.list_rect();
        if !list.contains(point) {
            return None;
        }
        let y = point.y - list.y - 4 + self.scroll as i32 * ROW_H;
        if y < 0 {
            return None;
        }
        let index = (y / ROW_H) as usize;
        self.zip.as_ref().and_then(|zip| (index < zip.entries().len()).then_some(index))
    }

    fn clamp_scroll(&mut self) {
        let visible = ((self.list_rect().h - 8) / ROW_H).max(1) as usize;
        let count = self.zip.as_ref().map_or(0, |zip| zip.entries().len());
        let max = count.saturating_sub(visible);
        self.scroll = self.scroll.min(max);
    }

    fn ensure_selected_visible(&mut self) {
        let visible = ((self.list_rect().h - 8) / ROW_H).max(1) as usize;
        if let Some(index) = self.selected {
            if index < self.scroll {
                self.scroll = index;
            } else if index >= self.scroll + visible {
                self.scroll = index + 1 - visible;
            }
        }
        self.clamp_scroll();
    }

    fn focus_destination(&mut self) {
        self.focus = Focus::Destination;
        self.destination_selected = true;
        self.menu.close();
        self.set_status(Tone::Info, "Type the extraction folder, then press Enter");
        crate::log::info!("archive", "focus destination");
    }

    fn set_status(&mut self, tone: Tone, message: &str) {
        self.tone = tone;
        self.status = String::from(message);
    }

    fn extract(&mut self, ctx: &mut AppCtx) {
        let Some(zip) = &self.zip else {
            self.fail("There is no readable archive to extract");
            ctx.invalidate();
            return;
        };
        let destination = self.destination.text().trim().to_string();
        if destination.is_empty() {
            self.set_status(Tone::Error, "Choose an extraction folder first");
            crate::log::info!("archive", "refused extraction: no destination");
            ctx.invalidate();
            return;
        }
        let normalized = match path::normalize("/", &destination) {
            Ok(path) => path,
            Err(_) => {
                self.set_status(Tone::Error, "That isn't a valid folder path");
                return;
            }
        };
        if normalized == "/home/stoat/.Trash" || normalized.starts_with("/home/stoat/.Trash/") {
            self.set_status(Tone::Error, "Extracting into Trash isn't allowed");
            crate::log::info!("archive", "refused extraction into Trash: {normalized}");
            ctx.invalidate();
            return;
        }
        if !path::user_may_modify(&normalized) {
            self.set_status(Tone::Error, "Choose a folder in Home or Temporary files");
            crate::log::info!("archive", "refused extraction outside writable home: {normalized}");
            ctx.invalidate();
            return;
        }
        crate::log::info!("archive", "extracting to {normalized}");
        let result = crate::fs::with(|fs| zip::extract_to(zip, fs, &normalized, ExtractLimits::default()));
        match result {
            Ok(stats) => {
                self.set_status(
                    Tone::Ok,
                    &format!(
                        "Extracted {} and {} ({})",
                        human::count(stats.files, "file"),
                        human::count(stats.directories, "folder"),
                        human::bytes(stats.bytes as u64)
                    ),
                );
                crate::log::info!(
                    "archive",
                    "extracted {} files, {} folders, {} bytes to {normalized}",
                    stats.files,
                    stats.directories,
                    stats.bytes
                );
            }
            Err(error) => {
                let message = match error {
                    zip::ZipError::WouldOverwrite => {
                        String::from("Nothing was extracted: at least one file already exists in that folder")
                    }
                    zip::ZipError::UnsafeEntry => {
                        String::from("Nothing was extracted: the archive contains an unsafe path or an entry over the size limit")
                    }
                    other => format!("Nothing was extracted: {}", other.detail()),
                };
                self.set_status(Tone::Error, &message);
                crate::log::info!("archive", "extraction refused: {}", error.detail());
            }
        }
        self.focus = Focus::List;
        ctx.invalidate();
    }

    fn open_menu(&mut self, point: Point) {
        let valid = self.zip.is_some();
        let extract = if valid {
            MenuItem::new("Extract all", "Enter")
        } else {
            MenuItem::new("Extract all", "Enter").disabled()
        };
        let items = Vec::from([extract, MenuItem::new("Close", "")]);
        self.menu.open(items, point, Rect::new(0, 0, self.size.w, self.size.h));
        crate::log::info!("archive", "context menu opened at ({},{})", point.x, point.y);
    }

    fn menu_event(&mut self, event: MenuEvent, ctx: &mut AppCtx) {
        match event {
            MenuEvent::Chosen(0) => self.extract(ctx),
            MenuEvent::Chosen(1) => {
                crate::log::info!("archive", "closed from the context menu");
                ctx.request(super::Request::CloseWindow);
            }
            MenuEvent::Changed | MenuEvent::Dismissed => {
                if matches!(event, MenuEvent::Dismissed) {
                    crate::log::info!("archive", "context menu dismissed");
                }
                ctx.invalidate();
            }
            MenuEvent::Ignored => {}
            MenuEvent::Chosen(_) => {}
        }
    }

    fn key_event(&mut self, event: KeyEvent, ctx: &mut AppCtx) {
        if !event.pressed {
            return;
        }
        if self.menu.is_open() {
            let menu_event = self.menu.on_key(event);
            self.menu_event(menu_event, ctx);
            return;
        }
        if event.modifiers.ctrl() && event.key == Key::L {
            self.focus_destination();
            ctx.invalidate();
            return;
        }
        if self.focus == Focus::Destination {
            match event.key {
                Key::Enter | Key::KeypadEnter => {
                    self.focus = Focus::List;
                    self.extract(ctx);
                }
                Key::Escape | Key::Tab => {
                    self.focus = Focus::List;
                    self.destination_selected = false;
                    ctx.invalidate();
                }
                Key::Backspace | Key::Delete if self.destination_selected => {
                    self.destination.cancel();
                    self.destination_selected = false;
                }
                Key::Backspace => self.destination.backspace(),
                Key::Delete => self.destination.delete(),
                Key::Left => {
                    self.destination.left();
                    self.destination_selected = false;
                }
                Key::Right => {
                    self.destination.right();
                    self.destination_selected = false;
                }
                Key::Home => {
                    self.destination.home();
                    self.destination_selected = false;
                }
                Key::End => {
                    self.destination.end();
                    self.destination_selected = false;
                }
                Key::A if event.modifiers.ctrl() => self.destination_selected = true,
                _ => {
                    if let Some(c) = event.character.filter(|c| !c.is_control()) {
                        if self.destination_selected {
                            self.destination.cancel();
                            self.destination_selected = false;
                        }
                        self.destination.insert(c);
                    }
                }
            }
            self.blink = true;
            ctx.invalidate();
            return;
        }
        if event.modifiers.ctrl() && event.key == Key::E {
            self.extract(ctx);
            return;
        }
        match event.key {
            Key::Tab => {
                self.focus = Focus::Destination;
                self.destination_selected = false;
            }
            Key::Enter | Key::KeypadEnter => self.extract(ctx),
            Key::Up => {
                let count = self.zip.as_ref().map_or(0, |zip| zip.entries().len());
                self.selected = Some(self.selected.map_or(count.saturating_sub(1), |index| index.saturating_sub(1)));
                self.ensure_selected_visible();
            }
            Key::Down => {
                let count = self.zip.as_ref().map_or(0, |zip| zip.entries().len());
                if count > 0 {
                    self.selected = Some(self.selected.map_or(0, |index| (index + 1).min(count - 1)));
                    self.ensure_selected_visible();
                }
            }
            Key::PageUp => {
                self.scroll = self.scroll.saturating_sub(8);
            }
            Key::PageDown => {
                self.scroll = self.scroll.saturating_add(8);
                self.clamp_scroll();
            }
            _ => {}
        }
        ctx.invalidate();
    }

    fn pointer_event(&mut self, event: PointerEvent, ctx: &mut AppCtx) {
        let point = Point::new(event.x, event.y);
        if self.menu.is_open() {
            let menu_event = self.menu.on_pointer(event);
            self.menu_event(menu_event, ctx);
            return;
        }
        match event.kind {
            PointerKind::Move => {
                self.hover = self.target_at(point);
            }
            PointerKind::ButtonDown(Button::Right) => self.open_menu(point),
            PointerKind::ButtonDown(Button::Left) => {
                self.pressed = self.target_at(point);
                if let Some(Target::Row(index)) = self.pressed {
                    self.selected = Some(index);
                }
            }
            PointerKind::ButtonUp(Button::Left) => {
                let released = self.target_at(point);
                if let (Some(pressed), Some(released)) = (self.pressed.take(), released)
                    && pressed == released
                {
                    match pressed {
                        Target::Destination => self.focus_destination(),
                        Target::Extract => {
                            self.focus = Focus::Extract;
                            self.extract(ctx);
                        }
                        Target::Row(_) => {}
                    }
                }
            }
            PointerKind::Scroll(notches) => {
                let delta = notches as i32 * 2;
                self.scroll = if delta >= 0 { self.scroll.saturating_sub(delta as usize) } else { self.scroll.saturating_add((-delta) as usize) };
                self.clamp_scroll();
            }
            _ => {}
        }
        ctx.invalidate();
    }
}

/// The archive's own folder and file stem, without the `.zip` extension. It is
/// only a starting suggestion: the field above the Extract button is editable.
fn default_destination(path: &str) -> String {
    let Some((parent, name)) = path::split_parent(path) else {
        return String::from("/home/stoat");
    };
    let stem = name
        .strip_suffix(".zip")
        .or_else(|| name.strip_suffix(".ZIP"))
        .unwrap_or(name);
    path::join(parent, stem)
}

impl App for Archive {
    fn kind(&self) -> AppKind {
        AppKind::Files
    }

    fn title(&self) -> String {
        format!("Archive — {}", self.name)
    }

    fn cursor_at(&self, point: Point) -> CursorKind {
        if matches!(self.target_at(point), Some(Target::Destination)) {
            CursorKind::IBeam
        } else {
            CursorKind::Arrow
        }
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match event {
            AppEvent::Key(key) => self.key_event(*key, ctx),
            AppEvent::Pointer(pointer) => self.pointer_event(*pointer, ctx),
            AppEvent::PointerLeft => self.hover = None,
            AppEvent::Resized(size) => {
                self.size = *size;
                self.clamp_scroll();
            }
            AppEvent::FocusChanged(focused) => {
                if !focused {
                    self.pressed = None;
                }
            }
            AppEvent::Tick => self.blink = !self.blink,
            AppEvent::Drag { .. } => {}
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        self.size = canvas.size();
        self.clamp_scroll();
        let theme = ctx.theme;
        canvas.clear(palette::surface());

        // Header.
        canvas.fill_rect(Rect::new(0, 0, self.size.w, HEADER_H - 8), palette::surface_raised());
        canvas.hline(0, HEADER_H - 9, self.size.w, palette::border());
        canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(PAD, 12), &self.name, palette::text());
        let subtitle = if let Some(error) = &self.error {
            error.clone()
        } else if let Some(zip) = &self.zip {
            let unsafe_count = zip.unsafe_entries();
            if unsafe_count > 0 {
                format!(
                    "{} · {} · {unsafe_count} unsafe entry(s) — extraction will refuse",
                    human::count(zip.entries().len(), "entry"),
                    human::bytes(self.entry_bytes)
                )
            } else {
                format!("{} · {} · ZIP", human::count(zip.entries().len(), "entry"), human::bytes(self.entry_bytes))
            }
        } else {
            String::from("No archive")
        };
        canvas.draw_text_in(
            Fonts::SMALL,
            Rect::new(PAD, 34, self.size.w - 2 * PAD, 18),
            Align::Left,
            &subtitle,
            if self.error.is_some() { palette::danger() } else { palette::text_dim() },
        );

        let list = self.list_rect();
        canvas.fill_rect(list, palette::surface_sunken());
        canvas.stroke_rect(list, 1, palette::border());
        if self.zip.is_none() {
            canvas.draw_text_in(
                Fonts::BODY,
                Rect::new(list.x + 20, list.y + 24, list.w - 40, 22),
                Align::Left,
                if self.error.is_some() { "This archive can't be opened." } else { "No archive is open." },
                palette::text_dim(),
            );
        } else if let Some(zip) = &self.zip {
            let mut view = canvas.clipped(list.inset_xy(1, 1));
            for (index, entry) in zip.entries().iter().enumerate() {
                let row = self.row_rect(index);
                if row.bottom() < list.y || row.y > list.bottom() {
                    continue;
                }
                if self.selected == Some(index) {
                    view.fill_rounded_rect(row, 5, palette::surface_hover());
                } else if self.hover == Some(Target::Row(index)) {
                    view.fill_rounded_rect(row, 5, palette::surface_raised());
                }
                let icon = if entry.kind == stoat_vfs::NodeKind::Directory { Glyph::Folder } else { Glyph::File };
                icons::draw_glyph(
                    &mut view,
                    icon,
                    Rect::new(row.x + 8, row.y + 4, 18, 18),
                    if entry.safe { palette::text() } else { palette::danger() },
                    theme,
                );
                let name_color = if entry.safe { palette::text() } else { palette::danger() };
                let name = if let Some(problem) = entry.problem {
                    format!("{}  ({problem})", entry.name)
                } else {
                    entry.name.clone()
                };
                view.draw_text_in(
                    Fonts::BODY,
                    Rect::new(row.x + 36, row.y, row.w - 36 - 230, row.h),
                    Align::Left,
                    &name,
                    name_color,
                );
                let method = entry.method_name();
                view.draw_text_in(
                    Fonts::SMALL,
                    Rect::new(row.right() - 220, row.y, 96, row.h),
                    Align::Right,
                    &human::bytes(entry.size),
                    palette::text_dim(),
                );
                view.draw_text_in(
                    Fonts::SMALL,
                    Rect::new(row.right() - 112, row.y, 96, row.h),
                    Align::Right,
                    method,
                    palette::text_faint(),
                );
            }
        }

        // Destination and action.
        canvas.fill_rect(Rect::new(0, self.size.h - FOOTER_H, self.size.w, FOOTER_H), palette::surface_raised());
        canvas.hline(0, self.size.h - FOOTER_H, self.size.w, palette::border());
        canvas.draw_text(Fonts::CAPTION, Point::new(PAD, self.size.h - FOOTER_H + 12), "EXTRACT TO", palette::text_faint());
        if self.zip.is_some() {
            let destination = self.destination.text();
            let caret = destination.char_indices().nth(self.destination.cursor()).map_or(destination.len(), |(index, _)| index);
            widgets::text_input(
                canvas,
                self.destination_rect(),
                &destination,
                "Folder in Home or Temporary files",
                Some(caret),
                ctx.focused && self.focus == Focus::Destination && self.blink,
                theme,
            );
            if self.focus == Focus::Destination && self.destination_selected {
                let inner = self.destination_rect().inset_xy(8, 5);
                canvas.fill_rounded_rect(inner, 3, theme.accent.with_alpha(65));
            }
            let st = Interaction::new(self.hover == Some(Target::Extract), self.pressed == Some(Target::Extract));
            widgets::button(canvas, self.button_rect(), "Extract", ButtonKind::Primary, st, theme);
        } else {
            widgets::sunken(canvas, self.destination_rect(), 6);
            canvas.draw_text_in(
                Fonts::SMALL,
                self.destination_rect().inset_xy(10, 0),
                Align::Left,
                "Choose a readable ZIP archive first",
                palette::text_faint(),
            );
        }

        // Status line.
        let (text, color) = if self.status.is_empty() {
            (String::from("Enter extracts · Ctrl+L edits the folder · Right-click for the menu"), palette::text_dim())
        } else {
            (
                self.status.clone(),
                match self.tone {
                    Tone::Info => palette::text_dim(),
                    Tone::Ok => palette::success(),
                    Tone::Error => palette::danger(),
                },
            )
        };
        canvas.draw_text_in(
            Fonts::SMALL,
            Rect::new(PAD, self.size.h - FOOTER_H - 27, self.size.w - 2 * PAD, 20),
            Align::Left,
            &text,
            color,
        );
        self.menu.paint(canvas, theme);
    }
}
