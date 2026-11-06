//! US keyboard layout: translates a key plus modifier state into a character.

use crate::key::{Key, Modifiers};

/// Character produced by pressing `key` with `mods`, if any.
///
/// Ctrl and Alt chords return `None`: they are shortcuts, not text.
pub fn translate(key: Key, mods: Modifiers) -> Option<char> {
    if mods.ctrl() || mods.alt() {
        return None;
    }
    let shift = mods.shift();
    use Key::*;
    Some(match key {
        A | B | C | D | E | F | G | H | I | J | K | L | M | N | O | P | Q | R | S | T | U | V | W | X | Y | Z => {
            let base = b'a' + (key as u8 - A as u8);
            // Caps Lock inverts Shift for letters.
            let upper = shift ^ mods.caps_lock();
            (if upper { base.to_ascii_uppercase() } else { base }) as char
        }
        Digit0 => pick(shift, '0', ')'),
        Digit1 => pick(shift, '1', '!'),
        Digit2 => pick(shift, '2', '@'),
        Digit3 => pick(shift, '3', '#'),
        Digit4 => pick(shift, '4', '$'),
        Digit5 => pick(shift, '5', '%'),
        Digit6 => pick(shift, '6', '^'),
        Digit7 => pick(shift, '7', '&'),
        Digit8 => pick(shift, '8', '*'),
        Digit9 => pick(shift, '9', '('),
        Grave => pick(shift, '`', '~'),
        Minus => pick(shift, '-', '_'),
        Equal => pick(shift, '=', '+'),
        LeftBracket => pick(shift, '[', '{'),
        RightBracket => pick(shift, ']', '}'),
        Backslash => pick(shift, '\\', '|'),
        Semicolon => pick(shift, ';', ':'),
        Apostrophe => pick(shift, '\'', '"'),
        Comma => pick(shift, ',', '<'),
        Period => pick(shift, '.', '>'),
        Slash => pick(shift, '/', '?'),
        Space => ' ',
        Enter | KeypadEnter => '\n',
        Tab => '\t',
        KeypadSlash => '/',
        KeypadStar => '*',
        KeypadMinus => '-',
        KeypadPlus => '+',
        Keypad0 | Keypad1 | Keypad2 | Keypad3 | Keypad4 | Keypad5 | Keypad6 | Keypad7 | Keypad8 | Keypad9 | KeypadDot => {
            // With Num Lock off the keypad acts as navigation keys.
            if !mods.num_lock() || shift {
                return None;
            }
            match key {
                Keypad0 => '0',
                Keypad1 => '1',
                Keypad2 => '2',
                Keypad3 => '3',
                Keypad4 => '4',
                Keypad5 => '5',
                Keypad6 => '6',
                Keypad7 => '7',
                Keypad8 => '8',
                Keypad9 => '9',
                _ => '.',
            }
        }
        _ => return None,
    })
}

fn pick(shift: bool, plain: char, shifted: char) -> char {
    if shift { shifted } else { plain }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers::empty();

    fn with(m: Modifiers) -> Modifiers {
        m
    }

    #[test]
    fn letters_follow_shift_and_caps() {
        assert_eq!(translate(Key::A, NONE), Some('a'));
        assert_eq!(translate(Key::A, with(Modifiers::SHIFT)), Some('A'));
        assert_eq!(translate(Key::Z, with(Modifiers::CAPS_LOCK)), Some('Z'));
        let mut both = Modifiers::SHIFT;
        both.insert(Modifiers::CAPS_LOCK);
        assert_eq!(translate(Key::Q, both), Some('q'), "caps lock + shift cancel for letters");
    }

    #[test]
    fn every_letter_maps_to_the_right_character() {
        let letters = [
            Key::A,
            Key::B,
            Key::C,
            Key::D,
            Key::E,
            Key::F,
            Key::G,
            Key::H,
            Key::I,
            Key::J,
            Key::K,
            Key::L,
            Key::M,
            Key::N,
            Key::O,
            Key::P,
            Key::Q,
            Key::R,
            Key::S,
            Key::T,
            Key::U,
            Key::V,
            Key::W,
            Key::X,
            Key::Y,
            Key::Z,
        ];
        for (i, key) in letters.into_iter().enumerate() {
            assert_eq!(translate(key, NONE), Some((b'a' + i as u8) as char));
        }
    }

    #[test]
    fn digits_and_symbols() {
        assert_eq!(translate(Key::Digit1, NONE), Some('1'));
        assert_eq!(translate(Key::Digit1, with(Modifiers::SHIFT)), Some('!'));
        assert_eq!(translate(Key::Digit0, with(Modifiers::SHIFT)), Some(')'));
        assert_eq!(translate(Key::Minus, with(Modifiers::SHIFT)), Some('_'));
        assert_eq!(translate(Key::Slash, with(Modifiers::SHIFT)), Some('?'));
        // Caps lock must not shift digits.
        assert_eq!(translate(Key::Digit5, with(Modifiers::CAPS_LOCK)), Some('5'));
    }

    #[test]
    fn control_keys_and_chords_produce_no_text() {
        assert_eq!(translate(Key::Enter, NONE), Some('\n'));
        assert_eq!(translate(Key::Tab, NONE), Some('\t'));
        assert_eq!(translate(Key::Backspace, NONE), None);
        assert_eq!(translate(Key::Left, NONE), None);
        assert_eq!(translate(Key::F1, NONE), None);
        assert_eq!(translate(Key::C, with(Modifiers::CTRL)), None);
        assert_eq!(translate(Key::X, with(Modifiers::ALT)), None);
    }

    #[test]
    fn keypad_depends_on_num_lock() {
        assert_eq!(translate(Key::Keypad7, NONE), None);
        assert_eq!(translate(Key::Keypad7, with(Modifiers::NUM_LOCK)), Some('7'));
        assert_eq!(translate(Key::KeypadPlus, NONE), Some('+'));
    }
}
