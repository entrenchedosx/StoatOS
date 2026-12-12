//! Stoat Apps: reviews and installs `.sapp` packages and manages the installed
//! applications.
//!
//! Opened with a package path (from Stoat Files, the Terminal or the launcher)
//! it shows what the package claims to be and asks before touching anything.
//! Opened without one it lists the installed applications with an Uninstall
//! button each, and below them the packages that are ready to install: the
//! valid, trusted `.sapp` files in `/usr/share/packages` (where
//! `cargo xtask run --package <name>` puts them) with an Install button each. All the work is done by `stoat_pkg`, the same code the Terminal
//! commands use; this file is only the interface.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect};
use stoat_input::{Button, Key, PointerKind};
use stoat_pkg::{InstallError, Installed, Replace};

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::ui::theme::{Fonts, metrics, palette};
use crate::ui::widgets::{self, ButtonKind, Interaction};

const ROW_H: i32 = 54;
const HEADER_H: i32 = 64;
/// Where packages handed to the guest appear.
const PACKAGE_DIR: &str = "/usr/share/packages";
/// Most packages listed as ready to install.
const MAX_READY: usize = 8;
/// Height of the "Ready to install" heading.
const HEADING_H: i32 = 30;

/// What the package on screen turned out to be.
enum Review {
    /// A valid package: details to show and the bytes to install.
    Ready {
        bytes: Vec<u8>,
        name: String,
        id: String,
        version: String,
        publisher: String,
        description: String,
        size: u64,
        digest: String,
        installed: Option<String>,
        /// The trusted publisher whose signature verified the package.
        signed_by: String,
    },
    Invalid(String),
}

/// A package that can be installed now: valid, signed by a trusted publisher
/// and not already installed at this version.
struct Ready {
    path: String,
    name: String,
    version: String,
    /// "Update from 1.0.0" when an older version is installed.
    note: String,
}

enum Screen {
    Manage,
    /// Boxed: a review holds the package bytes (up to 24 MiB), and the enum is
    /// otherwise as large as that buffer for every screen.
    Review(String, Box<Review>),
    Done {
        ok: bool,
        text: String,
    },
}

pub struct Installer {
    screen: Screen,
    apps: Vec<Installed>,
    broken: Vec<String>,
    ready: Vec<Ready>,
    /// The ready package the keyboard acts on.
    focus: usize,
    hover_ready: Option<usize>,
    hover: Option<usize>,
    /// Row waiting for the second click that confirms an uninstall.
    confirm: Option<usize>,
    purge: bool,
    scroll: i32,
    /// Last painted client size; pointer events are window-local and need it.
    size: stoat_gfx::geom::Size,
    nonce: u64,
    notice: Option<(String, String)>,
}

impl Default for Installer {
    fn default() -> Self {
        Self::new(None)
    }
}

fn abi() -> (u32, u32) {
    (stoat_protocol::abi::ABI_MAJOR, stoat_protocol::abi::ABI_MINOR)
}

impl Installer {
    pub fn new(path: Option<&str>) -> Installer {
        let mut installer = Installer {
            screen: Screen::Manage,
            apps: Vec::new(),
            broken: Vec::new(),
            ready: Vec::new(),
            focus: 0,
            hover_ready: None,
            hover: None,
            confirm: None,
            purge: false,
            scroll: 0,
            size: AppKind::Installer.default_size(),
            nonce: 1,
            notice: None,
        };
        installer.refresh();
        if let Some(path) = path.filter(|p| !p.is_empty()) {
            installer.screen = Screen::Review(path.to_string(), Box::new(Self::review(path)));
        }
        installer
    }

    fn refresh(&mut self) {
        let (apps, broken) = crate::fs::with(|fs| stoat_pkg::list(fs));
        self.apps = apps;
        self.broken = broken;
        self.confirm = None;
        self.ready = Self::find_ready();
        self.focus = self.focus.min(self.ready.len().saturating_sub(1));
        let installed_names: Vec<String> = self.apps.iter().map(|app| format!("{} {}", app.manifest.id, app.manifest.version)).collect();
        crate::log::info!(
            "installer",
            "installed applications: {}",
            if installed_names.is_empty() { String::from("none") } else { installed_names.join(", ") }
        );
        if !self.ready.is_empty() {
            let names: Vec<&str> = self.ready.iter().map(|r| r.name.as_str()).collect();
            crate::log::info!("installer", "ready to install: {}", names.join(", "));
        }
    }

    /// The packages in [`PACKAGE_DIR`] that `review` accepts and that are not
    /// installed yet, by name. A package the installer would refuse is not
    /// offered; opening it in Files still explains why.
    fn find_ready() -> Vec<Ready> {
        let Ok(mut entries) = crate::fs::with(|fs| fs.read_dir(PACKAGE_DIR)) else { return Vec::new() };
        entries.retain(|entry| stoat_util::assoc::is_package_name(&entry.name));
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let mut ready = Vec::new();
        for entry in entries.into_iter().take(MAX_READY * 2) {
            let path = format!("{PACKAGE_DIR}/{}", entry.name);
            if let Review::Ready { name, version, installed, .. } = Self::review(&path) {
                let note = match &installed {
                    Some(old) if *old == version => continue,
                    Some(old) => format!("Update from version {old}"),
                    None => String::new(),
                };
                ready.push(Ready { path, name, version, note });
            }
            if ready.len() == MAX_READY {
                break;
            }
        }
        ready
    }

    fn open_ready(&mut self, index: usize) {
        if let Some(ready) = self.ready.get(index) {
            let path = ready.path.clone();
            crate::log::info!("installer", "reviewing {path}");
            self.screen = Screen::Review(path.clone(), Box::new(Self::review(&path)));
        }
    }

    fn review(path: &str) -> Review {
        let size = match crate::fs::with(|fs| fs.metadata(path)) {
            Ok(meta) => meta.size,
            Err(error) => return Review::Invalid(format!("{path} cannot be read: {error}")),
        };
        if size > stoat_pkg::MAX_PACKAGE_BYTES as u64 {
            return Review::Invalid(String::from("this file is larger than any application package this system accepts"));
        }
        let bytes = match crate::fs::with(|fs| fs.read_file(path)) {
            Ok(bytes) => bytes,
            Err(error) => return Review::Invalid(format!("{path} cannot be read: {error}")),
        };
        match stoat_pkg::parse(&bytes, abi()) {
            Ok(package) => {
                // A package nobody trusted signed is refused here, before the
                // Install button exists: the review never offers what install refuses.
                let trust = crate::fs::trusted_publishers();
                let signed_by = match package.publisher(&trust) {
                    Ok(publisher) => publisher.name.clone(),
                    Err(error) => return Review::Invalid(error.to_string()),
                };
                let manifest = package.manifest.clone();
                let installed = crate::fs::with(|fs| stoat_pkg::load(fs, &manifest.id)).map(|app| app.manifest.version.to_string());
                let size = package.total_bytes();
                let digest = stoat_pkg::hex(&package.digest);
                drop(package);
                Review::Ready {
                    bytes,
                    name: manifest.name,
                    id: manifest.id,
                    version: manifest.version.to_string(),
                    publisher: manifest.publisher,
                    description: manifest.description,
                    size,
                    digest,
                    installed,
                    signed_by,
                }
            }
            Err(error) => Review::Invalid(error.to_string()),
        }
    }

    fn install(&mut self) {
        let Screen::Review(_, review) = &self.screen else { return };
        let Review::Ready { bytes, name, .. } = &**review else { return };
        let name = name.clone();
        let trust = crate::fs::trusted_publishers();
        let outcome = match stoat_pkg::parse(bytes, abi()) {
            // Parsed and verified again here: what is installed is what was just
            // validated, against the trust list read at the moment of install.
            Ok(package) => {
                let nonce = self.nonce;
                crate::fs::with(|fs| stoat_pkg::install(fs, &package, Replace::Newer, nonce, &trust))
            }
            Err(error) => Err(InstallError::Package(error)),
        };
        self.nonce += 1;
        self.screen = match outcome {
            Ok(report) => {
                crate::process::invalidate_installed_program_cache();
                crate::log::info!(
                    "installer",
                    "installed {} {} ({} bytes) signed by {}",
                    report.id,
                    report.version,
                    report.bytes,
                    report.publisher
                );
                self.notice = Some((String::from("App installed"), format!("{name} {}", report.version)));
                let text = match report.replaced {
                    Some(old) => format!("{name} was updated from version {old} to {}.", report.version),
                    None => format!("{name} {} is ready. Find it in the launcher.", report.version),
                };
                Screen::Done { ok: true, text }
            }
            Err(error) => {
                crate::log::info!("installer", "install of {name} failed: {error}");
                Screen::Done { ok: false, text: format!("{name} wasn't installed: {error}. Nothing was changed.") }
            }
        };
        self.refresh();
    }

    fn uninstall(&mut self, index: usize) {
        let Some(app) = self.apps.get(index) else { return };
        let (id, name) = (app.manifest.id.clone(), app.manifest.name.clone());
        let nonce = self.nonce;
        self.nonce += 1;
        let purge = self.purge;
        match crate::fs::with(|fs| stoat_pkg::uninstall(fs, &id, purge, nonce)) {
            Ok(report) => {
                crate::process::invalidate_installed_program_cache();
                crate::log::info!("installer", "uninstalled {id} data_kept={}", report.data_kept);
                self.notice = Some((
                    format!("{name} was removed"),
                    String::from(if report.data_kept { "Its saved data was kept." } else { "Its saved data was deleted too." }),
                ));
            }
            Err(error) => self.notice = Some((format!("Couldn't uninstall {name}"), error.to_string())),
        }
        self.refresh();
    }

    // ---------------------------------------------------------------- layout

    fn button_rects(&self, size: stoat_gfx::geom::Size) -> (Rect, Rect) {
        let y = size.h - 56;
        (Rect::new(size.w - 24 - 120, y, 120, 36), Rect::new(size.w - 24 - 120 - 12 - 100, y, 100, 36))
    }

    fn row_rect(&self, index: usize, width: i32) -> Rect {
        Rect::new(20, HEADER_H + 12 + index as i32 * ROW_H - self.scroll, width - 40, ROW_H - 6)
    }

    fn uninstall_rect(&self, index: usize, width: i32) -> Rect {
        let row = self.row_rect(index, width);
        Rect::new(row.right() - 112, row.y + 9, 100, 32)
    }

    /// Where the "Ready to install" section starts: below every installed app
    /// and every incomplete installation.
    fn ready_top(&self) -> i32 {
        // With nothing installed the window says so on one line first.
        let empty_note = if self.apps.is_empty() && self.broken.is_empty() { 34 } else { 0 };
        HEADER_H + 12 + (self.apps.len() + self.broken.len()) as i32 * ROW_H + empty_note
    }

    fn ready_rect(&self, index: usize, width: i32) -> Rect {
        Rect::new(20, self.ready_top() + HEADING_H + index as i32 * ROW_H - self.scroll, width - 40, ROW_H - 6)
    }

    fn content_height(&self) -> i32 {
        let end = if self.ready.is_empty() {
            self.ready_top() + HEADING_H + 4 * 20
        } else {
            self.ready_top() + HEADING_H + self.ready.len() as i32 * ROW_H
        };
        end + 56
    }

    fn max_scroll(&self, size: stoat_gfx::geom::Size) -> i32 {
        (self.content_height() - (size.h - 60)).max(0)
    }

    fn install_rect(&self, index: usize, width: i32) -> Rect {
        let row = self.ready_rect(index, width);
        Rect::new(row.right() - 112, row.y + 9, 100, 32)
    }

    fn purge_rect(&self, size: stoat_gfx::geom::Size) -> Rect {
        Rect::new(20, size.h - 44, 18, 18)
    }

    fn click(&mut self, p: Point, size: stoat_gfx::geom::Size) -> bool {
        match &self.screen {
            Screen::Manage => {
                if self.purge_rect(size).outset(4).contains(p) {
                    self.purge = !self.purge;
                    return true;
                }
                for index in 0..self.ready.len() {
                    if self.install_rect(index, size.w).contains(p) {
                        self.focus = index;
                        self.open_ready(index);
                        return true;
                    }
                }
                for index in 0..self.apps.len() {
                    if self.uninstall_rect(index, size.w).contains(p) {
                        if self.confirm == Some(index) {
                            self.uninstall(index);
                        } else {
                            self.confirm = Some(index);
                        }
                        return true;
                    }
                }
                self.confirm = None;
                true
            }
            Screen::Review(_, review) => {
                let (primary, secondary) = self.button_rects(size);
                if secondary.contains(p) {
                    self.screen = Screen::Manage;
                    return true;
                }
                if primary.contains(p) && matches!(review.as_ref(), Review::Ready { .. }) {
                    self.install();
                    return true;
                }
                false
            }
            Screen::Done { .. } => {
                let (primary, _) = self.button_rects(size);
                if primary.contains(p) {
                    self.screen = Screen::Manage;
                    return true;
                }
                false
            }
        }
    }
}

fn wrap(text: &str, width: i32) -> Vec<String> {
    let face = Fonts::BODY;
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        if face.text_width(&candidate) > width && !line.is_empty() {
            lines.push(core::mem::take(&mut line));
            line = word.to_string();
        } else {
            line = candidate;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

impl App for Installer {
    fn kind(&self) -> AppKind {
        AppKind::Installer
    }

    fn title(&self) -> String {
        String::from("Apps")
    }

    fn take_notice(&mut self) -> Option<(String, String)> {
        self.notice.take()
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match event {
            AppEvent::Pointer(pointer) => {
                let size = self.size;
                let p = Point::new(pointer.x, pointer.y);
                match pointer.kind {
                    PointerKind::ButtonDown(Button::Left) => {
                        if self.click(p, size) {
                            ctx.invalidate();
                        }
                    }
                    PointerKind::Move => {
                        let hover = (0..self.apps.len()).find(|&i| self.uninstall_rect(i, size.w).contains(p));
                        let hover_ready = (0..self.ready.len()).find(|&i| self.install_rect(i, size.w).contains(p));
                        if hover != self.hover || hover_ready != self.hover_ready {
                            self.hover = hover;
                            self.hover_ready = hover_ready;
                            ctx.invalidate();
                        }
                    }
                    PointerKind::Scroll(notches) => {
                        let max = self.max_scroll(size);
                        self.scroll = (self.scroll - notches * 48).clamp(0, max);
                        ctx.invalidate();
                    }
                    _ => {}
                }
            }
            AppEvent::Key(key) if key.pressed => match (&self.screen, key.key) {
                (Screen::Review(_, review), Key::Enter) if matches!(review.as_ref(), Review::Ready { .. }) => {
                    self.install();
                    ctx.invalidate();
                }
                (Screen::Review(..) | Screen::Done { .. }, Key::Escape) => {
                    self.screen = Screen::Manage;
                    ctx.invalidate();
                }
                (Screen::Manage, Key::Escape) => ctx.request(super::Request::CloseWindow),
                (Screen::Manage, Key::Down) if !self.ready.is_empty() => {
                    self.focus = (self.focus + 1).min(self.ready.len() - 1);
                    ctx.invalidate();
                }
                (Screen::Manage, Key::Up) if !self.ready.is_empty() => {
                    self.focus = self.focus.saturating_sub(1);
                    ctx.invalidate();
                }
                (Screen::Manage, Key::Enter) if !self.ready.is_empty() => {
                    self.open_ready(self.focus);
                    ctx.invalidate();
                }
                (Screen::Manage, Key::P) => {
                    self.purge = !self.purge;
                    ctx.invalidate();
                }
                _ => {}
            },
            AppEvent::Resized(size) => {
                self.size = *size;
                ctx.invalidate();
            }
            _ => {}
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        let size = canvas.size();
        self.size = size;
        self.scroll = self.scroll.clamp(0, self.max_scroll(size));
        canvas.clear(palette::surface());
        canvas.fill_rect(Rect::new(0, 0, size.w, HEADER_H), palette::surface_raised());
        canvas.hline(0, HEADER_H, size.w, palette::border());
        let theme = ctx.theme;
        let title = match &self.screen {
            Screen::Manage => "Stoat Apps",
            Screen::Review(..) => "Install app",
            Screen::Done { ok: true, .. } => "Installed",
            Screen::Done { ok: false, .. } => "Couldn't install",
        };
        crate::ui::icons::draw_logo(canvas, Rect::new(20, 12, 28, 28), theme);
        canvas.draw_text(Fonts::HEADING, Point::new(58, 16), title, palette::text());
        match &self.screen {
            Screen::Manage => {
                if self.apps.is_empty() && self.broken.is_empty() {
                    canvas.draw_text(Fonts::BODY, Point::new(24, HEADER_H + 20), "No apps are installed yet.", palette::text_dim());
                }
                for (index, app) in self.apps.iter().enumerate() {
                    let row = self.row_rect(index, size.w);
                    if row.bottom() < HEADER_H || row.y > size.h - 60 {
                        continue;
                    }
                    canvas.fill_rounded_rect(row, metrics::RADIUS_MD, palette::surface_raised());
                    canvas.draw_text(
                        Fonts::BODY_MEDIUM,
                        Point::new(row.x + 14, row.y + 7),
                        &format!("{}  {}", app.manifest.name, app.manifest.version),
                        palette::text(),
                    );
                    let line = if app.manifest.publisher.is_empty() {
                        app.manifest.description.clone()
                    } else {
                        format!("{} · {}", app.manifest.publisher, app.manifest.description)
                    };
                    canvas.draw_text_in(
                        Fonts::SMALL,
                        Rect::new(row.x + 14, row.y + 28, row.w - 140, 18),
                        Align::Left,
                        &line,
                        palette::text_dim(),
                    );
                    let rect = self.uninstall_rect(index, size.w);
                    let label = if self.confirm == Some(index) { "Confirm" } else { "Uninstall" };
                    widgets::button(
                        canvas,
                        rect,
                        label,
                        if self.confirm == Some(index) { ButtonKind::Primary } else { ButtonKind::Normal },
                        Interaction::new(self.hover == Some(index), false),
                        theme,
                    );
                }
                for (i, name) in self.broken.iter().enumerate() {
                    let y = HEADER_H + 12 + (self.apps.len() + i) as i32 * ROW_H - self.scroll;
                    if y + 30 > HEADER_H && y < size.h - 60 {
                        canvas.draw_text(
                            Fonts::SMALL,
                            Point::new(24, y),
                            &format!("{name} didn't finish installing. Uninstall it and try again."),
                            palette::danger(),
                        );
                    }
                }
                // Packages that are ready to install.
                let top = self.ready_top() - self.scroll;
                if top + HEADING_H > HEADER_H && top < size.h - 60 {
                    canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(24, top + 4), "Ready to install", ctx.theme.accent);
                    if self.ready.is_empty() {
                        let help = "Open a signed .sapp file in Files to review and install it. For a link from a trusted publisher, open it in Browser and use Ctrl+S to save it to Downloads.";
                        for (i, text) in wrap(help, size.w - 48).into_iter().take(4).enumerate() {
                            canvas.draw_text(Fonts::BODY, Point::new(24, top + HEADING_H + i as i32 * 20), &text, palette::text_dim());
                        }
                    }
                    for (index, ready) in self.ready.iter().enumerate() {
                        let row = self.ready_rect(index, size.w);
                        if row.bottom() < HEADER_H || row.y > size.h - 60 {
                            continue;
                        }
                        canvas.fill_rounded_rect(row, metrics::RADIUS_MD, palette::surface_raised());
                        if self.focus == index {
                            canvas.stroke_rounded_rect(row, metrics::RADIUS_MD, 1, ctx.theme.accent);
                        }
                        canvas.draw_text(
                            Fonts::BODY_MEDIUM,
                            Point::new(row.x + 14, row.y + 7),
                            &format!("{}  {}", ready.name, ready.version),
                            palette::text(),
                        );
                        let line = if ready.note.is_empty() { "Signed by a trusted publisher" } else { ready.note.as_str() };
                        canvas.draw_text_in(
                            Fonts::SMALL,
                            Rect::new(row.x + 14, row.y + 28, row.w - 140, 18),
                            Align::Left,
                            line,
                            palette::text_dim(),
                        );
                        widgets::button(
                            canvas,
                            self.install_rect(index, size.w),
                            if ready.note.is_empty() { "Install" } else { "Update" },
                            ButtonKind::Primary,
                            Interaction::new(self.hover_ready == Some(index), false),
                            theme,
                        );
                    }
                }
                let max_scroll = self.max_scroll(size);
                if max_scroll > 0 {
                    let track = Rect::new(size.w - 8, HEADER_H, 4, size.h - HEADER_H - 64);
                    let thumb_h = (track.h * track.h / self.content_height().max(1)).max(24);
                    let thumb_y = track.y + (track.h - thumb_h) * self.scroll / max_scroll;
                    canvas.fill_rounded_rect(track, 2, palette::surface_hover());
                    canvas.fill_rounded_rect(Rect::new(track.x, thumb_y, track.w, thumb_h), 2, palette::border_strong());
                }
                let purge = self.purge_rect(size);
                canvas.fill_rounded_rect(purge, metrics::RADIUS_XS, if self.purge { theme.accent } else { palette::surface_sunken() });
                canvas.stroke_rounded_rect(purge, metrics::RADIUS_XS, 1, if self.purge { theme.accent } else { palette::border_strong() });
                if self.purge {
                    let color = theme.on_accent;
                    canvas.line(Point::new(purge.x + 5, purge.y + 9), Point::new(purge.x + 8, purge.y + 12), color);
                    canvas.line(Point::new(purge.x + 8, purge.y + 12), Point::new(purge.right() - 4, purge.y + 6), color);
                }
                canvas.draw_text(
                    Fonts::SMALL,
                    Point::new(purge.right() + 8, purge.y + 2),
                    "Also delete the app's saved data (P)",
                    palette::text_dim(),
                );
            }
            Screen::Review(path, review) => match review.as_ref() {
                Review::Ready { name, id, version, publisher, description, size: bytes, digest, installed, signed_by, .. } => {
                    canvas.draw_text(Fonts::HEADING, Point::new(24, HEADER_H + 18), &format!("{name} {version}"), palette::text());
                    let mut y = HEADER_H + 56;
                    let mut line = |label: &str, value: &str, color| {
                        canvas.draw_text(Fonts::SMALL, Point::new(24, y), label, palette::text_dim());
                        canvas.draw_text_in(Fonts::BODY, Rect::new(150, y - 3, size.w - 170, 22), Align::Left, value, color);
                        y += 26;
                    };
                    line("Publisher", &if publisher.is_empty() { String::from("Not given") } else { publisher.clone() }, palette::text());
                    line("Verified", &format!("Signed by {signed_by}"), palette::success());
                    line("Size", &format!("{} KiB", bytes.div_ceil(1024)), palette::text());
                    line("Permissions", "None. It can use your files but has no special access.", palette::text());
                    if let Some(old) = installed {
                        line("Installed", &format!("Version {old} will be replaced"), palette::text());
                    }
                    line("Package ID", id, palette::text_dim());
                    line("Checksum", &digest[..32.min(digest.len())], palette::text_dim());
                    for text in wrap(description, size.w - 48).into_iter().take(3) {
                        canvas.draw_text(Fonts::BODY, Point::new(24, y + 6), &text, palette::text());
                        y += 20;
                    }
                    let (primary, secondary) = self.button_rects(size);
                    widgets::button(
                        canvas,
                        primary,
                        if installed.is_some() { "Update" } else { "Install" },
                        ButtonKind::Primary,
                        Interaction::default(),
                        theme,
                    );
                    widgets::button(canvas, secondary, "Cancel", ButtonKind::Normal, Interaction::default(), theme);
                    canvas.draw_text_in(
                        Fonts::CAPTION,
                        Rect::new(24, size.h - 50, size.w - 300, 20),
                        Align::Left,
                        path,
                        palette::text_faint(),
                    );
                }
                Review::Invalid(why) => {
                    canvas.draw_text(
                        Fonts::BODY_MEDIUM,
                        Point::new(24, HEADER_H + 24),
                        "This package can't be installed.",
                        palette::danger(),
                    );
                    for (i, text) in wrap(why, size.w - 48).into_iter().take(6).enumerate() {
                        canvas.draw_text(Fonts::BODY, Point::new(24, HEADER_H + 54 + i as i32 * 20), &text, palette::text());
                    }
                    let (_, secondary) = self.button_rects(size);
                    widgets::button(canvas, secondary, "Close", ButtonKind::Normal, Interaction::default(), theme);
                }
            },
            Screen::Done { ok, text } => {
                canvas.draw_text(
                    Fonts::BODY_MEDIUM,
                    Point::new(24, HEADER_H + 24),
                    if *ok { "Installed successfully" } else { "Nothing was installed" },
                    if *ok { palette::success() } else { palette::danger() },
                );
                for (i, line) in wrap(text, size.w - 48).into_iter().take(6).enumerate() {
                    canvas.draw_text(Fonts::BODY, Point::new(24, HEADER_H + 54 + i as i32 * 20), &line, palette::text());
                }
                let (primary, _) = self.button_rects(size);
                widgets::button(canvas, primary, "OK", ButtonKind::Primary, Interaction::default(), theme);
            }
        }
    }
}
