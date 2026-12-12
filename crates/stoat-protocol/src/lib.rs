//! Versioned, allocation-free wire types shared by the kernel and Ring 3 clients.
//! No wire field is a Rust enum, pointer, reference or boolean.
#![no_std]

use stoat_input::{Button, Buttons, Key, KeyEvent, Modifiers, PointerEvent, PointerKind};

pub const GUI_VERSION: u32 = 1;
pub const TITLE_CAPACITY: usize = 96;
pub const MIN_WIDTH: u32 = 64;
pub const MIN_HEIGHT: u32 = 64;
pub const MAX_WIDTH: u32 = 1920;
pub const MAX_HEIGHT: u32 = 1080;
pub const MAX_WINDOWS: usize = 4;
pub const MAX_TRANSFER_BYTES: usize = 256 * 1024;
pub const MAX_FILE_IO: usize = 64 * 1024;
pub const ARGB8888: u32 = 1;
pub const FILE: u32 = 0;
pub const DIRECTORY: u32 = 1;

/// Process-local memory snapshot. Heap bytes count live ALLOC page ranges,
/// including allocator arenas; private frames also include image, stacks, TLS
/// and page tables, but exclude shared window surfaces. These are committed
/// pages, not an allocator's requested/live object byte count.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryInfo {
    pub heap_bytes: u64,
    pub private_frames: u64,
    pub allocations: u64,
    pub heap_limit_bytes: u64,
}

pub const MEMORY_INFO_BYTES: usize = 32;

impl MemoryInfo {
    pub fn to_bytes(&self) -> [u8; MEMORY_INFO_BYTES] {
        let mut bytes = [0; MEMORY_INFO_BYTES];
        for (index, value) in [self.heap_bytes, self.private_frames, self.allocations, self.heap_limit_bytes].into_iter().enumerate() {
            bytes[index * 8..index * 8 + 8].copy_from_slice(&value.to_le_bytes());
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8; MEMORY_INFO_BYTES]) -> Self {
        let word = |index: usize| u64::from_le_bytes(bytes[index * 8..index * 8 + 8].try_into().unwrap());
        Self { heap_bytes: word(0), private_frames: word(1), allocations: word(2), heap_limit_bytes: word(3) }
    }
}

pub mod abi;

pub mod app_kind {
    pub const TERMINAL: u32 = 0;
    pub const FILES: u32 = 1;
    pub const NOTES: u32 = 2;
    pub const SETTINGS: u32 = 3;
    pub const ABOUT: u32 = 4;
    pub const PROCESSES: u32 = 5;
    pub const BROWSER: u32 = 6;
    pub const INSTALLER: u32 = 7;
    pub const CALCULATOR: u32 = 8;
    pub const HELP: u32 = 9;
    pub const CODE: u32 = 10;
    /// Stable identity for an ordinary Ring 3 client application. It is not in
    /// the kernel's launcher list; it only tells the window manager to use the
    /// client's own title rather than a built-in application label.
    pub const EXTERNAL: u32 = 11;
    /// The Image Viewer. It is launched by the Files association and by the
    /// Terminal's `image` command; it is not a launcher entry because it needs
    /// a file argument. Keeping the value after EXTERNAL preserves the stable
    /// identity of arbitrary Ring 3 clients.
    pub const IMAGE_VIEWER: u32 = 12;
    /// StoatSheet is a launcher application that also opens `.csv` paths from
    /// the shared file association. Its identity is outside the launcher-list
    /// indices so adding it cannot shift any existing client's stable value.
    pub const SHEET: u32 = 13;
    /// The PDF reader, hosted by the same Ring 3 executable as the Image
    /// Viewer. It is outside the launcher-list indices for the same reason.
    pub const PDF_VIEWER: u32 = 14;
}

/// Privileges of a process, fixed by the kernel when it is created.
///
/// Identity never confers privilege: a program cannot gain a capability by
/// choosing a window kind or an executable name. The desktop grants the set
/// below to the applications it launches itself; every process started with
/// SPAWN begins with none, whatever its parent holds.
pub mod caps {
    use super::app_kind;

    /// Terminate processes the caller did not start.
    pub const KILL_ANY: u32 = 1 << 0;
    /// Request shutdown or reboot.
    pub const POWER: u32 = 1 << 1;
    /// Change desktop settings.
    pub const SETTINGS: u32 = 1 << 2;
    /// Ask the shell to open applications.
    pub const LAUNCH: u32 = 1 << 3;
    /// Make a picture the desktop wallpaper (ABI 1.23). The kernel validates
    /// and copies the file; the app never writes settings directly.
    pub const WALLPAPER: u32 = 1 << 4;
    pub const ALL: u32 = KILL_ANY | POWER | SETTINGS | LAUNCH | WALLPAPER;

    /// Capabilities the desktop grants to the application it launches as `kind`.
    pub const fn for_app(kind: u32) -> u32 {
        match kind {
            app_kind::TERMINAL => KILL_ANY | POWER | LAUNCH,
            app_kind::FILES => LAUNCH,
            app_kind::SETTINGS => SETTINGS,
            app_kind::PROCESSES => KILL_ANY,
            // The Image Viewer's Set wallpaper action submits a picture the
            // person already opened; it cannot change any other setting.
            app_kind::IMAGE_VIEWER => WALLPAPER,
            // Stoat Code starts the compiler and the built program with the
            // ordinary SPAWNV call, which needs no capability.
            app_kind::CODE => 0,
            _ => 0,
        }
    }
}

pub mod event_kind {
    pub const KEY: u32 = 1;
    pub const POINTER: u32 = 2;
    pub const FOCUS: u32 = 3;
    pub const RESIZE: u32 = 4;
    pub const CLOSE: u32 = 5;
    pub const POINTER_LEFT: u32 = 6;
    pub const OVERFLOW: u32 = 7;
    /// Desktop settings changed; clients re-read them with SETTINGS_GET.
    pub const SETTINGS: u32 = 8;
    /// A cross-window drag entered this window; `a`/`b` are client-local.
    pub const DRAG_ENTER: u32 = 9;
    pub const DRAG_OVER: u32 = 10;
    pub const DRAG_LEAVE: u32 = 11;
    /// The source released over this window; read the payload with DRAG_GET.
    pub const DROP: u32 = 12;
    /// The drag finished successfully and this window is the source.
    pub const DRAG_END: u32 = 13;
    /// The drag was cancelled, rejected or its source disappeared.
    pub const DRAG_CANCEL: u32 = 14;
}

/// A file-list clipboard and drag payload shared by the desktop and clients.
/// It is deliberately line oriented and versioned so malformed or foreign
/// clipboard text is rejected rather than interpreted as paths.
pub const FILE_TRANSFER_PREFIX: &str = "STOAT-FILES/1\n";
const LEGACY_FILE_TRANSFER_PREFIX: &str = "TIGER-FILES/1\n";
pub const MAX_FILE_TRANSFER_BYTES: usize = 64 * 1024;
pub const MAX_FILE_PATHS: usize = 128;
pub const MAX_FILE_PATH_BYTES: usize = 2048;
pub const TRANSFER_MOVE: u32 = 0;
pub const TRANSFER_COPY: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileTransferError {
    Prefix,
    Operation,
    Count,
    TooLarge,
    TooMany,
    Path,
    Empty,
}

/// A validated, borrowed file-transfer payload.
#[derive(Clone, Copy, Debug)]
pub struct FileTransfer<'a> {
    operation: u32,
    paths: &'a str,
    count: usize,
}

impl<'a> FileTransfer<'a> {
    pub fn operation(self) -> u32 {
        self.operation
    }
    pub fn copy(self) -> bool {
        self.operation == TRANSFER_COPY
    }
    pub fn len(self) -> usize {
        self.count
    }
    pub fn is_empty(self) -> bool {
        self.count == 0
    }
    /// The validated absolute paths, one per line.
    pub fn paths(self) -> FilePaths<'a> {
        FilePaths { rest: self.paths }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FilePaths<'a> {
    rest: &'a str,
}
impl<'a> Iterator for FilePaths<'a> {
    type Item = &'a str;
    fn next(&mut self) -> Option<Self::Item> {
        let (path, rest) = self.rest.split_once('\n')?;
        self.rest = rest;
        Some(path)
    }
}

/// Paths must be absolute, non-empty, free of controls and `.`/`..`
/// components. The VFS performs the final capability and existence checks at
/// paste/drop time; this rejects traversal and ambiguous encodings early.
pub fn valid_transfer_path(path: &str) -> bool {
    if path.len() < 2
        || path.len() > MAX_FILE_PATH_BYTES
        || !path.starts_with('/')
        || path.ends_with('/')
        || path.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f)
    {
        return false;
    }
    path[1..].split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

pub fn parse_file_transfer(text: &str) -> Result<FileTransfer<'_>, FileTransferError> {
    if text.len() > MAX_FILE_TRANSFER_BYTES {
        return Err(FileTransferError::TooLarge);
    }
    let rest = text
        .strip_prefix(FILE_TRANSFER_PREFIX)
        .or_else(|| text.strip_prefix(LEGACY_FILE_TRANSFER_PREFIX))
        .ok_or(FileTransferError::Prefix)?;
    let (operation, paths) = rest.split_once('\n').ok_or(FileTransferError::Count)?;
    let operation = match operation {
        "move" => TRANSFER_MOVE,
        "copy" => TRANSFER_COPY,
        _ => return Err(FileTransferError::Operation),
    };
    let mut count = 0usize;
    let mut lines = FilePaths { rest: paths };
    for path in &mut lines {
        count += 1;
        if count > MAX_FILE_PATHS {
            return Err(FileTransferError::TooMany);
        }
        if !valid_transfer_path(path) {
            return Err(FileTransferError::Path);
        }
    }
    if count == 0 {
        return Err(FileTransferError::Empty);
    }
    Ok(FileTransfer { operation, paths, count })
}

/// The validated cross-window drag phase delivered to an application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DragEvent {
    pub kind: u32,
    pub x: i32,
    pub y: i32,
    pub copy: bool,
}

/// Namespace alias used by the kernel, clipboard and drag clients. Keeping the
/// wire constants at the crate root makes them available to allocation-free
/// users that cannot import a module with owned helpers.
pub mod file_transfer {
    pub use super::{
        FILE_TRANSFER_PREFIX, FilePaths, FileTransfer, FileTransferError, MAX_FILE_PATH_BYTES, MAX_FILE_PATHS, MAX_FILE_TRANSFER_BYTES,
        TRANSFER_COPY, TRANSFER_MOVE, parse_file_transfer, valid_transfer_path,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValidationError {
    Dimensions,
    Flags,
    Title,
    Format,
    Bounds,
    Stride,
    Length,
    Address,
}

pub const fn valid_dimensions(width: u32, height: u32) -> bool {
    width >= MIN_WIDTH && width <= MAX_WIDTH && height >= MIN_HEIGHT && height <= MAX_HEIGHT
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreateSpec {
    pub width: u32,
    pub height: u32,
    /// Application identity from app_kind. The kernel associates ownership with
    /// the calling PID; this field does not grant access to another process.
    pub kind: u32,
    /// Reserved in GUI v1; must be zero.
    pub flags: u32,
    /// UTF-8 title, terminated by zero. The remaining bytes must also be zero.
    pub title: [u8; TITLE_CAPACITY],
}
impl Default for CreateSpec {
    fn default() -> Self {
        Self { width: MIN_WIDTH, height: MIN_HEIGHT, kind: 0, flags: 0, title: [0; TITLE_CAPACITY] }
    }
}

impl CreateSpec {
    pub fn new(width: u32, height: u32, kind: u32, title: &str) -> Result<Self, ValidationError> {
        let mut out = Self { width, height, kind, flags: 0, title: [0; TITLE_CAPACITY] };
        if title.len() >= TITLE_CAPACITY || title.as_bytes().contains(&0) {
            return Err(ValidationError::Title);
        }
        out.title[..title.len()].copy_from_slice(title.as_bytes());
        out.validate()?;
        Ok(out)
    }
    pub fn title(&self) -> Result<&str, ValidationError> {
        let end = self.title.iter().position(|&b| b == 0).ok_or(ValidationError::Title)?;
        if self.title[end..].iter().any(|&b| b != 0) {
            return Err(ValidationError::Title);
        }
        core::str::from_utf8(&self.title[..end]).map_err(|_| ValidationError::Title)
    }
    pub fn validate(&self) -> Result<(), ValidationError> {
        if !valid_dimensions(self.width, self.height) {
            return Err(ValidationError::Dimensions);
        }
        if self.flags != 0 {
            return Err(ValidationError::Flags);
        }
        self.title().map(|_| ())
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PresentSpec {
    /// Destination rectangle in client-area coordinates.
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    /// Source row stride in pixels, not bytes.
    pub stride: u32,
    pub format: u32,
    pub pixels: u64,
    pub byte_len: u64,
}

impl PresentSpec {
    /// Check geometry and arithmetic before validating the actual user mapping.
    /// Returns the exact readable source span, including inter-row padding.
    pub fn validate(&self, width: u32, height: u32) -> Result<usize, ValidationError> {
        if self.format != ARGB8888 {
            return Err(ValidationError::Format);
        }
        if self.w == 0 || self.h == 0 {
            return Err(ValidationError::Dimensions);
        }
        if self.x.checked_add(self.w).filter(|&x| x <= width).is_none() || self.y.checked_add(self.h).filter(|&y| y <= height).is_none() {
            return Err(ValidationError::Bounds);
        }
        if self.stride < self.w {
            return Err(ValidationError::Stride);
        }
        let needed = u64::from(self.h - 1)
            .checked_mul(u64::from(self.stride))
            .and_then(|n| n.checked_add(u64::from(self.w)))
            .and_then(|n| n.checked_mul(4))
            .ok_or(ValidationError::Length)?;
        if needed > MAX_TRANSFER_BYTES as u64 || self.byte_len < needed || self.byte_len > MAX_TRANSFER_BYTES as u64 {
            return Err(ValidationError::Length);
        }
        if self.pixels == 0 || self.pixels & 3 != 0 || self.pixels.checked_add(needed).is_none() {
            return Err(ValidationError::Address);
        }
        Ok(needed as usize)
    }
}

/// Buffers in a shared-memory surface (front and back).
pub const SURFACE_BUFFERS: u32 = 2;
pub const SURFACE_INFO_BYTES: usize = 32;
pub const SURFACE_PRESENT_BYTES: usize = 24;
/// `SurfacePresent::flags` bit: the client redraws every pixel each frame, so
/// the kernel need not copy the damaged area into the buffer being retired.
pub const PRESENT_FULL_REDRAW: u32 = 1;
/// Result of a shared present against a mapping that predates a resize: the
/// present was ignored and the client should map the surface again.
pub const SURFACE_STALE: i64 = 2;

/// Reply to `SURFACE_MAP`: where the shared buffers are and which one to draw into.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SurfaceInfo {
    /// User address of buffer 0; buffer `n` starts `n * buffer_bytes` later.
    pub addr: u64,
    pub width: u32,
    pub height: u32,
    /// Row stride in pixels.
    pub stride: u32,
    pub buffers: u32,
    /// Buffer the client may draw into now.
    pub back: u32,
    pub buffer_bytes: u32,
}

impl SurfaceInfo {
    pub fn to_bytes(&self) -> [u8; SURFACE_INFO_BYTES] {
        let mut out = [0u8; SURFACE_INFO_BYTES];
        out[0..8].copy_from_slice(&self.addr.to_le_bytes());
        for (n, value) in [self.width, self.height, self.stride, self.buffers, self.back, self.buffer_bytes].into_iter().enumerate() {
            out[8 + n * 4..12 + n * 4].copy_from_slice(&value.to_le_bytes());
        }
        out
    }

    pub fn from_bytes(bytes: &[u8; SURFACE_INFO_BYTES]) -> Self {
        let word = |n: usize| u32::from_le_bytes(bytes[8 + n * 4..12 + n * 4].try_into().unwrap());
        Self {
            addr: u64::from_le_bytes(bytes[0..8].try_into().unwrap()),
            width: word(0),
            height: word(1),
            stride: word(2),
            buffers: word(3),
            back: word(4),
            buffer_bytes: word(5),
        }
    }

    /// Whether the reply describes buffers a client can safely index: the
    /// stride covers a row and the buffers hold every row.
    pub fn is_consistent(&self) -> bool {
        self.buffers == SURFACE_BUFFERS
            && self.back < self.buffers
            && valid_dimensions(self.width, self.height)
            && self.stride == self.width
            && u64::from(self.stride) * u64::from(self.height) * 4 <= u64::from(self.buffer_bytes)
            && self.addr != 0
            && self.addr & 4095 == 0
    }
}

/// Argument of `SURFACE_PRESENT`: the finished buffer and the area that changed.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SurfacePresent {
    pub buffer: u32,
    pub flags: u32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl SurfacePresent {
    pub fn to_bytes(&self) -> [u8; SURFACE_PRESENT_BYTES] {
        let mut out = [0u8; SURFACE_PRESENT_BYTES];
        for (n, value) in [self.buffer, self.flags, self.x, self.y, self.w, self.h].into_iter().enumerate() {
            out[n * 4..n * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        out
    }

    pub fn from_bytes(bytes: &[u8; SURFACE_PRESENT_BYTES]) -> Self {
        let word = |n: usize| u32::from_le_bytes(bytes[n * 4..n * 4 + 4].try_into().unwrap());
        Self { buffer: word(0), flags: word(1), x: word(2), y: word(3), w: word(4), h: word(5) }
    }

    /// Checks everything that does not need the window: known flags, a real
    /// buffer, a non-empty rectangle inside `width` x `height`, with every sum
    /// checked for overflow.
    pub fn validate(&self, width: u32, height: u32) -> Result<(), ValidationError> {
        if self.flags & !PRESENT_FULL_REDRAW != 0 {
            return Err(ValidationError::Flags);
        }
        if self.buffer >= SURFACE_BUFFERS {
            return Err(ValidationError::Address);
        }
        if self.w == 0 || self.h == 0 {
            return Err(ValidationError::Dimensions);
        }
        if self.x.checked_add(self.w).is_none_or(|end| end > width) || self.y.checked_add(self.h).is_none_or(|end| end > height) {
            return Err(ValidationError::Bounds);
        }
        Ok(())
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Event {
    pub kind: u32,
    pub flags: u32,
    pub a: i32,
    pub b: i32,
    pub c: i32,
    pub d: i32,
    pub text: u32,
    pub reserved: u32,
}

impl Event {
    pub fn key(event: KeyEvent) -> Self {
        Self {
            kind: event_kind::KEY,
            flags: u32::from(event.pressed) | (u32::from(event.repeat) << 1),
            a: event.key as i32,
            b: modifier_bits(event.modifiers) as i32,
            text: event.character.map_or(0, u32::from),
            ..Self::default()
        }
    }
    pub fn decode_key(self) -> Option<KeyEvent> {
        if self.kind != event_kind::KEY || self.reserved != 0 || self.flags & !3 != 0 || self.b & !63 != 0 {
            return None;
        }
        let key = *KEYS.get(usize::try_from(self.a).ok()?)?;
        let character = if self.text == 0 { None } else { Some(char::from_u32(self.text)?) };
        Some(KeyEvent {
            key,
            pressed: self.flags & 1 != 0,
            repeat: self.flags & 2 != 0,
            modifiers: decode_modifiers(self.b as u8),
            character,
        })
    }
    pub fn pointer(event: PointerEvent) -> Self {
        let (c, flags) = match event.kind {
            PointerKind::Move => (0, 0),
            PointerKind::ButtonDown(b) => (1, button_bit(b)),
            PointerKind::ButtonUp(b) => (2, button_bit(b)),
            PointerKind::Scroll(n) => (3, n as u32),
        };
        Self { kind: event_kind::POINTER, flags, a: event.x, b: event.y, c, d: buttons_bits(event.buttons) as i32, ..Self::default() }
    }
    pub fn decode_pointer(self) -> Option<PointerEvent> {
        if self.kind != event_kind::POINTER || self.reserved != 0 || self.d & !7 != 0 {
            return None;
        }
        let kind = match self.c {
            0 if self.flags == 0 => PointerKind::Move,
            1 => PointerKind::ButtonDown(decode_button(self.flags)?),
            2 => PointerKind::ButtonUp(decode_button(self.flags)?),
            3 => PointerKind::Scroll(self.flags as i32),
            _ => return None,
        };
        let mut buttons = Buttons::none();
        for b in [Button::Left, Button::Right, Button::Middle] {
            buttons.set(b, self.d as u32 & button_bit(b) != 0);
        }
        Some(PointerEvent { kind, x: self.a, y: self.b, buttons })
    }
    pub const fn focus(focused: bool) -> Self {
        Self { kind: event_kind::FOCUS, a: focused as i32, flags: 0, b: 0, c: 0, d: 0, text: 0, reserved: 0 }
    }
    pub const fn resize(width: u32, height: u32) -> Self {
        Self { kind: event_kind::RESIZE, a: width as i32, b: height as i32, flags: 0, c: 0, d: 0, text: 0, reserved: 0 }
    }
    pub const fn close() -> Self {
        Self { kind: event_kind::CLOSE, flags: 0, a: 0, b: 0, c: 0, d: 0, text: 0, reserved: 0 }
    }
    /// `generation` identifies the settings revision now in force, letting a
    /// client that has submitted newer values ignore a stale notification.
    pub const fn settings_changed(generation: u32) -> Self {
        Self { kind: event_kind::SETTINGS, flags: 0, a: generation as i32, b: 0, c: 0, d: 0, text: 0, reserved: 0 }
    }
    pub const fn pointer_left() -> Self {
        Self { kind: event_kind::POINTER_LEFT, flags: 0, a: 0, b: 0, c: 0, d: 0, text: 0, reserved: 0 }
    }
    /// A drag lifecycle event. Coordinates are client-local for destination
    /// enter/over/drop events and zero for leave/end/cancel.
    pub const fn drag(kind: u32, x: i32, y: i32, operation: u32) -> Self {
        Self { kind, flags: 0, a: x, b: y, c: operation as i32, d: 0, text: 0, reserved: 0 }
    }
    pub const fn drag_enter(x: i32, y: i32, operation: u32) -> Self {
        Self::drag(event_kind::DRAG_ENTER, x, y, operation)
    }
    pub const fn drag_over(x: i32, y: i32, operation: u32) -> Self {
        Self::drag(event_kind::DRAG_OVER, x, y, operation)
    }
    pub const fn drag_leave(x: i32, y: i32, operation: u32) -> Self {
        Self::drag(event_kind::DRAG_LEAVE, x, y, operation)
    }
    pub const fn drop(x: i32, y: i32, operation: u32) -> Self {
        Self::drag(event_kind::DROP, x, y, operation)
    }
    pub const fn drag_end() -> Self {
        Self::drag(event_kind::DRAG_END, 0, 0, 0)
    }
    pub const fn drag_cancel() -> Self {
        Self::drag(event_kind::DRAG_CANCEL, 0, 0, 0)
    }
    pub fn decode_drag(self) -> Option<DragEvent> {
        if self.reserved != 0
            || self.flags != 0
            || self.text != 0
            || self.d != 0
            || !matches!(
                self.kind,
                event_kind::DRAG_ENTER
                    | event_kind::DRAG_OVER
                    | event_kind::DRAG_LEAVE
                    | event_kind::DROP
                    | event_kind::DRAG_END
                    | event_kind::DRAG_CANCEL
            )
        {
            return None;
        }
        let copy = match self.c {
            0 => false,
            1 => true,
            _ => return None,
        };
        if matches!(self.kind, event_kind::DRAG_END | event_kind::DRAG_CANCEL) && (self.a != 0 || self.b != 0) {
            return None;
        }
        Some(DragEvent { kind: self.kind, x: self.a, y: self.b, copy })
    }
    pub const fn overflow(dropped: u32) -> Self {
        Self { kind: event_kind::OVERFLOW, flags: 0, a: dropped as i32, b: 0, c: 0, d: 0, text: 0, reserved: 0 }
    }
}

pub fn modifier_bits(modifiers: Modifiers) -> u8 {
    let mut bits = 0;
    for (i, flag) in MODIFIERS.iter().enumerate() {
        if modifiers.contains(*flag) {
            bits |= 1 << i;
        }
    }
    bits
}
fn decode_modifiers(bits: u8) -> Modifiers {
    let mut modifiers = Modifiers::empty();
    for (i, flag) in MODIFIERS.iter().enumerate() {
        if bits & (1 << i) != 0 {
            modifiers.insert(*flag);
        }
    }
    modifiers
}
const MODIFIERS: [Modifiers; 6] =
    [Modifiers::SHIFT, Modifiers::CTRL, Modifiers::ALT, Modifiers::META, Modifiers::CAPS_LOCK, Modifiers::NUM_LOCK];
fn button_bit(button: Button) -> u32 {
    match button {
        Button::Left => 1,
        Button::Right => 2,
        Button::Middle => 4,
    }
}
fn decode_button(bit: u32) -> Option<Button> {
    match bit {
        1 => Some(Button::Left),
        2 => Some(Button::Right),
        4 => Some(Button::Middle),
        _ => None,
    }
}
fn buttons_bits(buttons: Buttons) -> u32 {
    u32::from(buttons.left()) | u32::from(buttons.right()) << 1 | u32::from(buttons.middle()) << 2
}

// Explicit table keeps malformed wire values out of Rust enum representations.
const KEYS: [Key; Key::COUNT] = {
    use Key::*;
    [
        A,
        B,
        C,
        D,
        E,
        F,
        G,
        H,
        I,
        J,
        K,
        L,
        M,
        N,
        O,
        P,
        Q,
        R,
        S,
        T,
        U,
        V,
        W,
        X,
        Y,
        Z,
        Digit0,
        Digit1,
        Digit2,
        Digit3,
        Digit4,
        Digit5,
        Digit6,
        Digit7,
        Digit8,
        Digit9,
        F1,
        F2,
        F3,
        F4,
        F5,
        F6,
        F7,
        F8,
        F9,
        F10,
        F11,
        F12,
        Escape,
        Tab,
        CapsLock,
        Space,
        Enter,
        Backspace,
        LeftShift,
        RightShift,
        LeftCtrl,
        RightCtrl,
        LeftAlt,
        RightAlt,
        LeftMeta,
        RightMeta,
        Menu,
        Insert,
        Delete,
        Home,
        End,
        PageUp,
        PageDown,
        Up,
        Down,
        Left,
        Right,
        Grave,
        Minus,
        Equal,
        LeftBracket,
        RightBracket,
        Backslash,
        Semicolon,
        Apostrophe,
        Comma,
        Period,
        Slash,
        NumLock,
        ScrollLock,
        PrintScreen,
        Keypad0,
        Keypad1,
        Keypad2,
        Keypad3,
        Keypad4,
        Keypad5,
        Keypad6,
        Keypad7,
        Keypad8,
        Keypad9,
        KeypadDot,
        KeypadPlus,
        KeypadMinus,
        KeypadStar,
        KeypadSlash,
        KeypadEnter,
    ]
};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirRecord {
    pub kind: u32,
    pub name_len: u32,
    pub size: u64,
    pub name: [u8; 256],
}
impl Default for DirRecord {
    fn default() -> Self {
        Self { kind: 0, name_len: 0, size: 0, name: [0; 256] }
    }
}
impl DirRecord {
    pub fn name(&self) -> Option<&str> {
        core::str::from_utf8(self.name.get(..usize::try_from(self.name_len).ok()?)?).ok()
    }
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileInfo {
    pub size: u64,
    pub kind: u32,
    pub read_only: u32,
    pub persistent: u32,
    pub reserved: u32,
    pub capacity: u64,
    pub used: u64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileIo {
    pub path: u64,
    pub path_len: u64,
    pub offset: u64,
    pub buffer: u64,
    pub length: u64,
    pub flags: u64,
}

const _: () = assert!(core::mem::size_of::<CreateSpec>() == 112);
const _: () = assert!(core::mem::size_of::<PresentSpec>() == 40);
const _: () = assert!(core::mem::size_of::<Event>() == 32);
const _: () = assert!(core::mem::size_of::<DirRecord>() == 272);
const _: () = assert!(core::mem::size_of::<FileInfo>() == 40);
const _: () = assert!(core::mem::size_of::<FileIo>() == 48);
const _: () = assert!(core::mem::size_of::<MemoryInfo>() == MEMORY_INFO_BYTES);

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_snapshot_wire_layout() {
        let info = MemoryInfo { heap_bytes: 4096, private_frames: 42, allocations: 1, heap_limit_bytes: 64 * 1024 * 1024 };
        let bytes = info.to_bytes();
        assert_eq!(&bytes[0..8], &[0, 16, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&bytes[8..16], &[42, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&bytes[16..24], &[1, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&bytes[24..32], &[0, 0, 0, 4, 0, 0, 0, 0]);
        assert_eq!(MemoryInfo::from_bytes(&bytes), info);
    }
    #[test]
    fn application_capabilities_are_least_privilege() {
        use caps::*;
        assert_eq!(for_app(app_kind::NOTES), 0);
        assert_eq!(for_app(app_kind::ABOUT), 0);
        assert_eq!(for_app(app_kind::SETTINGS), SETTINGS);
        assert_eq!(for_app(app_kind::PROCESSES), KILL_ANY);
        assert_eq!(for_app(app_kind::FILES), LAUNCH);
        assert_eq!(for_app(app_kind::TERMINAL) & SETTINGS, 0);
        assert_eq!(for_app(app_kind::BROWSER), 0, "the browser runs with no privileges");
        assert_eq!(for_app(u32::MAX), 0);
        for kind in 0..8 {
            assert_eq!(for_app(kind) & !ALL, 0);
        }
    }
    #[test]
    fn malformed_titles_and_dimensions() {
        assert!(CreateSpec::new(64, 64, 0, "Notes").is_ok());
        assert!(CreateSpec::new(63, 64, 0, "Notes").is_err());
        assert!(CreateSpec::new(1921, 1080, 0, "Notes").is_err());
        assert!(CreateSpec::new(1920, 1080, 0, "Notes").is_ok());
        let mut s = CreateSpec::new(64, 64, 0, "Notes").unwrap();
        s.title[95] = 1;
        assert!(s.validate().is_err());
        assert!(CreateSpec::new(64, 64, 0, "bad\0title").is_err());
    }
    #[test]
    fn all_keys_roundtrip_and_invalid_keys_reject() {
        for (index, key) in KEYS.iter().copied().enumerate() {
            assert_eq!(key as usize, index);
            for bits in 0..64 {
                let k = KeyEvent { key, pressed: true, repeat: true, modifiers: decode_modifiers(bits), character: Some('é') };
                assert_eq!(Event::key(k).decode_key(), Some(k));
            }
        }
        let mut bad = Event::key(KeyEvent { key: Key::A, pressed: true, repeat: false, modifiers: Modifiers::empty(), character: None });
        bad.a = -1;
        assert!(bad.decode_key().is_none());
        bad.a = Key::COUNT as i32;
        assert!(bad.decode_key().is_none());
        bad.a = 0;
        bad.text = 0xD800;
        assert!(bad.decode_key().is_none());
    }
    #[test]
    fn pointer_roundtrip() {
        for kind in
            [PointerKind::Move, PointerKind::ButtonDown(Button::Right), PointerKind::ButtonUp(Button::Left), PointerKind::Scroll(-4)]
        {
            let mut buttons = Buttons::none();
            buttons.set(Button::Middle, true);
            let p = PointerEvent { kind, x: -10, y: 700, buttons };
            assert_eq!(Event::pointer(p).decode_pointer(), Some(p));
        }
        let mut bad = Event::pointer(PointerEvent { kind: PointerKind::ButtonDown(Button::Left), x: 0, y: 0, buttons: Buttons::none() });
        bad.flags = 3;
        assert!(bad.decode_pointer().is_none());
    }
    #[test]
    fn present_bounds_stride_and_transfer_limit() {
        let mut p = PresentSpec { x: 0, y: 0, w: 64, h: 64, stride: 64, format: ARGB8888, pixels: 0x400000, byte_len: 64 * 64 * 4 };
        assert_eq!(p.validate(64, 64), Ok(16384));
        p.x = u32::MAX;
        assert!(p.validate(64, 64).is_err());
        p.x = 0;
        p.stride = 63;
        assert!(p.validate(64, 64).is_err());
        p.stride = u32::MAX;
        assert!(p.validate(64, 64).is_err());
        p.stride = 64;
        p.byte_len = 16383;
        assert!(p.validate(64, 64).is_err());
        p.byte_len = 16384;
        p.pixels = u64::MAX - 3;
        assert!(p.validate(64, 64).is_err());
    }
    #[test]
    fn surface_present_rejects_every_malformed_request() {
        let ok = SurfacePresent { buffer: 1, flags: 0, x: 0, y: 0, w: 64, h: 64 };
        assert_eq!(ok.validate(64, 64), Ok(()));
        assert_eq!(SurfacePresent { flags: PRESENT_FULL_REDRAW, ..ok }.validate(64, 64), Ok(()));
        // Unknown flag bits, a third buffer, empty and overflowing rectangles.
        assert!(SurfacePresent { flags: 2, ..ok }.validate(64, 64).is_err());
        assert!(SurfacePresent { buffer: 2, ..ok }.validate(64, 64).is_err());
        assert!(SurfacePresent { buffer: u32::MAX, ..ok }.validate(64, 64).is_err());
        assert!(SurfacePresent { w: 0, ..ok }.validate(64, 64).is_err());
        assert!(SurfacePresent { h: 0, ..ok }.validate(64, 64).is_err());
        assert!(SurfacePresent { x: u32::MAX, w: 2, ..ok }.validate(64, 64).is_err());
        assert!(SurfacePresent { y: u32::MAX - 1, h: 64, ..ok }.validate(64, 64).is_err());
        assert!(SurfacePresent { x: 1, ..ok }.validate(64, 64).is_err());
        assert!(SurfacePresent { w: 65, ..ok }.validate(64, 64).is_err());
        assert!(SurfacePresent { w: u32::MAX, h: u32::MAX, ..ok }.validate(64, 64).is_err());
    }
    #[test]
    fn surface_wire_structures_roundtrip() {
        let present = SurfacePresent { buffer: 1, flags: 1, x: 7, y: 9, w: 30, h: 20 };
        assert_eq!(SurfacePresent::from_bytes(&present.to_bytes()), present);
        let info =
            SurfaceInfo { addr: 0x4000_0000, width: 800, height: 600, stride: 800, buffers: 2, back: 1, buffer_bytes: 800 * 600 * 4 };
        assert_eq!(SurfaceInfo::from_bytes(&info.to_bytes()), info);
        assert!(info.is_consistent());
    }
    #[test]
    fn surface_info_consistency_catches_hostile_replies() {
        let info =
            SurfaceInfo { addr: 0x4000_0000, width: 800, height: 600, stride: 800, buffers: 2, back: 0, buffer_bytes: 800 * 600 * 4 };
        assert!(info.is_consistent());
        assert!(!SurfaceInfo { buffers: 3, ..info }.is_consistent());
        assert!(!SurfaceInfo { back: 2, ..info }.is_consistent());
        assert!(!SurfaceInfo { stride: 801, ..info }.is_consistent());
        assert!(!SurfaceInfo { buffer_bytes: 800 * 600 * 4 - 1, ..info }.is_consistent());
        assert!(!SurfaceInfo { addr: 0, ..info }.is_consistent());
        assert!(!SurfaceInfo { addr: 0x4000_0001, ..info }.is_consistent());
        assert!(!SurfaceInfo { width: 5000, stride: 5000, ..info }.is_consistent());
    }
    #[test]
    fn file_transfer_roundtrip_and_rejects_hostile_payloads() {
        let text = "STOAT-FILES/1\ncopy\n/home/stoat/a.txt\n/tmp/b.txt\n";
        let transfer = parse_file_transfer(text).expect("valid transfer");
        assert!(transfer.copy());
        assert_eq!(transfer.len(), 2);
        let mut paths = transfer.paths();
        assert_eq!(paths.next(), Some("/home/stoat/a.txt"));
        assert_eq!(paths.next(), Some("/tmp/b.txt"));
        assert_eq!(paths.next(), None);

        assert_eq!(parse_file_transfer("STOAT-FILES/1\nmove\n").unwrap_err(), FileTransferError::Empty);
        assert_eq!(parse_file_transfer("STOAT-FILES/2\ncopy\n/a\n").unwrap_err(), FileTransferError::Prefix);
        assert_eq!(parse_file_transfer("STOAT-FILES/1\ndelete\n/a\n").unwrap_err(), FileTransferError::Operation);
        assert_eq!(parse_file_transfer("STOAT-FILES/1\ncopy\n../etc/passwd\n").unwrap_err(), FileTransferError::Path);
        assert_eq!(parse_file_transfer("STOAT-FILES/1\ncopy\n/home/../etc\n").unwrap_err(), FileTransferError::Path);
        assert_eq!(parse_file_transfer("STOAT-FILES/1\ncopy\n/home/a\0b\n").unwrap_err(), FileTransferError::Path);
        assert_eq!(parse_file_transfer("STOAT-FILES/1\ncopy\n/a/\n").unwrap_err(), FileTransferError::Path);
        assert!(!valid_transfer_path("/"));
        assert!(valid_transfer_path("/a"));
        assert!(valid_transfer_path("/home/stoat/é.txt"));
    }

    #[test]
    fn drag_events_roundtrip_and_reject_bad_coordinates() {
        let enter = Event::drag_enter(7, -3, TRANSFER_COPY);
        assert_eq!(enter.decode_drag(), Some(DragEvent { kind: event_kind::DRAG_ENTER, x: 7, y: -3, copy: true }));
        let over = Event::drag_over(0, 0, TRANSFER_MOVE);
        assert_eq!(over.decode_drag(), Some(DragEvent { kind: event_kind::DRAG_OVER, x: 0, y: 0, copy: false }));
        assert_eq!(Event::drag_leave(0, 0, TRANSFER_MOVE).decode_drag().map(|d| d.kind), Some(event_kind::DRAG_LEAVE));
        assert_eq!(Event::drag_end().decode_drag().map(|d| d.kind), Some(event_kind::DRAG_END));
        let mut bad = enter;
        bad.d = 1;
        assert!(bad.decode_drag().is_none());
        let mut bad = Event::drag_over(0, 0, TRANSFER_MOVE);
        bad.c = 2;
        assert!(bad.decode_drag().is_none());
    }

    #[test]
    fn directory_name_bounds() {
        let mut record = DirRecord { name_len: 257, ..DirRecord::default() };
        assert!(record.name().is_none());
        record.name_len = 1;
        record.name[0] = 0xFF;
        assert!(record.name().is_none());
    }
}
