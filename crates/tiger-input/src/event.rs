//! The event type carried through the kernel's central input queue.

use crate::key::KeyEvent;
use crate::mouse::PointerEvent;

/// A single input event from any device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    Key(KeyEvent),
    Pointer(PointerEvent),
}
