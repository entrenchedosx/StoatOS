//! Applications.
//!
//! Files, Notes and Terminal execute as separate Ring 3 programs by default.
//! [`remote::RemoteApp`] forwards input and composites validated copies of user
//! pixels. The [`App`] interface also supports the explicit legacy desktop and
//! trusted secondary applications awaiting migration.

pub mod about;
/// The in-kernel browser exists only for the `legacy-desktop` fallback. The
/// product desktop always launches the Ring 3 `stoat-browser`, so compiling
/// this engine into the product kernel wasted boot-ELF space and pushed the
/// 128 MiB Limine payload over its budget.
#[cfg(feature = "legacy-desktop")]
pub mod browser;
pub mod calculator;
pub mod code_host;
pub mod external;
pub mod files;
pub mod help;
pub mod installer;
pub mod notes;
#[cfg(feature = "installer-target")]
#[path = "os_installer_live.rs"]
pub mod os_installer;
pub mod remote;
#[cfg(feature = "security-edition")]
pub mod security_tools;
pub mod settings;
#[cfg(feature = "legacy-desktop")]
pub mod status;
pub mod terminal;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_input::{KeyEvent, PointerEvent};

use crate::desktop::settings::Settings;
use crate::ui::cursor::CursorKind;
use crate::ui::icons::AppIcon;
use crate::ui::theme::Theme;

/// The built-in applications.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
    /// A Ring 3 client that is not one of the desktop's built-in applications.
    /// Its stable protocol index is 11; it is deliberately absent from `ALL`,
    /// so no launcher or desktop icon can create it, and the window manager
    /// uses the client's title instead of a built-in application name.
    External,
    /// A raster image decoded and displayed by the Ring 3 Image Viewer. It is a
    /// launcher entry (the empty window explains how to open a picture) and the
    /// association target for `.png`, `.jpg`, `.jpeg` and `.bmp` files.
    ImageViewer,
    /// The unprivileged everyday spreadsheet editor. It is a launcher entry
    /// and the association target for `.csv` files.
    Sheet,
    /// The PDF reader, hosted by the unprivileged `stoat-image` executable. It
    /// is a launcher entry and the association target for `.pdf` files.
    PdfViewer,
    /// The installed security collection. Kernel-hosted like the OS installer
    /// because it reads the application registry and starts registered
    /// executables; it grants no privilege and the tools run in Ring 3. Only the
    /// Security edition kernel compiles it.
    #[cfg(feature = "security-edition")]
    SecurityTools,
    /// Trusted kernel-hosted OS installer. It is deliberately not a Ring 3
    /// client: block writes are never exposed as a general userspace capability.
    /// It exists only in the installer live medium; product and installed
    /// kernels must not carry its code or write path.
    #[cfg(feature = "installer-target")]
    OsInstaller,
}

impl AppKind {
    #[cfg(feature = "installer-target")]
    pub const ALL: [AppKind; 15] = [
        AppKind::Terminal,
        AppKind::Files,
        AppKind::Notes,
        AppKind::Settings,
        AppKind::About,
        AppKind::Status,
        AppKind::Browser,
        AppKind::Installer,
        AppKind::Calculator,
        AppKind::Help,
        AppKind::Code,
        AppKind::Sheet,
        AppKind::ImageViewer,
        AppKind::PdfViewer,
        AppKind::OsInstaller,
    ];
    #[cfg(all(feature = "security-edition", not(feature = "installer-target")))]
    pub const ALL: [AppKind; 15] = [
        AppKind::Terminal,
        AppKind::Files,
        AppKind::Notes,
        AppKind::Settings,
        AppKind::About,
        AppKind::Status,
        AppKind::Browser,
        AppKind::Installer,
        AppKind::Calculator,
        AppKind::Help,
        AppKind::Code,
        AppKind::Sheet,
        AppKind::ImageViewer,
        AppKind::PdfViewer,
        AppKind::SecurityTools,
    ];
    #[cfg(not(any(feature = "installer-target", feature = "security-edition")))]
    pub const ALL: [AppKind; 14] = [
        AppKind::Terminal,
        AppKind::Files,
        AppKind::Notes,
        AppKind::Settings,
        AppKind::About,
        AppKind::Status,
        AppKind::Browser,
        AppKind::Installer,
        AppKind::Calculator,
        AppKind::Help,
        AppKind::Code,
        AppKind::Sheet,
        AppKind::ImageViewer,
        AppKind::PdfViewer,
    ];
    /// The applications that get a desktop icon: every built-in except the
    /// installer, which is opened by Files and the launcher. (Eight icons also
    /// would not fit in the icon column.)
    pub const DESKTOP: [AppKind; 7] =
        [AppKind::Terminal, AppKind::Files, AppKind::Notes, AppKind::Settings, AppKind::About, AppKind::Status, AppKind::Browser];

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
            Self::External => "Application",
            Self::ImageViewer => "Image Viewer",
            Self::Sheet => "StoatSheet",
            Self::PdfViewer => "PDF Reader",
            #[cfg(feature = "security-edition")]
            Self::SecurityTools => "Security Tools",
            #[cfg(feature = "installer-target")]
            Self::OsInstaller => "Install StoatOS",
        }
    }

    /// The name under a desktop icon, which has less room than a window title.
    pub fn desktop_label(self) -> &'static str {
        match self {
            Self::About => "System Info",
            other => other.name(),
        }
    }

    /// Name of the Ring 3 executable in `/bin` that implements the application.
    pub fn executable(self) -> &'static str {
        match self {
            Self::Terminal => "stoat-terminal",
            Self::Files => "stoat-files",
            Self::Notes => "stoat-notes",
            Self::Settings => "stoat-settings",
            Self::About => "stoat-about",
            Self::Status => "stoat-processes",
            Self::Browser => "stoat-browser",
            Self::Installer => "stoat-installer",
            Self::Calculator => "stoat-calculator",
            Self::Help => "stoat-help",
            Self::Code => "stoat-code",
            // Never spawned: a Ring 3 client owns its own GUID window.
            Self::External => "",
            Self::ImageViewer => "stoat-image",
            // StoatSheet shares the Notes executable to keep one copy of the
            // Ring 3 application runtime in the boot image; the `sheet:`
            // launch argument selects its window and editor.
            Self::Sheet => "stoat-notes",
            Self::PdfViewer => "stoat-image",
            // Never spawned: the window is hosted by the kernel.
            #[cfg(feature = "security-edition")]
            Self::SecurityTools => "stoat-security-tools",
            // Never spawned: `wm::open` keeps the OS installer in the kernel.
            #[cfg(feature = "installer-target")]
            Self::OsInstaller => "stoat-os-installer",
        }
    }

    /// The signed package that may supply this application when the boot image
    /// does not carry its executable.
    ///
    /// `None` means the application is part of the boot image's contract: a
    /// product image carries its ELF in `/bin` and there is no other source for
    /// it. A `Some` id lets the same launcher entry, desktop icons and file
    /// associations run an application that was installed into persistent
    /// storage instead, so adding an application does not necessarily add bytes
    /// to the constrained boot module.
    pub fn package_id(self) -> Option<&'static str> {
        match self {
            // Code is install-on-demand; Browser is provisioned from the disk
            // on first boot. Both keep their launcher row and desktop icon when
            // the product image omits their `/bin` executable.
            Self::Browser => Some("stoat-browser"),
            Self::Code => Some("stoatcode"),
            Self::Help => Some("stoat-help"),
            Self::Calculator => Some("stoat-calculator"),
            Self::About => Some("stoat-about"),
            _ => None,
        }
    }

    /// What to tell the user when neither the boot image nor an installed
    /// package can supply this application. It names the package, because the
    /// remedy is an install, not a bug report.
    pub fn not_installed_message(self) -> &'static str {
        match self {
            Self::Browser => "Browser isn't installed. Install the Browser package from Apps.",
            Self::Code => "Code isn't installed. Install the Code package from Apps.",
            Self::Help => "Help isn't installed. Install the Help package from Apps.",
            Self::Calculator => "Calculator isn't installed. Install the Calculator package from Apps.",
            Self::About => "About isn't installed. Install the About package from Apps.",
            _ => "application executable missing",
        }
    }

    /// One-line description for the launcher.
    pub fn description(self) -> &'static str {
        match self {
            Self::Terminal => "Run commands",
            Self::Files => "Browse files and folders",
            Self::Notes => "Write and edit text",
            Self::Settings => "Appearance, desktop and mouse",
            Self::About => "Version, memory and storage",
            Self::Status => "See and end running programs",
            Self::Browser => "Browse the web",
            Self::Installer => "Install and remove applications",
            Self::Calculator => "Basic calculator",
            Self::Help => "Shortcuts and how-to guides",
            Self::Code => "Write, build and run C programs",
            Self::External => "Application",
            Self::ImageViewer => "View pictures",
            Self::Sheet => "Edit spreadsheets",
            Self::PdfViewer => "Read PDF documents",
            #[cfg(feature = "security-edition")]
            Self::SecurityTools => "Analysis tools for files",
            #[cfg(feature = "installer-target")]
            Self::OsInstaller => "Run the StoatOS installer",
        }
    }

    pub fn icon(self) -> AppIcon {
        match self {
            Self::Terminal => AppIcon::Terminal,
            Self::Files => AppIcon::Files,
            Self::Notes => AppIcon::Notes,
            Self::Settings => AppIcon::Settings,
            Self::About => AppIcon::About,
            Self::Status => AppIcon::Processes,
            Self::Browser => AppIcon::Browser,
            Self::Installer => AppIcon::Package,
            Self::Calculator => AppIcon::Calculator,
            Self::Help => AppIcon::Help,
            Self::Code => AppIcon::Code,
            Self::External => AppIcon::Package,
            Self::ImageViewer => AppIcon::Image,
            Self::Sheet => AppIcon::Sheet,
            Self::PdfViewer => AppIcon::Pdf,
            #[cfg(feature = "security-edition")]
            Self::SecurityTools => AppIcon::Security,
            #[cfg(feature = "installer-target")]
            Self::OsInstaller => AppIcon::Package,
        }
    }

    /// Client-area size a new window starts with.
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
            Self::External => Size::new(640, 480),
            Self::ImageViewer => Size::new(900, 640),
            Self::Sheet => Size::new(920, 620),
            Self::PdfViewer => Size::new(900, 660),
            #[cfg(feature = "security-edition")]
            Self::SecurityTools => Size::new(760, 480),
            #[cfg(feature = "installer-target")]
            Self::OsInstaller => Size::new(760, 560),
        }
    }

    /// Smallest client area the application lays out sensibly in.
    pub fn min_size(self) -> Size {
        match self {
            Self::Terminal => Size::new(360, 200),
            // The tab strip and the mount sidebar need room for four Places
            // rows plus the kernel-reported file systems; below this size the
            // sidebar would overlap the status bar.
            Self::Files => Size::new(560, 420),
            Self::Notes => Size::new(360, 220),
            Self::Settings => Size::new(560, 560),
            Self::About => Size::new(480, 380),
            Self::Status => Size::new(460, 260),
            Self::Browser => Size::new(520, 360),
            Self::Installer => Size::new(520, 380),
            Self::Calculator => Size::new(280, 380),
            Self::Help => Size::new(560, 380),
            Self::Code => Size::new(560, 360),
            Self::External => Size::new(320, 240),
            Self::ImageViewer => Size::new(360, 280),
            Self::Sheet => Size::new(560, 360),
            Self::PdfViewer => Size::new(360, 300),
            #[cfg(feature = "security-edition")]
            Self::SecurityTools => Size::new(560, 360),
            #[cfg(feature = "installer-target")]
            Self::OsInstaller => Size::new(620, 480),
        }
    }

    /// Creates a fresh instance, optionally opened on `arg` (e.g. a file path).
    pub fn create(self, arg: Option<&str>) -> Box<dyn App> {
        match self {
            Self::Terminal => Box::new(terminal::Terminal::new()),
            Self::Files => Box::new(files::Files::new(arg)),
            Self::Notes => Box::new(notes::Notes::new(arg)),
            Self::Settings => Box::new(settings::SettingsApp::new()),
            Self::About => Box::new(about::About::new()),
            Self::Status => {
                #[cfg(feature = "legacy-desktop")]
                {
                    Box::new(status::Status::new())
                }
                #[cfg(not(feature = "legacy-desktop"))]
                {
                    // `Wm::open` launches stoat-processes in Ring 3.
                    unreachable!("the product launches stoat-processes in Ring 3")
                }
            }
            Self::Browser => {
                #[cfg(feature = "legacy-desktop")]
                {
                    Box::new(browser::Browser::new(arg))
                }
                #[cfg(not(feature = "legacy-desktop"))]
                {
                    // `Wm::open` launches the Ring 3 executable instead of
                    // calling this fallback in a product build.
                    unreachable!("the product launches stoat-browser in Ring 3")
                }
            }
            Self::Installer => Box::new(installer::Installer::new(arg)),
            Self::Calculator => Box::new(calculator::Calculator::new(arg)),
            Self::Help => Box::new(help::Help::new(arg)),
            Self::Code => Box::new(code_host::CodeHost::new()),
            Self::External => Box::new(external::ExternalHost::new()),
            Self::ImageViewer => unreachable!("the product launches stoat-image in Ring 3"),
            Self::Sheet => unreachable!("the product launches StoatSheet in Ring 3"),
            Self::PdfViewer => unreachable!("the product launches the PDF reader in Ring 3"),
            #[cfg(feature = "security-edition")]
            Self::SecurityTools => Box::new(security_tools::SecurityTools::new()),
            #[cfg(feature = "installer-target")]
            Self::OsInstaller => Box::new(os_installer::OsInstaller::new()),
        }
    }
}

impl AppKind {
    /// Maps the stable GUI protocol identity to a kernel application kind.
    /// `External` is deliberately not in `ALL`; identities added outside the
    /// original eleven-slot wire order (ImageViewer, Sheet and PDF Reader) are
    /// also handled explicitly so their values remain stable.
    pub fn from_client_kind(kind: u32) -> Option<Self> {
        match kind {
            stoat_protocol::app_kind::EXTERNAL => Some(Self::External),
            stoat_protocol::app_kind::IMAGE_VIEWER => Some(Self::ImageViewer),
            stoat_protocol::app_kind::SHEET => Some(Self::Sheet),
            stoat_protocol::app_kind::PDF_VIEWER => Some(Self::PdfViewer),
            _ => Self::ALL.get(kind as usize).copied(),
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

/// An event delivered to an application.
#[derive(Clone, Copy, Debug)]
pub enum AppEvent {
    Key(KeyEvent),
    /// Pointer event with coordinates local to the client area.
    Pointer(PointerEvent),
    /// The pointer left the window.
    PointerLeft,
    FocusChanged(bool),
    /// Periodic timer, at the interval the app asked for via [`App::tick_interval_ms`].
    Tick,
    /// The client area changed size.
    Resized(Size),
    /// Cross-window drag lifecycle. Coordinates are local to the destination
    /// client; the kernel-owned payload is read through [`AppCtx::drag_payload`].
    Drag {
        phase: DragPhase,
        x: i32,
        y: i32,
        copy: bool,
    },
}

/// Something an application asks the desktop to do on its behalf.
#[derive(Clone, Debug)]
pub enum Request {
    Open {
        kind: AppKind,
        arg: Option<String>,
    },
    /// Start a signed installed package by id, for an association declared by
    /// a package with no fixed `AppKind`. The kernel checks LAUNCH at the
    /// syscall boundary; the package receives no capabilities.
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

/// Builds a package-launch request from a validated id and optional path.
pub(crate) fn package_request(id: &str, arg: Option<&str>) -> Request {
    Request::OpenPackage { id: String::from(id), arg: arg.map(String::from) }
}

/// Services available to an application while it handles an event.
pub struct AppCtx<'a> {
    pub now_ms: u64,
    pub settings: &'a mut Settings,
    requests: Vec<Request>,
    redraw: bool,
    damage: Option<Rect>,
}

impl<'a> AppCtx<'a> {
    pub fn new(now_ms: u64, settings: &'a mut Settings) -> Self {
        Self { now_ms, settings, requests: Vec::new(), redraw: false, damage: None }
    }

    /// The compatibility desktop has no isolated GUI handle; these operations
    /// fall back to the in-process file manager clipboard and drag code.
    pub fn begin_file_drag(&mut self, _paths: &[String], _copy: bool) -> bool {
        false
    }
    pub fn drag_payload(&self) -> Option<(bool, Vec<String>)> {
        crate::clipboard::get_files().map(|(cut, paths)| (!cut, paths))
    }

    /// Asks for the whole client area to be repainted.
    pub fn invalidate(&mut self) {
        self.redraw = true;
        self.damage = None;
    }

    /// Asks for one client-local rectangle to be repainted. A later full
    /// invalidation wins; otherwise the window repaints only this rectangle,
    /// including through the retained compositor path.
    pub fn invalidate_rect(&mut self, rect: Rect) {
        if self.redraw {
            return;
        }
        let rect = rect.intersection(&Rect::new(0, 0, i32::MAX, i32::MAX));
        if rect.is_empty() {
            return;
        }
        self.damage = Some(match self.damage {
            Some(damage) => damage.union(&rect),
            None => rect,
        });
    }

    /// Queues a request for the desktop.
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
    /// launcher uses. The package runs with no capabilities.
    pub fn open_package(&mut self, id: &str, arg: Option<&str>) {
        self.request(package_request(id, arg));
    }

    pub(crate) fn finish(self) -> (Vec<Request>, bool, Option<Rect>) {
        (self.requests, self.redraw, self.damage)
    }
}

/// Read-only state for painting.
pub struct PaintCtx<'a> {
    pub theme: &'a Theme,
    pub settings: &'a Settings,
    pub focused: bool,
    /// Monotonic timestamp for time-based paint effects (tooltip delays).
    pub now_ms: u64,
}

/// A window's application.
pub trait App {
    fn kind(&self) -> AppKind;

    /// GUI handle of an isolated client window, if this app proxies one. The
    /// window manager uses it to close the frame as soon as its surface is
    /// destroyed, without waiting for the next client tick.
    fn gui_handle(&self) -> Option<u64> {
        None
    }

    /// Title shown in the window's title bar and the taskbar.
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

    /// Request an orderly close. Returning false keeps the native window alive
    /// while an isolated client handles CLOSE or reaches its bounded deadline.
    fn request_close(&mut self, _now_ms: u64) -> bool {
        true
    }

    /// Background service ticks are needed for remote-client exit cleanup even
    /// while its window is minimized. Trusted applications retain idle behavior.
    fn background_ticks(&self) -> bool {
        false
    }

    /// Isolated clients can supply the union of their copied surface damage.
    /// None means a full client repaint for ordinary trusted applications.
    fn take_paint_damage(&mut self) -> Option<Rect> {
        None
    }

    /// Paints the client area. `canvas` is local to the client area.
    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx);

    /// If `Some`, [`AppEvent::Tick`] is delivered at roughly this interval.
    fn tick_interval_ms(&self) -> Option<u64> {
        None
    }

    /// When the app will next produce an animation frame, in uptime
    /// milliseconds. The shell uses this to stay awake to the deadline when
    /// the virtual timer alone would deliver the wake too late.
    fn frame_deadline_ms(&self) -> Option<u64> {
        None
    }

    /// Cursor shape for a pointer at `p` (client-local).
    fn cursor_at(&self, _p: Point) -> CursorKind {
        CursorKind::Arrow
    }
}
