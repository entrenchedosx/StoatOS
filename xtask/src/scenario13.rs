//! Cross-window drag-and-drop stress (`cargo xtask dnd`).
//!
//! Two Files windows are laid out side by side without overlapping (the source at the
//! top-left, the destination to its right), then files are dragged from one to the other, one
//! round per file, alternating a paced drag with a flick (press, move and release with no pause).
//! Every wait is on guest state: the Files app's own `moved` / `external drop` lines, the
//! listings both windows log afterwards, and the kernel's `dnd:` diagnostic lines (docs/DND.md).
//! A failed round reports the window stack, the pointer positions and the drag lines the kernel
//! logged for it.
//!
//! The rounds are a bounded sample, not a proof: a pass means these rounds passed.
use std::time::{Duration, Instant};

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout, verify_userspace};
use crate::scenario02::{dock_entry, dock_point, focus};
use crate::scenario03::{files_row, latest_listing, open_window, terminal_command, wait_listing};
use crate::smoke::{Guest, Report};
use crate::util::{self, Result};

const SRC: &str = "/home/stoat/dnd-src";
const DST: &str = "/home/stoat/dnd-dst";
const WAIT: Duration = Duration::from_secs(30);

/// Kernel and Files lines about drags since `from`, newest last, bounded.
fn drag_lines(d: &Driver<'_>, from: usize) -> String {
    let log = d.guest.log();
    let tail = log.get(from..).unwrap_or("");
    let lines: Vec<&str> = tail.lines().filter(|l| l.contains(" dnd: ") || l.contains("drag") || l.contains("files: moved")).collect();
    let skip = lines.len().saturating_sub(14);
    lines[skip..].join(" | ")
}

fn wait_until(d: &Driver<'_>, from: usize, mut done: impl FnMut(&str) -> bool) -> bool {
    let deadline = Instant::now() + WAIT;
    loop {
        let log = d.guest.log();
        if done(log.get(from..).unwrap_or("")) {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

fn navigate(d: &mut Driver<'_>, window: u32, path: &str) -> Result<()> {
    focus(d, window)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "l"], 40)?;
    d.qmp.type_text(path)?;
    d.qmp.send_key(&["ret"], 40)?;
    wait_listing(d, path, mark).map(|_| ())
}

/// Raises `window` by clicking a blank part of its title bar, then waits for the focus line.
fn raise(d: &mut Driver<'_>, window: u32) -> Result<()> {
    let focused = |log: &str| log.lines().rev().find_map(|l| l.split("wm: focus window ").nth(1)?.trim().parse::<u32>().ok());
    if focused(&d.guest.log()) == Some(window) {
        return Ok(());
    }
    let mark = d.mark();
    let (x, y, _, _) = d.frame(window)?;
    d.click_at((x + 300, y + d.layout.title_h / 2))?;
    if wait_until(d, mark, |t| focused(t) == Some(window)) {
        Ok(())
    } else {
        util::err(format!("window {window} did not take focus; stack: {}", drag_lines(d, mark)))
    }
}

pub fn run(release: bool, tcg: bool, memory_mib: u32) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let rounds: usize = std::env::var("STOATOS_DND_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(12);
    let evidence = util::build_dir().join("validation").join("dnd");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let image = crate::build_image_with_resources(release, &[], None, &[], &[], Some("stoatos-dnd.img"), &[])?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    let mut guest = crate::smoke::boot_guest(image, data, evidence.join("serial.log"), memory_mib, tcg, false)?;
    let mut report = Report { rows: Vec::new() };
    let outcome = session(&mut guest, &evidence, &mut report, rounds);
    let _ = guest.child.kill();
    let _ = guest.child.wait();
    if let Err(e) = &outcome {
        report.check("scenario completed", false, e.to_string());
    }
    println!("\n{} checks, {} failed", report.rows.len(), report.failures());
    for (name, ok, detail) in &report.rows {
        if !ok {
            println!("  [FAIL] {name} - {detail}");
        }
    }
    std::fs::write(
        evidence.join("results.txt"),
        report.rows.iter().map(|(n, ok, d)| format!("{} {n} {d}\n", if *ok { "PASS" } else { "FAIL" })).collect::<String>(),
    )?;
    if report.failures() > 0 {
        return util::err("the drag-and-drop scenario failed (evidence in build/validation/dnd)");
    }
    util::remove_disposable_images(&evidence);
    Ok(())
}

fn session(guest: &mut Guest, evidence: &std::path::Path, report: &mut Report, rounds: usize) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(180))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: evidence.join("screenshots"), report };

    terminal_command(&mut d, terminal, &format!("mkdir {SRC}"))?;
    terminal_command(&mut d, terminal, &format!("mkdir {DST}"))?;
    for n in 0..rounds {
        terminal_command(&mut d, terminal, &format!("echo payload-{n} > {SRC}/f{n:02}.txt"))?;
    }

    let a = open_window(&mut d, terminal, "open files", "Files")?;
    navigate(&mut d, a, SRC)?;
    d.drag_window_to(a, 2, 30)?;
    let b = open_window(&mut d, terminal, "open files", "Files")?;
    navigate(&mut d, b, DST)?;
    let a_entry = dock_entry(&d, a)?;
    let b_entry = dock_entry(&d, b)?;
    d.report.check(
        "D1 both Files windows share one pinned dock entry",
        a_entry.key == b_entry.key && a_entry.pinned && a_entry.windows.contains(&a) && a_entry.windows.contains(&b),
        format!("a={} {:?}, b={} {:?}", a_entry.key, a_entry.windows, b_entry.key, b_entry.windows),
    );
    d.report.check(
        "D1 the shared dock entry reflects the focused Files window",
        a_entry.focused && b_entry.focused && a_entry.running,
        format!("focused={} running={}", a_entry.focused, a_entry.running),
    );
    // The pin is a switch, not a launcher. Focus another application, then
    // click the Files pin: it must raise the most recently focused Files
    // window (B), not start another Files process.
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.click_at(dock_point(&d, b)?)?;
    wait_until(&d, mark, |t| t.contains(&format!("wm: focus window {b}")));
    let log = d.guest.log();
    d.report.check(
        "D2 the pinned entry focuses the most recently used window without launching",
        log.get(mark..).is_some_and(|tail| tail.contains(&format!("wm: focus window {b}")) && !tail.contains("gui: launch Files")),
        "",
    );
    // 780-wide windows cannot both fit in 1280 px; B starts where A ends and runs off the right edge,
    // which keeps every point the test touches on screen and the two windows disjoint.
    let (ax0, _, aw0, _) = d.frame(a)?;
    d.drag_window_to(b, ax0 + aw0 + 2, 30)?;
    let (ax, _, aw, _) = d.frame(a)?;
    let (bx, _, _, _) = d.frame(b)?;
    d.report.check("the two Files windows do not overlap", ax + aw <= bx, format!("A at x={ax} width {aw}, B at x={bx}"));
    // Opening B raised the Terminal over A. Minimize it so it cannot intercept the source clicks, then
    // raise A by its title bar; both waits are on the window manager's own log lines.
    // The Terminal's own buttons are under window B, so use its taskbar entry: the first click
    // focuses it, the second (now focused) minimizes it.
    let task = dock_point(&d, terminal)?;
    let mark = d.mark();
    d.click_at(task)?;
    if !wait_until(&d, mark, |t| t.contains(&format!("wm: focus window {terminal}"))) {
        return util::err("the Terminal dock entry did not focus the Terminal");
    }
    // The pin focuses rather than toggling the window, so minimise through the
    // now-visible title button after the raise.
    let mark = d.mark();
    d.click_at(d.title_button(terminal, 0)?)?;
    if !wait_until(&d, mark, |t| t.contains(&format!("wm: minimize window {terminal}"))) {
        return util::err("the Terminal did not minimize");
    }
    raise(&mut d, a)?;
    let target = files_row(&d, b, 0)?;
    d.report.check("the drop target is on screen", target.0 < d.layout.screen_w, format!("{target:?}"));

    let mut late = 0usize;
    for n in 0..rounds {
        let name = format!("f{n:02}.txt");
        let fast = n % 2 == 1;
        let listing = latest_listing(&d.guest.log(), SRC).unwrap_or_default();
        let Some(index) = listing.iter().position(|e| *e == name) else {
            d.report.check(&format!("round {n}: {name} is listed in the source window"), false, format!("{listing:?}"));
            continue;
        };
        let source = files_row(&d, a, index)?;
        let mark = d.mark();
        d.click_at(source)?;
        if !wait_until(&d, mark, |t| t.contains(&format!("files: selection 1 item(s): {SRC}/{name}"))) {
            d.report.check(&format!("round {n}: the click selects {name}"), false, drag_lines(&d, mark));
            continue;
        }
        let mark = d.mark();
        let delta = (target.0 - source.0, target.1 - source.1);
        if fast {
            d.drag_fast(source, delta)?
        } else {
            d.drag(source, delta)?
        }
        let moved = wait_until(&d, mark, |t| {
            t.contains(&format!("files: moved {SRC}/{name} to {DST}/{name}"))
                && t.contains("files: external drop moved 1/1 item(s) into this folder")
        });
        let settled = moved
            && wait_until(&d, mark, |t| {
                latest_listing(t, DST).is_some_and(|l| l.contains(&name)) && latest_listing(t, SRC).is_some_and(|l| !l.contains(&name))
            });
        let lines = drag_lines(&d, mark);
        if lines.contains("LATE") {
            late += 1;
        }
        d.report.check(
            &format!("round {n} ({}): {name} moves to the other window and both listings update", if fast { "flick" } else { "paced" }),
            settled,
            if settled { String::new() } else { format!("stack/pointer/drag lines: {lines}") },
        );
        if !settled {
            // Leave no half-finished gesture behind for the next round.
            let _ = d.qmp.send_key(&["esc"], 40);
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    let log = d.guest.log();
    let refused = log.lines().filter(|l| l.contains("dnd: begin refused")).count();
    d.report.check("no drag was refused because an earlier one was still live", refused == 0, format!("{refused} refusals"));
    d.report.check(
        "drags that began after the button was released were resolved (informational count)",
        true,
        format!("{late} of {rounds} rounds began late"),
    );
    Ok(())
}
