//! Native game services over StoatOS's Ring 3 ABI, using `core` and `alloc`.
//!
//! Windows have two compositor-owned shared buffers. Timing is monotonic;
//! simulation debt is retained when a frame cannot run every pending tick.
//! Files are transferred in bounded blocks through the filesystem worker.
//! This crate does not provide Rust `std`, GPU APIs, audio or network services.
#![no_std]
extern crate alloc;

pub mod fs;
pub mod input;
pub mod time;
pub mod window;

pub use input::InputState;
pub use stoat_gfx as gfx;
pub use stoat_input::{Button, Buttons, Key, KeyEvent};
pub use stoat_rt::{Error, Result, sync, thread};
pub use stoat_ui::UiEvent;
pub use time::{FrameClock, FrameStep};
pub use window::{Frame, GameWindow};
