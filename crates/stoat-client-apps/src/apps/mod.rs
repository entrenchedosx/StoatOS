//! Shared application contract for the userspace event loop.
use crate::{
    desktop::settings::Settings,
    ui::{cursor::CursorKind, theme::Theme},
};
use alloc::{boxed::Box, string::String, vec::Vec};
use stoat_gfx::{
    canvas::Canvas,
    geom::{Point, Rect, Size},
};
use stoat_input::{KeyEvent, PointerEvent};

#[path = "../../../../kernel/src/apps/about.rs"]
pub mod about;
pub mod archive;
#[path = "../../../../kernel/src/apps/browser/mod.rs"]
pub mod browser;
#[path = "../../../../kernel/src/apps/calculator.rs"]
pub mod calculator;
#[path = "../../../../kernel/src/apps/files.rs"]
pub mod files;
#[path = "../../../../kernel/src/apps/help.rs"]
pub mod help;
pub mod image_viewer;
#[path = "../../../../kernel/src/apps/installer.rs"]
pub mod installer;
pub mod jpeg;
#[path = "../../../../kernel/src/apps/notes.rs"]
pub mod notes;
pub mod pdf;
pub mod processes;
#[path = "../../../../kernel/src/apps/settings.rs"]
pub mod settings;
pub mod sheet;
pub mod stoat_code;
#[path = "../../../../kernel/src/apps/terminal/mod.rs"]
pub mod terminal;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum AppKind {
    Terminal,
    Files,
    Notes,
    Settings,
    About,
    Status,
    Browser,
    Installer,
    Calculator,
    Help,
    Code,
    /// The image viewer, launched empty from the launcher or with a path from
    /// Files/the Terminal. Its value is the stable wire identity shared with
    /// the kernel (12); EXTERNAL (11) remains reserved for arbitrary Ring 3
    /// clients.
    ImageViewer = 12,
    /// The everyday spreadsheet editor. It is a launcher application and the
    /// Files association target for `.csv` files (wire identity 13).
    Sheet = 13,
    /// The PDF reader. It shares the unprivileged `stoat-image` executable
    /// with the Image Viewer, keeping one copy of the application runtime in
    /// the boot image. Its stable wire identity is 14.
    PdfViewer = 14,
}
impl AppKind {
    pub const ALL: [Self; 14] = [
        Self::Terminal,
        Self::Files,
        Self::Notes,
        Self::Settings,
        Self::About,
        Self::Status,
        Self::Browser,
        Self::Installer,
        Self::Calculator,
        Self::Help,
        Self::Code,
        Self::Sheet,
        Self::ImageViewer,
        Self::PdfViewer,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::Files => "Files",
            Self::Notes => "Notes",
            Self::Settings => "Settings",
            Self::About => "System Information",
            Self::Status => "Processes",
            Self::Browser => "Browser",
            Self::Installer => "Apps",
            Self::Calculator => "Calculator",
            Self::Help => "Help",
            Self::Code => "Code",
            Self::ImageViewer => "Image Viewer",
            Self::Sheet => "StoatSheet",
            Self::PdfViewer => "PDF Reader",
        }
    }
    /// The signed package that may supply this application when the boot
    /// image does not carry its executable. Kept in step with the kernel's
    /// table so the shared Files source routes a declared association through
    /// the same stable launcher identity in both environments.
    pub fn package_id(self) -> Option<&'static str> {
        match self {
            Self::Code => Some("stoatcode"),
            Self::Help => Some("stoat-help"),
            Self::Calculator => Some("stoat-calculator"),
            Self::About => Some("stoat-about"),
            _ => None,
        }
    }

    pub fn default_size(self) -> Size {
        match self {
            Self::Terminal => Size::new(760, 440),
            Self::Files => Size::new(780, 480),
            Self::Notes => Size::new(640, 440),
            Self::Settings => Size::new(700, 600),
            Self::About => Size::new(560, 500),
            Self::Status => Size::new(800, 470),
            Self::Browser => Size::new(980, 640),
            Self::Installer => Size::new(640, 460),
            Self::Calculator => Size::new(330, 470),
            Self::Help => Size::new(860, 520),
            Self::Code => Size::new(960, 620),
            Self::ImageViewer => Size::new(900, 640),
            Self::Sheet => Size::new(920, 620),
            Self::PdfViewer => Size::new(900, 660),
        }
    }
    pub fn create(self, arg: Option<&str>) -> Box<dyn App> {
        match self {
            Self::Terminal => Box::new(terminal::Terminal::new()),
            Self::Files => Box::new(files::Files::new(arg)),
            Self::Notes => Box::new(notes::Notes::new(arg)),
            Self::Settings => Box::new(settings::SettingsApp::new()),
            Self::About => Box::new(about::About::new()),
            Self::Status => Box::new(processes::Processes::new()),
            Self::Browser => Box::new(browser::Browser::new(arg)),
            Self::Installer => Box::new(installer::Installer::new(arg)),
            Self::Calculator => Box::new(calculator::Calculator::new(arg)),
            Self::Help => Box::new(help::Help::new(arg)),
            Self::Code => Box::new(stoat_code::StoatCode::new(arg)),
            Self::ImageViewer => Box::new(image_viewer::ImageViewer::new(arg)),
            Self::Sheet => Box::new(sheet::Sheet::new(arg)),
            Self::PdfViewer => Box::new(image_viewer::ImageViewer::new_pdf(arg)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragPhase {
    Enter,
    Over,
    Leave,
    Drop,
    End,
    Cancel,
}

#[derive(Clone, Copy, Debug)]
pub enum AppEvent {
    Key(KeyEvent),
    Pointer(PointerEvent),
    PointerLeft,
    FocusChanged(bool),
    Tick,
    Resized(Size),
    /// A cross-window drag lifecycle event. Destination coordinates are local
    /// to this client area; the payload is read through [`AppCtx::drag_payload`].
    Drag {
        phase: DragPhase,
        x: i32,
        y: i32,
        copy: bool,
    },
}
#[derive(Clone, Debug)]
pub enum Request {
    Open {
        kind: AppKind,
        arg: Option<String>,
    },
    /// Start a signed installed package by id, for an association declared by
    /// a package that has no fixed `AppKind`. The kernel checks the caller's
    /// LAUNCH capability; the launched package receives none.
    OpenPackage {
        id: String,
        arg: Option<String>,
    },
    CloseWindow,
    Shutdown,
    Reboot,
    /// A desktop notification (title, message).
    Notify {
        title: String,
        message: String,
    },
}
pub struct AppCtx<'a> {
    pub now_ms: u64,
    pub settings: &'a mut Settings,
    window: usize,
    requests: Vec<Request>,
    redraw: bool,
    /// The part of the window that changed since the last present. `None`
    /// means the whole window must be presented.
    damage: Option<Rect>,
}
impl<'a> AppCtx<'a> {
    pub fn new(now_ms: u64, settings: &'a mut Settings) -> Self {
        Self { now_ms, settings, window: 0, requests: Vec::new(), redraw: false, damage: None }
    }
    /// The runner binds the process's GUI handle so the app can start and
    /// cancel cross-window drags without ever seeing a kernel pointer.
    pub fn with_window(now_ms: u64, settings: &'a mut Settings, window: usize) -> Self {
        Self { now_ms, settings, window, requests: Vec::new(), redraw: false, damage: None }
    }
    pub fn invalidate(&mut self) {
        self.redraw = true;
        self.damage = None;
    }
    /// Asks for a redraw but tells the compositor only `rect` changed, so a
    /// blink or a caret move does not recompose the whole window.
    pub fn invalidate_rect(&mut self, rect: Rect) {
        self.redraw = true;
        self.damage = Some(match self.damage {
            Some(existing) => existing.union(&rect),
            None => rect,
        });
    }
    pub fn request(&mut self, request: Request) {
        self.requests.push(request);
    }
    /// Posts a short desktop notification for something the user may not be
    /// looking at: a failure, or the end of a long task. The desktop limits and
    /// merges repeats, but callers should still use it sparingly.
    pub fn notify(&mut self, title: &str, message: &str) {
        self.request(Request::Notify { title: String::from(title), message: String::from(message) });
    }
    pub fn open(&mut self, kind: AppKind, arg: Option<&str>) {
        self.request(Request::Open { kind, arg: arg.map(String::from) });
    }
    /// Starts an installed package through the same validated path the
    /// launcher uses. This is only for associations declared by signed
    /// packages; the package runs with no capabilities.
    pub fn open_package(&mut self, id: &str, arg: Option<&str>) {
        self.request(Request::OpenPackage { id: String::from(id), arg: arg.map(String::from) });
    }
    /// Stores a typed file list on the central clipboard. The kernel copies the
    /// encoded payload, so it outlives this process and every later paste
    /// revalidates each path.
    pub fn set_file_clipboard(&mut self, cut: bool, paths: &[String]) -> bool {
        crate::clipboard::set_files(cut, paths)
    }
    pub fn file_clipboard(&self) -> Option<(bool, Vec<String>)> {
        crate::clipboard::get_files()
    }
    /// Hands a drag to the desktop. The kernel validates and copies the paths;
    /// after this succeeds the source window no longer receives pointer moves
    /// for the gesture, so the returned bool decides whether to retain a local
    /// (same-window) drag fallback.
    pub fn begin_file_drag(&mut self, paths: &[String], copy: bool) -> bool {
        self.window != 0 && crate::drag::begin(self.window, paths, copy)
    }
    pub fn drag_payload(&self) -> Option<(bool, Vec<String>)> {
        (self.window != 0).then(|| crate::drag::payload(self.window)).flatten()
    }
    pub fn cancel_file_drag(&mut self) {
        if self.window != 0 {
            crate::drag::cancel(self.window);
        }
    }
    pub(crate) fn finish(self) -> (Vec<Request>, bool, Option<Rect>) {
        (self.requests, self.redraw, self.damage)
    }
}
pub struct PaintCtx<'a> {
    pub theme: &'a Theme,
    pub settings: &'a Settings,
    pub focused: bool,
    pub now_ms: u64,
}
pub trait App {
    fn kind(&self) -> AppKind;
    fn title(&self) -> String {
        String::from(self.kind().name())
    }
    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx);
    /// A notification the application wants shown for something that just
    /// happened (a failed save, a failed file operation). Taken after every
    /// event by whoever dispatches it, so the application never needs to carry
    /// a notification channel through its internals.
    fn take_notice(&mut self) -> Option<(String, String)> {
        None
    }
    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx);
    fn tick_interval_ms(&self) -> Option<u64> {
        None
    }
    /// When the app will next produce an animation frame, in uptime
    /// milliseconds. The shell uses this to stay awake to the deadline when
    /// the virtual timer alone would deliver the wake too late.
    fn frame_deadline_ms(&self) -> Option<u64> {
        None
    }
    fn request_close(&mut self, _now_ms: u64) -> bool {
        true
    }
    fn background_ticks(&self) -> bool {
        false
    }
    fn cursor_at(&self, _p: Point) -> CursorKind {
        CursorKind::Arrow
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stoat_input::{Key, Modifiers};
    fn key(key: Key, character: Option<char>) -> AppEvent {
        AppEvent::Key(KeyEvent { key, character, pressed: true, repeat: false, modifiers: Modifiers::empty() })
    }
    #[test]
    fn dirty_notes_close_can_cancel_then_discard_without_exiting_desktop() {
        let mut notes = notes::Notes::new(None);
        let mut settings = Settings::default();
        assert!(notes.request_close(0));
        notes.on_event(&key(Key::A, Some('a')), &mut AppCtx::new(0, &mut settings));
        assert!(notes.title().contains("Untitled"));
        assert!(!notes.request_close(1));
        let mut ctx = AppCtx::new(2, &mut settings);
        notes.on_event(&key(Key::Escape, None), &mut ctx);
        assert!(ctx.finish().0.is_empty());
        assert!(!notes.request_close(3));
        let mut ctx = AppCtx::new(4, &mut settings);
        notes.on_event(&key(Key::D, Some('d')), &mut ctx);
        assert!(matches!(ctx.finish().0.as_slice(), [Request::CloseWindow]));
        assert!(notes.request_close(5));
    }
    #[test]
    fn dirty_notes_modal_paints_and_clips_at_small_client_size() {
        let mut notes = notes::Notes::new(None);
        let mut settings = Settings::default();
        notes.on_event(&key(Key::A, Some('é')), &mut AppCtx::new(0, &mut settings));
        assert!(!notes.request_close(1));
        let mut surface = stoat_gfx::canvas::Surface::new(360, 220);
        notes.paint(&mut surface.canvas(), &PaintCtx { theme: &settings.theme(), settings: &settings, focused: true, now_ms: 0 });
        assert!(surface.pixels().iter().any(|pixel| *pixel != 0));
    }
}
