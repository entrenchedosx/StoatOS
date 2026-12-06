//! Stoat Image Viewer: a bounded PNG/BMP viewer over the user VFS.
//!
//! The viewer is a Ring 3 client like Files. It reads the file bytes through
//! `crate::fs`, reuses the browser's bounded PNG decoder, and has a small BMP
//! decoder for the other common uncompressed format. No bitmap is compiled
//! into the application: every pixel it displays came from the selected file.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use stoat_gfx::canvas::{Canvas, Surface};
use stoat_gfx::color::Color;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_input::{Button, Key, KeyEvent, PointerEvent, PointerKind};
use stoat_util::assoc;
use stoat_vfs::{NodeKind, path};

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::apps::browser::image::decode_png;
use crate::apps::jpeg::decode_jpeg;
use crate::apps::pdf::PdfDocument;
use crate::ui::theme::{Fonts, palette};
use crate::ui::widgets::{self, ButtonKind, Interaction};

const TOOLBAR_H: i32 = 48;
const STATUS_H: i32 = 26;
const PAD: i32 = 10;
const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_DIMENSION: u32 = 4096;
const MAX_PIXELS: u32 = 2_000_000;
const MIN_ZOOM: i32 = 10;
// Fit can enlarge a tiny source beyond 800% (an 8x8 image in a ~900 px
// window is about 6800%), so the explicit zoom ceiling must leave room for a
// real zoom-in from that fitted size.
const MAX_ZOOM: i32 = 20_000;
const MAX_PDF_ZOOM: i32 = 300;

fn round_i(value: f32) -> i32 {
    if value >= 0.0 { (value + 0.5) as i32 } else { (value - 0.5) as i32 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Previous,
    Next,
    Fit,
    Actual,
    ZoomOut,
    ZoomIn,
    Wallpaper,
}

#[derive(Clone, Copy)]
struct Layout {
    previous: Rect,
    next: Rect,
    fit: Rect,
    actual: Rect,
    zoom_out: Rect,
    zoom_in: Rect,
    wallpaper: Rect,
    view: Rect,
    status: Rect,
}

impl Layout {
    fn new(size: Size) -> Self {
        let button = |x: i32, w: i32| Rect::new(x, 9, w, 30);
        let view_h = (size.h - TOOLBAR_H - STATUS_H).max(0);
        Self {
            previous: button(PAD, 62),
            next: button(PAD + 68, 54),
            fit: button(PAD + 128, 50),
            actual: button(PAD + 184, 58),
            zoom_out: button(PAD + 248, 30),
            zoom_in: button(PAD + 284, 30),
            wallpaper: button(PAD + 322, 116),
            view: Rect::new(0, TOOLBAR_H, size.w, view_h),
            status: Rect::new(0, size.h - STATUS_H, size.w, STATUS_H),
        }
    }

    /// `pictures` is false in the PDF mode of the same window, which has no
    /// wallpaper action and must not claim a toolbar hit for one.
    fn target_at(self, p: Point, pictures: bool) -> Option<Target> {
        for (rect, target) in [
            (self.previous, Target::Previous),
            (self.next, Target::Next),
            (self.fit, Target::Fit),
            (self.actual, Target::Actual),
            (self.zoom_out, Target::ZoomOut),
            (self.zoom_in, Target::ZoomIn),
            (self.wallpaper, Target::Wallpaper),
        ] {
            if target == Target::Wallpaper && !pictures {
                continue;
            }
            if rect.contains(p) {
                return Some(target);
            }
        }
        None
    }
}

pub struct ImageViewer {
    kind: AppKind,
    size: Size,
    path: Option<String>,
    dir: String,
    entries: Vec<String>,
    index: Option<usize>,
    image: Option<Surface>,
    image_size: Option<(u32, u32)>,
    /// The open file is a baseline JPEG, the one format the wallpaper slot
    /// accepts (it is what the shared bounded decoder supports for photos).
    jpeg: bool,
    /// Short result of the last Set wallpaper action, shown in the status bar.
    notice: Option<String>,
    error: Option<String>,
    pdf: Option<PdfDocument>,
    pdf_page: usize,
    pdf_render: Option<Surface>,
    pdf_scroll: i32,
    pdf_warnings: Vec<String>,
    fit: bool,
    zoom: i32,
    hover: Option<Target>,
    pressed: Option<Target>,
    last_state: String,
}

impl ImageViewer {
    pub fn new(argument: Option<&str>) -> Self {
        let mut viewer = Self {
            kind: AppKind::ImageViewer,
            size: AppKind::ImageViewer.default_size(),
            path: None,
            dir: String::from("/home/stoat"),
            entries: Vec::new(),
            index: None,
            image: None,
            image_size: None,
            jpeg: false,
            notice: None,
            error: None,
            pdf: None,
            pdf_page: 0,
            pdf_render: None,
            pdf_scroll: 0,
            pdf_warnings: Vec::new(),
            fit: true,
            zoom: 100,
            hover: None,
            pressed: None,
            last_state: String::new(),
        };
        if let Some(argument) = argument {
            viewer.open(argument);
        }
        viewer
    }

    /// Constructs the PDF mode of the same unprivileged viewer executable.
    pub fn new_pdf(argument: Option<&str>) -> Self {
        let mut viewer = Self::new(None);
        viewer.kind = AppKind::PdfViewer;
        viewer.size = AppKind::PdfViewer.default_size();
        if let Some(argument) = argument {
            viewer.open_pdf(argument);
        }
        viewer
    }

    fn open(&mut self, target: &str) {
        let full = match path::normalize("/", target) {
            Ok(path) => path,
            Err(_) => {
                self.fail(String::from("That isn't a valid path"), String::from(target));
                return;
            }
        };
        self.path = Some(full.clone());
        self.dir = path::split_parent(&full).map_or_else(|| String::from("/"), |(parent, _)| parent.to_string());
        self.index = None;
        self.image = None;
        self.image_size = None;
        self.jpeg = false;
        self.notice = None;
        self.error = None;
        self.pdf = None;
        self.pdf_render = None;
        self.pdf_warnings.clear();
        self.pdf_scroll = 0;
        self.fit = true;
        self.zoom = 100;

        // The neighbouring-image list is the same user-VFS directory listing
        // Files uses, filtered by the shared association predicate.
        let listing = crate::fs::with(|fs| fs.read_dir(&self.dir)).unwrap_or_default();
        self.entries = listing
            .into_iter()
            .filter(|entry| entry.kind == NodeKind::File && assoc::is_image_name(&entry.name))
            .map(|entry| entry.name)
            .collect();
        self.entries.sort_by_key(|name| name.to_lowercase());
        let basename = full.rsplit('/').next().unwrap_or(&full);
        self.index = self.entries.iter().position(|name| name == basename);

        let meta = match crate::fs::with(|fs| fs.metadata(&full)) {
            Ok(meta) => meta,
            Err(error) => return self.fail(format!("Couldn't read {full}: {error}"), full),
        };
        if meta.kind != NodeKind::File {
            return self.fail(format!("{full} is not a file"), full);
        }
        if meta.size > MAX_IMAGE_BYTES {
            return self.fail(format!("{basename} is larger than the 16 MiB image limit"), full);
        }
        let bytes = match crate::fs::with(|fs| fs.read_file(&full)) {
            Ok(bytes) => bytes,
            Err(error) => return self.fail(format!("Couldn't read {basename}: {error}"), full),
        };
        let decoded = match decode_image(&bytes) {
            Ok(decoded) => decoded,
            Err(reason) => return self.fail(format!("Couldn't display {basename}: {reason}"), full),
        };
        crate::log::info!("viewer", "decoded path={} image={}x{} bytes={}", full, decoded.1, decoded.2, bytes.len());
        self.jpeg = is_jpeg(&bytes);
        self.image_size = Some((decoded.1, decoded.2));
        self.image = Some(decoded.0);
        self.error = None;
        self.fit = true;
        self.zoom = 100;
        self.log_state();
    }

    fn open_pdf(&mut self, target: &str) {
        let full = match path::normalize("/", target) {
            Ok(path) => path,
            Err(_) => return self.fail(String::from("That isn't a valid path"), String::from(target)),
        };
        self.path = Some(full.clone());
        self.dir = path::split_parent(&full).map_or_else(|| String::from("/"), |(parent, _)| parent.to_string());
        self.entries.clear();
        self.index = None;
        self.image = None;
        self.image_size = None;
        self.jpeg = false;
        self.notice = None;
        self.pdf = None;
        self.pdf_render = None;
        self.pdf_warnings.clear();
        self.pdf_page = 0;
        self.pdf_scroll = 0;
        self.error = None;
        self.fit = true;
        self.zoom = 100;
        let basename = full.rsplit('/').next().unwrap_or(&full);
        let meta = match crate::fs::with(|fs| fs.metadata(&full)) {
            Ok(meta) => meta,
            Err(error) => return self.fail(format!("Couldn't read {full}: {error}"), full),
        };
        if meta.kind != NodeKind::File {
            return self.fail(format!("{full} is not a file"), full);
        }
        if meta.size > crate::apps::pdf::MAX_PDF_BYTES as u64 {
            return self.fail(format!("{basename} is larger than the 24 MiB PDF limit"), full);
        }
        let bytes = match crate::fs::with(|fs| fs.read_file(&full)) {
            Ok(bytes) => bytes,
            Err(error) => return self.fail(format!("Couldn't read {basename}: {error}"), full),
        };
        let document = match PdfDocument::open(&bytes) {
            Ok(document) => document,
            Err(reason) => return self.fail(format!("Couldn't open {basename}: {reason}"), full),
        };
        crate::log::info!("pdf", "opened path={} bytes={} pages={}", full, bytes.len(), document.page_count());
        self.pdf = Some(document);
        self.render_pdf();
        self.log_state();
    }

    fn fail(&mut self, message: String, path: String) {
        if self.kind == AppKind::PdfViewer {
            crate::log::info!("pdf", "error path={} reason={}", path, message);
        } else {
            crate::log::info!("viewer", "error path={} reason={}", path, message);
        }
        self.error = Some(message);
        self.image = None;
        self.image_size = None;
        self.jpeg = false;
        self.notice = None;
        self.pdf_render = None;
        self.last_state.clear();
    }

    fn current_path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    fn effective_zoom(&self) -> i32 {
        if self.kind == AppKind::PdfViewer {
            return round_i(self.pdf_scale() * 100.0);
        }
        let Some((width, _)) = self.image_size else { return self.zoom };
        if self.fit {
            let dest = self.destination();
            ((dest.w.max(1) as i64 * 100 / i64::from(width.max(1))).clamp(1, i64::from(MAX_ZOOM))) as i32
        } else {
            self.zoom
        }
    }

    fn fit_size(&self, area: Size) -> (i32, i32) {
        let Some((width, height)) = self.image_size else { return (1, 1) };
        let (width, height) = (i64::from(width.max(1)), i64::from(height.max(1)));
        let avail_w = i64::from(area.w.max(1));
        let avail_h = i64::from(area.h.max(1));
        // Fit by width only when the image is wider than the available area;
        // otherwise fit by height. Cross-products avoid floating point and keep
        // a square image inside a short viewport instead of overflowing it.
        if width * avail_h > height * avail_w {
            let w = avail_w;
            let h = (height * avail_w / width).max(1);
            (w as i32, h as i32)
        } else {
            let h = avail_h;
            let w = (width * avail_h / height).max(1);
            (w as i32, h as i32)
        }
    }

    fn destination(&self) -> Rect {
        let view = Layout::new(self.size).view;
        let area = Size::new((view.w - 2 * PAD).max(1), (view.h - 2 * PAD).max(1));
        let (w, h) = if self.fit {
            self.fit_size(area)
        } else {
            let Some((width, height)) = self.image_size else { return Rect::new(view.x, view.y, 1, 1) };
            ((i64::from(width) * i64::from(self.zoom) / 100).max(1) as i32, (i64::from(height) * i64::from(self.zoom) / 100).max(1) as i32)
        };
        Rect::new(view.x + (view.w - w) / 2, view.y + (view.h - h) / 2, w, h)
    }

    fn log_state(&mut self) {
        if self.kind == AppKind::PdfViewer {
            return self.log_pdf_state();
        }
        let Some((width, height)) = self.image_size else { return };
        let Some(path) = self.current_path() else { return };
        let dest = self.destination();
        let mode = if self.fit {
            "fit"
        } else if self.zoom == 100 {
            "actual"
        } else {
            "zoom"
        };
        let line = format!(
            "state path={} image={}x{} mode={} zoom={} dest={},{},{},{}",
            path,
            width,
            height,
            mode,
            self.effective_zoom(),
            dest.x,
            dest.y,
            dest.w,
            dest.h
        );
        if line != self.last_state {
            crate::log::info!("viewer", "{}", line);
            self.last_state = line;
        }
    }

    fn set_fit(&mut self) {
        self.fit = true;
        self.zoom = 100;
        if self.kind == AppKind::PdfViewer {
            self.render_pdf();
        }
        self.log_state();
    }

    fn set_actual(&mut self) {
        self.fit = false;
        self.zoom = 100;
        if self.kind == AppKind::PdfViewer {
            self.render_pdf();
        }
        self.log_state();
    }

    fn zoom_by(&mut self, direction: i32) {
        let base = self.effective_zoom().max(1);
        let percent = if direction > 0 { base * 125 / 100 } else { base * 80 / 100 };
        self.fit = false;
        self.zoom = if self.kind == AppKind::PdfViewer { percent.clamp(25, MAX_PDF_ZOOM) } else { percent.clamp(MIN_ZOOM, MAX_ZOOM) };
        if self.kind == AppKind::PdfViewer {
            self.render_pdf();
        }
        self.log_state();
    }

    fn navigate(&mut self, step: i32) {
        if self.entries.is_empty() {
            return;
        }
        let index = self.index.unwrap_or(0) as i32;
        let next = (index + step).rem_euclid(self.entries.len() as i32) as usize;
        let dir = self.dir.clone();
        let name = self.entries[next].clone();
        let path = path::join(&dir, &name);
        self.index = Some(next);
        self.open(&path);
    }

    fn activate(&mut self, target: Target) {
        match target {
            Target::Previous if self.kind == AppKind::PdfViewer => self.pdf_page(-1),
            Target::Next if self.kind == AppKind::PdfViewer => self.pdf_page(1),
            Target::Previous => self.navigate(-1),
            Target::Next => self.navigate(1),
            Target::Fit => self.set_fit(),
            Target::Actual => self.set_actual(),
            Target::ZoomOut => self.zoom_by(-1),
            Target::ZoomIn => self.zoom_by(1),
            Target::Wallpaper => self.set_wallpaper(),
        }
    }

    /// Hands the open picture to the kernel, which validates and copies it into
    /// the user's wallpaper slot before the desktop switches to it. The viewer
    /// never writes settings itself; it only asks for the one wallpaper change.
    fn set_wallpaper(&mut self) {
        let Some(path) = self.current_path().map(str::to_string) else { return };
        if !self.jpeg {
            self.notice = Some(String::from("Only JPEG pictures can be wallpaper"));
            crate::log::info!("viewer", "wallpaper refused path={} reason=not-jpeg", path);
            return;
        }
        match stoat_rt::set_wallpaper(&path) {
            Ok(revision) => {
                self.notice = Some(String::from("Wallpaper set"));
                crate::log::info!("viewer", "wallpaper set path={} revision={revision}", path);
            }
            Err(error) => {
                self.notice = Some(String::from("Couldn't set wallpaper"));
                crate::log::info!("viewer", "wallpaper failed path={} error={}", path, error.0);
            }
        }
    }

    fn key(&mut self, ev: KeyEvent) {
        if !ev.pressed {
            return;
        }
        if self.kind == AppKind::PdfViewer {
            match ev.key {
                Key::Left | Key::PageUp => self.pdf_page(-1),
                Key::Right | Key::PageDown => self.pdf_page(1),
                Key::Up => self.pdf_scroll_by(-48),
                Key::Down => self.pdf_scroll_by(48),
                Key::Home => self.pdf_page_to(0),
                Key::End => self.pdf_page_to(usize::MAX),
                Key::Digit0 => self.set_fit(),
                Key::Digit1 => self.set_actual(),
                Key::Equal | Key::KeypadPlus => self.zoom_by(1),
                Key::Minus | Key::KeypadMinus => self.zoom_by(-1),
                _ => {}
            }
            return;
        }
        match ev.key {
            Key::Left | Key::PageUp => self.navigate(-1),
            Key::Right | Key::PageDown => self.navigate(1),
            Key::Digit0 | Key::Home => self.set_fit(),
            Key::Digit1 => self.set_actual(),
            Key::Equal | Key::KeypadPlus => self.zoom_by(1),
            Key::Minus | Key::KeypadMinus => self.zoom_by(-1),
            _ => {}
        }
    }

    fn pointer(&mut self, ev: PointerEvent, ctx: &mut AppCtx) {
        let layout = Layout::new(self.size);
        let p = Point::new(ev.x, ev.y);
        match ev.kind {
            PointerKind::Move => self.hover = layout.target_at(p, self.kind != AppKind::PdfViewer),
            PointerKind::ButtonDown(Button::Left) => self.pressed = layout.target_at(p, self.kind != AppKind::PdfViewer),
            PointerKind::ButtonUp(Button::Left) => {
                if let Some(target) = self.pressed.take()
                    && layout.target_at(p, self.kind != AppKind::PdfViewer) == Some(target)
                {
                    self.activate(target);
                }
            }
            PointerKind::Scroll(notches) => {
                if notches != 0 {
                    if self.kind == AppKind::PdfViewer {
                        self.pdf_scroll_by(-notches * 48);
                    } else {
                        self.zoom_by(notches.signum());
                    }
                }
            }
            _ => return,
        }
        ctx.invalidate();
    }
}

impl ImageViewer {
    fn pdf_scale(&self) -> f32 {
        if !self.fit {
            return (self.zoom as f32 / 100.0).clamp(0.05, MAX_PDF_ZOOM as f32 / 100.0);
        }
        let view = Layout::new(self.size).view;
        let Some((width, height)) = self.pdf.as_ref().and_then(|pdf| pdf.page_size(self.pdf_page)) else { return 1.0 };
        let area_w = (view.w - 2 * PAD).max(1) as f32;
        let area_h = (view.h - 2 * PAD).max(1) as f32;
        let scale = (area_w / width.max(1.0)).min(area_h / height.max(1.0));
        scale.clamp(0.05, MAX_PDF_ZOOM as f32 / 100.0)
    }

    fn render_pdf(&mut self) {
        self.pdf_render = None;
        self.pdf_warnings.clear();
        let Some(path) = self.path.clone() else { return };
        let Some(pdf) = &self.pdf else { return };
        let page = self.pdf_page;
        let scale = self.pdf_scale();
        match pdf.render_page(page, scale) {
            Ok(rendered) => {
                let warnings = rendered.warnings;
                for warning in &warnings {
                    crate::log::info!("pdf", "warning page={} text={}", page + 1, warning);
                }
                let width = rendered.width;
                let height = rendered.height;
                self.pdf_render = Some(rendered.surface);
                self.pdf_warnings = warnings;
                self.error = None;
                crate::log::info!(
                    "pdf",
                    "rendered path={} page={} scale={} pixels={}x{}",
                    path,
                    page + 1,
                    round_i(scale * 100.0),
                    width,
                    height
                );
            }
            Err(reason) => {
                self.pdf_render = None;
                self.error = Some(reason.clone());
                crate::log::info!("pdf", "error path={} page={} reason={}", path, page + 1, reason);
            }
        }
        self.pdf_scroll = self.pdf_scroll.clamp(0, self.pdf_max_scroll());
    }

    fn pdf_page(&mut self, step: i32) {
        let Some(pdf) = &self.pdf else { return };
        if pdf.page_count() == 0 {
            return;
        }
        let next = (self.pdf_page as i32 + step).rem_euclid(pdf.page_count() as i32) as usize;
        self.pdf_page_to(next);
    }

    fn pdf_page_to(&mut self, page: usize) {
        let Some(pdf) = &self.pdf else { return };
        let page = page.min(pdf.page_count().saturating_sub(1));
        if page == self.pdf_page {
            return;
        }
        self.pdf_page = page;
        self.pdf_scroll = 0;
        self.render_pdf();
        self.log_state();
    }

    fn pdf_scroll_by(&mut self, delta: i32) {
        self.pdf_scroll = (self.pdf_scroll + delta).clamp(0, self.pdf_max_scroll());
        self.log_state();
    }

    fn pdf_max_scroll(&self) -> i32 {
        let view = Layout::new(self.size).view;
        self.pdf_render.as_ref().map_or(0, |surface| (surface.height() - view.h).max(0))
    }

    fn pdf_destination(&self) -> Rect {
        let view = Layout::new(self.size).view;
        let Some(surface) = &self.pdf_render else { return Rect::new(view.x, view.y, 1, 1) };
        let (w, h) = (surface.width(), surface.height());
        let x = view.x + (view.w - w).max(0) / 2;
        let y = if h <= view.h { view.y + (view.h - h) / 2 } else { view.y - self.pdf_scroll };
        Rect::new(x, y, w, h)
    }

    fn log_pdf_state(&mut self) {
        let Some(path) = self.current_path() else { return };
        let Some(pdf) = &self.pdf else { return };
        let dest = self.pdf_destination();
        let mode = if self.fit {
            "fit"
        } else if self.zoom == 100 {
            "actual"
        } else {
            "zoom"
        };
        let (width, height) = self.pdf_render.as_ref().map_or((0, 0), |surface| (surface.width(), surface.height()));
        let line = format!(
            "pdf: state path={} page={} pages={} mode={} zoom={} scale={} dest={},{},{},{} pixels={}x{} scroll={}",
            path,
            self.pdf_page + 1,
            pdf.page_count(),
            mode,
            self.effective_zoom(),
            round_i(self.pdf_scale() * 100.0),
            dest.x,
            dest.y,
            dest.w,
            dest.h,
            width,
            height,
            self.pdf_scroll
        );
        if line != self.last_state {
            crate::log::info!("pdf", "{}", line);
            self.last_state = line;
        }
    }
}

impl App for ImageViewer {
    fn kind(&self) -> AppKind {
        self.kind
    }

    fn title(&self) -> String {
        let name = self.path.as_deref().and_then(|path| path.rsplit('/').next());
        if self.kind == AppKind::PdfViewer {
            let name = name.unwrap_or("PDF Reader");
            return match &self.pdf {
                Some(pdf) => format!("{name} - {}/{} - PDF Reader", self.pdf_page + 1, pdf.page_count()),
                None if self.error.is_some() => format!("{name} - can't display"),
                None if self.path.is_some() => format!("{name} - PDF Reader"),
                None => String::from("PDF Reader"),
            };
        }
        let name = name.unwrap_or("Image Viewer");
        match self.image_size {
            Some((width, height)) => format!("{name} - {width}x{height}"),
            None if self.error.is_some() => format!("{name} - can't display"),
            None => String::from(name),
        }
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match *event {
            AppEvent::Key(ev) => self.key(ev),
            AppEvent::Pointer(ev) => self.pointer(ev, ctx),
            AppEvent::PointerLeft => self.hover = None,
            AppEvent::Resized(size) => {
                self.size = size;
                if self.kind == AppKind::PdfViewer && self.fit {
                    self.render_pdf();
                } else if self.kind == AppKind::PdfViewer {
                    self.pdf_scroll = self.pdf_scroll.clamp(0, self.pdf_max_scroll());
                }
                self.log_state();
            }
            _ => return,
        }
        ctx.invalidate();
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        self.size = canvas.size();
        self.log_state();
        let layout = Layout::new(self.size);
        canvas.clear(palette::surface());
        canvas.fill_rect(Rect::new(0, 0, self.size.w, TOOLBAR_H), palette::surface_raised());
        canvas.hline(0, TOOLBAR_H - 1, self.size.w, palette::border());

        let state = |target: Target| Interaction::new(self.hover == Some(target), self.pressed == Some(target));
        widgets::button(canvas, layout.previous, "Prev", ButtonKind::Normal, state(Target::Previous), ctx.theme);
        widgets::button(canvas, layout.next, "Next", ButtonKind::Normal, state(Target::Next), ctx.theme);
        widgets::button(canvas, layout.fit, "Fit", ButtonKind::Normal, state(Target::Fit), ctx.theme);
        widgets::button(canvas, layout.actual, "100%", ButtonKind::Normal, state(Target::Actual), ctx.theme);
        widgets::button(canvas, layout.zoom_out, "−", ButtonKind::Normal, state(Target::ZoomOut), ctx.theme);
        widgets::button(canvas, layout.zoom_in, "+", ButtonKind::Normal, state(Target::ZoomIn), ctx.theme);
        if self.kind != AppKind::PdfViewer {
            widgets::button(canvas, layout.wallpaper, "Set wallpaper", ButtonKind::Normal, state(Target::Wallpaper), ctx.theme);
        }

        canvas.fill_rect(layout.view, palette::surface_sunken());
        if let Some(error) = &self.error {
            let mut view = canvas.clipped(layout.view);
            let box_w = (self.size.w - 80).clamp(180, 560);
            let message_y = layout.view.y + layout.view.h / 2 - 18;
            view.draw_text_in(
                Fonts::BODY_MEDIUM,
                Rect::new((self.size.w - box_w) / 2, message_y, box_w, 24),
                Align::Center,
                error,
                palette::danger(),
            );
            view.draw_text_in(
                Fonts::SMALL,
                Rect::new((self.size.w - box_w) / 2, message_y + 26, box_w, 20),
                Align::Center,
                if self.kind == AppKind::PdfViewer {
                    "Open another document from Files."
                } else {
                    "Choose another picture with Previous or Next."
                },
                palette::text_dim(),
            );
        } else if let Some(image) = &self.image {
            let dest = self.destination();
            let mut view = canvas.clipped(layout.view);
            view.blit_image_scaled(image, dest);
            view.stroke_rect(dest.outset(1), 1, palette::border_strong());
        } else if self.kind == AppKind::PdfViewer {
            if let Some(page) = &self.pdf_render {
                let dest = self.pdf_destination();
                let mut view = canvas.clipped(layout.view);
                view.fill_rect(dest, Color::WHITE);
                view.blit_opaque(page, page.bounds(), dest.origin());
                view.stroke_rect(dest.outset(1), 1, palette::border_strong());
                if let Some(warning) = self.pdf_warnings.first() {
                    let strip = Rect::new(layout.view.x + PAD, layout.view.bottom() - 26, layout.view.w - 2 * PAD, 20);
                    view.fill_rect(strip, palette::surface_raised().with_alpha(230));
                    view.draw_text_in(Fonts::CAPTION, strip.inset(4), Align::Left, warning, palette::danger());
                }
            } else {
                widgets::empty_state(
                    canvas,
                    layout.view,
                    "No PDF open",
                    "Choose a PDF in Files, or launch the reader from the launcher.",
                    ctx.theme,
                );
            }
        } else {
            widgets::empty_state(canvas, layout.view, "No picture open", "Choose a PNG, JPEG or BMP in Files to view it here.", ctx.theme);
        }

        canvas.fill_rect(layout.status, palette::surface_raised());
        let mut status = if let Some(error) = &self.error {
            error.clone()
        } else if self.kind == AppKind::PdfViewer {
            match &self.pdf {
                Some(pdf) => format!(
                    "Page {} of {} · {} · {}% · {} × {} px{}",
                    self.pdf_page + 1,
                    pdf.page_count(),
                    if self.fit { "Fit" } else { "Zoom" },
                    self.effective_zoom(),
                    self.pdf_render.as_ref().map_or(0, |surface| surface.width()),
                    self.pdf_render.as_ref().map_or(0, |surface| surface.height()),
                    if self.pdf_warnings.is_empty() { "" } else { " · unsupported content reported" }
                ),
                None => String::from("No PDF open"),
            }
        } else if let Some((width, height)) = self.image_size {
            let zoom = self.effective_zoom();
            let position = self.index.map_or(0, |index| index + 1);
            format!(
                "{} · {width} × {height} · {} of {} pictures · {}%",
                if self.fit { "Fit" } else { "Zoom" },
                position,
                self.entries.len().max(1),
                zoom
            )
        } else {
            String::from("No picture open")
        };
        if let Some(note) = &self.notice {
            status.push_str(" · ");
            status.push_str(note);
        }
        canvas.draw_text_in(
            Fonts::SMALL,
            Rect::new(PAD, layout.status.y + 5, self.size.w - 2 * PAD, 18),
            Align::Left,
            &status,
            if self.error.is_some() { palette::danger() } else { palette::text_dim() },
        );
    }
}

/// True for the baseline JPEG stream the shared decoder accepts. The wallpaper
/// action checks this before asking the kernel, so a PNG or BMP gets an
/// immediate, explained refusal instead of an error from the other side.
fn is_jpeg(data: &[u8]) -> bool {
    data.starts_with(&[0xFF, 0xD8])
}

/// Decodes the small, deliberately supported image set. Both decoders enforce
/// their own allocation and dimension bounds before resizing a surface.
pub(crate) fn decode_image(data: &[u8]) -> Result<(Surface, u32, u32), String> {
    if data.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        let decoded = decode_png(data).map_err(String::from)?;
        return Ok((decoded.surface, decoded.width, decoded.height));
    }
    if data.starts_with(b"BM") {
        return decode_bmp(data);
    }
    if data.starts_with(&[0xFF, 0xD8]) {
        let decoded = decode_jpeg(data)?;
        return Ok((decoded.surface, decoded.width, decoded.height));
    }
    Err(String::from("unsupported image format; PNG, JPEG and BMP are supported"))
}

fn decode_bmp(data: &[u8]) -> Result<(Surface, u32, u32), String> {
    if data.len() < 54 || !data.starts_with(b"BM") {
        return Err(String::from("not a BMP image"));
    }
    let word = |at: usize| u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
    let short = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
    let offset = word(10) as usize;
    let header_size = word(14);
    let width = word(18) as i32;
    let raw_height = word(22) as i32;
    let planes = short(26);
    let bits = short(28);
    let compression = word(30);
    if header_size < 40 || width <= 0 || raw_height == 0 || planes != 1 || compression != 0 || !matches!(bits, 24 | 32) {
        return Err(String::from("unsupported BMP header"));
    }
    let height_i32 = raw_height.checked_abs().ok_or("invalid BMP height")?;
    let width_u32 = width as u32;
    let height_u32 = height_i32 as u32;
    if width_u32 == 0 || height_u32 == 0 || width_u32 > MAX_DIMENSION || height_u32 > MAX_DIMENSION || width_u32 * height_u32 > MAX_PIXELS {
        return Err(String::from("BMP dimensions are out of range"));
    }
    let stride = ((width_u32 * u32::from(bits) + 31) / 32) * 4;
    let needed = offset as u64 + u64::from(stride) * u64::from(height_u32);
    if offset < 54 || needed > data.len() as u64 {
        return Err(String::from("truncated BMP pixel data"));
    }
    let mut surface = Surface::try_new(width, height_i32).map_err(|_| String::from("out of memory decoding BMP"))?;
    let pixels = surface.pixels_mut();
    let top_down = raw_height < 0;
    let bytes_per_pixel = usize::from(bits / 8);
    for y in 0..height_u32 as usize {
        let source_y = if top_down { y } else { height_u32 as usize - 1 - y };
        let row = offset + source_y * stride as usize;
        for x in 0..width_u32 as usize {
            let at = row + x * bytes_per_pixel;
            let (b, g, r) = (data[at], data[at + 1], data[at + 2]);
            let a = if bits == 32 { data[at + 3] } else { 255 };
            pixels[y * width_u32 as usize + x] = (u32::from(a) << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
        }
    }
    Ok((surface, width_u32, height_u32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn bmp(width: u32, height: u32, pixels: &[[u8; 3]]) -> Vec<u8> {
        let stride = ((width * 3 + 3) / 4) * 4;
        let mut bytes = vec![0u8; 54 + (stride * height) as usize];
        bytes[0..2].copy_from_slice(b"BM");
        let file_len = bytes.len() as u32;
        bytes[2..6].copy_from_slice(&file_len.to_le_bytes());
        bytes[10..14].copy_from_slice(&54u32.to_le_bytes());
        bytes[14..18].copy_from_slice(&40u32.to_le_bytes());
        bytes[18..22].copy_from_slice(&width.to_le_bytes());
        bytes[22..26].copy_from_slice(&height.to_le_bytes());
        bytes[26..28].copy_from_slice(&1u16.to_le_bytes());
        bytes[28..30].copy_from_slice(&24u16.to_le_bytes());
        for y in 0..height as usize {
            for x in 0..width as usize {
                let [r, g, b] = pixels[(height as usize - 1 - y) * width as usize + x];
                let at = 54 + y * stride as usize + x * 3;
                bytes[at..at + 3].copy_from_slice(&[b, g, r]);
            }
        }
        bytes
    }

    #[test]
    fn bmp_pixels_and_bottom_up_rows_decode_exactly() {
        let image = decode_bmp(&bmp(2, 1, &[[255, 0, 0], [0, 0, 255]])).expect("decode");
        assert_eq!((image.1, image.2), (2, 1));
        assert_eq!(image.0.get(0, 0), Some(0xffff_0000));
        assert_eq!(image.0.get(1, 0), Some(0xff00_00ff));
    }

    #[test]
    fn wallpaper_button_is_hit_only_in_the_picture_mode() {
        let layout = Layout::new(Size::new(720, 480));
        let p = layout.wallpaper.centered(4, 4).origin();
        let inside = Point::new(p.x + 2, p.y + 2);
        assert_eq!(layout.target_at(inside, true), Some(Target::Wallpaper));
        assert_eq!(layout.target_at(inside, false), None, "the PDF viewer has no wallpaper action");
        assert_eq!(layout.target_at(layout.zoom_in.centered(4, 4).origin(), true), Some(Target::ZoomIn));
    }

    #[test]
    fn a_jpeg_is_recognised_and_decodes_to_its_real_size() {
        assert!(is_jpeg(&[0xFF, 0xD8, 0xFF, 0xE0]));
        assert!(!is_jpeg(&[0x89, b'P', b'N', b'G']));
        let photo = include_bytes!("../../../stoat-gfx/testdata/photo.jpg");
        assert!(is_jpeg(photo));
        let (_, width, height) = decode_image(photo).expect("the viewer decodes the wallpaper test photo");
        assert_eq!((width, height), (32, 24));
    }

    #[test]
    fn corrupt_bmp_is_rejected_without_panicking() {
        let mut bytes = bmp(1, 1, &[[0, 0, 0]]);
        bytes.truncate(56);
        assert!(decode_bmp(&bytes).is_err());
        assert!(decode_image(b"not an image").is_err());
    }
}
