//! Liquid-glass evidence tour (`cargo xtask liquid`): boots the desktop and drives
//! it with real input while capturing the guest's framebuffer.
//!
//! Besides settled screenshots, every animation is captured as a *burst*: the
//! framebuffer is dumped back to back, with no PNG encoding in between, so the
//! frames land a few tens of milliseconds apart and show the motion itself
//! (window opening, dragging, minimise and restore, closing, maximising, the
//! dock magnifying, a menu emerging). The host time of each frame is written to
//! `bursts.txt` so the spacing is on record rather than assumed.
//!
//! The scenario also checks the window manager's log for the transitions it
//! drove, so it doubles as a functional test of close, focus, minimise,
//! restore, maximise and reopen, not only a picture-taking tour.

use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout, verify_userspace};
use crate::scenario02::{focus, latest_window, task_point};
use crate::smoke::{Guest, Report};
use crate::util::Result;

/// The number that follows `after` in `line`.
fn field(line: &str, after: &str) -> Option<u64> {
    line.split(after).nth(1)?.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

fn settle(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// Dumps the framebuffer `count` times back to back, `gap_ms` apart, and
/// records when each dump was taken (milliseconds since the burst began).
fn burst(d: &mut Driver<'_>, name: &str, count: usize, gap_ms: u64, notes: &mut String) -> Result<()> {
    let begin = Instant::now();
    let mut stamps = Vec::new();
    for i in 0..count {
        let path = d.shots.join(format!("seq-{name}-{i:02}.ppm"));
        d.qmp.screendump(&path, "ppm")?;
        stamps.push(begin.elapsed().as_millis());
        if gap_ms > 0 {
            settle(gap_ms);
        }
    }
    let _ = writeln!(notes, "{name}: {count} frames at host ms {stamps:?}");
    Ok(())
}

/// Waits for `needle` to appear in the guest log after `from`, then starts the
/// burst at once: the frames then begin with the thing the log announced.
fn burst_when(d: &mut Driver<'_>, name: &str, from: usize, needle: &str, count: usize, gap_ms: u64, notes: &mut String) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if d.guest.log().get(from..).is_some_and(|tail| tail.contains(needle)) {
            break;
        }
        settle(6);
    }
    burst(d, name, count, gap_ms, notes)
}

fn super_d(d: &mut Driver<'_>) -> Result<()> {
    d.key_down("meta_l")?;
    d.key_down("d")?;
    settle(80);
    d.key_up("d")?;
    d.key_up("meta_l")
}

pub fn run(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    let mut notes = String::new();
    settle(1500);
    d.shot("l01-terminal")?;

    // Idle: nothing is touched for seven seconds and the compositor must go quiet
    // (the clock and the terminal's caret are the only things allowed to repaint).
    let mark = d.mark();
    settle(7000);
    let log = d.guest.log();
    let (mut frames, mut micros) = (0u64, 0u64);
    for line in log.get(mark..).unwrap_or("").lines().filter(|l| l.contains("desktop: compose:")) {
        let n = field(line, "compose: ").unwrap_or(0);
        frames += n;
        micros += n * field(line, "mean ").unwrap_or(0);
    }
    notes.push_str(&format!("idle: {frames} frame(s) composed in 7 s, {micros} us of composition ({} us per second)\n", micros / 7));
    d.report.check("idle: the compositor is quiet", frames <= 28, format!("{frames} frame(s) in 7 s, {} us per second", micros / 7));

    // 1. The clean desktop: top bar and floating dock.
    super_d(&mut d)?;
    settle(1200);
    d.goto((640, 300))?;
    settle(600);
    d.shot("l02-desktop-dock-and-bar")?;

    // 2. Dock hover magnification: sweep the pointer along the dock.
    let dock_y = d.layout.taskbar_y + 30;
    let mark = d.mark();
    d.goto((440, dock_y))?;
    settle(500);
    d.shot("l03-dock-hover-left")?;
    for (i, x) in [520, 600, 680].into_iter().enumerate() {
        d.goto((x, dock_y))?;
        burst(&mut d, &format!("dock-sweep{i}"), 3, 0, &mut notes)?;
    }
    settle(500);
    d.shot("l04-dock-hover-centre")?;
    let _ = mark;
    d.goto((640, 300))?;
    settle(700);
    super_d(&mut d)?;
    settle(800);

    // 3. A window opening: Files, captured as it appears.
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("open files")?;
    burst_when(&mut d, "open-files", mark, "wm: open window", 12, 16, &mut notes)?;
    d.expect("Tiger Files opens", mark, "gui: attached");
    settle(1200);
    let files = latest_window(&d.guest.log(), "Tiger Files").ok_or("Files window missing")?;
    d.shot("l05-files")?;
    d.report.check("the opening window logged its motion settling", d.guest.log().contains("motion settled after"), "");

    // 4. More windows: overlapping, one active.
    for (command, name, shot) in [
        ("open notes /home/tiger/scratch.txt", "Tiger Notes", "l06-notes"),
        ("open settings", "Tiger Settings", "l07-settings"),
        ("open about", "Tiger About", "l08-about"),
    ] {
        focus(&mut d, terminal)?;
        let mark = d.mark();
        d.type_line(command)?;
        d.expect(&format!("{name} opens"), mark, "gui: attached");
        settle(1100);
        d.shot(shot)?;
    }
    let settings = latest_window(&d.guest.log(), "Tiger Settings").ok_or("Settings window missing")?;
    d.shot("l09-overlapping-windows")?;

    // 5. Focus switching: click another window's title and watch the glass change.
    // (The Terminal was raised to type the commands above and now covers the
    // Files title bar, so the dock button is the way to reach it.)
    let mark = d.mark();
    let (tx, ty) = task_point(&d, files)?;
    d.goto((tx, ty))?;
    d.qmp.click("left")?;
    burst(&mut d, "focus-switch", 8, 18, &mut notes)?;
    d.expect("the dock button brings Files to the front", mark, &format!("wm: focus window {files}"));
    settle(600);
    d.shot("l10-focus-files-front")?;

    // 6. Dragging: pick the Files window up and carry it, dumping frames as it moves.
    let from = d.title_point(files)?;
    d.goto(from)?;
    d.qmp.mouse_button("left", true)?;
    settle(60);
    let begin = Instant::now();
    let mut stamps = Vec::new();
    for step in 0..10 {
        if d.guest.absolute_pointer {
            d.qmp.mouse_abs((from.0 + step * 28, from.1 + step * 10), (d.layout.screen_w, d.layout.screen_h))?;
        } else {
            d.qmp.mouse_move(28, 10)?;
        }
        settle(14);
        d.qmp.screendump(&d.shots.join(format!("seq-drag-{step:02}.ppm")), "ppm")?;
        stamps.push(begin.elapsed().as_millis());
    }
    d.shot("l11-drag-carried")?;
    d.qmp.mouse_button("left", false)?;
    let _ = writeln!(notes, "drag: 10 frames at host ms {stamps:?}");
    settle(700);
    d.shot("l12-drag-landed")?;
    d.report.check("the dragged window ended somewhere new", d.guest.log().contains(&format!("wm: moved window {files}")), "");

    // 7. Minimise toward the dock, then restore from it.
    let mark = d.mark();
    d.goto((tx, ty))?;
    d.qmp.click("left")?;
    burst(&mut d, "minimise", 12, 24, &mut notes)?;
    d.expect("the dock button minimises the focused window", mark, &format!("wm: minimize window {files}"));
    settle(700);
    d.shot("l13-minimised")?;
    let mark = d.mark();
    d.goto((tx, ty))?;
    d.qmp.click("left")?;
    burst(&mut d, "restore", 12, 24, &mut notes)?;
    d.expect("the dock button restores it", mark, &format!("wm: restore window {files}"));
    settle(800);
    d.shot("l14-restored")?;

    // 8. Maximise and restore through the title bar.
    let mark = d.mark();
    let title = d.title_point(files)?;
    d.double_click_at(title)?;
    burst(&mut d, "maximise", 10, 24, &mut notes)?;
    d.expect("double-clicking the title maximises", mark, &format!("wm: maximize window {files}"));
    settle(800);
    d.shot("l15-maximised")?;
    let mark = d.mark();
    let title = d.title_point(files)?;
    d.double_click_at(title)?;
    burst(&mut d, "unmaximise", 10, 24, &mut notes)?;
    d.expect("double-clicking again restores", mark, &format!("wm: unmaximize window {files}"));
    settle(800);

    // 9. A glass menu over the colourful wallpaper, captured as it opens.
    super_d(&mut d)?;
    settle(900);
    let mark = d.mark();
    d.goto((760, 380))?;
    d.qmp.click("right")?;
    burst(&mut d, "menu-open", 8, 20, &mut notes)?;
    d.expect("the desktop context menu opens", mark, "context menu: desktop");
    settle(600);
    d.shot("l16-glass-menu")?;
    d.qmp.send_key(&["esc"], 40)?;
    settle(500);
    // The same menu over high-contrast rocks and surf, with a row hovered: the
    // rim bends what is behind it and catches light beside the highlight.
    let mark = d.mark();
    d.goto((700, 560))?;
    d.qmp.click("right")?;
    d.expect("the menu opens over the rocks", mark, "context menu: desktop");
    settle(700);
    // The menu opened upward (there is no room below), covering about x 700-865, y 375-560.
    d.goto((770, 448))?;
    settle(900);
    d.shot("l16b-glass-menu-over-rocks")?;
    d.qmp.send_key(&["esc"], 40)?;
    settle(500);
    super_d(&mut d)?;
    settle(900);

    // 10. A notification sliding in.
    focus(&mut d, terminal)?;
    d.type_line("c-sleeper 1200")?;
    d.qmp.send_key(&["ctrl", "alt", "t"], 40)?;
    settle(3500);
    d.shot("l17-notification")?;

    // 11. Closing: the Files window recedes instead of vanishing.
    let mark = d.mark();
    let close = d.title_button(files, 0)?;
    d.goto(close)?;
    d.qmp.click("left")?;
    burst(&mut d, "close", 10, 20, &mut notes)?;
    d.expect("the close button closes the window", mark, &format!("wm: close window {files}"));
    d.expect("the closed window receded as a ghost", mark, "receding");
    settle(900);
    d.report.check("the ghost was released when its motion finished", d.guest.log().contains("closing window(s) released"), "");
    d.shot("l18-after-close")?;
    // The same application can be opened again.
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("open files")?;
    d.expect("Files opens again after being closed", mark, "gui: attached");
    settle(1200);
    d.shot("l19-reopened")?;

    // 12. Reduced transparency (the high-contrast tier): Settings -> Opaque.
    focus(&mut d, settings)?;
    settle(500);
    let (sx, sy, sw, _) = d.frame(settings)?;
    let width = (sw - 2 - 2 * 28 - 4 * 8) / 5;
    let button = (sx + 1 + 28 + 4 * (width + 8) + width / 2, sy + d.layout.title_h + 528 + 16);
    let mark = d.mark();
    d.click_at(button)?;
    d.expect("choosing Opaque switches to reduced transparency", mark, "Reduced transparency");
    settle(1200);
    d.shot("l20-opaque-settings")?;
    super_d(&mut d)?;
    settle(900);
    d.shot("l21-opaque-desktop")?;
    super_d(&mut d)?;
    settle(600);
    // And back to Auto.
    let auto = (sx + 1 + 28 + width / 2, sy + d.layout.title_h + 528 + 16);
    let mark = d.mark();
    d.click_at(auto)?;
    d.expect("choosing Auto restores the glass", mark, "glass quality Auto");
    settle(900);

    let log = d.guest.log();
    let compose: Vec<&str> = log.lines().filter(|l| l.contains("desktop: compose:")).collect();
    d.report.check("compose statistics were logged", !compose.is_empty(), compose.len().to_string());
    let settled: Vec<&str> = log.lines().filter(|l| l.contains("motion settled after")).collect();
    d.report.check("window motion settled (and logged its frame count)", !settled.is_empty(), settled.len().to_string());
    std::fs::write(d.shots.join("bursts.txt"), notes)?;
    std::fs::write(d.shots.join("motion.log"), settled.join("\n") + "\n")?;
    d.qmp.quit();
    Ok(())
}
