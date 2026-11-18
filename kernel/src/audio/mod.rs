//! The system audio mixer.
//!
//! One bounded ring of 48 kHz stereo S16 frames sits between the applications
//! that write samples (ABI 1.16 [`crate::abi`] `AUDIO_WRITE`) and the sound
//! driver, which drains it into the device in fixed-size chunks from the timer
//! tick. Nothing here allocates, waits or takes an interrupt-disabled lock for
//! longer than a 4 KiB copy, so it is safe to call from the tick handler.
//!
//! Volume and mute are applied once, in software, when a chunk is pulled. That
//! makes them effective on any device — including a waveform recorded by the
//! emulator — instead of depending on codec mixer registers that a driver may
//! not have to touch at all.
//!
//! The ring is fixed: 128 KiB, 32 768 frames, 682 ms at
//! 48 kHz. A writer that fills it is told so (a short write), which is the
//! backpressure an application needs; nothing is ever queued without bound.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::sync::SpinLock;

/// Sample rate every device in this tree is driven at.
pub const RATE: u32 = 48_000;
/// Interleaved channels: left, right.
pub const CHANNELS: u32 = 2;
/// Bytes in one frame (two signed 16-bit samples).
pub const FRAME_BYTES: usize = 4;
/// Bytes held by the ring.
pub const RING_BYTES: usize = 128 * 1024;
/// Largest single write the kernel accepts, so one call cannot hold the mixer
/// lock for an unbounded time.
pub const MAX_REQUEST: usize = 16 * 1024;
/// Default output gain.
const DEFAULT_VOLUME: u32 = 70;

struct Mixer {
    bytes: [u8; RING_BYTES],
    head: usize,
    tail: usize,
    used: usize,
    volume: u32,
    muted: bool,
}

impl Mixer {
    const fn new() -> Self {
        Self { bytes: [0; RING_BYTES], head: 0, tail: 0, used: 0, volume: DEFAULT_VOLUME, muted: false }
    }

    fn space(&self) -> usize {
        RING_BYTES - self.used
    }

    /// Copies at most `RING_BYTES - used` bytes in, wrapping at most once.
    ///
    /// Both sides are contiguous, so this is two slice copies instead of a byte
    /// loop with a modulo per byte. The writer runs with interrupts disabled,
    /// and a 16 KiB byte loop is a measurably longer interrupt-off section than
    /// two `memcpy`s on a path a user process controls (TIG-SEC-035).
    fn push(&mut self, source: &[u8]) -> usize {
        let count = source.len().min(self.space());
        if count == 0 {
            return 0;
        }
        let first = (RING_BYTES - self.head).min(count);
        self.bytes[self.head..self.head + first].copy_from_slice(&source[..first]);
        if count > first {
            let rest = count - first;
            self.bytes[..rest].copy_from_slice(&source[first..count]);
        }
        self.head = (self.head + count) % RING_BYTES;
        self.used += count;
        count
    }

    fn pop(&mut self, destination: &mut [u8]) -> usize {
        let count = destination.len().min(self.used);
        if count == 0 {
            return 0;
        }
        let first = (RING_BYTES - self.tail).min(count);
        destination[..first].copy_from_slice(&self.bytes[self.tail..self.tail + first]);
        if count > first {
            let rest = count - first;
            destination[first..count].copy_from_slice(&self.bytes[..rest]);
        }
        self.tail = (self.tail + count) % RING_BYTES;
        self.used -= count;
        count
    }
}

static MIXER: SpinLock<Mixer> = SpinLock::new("audio-mixer", Mixer::new());
/// Set once a sound device has been initialised.
static PRESENT: AtomicBool = AtomicBool::new(false);
/// Frames the driver has handed to a device.
static PLAYED_FRAMES: AtomicU64 = AtomicU64::new(0);
/// Frames the driver had to fill with silence because the ring was empty.
static STARVED_FRAMES: AtomicU64 = AtomicU64::new(0);
/// Bytes applications have written.
static WRITTEN_BYTES: AtomicU64 = AtomicU64::new(0);

pub fn present() -> bool {
    PRESENT.load(Ordering::Acquire)
}

/// Called by a driver once its device is initialised and its queues are ready.
pub fn mark_present() {
    PRESENT.store(true, Ordering::Release);
}

/// What `AUDIO_INFO` reports and what `/sys/audio` prints.
#[derive(Clone, Copy)]
pub struct Info {
    pub present: bool,
    pub rate: u32,
    pub channels: u32,
    pub volume: u32,
    pub muted: bool,
    pub queued_frames: u64,
    pub played_frames: u64,
    pub starved_frames: u64,
}

pub fn info() -> Info {
    let mixer = MIXER.lock();
    let (volume, muted, used) = (mixer.volume, mixer.muted, mixer.used);
    drop(mixer);
    Info {
        present: present(),
        rate: RATE,
        channels: CHANNELS,
        volume,
        muted,
        queued_frames: (used / FRAME_BYTES) as u64,
        played_frames: PLAYED_FRAMES.load(Ordering::Relaxed),
        starved_frames: STARVED_FRAMES.load(Ordering::Relaxed),
    }
}

/// Bytes the ring can accept right now.
pub fn space() -> usize {
    MIXER.lock().space()
}

/// Adds interleaved S16 stereo samples. Returns the number of bytes accepted,
/// which is short when the ring is full (the caller writes the rest later).
pub fn write(samples: &[u8]) -> usize {
    if !present() {
        return 0;
    }
    let accepted = MIXER.lock().push(samples);
    WRITTEN_BYTES.fetch_add(accepted as u64, Ordering::Relaxed);
    accepted
}

/// Fills `destination` with the next chunk for the device, applying the current
/// gain and mute, and padding with silence when the ring runs dry.
///
/// Returns how many bytes came from the ring; the rest of `destination` is zero.
pub fn pull(destination: &mut [u8]) -> usize {
    let mut mixer = MIXER.lock();
    let count = mixer.pop(destination);
    let (volume, muted) = (mixer.volume, mixer.muted);
    drop(mixer);
    if muted {
        for byte in &mut destination[..count] {
            *byte = 0;
        }
    } else if volume != 100 {
        let gain = volume as i32;
        let mut position = 0;
        while position + FRAME_BYTES <= count {
            for channel in 0..2 {
                let at = position + channel * 2;
                let sample = i16::from_le_bytes([destination[at], destination[at + 1]]) as i32;
                let scaled = (sample * gain / 100).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                let bytes = scaled.to_le_bytes();
                destination[at] = bytes[0];
                destination[at + 1] = bytes[1];
            }
            position += FRAME_BYTES;
        }
    }
    for byte in &mut destination[count..] {
        *byte = 0;
    }
    PLAYED_FRAMES.fetch_add((destination.len() / FRAME_BYTES) as u64, Ordering::Relaxed);
    if count < destination.len() {
        STARVED_FRAMES.fetch_add(((destination.len() - count) / FRAME_BYTES) as u64, Ordering::Relaxed);
    }
    count
}

pub fn volume() -> u32 {
    MIXER.lock().volume
}

pub fn muted() -> bool {
    MIXER.lock().muted
}

/// Sets the gain, clamped to 0..=100. Returns the value stored.
pub fn set_volume(volume: u32) -> u32 {
    let volume = volume.min(100);
    let mut mixer = MIXER.lock();
    mixer.volume = volume;
    // A volume change is what the user asked for, so it also unmutes: turning
    // the slider up while muted otherwise looks like a dead control.
    if volume != 0 {
        mixer.muted = false;
    }
    volume
}

/// Sets or clears mute. Returns the new mute state.
pub fn set_muted(muted: bool) -> bool {
    MIXER.lock().muted = muted;
    muted
}

/// Steps 100 -> 66 -> 33 -> 0 -> 100, the order the panel's speaker button uses.
pub fn cycle_volume() -> u32 {
    const STEPS: [u32; 4] = [100, 66, 33, 0];
    let current = MIXER.lock().volume;
    let next = STEPS.iter().copied().find(|&step| step < current).unwrap_or(STEPS[0]);
    set_volume(next)
}

/// One line for `/sys/audio` and `/sys/system`, so the state is inspectable from
/// the guest without a syscall.
pub fn summary() -> alloc::string::String {
    let info = info();
    alloc::format!(
        "audio: {} at {} Hz, {} channels, volume {}%, {}, queued {} frames ({} bytes free), played {}, starved {}\n",
        if info.present { "AC'97 output ready" } else { "no device" },
        info.rate,
        info.channels,
        info.volume,
        if info.muted { "muted" } else { "unmuted" },
        info.queued_frames,
        space(),
        info.played_frames,
        info.starved_frames
    )
}
