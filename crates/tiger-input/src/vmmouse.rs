//! Absolute pointer reports of the VMware "vmmouse" backdoor protocol.
//!
//! A relative PS/2 mouse only works while the emulator captures the host
//! pointer: the guest never learns where the host cursor is, so the two drift
//! apart and the cursor escapes the window. QEMU's `vmmouse` (and VMware's own)
//! instead reports where the host pointer is, in absolute coordinates. This
//! module only decodes those reports; talking to the I/O port is the kernel's
//! job, so the decoding is unit-tested on the host.

use crate::mouse::{AbsoluteMouse, Button, Buttons};

/// Number of 32-bit words in one pointer report: status, x, y, z.
pub const PACKET_WORDS: u32 = 4;

/// Highest absolute coordinate the device reports on either axis.
pub const MAX_COORDINATE: u32 = 0xFFFF;

/// Set in the status word of a report that carries relative motion.
const RELATIVE_PACKET: u32 = 0x0001_0000;
const LEFT_BUTTON: u32 = 0x20;
const RIGHT_BUTTON: u32 = 0x10;
const MIDDLE_BUTTON: u32 = 0x08;

/// The "queue status" word has all of these bits set when the device was reset
/// or disabled behind the driver's back and must be enabled again.
pub const STATUS_ERROR: u32 = 0xFFFF_0000;

/// Number of 32-bit words waiting, or `None` if the device must be re-enabled.
pub fn queued_words(queue_status: u32) -> Option<u32> {
    (queue_status & STATUS_ERROR != STATUS_ERROR).then_some(queue_status & 0xFFFF)
}

/// Decodes one four-word report. Relative reports are ignored (`None`): the
/// kernel asks the device for absolute ones, and mixing the two would make the
/// pointer jump.
pub fn decode(status: u32, x: u32, y: u32, z: u32) -> Option<AbsoluteMouse> {
    if status & RELATIVE_PACKET != 0 {
        return None;
    }
    let mut buttons = Buttons::none();
    buttons.set(Button::Left, status & LEFT_BUTTON != 0);
    buttons.set(Button::Right, status & RIGHT_BUTTON != 0);
    buttons.set(Button::Middle, status & MIDDLE_BUTTON != 0);
    // The device reports a wheel notch towards the user as +1; the rest of the
    // system counts notches away from the user (scrolling up) as positive.
    let wheel = -i32::from(z as u8 as i8);
    Some(AbsoluteMouse { x: x.min(MAX_COORDINATE), y: y.min(MAX_COORDINATE), wheel, buttons })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_position_buttons_and_wheel() {
        let report = decode(LEFT_BUTTON | MIDDLE_BUTTON, 0x1234, 0xFFFF, 0).unwrap();
        assert_eq!((report.x, report.y, report.wheel), (0x1234, 0xFFFF, 0));
        assert!(report.buttons.left() && report.buttons.middle() && !report.buttons.right());
        let right = decode(RIGHT_BUTTON, 0, 0, 0).unwrap();
        assert!(right.buttons.right() && !right.buttons.left());
    }

    #[test]
    fn the_wheel_direction_matches_the_rest_of_the_system() {
        // z is a signed byte; 0xFF is -1 (a notch away from the user: scroll up).
        assert_eq!(decode(0, 0, 0, 0xFF).unwrap().wheel, 1);
        assert_eq!(decode(0, 0, 0, 0x01).unwrap().wheel, -1);
        assert_eq!(decode(0, 0, 0, 0x80).unwrap().wheel, 128);
        // Upper bits of the word are not part of the byte.
        assert_eq!(decode(0, 0, 0, 0xABCD_FF00 | 0x02).unwrap().wheel, -2);
    }

    #[test]
    fn relative_reports_are_ignored() {
        assert!(decode(RELATIVE_PACKET | LEFT_BUTTON, 5, 5, 0).is_none());
    }

    #[test]
    fn coordinates_are_clamped_to_the_documented_range() {
        let report = decode(0, 0xFFFF_FFFF, 0x1_0000, 0).unwrap();
        assert_eq!((report.x, report.y), (MAX_COORDINATE, MAX_COORDINATE));
    }

    #[test]
    fn queue_status_distinguishes_words_from_a_reset_device() {
        assert_eq!(queued_words(0), Some(0));
        assert_eq!(queued_words(8), Some(8));
        assert_eq!(queued_words(0x0000_0004), Some(4));
        assert_eq!(queued_words(0xFFFF_0000), None);
        assert_eq!(queued_words(0xFFFF_0008), None);
        // A set status in the upper half that is not the error pattern is data, not an error.
        assert_eq!(queued_words(0x0001_0004), Some(4));
    }
}
