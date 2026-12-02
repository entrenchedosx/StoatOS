//! Responsiveness and resource measurements (`cargo xtask perf`).
//!
//! Everything is measured inside the supported QEMU environment and says so.
//! Two clocks are used and never mixed in one number:
//!
//! * **guest** durations are differences between kernel log time stamps of two
//!   lines the guest wrote itself (for example the Terminal logging that it
//!   ran `open notes`, and the window manager logging the new window);
//! * **host** durations are wall-clock time on the machine running QEMU, used
//!   only where the guest has no log line for the start of the interval (boot
//!   and key presses), and they include QMP and polling overhead.
//!
//! Under TCG (software emulation) these are not real-hardware numbers and are
//! not extrapolated to any. Each measurement lists its sample count; a
//! distribution is summarised by minimum, median, 95th percentile and maximum.
use std::time::{Duration, Instant};

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout};
use crate::scenario08::{open_app, settle};
use crate::smoke::{Guest, Report};
use crate::util::{self, Result};

const PACKAGES: &str = "/usr/share/packages";
const BOOTS: usize = 3;
const LAUNCHES: usize = 5;
const INSTALLS: usize = 5;
const SWITCHES: usize = 10;

/// Kernel time stamp of a log line, in milliseconds.
fn stamp_ms(line: &str) -> Option<f64> {
    let inner = line.strip_prefix('[')?.split(']').next()?;
    Some(inner.trim().parse::<f64>().ok()? * 1000.0)
}

fn first_line_after<'a>(log: &'a str, from: usize, needle: &str) -> Option<&'a str> {
    log.get(from..)?.lines().find(|l| l.contains(needle))
}

#[derive(Clone, Debug, Default)]
struct Samples(Vec<f64>);

impl Samples {
    fn push(&mut self, v: f64) {
        self.0.push(v);
    }
    fn summary(&self) -> String {
        if self.0.is_empty() {
            return String::from("no samples");
        }
        let mut v = self.0.clone();
        v.sort_by(|a, b| a.total_cmp(b));
        let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
        format!("n={} min={:.1} median={:.1} p95={:.1} max={:.1}", v.len(), v[0], at(0.5), at(0.95), v[v.len() - 1])
    }
}

pub fn run(release: bool, tcg: bool, memory_mib: u32) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    // One small package for the installer measurement.
    let dir = util::build_dir().join("perf-e2e");
    let _ = std::fs::remove_dir_all(&dir);
    let project = dir.join("perf-app");
    crate::sdk::generate_with("perf-app", &project, "prefs")?;
    let package = crate::trust::sign(&std::fs::read(crate::sdk::package_project(&project, release)?)?)?;
    // The fixture package is signed by the validation publisher, and the image
    // must also trust the desktop publisher so the provisioned Help, Calculator
    // and About packages install.
    let resources = vec![(format!("{PACKAGES}/perf.sapp"), package.clone()), crate::desktoppkgs::validation_trust_resource()];
    // This fixture carries the packaged test app and boots at 1024 MiB. It is
    // not a product image, so it uses the documented large-fixture path rather
    // than claiming the 128 MiB product module budget fits an extra package.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let image = crate::build_image_with_resources(release, &[], None, &[], &[], Some("stoatos-perf.img"), &resources)?;
    let evidence = util::build_dir().join("validation").join("perf");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!(
        "configuration: {} build, {} MiB RAM, {}, 1280x800, 128 MiB data disk, package {} KiB",
        if release { "release" } else { "debug" },
        memory_mib,
        if tcg { "TCG (software emulation)" } else { "accel auto (TCG if no hardware acceleration is available)" },
        package.len() / 1024
    ));

    // ---- cold boots ----
    let mut boot_host = Samples::default();
    let mut boot_guest = Samples::default();
    for n in 0..BOOTS {
        let data = evidence.join(format!("boot{n}.img"));
        crate::image::ensure_data_image_mib(&data, 128)?;
        let started = Instant::now();
        let mut guest = crate::smoke::boot_guest(image.clone(), data, evidence.join(format!("boot{n}.log")), memory_mib, tcg, false)?;
        guest.wait_for("desktop ready", Duration::from_secs(180))?;
        let host_ms = started.elapsed().as_secs_f64() * 1000.0;
        let log = guest.log();
        let guest_ms = log.lines().find(|l| l.contains("desktop ready")).and_then(stamp_ms).unwrap_or(0.0);
        boot_host.push(host_ms);
        boot_guest.push(guest_ms);
        let _ = guest.child.kill();
        let _ = guest.child.wait();
    }
    lines.push(format!("cold boot to desktop ready, host wall clock incl. QEMU start (ms): {}", boot_host.summary()));
    lines.push(format!("cold boot to desktop ready, guest kernel clock (ms): {}", boot_guest.summary()));

    // ---- one long session for the rest ----
    let data = evidence.join("session.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    let mut guest = crate::smoke::boot_guest(image, data, evidence.join("session.log"), memory_mib, tcg, false)?;
    let outcome = session(&mut guest, &evidence, &mut lines);
    let _ = guest.child.kill();
    let _ = guest.child.wait();
    outcome?;

    let report_path = evidence.join("perf.txt");
    std::fs::write(&report_path, lines.join("\n") + "\n")?;
    println!("\n{}", lines.join("\n"));
    println!("\nreport: {}", report_path.display());
    util::remove_disposable_images(&evidence);
    Ok(())
}

fn session(guest: &mut Guest, evidence: &std::path::Path, lines: &mut Vec<String>) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(180))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut report = Report { rows: Vec::new() };
    let mut d = Driver { guest, qmp, layout, shots: evidence.join("screenshots"), report: &mut report };
    settle();

    // ---- application launch latency and private memory ----
    let apps = [
        ("open notes", "Notes", "stoat-notes"),
        ("open files", "Files", "stoat-files"),
        ("open calculator", "Calculator", "stoat-calculator"),
        ("open help", "Help", "stoat-help"),
        ("open settings", "Settings", "stoat-settings"),
        ("open processes", "Processes", "stoat-processes"),
    ];
    for (command, title, process) in apps {
        let mut latency = Samples::default();
        let mut memory = Samples::default();
        for _ in 0..LAUNCHES {
            let mark = d.mark();
            let win = open_app(&mut d, terminal, command, title)?;
            let log = d.guest.log();
            let typed = first_line_after(&log, mark, &format!("terminal: exec: {command}")).and_then(stamp_ms);
            let opened = first_line_after(&log, mark, &format!("wm: open window {win} ")).and_then(stamp_ms);
            if let (Some(a), Some(b)) = (typed, opened) {
                latency.push(b - a);
            }
            // Close it and read how many frames the process gave back.
            let close_mark = d.mark();
            d.click_at(d.title_button(win, 0)?)?;
            let reaped = d.guest.wait_after(close_mark, &format!(" {process} freed_frames="), Duration::from_secs(20))?;
            if let Some(frames) =
                reaped.split("freed_frames=").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse::<f64>().ok())
            {
                memory.push(frames * 4.0);
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        lines.push(format!("launch {command}: Terminal runs the command -> window opened, guest clock (ms): {}", latency.summary()));
        lines.push(format!("memory returned when {process} exits, frames x 4 KiB (KiB): {}", memory.summary()));
    }

    // ---- installer completion ----
    let mut install = Samples::default();
    focus_terminal(&mut d, terminal)?;
    d.type_line(&format!("install {PACKAGES}/perf.sapp"))?;
    std::thread::sleep(Duration::from_secs(3));
    for _ in 0..INSTALLS {
        let mark = d.mark();
        d.type_line(&format!("install {PACKAGES}/perf.sapp --update"))?;
        d.guest.wait_after(mark, "installer: installed perf-app", Duration::from_secs(60))?;
        let log = d.guest.log();
        let typed = first_line_after(&log, mark, "terminal: exec: install").and_then(stamp_ms);
        let done = first_line_after(&log, mark, "installer: installed perf-app").and_then(stamp_ms);
        if let (Some(a), Some(b)) = (typed, done) {
            install.push(b - a);
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    lines.push(format!("install of a small package: Terminal runs the command -> installed, guest clock (ms): {}", install.summary()));

    // ---- window switching (host wall clock; the guest logs no key time) ----
    let mut switch = Samples::default();
    let mut notes = None;
    for command in ["open notes", "open files"] {
        let title = if command == "open notes" { "Notes" } else { "Files" };
        let win = open_app(&mut d, terminal, command, title)?;
        if command == "open notes" {
            notes = Some(win);
        }
    }
    for _ in 0..SWITCHES {
        let mark = d.mark();
        let started = Instant::now();
        d.qmp.send_key(&["alt", "tab"], 20)?;
        loop {
            if d.guest.log().get(mark..).is_some_and(|t| t.contains("desktop: switcher:")) {
                break;
            }
            if started.elapsed() > Duration::from_secs(10) {
                return Err("Alt+Tab never produced a switcher log line".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        switch.push(started.elapsed().as_secs_f64() * 1000.0);
        std::thread::sleep(Duration::from_millis(400));
    }
    lines.push(format!(
        "Alt+Tab: key sent over QMP -> switcher logged, HOST wall clock incl. QMP and 5 ms polling (ms): {}",
        switch.summary()
    ));

    // ---- dragging, from the desktop's own periodic log for just this phase ----
    // The guest logs a frame mean and worst frame per 2 s window; a drag is the
    // one workload where the compositor regenerates glass it cannot reuse, so it
    // gets its own phase instead of being averaged into the session.
    if let Some(win) = notes {
        crate::scenario02::focus(&mut d, win)?;
        let (fx, fy, fw, _) = d.frame(win)?;
        let from = d.title_point(win)?;
        let span_x = (d.layout.screen_w - fw - 120).max(120);
        let (x0, y0) = (fx.min(d.layout.screen_w - fw - 140).max(40), fy.max(d.layout.panel_h + 40));
        let mark = d.mark();
        d.goto(from)?;
        d.qmp.mouse_button("left", true)?;
        std::thread::sleep(Duration::from_millis(80));
        // Long enough that the drag itself covers several one-second windows:
        // a three-sample median says nothing about frame consistency.
        let steps = 400;
        // The held pointer travels by its delta. Re-aiming it with `goto` would
        // park it in the top-left corner between steps, which is a real pointer
        // position: the window would be dragged into the corner and back on
        // every step, sweeping the whole screen and raising the maximise
        // preview. That is not a drag, and it made the frame cost a measurement
        // of the corner trip rather than of dragging.
        let mut at = from;
        for i in 1..=steps {
            let t = i as f64 / steps as f64;
            let across = (t * 2.0 * span_x as f64) as i32;
            let across = if across > span_x { 2 * span_x - across } else { across };
            let bob = ((t * 2.0 * std::f64::consts::PI).sin() * 40.0) as i32;
            let target = (x0 + across, y0 + 60 + bob);
            d.drag_to(at, target)?;
            at = target;
            std::thread::sleep(Duration::from_millis(16));
        }
        d.qmp.mouse_button("left", false)?;
        std::thread::sleep(Duration::from_millis(300));
        let log = d.guest.log();
        let phase = log.get(mark..).unwrap_or_default();
        let mut means = Samples::default();
        let mut maxes = Samples::default();
        for line in phase.lines().filter(|l| l.contains("desktop: compose:")) {
            let number = |key: &str| line.split(key).nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse::<f64>().ok());
            if let (Some(mean), Some(max)) = (number("mean "), number("max ")) {
                means.push(mean);
                maxes.push(max);
            }
        }
        let reused: Vec<u64> = phase
            .lines()
            .filter(|l| l.contains("glass cache:"))
            .filter_map(|l| l.split("glass cache: ").nth(1)?.split(' ').next()?.parse().ok())
            .collect();
        // Where the drag frame goes. The stage lines are per painted frame for
        // the second they cover, so during the drag they describe drag frames:
        // painting is not the whole frame, and the gap is the interesting part.
        let staged = |key: &str| -> Vec<f64> {
            phase
                .lines()
                .filter(|l| l.contains("desktop: paint:"))
                .filter_map(|l| l.split(key).nth(1)?.split_whitespace().next()?.trim_end_matches([',', ')']).parse().ok())
                .collect()
        };
        let mut paint_means = Samples::default();
        for line in phase.lines().filter(|l| l.contains("desktop: compose:")) {
            if let Some(us) = line.split("paint max ").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse::<f64>().ok())
            {
                paint_means.push(us);
            }
        }
        let mut pixels = Samples::default();
        for line in phase.lines().filter(|l| l.contains("desktop: compose:")) {
            if let Some(px) = line
                .split(" px/frame")
                .next()
                .and_then(|r| r.split_whitespace().next_back())
                .and_then(|n| n.replace(',', "").parse::<f64>().ok())
            {
                pixels.push(px);
            }
        }
        let mean_of = |values: &[f64]| -> f64 { if values.is_empty() { 0.0 } else { values.iter().sum::<f64>() / values.len() as f64 } };
        let (backdrop, windows, chrome) = (staged("backdrop "), staged("windows "), staged("chrome "));
        let shadow = staged("(shadow ");
        let glass = staged(", glass ");
        let content = staged(", content ");
        let light = staged(", light");
        let occlusion = staged(", occlusion ");
        let extra = staged(", extra ");
        // Which overlay the old "extra" term is: a dock-bound window, the
        // picture of a closing window, or the snap preview.
        let (dock_us, ghost_us, snap_us) = (staged(" dock "), staged(" ghosts "), staged(" snap "));
        // And what the window loop itself costs, versus the setup inside a
        // window's own paint: between them they account for every microsecond
        // of the `windows` total that the four stages do not.
        let (scan_us, setup_us, rects) = (staged(", scan "), staged(", setup "), staged(", rects "));
        lines.push(format!(
            "window drag, overlay split per frame (us): dock {:.0}, ghosts {:.0}, snap {:.0}",
            mean_of(&dock_us),
            mean_of(&ghost_us),
            mean_of(&snap_us)
        ));
        lines.push(format!(
            "window drag, window loop per frame (us): scan {:.0}, setup {:.0}, paint calls per frame {:.1}",
            mean_of(&scan_us),
            mean_of(&setup_us),
            mean_of(&rects)
        ));
        let (damage_rects, damage_px, damage_bound) = (staged(", damage "), staged(" rect(s) "), staged(" px in "));
        lines.push(format!(
            "window drag, damage per frame: {:.1} rect(s), {:.0} px, bounding box {:.0} px",
            mean_of(&damage_rects),
            mean_of(&damage_px),
            mean_of(&damage_bound)
        ));
        let input_series = |key: &str| -> Vec<f64> {
            phase
                .lines()
                .filter(|l| l.contains("desktop: input:"))
                .filter_map(|l| l.split(key).nth(1)?.split_whitespace().next()?.parse().ok())
                .collect()
        };
        // Each guest line reports one second's percentiles; the mean of those
        // is quoted, so the number is not a single second's luck.
        let hop = |label: &str, keys: [&str; 3]| -> String {
            let (median, p95, worst) = (mean_of(&input_series(keys[0])), mean_of(&input_series(keys[1])), mean_of(&input_series(keys[2])));
            format!("{label}: p50 {median:.0}, p95 {p95:.0}, max {worst:.0}")
        };
        lines.push(format!(
            "window drag, pointer arrival to window moving (us): {}",
            hop("arrival->geometry", ["pointer->geometry p50 ", "pointer->geometry p95 ", "pointer->geometry max "])
        ));
        lines.push(format!(
            "window drag, window moving to pixels on screen (us): {}",
            hop("geometry->present", ["geometry->present p50 ", "geometry->present p95 ", "geometry->present max "])
        ));
        lines.push(format!("window drag, paint max per 2 s window (us): {}", paint_means.summary()));
        lines.push(format!("window drag, damaged pixels per painted frame (px): {}", pixels.summary()));
        lines.push(format!(
            "window drag, stage means per painted frame (us): backdrop {:.0}, windows {:.0} (shadow {:.0}, glass {:.0}, content {:.0}, light {:.0}, occlusion {:.0}, extra {:.0}), chrome {:.0}",
            mean_of(&backdrop),
            mean_of(&windows),
            mean_of(&shadow),
            mean_of(&glass),
            mean_of(&content),
            mean_of(&light),
            mean_of(&occlusion),
            mean_of(&extra),
            mean_of(&chrome)
        ));
        // Which part of the shell chrome the time belongs to.
        let chrome_part = || -> Vec<f64> {
            let mut sums = [0f64; 8];
            let mut n = 0f64;
            for line in phase.lines().filter(|l| l.contains("desktop: chrome:")) {
                if let Some(rest) = line.split("dock ").nth(1) {
                    let quad: Vec<f64> = rest.split_whitespace().next().unwrap_or("").split('+').filter_map(|v| v.parse().ok()).collect();
                    if quad.len() == 4 {
                        sums[1] += quad[0];
                        sums[2] += quad[1];
                        sums[3] += quad[2];
                        sums[4] += quad[3];
                        let one = |key: &str| -> f64 {
                            line.split(key).nth(1).and_then(|r| r.split_whitespace().next()).and_then(|v| v.parse().ok()).unwrap_or(0.0)
                        };
                        sums[0] += one("chrome: panel ");
                        sums[5] += one(", overlays ");
                        sums[6] += one(", drag ");
                        sums[7] += one(", cursor ");
                        n += 1.0;
                    }
                }
            }
            sums.iter().map(|v| if n == 0.0 { 0.0 } else { v / n }).collect()
        };
        let chrome_split = chrome_part();
        lines.push(format!(
            "window drag, chrome per painted frame (us): panel {:.0}, dock shadow {:.0}, dock glass {:.0}, dock items {:.0}, dock light {:.0}, overlays {:.0}, drag {:.0}, cursor {:.0}",
            chrome_split[0],
            chrome_split[1],
            chrome_split[2],
            chrome_split[3],
            chrome_split[4],
            chrome_split[5],
            chrome_split[6],
            chrome_split[7]
        ));
        let gained = match (reused.first(), reused.last()) {
            (Some(first), Some(last)) => last.saturating_sub(*first),
            _ => 0,
        };
        lines.push(format!("window drag, frame mean per 2 s window (us): {}", means.summary()));
        lines.push(format!("window drag, worst frame per 2 s window (us): {}", maxes.summary()));
        lines.push(format!("window drag, glass pieces reused during the phase: {gained}"));
    }

    // ---- the snap preview, deliberately kept up ----
    // Reaching the top edge raises the maximise preview, which is a frosted card
    // over most of the screen. The pointer then jiggles along the edge: the
    // window follows it by a pixel or two, so the compositor really paints
    // frames, while the preview itself stays up. This is the only workload that
    // measures the preview's cost.
    if let Some(win) = notes {
        crate::scenario02::focus(&mut d, win)?;
        let from = d.title_point(win)?;
        d.goto(from)?;
        d.qmp.mouse_button("left", true)?;
        std::thread::sleep(Duration::from_millis(80));
        let mut at = from;
        // Up to the physical top edge (the preview needs y <= 0, not the top of
        // the work area): the preview appears and stays.
        let top = (d.layout.screen_w / 2 - 60, 0);
        for i in 1..=24 {
            let t = i as f64 / 24.0;
            let target = (from.0 + ((top.0 - from.0) as f64 * t) as i32, from.1 + ((top.1 - from.1) as f64 * t) as i32);
            d.drag_to(at, target)?;
            at = target;
            std::thread::sleep(Duration::from_millis(16));
        }
        std::thread::sleep(Duration::from_millis(400));
        let mark_held = d.mark();
        // A small jiggle: every step paints a frame, the preview never closes.
        for i in 0..90 {
            let dx = if i % 2 == 0 { 3 } else { -3 };
            let target = (at.0 + dx, at.1);
            d.drag_to(at, target)?;
            at = target;
            std::thread::sleep(Duration::from_millis(16));
        }
        d.qmp.mouse_button("left", false)?;
        std::thread::sleep(Duration::from_millis(400));
        let log = d.guest.log();
        let phase = log.get(mark_held..).unwrap_or_default();
        let mut means = Samples::default();
        let mut maxes = Samples::default();
        for line in phase.lines().filter(|l| l.contains("desktop: compose:")) {
            let number = |key: &str| line.split(key).nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse::<f64>().ok());
            if let (Some(mean), Some(max)) = (number("mean "), number("max ")) {
                means.push(mean);
                maxes.push(max);
            }
        }
        let staged = |key: &str| -> f64 {
            let values: Vec<f64> = phase
                .lines()
                .filter(|l| l.contains("desktop: paint:"))
                .filter_map(|l| l.split(key).nth(1)?.split_whitespace().next()?.trim_end_matches([',', ')']).parse().ok())
                .collect();
            if values.is_empty() { 0.0 } else { values.iter().sum::<f64>() / values.len() as f64 }
        };
        let previews = phase.lines().filter(|l| l.contains("wm: snap preview Some")).count();
        let clears = phase.lines().filter(|l| l.contains("wm: snap preview None")).count();
        lines.push(format!(
            "snap preview, frame mean per 2 s window (us): {}; worst frame per 2 s window (us): {}; transitions some={previews} none={clears}",
            means.summary(),
            maxes.summary()
        ));
        lines.push(format!(
            "snap preview, stage means per painted frame (us): backdrop {:.0}, windows {:.0} (glass {:.0}, content {:.0}), chrome {:.0}, overlays before the preview {:.0} (dock {:.0}, ghosts {:.0}, snap {:.0})",
            staged("backdrop "),
            staged("windows "),
            staged(", glass "),
            staged(", content "),
            staged("chrome "),
            staged(", extra "),
            staged(" dock "),
            staged(" ghosts "),
            staged(" snap ")
        ));
    }

    // ---- frame composition, from the desktop's own periodic log ----
    let log = d.guest.log();
    let mut means = Samples::default();
    let mut maxes = Samples::default();
    for line in log.lines().filter(|l| l.contains("desktop: compose:")) {
        let number = |key: &str| line.split(key).nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse::<f64>().ok());
        if let (Some(mean), Some(max)) = (number("mean "), number("max ")) {
            means.push(mean);
            maxes.push(max);
        }
    }
    lines.push(format!("frame composition, mean per 2 s window as logged by the desktop (us): {}", means.summary()));
    lines.push(format!("frame composition, worst frame per 2 s window (us): {}", maxes.summary()));

    // ---- where that frame time goes, from the desktop's own stage counters ----
    for (label, needle) in [("paint stages", "desktop: paint:"), ("glass stages", "desktop: liquid:")] {
        if let Some(line) = log.lines().rfind(|l| l.contains(needle))
            && let Some(at) = line.find(needle)
        {
            lines.push(format!("{label} (guest, cumulative per painted frame or per surface): {}", line[at + needle.len()..].trim()));
        }
    }
    lines.push(
        "not measured: Terminal scroll latency, file-navigation latency, Notes typing latency (the guest logs no start/end for them)"
            .to_string(),
    );
    Ok(())
}

fn focus_terminal(d: &mut Driver<'_>, terminal: u32) -> Result<()> {
    crate::scenario02::focus(d, terminal)
}
