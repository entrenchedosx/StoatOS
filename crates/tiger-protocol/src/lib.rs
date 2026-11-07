//! Versioned, allocation-free wire types shared by the kernel and Ring 3 clients.
//! No wire field is a Rust enum, pointer, reference or boolean.
#![no_std]

use tiger_input::{Button, Buttons, Key, KeyEvent, Modifiers, PointerEvent, PointerKind};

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

pub mod app_kind {
    pub const TERMINAL: u32 = 0;
    pub const FILES: u32 = 1;
    pub const NOTES: u32 = 2;
    pub const SETTINGS: u32 = 3;
    pub const ABOUT: u32 = 4;
    pub const PROCESSES: u32 = 5;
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
    pub const ALL: u32 = KILL_ANY | POWER | SETTINGS | LAUNCH;

    /// Capabilities the desktop grants to the application it launches as `kind`.
    pub const fn for_app(kind: u32) -> u32 {
        match kind {
            app_kind::TERMINAL => KILL_ANY | POWER | LAUNCH,
            app_kind::FILES => LAUNCH,
            app_kind::SETTINGS => SETTINGS,
            app_kind::PROCESSES => KILL_ANY,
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn application_capabilities_are_least_privilege() {
        use caps::*;
        assert_eq!(for_app(app_kind::NOTES), 0);
        assert_eq!(for_app(app_kind::ABOUT), 0);
        assert_eq!(for_app(app_kind::SETTINGS), SETTINGS);
        assert_eq!(for_app(app_kind::PROCESSES), KILL_ANY);
        assert_eq!(for_app(app_kind::FILES), LAUNCH);
        assert_eq!(for_app(app_kind::TERMINAL) & SETTINGS, 0);
        assert_eq!(for_app(u32::MAX), 0);
        for kind in 0..6 {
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
    fn directory_name_bounds() {
        let mut record = DirRecord { name_len: 257, ..DirRecord::default() };
        assert!(record.name().is_none());
        record.name_len = 1;
        record.name[0] = 0xFF;
        assert!(record.name().is_none());
    }
}
