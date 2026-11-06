//! Keyboard state machine: scancodes in, [`KeyEvent`]s out.

use crate::key::{Key, KeyEvent, Modifiers};
use crate::keymap;
use crate::scancode::ScancodeDecoder;

/// Tracks which keys are down, modifier and lock state, and detects auto-repeat.
#[derive(Debug)]
pub struct Keyboard {
    decoder: ScancodeDecoder,
    down: [bool; Key::COUNT],
    caps_lock: bool,
    num_lock: bool,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Keyboard {
    pub const fn new() -> Self {
        Self { decoder: ScancodeDecoder::new(), down: [false; Key::COUNT], caps_lock: false, num_lock: true }
    }

    /// Whether `key` is currently held.
    pub fn is_down(&self, key: Key) -> bool {
        self.down[key as usize]
    }

    /// Current modifier and lock state.
    pub fn modifiers(&self) -> Modifiers {
        let mut m = Modifiers::empty();
        if self.is_down(Key::LeftShift) || self.is_down(Key::RightShift) {
            m.insert(Modifiers::SHIFT);
        }
        if self.is_down(Key::LeftCtrl) || self.is_down(Key::RightCtrl) {
            m.insert(Modifiers::CTRL);
        }
        if self.is_down(Key::LeftAlt) || self.is_down(Key::RightAlt) {
            m.insert(Modifiers::ALT);
        }
        if self.is_down(Key::LeftMeta) || self.is_down(Key::RightMeta) {
            m.insert(Modifiers::META);
        }
        if self.caps_lock {
            m.insert(Modifiers::CAPS_LOCK);
        }
        if self.num_lock {
            m.insert(Modifiers::NUM_LOCK);
        }
        m
    }

    /// Feeds one byte from the keyboard.
    pub fn feed(&mut self, byte: u8) -> Option<KeyEvent> {
        let raw = self.decoder.feed(byte)?;
        let was_down = self.down[raw.key as usize];
        self.down[raw.key as usize] = raw.pressed;
        let repeat = raw.pressed && was_down;

        if raw.pressed && !repeat {
            match raw.key {
                Key::CapsLock => self.caps_lock = !self.caps_lock,
                Key::NumLock => self.num_lock = !self.num_lock,
                _ => {}
            }
        }

        let modifiers = self.modifiers();
        let character = if raw.pressed { keymap::translate(raw.key, modifiers) } else { None };
        Some(KeyEvent { key: raw.key, pressed: raw.pressed, repeat, modifiers, character })
    }

    /// Forgets all key state (used after a keyboard reset, when release codes
    /// may have been lost).
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_all(kb: &mut Keyboard, bytes: &[u8]) -> Vec<KeyEvent> {
        bytes.iter().filter_map(|&b| kb.feed(b)).collect()
    }

    #[test]
    fn typing_with_shift() {
        let mut kb = Keyboard::new();
        // LShift down, 'h' down/up, LShift up, 'i' down/up.
        let ev = feed_all(&mut kb, &[0x2A, 0x23, 0xA3, 0xAA, 0x17, 0x97]);
        let chars: String = ev.iter().filter_map(|e| e.character).collect();
        assert_eq!(chars, "Hi");
        assert!(ev[1].modifiers.shift());
        assert!(!ev[4].modifiers.shift());
    }

    #[test]
    fn caps_lock_toggles_on_press_only() {
        let mut kb = Keyboard::new();
        feed_all(&mut kb, &[0x3A, 0xBA]);
        assert!(kb.modifiers().caps_lock());
        let ev = feed_all(&mut kb, &[0x1E, 0x9E]);
        assert_eq!(ev[0].character, Some('A'));
        feed_all(&mut kb, &[0x3A, 0xBA]);
        assert!(!kb.modifiers().caps_lock());
    }

    #[test]
    fn held_key_reports_repeats_without_retoggling() {
        let mut kb = Keyboard::new();
        let ev = feed_all(&mut kb, &[0x3A, 0x3A, 0x3A]);
        assert!(!ev[0].repeat && ev[1].repeat && ev[2].repeat);
        assert!(kb.modifiers().caps_lock(), "repeats of CapsLock must not toggle it again");
    }

    #[test]
    fn ctrl_chord_has_no_character_but_reports_key() {
        let mut kb = Keyboard::new();
        let ev = feed_all(&mut kb, &[0x1D, 0x2E]);
        assert_eq!(ev[1].key, Key::C);
        assert!(ev[1].modifiers.ctrl());
        assert_eq!(ev[1].character, None);
    }

    #[test]
    fn left_and_right_modifiers_are_independent() {
        let mut kb = Keyboard::new();
        feed_all(&mut kb, &[0x2A, 0x36, 0xAA]); // both shifts down, left released
        assert!(kb.modifiers().shift());
        feed_all(&mut kb, &[0xB6]);
        assert!(!kb.modifiers().shift());
    }

    #[test]
    fn navigation_and_backspace_events() {
        let mut kb = Keyboard::new();
        let ev = feed_all(&mut kb, &[0x0E, 0xE0, 0x4B]);
        assert_eq!(ev[0].key, Key::Backspace);
        assert_eq!(ev[1].key, Key::Left);
        assert_eq!(ev[1].character, None);
    }
}
