//! Overlapping-glass scaling scene (`cargo xtask glassmulti`).
//!
//! Boots the real desktop, grows a cascade from one to eight glass windows and
//! drags the top window through the same path at each size. The guest's own
//! compositor counters are the measurement: frame distribution, per-stage
//! paint cost, damaged pixels and retained-body reuse/rebuild deltas. The PNGs
//! after each drag are the visual evidence.
//!
//! This is QEMU under TCG, not hardware, and the host mean is a two-second
//! window mean, not a per-frame p99.

use std::time::Duration;

use crate::scenario::{Driver, find_window, parse_layout};
use crate::smoke::Report;
use crate::util::{self, Result};

#[derive(Clone, Debug, Default)]
struct Samples(Vec<f64>);

impl Samples {
    fn push(&mut self, value: f64) {
        self.0.push(value);
    }

    fn summary(&self) -> String {
        if self.0.is_empty() {
            return String::from("no samples");
        }
        let mut values = self.0.clone();
        values.sort_by(|a, b| a.total_cmp(b));
        let at = |q: f64| values[((values.len() - 1) as f64 * q).round() as usize];
        format!("n={} min={:.0} p50={:.0} p95={:.0} max={:.0}", values.len(), values[0], at(0.50), at(0.95), values[values.len() - 1])
    }
}

fn number(line: &str, key: &str) -> Option<f64> {
    line.split(key).nth(1)?.split_whitespace().next()?.trim_end_matches([',', ')']).parse().ok()
}

fn cache_counts(line: &str) -> Option<(u64, u64)> {
    let rest = line.split("glass cache: ").nth(1)?;
    let reused = rest.split_whitespace().next()?.parse().ok()?;
    let rebuilt = rest.split(" rebuilt").next()?.split_whitespace().next_back()?.parse().ok()?;
    Some((reused, rebuilt))
}

fn stage_mean(lines: &[&str], key: &str) -> f64 {
    let values: Vec<f64> = lines.iter().filter_map(|line| number(line, key)).collect();
    if values.is_empty() { 0.0 } else { values.iter().sum::<f64>() / values.len() as f64 }
}

fn drag(d: &mut Driver<'_>, window: u32) -> Result<()> {
    crate::scenario02::focus(d, window)?;
    let (fx, fy, _, _) = d.frame(window)?;
    let from = d.title_point(window)?;
    let x0 = fx.clamp(40, (d.layout.screen_w - 180).max(40));
    let y0 = (fy + d.layout.title_h / 2).clamp(d.layout.panel_h + 20, d.layout.panel_h + 140);
    d.goto(from)?;
    d.qmp.mouse_button("left", true)?;
    std::thread::sleep(Duration::from_millis(80));
    let mut at = from;
    let steps = 200;
    for i in 1..=steps {
        let t = i as f64 / steps as f64;
        let across = (t * 2.0 * 150.0) as i32;
        let across = if across > 150 { 300 - across } else { across };
        let target = (x0 + across, y0 + ((t * 2.0 * std::f64::consts::PI).sin() * 24.0) as i32);
        d.drag_to(at, target)?;
        at = target;
        std::thread::sleep(Duration::from_millis(16));
    }
    d.qmp.mouse_button("left", false)?;
    std::thread::sleep(Duration::from_millis(600));
    Ok(())
}

fn phase(d: &mut Driver<'_>, count: usize, window: u32, evidence: &std::path::Path) -> Result<String> {
    let mark = d.mark();
    drag(d, window)?;
    let log = d.guest.log();
    let phase = log.get(mark..).unwrap_or_default();
    let mut means = Samples::default();
    let mut worst = Samples::default();
    let mut damage = Samples::default();
    let mut cache: Vec<(u64, u64)> = Vec::new();
    let mut paint: Vec<&str> = Vec::new();
    for line in phase.lines().filter(|line| line.contains("desktop: compose:")) {
        if let (Some(mean), Some(max)) = (number(line, "mean "), number(line, "max ")) {
            means.push(mean);
            worst.push(max);
        }
        if let Some(px) = line
            .split(" px/frame")
            .next()
            .and_then(|r| r.split_whitespace().next_back())
            .and_then(|n| n.replace(',', "").parse::<f64>().ok())
        {
            damage.push(px);
        }
    }
    for line in phase.lines().filter(|line| line.contains("desktop: paint:")) {
        paint.push(line);
    }
    for line in phase.lines().filter(|line| line.contains("glass cache:")) {
        if let Some(counts) = cache_counts(line) {
            cache.push(counts);
        }
    }
    let (reused, rebuilt) = match (cache.first(), cache.last()) {
        (Some(first), Some(last)) => (last.0.saturating_sub(first.0), last.1.saturating_sub(first.1)),
        _ => (0, 0),
    };
    let result = format!(
        "{count} window(s): frame mean windows {}, worst frame windows {}, glass {:.0} us, shadow {:.0} us, content {:.0} us, light {:.0} us, damage {:.0} px/frame, cache +{reused} reused / +{rebuilt} rebuilt",
        means.summary(),
        worst.summary(),
        stage_mean(&paint, ", glass "),
        stage_mean(&paint, "shadow "),
        stage_mean(&paint, ", content "),
        stage_mean(&paint, ", light"),
        if damage.0.is_empty() { 0.0 } else { damage.0.iter().sum::<f64>() / damage.0.len() as f64 },
    );
    d.shot(&format!("glassmulti-{count:02}"))?;
    std::fs::write(evidence.join(format!("phase-{count:02}.txt")), phase)?;
    Ok(result)
}

pub fn run(release: bool, tcg: bool, memory_mib: u32) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let image = crate::build_image_with_resources(release, &[], None, &[], &[], Some("tigeros-glassmulti.img"), &[])?;
    let evidence = util::build_dir().join("validation").join("glassmulti");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    let mut guest = crate::smoke::boot_guest(image, data, evidence.join("serial.log"), memory_mib, tcg, false)?;
    guest.wait_for("desktop ready", Duration::from_secs(180))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal is missing")?;
    let qmp = crate::qemu::Qmp::from_child(&mut guest.child)?;
    let mut report = Report { rows: Vec::new() };
    let shots = evidence.join("screenshots");
    let mut d = Driver { guest: &mut guest, qmp, layout, shots: shots.clone(), report: &mut report };
    std::thread::sleep(Duration::from_millis(1200));

    let mut results = Vec::new();
    // Terminal is the first glass window. Each step opens enough new windows
    // to reach the next count; the most recently opened one is the top window
    // and is dragged over the rest of the cascade.
    results.push(phase(&mut d, 1, terminal, &evidence)?);
    let files = crate::scenario08::open_app(&mut d, terminal, "open files", "Tiger Files")?;
    results.push(phase(&mut d, 2, files, &evidence)?);
    crate::scenario08::open_app(&mut d, terminal, "open notes", "Tiger Notes")?;
    let settings = crate::scenario08::open_app(&mut d, terminal, "open settings", "Tiger Settings")?;
    results.push(phase(&mut d, 4, settings, &evidence)?);
    crate::scenario08::open_app(&mut d, terminal, "open calculator", "Tiger Calculator")?;
    crate::scenario08::open_app(&mut d, terminal, "open help", "Tiger Help")?;
    crate::scenario08::open_app(&mut d, terminal, "open about", "Tiger About")?;
    let processes = crate::scenario08::open_app(&mut d, terminal, "open processes", "Tiger Processes")?;
    results.push(phase(&mut d, 8, processes, &evidence)?);

    // Peak retained-body memory with all eight windows alive. This changes the
    // z-order by focusing Terminal, so it runs after the timed phase.
    crate::scenario02::focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("run /bin/memprobe.elf")?;
    let memory = d.guest.wait_after(mark, "memprobe end", Duration::from_secs(30))?;
    let field = |key: &str| -> String {
        memory
            .lines()
            .find_map(|line| line.split_whitespace().find_map(|word| word.strip_prefix(key)?.strip_prefix('=')))
            .unwrap_or("?")
            .to_string()
    };
    results.push(format!(
        "8 windows retained memory: wm backing {} KiB, glass bodies {} KiB (cap {} KiB)",
        field("wm_backing_kib"),
        field("wm_glass_cache_kib"),
        32 * 1024
    ));

    let log = d.guest.log();
    let panics = log.lines().filter(|line| line.contains("KERNEL PANIC") || line.contains("KERNEL EXCEPTION")).count();
    d.report.check("the multi-window glass scene does not panic", panics == 0, format!("{panics} panic line(s)"));
    d.qmp.quit();
    let report = format!(
        "configuration: {} build, {memory_mib} MiB, {}, 1280x800\n{}\n",
        if release { "release" } else { "debug" },
        if tcg { "TCG" } else { "host acceleration if available" },
        results.join("\n")
    );
    std::fs::write(evidence.join("results.txt"), &report)?;
    println!("\n{report}");
    println!("evidence: {}", evidence.display());
    if panics != 0 {
        return util::err("the multi-window glass scene panicked");
    }
    Ok(())
}
