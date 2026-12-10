//! Audio output for the legacy in-kernel browser.
//!
//! The system mixer already owns the AC'97 path, gain, mute and backpressure,
//! so the browser writes interleaved S16 frames and never blocks: a short write
//! means the ring is full and the next tick writes the rest.

pub fn present() -> bool {
    crate::audio::present()
}

pub fn space() -> usize {
    crate::audio::space()
}

pub fn write(samples: &[u8]) -> usize {
    crate::audio::write(samples)
}
