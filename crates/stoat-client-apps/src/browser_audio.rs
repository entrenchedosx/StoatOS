//! Audio output for the isolated browser process.
//!
//! `AUDIO_WRITE` is the same short-write system call the tone and media
//! applications use. The mixer applies gain and mute, so the browser only has
//! to respect the returned count. `AUDIO_INFO` reports the ring's fill so a
//! tick can avoid generating samples that the device cannot accept yet.

use alloc::string::String;
use core::mem::size_of;

const AUDIO_INFO: usize = 120;
const AUDIO_WRITE: usize = 121;
const MAX_WRITE: usize = 16 * 1024;
const RING_BYTES: usize = 128 * 1024;

fn sys(number: usize, a: usize, b: usize, c: usize, d: usize) -> i64 {
    // SAFETY: every caller passes live local buffers with matching lengths.
    unsafe { stoat_rt::syscall(number, a, b, c, d) }
}

fn info() -> Option<[u32; 8]> {
    let mut raw = [0u8; 32];
    let result = sys(AUDIO_INFO, raw.as_mut_ptr() as usize, raw.len(), 0, 0);
    if result < 0 {
        return None;
    }
    let mut fields = [0u32; 8];
    for (index, field) in fields.iter_mut().enumerate() {
        *field = u32::from_le_bytes(raw[index * 4..index * 4 + 4].try_into().ok()?);
    }
    Some(fields)
}

pub fn present() -> bool {
    info().is_some_and(|fields| fields[0] != 0)
}

pub fn space() -> usize {
    let Some(fields) = info() else { return 0 };
    if fields[0] == 0 {
        return 0;
    }
    let queued = (fields[5] as usize).saturating_mul(4);
    RING_BYTES.saturating_sub(queued.min(RING_BYTES))
}

/// Writes samples, returning the accepted byte count. A device error is
/// reported as zero accepted bytes: the caller retries on the next tick.
pub fn write(samples: &[u8]) -> usize {
    let mut written = 0;
    while written + 4 <= samples.len() {
        let length = (samples.len() - written).min(MAX_WRITE) & !3;
        if length == 0 {
            break;
        }
        let result = sys(AUDIO_WRITE, samples[written..].as_ptr() as usize, length, 0, 0);
        if result <= 0 {
            break;
        }
        written += result as usize;
        if (result as usize) < length {
            break;
        }
    }
    written
}

#[allow(dead_code)]
fn describe(result: i64) -> String {
    alloc::format!("audio write failed: {}", -result)
}

#[allow(dead_code)]
const _: usize = size_of::<u32>();
