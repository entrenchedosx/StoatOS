//! Media resources for Stoat Browser.
//!
//! The browser fetches `<audio>` and `<video>` resources over its own HTTP/TLS
//! stack and decodes what it can itself. The only container implemented here is
//! RIFF/WAVE with linear PCM (8-, 16-, 24- and 32-bit integer or 32-bit float),
//! which is enough for real sound files and for a page to prove its media path.
//! Every file is converted to the system mixer's format: 48 kHz, stereo, signed
//! 16-bit little-endian.
//!
//! `<video>` elements show their `poster` image. A video *container* (WebM,
//! MP4, VP8/VP9, H.264, AV1) is not decoded yet, so a video without a poster
//! paints a neutral player box instead of pretending to show frames. There is
//! no fake codec: an unsupported body is reported as unsupported.

use alloc::format;
use alloc::string::String;
#[cfg(test)]
use alloc::vec;
use alloc::vec::Vec;

/// Longest decoded stream one element keeps. 48 kHz stereo S16 is 192 KiB/s,
/// so this also bounds one element to about 11.5 MiB.
pub const MAX_SECONDS: usize = 60;
/// The mixer's output rate.
pub const RATE: usize = 48_000;
/// Bytes in one stereo S16 frame.
pub const FRAME_BYTES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Audio,
    Video,
}

/// A decoded stream, already in the mixer's format.
#[derive(Clone, Debug, Default)]
pub struct Sound {
    /// Interleaved stereo S16LE samples.
    pub samples: Vec<u8>,
    pub duration_ms: u64,
}

#[derive(Clone, Debug)]
pub struct Element {
    pub kind: Kind,
    /// Absolute source key, shared with the fetch queue.
    pub src: String,
    /// Absolute poster key (video only), if the element has one.
    pub poster: String,
    pub sound: Option<Sound>,
    pub error: Option<String>,
    /// Playback position in bytes of `sound.samples`.
    pub position: usize,
    pub paused: bool,
    pub muted: bool,
    pub looped: bool,
    /// 0..=100, applied when samples are mixed.
    pub volume: u32,
    pub autoplay: bool,
    /// The element has played at least once, so a later `ended` is real.
    pub started: bool,
}

impl Element {
    pub fn new(kind: Kind, src: String, poster: String, autoplay: bool, looped: bool, muted: bool) -> Element {
        Element {
            kind,
            src,
            poster,
            sound: None,
            error: None,
            position: 0,
            paused: true,
            muted,
            looped,
            volume: 100,
            autoplay,
            started: false,
        }
    }

    pub fn ready(&self) -> bool {
        self.sound.is_some()
    }

    pub fn duration_ms(&self) -> u64 {
        self.sound.as_ref().map_or(0, |sound| sound.duration_ms)
    }

    pub fn current_time_ms(&self) -> u64 {
        (self.position as u64 * 1000 / (RATE as u64 * FRAME_BYTES as u64)).min(self.duration_ms())
    }

    pub fn set_time_ms(&mut self, ms: u64) {
        let at = ms.min(self.duration_ms()) as usize * RATE / 1000 * FRAME_BYTES;
        self.position = self.sound.as_ref().map_or(0, |sound| at.min(sound.samples.len()));
    }

    /// Starts playback when a decoded stream exists.
    pub fn play(&mut self) -> bool {
        if !self.ready() {
            return false;
        }
        if self.position >= self.sound.as_ref().map_or(0, |sound| sound.samples.len()) {
            self.position = 0;
        }
        self.paused = false;
        self.started = true;
        true
    }

    pub fn pause(&mut self) {
        self.paused = true;
    }

    /// Fills `out` with the next frames, applying volume and mute, and advances
    /// the position. Returns the bytes written. Stops (and reports `ended`) at
    /// the end unless `loop` is set.
    pub fn mix(&mut self, out: &mut [u8]) -> (usize, bool) {
        let Some(sound) = self.sound.as_ref() else { return (0, false) };
        if self.paused || out.len() < FRAME_BYTES {
            return (0, false);
        }
        let mut written = 0;
        let mut ended = false;
        while written + FRAME_BYTES <= out.len() {
            if self.position + FRAME_BYTES > sound.samples.len() {
                if self.looped {
                    self.position = 0;
                } else {
                    self.paused = true;
                    ended = true;
                    break;
                }
            }
            let source = &sound.samples[self.position..self.position + FRAME_BYTES];
            for channel in 0..2 {
                let at = channel * 2;
                let sample = i16::from_le_bytes([source[at], source[at + 1]]) as i32;
                let sample = if self.muted { 0 } else { sample * self.volume as i32 / 100 };
                let bytes = sample.clamp(i16::MIN as i32, i16::MAX as i32).to_le_bytes();
                out[written + at] = bytes[0];
                out[written + at + 1] = bytes[1];
            }
            self.position += FRAME_BYTES;
            written += FRAME_BYTES;
        }
        // Reaching the end on the same call that consumes the last frame is
        // still an end: the position is the stream length, not one past it.
        if !self.looped && self.position >= sound.samples.len() {
            self.paused = true;
            ended = true;
        }
        (written, ended)
    }
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([*bytes.get(at)?, *bytes.get(at + 1)?, *bytes.get(at + 2)?, *bytes.get(at + 3)?]))
}

/// Decodes a RIFF/WAVE file into 48 kHz stereo S16. Unknown or compressed
/// codecs are refused by name rather than played as noise.
pub fn decode_wav(bytes: &[u8]) -> Result<Sound, String> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(String::from("not a RIFF/WAVE file"));
    }
    let mut at = 12usize;
    let mut format: Option<(u16, u16, u32, u16)> = None;
    let mut data: Option<&[u8]> = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let len = u32_at(bytes, at + 4).unwrap_or(0) as usize;
        let body = at + 8;
        let end = body.saturating_add(len).min(bytes.len());
        match id {
            b"fmt " => {
                if end - body < 16 {
                    return Err(String::from("the WAVE format chunk is too short"));
                }
                let codec = u16_at(bytes, body).unwrap_or(0);
                let channels = u16_at(bytes, body + 2).unwrap_or(0);
                let rate = u32_at(bytes, body + 4).unwrap_or(0);
                let bits = u16_at(bytes, body + 14).unwrap_or(0);
                format = Some((codec, channels, rate, bits));
            }
            b"data" => data = Some(&bytes[body..end]),
            _ => {}
        }
        at = body.saturating_add(len).saturating_add(len & 1);
    }
    let (codec, channels, rate, bits) = format.ok_or_else(|| String::from("the WAVE file has no format chunk"))?;
    let body = data.ok_or_else(|| String::from("the WAVE file has no audio data"))?;
    if !matches!(channels, 1 | 2) {
        return Err(format!("unsupported channel count {channels}; WAVE audio needs mono or stereo"));
    }
    let float = codec == 3 && bits == 32;
    if codec != 1 && !float {
        return Err(format!("unsupported WAVE codec {codec}; only linear PCM is decoded"));
    }
    if !matches!(bits, 8 | 16 | 24 | 32) {
        return Err(format!("unsupported WAVE sample size {bits} bits"));
    }
    if rate < 4_000 || rate > 192_000 {
        return Err(format!("unsupported WAVE sample rate {rate} Hz"));
    }
    let sample_bytes = bits as usize / 8;
    let frame_bytes = sample_bytes * channels as usize;
    if frame_bytes == 0 || body.len() < frame_bytes {
        return Err(String::from("the WAVE data chunk is empty"));
    }
    let frames = body.len() / frame_bytes;
    let out_frames = (frames.saturating_mul(RATE) / rate as usize).min(RATE * MAX_SECONDS);
    if out_frames == 0 {
        return Err(String::from("the WAVE file is too short"));
    }
    let mut samples = Vec::with_capacity(out_frames * FRAME_BYTES);
    let read = |frame: usize, channel: usize| -> f32 {
        let at = frame * frame_bytes + channel * sample_bytes;
        if float {
            let raw = u32_at(body, at).unwrap_or(0);
            f32::from_bits(raw).clamp(-1.0, 1.0)
        } else {
            match bits {
                8 => (body[at] as f32 - 128.0) / 128.0,
                16 => i16::from_le_bytes([body[at], body[at + 1]]) as f32 / 32768.0,
                24 => {
                    let value = (body[at] as i32) | ((body[at + 1] as i32) << 8) | ((body[at + 2] as i32) << 16);
                    let signed = if value & 0x80_0000 != 0 { value | !0xff_ffff } else { value };
                    signed as f32 / 8_388_608.0
                }
                _ => i32::from_le_bytes([body[at], body[at + 1], body[at + 2], body[at + 3]]) as f32 / 2_147_483_648.0,
            }
        }
    };
    for index in 0..out_frames {
        let source = index * rate as usize / RATE;
        let next = (source + 1).min(frames - 1);
        let frac = (index * rate as usize % RATE) as f32 / RATE as f32;
        for channel in 0..2 {
            let source_channel = if channels == 1 { 0 } else { channel };
            let sample = read(source, source_channel) * (1.0 - frac) + read(next, source_channel) * frac;
            let value = (sample.clamp(-1.0, 1.0) * 32768.0).clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            samples.extend_from_slice(&value.to_le_bytes());
        }
    }
    let duration_ms = (out_frames as u64 * 1000 / RATE as u64).max(1);
    Ok(Sound { samples, duration_ms })
}

/// A short, human-readable description of what is supported, used in the page
/// console when a video body cannot be decoded.
pub fn unsupported_message(src: &str) -> String {
    format!("{src}: this build decodes WAVE audio only; the video container is not supported")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(bits: u16, channels: u16, rate: u32, data: &[u8], float: bool) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&(if float { 3u16 } else { 1u16 }).to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * channels as u32 * bits as u32 / 8).to_le_bytes());
        out.extend_from_slice(&(channels * bits / 8).to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        if data.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    #[test]
    fn decodes_stereo_pcm_at_the_mixer_rate() {
        let mut data = Vec::new();
        for _ in 0..480 {
            data.extend_from_slice(&1000i16.to_le_bytes());
            data.extend_from_slice(&(-1000i16).to_le_bytes());
        }
        let sound = decode_wav(&wav(16, 2, 48_000, &data, false)).expect("decode");
        assert_eq!(sound.samples.len(), 480 * 4);
        assert_eq!(i16::from_le_bytes([sound.samples[0], sound.samples[1]]), 1000);
        assert_eq!(i16::from_le_bytes([sound.samples[2], sound.samples[3]]), -1000);
        assert_eq!(sound.duration_ms, 10);
    }

    #[test]
    fn upmixes_mono_and_resamples_to_48k() {
        let data: Vec<u8> = (0..24).flat_map(|_| 0x1234u16.to_le_bytes()).collect();
        let sound = decode_wav(&wav(16, 1, 24_000, &data, false)).expect("decode");
        assert_eq!(sound.samples.len(), 48 * 4);
        assert_eq!(i16::from_le_bytes([sound.samples[0], sound.samples[1]]), 0x1234);
        assert_eq!(i16::from_le_bytes([sound.samples[2], sound.samples[3]]), 0x1234);
    }

    #[test]
    fn decodes_8_bit_and_float_wave() {
        let bytes = [0u8, 128, 255, 128];
        let sound = decode_wav(&wav(8, 1, 48_000, &bytes, false)).expect("8-bit");
        assert_eq!(i16::from_le_bytes([sound.samples[0], sound.samples[1]]), -32768);
        let mut floats = Vec::new();
        floats.extend_from_slice(&0.5f32.to_le_bytes());
        floats.extend_from_slice(&(-0.5f32).to_le_bytes());
        let sound = decode_wav(&wav(32, 1, 48_000, &floats, true)).expect("float");
        assert!(i16::from_le_bytes([sound.samples[0], sound.samples[1]]) > 16000);
        assert!(i16::from_le_bytes([sound.samples[4], sound.samples[5]]) < -16000);
    }

    #[test]
    fn refuses_non_wave_and_compressed_formats() {
        assert!(decode_wav(b"not a wave").is_err());
        let mut file = wav(16, 2, 48_000, &[0; 16], false);
        // Change the codec to ADPCM.
        file[20] = 2;
        assert!(decode_wav(&file).unwrap_err().contains("codec"));
    }

    #[test]
    fn elements_play_pause_loop_and_report_ending() {
        let mut element = Element::new(Kind::Audio, String::from("a.wav"), String::new(), true, false, false);
        assert!(!element.play(), "a missing stream cannot play");
        element.sound = Some(Sound { samples: vec![0x10; 16], duration_ms: 1 });
        assert!(element.play());
        let mut out = [0u8; 16];
        let (written, ended) = element.mix(&mut out);
        assert_eq!(written, 16);
        assert!(ended);
        assert!(element.paused);
        assert_eq!(element.current_time_ms(), 0);
        element.looped = true;
        element.play();
        let (written, ended) = element.mix(&mut out);
        assert_eq!(written, 16);
        assert!(!ended);
        element.muted = true;
        element.set_time_ms(0);
        let (written, _) = element.mix(&mut out);
        assert_eq!(written, 16);
        assert_eq!(&out[..written], &[0u8; 16]);
    }

    #[test]
    fn element_volume_scales_samples_and_time_is_clamped() {
        let mut element = Element::new(Kind::Audio, String::from("a"), String::new(), false, false, false);
        let mut samples = Vec::new();
        samples.extend_from_slice(&1000i16.to_le_bytes());
        samples.extend_from_slice(&1000i16.to_le_bytes());
        samples.extend_from_slice(&1000i16.to_le_bytes());
        samples.extend_from_slice(&1000i16.to_le_bytes());
        element.sound = Some(Sound { samples, duration_ms: 2 });
        element.volume = 50;
        element.play();
        let mut out = [0u8; 8];
        let (written, _) = element.mix(&mut out);
        assert_eq!(written, 8);
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 500);
        element.set_time_ms(9_999);
        assert_eq!(element.position, 8);
    }
}
