//! Hardware-independent input decoding for StoatOS.
//!
//! The kernel's PS/2 driver feeds raw bytes from the keyboard and mouse into
//! the decoders here and receives structured events back:
//!
//! * [`scancode`] – IBM scancode set 1 → [`key::Key`] press/release
//! * [`keymap`] – US-layout translation of keys to characters
//! * [`keyboard`] – modifier tracking, lock keys and key-repeat detection
//! * [`mouse`] – PS/2 mouse packets → button/motion deltas, and a bounded
//!   [`mouse::Pointer`] that turns deltas (or absolute reports) into pointer events
//! * [`vmmouse`] – absolute pointer reports of the VMware/QEMU `vmmouse` backdoor
//!
//! Nothing in this crate touches hardware, so every decoder is unit-tested on
//! the host.

#![cfg_attr(not(test), no_std)]

pub mod event;
pub mod key;
pub mod keyboard;
pub mod keymap;
pub mod mouse;
pub mod scancode;
pub mod vmmouse;

pub use event::InputEvent;
pub use key::{Key, KeyEvent, Modifiers};
pub use mouse::{Button, Buttons, PointerEvent, PointerKind};
