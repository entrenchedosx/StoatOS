//! `cargo xtask bench`: the compositor benchmark.
//!
//! Boots one guest with the `bench` kernel feature, drives the real desktop
//! (idle, a scripted drag, wheel scrolling and a package-backed launch) over
//! QMP, and reads the kernel's own once-a-second `bench:` lines. The output is
//! a flat `key=value` report so the same command on an older tree is directly
//! comparable, and `bench/baseline-b0fc90b5.txt` is printed beside the current
//! run when it exists.
//!
//! The numbers are guest-clock numbers from a TCG guest. They are not
//! extrapolated to real hardware; they are a repeatable before/after on one
//! documented configuration.

use std::collections::HashMap;
use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout};
use crate::scenario02::{focus, latest_window};
use crate::scenario08::{open_app, settle};
use crate::smoke::Report;
use crate::util::{self, Result};

/// Same guest geometry as the UX and visual gates.
const RESOLUTION: (u32, u32) = (1280, 800);
const MEMORY_MIB: u32 = 128;
const DATA_MIB: u32 = 128;
const IDLE_MS: u64 = 6_000;
const DRAG_STEPS: usize = 260;
const SCROLL_NOTCHES: usize = 60;
const LAUNCHES: usize = 3;

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
}

/// One parsed `desktop: bench` line: one second of the compositor.
#[derive(Clone, Copy, Default)]
struct Sample {
    frames: u64,
    sampled: u64,
    total_us: u64,
    p95_us: u64,
    max_us: u64,
    total_all_us: u64,
    p95_all_us: u64,
    max_all_us: u64,
    allocs: u64,
    regions: u64,
    busy_us: u64,
    wall_us: u64,
    paint_mean_us: u64,
    present_mean_us: u64,
    damage_px: u64,
    full_screen_frames: u64,
    sampled_damage_mean_px: u64,
    sampled_damage_max_px: u64,
    sampled_full_screen_frames: u64,
}

fn token(line: &str, key: &str) -> Option<u64> {
    line.split_whitespace().find_map(|word| word.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
}

fn parse_samples(log: &str) -> Vec<Sample> {
    log.lines()
        .filter(|line| line.contains("desktop: bench frames="))
        .map(|line| Sample {
            frames: token(line, "frames").unwrap_or(0),
            sampled: token(line, "sampled").unwrap_or(0),
            total_us: token(line, "total_us").unwrap_or(0),
            p95_us: token(line, "p95_us").unwrap_or(0),
            max_us: token(line, "max_us").unwrap_or(0),
            total_all_us: token(line, "total_all_us").unwrap_or(0),
            p95_all_us: token(line, "p95_all_us").unwrap_or(0),
            max_all_us: token(line, "max_all_us").unwrap_or(0),
            allocs: token(line, "allocs").unwrap_or(0),
            regions: token(line, "regions").unwrap_or(0),
            busy_us: token(line, "busy_us").unwrap_or(0),
            wall_us: token(line, "wall_us").unwrap_or(1),
            paint_mean_us: token(line, "paint_mean_us").unwrap_or(0),
            present_mean_us: token(line, "present_mean_us").unwrap_or(0),
            damage_px: token(line, "damage_px").unwrap_or(0),
            full_screen_frames: token(line, "full_screen_frames").unwrap_or(0),
            sampled_damage_mean_px: token(line, "sampled_damage_mean_px").unwrap_or(0),
            sampled_damage_max_px: token(line, "sampled_damage_max_px").unwrap_or(0),
            sampled_full_screen_frames: token(line, "sampled_full_screen_frames").unwrap_or(0),
        })
        .collect()
}

/// One phase's totals. Frame means are weighted by frames, so a second with no
/// repaints cannot dilute a second that painted.
#[derive(Clone, Copy, Default)]
struct Phase {
    seconds: u64,
    frames: u64,
    sampled: u64,
    total_us: u64,
    worst_p95_us: u64,
    max_us: u64,
    total_all_us: u64,
    worst_p95_all_us: u64,
    max_all_us: u64,
    allocs: u64,
    regions: u64,
    busy_us: u64,
    wall_us: u64,
    paint_us_weighted: u64,
    present_us_weighted: u64,
    damage_px_weighted: u64,
    full_screen_frames: u64,
    sampled_damage_px_weighted: u64,
    sampled_damage_max_px: u64,
    sampled_full_screen_frames: u64,
}

/// The Terminal's own paint attribution. The bench kernel logs a sample every
/// 16th paint; these are per-logged-paint means, not cumulative totals.
#[derive(Clone, Copy, Default)]
struct TerminalPaint {
    samples: u64,
    layout_us: u64,
    draw_us: u64,
    allocs: u64,
}

impl TerminalPaint {
    fn of(log: &str) -> Self {
        let mut phase = Self::default();
        for line in log.lines().filter(|line| line.contains("terminal: bench paint")) {
            phase.samples += 1;
            phase.layout_us += token(line, "layout_us").unwrap_or(0);
            phase.draw_us += token(line, "draw_us").unwrap_or(0);
            phase.allocs += token(line, "allocs").unwrap_or(0);
        }
        phase
    }

    fn layout_mean_us(&self) -> f64 {
        if self.samples == 0 { 0.0 } else { self.layout_us as f64 / self.samples as f64 }
    }

    fn draw_mean_us(&self) -> f64 {
        if self.samples == 0 { 0.0 } else { self.draw_us as f64 / self.samples as f64 }
    }

    fn allocs_per_paint(&self) -> f64 {
        if self.samples == 0 { 0.0 } else { self.allocs as f64 / self.samples as f64 }
    }
}

impl Phase {
    fn of(samples: &[Sample]) -> Self {
        let mut phase = Self::default();
        for sample in samples {
            phase.seconds += 1;
            phase.frames += sample.frames;
            phase.sampled += sample.sampled;
            phase.total_us += sample.total_us;
            phase.worst_p95_us = phase.worst_p95_us.max(sample.p95_us);
            phase.max_us = phase.max_us.max(sample.max_us);
            phase.total_all_us += sample.total_all_us;
            phase.worst_p95_all_us = phase.worst_p95_all_us.max(sample.p95_all_us);
            phase.max_all_us = phase.max_all_us.max(sample.max_all_us);
            phase.allocs += sample.allocs;
            phase.regions += sample.regions;
            phase.busy_us += sample.busy_us;
            phase.wall_us += sample.wall_us;
            phase.paint_us_weighted += sample.paint_mean_us.saturating_mul(sample.sampled);
            phase.present_us_weighted += sample.present_mean_us.saturating_mul(sample.sampled);
            phase.damage_px_weighted += sample.damage_px.saturating_mul(sample.frames);
            phase.full_screen_frames += sample.full_screen_frames;
            phase.sampled_damage_px_weighted +=
                sample.sampled_damage_mean_px.saturating_mul(sample.sampled);
            phase.sampled_damage_max_px = phase.sampled_damage_max_px.max(sample.sampled_damage_max_px);
            phase.sampled_full_screen_frames += sample.sampled_full_screen_frames;
        }
        phase
    }

    fn frame_mean_us(&self) -> f64 {
        if self.sampled == 0 { 0.0 } else { self.total_us as f64 / self.sampled as f64 }
    }

    fn frame_mean_all_us(&self) -> f64 {
        if self.frames == 0 { 0.0 } else { self.total_all_us as f64 / self.frames as f64 }
    }

    fn allocs_per_frame(&self) -> f64 {
        if self.frames == 0 { 0.0 } else { self.allocs as f64 / self.frames as f64 }
    }

    fn regions_per_frame(&self) -> f64 {
        if self.frames == 0 { 0.0 } else { self.regions as f64 / self.frames as f64 }
    }

    fn cpu_pct(&self) -> f64 {
        if self.wall_us == 0 { 0.0 } else { self.busy_us as f64 * 100.0 / self.wall_us as f64 }
    }

    fn paint_mean_us(&self) -> f64 {
        if self.sampled == 0 { 0.0 } else { self.paint_us_weighted as f64 / self.sampled as f64 }
    }

    fn present_mean_us(&self) -> f64 {
        if self.sampled == 0 { 0.0 } else { self.present_us_weighted as f64 / self.sampled as f64 }
    }

    fn damage_px_mean(&self) -> f64 {
        if self.frames == 0 { 0.0 } else { self.damage_px_weighted as f64 / self.frames as f64 }
    }

    fn sampled_damage_px_mean(&self) -> f64 {
        if self.sampled == 0 { 0.0 } else { self.sampled_damage_px_weighted as f64 / self.sampled as f64 }
    }
}

fn stamp_ms(line: &str) -> Option<f64> {
    let inner = line.strip_prefix('[')?.split(']').next()?;
    Some(inner.trim().parse::<f64>().ok()? * 1000.0)
}

fn line_after<'a>(log: &'a str, from: usize, needle: &str) -> Option<&'a str> {
    log.get(from..)?.lines().find(|line| line.contains(needle))
}

/// Starts an application through the real launcher (mouse click, search text,
/// Enter) and times the guest's launcher action to its new window. This is
/// the startup number a user sees, separate from the Terminal-command launch
/// measured below.
fn launch_from_launcher(d: &mut Driver<'_>, query: &str, title: &str) -> Result<f64> {
    let mark = d.mark();
    d.click_at(d.layout.launcher_button)?;
    d.guest.wait_after(mark, "launcher opened", Duration::from_secs(20))?;
    let typed_at = d.mark();
    d.qmp.type_text(query)?;
    d.qmp.send_key(&["ret"], 20)?;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let win = loop {
        let log = d.guest.log();
        if let Some(id) = latest_window(log.get(typed_at..).unwrap_or_default(), title) {
            break id;
        }
        if std::time::Instant::now() > deadline {
            return Err(format!("no {title:?} window after launcher search {query:?}").into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let log = d.guest.log();
    let started = line_after(&log, typed_at, "desktop: launcher: open ").and_then(stamp_ms);
    let finished = line_after(&log, typed_at, &format!("wm: open window {win} ")).and_then(stamp_ms);
    d.click_at(d.title_button(win, 0)?)?;
    // Let the guest finish the close animation before the launch phase starts.
    // A fixed host sleep assumed the guest kept pace with wall time; under TCG
    // the closing ghost was still drawing when `launch_mark` was taken, so the
    // launch population was charged for the previous application's close.
    let closed_at = d.mark();
    d.guest.wait_after(closed_at, "closing window(s) released", Duration::from_secs(10))?;
    match (started, finished) {
        (Some(start), Some(end)) if end >= start => Ok(end - start),
        _ => Err("the launcher did not log both its action and the new window".into()),
    }
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    // Same composition as the shipped product image; only the kernel's
    // benchmark counters differ, so the frame workload is the real desktop.
    crate::set_image_profile(crate::ImageProfile::Product);
    // The bench image carries the product composition plus the `bench` counter
    // module. It is not a product image and does not raise any budget.
    let image = crate::build_image_with_resources(opts.release, &["bench"], Some(RESOLUTION), &[], &[], Some("stoatos-bench.img"), &[])?;
    let evidence = util::build_dir().join("bench");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, DATA_MIB)?;
    let memory_mib = if opts.memory_mib == 0 { MEMORY_MIB } else { opts.memory_mib };

    let mut guest = crate::smoke::boot_guest(image, data, evidence.join("guest.log"), memory_mib, opts.tcg, false)?;
    guest.wait_for("desktop ready", Duration::from_secs(300))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("the startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut report = Report { rows: Vec::new() };
    let mut d = Driver { guest: &mut guest, qmp, layout, shots: evidence.join("screenshots"), report: &mut report };
    settle();

    // ---- idle: no input at all ----
    // Burn one sample interval, then start: the first whole second after the
    // desktop appears carries one-time retained-body and font warm-up, which
    // is not steady-state per-frame cost.
    std::thread::sleep(Duration::from_millis(1_100));
    let mark = d.mark();
    std::thread::sleep(Duration::from_millis(IDLE_MS));
    let idle_log = d.guest.log();
    let idle = Phase::of(&parse_samples(idle_log.get(mark..).unwrap_or_default()));
    let idle_terminal = TerminalPaint::of(idle_log.get(mark..).unwrap_or_default());

    // ---- launcher: a real click, search and Enter, timed to the new window ----
    // Help has not been opened yet in this guest, so this is the first-launch
    // path a user gets, not a package already warmed by the Terminal launches.
    std::thread::sleep(Duration::from_millis(500));
    let launcher_ms = launch_from_launcher(&mut d, "help", "Help")?;

    // ---- launch: a package-backed application, three times ----
    focus(&mut d, terminal)?;
    // Start the population on a fresh sample boundary. The guest emits one
    // bench sample per second. Marking mid-interval charged the launch phase
    // for frames from before the mark that landed in the same sample (in
    // particular Help's closing ghost), even though no launch was running.
    // Sampling itself is unchanged: every launch-phase sample still covers a
    // full second of guest frames.
    let sample_at = d.mark();
    d.guest.wait_after(sample_at, "desktop: bench frames=", Duration::from_secs(10))?;
    let mut launch_ms: Vec<f64> = Vec::new();
    let launch_mark = d.mark();
    for _ in 0..LAUNCHES {
        let opened_at = d.mark();
        let win = open_app(&mut d, terminal, "open calculator", "Calculator")?;
        let log = d.guest.log();
        let started = line_after(&log, opened_at, "terminal: exec: open calculator").and_then(stamp_ms);
        let finished = line_after(&log, opened_at, &format!("wm: open window {win} ")).and_then(stamp_ms);
        if let (Some(a), Some(b)) = (started, finished) {
            launch_ms.push(b - a);
        }
        d.click_at(d.title_button(win, 0)?)?;
        std::thread::sleep(Duration::from_millis(350));
    }
    let launch_log = d.guest.log();
    let launch = Phase::of(&parse_samples(launch_log.get(launch_mark..).unwrap_or_default()));
    let launch_terminal = TerminalPaint::of(launch_log.get(launch_mark..).unwrap_or_default());

    // ---- drag: a real title-bar grab, long enough for several samples ----
    let notes = open_app(&mut d, terminal, "open notes", "Notes")?;
    focus(&mut d, notes)?;
    let (frame_x, frame_y, frame_w, _) = d.frame(notes)?;
    let from = d.title_point(notes)?;
    let span_x = (d.layout.screen_w - frame_w - 160).max(120);
    let x0 = frame_x.min(d.layout.screen_w - frame_w - 160).max(40);
    let y0 = frame_y.max(d.layout.panel_h + 60);
    let drag_mark = d.mark();
    d.goto(from)?;
    d.qmp.mouse_button("left", true)?;
    std::thread::sleep(Duration::from_millis(80));
    let mut at = from;
    for i in 1..=DRAG_STEPS {
        let t = i as f64 / DRAG_STEPS as f64;
        let across = (t * 2.0 * span_x as f64) as i32;
        let across = if across > span_x { 2 * span_x - across } else { across };
        let bob = ((t * 2.0 * std::f64::consts::PI).sin() * 40.0) as i32;
        let target = (x0 + across, y0 + 60 + bob);
        d.drag_to(at, target)?;
        at = target;
        std::thread::sleep(Duration::from_millis(16));
    }
    d.qmp.mouse_button("left", false)?;
    std::thread::sleep(Duration::from_millis(500));
    let drag_log = d.guest.log();
    let drag = Phase::of(&parse_samples(drag_log.get(drag_mark..).unwrap_or_default()));
    let drag_terminal = TerminalPaint::of(drag_log.get(drag_mark..).unwrap_or_default());
    let mean_of = |values: &[f64]| if values.is_empty() { 0.0 } else { values.iter().sum::<f64>() / values.len() as f64 };
    let input_field = |key: &str| -> Vec<f64> {
        drag_log
            .get(drag_mark..)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains("desktop: input:"))
            .filter_map(|line| line.split(key).nth(1)?.split_whitespace().next()?.parse().ok())
            .collect()
    };
    let to_geometry_p50 = mean_of(&input_field("pointer->geometry p50 "));
    let to_present_p50 = mean_of(&input_field("geometry->present p50 "));

    // ---- scroll: wheel over the Terminal's scrollback ----
    focus(&mut d, terminal)?;
    let (tx, ty, tw, th) = d.frame(terminal)?;
    d.goto((tx + tw / 2, ty + th / 2))?;
    let scroll_mark = d.mark();
    for i in 0..SCROLL_NOTCHES {
        d.qmp.wheel(i % 2 == 0)?;
        std::thread::sleep(Duration::from_millis(16));
    }
    std::thread::sleep(Duration::from_millis(500));
    let scroll_log = d.guest.log();
    let scroll = Phase::of(&parse_samples(scroll_log.get(scroll_mark..).unwrap_or_default()));
    let scroll_terminal = TerminalPaint::of(scroll_log.get(scroll_mark..).unwrap_or_default());

    let _ = d.guest.child.kill();
    let _ = d.guest.child.wait();

    if drag.frames == 0 || scroll.frames == 0 {
        return Err(format!(
            "benchmark produced no frames for {} (drag {} frame(s), scroll {} frame(s)); the workload did not reach the compositor",
            if drag.frames == 0 { "the drag" } else { "the scroll" },
            drag.frames,
            scroll.frames
        )
        .into());
    }

    let mut out: Vec<(String, f64)> = Vec::new();
    let mut put = |key: &str, value: f64| out.push((key.to_string(), value));
    put("config.release", if opts.release { 1.0 } else { 0.0 });
    put("config.tcg", if opts.tcg { 1.0 } else { 0.0 });
    put("config.memory_mib", memory_mib as f64);
    put("config.resolution_w", RESOLUTION.0 as f64);
    put("config.resolution_h", RESOLUTION.1 as f64);
    for (name, phase) in [("idle", idle), ("drag", drag), ("scroll", scroll), ("launch_window", launch)] {
        put(&format!("{name}.seconds"), phase.seconds as f64);
        put(&format!("{name}.frames"), phase.frames as f64);
        put(&format!("{name}.sampled_frames"), phase.sampled as f64);
        put(&format!("{name}.frame_mean_us"), phase.frame_mean_us());
        put(&format!("{name}.frame_worst_p95_us"), phase.worst_p95_us as f64);
        put(&format!("{name}.frame_max_us"), phase.max_us as f64);
        put(&format!("{name}.frame_mean_all_us"), phase.frame_mean_all_us());
        put(&format!("{name}.frame_worst_p95_all_us"), phase.worst_p95_all_us as f64);
        put(&format!("{name}.frame_max_all_us"), phase.max_all_us as f64);
        put(&format!("{name}.allocs_per_frame"), phase.allocs_per_frame());
        put(&format!("{name}.regions_per_frame"), phase.regions_per_frame());
        put(&format!("{name}.paint_mean_us"), phase.paint_mean_us());
        put(&format!("{name}.present_mean_us"), phase.present_mean_us());
        put(&format!("{name}.damage_px_mean"), phase.damage_px_mean());
        put(&format!("{name}.full_screen_frames"), phase.full_screen_frames as f64);
        put(&format!("{name}.sampled_damage_px_mean"), phase.sampled_damage_px_mean());
        put(&format!("{name}.sampled_damage_px_max"), phase.sampled_damage_max_px as f64);
        put(&format!("{name}.sampled_full_screen_frames"), phase.sampled_full_screen_frames as f64);
        put(&format!("{name}.cpu_busy_pct"), phase.cpu_pct());
    }
    for (name, terminal) in
        [("idle", idle_terminal), ("drag", drag_terminal), ("scroll", scroll_terminal), ("launch_window", launch_terminal)]
    {
        put(&format!("{name}.terminal_paint_samples"), terminal.samples as f64);
        put(&format!("{name}.terminal_paint_allocs"), terminal.allocs_per_paint());
        put(&format!("{name}.terminal_layout_us"), terminal.layout_mean_us());
        put(&format!("{name}.terminal_draw_us"), terminal.draw_mean_us());
    }
    // A launch is one guest-clock interval between the shell logging the
    // command and the window manager logging the new window.
    let mut launches = launch_ms.clone();
    launches.sort_by(|a, b| a.total_cmp(b));
    let launch_at =
        |q: f64| -> f64 { if launches.is_empty() { 0.0 } else { launches[((launches.len() - 1) as f64 * q).round() as usize] } };
    put("launch.count", launches.len() as f64);
    put("launch.latency_p50_ms", launch_at(0.5));
    put("launch.latency_p95_ms", launch_at(0.95));
    put("drag.pointer_to_geometry_p50_us", to_geometry_p50);
    put("drag.geometry_to_present_p50_us", to_present_p50);
    put("launcher.startup_ms", launcher_ms);

    let report_path = evidence.join("result.txt");
    std::fs::write(&report_path, out.iter().map(|(key, value)| format!("{key}={value:.1}\n")).collect::<String>())?;
    println!(
        "\nbenchmark configuration: {} build, {} MiB RAM, {}, {}x{}, {} MiB data disk",
        if opts.release { "release" } else { "debug" },
        memory_mib,
        if opts.tcg { "TCG" } else { "accel auto" },
        RESOLUTION.0,
        RESOLUTION.1,
        DATA_MIB
    );
    println!("\nall presented frames, preempted ones included:");
    for (name, phase) in [("idle", idle), ("drag", drag), ("scroll", scroll), ("launch window", launch)] {
        println!(
            "{name:<14} frames {:>4}  frame mean {:>8.0} us  worst p95 {:>8} us  max {:>8} us  allocs/frame {:>5.2}  regions/frame {:>4.2}  cpu {:>4.1}%",
            phase.frames,
            phase.frame_mean_all_us(),
            phase.worst_p95_all_us,
            phase.max_all_us,
            phase.allocs_per_frame(),
            phase.regions_per_frame(),
            phase.cpu_pct()
        );
    }
    println!("\npaint/present/damage split (guest-clock):");
    for (name, phase) in [("idle", idle), ("drag", drag), ("scroll", scroll), ("launch window", launch)] {
        println!(
            "{name:<14} paint {:>7.0} us  present {:>6.0} us  damage {:>8.0} px/frame  full-screen frames {:>4}",
            phase.paint_mean_us(),
            phase.present_mean_us(),
            phase.damage_px_mean(),
            phase.full_screen_frames
        );
    }
    println!("\nTerminal paint attribution (mean of every 16th paint sample):");
    for (name, terminal) in
        [("idle", idle_terminal), ("drag", drag_terminal), ("scroll", scroll_terminal), ("launch window", launch_terminal)]
    {
        println!(
            "{name:<14} samples {:>3}  layout {:>7.0} us  draw {:>7.0} us  allocs {:>6.1}",
            terminal.samples,
            terminal.layout_mean_us(),
            terminal.draw_mean_us(),
            terminal.allocs_per_paint()
        );
    }
    println!("\nsampled frames only (no context switch during the frame; historical metric):");
    for (name, phase) in [("idle", idle), ("drag", drag), ("scroll", scroll), ("launch window", launch)] {
        println!(
            "{name:<14} frames {:>4}  frame mean {:>8.0} us  worst p95 {:>8} us  max {:>8} us  cpu {:>4.1}%",
            phase.sampled,
            phase.frame_mean_us(),
            phase.worst_p95_us,
            phase.max_us,
            phase.cpu_pct()
        );
    }
    println!(
        "launch latency  n={}  p50 {:.1} ms  p95 {:.1} ms; launcher startup {:.1} ms; drag pointer->geometry p50 {:.0} us, geometry->present p50 {:.0} us",
        launches.len(),
        launch_at(0.5),
        launch_at(0.95),
        launcher_ms,
        to_geometry_p50,
        to_present_p50
    );

    let baseline_path = util::repo_root().join("bench").join("baseline-b0fc90b5.txt");
    if let Ok(text) = std::fs::read_to_string(&baseline_path) {
        let baseline: HashMap<String, f64> = text
            .lines()
            .filter_map(|line| {
                let (key, value) = line.split_once('=')?;
                Some((key.trim().to_string(), value.trim().parse().ok()?))
            })
            .collect();
        let rows = [
            ("idle frame mean (us)", "idle.frame_mean_us"),
            ("idle frame p95 (us)", "idle.frame_worst_p95_us"),
            ("idle allocs/frame", "idle.allocs_per_frame"),
            ("idle cpu busy %", "idle.cpu_busy_pct"),
            ("drag frame mean (us)", "drag.frame_mean_us"),
            ("drag frame p95 (us)", "drag.frame_worst_p95_us"),
            ("drag allocs/frame", "drag.allocs_per_frame"),
            ("drag regions/frame", "drag.regions_per_frame"),
            ("scroll frame mean (us)", "scroll.frame_mean_us"),
            ("scroll frame p95 (us)", "scroll.frame_worst_p95_us"),
            ("scroll allocs/frame", "scroll.allocs_per_frame"),
            ("launch frame mean (us)", "launch_window.frame_mean_us"),
            ("launch allocs/frame", "launch_window.allocs_per_frame"),
            ("launch p50 (ms)", "launch.latency_p50_ms"),
            ("launch p95 (ms)", "launch.latency_p95_ms"),
        ];
        println!("\nsampled metric (only frames that were not preempted; historical baseline and p95 capped at 20 ms):");
        println!("{:24} {:>12} {:>12} {:>10}", "metric", "b0fc90b5", "this tree", "change");
        for (label, key) in rows {
            let before = baseline.get(key).copied().unwrap_or(0.0);
            let after = out.iter().find(|(k, _)| k == key).map(|(_, v)| *v).unwrap_or(0.0);
            let change = if before > 0.0 { (after - before) / before * 100.0 } else { 0.0 };
            println!("{label:24} {before:>12.1} {after:>12.1} {change:>9.1}%");
        }
    } else {
        println!("\nno {}; run this command on that tree to write it", baseline_path.display());
    }

    // The previous phase's tree, measured with the all-frame counters added in
    // this phase. Unlike the historical table above, both sides include frames
    // that were preempted, so a faster scroll cannot come from dropping them.
    let scroll_baseline = util::repo_root().join("bench").join("baseline-075d3ee2.txt");
    if let Ok(text) = std::fs::read_to_string(&scroll_baseline) {
        let baseline: HashMap<String, f64> = text
            .lines()
            .filter_map(|line| {
                let (key, value) = line.split_once('=')?;
                Some((key.trim().to_string(), value.trim().parse().ok()?))
            })
            .collect();
        if baseline.contains_key("scroll.frame_mean_all_us") {
            let rows = [
                ("idle frame mean all (us)", "idle.frame_mean_all_us"),
                ("idle frame p95 all (us)", "idle.frame_worst_p95_all_us"),
                ("idle allocs/frame", "idle.allocs_per_frame"),
                ("idle cpu busy %", "idle.cpu_busy_pct"),
                ("drag frame mean all (us)", "drag.frame_mean_all_us"),
                ("drag frame p95 all (us)", "drag.frame_worst_p95_all_us"),
                ("drag allocs/frame", "drag.allocs_per_frame"),
                ("scroll frame mean all (us)", "scroll.frame_mean_all_us"),
                ("scroll frame p95 all (us)", "scroll.frame_worst_p95_all_us"),
                ("scroll allocs/frame", "scroll.allocs_per_frame"),
                ("launch frame mean all (us)", "launch_window.frame_mean_all_us"),
                ("launch allocs/frame", "launch_window.allocs_per_frame"),
                ("launch p50 (ms)", "launch.latency_p50_ms"),
                ("launch p95 (ms)", "launch.latency_p95_ms"),
            ];
            println!("\n{:28} {:>12} {:>12} {:>10}", "all-frame metric", "075d3ee2", "this tree", "change");
            for (label, key) in rows {
                let before = baseline.get(key).copied().unwrap_or(0.0);
                let after = out.iter().find(|(k, _)| k == key).map(|(_, v)| *v).unwrap_or(0.0);
                let change = if before > 0.0 { (after - before) / before * 100.0 } else { 0.0 };
                println!("{label:28} {before:>12.1} {after:>12.1} {change:>9.1}%");
            }
        }
    }
    println!("\nreport: {}", report_path.display());
    Ok(())
}
