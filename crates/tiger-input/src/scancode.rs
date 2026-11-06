//! IBM PC/AT scancode set 1 decoder.
//!
//! The PS/2 controller is left in its translating mode, so keyboards (which
//! natively speak set 2) deliver set 1 to the OS. Make codes are `0x01..=0x58`;
//! a key release is the make code with bit 7 set. Extended keys are preceded by
//! `0xE0`. The Pause key's six-byte `0xE1` sequence has no release and is
//! ignored.

use crate::key::Key;

/// A decoded raw key transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawKey {
    pub key: Key,
    pub pressed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Idle,
    /// Saw `0xE0`; the next byte is an extended scancode.
    Extended,
    /// Skipping the remaining bytes of the Pause sequence.
    SkipPause(u8),
}

/// Incremental scancode set 1 decoder.
#[derive(Debug)]
pub struct ScancodeDecoder {
    state: State,
}

impl Default for ScancodeDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl ScancodeDecoder {
    pub const fn new() -> Self {
        Self { state: State::Idle }
    }

    /// Consumes one byte from the keyboard; returns a key transition when the
    /// byte completes one.
    pub fn feed(&mut self, byte: u8) -> Option<RawKey> {
        match self.state {
            State::SkipPause(left) => {
                self.state = if left > 1 { State::SkipPause(left - 1) } else { State::Idle };
                None
            }
            State::Extended => {
                self.state = State::Idle;
                let key = extended_key(byte & 0x7F)?;
                Some(RawKey { key, pressed: byte & 0x80 == 0 })
            }
            State::Idle => match byte {
                0xE0 => {
                    self.state = State::Extended;
                    None
                }
                0xE1 => {
                    self.state = State::SkipPause(5);
                    None
                }
                _ => {
                    let key = base_key(byte & 0x7F)?;
                    Some(RawKey { key, pressed: byte & 0x80 == 0 })
                }
            },
        }
    }
}

fn base_key(code: u8) -> Option<Key> {
    use Key::*;
    Some(match code {
        0x01 => Escape,
        0x02 => Digit1,
        0x03 => Digit2,
        0x04 => Digit3,
        0x05 => Digit4,
        0x06 => Digit5,
        0x07 => Digit6,
        0x08 => Digit7,
        0x09 => Digit8,
        0x0A => Digit9,
        0x0B => Digit0,
        0x0C => Minus,
        0x0D => Equal,
        0x0E => Backspace,
        0x0F => Tab,
        0x10 => Q,
        0x11 => W,
        0x12 => E,
        0x13 => R,
        0x14 => T,
        0x15 => Y,
        0x16 => U,
        0x17 => I,
        0x18 => O,
        0x19 => P,
        0x1A => LeftBracket,
        0x1B => RightBracket,
        0x1C => Enter,
        0x1D => LeftCtrl,
        0x1E => A,
        0x1F => S,
        0x20 => D,
        0x21 => F,
        0x22 => G,
        0x23 => H,
        0x24 => J,
        0x25 => K,
        0x26 => L,
        0x27 => Semicolon,
        0x28 => Apostrophe,
        0x29 => Grave,
        0x2A => LeftShift,
        0x2B => Backslash,
        0x2C => Z,
        0x2D => X,
        0x2E => C,
        0x2F => V,
        0x30 => B,
        0x31 => N,
        0x32 => M,
        0x33 => Comma,
        0x34 => Period,
        0x35 => Slash,
        0x36 => RightShift,
        0x37 => KeypadStar,
        0x38 => LeftAlt,
        0x39 => Space,
        0x3A => CapsLock,
        0x3B => F1,
        0x3C => F2,
        0x3D => F3,
        0x3E => F4,
        0x3F => F5,
        0x40 => F6,
        0x41 => F7,
        0x42 => F8,
        0x43 => F9,
        0x44 => F10,
        0x45 => NumLock,
        0x46 => ScrollLock,
        0x47 => Keypad7,
        0x48 => Keypad8,
        0x49 => Keypad9,
        0x4A => KeypadMinus,
        0x4B => Keypad4,
        0x4C => Keypad5,
        0x4D => Keypad6,
        0x4E => KeypadPlus,
        0x4F => Keypad1,
        0x50 => Keypad2,
        0x51 => Keypad3,
        0x52 => Keypad0,
        0x53 => KeypadDot,
        0x57 => F11,
        0x58 => F12,
        _ => return None,
    })
}

fn extended_key(code: u8) -> Option<Key> {
    use Key::*;
    Some(match code {
        0x1C => KeypadEnter,
        0x1D => RightCtrl,
        0x35 => KeypadSlash,
        0x37 => PrintScreen,
        0x38 => RightAlt,
        0x47 => Home,
        0x48 => Up,
        0x49 => PageUp,
        0x4B => Left,
        0x4D => Right,
        0x4F => End,
        0x50 => Down,
        0x51 => PageDown,
        0x52 => Insert,
        0x53 => Delete,
        0x5B => LeftMeta,
        0x5C => RightMeta,
        0x5D => Menu,
        // 0x2A / 0x36 after 0xE0 are the "fake shift" bytes wrapped around
        // PrintScreen and numpad keys; they carry no information.
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: &[u8]) -> Vec<RawKey> {
        let mut d = ScancodeDecoder::new();
        bytes.iter().filter_map(|&b| d.feed(b)).collect()
    }

    fn press(key: Key) -> RawKey {
        RawKey { key, pressed: true }
    }

    fn release(key: Key) -> RawKey {
        RawKey { key, pressed: false }
    }

    #[test]
    fn make_and_break() {
        assert_eq!(decode(&[0x1E, 0x9E]), [press(Key::A), release(Key::A)]);
        assert_eq!(decode(&[0x01, 0x81]), [press(Key::Escape), release(Key::Escape)]);
        assert_eq!(decode(&[0x58, 0xD8]), [press(Key::F12), release(Key::F12)]);
    }

    #[test]
    fn extended_keys() {
        assert_eq!(decode(&[0xE0, 0x48, 0xE0, 0xC8]), [press(Key::Up), release(Key::Up)]);
        assert_eq!(decode(&[0xE0, 0x53]), [press(Key::Delete)]);
        assert_eq!(decode(&[0xE0, 0x1D, 0xE0, 0x9D]), [press(Key::RightCtrl), release(Key::RightCtrl)]);
        assert_eq!(decode(&[0xE0, 0x1C]), [press(Key::KeypadEnter)]);
    }

    #[test]
    fn fake_shifts_and_unknown_codes_are_ignored() {
        // PrintScreen press = E0 2A E0 37.
        assert_eq!(decode(&[0xE0, 0x2A, 0xE0, 0x37]), [press(Key::PrintScreen)]);
        assert_eq!(decode(&[0x7F, 0x00, 0xFA]), []);
    }

    #[test]
    fn pause_sequence_is_swallowed() {
        let events = decode(&[0xE1, 0x1D, 0x45, 0xE1, 0x9D, 0xC5, 0x1E]);
        assert_eq!(events, [press(Key::A)]);
    }

    #[test]
    fn decoder_recovers_after_prefix_garbage() {
        // A dangling E0 followed by an unmapped byte must not wedge the state machine.
        assert_eq!(decode(&[0xE0, 0x7E, 0x1E]), [press(Key::A)]);
    }

    #[test]
    fn every_base_make_code_has_a_unique_key() {
        let mut seen = std::collections::HashSet::new();
        for code in 0x01..=0x58u8 {
            if let Some(key) = base_key(code) {
                assert!(seen.insert(key), "{key:?} mapped twice");
            }
        }
        assert!(seen.len() >= 80);
    }
}
