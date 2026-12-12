//! End-to-end smoke test: boots the real image in QEMU, drives the emulated
//! PS/2 keyboard and mouse through QMP, and verifies the outcome from the
//! kernel's serial log and from screenshots.
//!
//! Nothing here is scripted *inside* the guest: every input event enters the
//! kernel through the emulated hardware and its interrupt handlers, exactly as
//! it would from a physical keyboard and mouse.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use crate::qemu;
use crate::util::{self, Result, err};

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
    pub keep_running: bool,
    /// Boot a kernel that deliberately faults (`pagefault` or `stack-overflow`).
    pub fault: Option<String>,
    /// End the scenario with a restart (verifies the reset path) instead of a shutdown.
    pub reboot: bool,
    /// Run a preserved image without rebuilding the changing source tree.
    pub existing_image: Option<PathBuf>,
    pub resolution: Option<(u32, u32)>,
    pub graphical_apps: bool,
    pub visual: bool,
    /// Run the focused desktop/Files real-input interaction scenario.
    pub interactions: bool,
    pub ux: bool,
    pub shots: bool,
    /// With `shots`: run the liquid-glass animation and material tour instead.
    pub liquid: bool,
    pub productivity: bool,
    /// Run the Browser acceptance scenario.
    pub browser: bool,
    /// Boot the GUI attach-fault build and run the focused failure scenario.
    pub gui_fault: bool,
    /// Boot the disk-stall build: the driver must time out, reset and retry.
    pub disk_fault: bool,
    pub data_mib: u32,
    /// Attach the absolute pointer and drive the mouse with absolute events.
    pub absolute_pointer: bool,
}

/// Accumulates named checks so one failure does not hide the others.
pub(crate) struct Report {
    pub(crate) rows: Vec<(String, bool, String)>,
}

impl Report {
    pub(crate) fn check(&mut self, name: &str, ok: bool, detail: impl Into<String>) {
        let detail = detail.into();
        println!(
            "  [{}] {name}{}",
            if ok { "PASS" } else { "FAIL" },
            if detail.is_empty() { String::new() } else { format!(" - {detail}") }
        );
        self.rows.push((name.to_string(), ok, detail));
    }

    /// Records a check whose external prerequisite is absent. It is printed
    /// distinctly, is kept out of the ordinary failure count, and still forces a
    /// nonzero exit with the precise missing artifact, so the gate cannot report
    /// a false green.
    pub(crate) fn block(&mut self, name: &str, why: impl Into<String>) {
        let why = why.into();
        println!("  [BLOCKED] {name} - {why}");
        self.rows.push((name.to_string(), false, format!("BLOCKED: {why}")));
    }

    pub(crate) fn failures(&self) -> usize {
        self.rows.iter().filter(|(_, ok, detail)| !ok && !detail.starts_with("BLOCKED:")).count()
    }

    pub(crate) fn blocked(&self) -> usize {
        self.rows.iter().filter(|(_, ok, detail)| !ok && detail.starts_with("BLOCKED:")).count()
    }
}

/// A decoded P6 PPM screenshot.
pub(crate) struct Screenshot {
    pub(crate) width: usize,
    pub(crate) height: usize,
    rgb: Vec<u8>,
}

impl Screenshot {
    pub fn load(path: &Path) -> Result<Self> {
        let data = std::fs::read(path)?;
        Self::parse(&data)
    }

    fn parse(data: &[u8]) -> Result<Self> {
        // Header: "P6" whitespace width whitespace height whitespace maxval single-whitespace
        let mut pos = 0;
        let mut token = || -> Result<String> {
            while pos < data.len() && data[pos].is_ascii_whitespace() {
                pos += 1;
            }
            let start = pos;
            while pos < data.len() && !data[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if start == pos {
                return err("truncated PPM header");
            }
            Ok(String::from_utf8_lossy(&data[start..pos]).into_owned())
        };
        if token()? != "P6" {
            return err("not a binary PPM (P6)");
        }
        let width: usize = token()?.parse()?;
        let height: usize = token()?.parse()?;
        let maxval: usize = token()?.parse()?;
        if maxval != 255 {
            return err("unsupported PPM maxval");
        }
        pos += 1; // exactly one whitespace byte separates the header from the pixels
        let rgb = data.get(pos..pos + width * height * 3).ok_or("truncated PPM pixel data")?.to_vec();
        Ok(Self { width, height, rgb })
    }

    pub(crate) fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.width + x) * 3;
        [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
    }

    /// Fraction of sampled pixels that are not (nearly) black.
    pub(crate) fn lit_fraction(&self) -> f64 {
        let step = 7;
        let (mut lit, mut total) = (0usize, 0usize);
        for y in (0..self.height).step_by(step) {
            for x in (0..self.width).step_by(step) {
                let p = self.pixel(x, y);
                total += 1;
                if p.iter().any(|&c| c > 12) {
                    lit += 1;
                }
            }
        }
        lit as f64 / total.max(1) as f64
    }

    /// Number of distinct colours among sampled pixels (a flat fill gives 1).
    pub(crate) fn distinct_colors(&self) -> usize {
        let mut seen = std::collections::HashSet::new();
        for y in (0..self.height).step_by(3) {
            for x in (0..self.width).step_by(3) {
                seen.insert(self.pixel(x, y));
            }
        }
        seen.len()
    }

    /// Whether any pixel in the rectangle is close to `target`.
    pub(crate) fn contains_color(&self, x0: usize, y0: usize, x1: usize, y1: usize, target: [u8; 3], tol: u8) -> bool {
        self.count_color(x0, y0, x1, y1, target, tol) > 0
    }

    /// Number of pixels in the rectangle close to `target`.
    pub(crate) fn count_color(&self, x0: usize, y0: usize, x1: usize, y1: usize, target: [u8; 3], tol: u8) -> usize {
        (y0..y1.min(self.height))
            .map(|y| {
                (x0..x1.min(self.width))
                    .filter(|&x| {
                        let p = self.pixel(x, y);
                        (0..3).all(|c| p[c].abs_diff(target[c]) <= tol)
                    })
                    .count()
            })
            .sum()
    }

    /// Count of pixels that differ noticeably between two screenshots.
    pub(crate) fn diff_pixels(&self, other: &Screenshot) -> usize {
        if self.width != other.width || self.height != other.height {
            return usize::MAX;
        }
        self.rgb
            .as_chunks::<3>()
            .0
            .iter()
            .zip(other.rgb.as_chunks::<3>().0.iter())
            .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 8))
            .count()
    }
}

pub(crate) struct Guest {
    pub(crate) child: Child,
    serial: PathBuf,
    /// The mouse is an absolute device: positions are sent, not relative moves.
    pub(crate) absolute_pointer: bool,
}

/// Failure logs kept at most; the oldest are removed beyond this so repeated runs cannot fill the disk.
const MAX_KEPT_FAILURE_LOGS: usize = 24;

impl Guest {
    pub(crate) fn log(&self) -> String {
        std::fs::read(&self.serial).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
    }

    /// Copies the serial log to `build/failures/` (bounded in number) and returns what a timeout error
    /// should add: the guest's own clock at its last log line, the kernel's self-test diagnostic if it
    /// printed one, and where the log was kept. The guest clock against the host time tells a stalled
    /// guest from a missing marker.
    pub(crate) fn failure_context(&self, log: &str, what: &str) -> String {
        let last_stamp = log.lines().rev().find_map(|l| l.strip_prefix('[')?.split(']').next()?.trim().parse::<f64>().ok());
        let mut text = match last_stamp {
            Some(t) => format!("guest clock at its last log line: {t:.1} s"),
            None => String::from("the guest logged nothing with a time stamp"),
        };
        if let Some(line) = log.lines().find(|l| l.contains("userspace not verified after")) {
            text += &format!("; kernel self-test diagnostic: {}", line.split("selftest:").nth(1).unwrap_or(line).trim());
        }
        let dir = util::build_dir().join("failures");
        if std::fs::create_dir_all(&dir).is_ok() {
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let slug: String = what.chars().filter(|c| c.is_ascii_alphanumeric()).take(24).collect();
            let kept = dir.join(format!("{stamp}-{slug}.log"));
            if std::fs::write(&kept, log).is_ok() {
                text += &format!("; serial log kept at {}", kept.display());
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    let mut files: Vec<_> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
                    files.sort();
                    let excess = files.len().saturating_sub(MAX_KEPT_FAILURE_LOGS);
                    for old in files.into_iter().take(excess) {
                        let _ = std::fs::remove_file(old);
                    }
                }
            }
        }
        text
    }

    pub(crate) fn wait_for(&mut self, needle: &str, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            let log = self.log();
            if log.contains(needle) {
                return Ok(());
            }
            if needle.starts_with("stoatmc ") && log.contains("stoatmc FAILED") {
                return err(format!("native StoatMC reported failure before {needle:?}"));
            }
            if let Some(status) = self.child.try_wait()? {
                return err(format!(
                    "QEMU exited ({status}) before {needle:?} appeared in the serial log; {}",
                    self.failure_context(&log, needle)
                ));
            }
            if Instant::now() >= deadline {
                return err(format!(
                    "timed out after {:.0} s waiting for {needle:?} in the serial log; {}",
                    timeout.as_secs_f64(),
                    self.failure_context(&log, needle)
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Guest {
    /// Waits for `needle` to appear in the part of the log after byte `from`
    /// and returns that part of the log.
    pub(crate) fn wait_after(&mut self, from: usize, needle: &str, timeout: Duration) -> Result<String> {
        let started = Instant::now();
        let deadline = started + timeout;
        loop {
            let log = self.log();
            let tail = tail_from(&log, from);
            if needle.starts_with("stoatmc ") && tail.contains("stoatmc FAILED") {
                return err(format!("native StoatMC reported failure before {needle:?}"));
            }
            if let Some(position) = tail.find(needle) {
                // The serial file is read while the guest is still writing it, so
                // the match can be a line's first half. Callers parse the rest
                // of the line; give the guest a moment to finish writing it.
                if !tail[position..].contains('\n') {
                    for _ in 0..20 {
                        std::thread::sleep(Duration::from_millis(50));
                        let log = self.log();
                        if tail_from(&log, from).get(position..).is_some_and(|rest| rest.contains('\n')) {
                            break;
                        }
                    }
                    let log = self.log();
                    return Ok(tail_from(&log, from).to_string());
                }
                return Ok(tail.to_string());
            }
            if let Some(status) = self.child.try_wait()? {
                return err(format!("QEMU exited ({status}) while waiting for {needle:?}; {}", self.failure_context(&log, needle)));
            }
            if Instant::now() >= deadline {
                let last: Vec<&str> = tail.lines().rev().take(4).collect();
                return err(format!(
                    "timed out after {:.0} s waiting for {needle:?} (searched {} of {} log bytes; last lines, newest first: {last:?}); {}",
                    started.elapsed().as_secs_f64(),
                    tail.len(),
                    log.len(),
                    self.failure_context(&log, needle)
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// The part of `log` written after byte offset `from`.
///
/// Offsets are taken as `log.len()` of a lossily decoded serial capture. If the
/// capture ended inside a multi-byte character at that moment, the decoder's
/// replacement character has a different length than the completed character,
/// so the same offset can later fall inside a character. Slicing there would
/// fail, and a wait that treated that as "not found" would time out even
/// though the line is present. Move forward to the next character boundary
/// instead; at most three bytes of the line at the offset are skipped, never
/// the newer lines a caller is waiting for.
pub(crate) fn tail_from(log: &str, from: usize) -> &str {
    let mut start = from.min(log.len());
    while !log.is_char_boundary(start) {
        start += 1;
    }
    &log[start..]
}

impl Drop for Guest {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let fault_feature = match opts.fault.as_deref() {
        None => None,
        Some("pagefault") => Some("fault-test-pagefault"),
        Some("stack-overflow") => Some("fault-test-stack-overflow"),
        Some("oom") => Some("fault-test-oom"),
        Some(other) => return err(format!("unknown --fault {other:?}; use pagefault, stack-overflow or oom")),
    };
    let mut features: Vec<&str> = fault_feature.into_iter().collect();
    if opts.disk_fault {
        features.push("fault-test-disk");
    }
    if opts.gui_fault {
        features.push("fault-test-gui-attach");
    } else if !opts.graphical_apps && !opts.interactions && !opts.ux && !opts.shots && !opts.browser && !opts.productivity {
        features.push("legacy-desktop");
    }
    let image = match &opts.existing_image {
        Some(path) if path.is_file() => path.canonicalize()?,
        Some(path) => return err(format!("boot image does not exist: {}", path.display())),
        None if opts.browser => {
            crate::set_image_profile(crate::ImageProfile::Product);
            // The test CA is trusted only by this image, in the system certificate directory.
            let ca = crate::scenario06::test_ca_der()?;
            crate::build_image_with_resources(
                opts.release,
                &features,
                opts.resolution,
                &[],
                &[],
                Some("stoatos-browser.img"),
                &[("/etc/ssl/certs/stoat-test-ca.der".to_string(), ca)],
            )?
        }
        None if opts.interactions => {
            crate::set_image_profile(crate::ImageProfile::Product);
            crate::build_image_at_resolution(opts.release, &features, opts.resolution)?
        }
        None if opts.ux => {
            // The usability image carries the two measurement probes and the
            // desktop fixture resources. It is booted at 512 MiB or more, so the
            // 128 MiB product module budget does not apply; product and
            // bootlimit builds still enforce it.
            crate::LARGE_PAYLOAD_OK.store(opts.memory_mib >= 512, std::sync::atomic::Ordering::Relaxed);
            crate::set_image_profile(crate::ImageProfile::Ux);
            crate::build_image_with_resources(
                opts.release,
                &features,
                opts.resolution,
                &[],
                &[],
                None,
                &crate::scenario04::fixture_resources()?,
            )?
        }
        None if opts.shots => {
            // The screenshot tour opens documents, pictures and archives from
            // the same ordinary user files the UX suite uses.
            crate::LARGE_PAYLOAD_OK.store(opts.memory_mib >= 512, std::sync::atomic::Ordering::Relaxed);
            crate::set_image_profile(crate::ImageProfile::Ux);
            crate::build_image_with_resources(
                opts.release,
                &features,
                opts.resolution,
                &[],
                &[],
                Some("stoatos-shots.img"),
                &crate::scenario04::fixture_resources()?,
            )?
        }
        None if opts.graphical_apps && !opts.gui_fault && !opts.disk_fault => {
            // Graphical smoke includes the external probe programs. Keep that
            // larger fixture separate from the standard 128 MiB product image.
            crate::LARGE_PAYLOAD_OK.store(opts.memory_mib >= 512, std::sync::atomic::Ordering::Relaxed);
            crate::build_image_with_apps(opts.release, &features, opts.resolution, &[], &[], Some("stoatos-smoke02.img"))?
        }
        None if !opts.graphical_apps && !opts.gui_fault && !opts.disk_fault => {
            // The classic smoke test only launches the boot self-test and
            // product programs. The full probe set belongs to the specialised
            // graphical and fault suites and does not fit at 128 MiB.
            crate::set_image_profile(crate::ImageProfile::Product);
            crate::build_image_at_resolution(opts.release, &features, opts.resolution)?
        }
        None => crate::build_image_at_resolution(opts.release, &features, opts.resolution)?,
    };
    let build = util::build_dir();
    let boot_hash = util::sha256_hex(&std::fs::read(&image)?);
    let label = format!(
        "{}-{}-{}m-{}{}",
        if opts.release { "release" } else { "debug" },
        if opts.tcg { "tcg" } else { "auto" },
        opts.memory_mib,
        opts.fault.as_deref().unwrap_or(if opts.existing_image.is_some() {
            "baseline-v01"
        } else if opts.gui_fault {
            "gui-fault"
        } else if opts.disk_fault {
            "disk-fault"
        } else if opts.visual {
            "visual"
        } else if opts.graphical_apps {
            "desktop02"
        } else if opts.interactions {
            "interactions"
        } else if opts.ux {
            "ux"
        } else if opts.shots && opts.liquid {
            "liquid"
        } else if opts.shots {
            "shots"
        } else if opts.browser {
            "browser"
        } else if opts.productivity {
            "productivity"
        } else {
            "legacy-desktop"
        }),
        if opts.reboot { "-reboot" } else { "" }
    );
    let label = format!("{label}-disk{}m", opts.data_mib);
    let label = if let Some((w, h)) = opts.resolution { format!("{label}-{w}x{h}") } else { label };
    let mut evidence_dir = build.join("validation").join(&label);
    let mut run = 1;
    while evidence_dir.exists() {
        run += 1;
        evidence_dir = build.join("validation").join(format!("{label}-run{run}"));
    }
    std::fs::create_dir_all(&evidence_dir)?;
    let shots = evidence_dir.join("screenshots");
    std::fs::create_dir_all(&shots)?;
    let serial = build.join("smoke-serial.log");
    let _ = std::fs::remove_file(&serial);
    // Every smoke scenario starts with a new, isolated writable disk. A second
    // VM below must reuse this exact image to prove persistence across reboot.
    let mut data_image = evidence_dir.join("data.img");
    let mut attempt = 1;
    while data_image.exists() {
        attempt += 1;
        data_image = evidence_dir.join(format!("data-{attempt}.img"));
    }
    crate::image::ensure_data_image_mib(&data_image, opts.data_mib)?;
    let js_helper = if opts.browser { crate::scenario06::install_js_helper(&data_image)? } else { true };
    let audio_wav = opts.browser.then(|| evidence_dir.join("audio.wav"));
    if let Some(path) = &audio_wav {
        let _ = std::fs::remove_file(path);
        // SAFETY: the validation lock is held and QEMU is not spawned yet.
        unsafe { std::env::set_var("STOATOS_AUDIO_WAV", path) };
    }

    let config = qemu::Config {
        network: true,
        image: image.clone(),
        data_image: data_image.clone(),
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        absolute_pointer: opts.absolute_pointer,
    };
    println!("booting StoatOS in QEMU (headless{})...", if opts.absolute_pointer { ", absolute pointer" } else { "" });
    let child = qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut guest = Guest { child, serial, absolute_pointer: opts.absolute_pointer };
    let mut report = Report { rows: Vec::new() };

    let outcome = match opts.fault.as_deref() {
        Some(kind) => crate::scenario::run_fault(&mut guest, &shots, &mut report, kind),
        None if opts.gui_fault => crate::gui_fault::run(&mut guest, &shots, &mut report),
        None if opts.interactions => crate::scenario03::run(&mut guest, &shots, &mut report, opts.reboot),
        None if opts.ux => crate::scenario04::run(&mut guest, &shots, &mut report, opts.reboot),
        None if opts.shots && opts.liquid => crate::scenario16::run(&mut guest, &shots, &mut report),
        None if opts.shots => crate::scenario05::run(&mut guest, &shots, &mut report),
        None if opts.browser => crate::scenario06::run(&mut guest, &shots, &mut report, js_helper),
        None if opts.productivity => crate::scenario08::run(&mut guest, &shots, &mut report),
        None if opts.visual => crate::scenario02::run_visual(&mut guest, &shots, &mut report),
        None if opts.graphical_apps => crate::scenario02::run(&mut guest, &shots, &mut report, opts.reboot),
        None => crate::scenario::run(&mut guest, &shots, &mut report, opts.reboot),
    };
    if let Err(e) = &outcome {
        report.check("scenario completed", false, e.to_string());
        println!("\n--- serial log tail ---");
        let log = guest.log();
        for line in log.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev() {
            println!("{line}");
        }
    }
    if opts.disk_fault && outcome.is_ok() {
        let log = guest.log();
        let stalled = log.contains("fault-test-disk: stalling the device");
        let recovered = log.contains("request timed out; device reset and queue rebuilt");
        report.check(
            "the stalled disk was detected, reset and retried while the scenario kept passing",
            stalled && recovered,
            format!("stall injected={stalled} device reset={recovered}"),
        );
    }
    if opts.keep_running && report.failures() > 0 {
        println!("--no-selftest-exit: leaving QEMU running; press Enter to stop it");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    drop(guest); // release all handles to the disk before starting another VM
    let mut second_boot_run = false;
    if opts.fault.is_none() && !opts.gui_fault && !opts.visual && !opts.shots && !opts.productivity && report.failures() == 0 {
        let serial = build.join("smoke-reboot-serial.log");
        let _ = std::fs::remove_file(&serial);
        let config = qemu::Config {
            network: true,
            image,
            data_image,
            memory_mib: opts.memory_mib,
            headless: true,
            accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
            serial: qemu::Serial::File(serial.clone()),
            qmp_stdio: true,
            absolute_pointer: opts.absolute_pointer,
        };
        println!("booting a second StoatOS VM with the same writable disk...");
        let child = qemu::command(&config)?.spawn()?;
        second_boot_run = true;
        let mut guest = Guest { child, serial, absolute_pointer: opts.absolute_pointer };
        let outcome = if opts.interactions {
            crate::scenario03::run_persistence(&mut guest, &shots, &mut report)
        } else if opts.ux {
            crate::scenario04::run_persistence(&mut guest, &shots, &mut report)
        } else if opts.browser {
            crate::scenario06::run_persistence(&mut guest, &shots, &mut report)
        } else if opts.graphical_apps {
            crate::scenario02::run_persistence(&mut guest, &shots, &mut report)
        } else {
            crate::scenario::run_persistence(&mut guest, &shots, &mut report)
        };
        if let Err(e) = outcome {
            report.check("persistence reboot scenario completed", false, e.to_string());
            for line in guest.log().lines().rev().take(25).collect::<Vec<_>>().into_iter().rev() {
                println!("{line}");
            }
        }
    }
    if audio_wav.is_some() {
        // SAFETY: no QEMU child remains alive and the validation lock is held.
        unsafe { std::env::remove_var("STOATOS_AUDIO_WAV") };
    }
    println!("\n{} checks, {} failed, {} blocked", report.rows.len(), report.failures(), report.blocked());
    println!("screenshots: {}", shots.display());
    let mut evidence = format!(
        "StoatOS QEMU integration: {} checks, {} failed, {} blocked\nprofile={} tcg={} memory={} MiB fault={:?} reboot={}\n        userspace_graphics={} interactions={} resolution={:?} data_size={} MiB second_boot={}\nboot_image_sha256={}\n",
        report.rows.len(),
        report.failures(),
        report.blocked(),
        if opts.release { "release" } else { "debug" },
        opts.tcg,
        opts.memory_mib,
        opts.fault,
        opts.reboot,
        opts.graphical_apps,
        opts.interactions,
        opts.resolution,
        opts.data_mib,
        second_boot_run,
        boot_hash
    );
    for (name, ok, detail) in &report.rows {
        let status = if *ok {
            "PASS"
        } else if detail.starts_with("BLOCKED:") {
            "BLOCKED"
        } else {
            "FAIL"
        };
        evidence.push_str(&format!("[{status}] {name} {detail}\n"));
    }
    let scenario_name = opts
        .fault
        .as_deref()
        .or(opts.gui_fault.then_some("gui-fault"))
        .or(opts.interactions.then_some("interactions"))
        .unwrap_or("desktop");
    std::fs::write(build.join(format!("test-results-{scenario_name}.txt")), &evidence)?;
    // Retain each configuration's real logs/screenshots when subsequent debug,
    // release, low-memory and fault runs update the convenient latest paths.
    std::fs::write(evidence_dir.join("results.txt"), evidence)?;
    std::fs::copy(build.join("smoke-serial.log"), evidence_dir.join("serial.log"))?;
    if second_boot_run && build.join("smoke-reboot-serial.log").is_file() {
        std::fs::copy(build.join("smoke-reboot-serial.log"), evidence_dir.join("reboot-serial.log"))?;
    }
    let latest_shots = build.join("screenshots");
    std::fs::create_dir_all(&latest_shots)?;
    for entry in std::fs::read_dir(&shots)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let belongs_to_scenario = opts.fault.as_deref().map_or(!name.starts_with("fault-"), |kind| name == format!("fault-{kind}.png"));
        if belongs_to_scenario && entry.path().extension().is_some_and(|e| e == "png") {
            std::fs::copy(entry.path(), latest_shots.join(entry.file_name()))?;
        }
    }
    println!("test evidence: {}", evidence_dir.display());
    // Every run creates a fresh writable disk. Keep the newest evidence per
    // configuration and a bounded amount of disposable artifacts, so repeated
    // suites cannot grow build/ without limit. The validation lock is held.
    crate::prune::compact_after_test();
    if let Some((name, _, detail)) = report.rows.iter().find(|(_, ok, detail)| !ok && detail.starts_with("BLOCKED:")) {
        return err(format!("{name}: {}", detail.trim_start_matches("BLOCKED: ")));
    }
    if report.failures() > 0 {
        return err("smoke test failed");
    }
    Ok(())
}

/// Boots a deployed external application and checks its own serial markers.
/// The app is expected to log `<name> WINDOW ...` while its window is painted,
/// then `<name> PASS ...` before exiting. The screenshot is captured between
/// those markers, so this is evidence of a rendered window and not just a
/// successful ELF load.
pub(crate) fn run_native_demo(image: PathBuf, app: &str, tcg: bool, memory_mib: u32, data_mib: u32) -> Result<()> {
    let evidence = util::build_dir().join("native");
    std::fs::create_dir_all(&evidence)?;
    let serial = evidence.join(format!("{app}-serial.log"));
    let _ = std::fs::remove_file(&serial);
    let data_image = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data_image, data_mib)?;
    let screenshot = evidence.join(format!("{app}.png"));
    let config = qemu::Config {
        network: true,
        image,
        data_image,
        memory_mib,
        headless: true,
        accel: if tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        absolute_pointer: true,
    };
    println!("booting the external-app image in QEMU (headless)...");
    let mut child = qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let mut guest = Guest { child, serial: serial.clone(), absolute_pointer: true };
    let outcome = (|| -> Result<()> {
        guest.wait_for(&format!("{app} WINDOW"), Duration::from_secs(120))?;
        qmp.screendump(&screenshot, "png")?;
        guest.wait_for(&format!("{app} PASS"), Duration::from_secs(60))?;
        let pid = native_pid(&guest.log(), app).ok_or("external app spawn missing")?;
        guest.wait_for(&format!("process: exit pid={pid} {app} status=0"), Duration::from_secs(30))?;
        guest.wait_for(&format!("process: reaped pid={pid} {app} freed_frames="), Duration::from_secs(30))?;
        let log = guest.log();
        if log.contains("KERNEL EXCEPTION") {
            return err("the kernel reported an exception during the external-app run");
        }
        Ok(())
    })();
    qmp.quit();
    std::thread::sleep(Duration::from_millis(300));
    let log = guest.log();
    drop(guest);
    let result = match &outcome {
        Ok(()) => "PASS",
        Err(_) => "FAIL",
    };
    let evidence_text = format!(
        "StoatOS external app: {result}\napp={app}\nmemory={memory_mib} MiB\nserial={}\nscreenshot={}\n",
        serial.display(),
        screenshot.display()
    );
    std::fs::write(evidence.join(format!("{app}-result.txt")), evidence_text)?;
    if let Err(error) = outcome {
        for line in log.lines().rev().take(30).collect::<Vec<_>>().into_iter().rev() {
            println!("{line}");
        }
        return err(format!("external app verification failed: {error}"));
    }
    println!("external app PASS: screenshot {}", screenshot.display());
    println!("external app evidence: {}", evidence.display());
    Ok(())
}

/// Exercises the real native game component, input hardware, launcher and
/// persistent viewer state across process exit and a complete second VM boot.
pub(crate) fn run_native_game(image: PathBuf, tcg: bool, memory_mib: u32, data_mib: u32) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let label = format!("stoatmc-{}-{memory_mib}m", if tcg { "tcg" } else { "auto" });
    let base = util::build_dir().join("validation");
    let mut evidence = base.join(&label);
    let mut attempt = 1;
    while evidence.exists() {
        attempt += 1;
        evidence = base.join(format!("{label}-run{attempt}"));
    }
    let shots = evidence.join("screenshots");
    std::fs::create_dir_all(&shots)?;
    let data_image = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data_image, data_mib)?;
    let boot_hash = util::sha256_hex(&std::fs::read(&image)?);
    let mut report = Report { rows: Vec::new() };
    for boot in 0..2 {
        let serial = evidence.join(if boot == 0 { "serial.log" } else { "reboot-serial.log" });
        let config = qemu::Config {
            network: true,
            image: image.clone(),
            data_image: data_image.clone(),
            memory_mib,
            headless: true,
            accel: if tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
            serial: qemu::Serial::File(serial.clone()),
            qmp_stdio: true,
            absolute_pointer: true,
        };
        println!("booting StoatMC validation VM {}...", boot + 1);
        let child = qemu::command(&config)?.spawn()?;
        let mut guest = Guest { child, serial, absolute_pointer: true };
        if let Err(error) = validate_game_boot(&mut guest, &shots, &mut report, boot != 0) {
            report.check("native game scenario completed", false, error.to_string());
            for line in guest.log().lines().rev().take(30).collect::<Vec<_>>().into_iter().rev() {
                println!("{line}");
            }
        }
        // Guest::drop kills and waits, releasing every writable disk handle
        // before the second emulator opens the same persistent volume.
        drop(guest);
        if report.failures() != 0 {
            break;
        }
    }
    let mut result = format!(
        "StoatOS StoatMC: {} checks, {} failed\nmemory={memory_mib} MiB\nboot_image_sha256={boot_hash}\n",
        report.rows.len(),
        report.failures()
    );
    for (name, ok, detail) in &report.rows {
        result.push_str(&format!("[{}] {name} {detail}\n", if *ok { "PASS" } else { "FAIL" }));
    }
    std::fs::write(evidence.join("results.txt"), result)?;
    println!("StoatMC evidence: {}", evidence.display());
    crate::prune::compact_after_test();
    if report.failures() != 0 {
        return err("StoatMC native validation failed");
    }
    Ok(())
}

fn validate_game_boot(guest: &mut Guest, shots: &Path, report: &mut Report, reboot: bool) -> Result<()> {
    use crate::scenario::{Driver, find_window, parse_layout};
    guest.wait_for("stoatmc WINDOW", Duration::from_secs(180))?;
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    if reboot {
        guest.wait_for("stoatmc RELOAD", Duration::from_secs(30))?;
    }
    let layout = parse_layout(&guest.log())?;
    let qmp = qemu::Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    d.report.check(if reboot { "native state reloaded after VM reboot" } else { "external StoatMC ELF painted a shared window" }, true, "");
    let pid = native_pid(&d.guest.log(), "stoatmc").ok_or("no native StoatMC process recorded")?;
    let window = find_window(&d.guest.log(), "StoatMC").ok_or("no StoatMC window recorded")?;
    let (x, y, w, h) = d.frame(window)?;
    let centre = (x + w / 2, y + (h + d.layout.title_h) / 2);
    d.click_at(centre)?;
    let before = d.shot(if reboot { "stoatmc-reboot-before-input" } else { "stoatmc-before-input" })?;
    let mark = d.mark();
    d.qmp.send_key(&["w"], 3000)?;
    d.guest.wait_after(mark, "stoatmc INPUT key W down", Duration::from_secs(30))?;
    d.guest.wait_after(mark, "stoatmc INPUT key W up", Duration::from_secs(30))?;
    d.guest.wait_after(mark, "stoatmc INPUT-FRAME", Duration::from_secs(30))?;
    d.guest.wait_for("stoatmc INPUT pointer", Duration::from_secs(30))?;
    let shot = d.shot(if reboot { "stoatmc-reboot" } else { "stoatmc-world" })?;
    d.report.check("native keyboard and pointer input", true, "QMP hardware events acknowledged by game");
    let changed = before.diff_pixels(&shot);
    d.report.check("world view responds to camera input", changed > 500, format!("{changed} changed pixels"));
    d.report.check("rendered frame has varied pixels", shot.distinct_colors() > 200, format!("{} sampled colors", shot.distinct_colors()));
    d.qmp.send_key(&["esc"], 40)?;
    d.guest.wait_for("stoatmc PASS", Duration::from_secs(90))?;
    wait_native_exit(d.guest, pid)?;
    d.report.check("native game saved and exited; address space reaped", true, format!("pid={pid}"));
    if !reboot {
        // Search then click the visible launcher row. This executes the exact
        // desktop launch path a user takes rather than a direct spawn syscall.
        let mark = d.mark();
        d.qmp.send_key(&["meta_l"], 30)?;
        d.qmp.type_text("stoatmc")?;
        d.guest.wait_after(mark, "launcher search \"stoatmc\" matches=1", Duration::from_secs(30))?;
        d.shot("stoatmc-launcher")?;
        d.click_at(d.layout.launcher_row0)?;
        d.guest.wait_after(mark, "stoatmc WINDOW", Duration::from_secs(120))?;
        d.guest.wait_after(mark, "stoatmc RELOAD", Duration::from_secs(30))?;
        let pid = native_pid(&d.guest.log(), "stoatmc").ok_or("launcher did not spawn StoatMC")?;
        d.report.check("launcher click ran StoatMC and restored its saved state", true, format!("pid={pid}"));
        d.shot("stoatmc-relaunched")?;
        d.qmp.send_key(&["esc"], 40)?;
        d.guest.wait_after(mark, "stoatmc PASS", Duration::from_secs(90))?;
        wait_native_exit(d.guest, pid)?;
    }
    let log = d.guest.log();
    d.report.check("kernel remains healthy after game termination", !log.contains("KERNEL EXCEPTION") && !log.contains("KERNEL PANIC"), "");
    d.qmp.quit();
    Ok(())
}

fn native_pid(log: &str, name: &str) -> Option<u64> {
    log.lines().rev().find_map(|line| {
        let rest = line.split("process: spawn pid=").nth(1)?;
        if !rest.split_whitespace().any(|word| word == name) {
            return None;
        }
        rest.split_whitespace().next()?.parse().ok()
    })
}

fn wait_native_exit(guest: &mut Guest, pid: u64) -> Result<()> {
    guest.wait_for(&format!("process: exit pid={pid} stoatmc status=0"), Duration::from_secs(30))?;
    guest.wait_for(&format!("process: reaped pid={pid} stoatmc freed_frames="), Duration::from_secs(30))?;
    Ok(())
}

/// `cargo xtask app-run`: boots a test image carrying `package`, installs it
/// from the Terminal, launches it from the launcher's search and reports
/// whether its window appeared. Implemented by the apps scenario.
pub fn run_app_package(package: PathBuf, id: &str, name: &str, tcg: bool, memory_mib: u32, data_mib: u32, release: bool) -> Result<()> {
    crate::scenario07::run_single(package, id, name, tcg, memory_mib, data_mib, release)
}

/// Starts a guest with one additional writable SATA image. Used only by the
/// installer acceptance gate: the image is a freshly-created disposable file,
/// never a host block device.
pub(crate) fn boot_guest_with_sata(
    image: PathBuf,
    data_image: PathBuf,
    sata_image: PathBuf,
    serial: PathBuf,
    memory_mib: u32,
    tcg: bool,
    absolute_pointer: bool,
) -> Result<Guest> {
    let _ = std::fs::remove_file(&serial);
    let config = qemu::Config {
        network: true,
        image,
        data_image,
        memory_mib,
        headless: true,
        accel: if tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        absolute_pointer,
    };
    let mut command = qemu::command_with_storage(&config, None, None, Some(&sata_image), None, false, false)?;
    let child = command.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    Ok(Guest { child, serial, absolute_pointer })
}

/// Starts a QEMU guest on `image` with `data_image` as its persistent disk,
/// logging the serial console to `serial`.
pub(crate) fn boot_guest(
    image: PathBuf,
    data_image: PathBuf,
    serial: PathBuf,
    memory_mib: u32,
    tcg: bool,
    absolute_pointer: bool,
) -> Result<Guest> {
    let _ = std::fs::remove_file(&serial);
    let config = qemu::Config {
        network: true,
        image,
        data_image,
        memory_mib,
        headless: true,
        accel: if tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        absolute_pointer,
    };
    let child = qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    Ok(Guest { child, serial, absolute_pointer })
}

#[cfg(test)]
mod tests {
    use super::tail_from;

    #[test]
    fn tail_is_everything_after_the_offset() {
        assert_eq!(tail_from("abc\ndef\n", 4), "def\n");
        assert_eq!(tail_from("abc", 0), "abc");
        assert_eq!(tail_from("abc", 3), "");
        assert_eq!(tail_from("abc", 99), "", "offsets past the end are clamped");
    }

    #[test]
    fn an_offset_inside_a_character_moves_to_the_next_boundary() {
        // "é" is two bytes; offset 1 would split it.
        let log = "é line\nnext line\n";
        assert!(log.get(1..).is_none(), "the situation this guards against");
        assert_eq!(tail_from(log, 1), " line\nnext line\n");
        // A three-byte character split at either interior byte.
        let log = "a—b";
        assert_eq!(tail_from(log, 2), "b");
        assert_eq!(tail_from(log, 3), "b");
    }
}
