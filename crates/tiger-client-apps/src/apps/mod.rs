//! Shared application contract for the userspace event loop.
use crate::{
    desktop::settings::Settings,
    ui::{cursor::CursorKind, theme::Theme},
};
use alloc::{boxed::Box, string::String, vec::Vec};
use tiger_gfx::{
    canvas::Canvas,
    geom::{Point, Size},
};
use tiger_input::{KeyEvent, PointerEvent};

#[path = "../../../../kernel/src/apps/about.rs"]
pub mod about;
#[path = "../../../../kernel/src/apps/files.rs"]
pub mod files;
#[path = "../../../../kernel/src/apps/notes.rs"]
pub mod notes;
pub mod processes;
#[path = "../../../../kernel/src/apps/settings.rs"]
pub mod settings;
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
}
impl AppKind {
    pub const ALL: [Self; 6] = [Self::Terminal, Self::Files, Self::Notes, Self::Settings, Self::About, Self::Status];
    pub fn name(self) -> &'static str {
        match self {
            Self::Terminal => "Tiger Terminal",
            Self::Files => "Tiger Files",
            Self::Notes => "Tiger Notes",
            Self::Settings => "Tiger Settings",
            Self::About => "Tiger About",
            Self::Status => "Tiger Processes",
        }
    }
    pub fn default_size(self) -> Size {
        match self {
            Self::Terminal => Size::new(760, 440),
            Self::Files => Size::new(780, 480),
            Self::Notes => Size::new(640, 440),
            Self::Settings => Size::new(700, 500),
            Self::About => Size::new(560, 470),
            Self::Status => Size::new(800, 470),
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
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum AppEvent {
    Key(KeyEvent),
    Pointer(PointerEvent),
    PointerLeft,
    FocusChanged(bool),
    Tick,
    Resized(Size),
}
#[derive(Clone, Debug)]
pub enum Request {
    Open { kind: AppKind, arg: Option<String> },
    CloseWindow,
    Shutdown,
    Reboot,
}
pub struct AppCtx<'a> {
    pub now_ms: u64,
    pub settings: &'a mut Settings,
    requests: Vec<Request>,
    redraw: bool,
}
impl<'a> AppCtx<'a> {
    pub fn new(now_ms: u64, settings: &'a mut Settings) -> Self {
        Self { now_ms, settings, requests: Vec::new(), redraw: false }
    }
    pub fn invalidate(&mut self) {
        self.redraw = true;
    }
    pub fn request(&mut self, request: Request) {
        self.requests.push(request);
    }
    pub fn open(&mut self, kind: AppKind, arg: Option<&str>) {
        self.request(Request::Open { kind, arg: arg.map(String::from) });
    }
    pub(crate) fn finish(self) -> (Vec<Request>, bool) {
        (self.requests, self.redraw)
    }
}
pub struct PaintCtx<'a> {
    pub theme: &'a Theme,
    pub settings: &'a Settings,
    pub focused: bool,
}
pub trait App {
    fn kind(&self) -> AppKind;
    fn title(&self) -> String {
        String::from(self.kind().name())
    }
    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx);
    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx);
    fn tick_interval_ms(&self) -> Option<u64> {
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
    use tiger_input::{Key, Modifiers};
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
        let mut surface = tiger_gfx::canvas::Surface::new(360, 220);
        notes.paint(&mut surface.canvas(), &PaintCtx { theme: &settings.theme(), settings: &settings, focused: true });
        assert!(surface.pixels().iter().any(|pixel| *pixel != 0));
    }
}
