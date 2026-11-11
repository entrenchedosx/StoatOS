//! Host-side TigerWeb browser window.
//!
//! The UI lives entirely in this application. The engine is used only through
//! its public API, so replacing minifb with a TigerOS window/framebuffer does
//! not touch the engine crates.

use std::env;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

use minifb::{Key, KeyRepeat, MouseButton, MouseMode, Window, WindowOptions};

use tigerweb::core::{Color, Point, Rect, Viewport};
use tigerweb::css::TextDecoration;
use tigerweb::layout::ScrollState;
use tigerweb::platform::{FileSystem, HostFileSystem};
use tigerweb::render::{rasterize_overlay, BitmapFont, DisplayCommand, DisplayList, Surface};
use tigerweb::url::Url;
use tigerweb::{Engine, EngineConfig, EngineError, Page};

const EMBEDDED_SAMPLE: &str = include_str!("../../../examples/sample.html");
const START_WIDTH: usize = 1180;
const START_HEIGHT: usize = 820;
const TOOLBAR_H: usize = 76;
const STATUS_H: usize = 26;

const CHROME_BG: Color = Color::rgb(18, 23, 34);
const TOOLBAR_BG: Color = Color::rgb(24, 32, 46);
const STATUS_BG: Color = Color::rgb(15, 20, 28);
const BUTTON_BG: Color = Color::rgb(52, 64, 84);
const BUTTON_DISABLED: Color = Color::rgb(34, 42, 56);
const FIELD_BG: Color = Color::rgb(240, 243, 248);
const TEXT_COLOR: Color = Color::rgb(226, 232, 240);
const MUTED: Color = Color::rgb(148, 163, 184);
const ACCENT: Color = Color::rgb(56, 189, 248);
const ERROR_COLOR: Color = Color::rgb(220, 38, 38);
const PAGE_BG: Color = Color::rgb(255, 255, 255);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut window = Window::new("TigerWeb 0.1", START_WIDTH, START_HEIGHT, WindowOptions { resize: true, ..WindowOptions::default() })?;

    let engine =
        Arc::new(Engine::new(EngineConfig::development(Viewport::new(START_WIDTH as f32, (START_HEIGHT - TOOLBAR_H - STATUS_H) as f32))));
    let filesystem: Arc<dyn FileSystem> = Arc::new(HostFileSystem::new());
    let mut app = App::new(engine, filesystem);
    app.start(env::args().nth(1));
    app.dirty = true;

    let mut last_title = String::new();
    while window.is_open() {
        let size = window.get_size();
        app.handle_keys(&window);
        app.handle_mouse(&window, size.0, size.1);
        app.poll_load();
        if size != app.last_size {
            app.dirty = true;
        }

        if app.dirty {
            app.draw(&mut window);
            app.dirty = false;
        } else {
            window.update();
        }

        if app.title != last_title {
            window.set_title(&app.title);
            last_title = app.title.clone();
        }

        std::thread::sleep(Duration::from_millis(if app.loading.is_some() || app.pending.is_some() { 8 } else { 20 }));
    }
    Ok(())
}

struct HistoryEntry {
    page: Arc<Page>,
    scroll: ScrollState,
    address: String,
}

struct App {
    engine: Arc<Engine>,
    filesystem: Arc<dyn FileSystem>,
    page: Option<Arc<Page>>,
    scroll: ScrollState,
    history: Vec<HistoryEntry>,
    index: usize,
    pending: Option<Receiver<Result<Page, EngineError>>>,
    loading: Option<String>,
    error: Option<String>,
    address: String,
    editing: bool,
    select_all: bool,
    mouse_down: bool,
    dirty: bool,
    last_size: (usize, usize),
    title: String,
}

impl App {
    fn new(engine: Arc<Engine>, filesystem: Arc<dyn FileSystem>) -> Self {
        App {
            engine,
            filesystem,
            page: None,
            scroll: ScrollState::default(),
            history: Vec::new(),
            index: 0,
            pending: None,
            loading: None,
            error: None,
            address: String::new(),
            editing: false,
            select_all: false,
            mouse_down: false,
            dirty: true,
            last_size: (0, 0),
            title: "TigerWeb 0.1".to_string(),
        }
    }

    fn start(&mut self, input: Option<String>) {
        if let Some(input) = input {
            self.navigate(&input);
            return;
        }
        let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/sample.html");
        if sample.exists() {
            self.navigate(&sample.to_string_lossy());
            return;
        }
        match self.engine.render_html(EMBEDDED_SAMPLE, None, self.engine.config().viewport) {
            Ok(page) => self.finish_page(page),
            Err(err) => {
                self.error = Some(err.to_string());
                self.address = "tigerweb:sample".to_string();
            }
        }
    }

    fn navigate(&mut self, input: &str) {
        self.save_current_scroll();
        let url = match resolve_input(input) {
            Ok(url) => url,
            Err(message) => {
                self.error = Some(message);
                self.page = None;
                self.loading = None;
                self.pending = None;
                self.editing = false;
                self.title = "TigerWeb - error".to_string();
                self.dirty = true;
                return;
            }
        };

        self.address = url.to_string();
        self.loading = Some(url.to_string());
        self.error = None;
        self.editing = false;
        self.title = "Loading - TigerWeb".to_string();
        self.pending = Some(self.engine.clone().load_async(url, self.filesystem.clone()));
        self.dirty = true;
    }

    fn poll_load(&mut self) {
        let Some(receiver) = &self.pending else {
            return;
        };
        match receiver.try_recv() {
            Ok(Ok(page)) => {
                self.finish_page(page);
                self.pending = None;
            }
            Ok(Err(err)) => {
                self.loading = None;
                self.pending = None;
                self.page = None;
                self.error = Some(err.to_string());
                self.title = "TigerWeb - error".to_string();
                self.dirty = true;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.loading = None;
                self.pending = None;
                self.error = Some("the loading task ended unexpectedly".to_string());
                self.dirty = true;
            }
        }
    }

    fn finish_page(&mut self, page: Page) {
        let address = page.url.as_ref().map(|url| url.to_string()).unwrap_or_else(|| "tigerweb:sample".to_string());
        let page = Arc::new(page);
        self.page = Some(page.clone());
        self.scroll = ScrollState::default();
        self.error = None;
        self.loading = None;
        self.editing = false;

        if !self.history.is_empty() {
            self.history.truncate(self.index + 1);
        }
        self.history.push(HistoryEntry { page: page.clone(), scroll: ScrollState::default(), address: address.clone() });
        self.index = self.history.len() - 1;
        self.address = address;
        self.title = format!("{} - TigerWeb", page.title.clone().unwrap_or_else(|| "Untitled".to_string()));
        self.dirty = true;
    }

    fn go_back(&mut self) {
        if self.index == 0 {
            return;
        }
        self.save_current_scroll();
        self.index -= 1;
        self.restore_history();
    }

    fn go_forward(&mut self) {
        if self.index + 1 >= self.history.len() {
            return;
        }
        self.save_current_scroll();
        self.index += 1;
        self.restore_history();
    }

    fn save_current_scroll(&mut self) {
        if let Some(entry) = self.history.get_mut(self.index) {
            entry.scroll = self.scroll;
        }
    }

    fn restore_history(&mut self) {
        if let Some(entry) = self.history.get(self.index) {
            self.page = Some(entry.page.clone());
            self.scroll = entry.scroll;
            self.address = entry.address.clone();
            self.error = None;
            self.loading = None;
            self.editing = false;
            if let Some(page) = &self.page {
                self.scroll.clamp(&page.layout);
                self.title = format!("{} - TigerWeb", page.title.clone().unwrap_or_else(|| "Untitled".to_string()));
            }
            self.dirty = true;
        }
    }

    fn can_back(&self) -> bool {
        self.index > 0
    }

    fn can_forward(&self) -> bool {
        self.index + 1 < self.history.len()
    }

    fn scroll_by(&mut self, delta: f32) {
        if let Some(page) = &self.page {
            self.scroll.scroll_by(delta, &page.layout);
            self.dirty = true;
        }
    }

    fn page_viewport_height(&self, window_height: usize) -> f32 {
        window_height.saturating_sub(TOOLBAR_H + STATUS_H).max(1) as f32
    }

    fn handle_keys(&mut self, window: &Window) {
        let pressed = window.get_keys_pressed(KeyRepeat::No);
        let held = window.get_keys();
        let shift = held.contains(&Key::LeftShift) || held.contains(&Key::RightShift);
        let control = held.contains(&Key::LeftCtrl) || held.contains(&Key::RightCtrl);
        let viewport_height = self.page_viewport_height(window.get_size().1);

        for key in pressed {
            if control && key == Key::L {
                self.editing = true;
                self.select_all = true;
                self.dirty = true;
                continue;
            }
            if key == Key::Escape {
                self.editing = false;
                self.dirty = true;
                continue;
            }
            if key == Key::Enter {
                let address = self.address.clone();
                self.navigate(&address);
                continue;
            }
            if self.editing {
                match key {
                    Key::Backspace => {
                        if self.select_all {
                            self.address.clear();
                            self.select_all = false;
                        } else {
                            self.address.pop();
                        }
                        self.dirty = true;
                    }
                    Key::Delete => {
                        self.address.clear();
                        self.select_all = false;
                        self.dirty = true;
                    }
                    _ => {
                        if let Some(ch) = key_to_char(key, shift) {
                            if self.select_all {
                                self.address.clear();
                                self.select_all = false;
                            }
                            self.address.push(ch);
                            self.dirty = true;
                        }
                    }
                }
                continue;
            }

            match key {
                Key::Up => self.scroll_by(-40.0),
                Key::Down => self.scroll_by(40.0),
                Key::PageUp => self.scroll_by(-viewport_height * 0.9),
                Key::PageDown => self.scroll_by(viewport_height * 0.9),
                Key::Home => self.scroll_by(-f32::MAX),
                Key::End => self.scroll_by(f32::MAX),
                _ => {}
            }
        }
    }

    fn handle_mouse(&mut self, window: &Window, width: usize, height: usize) {
        let position = window.get_mouse_pos(MouseMode::Clamp);
        let down = window.get_mouse_down(MouseButton::Left);
        let clicked = down && !self.mouse_down;
        self.mouse_down = down;
        let width_f = width as f32;

        if let Some((x, y)) = position {
            let wheel = window.get_scroll_wheel().map(|(_, vertical)| vertical).unwrap_or(0.0);
            if wheel != 0.0 && y > TOOLBAR_H as f32 && (y as usize) < height - STATUS_H {
                self.scroll_by(-wheel * 60.0);
            }

            if clicked {
                let point = Point::new(x, y);
                if back_rect().contains_point(point) {
                    self.go_back();
                } else if forward_rect().contains_point(point) {
                    self.go_forward();
                } else if go_rect(width_f).contains_point(point) {
                    let address = self.address.clone();
                    self.navigate(&address);
                } else if address_rect(width_f).contains_point(point) {
                    self.editing = true;
                    self.select_all = true;
                    self.dirty = true;
                } else if y > TOOLBAR_H as f32 && y < (height - STATUS_H) as f32 {
                    self.editing = false;
                    self.dirty = true;
                }
            }
        }
    }

    fn draw(&mut self, window: &mut Window) {
        let (width, height) = window.get_size();
        if width == 0 || height == 0 {
            return;
        }
        let page_height = height.saturating_sub(TOOLBAR_H + STATUS_H).max(1);
        if self.last_size != (width, height) {
            self.last_size = (width, height);
            self.reflow(width, page_height);
        }

        let mut frame = Surface::filled(width, height, CHROME_BG);
        if let Some(page) = &self.page {
            let mut page_surface = Surface::new(width, page_height);
            self.engine.render_to_surface(page, self.scroll, &mut page_surface);
            blit(&mut frame, &page_surface, 0, TOOLBAR_H);
        }

        let chrome = self.build_chrome(width, height, page_height);
        rasterize_overlay(&chrome, &mut frame);

        let buffer = frame.to_rgb_u32();
        let _ = window.update_with_buffer(&buffer, width, height);
    }

    fn reflow(&mut self, width: usize, page_height: usize) {
        let viewport = Viewport::new(width as f32, page_height as f32);
        let Some(page) = self.page.clone() else {
            return;
        };
        let mut copy = (*page).clone();
        match self.engine.reflow(&mut copy, viewport) {
            Ok(()) => {
                let page = Arc::new(copy);
                self.page = Some(page.clone());
                if let Some(entry) = self.history.get_mut(self.index) {
                    entry.page = page;
                }
                self.scroll.clamp(&self.page.as_ref().expect("page").layout);
            }
            Err(err) => {
                self.error = Some(err.to_string());
            }
        }
    }

    fn build_chrome(&self, width: usize, height: usize, page_height: usize) -> DisplayList {
        let width_f = width as f32;
        let mut list = DisplayList::new(CHROME_BG);

        list.push(DisplayCommand::FillRect { rect: Rect::new(0.0, 0.0, width_f, TOOLBAR_H as f32), color: TOOLBAR_BG });
        list.push(DisplayCommand::FillRect {
            rect: Rect::new(0.0, (height - STATUS_H) as f32, width_f, STATUS_H as f32),
            color: STATUS_BG,
        });

        self.push_button(&mut list, back_rect(), "Back", self.can_back());
        self.push_button(&mut list, forward_rect(), "Fwd", self.can_forward());
        self.push_button(&mut list, go_rect(width_f), "Go", true);

        let address = address_rect(width_f);
        list.push(DisplayCommand::FillRect { rect: address, color: FIELD_BG });
        let address_inner = Rect::new(address.x + 8.0, address.y + 7.0, (address.width - 16.0).max(1.0), 22.0);
        list.push(DisplayCommand::PushClip { rect: address_inner });
        let advance = BitmapFont::advance_width(16.0);
        let max_chars = (address_inner.width / advance).floor().max(1.0) as usize;
        let shown = fit_text(&self.address, max_chars, self.editing);
        list.push(DisplayCommand::DrawText {
            rect: Rect::new(address_inner.x, address_inner.y, address_inner.width, 20.0),
            text: shown.clone(),
            color: Color::BLACK,
            font_size: 16.0,
            decoration: TextDecoration::None,
        });
        if self.editing {
            let caret_x = address_inner.x + shown.chars().count() as f32 * advance + 1.0;
            list.push(DisplayCommand::FillRect { rect: Rect::new(caret_x, address_inner.y, 2.0, 18.0), color: ACCENT });
        }
        list.push(DisplayCommand::PopClip);

        let title = self.page.as_ref().and_then(|page| page.title.clone()).unwrap_or_else(|| {
            if self.loading.is_some() {
                "Loading".to_string()
            } else if self.error.is_some() {
                "Error".to_string()
            } else {
                "TigerWeb 0.1".to_string()
            }
        });
        push_text(&mut list, 12.0, 52.0, 13.0, &title, MUTED);
        let note = if let Some(url) = &self.loading {
            format!("Loading {url}")
        } else if let Some(page) = &self.page {
            let diagnostics = page.diagnostics.len();
            if diagnostics == 0 {
                "Ready".to_string()
            } else {
                format!("Ready - {diagnostics} non-fatal diagnostic(s)")
            }
        } else {
            "TigerWeb 0.1".to_string()
        };
        let note_width = text_width(&note, 13.0);
        push_text(
            &mut list,
            (width_f - note_width - 12.0).max(12.0),
            52.0,
            13.0,
            &note,
            if self.loading.is_some() { ACCENT } else { MUTED },
        );

        if let Some(error) = &self.error {
            list.push(DisplayCommand::FillRect { rect: Rect::new(0.0, TOOLBAR_H as f32, width_f, page_height as f32), color: PAGE_BG });
            push_text(&mut list, 24.0, TOOLBAR_H as f32 + 24.0, 24.0, "This page could not be loaded", ERROR_COLOR);
            push_text(&mut list, 24.0, TOOLBAR_H as f32 + 58.0, 14.0, &format!("URL: {}", self.address), Color::rgb(70, 80, 96));
            let max_chars = ((width as f32 - 48.0) / BitmapFont::advance_width(16.0)).floor().max(20.0) as usize;
            for (index, line) in wrap_text(error, max_chars).iter().take(8).enumerate() {
                push_text(&mut list, 24.0, TOOLBAR_H as f32 + 92.0 + index as f32 * 22.0, 16.0, line, Color::rgb(30, 41, 59));
            }
        } else if self.page.is_none() {
            list.push(DisplayCommand::FillRect { rect: Rect::new(0.0, TOOLBAR_H as f32, width_f, page_height as f32), color: PAGE_BG });
            push_text(&mut list, 24.0, TOOLBAR_H as f32 + 26.0, 22.0, "TigerWeb", Color::rgb(15, 23, 42));
            push_text(&mut list, 24.0, TOOLBAR_H as f32 + 62.0, 15.0, "Loading the start page...", Color::rgb(70, 80, 96));
        }

        if let Some(page) = &self.page {
            let status = if let Some(url) = &self.loading {
                format!("Loading {url}")
            } else {
                format!(
                    "{}  |  {} CSS px tall  |  scroll {:.0}",
                    page.url.as_ref().map(|url| url.to_string()).unwrap_or_else(|| "tigerweb:sample".to_string()),
                    page.layout.document_height().ceil(),
                    self.scroll.offset_y
                )
            };
            push_text(&mut list, 12.0, (height - STATUS_H) as f32 + 5.0, 12.0, &status, MUTED);
        }

        if let Some(page) = &self.page {
            let max_scroll = page.layout.max_scroll_y();
            if max_scroll > 0.0 {
                let track = Rect::new(width_f - 9.0, TOOLBAR_H as f32 + 2.0, 6.0, page_height as f32 - 4.0);
                list.push(DisplayCommand::FillRect { rect: track, color: Color::rgba(15, 20, 28, 40) });
                let visible_ratio = (page_height as f32 / page.layout.document_height()).clamp(0.05, 1.0);
                let thumb_height = (track.height * visible_ratio).max(24.0);
                let ratio = (self.scroll.offset_y / max_scroll).clamp(0.0, 1.0);
                let thumb_y = track.y + ratio * (track.height - thumb_height);
                list.push(DisplayCommand::FillRect {
                    rect: Rect::new(track.x, thumb_y, track.width, thumb_height),
                    color: Color::rgba(56, 189, 248, 170),
                });
            }
        }

        list
    }

    fn push_button(&self, list: &mut DisplayList, rect: Rect, label: &str, enabled: bool) {
        list.push(DisplayCommand::FillRect { rect, color: if enabled { BUTTON_BG } else { BUTTON_DISABLED } });
        let text_w = text_width(label, 14.0);
        let x = rect.x + ((rect.width - text_w) / 2.0).max(4.0);
        let y = rect.y + ((rect.height - BitmapFont::line_height_for(14.0)) / 2.0).max(0.0);
        push_text(list, x, y, 14.0, label, if enabled { TEXT_COLOR } else { MUTED });
    }
}

fn blit(target: &mut Surface, source: &Surface, offset_x: usize, offset_y: usize) {
    if source.width() != target.width() {
        return;
    }
    let row_bytes = source.width() * 4;
    let target_width = target.width();
    let copy_rows = source.height().min(target.height().saturating_sub(offset_y));
    for row in 0..copy_rows {
        let source_start = row * row_bytes;
        let target_start = ((row + offset_y) * target_width + offset_x) * 4;
        let target_end = target_start + row_bytes;
        if target_end <= target.pixels().len() {
            target.pixels_mut()[target_start..target_end].copy_from_slice(&source.pixels()[source_start..source_start + row_bytes]);
        }
    }
}

fn push_text(list: &mut DisplayList, x: f32, y: f32, font_size: f32, text: &str, color: Color) {
    if text.is_empty() {
        return;
    }
    list.push(DisplayCommand::DrawText {
        rect: Rect::new(x, y, text_width(text, font_size).max(1.0), BitmapFont::line_height_for(font_size)),
        text: text.to_string(),
        color,
        font_size,
        decoration: TextDecoration::None,
    });
}

fn text_width(text: &str, font_size: f32) -> f32 {
    text.chars().count() as f32 * BitmapFont::advance_width(font_size)
}

fn fit_text(text: &str, max_chars: usize, tail: bool) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars <= 3 {
        return ".".repeat(max_chars);
    }
    let keep = max_chars - 3;
    if tail {
        let mut chars: Vec<char> = text.chars().rev().take(keep).collect();
        chars.reverse();
        format!("...{}", chars.into_iter().collect::<String>())
    } else {
        format!("{}...", text.chars().take(keep).collect::<String>())
    }
}

fn wrap_text(text: &str, max_chars: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if !current.is_empty() && current.chars().count() + 1 + word.chars().count() > max_chars {
            lines.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
        while current.chars().count() > max_chars {
            let split = current.char_indices().nth(max_chars).map(|(index, _)| index).unwrap_or(current.len());
            lines.push(current[..split].to_string());
            current = current[split..].to_string();
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

fn resolve_input(input: &str) -> Result<Url, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Enter a URL or a local file path.".to_string());
    }
    if let Ok(url) = Url::parse(trimmed) {
        if matches!(url.scheme(), "http" | "https" | "file") {
            return Ok(url);
        }
        return Err(format!("Unsupported scheme '{}'. Use http, https or file.", url.scheme()));
    }
    let path = Path::new(trimmed);
    if path.exists() {
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            env::current_dir().map_err(|err| format!("cannot resolve local path: {err}"))?.join(path)
        };
        return Url::from_file_path_string(&absolute.to_string_lossy()).map_err(|err| err.to_string());
    }
    if !trimmed.contains(' ') {
        if trimmed.starts_with("localhost") || trimmed.starts_with("127.0.0.1") || trimmed.starts_with("[::1]") {
            return Url::parse(&format!("http://{trimmed}")).map_err(|err| err.to_string());
        }
        if trimmed.contains('.') {
            return Url::parse(&format!("https://{trimmed}")).map_err(|err| err.to_string());
        }
    }
    Err(format!("'{trimmed}' is not a URL or an existing file. Try https://example.com/."))
}

fn key_to_char(key: Key, shift: bool) -> Option<char> {
    let ch = match key {
        Key::A => letter('a', shift),
        Key::B => letter('b', shift),
        Key::C => letter('c', shift),
        Key::D => letter('d', shift),
        Key::E => letter('e', shift),
        Key::F => letter('f', shift),
        Key::G => letter('g', shift),
        Key::H => letter('h', shift),
        Key::I => letter('i', shift),
        Key::J => letter('j', shift),
        Key::K => letter('k', shift),
        Key::L => letter('l', shift),
        Key::M => letter('m', shift),
        Key::N => letter('n', shift),
        Key::O => letter('o', shift),
        Key::P => letter('p', shift),
        Key::Q => letter('q', shift),
        Key::R => letter('r', shift),
        Key::S => letter('s', shift),
        Key::T => letter('t', shift),
        Key::U => letter('u', shift),
        Key::V => letter('v', shift),
        Key::W => letter('w', shift),
        Key::X => letter('x', shift),
        Key::Y => letter('y', shift),
        Key::Z => letter('z', shift),
        Key::Key0 => '0',
        Key::Key1 => '1',
        Key::Key2 => '2',
        Key::Key3 => '3',
        Key::Key4 => '4',
        Key::Key5 => '5',
        Key::Key6 => '6',
        Key::Key7 => '7',
        Key::Key8 => '8',
        Key::Key9 => '9',
        Key::Space => ' ',
        Key::Period => {
            if shift {
                '>'
            } else {
                '.'
            }
        }
        Key::Comma => {
            if shift {
                '<'
            } else {
                ','
            }
        }
        Key::Slash => {
            if shift {
                '?'
            } else {
                '/'
            }
        }
        Key::Semicolon => {
            if shift {
                ':'
            } else {
                ';'
            }
        }
        Key::Minus => {
            if shift {
                '_'
            } else {
                '-'
            }
        }
        Key::Equal => {
            if shift {
                '+'
            } else {
                '='
            }
        }
        Key::LeftBracket => {
            if shift {
                '{'
            } else {
                '['
            }
        }
        Key::RightBracket => {
            if shift {
                '}'
            } else {
                ']'
            }
        }
        Key::Backslash => {
            if shift {
                '|'
            } else {
                '\\'
            }
        }
        Key::Apostrophe => {
            if shift {
                '"'
            } else {
                '\''
            }
        }
        Key::Backquote => {
            if shift {
                '~'
            } else {
                '`'
            }
        }
        _ => return None,
    };
    Some(ch)
}

fn letter(base: char, shift: bool) -> char {
    if shift {
        base.to_ascii_uppercase()
    } else {
        base
    }
}

fn back_rect() -> Rect {
    Rect::new(12.0, 16.0, 66.0, 32.0)
}

fn forward_rect() -> Rect {
    Rect::new(86.0, 16.0, 66.0, 32.0)
}

fn go_rect(width: f32) -> Rect {
    Rect::new((width - 78.0).max(250.0), 16.0, 66.0, 32.0)
}

fn address_rect(width: f32) -> Rect {
    Rect::new(160.0, 16.0, (width - 250.0).max(80.0), 32.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    struct TempFile {
        path: PathBuf,
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new() -> Self {
            let path =
                env::temp_dir().join(format!("tigerweb-desktop-test-{}-{}", std::process::id(), NEXT_TEMP.fetch_add(1, Ordering::SeqCst)));
            fs::create_dir_all(&path).expect("create temporary directory");
            TempDir { path }
        }

        fn write(&self, name: &str, contents: &str) -> PathBuf {
            let path = self.path.join(name);
            fs::write(&path, contents).expect("write temporary page");
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn test_app() -> App {
        App::new(Arc::new(Engine::new(EngineConfig::development(Viewport::new(800.0, 600.0)))), Arc::new(HostFileSystem::new()))
    }

    fn wait_for_load(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            app.poll_load();
            if app.pending.is_none() {
                return;
            }
            assert!(Instant::now() < deadline, "load did not finish; error: {:?}", app.error);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn load_path(app: &mut App, path: &Path) {
        app.navigate(&path.to_string_lossy());
        wait_for_load(app);
        assert!(app.error.is_none(), "load failed: {:?}", app.error);
        assert!(app.page.is_some(), "page was not installed");
    }

    fn page_title(app: &App) -> Option<&str> {
        app.page.as_ref().and_then(|page| page.title.as_deref())
    }

    fn chrome_text(app: &App) -> String {
        app.build_chrome(1180, 820, 718)
            .commands
            .iter()
            .filter_map(|command| match command {
                DisplayCommand::DrawText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn relative_existing_path_resolves_against_current_directory() {
        let name = format!("tigerweb-relative-{}-{}.html", std::process::id(), NEXT_TEMP.fetch_add(1, Ordering::SeqCst));
        let path = env::current_dir().expect("current directory").join(&name);
        fs::write(&path, "<title>Relative path</title>").expect("write temporary page");
        let temp = TempFile { path };

        let url = resolve_input(&name).expect("relative path should resolve");
        assert_eq!(url.scheme(), "file");
        let resolved = tigerweb::platform::file_url_to_path(&url).expect("file URL path");
        assert_eq!(
            fs::canonicalize(&resolved).expect("resolve file URL path"),
            fs::canonicalize(&temp.path).expect("resolve temporary path")
        );
    }

    #[test]
    fn address_bar_navigation_sets_loading_then_page_title() {
        let dir = TempDir::new();
        let path = dir.write("first.html", "<html><head><title>First page</title></head><body><p>First</p></body></html>");
        let mut app = test_app();

        app.navigate(&path.to_string_lossy());
        assert!(app.loading.is_some());
        assert!(app.pending.is_some());
        assert_eq!(app.title, "Loading - TigerWeb");
        assert!(app.address.starts_with("file:///"));

        wait_for_load(&mut app);
        assert!(app.loading.is_none());
        assert!(app.error.is_none());
        assert_eq!(page_title(&app), Some("First page"));
        assert_eq!(app.title, "First page - TigerWeb");
        assert_eq!(app.address, app.page.as_ref().unwrap().url.as_ref().unwrap().to_string());
    }

    #[test]
    fn back_and_forward_restore_history_and_scroll() {
        let dir = TempDir::new();
        let first =
            dir.write("first.html", "<html><head><title>Tall page</title></head><body><div style=\"height: 1500px\"></div></body></html>");
        let second = dir.write("second.html", "<html><head><title>Second page</title></head><body><p>Second</p></body></html>");
        let mut app = test_app();

        load_path(&mut app, &first);
        app.scroll_by(120.0);
        let first_address = app.address.clone();
        assert!(app.scroll.offset_y >= 120.0);

        load_path(&mut app, &second);
        assert_eq!(page_title(&app), Some("Second page"));
        assert!(app.can_back());

        app.go_back();
        assert_eq!(page_title(&app), Some("Tall page"));
        assert_eq!(app.address, first_address);
        assert!((app.scroll.offset_y - 120.0).abs() < 0.1, "scroll was not restored: {}", app.scroll.offset_y);
        assert!(app.can_forward());

        app.go_forward();
        assert_eq!(page_title(&app), Some("Second page"));
    }

    #[test]
    fn scrolling_is_clamped_to_the_document() {
        let dir = TempDir::new();
        let path = dir.write("tall.html", "<html><body><div style=\"height: 1500px\"></div></body></html>");
        let mut app = test_app();
        load_path(&mut app, &path);

        app.scroll_by(100.0);
        assert_eq!(app.scroll.offset_y, 100.0);
        let max = app.page.as_ref().unwrap().layout.max_scroll_y();
        assert!(max > 100.0);

        app.scroll_by(f32::MAX);
        assert!((app.scroll.offset_y - max).abs() < 0.1);
        app.scroll_by(-f32::MAX);
        assert_eq!(app.scroll.offset_y, 0.0);
    }

    #[test]
    fn invalid_address_sets_error_state_and_error_page() {
        let mut app = test_app();
        app.navigate("not a URL with spaces");

        assert!(app.error.is_some());
        assert!(app.page.is_none());
        assert!(app.loading.is_none());
        assert_eq!(app.title, "TigerWeb - error");
        assert!(chrome_text(&app).contains("This page could not be loaded"));
    }

    #[test]
    fn failed_file_load_sets_error_state() {
        let dir = TempDir::new();
        let missing = dir.path.join("missing.html");
        let url = Url::from_file_path_string(&missing.to_string_lossy()).expect("file URL");
        let mut app = test_app();

        app.navigate(&url.to_string());
        assert!(app.loading.is_some());
        wait_for_load(&mut app);

        assert!(app.error.is_some());
        assert!(app.page.is_none());
        assert!(app.loading.is_none());
        assert_eq!(app.title, "TigerWeb - error");
        assert!(chrome_text(&app).contains("This page could not be loaded"));
    }

    #[test]
    fn local_paths_and_bare_hosts_resolve_without_network() {
        let dir = TempDir::new();
        let local = dir.write("local.html", "<title>Local</title>");

        assert_eq!(resolve_input(&local.to_string_lossy()).unwrap().scheme(), "file");
        assert_eq!(resolve_input("https://example.com/path").unwrap().scheme(), "https");
        assert_eq!(resolve_input("localhost:8080").unwrap().scheme(), "http");
        assert_eq!(resolve_input("example.com").unwrap().scheme(), "https");
        assert!(resolve_input("").is_err());
    }
}
