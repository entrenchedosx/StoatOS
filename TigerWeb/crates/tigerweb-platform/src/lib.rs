//! # tigerweb-platform
//!
//! Platform boundaries for TigerWeb.
//!
//! The engine never talks to the host OS directly. It uses the traits in this
//! crate, with host implementations gated behind `cfg` so TigerOS can provide
//! its own:
//!
//! | Capability | Trait | Host adapter |
//! |------------|-------|--------------|
//! | Time/timers | [`Clock`] | [`SystemClock`] |
//! | Filesystem | [`FileSystem`] | [`HostFileSystem`] |
//! | Graphics | [`GraphicsDevice`] | supplied by the application |
//! | Input | [`InputSource`] | supplied by the application |
//! | Task execution | [`TaskSpawner`] | [`ThreadSpawner`] |
//!
//! Networking is abstracted in `tigerweb-net` by its `Transport` trait; that
//! trait is the integration point for a TigerOS TCP/TLS stack.

use std::fmt;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tigerweb_url::Url;

/// Platform failures, explicit and typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlatformError {
    NotFound,
    PermissionDenied,
    TooLarge { limit: usize, observed: usize },
    InvalidPath(String),
    Unsupported(String),
    Io(String),
    TaskSpawn(String),
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlatformError::NotFound => write!(f, "file not found"),
            PlatformError::PermissionDenied => write!(f, "permission denied"),
            PlatformError::TooLarge { limit, observed } => {
                write!(f, "file is {observed} bytes, limit is {limit}")
            }
            PlatformError::InvalidPath(detail) => write!(f, "invalid path: {detail}"),
            PlatformError::Unsupported(detail) => write!(f, "unsupported: {detail}"),
            PlatformError::Io(detail) => write!(f, "I/O error: {detail}"),
            PlatformError::TaskSpawn(detail) => write!(f, "cannot spawn task: {detail}"),
        }
    }
}

impl std::error::Error for PlatformError {}

/// Monotonic time and sleeping.
pub trait Clock: Send + Sync {
    fn monotonic_millis(&self) -> u64;
    fn sleep(&self, duration: Duration);
}

/// Host clock based on `Instant`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn monotonic_millis(&self) -> u64 {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let start = START.get_or_init(Instant::now);
        start.elapsed().as_millis().min(u64::MAX as u128) as u64
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration.min(Duration::from_secs(30)));
    }
}

/// A read-only view of files. TigerOS will implement this over its VFS.
pub trait FileSystem: Send + Sync {
    fn read(&self, path: &Path, max_bytes: usize) -> Result<Vec<u8>, PlatformError>;
}

/// Host filesystem adapter with optional sandbox root.
///
/// When sandboxed, paths are canonicalised and must remain inside the root;
/// `..` traversal and symlink escapes are rejected.
pub struct HostFileSystem {
    root: Option<PathBuf>,
}

impl HostFileSystem {
    /// Unrestricted host filesystem (only for the development browser).
    pub fn new() -> Self {
        HostFileSystem { root: None }
    }

    /// Restrict reads to `root`.
    pub fn sandboxed(root: impl Into<PathBuf>) -> Result<Self, PlatformError> {
        let root = root.into();
        let canonical = std::fs::canonicalize(&root)
            .map_err(|err| PlatformError::InvalidPath(format!("cannot canonicalise {}: {err}", root.display())))?;
        Ok(HostFileSystem { root: Some(canonical) })
    }

    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }
}

impl Default for HostFileSystem {
    fn default() -> Self {
        HostFileSystem::new()
    }
}

impl FileSystem for HostFileSystem {
    fn read(&self, path: &Path, max_bytes: usize) -> Result<Vec<u8>, PlatformError> {
        if self.root.is_some() && path.components().any(|component| matches!(component, Component::ParentDir)) {
            return Err(PlatformError::PermissionDenied);
        }
        let resolved = match &self.root {
            Some(root) => {
                let candidate = if path.is_absolute() { path.to_path_buf() } else { root.join(path) };
                let canonical = std::fs::canonicalize(&candidate).map_err(map_io_error)?;
                if !canonical.starts_with(root) {
                    return Err(PlatformError::PermissionDenied);
                }
                canonical
            }
            None => path.to_path_buf(),
        };

        let metadata = std::fs::metadata(&resolved).map_err(map_io_error)?;
        let length = metadata.len() as usize;
        if length > max_bytes {
            return Err(PlatformError::TooLarge { limit: max_bytes, observed: length });
        }
        let mut file = std::fs::File::open(&resolved).map_err(map_io_error)?;
        let mut buffer = Vec::with_capacity(length.min(max_bytes));
        Read::take(&mut file, max_bytes as u64 + 1).read_to_end(&mut buffer).map_err(map_io_error)?;
        if buffer.len() > max_bytes {
            return Err(PlatformError::TooLarge { limit: max_bytes, observed: buffer.len() });
        }
        Ok(buffer)
    }
}

fn map_io_error(err: std::io::Error) -> PlatformError {
    match err.kind() {
        std::io::ErrorKind::NotFound => PlatformError::NotFound,
        std::io::ErrorKind::PermissionDenied => PlatformError::PermissionDenied,
        _ => PlatformError::Io(err.to_string()),
    }
}

/// Convert a `file:` URL to a host path.
///
/// This is host-specific by design: TigerOS will map file URLs through its own
/// VFS instead of calling this function.
pub fn file_url_to_path(url: &Url) -> Result<PathBuf, PlatformError> {
    let path = url.file_path_string().map_err(|err| PlatformError::InvalidPath(err.to_string()))?;

    #[cfg(windows)]
    {
        let stripped = if path.len() >= 3 && path.starts_with('/') && path.as_bytes()[1].is_ascii_alphabetic() && path.as_bytes()[2] == b':'
        {
            &path[1..]
        } else {
            path.as_str()
        };
        Ok(PathBuf::from(stripped.replace('/', "\\")))
    }
    #[cfg(not(windows))]
    {
        Ok(PathBuf::from(path))
    }
}

/// A portable framebuffer target (RGBA8, row-major).
pub trait GraphicsDevice {
    fn size(&self) -> (u32, u32);
    /// Present one full frame of RGBA8 pixels.
    fn present_rgba(&mut self, width: u32, height: u32, pixels: &[u8]) -> Result<(), PlatformError>;
}

/// Named keys delivered by the windowing layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Character(char),
    Enter,
    Backspace,
    Delete,
    Tab,
    Escape,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
}

/// Modifier state for an input event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
}

/// Input events consumed by the application loop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputEvent {
    KeyDown { key: Key, modifiers: Modifiers },
    KeyUp { key: Key },
    MouseMove { x: f32, y: f32 },
    MouseDown { x: f32, y: f32, button: u8 },
    MouseUp { x: f32, y: f32, button: u8 },
    MouseWheel { delta_y: f32 },
    Resize { width: u32, height: u32 },
    Close,
}

/// Input provider; the desktop app uses minifb directly and maps its events to
/// these variants.
pub trait InputSource {
    fn poll(&mut self, out: &mut Vec<InputEvent>);
}

/// Cooperative task execution.
pub trait TaskSpawner: Send + Sync {
    fn spawn(&self, task: Box<dyn FnOnce() + Send>) -> Result<(), PlatformError>;
}

/// Host task spawner using one thread per task.
#[derive(Clone, Copy, Debug, Default)]
pub struct ThreadSpawner;

impl TaskSpawner for ThreadSpawner {
    fn spawn(&self, task: Box<dyn FnOnce() + Send>) -> Result<(), PlatformError> {
        std::thread::Builder::new()
            .name("tigerweb-task".to_string())
            .spawn(task)
            .map(|_| ())
            .map_err(|err| PlatformError::TaskSpawn(err.to_string()))
    }
}

/// Capabilities a target must provide before the native browser can run.
///
/// This is a checklist for TigerOS, not a claim that any of it exists today.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TargetCapabilities {
    pub monotonic_clock: bool,
    pub sleep: bool,
    pub readable_filesystem: bool,
    pub tcp_sockets: bool,
    pub dns_resolution: bool,
    pub tls_client_with_roots: bool,
    pub linear_framebuffer_rgba: bool,
    pub keyboard_input: bool,
    pub mouse_input: bool,
    pub heap_allocator: bool,
    pub threads_or_tasks: bool,
}

/// The minimum capability set for the milestone browser on TigerOS.
pub fn required_tigeros_capabilities() -> TargetCapabilities {
    TargetCapabilities {
        monotonic_clock: true,
        sleep: true,
        readable_filesystem: true,
        tcp_sockets: true,
        dns_resolution: true,
        tls_client_with_roots: true,
        linear_framebuffer_rgba: true,
        keyboard_input: true,
        mouse_input: true,
        heap_allocator: true,
        threads_or_tasks: true,
    }
}

/// Set once a shutdown or quit request is observed; useful for host loops.
#[derive(Debug, Default)]
pub struct ShutdownFlag(AtomicBool);

impl Clone for ShutdownFlag {
    fn clone(&self) -> Self {
        ShutdownFlag(AtomicBool::new(self.0.load(Ordering::SeqCst)))
    }
}

impl ShutdownFlag {
    pub fn request(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_requested(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_file_urls_to_paths() {
        let url = Url::parse("file:///C:/pages/index.html").unwrap();
        let path = file_url_to_path(&url).unwrap();
        #[cfg(windows)]
        assert_eq!(path, PathBuf::from("C:\\pages\\index.html"));
        #[cfg(not(windows))]
        assert_eq!(path, PathBuf::from("/C:/pages/index.html"));

        let unix = Url::parse("file:///home/user/page.html").unwrap();
        let unix_path = file_url_to_path(&unix).unwrap();
        #[cfg(not(windows))]
        assert_eq!(unix_path, PathBuf::from("/home/user/page.html"));
        #[cfg(windows)]
        assert_eq!(unix_path, PathBuf::from("\\home\\user\\page.html"));
    }

    #[test]
    fn rejects_remote_file_hosts() {
        let url = Url::parse("file://remote.example/x").unwrap();
        assert!(file_url_to_path(&url).is_err());
    }

    #[test]
    fn clock_is_monotonic() {
        let clock = SystemClock;
        let first = clock.monotonic_millis();
        clock.sleep(Duration::from_millis(2));
        let second = clock.monotonic_millis();
        assert!(second >= first);
    }

    #[test]
    fn required_capabilities_cover_the_browser() {
        let caps = required_tigeros_capabilities();
        assert!(caps.tcp_sockets && caps.tls_client_with_roots);
        assert!(caps.linear_framebuffer_rgba && caps.keyboard_input);
    }

    #[test]
    fn spawner_runs_tasks() {
        let (sender, receiver) = std::sync::mpsc::channel();
        ThreadSpawner
            .spawn(Box::new(move || {
                let _ = sender.send(42);
            }))
            .unwrap();
        assert_eq!(receiver.recv_timeout(Duration::from_secs(2)).unwrap(), 42);
    }
}
