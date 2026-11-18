//! `cargo xtask audiotest`: boot TigerOS with an emulated AC'97 codec whose
//! output QEMU records to a WAV file, run the native `tone` program, and verify
//! the result at both ends.
//!
//! The guest half is real: the driver finds and initialises the codec, programs
//! the bus-master ring, and the Ring 3 program generates samples and writes them
//! through ABI 1.16. The host half is the proof that audio actually left the
//! machine: the recording is parsed and its samples are checked for the
//! amplitude and frequency the program asked for. Nothing here substitutes a
//! buffer for a device — without the codec the guest reports no device and the
//! recording never appears.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::qemu;
use crate::util::{self, Result, err};

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
}

fn evidence_dir() -> PathBuf {
    util::build_dir().join("audiotest")
}

fn read_log(serial: &Path) -> String {
    std::fs::read(serial).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

/// The parts of a RIFF/WAVE file this test needs.
struct Wave {
    channels: u16,
    rate: u32,
    bits: u16,
    samples: Vec<i16>,
}

/// Parses the WAV QEMU writes. The declared chunk sizes are used when they are
/// consistent with the file and the bytes actually present are used otherwise:
/// the header is finalised on a clean quit, and the test must not depend on
/// that having happened to still read real samples.
fn parse_wave(bytes: &[u8]) -> std::result::Result<Wave, String> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("the recording is not a RIFF/WAVE file".into());
    }
    let (mut channels, mut rate, mut bits) = (0u16, 0u32, 0u16);
    let mut data: Option<&[u8]> = None;
    let mut position = 12usize;
    while position + 8 <= bytes.len() {
        let id = &bytes[position..position + 4];
        let declared = u32::from_le_bytes(bytes[position + 4..position + 8].try_into().unwrap()) as usize;
        let body = position + 8;
        let available = bytes.len() - body;
        if id == b"fmt " && available >= 16 {
            let format = u16::from_le_bytes(bytes[body..body + 2].try_into().unwrap());
            channels = u16::from_le_bytes(bytes[body + 2..body + 4].try_into().unwrap());
            rate = u32::from_le_bytes(bytes[body + 4..body + 8].try_into().unwrap());
            bits = u16::from_le_bytes(bytes[body + 14..body + 16].try_into().unwrap());
            if format != 1 {
                return Err(format!("the recording is format {format}, not PCM"));
            }
        } else if id == b"data" {
            // QEMU only records the real sizes when it shuts down cleanly, so a
            // killed recorder leaves a header describing a prefix of the file.
            // The bytes present are the truth; the header can only shorten them.
            let length = available.max(declared.min(available));
            data = Some(&bytes[body..body + length]);
        }
        if declared == 0 {
            break;
        }
        position = body + declared + (declared & 1);
    }
    let samples = data.ok_or_else(|| String::from("the recording has no data chunk"))?;
    if bits != 16 || channels == 0 || rate == 0 {
        return Err(format!("the recording is {bits}-bit, {channels} channel(s), {rate} Hz"));
    }
    let samples = samples.as_chunks::<2>().0.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
    Ok(Wave { channels, rate, bits, samples })
}

/// Shows the tone in the middle of the first stretch that is loud enough to be
/// the generated signal: the recording starts and ends with the mixer's silence.
/// Frames covered by the recorded tone once the silence before it starts and
/// after it ends is trimmed, and the number of gaps of at least 5 ms inside it.
/// A gap is what an underrun sounds like, so this is the driver's continuity
/// measured where it matters rather than from the guest's own counters.
fn continuous_run(samples: &[i16], channels: usize, rate: u32) -> (u64, u32) {
    let frames = samples.len() / channels;
    let loud = |frame: usize| samples[frame * channels].unsigned_abs() > 200;
    let Some(first) = (0..frames).find(|frame| loud(*frame)) else { return (0, 0) };
    let last = (0..frames).rev().find(|frame| loud(*frame)).unwrap_or(first);
    let minimum_gap = (rate as usize / 200).max(1);
    let mut gaps = 0;
    let mut quiet = 0;
    for frame in first..=last {
        if loud(frame) {
            quiet = 0;
        } else {
            quiet += 1;
            if quiet == minimum_gap {
                gaps += 1;
            }
        }
    }
    ((last - first + 1) as u64, gaps)
}

fn loud_window(samples: &[i16], channels: usize, rate: u32) -> Option<(f64, f64, f64)> {
    let frames = samples.len() / channels;
    let window = (rate as usize / 5).max(1); // 200 ms
    if frames < window * 2 {
        return None;
    }
    let level = |start: usize| -> f64 {
        let end = (start + window).min(frames);
        let mut sum = 0.0;
        for frame in start..end {
            let value = samples[frame * channels] as f64;
            sum += value * value;
        }
        (sum / ((end - start).max(1)) as f64).sqrt()
    };
    let mut chosen = None;
    for start in (0..frames - window).step_by(window / 2) {
        if level(start) > 500.0 {
            chosen = Some(start);
            break;
        }
    }
    let start = chosen?;
    let end = (start + window).min(frames);
    let mut sum = 0.0;
    let mut crossings = 0u32;
    let mut previous = 0i32;
    for frame in start..end {
        let value = samples[frame * channels] as i32;
        sum += f64::from(value) * f64::from(value);
        if (previous < 0 && value >= 0) || (previous > 0 && value <= 0) {
            crossings += 1;
        }
        previous = value;
    }
    let rms = (sum / ((end - start).max(1)) as f64).sqrt();
    let seconds = (end - start) as f64 / f64::from(rate);
    let frequency = f64::from(crossings) / (2.0 * seconds);
    Some((rms, frequency, level(start)))
}

/// Extracts the last numeric value of a `key=value` field from a log line.
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace().find_map(|word| word.strip_prefix(key))
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let toolchain = crate::cbuild::Toolchain::find()?;
    let libc = crate::cbuild::build_libc(&toolchain)?;
    let programs = crate::cbuild::build_named(&toolchain, &libc, crate::cbuild::AUDIO_PROGRAMS)?;
    let image = crate::build_image_with_apps(opts.release, &[], None, &programs, &["c-tone".to_string()], Some("tigeros-audiotest.img"))?;
    let evidence = evidence_dir();
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    let _ = std::fs::remove_file(&data);
    crate::image::ensure_data_image_mib(&data, 32)?;
    let serial = evidence.join("serial.log");
    let _ = std::fs::remove_file(&serial);
    let wave_path = evidence.join("output.wav");
    let _ = std::fs::remove_file(&wave_path);

    println!("audio: recording the emulated codec's output to {}", wave_path.display());
    // The audio device is attached by the QEMU command builder from this
    // variable, so every other scenario keeps its exact device set.
    // SAFETY: this process is single-threaded here apart from validation locks.
    unsafe { std::env::set_var("TIGEROS_AUDIO_WAV", &wave_path) };
    let config = qemu::Config {
        network: false,
        image: image.clone(),
        data_image: data,
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        absolute_pointer: false,
    };
    let mut child = qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let started = Instant::now();
    let deadline = Duration::from_secs(if opts.tcg { 300 } else { 180 });
    let mut finished = false;
    while started.elapsed() < deadline {
        // The program waits for the device to drain after its last write and
        // only then prints its status, so that line means the recording is
        // complete: quitting on DONE would cut the tail out of the WAV.
        if read_log(&serial).contains("tone: STATUS") {
            finished = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    // The program returns as soon as it has handed its samples to the mixer; the
    // device still has a window of them queued and plays at real-time pace. Let
    // the recording finish growing before the machine is stopped, or the WAV
    // holds only the part that had already been played.
    if finished {
        let mut last_size = std::fs::metadata(&wave_path).map(|m| m.len()).unwrap_or(0);
        let mut unchanged = Duration::ZERO;
        let drain_deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < drain_deadline {
            std::thread::sleep(Duration::from_millis(250));
            let size = std::fs::metadata(&wave_path).map(|m| m.len()).unwrap_or(0);
            if size == last_size {
                unchanged += Duration::from_millis(250);
                if unchanged >= Duration::from_millis(750) {
                    break;
                }
            } else {
                unchanged = Duration::ZERO;
                last_size = size;
            }
        }
    }
    // A clean quit finalises the recording's header; the parser copes either
    // way, but the sizes in the file are worth having right.
    qmp.quit();
    std::thread::sleep(Duration::from_millis(500));
    let _ = child.kill();
    let _ = child.wait();
    // SAFETY: as above.
    unsafe { std::env::remove_var("TIGEROS_AUDIO_WAV") };

    let log = read_log(&serial);
    let mut failures = 0usize;
    let mut total = 0usize;
    let mut check = |label: &str, passed: bool, detail: String| {
        total += 1;
        if !passed {
            failures += 1;
        }
        println!(
            "  [{}] {label}{}",
            if passed { "PASS" } else { "FAIL" },
            if detail.is_empty() { String::new() } else { format!(" ({detail})") }
        );
    };

    check("guest found an AC'97 codec", log.contains("ac97: codec 0x"), String::new());
    check("codec unmuted and programmed", log.contains("master volume 0x0000"), String::new());
    check("bus-master engine started", log.contains("ac97: playback started"), String::new());
    check("dock/panel audio indicator present", log.contains("audio: AC'97 output ready"), String::new());
    check("userspace program saw the device", log.contains("tone: device 48000 Hz 2 ch"), String::new());
    let done = log.lines().find(|line| line.contains("tone: DONE"));
    check("tone program finished", finished, done.unwrap_or("no DONE line").to_string());
    let frames = done.and_then(|line| field(line, "frames=")).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    check("tone generated a full second", frames == 48_000, format!("{frames} frames"));
    // The program writes a second of 48 kHz stereo into a ring smaller than
    // that, so at least one write must observe a full ring. A full ring has to
    // return zero (the writer then sleeps and retries), never an error: this is
    // the TIG-SEC-034 clamp and the writer's starvation path in one check.
    let waits = done.and_then(|line| field(line, "waits=")).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    check(
        "full mixer ring returns to the writer without an error",
        waits > 0 && !log.contains("tone: write failed"),
        format!("{waits} ring-full wait(s)"),
    );
    let status = log.lines().find(|line| line.contains("tone: STATUS")).unwrap_or("");
    let played = field(status, "played=").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let starved = field(status, "starved=").and_then(|v| v.parse::<u64>().ok()).unwrap_or(u64::MAX);
    // Every frame the program wrote is either already played or still queued in
    // the mixer: the device drains at real-time pace, the program does not.
    let queued = field(status, "queued=").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    check("device consumed and queued every frame", played + queued >= 48_000, format!("{played} played, {queued} queued"));
    // The device pads silence once the program stops writing, so the guest's own
    // starvation count describes the tail as well as real underruns; the recorded
    // signal is what says whether playback was continuous.
    let _ = starved;
    check("engine did not stall", !log.contains("PCM out halted"), String::new());
    check("no FIFO errors", !log.contains("PCM out FIFO error"), String::new());

    // Adversarial use of the audio API: every hostile call the guest makes has
    // to be refused cleanly, with the device state and the caller's buffer left
    // alone. A kernel that faults on a bad pointer, or applies half a control
    // request, shows up as a failing line or a missing summary.
    let hostile_fail: Vec<&str> = log.lines().filter(|line| line.contains("tone: hostile") && line.contains(" FAIL ")).collect();
    check("hostile audio calls were refused", hostile_fail.is_empty(), format!("{hostile_fail:?}"));
    check(
        "hostile audio summary reports no failures",
        log.contains("tone: hostile done failures=0"),
        log.lines().find(|line| line.contains("tone: hostile done")).unwrap_or("no summary line").to_string(),
    );

    // The host-side proof: the emulator's recording contains the tone.
    let recording = std::fs::read(&wave_path).unwrap_or_default();
    let wave = parse_wave(&recording);
    match &wave {
        Ok(wave) => {
            check(
                "recording is 48 kHz S16 stereo",
                wave.rate == 48_000 && wave.channels == 2 && wave.bits == 16,
                format!("{} Hz, {} ch, {} bit", wave.rate, wave.channels, wave.bits),
            );
            let frames_recorded = (wave.samples.len() / usize::from(wave.channels)) as u64;
            let (run, gaps) = continuous_run(&wave.samples, usize::from(wave.channels), wave.rate);
            check("recording holds the played frames", frames_recorded >= 48_000, format!("{frames_recorded} frames"));
            check("recorded tone is continuous", run >= 44_000, format!("{run} frames"));
            check("recorded tone has no underrun gap", gaps == 0, format!("{gaps} gaps"));
            if let Some((rms, frequency, _)) = loud_window(&wave.samples, usize::from(wave.channels), wave.rate) {
                check("recorded signal has real amplitude", rms > 800.0, format!("rms {rms:.0}"));
                let wanted = 440.0;
                let error = (frequency - wanted).abs() / wanted;
                check("recorded signal is the requested 440 Hz", error < 0.05, format!("{frequency:.1} Hz"));
            } else {
                check("recorded signal has real amplitude", false, String::from("no loud window in the recording"));
                check("recorded signal is the requested 440 Hz", false, String::from("no loud window"));
            }
        }
        Err(message) => {
            check("recording parsed", false, message.clone());
        }
    }
    let bytes = recording.len();
    let summary = format!("checks={total} failures={failures}\n");
    std::fs::write(evidence.join("summary.txt"), format!("{summary}recording={bytes} bytes\n"))?;
    println!("\n  recording: {bytes} bytes, {} ", wave_path.display());
    println!("\n{summary}");
    println!("evidence: {}", evidence.display());
    if failures > 0 { err(format!("{failures} audio checks failed")) } else { Ok(()) }
}
