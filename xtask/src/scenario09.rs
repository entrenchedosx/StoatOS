//! External SDK applications in a booted guest (`cargo xtask sdk`).
//!
//! Three projects are generated with `new-app --template ...` (a file viewer
//! that uses the native file picker, a multi-window program, and a program that
//! keeps preferences in its persistent data directory), built and packaged with
//! the official SDK commands, installed through the Terminal, and driven with
//! real keyboard and pointer input. Every check reads what the guest logged.
//! A second boot proves the preferences really reached the disk.
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout, verify_userspace};
use crate::scenario02::{focus, latest_window};
use crate::smoke::{Guest, Report};
use crate::util::{self, Result, err};

const PACKAGES: &str = "/usr/share/packages";
const WAIT: Duration = Duration::from_secs(25);

/// (project name, template, package file)
const APPS: [(&str, &str, &str); 3] =
    [("file-viewer", "viewer", "viewer.sapp"), ("multi-window", "multiwindow", "multi.sapp"), ("prefs-demo", "prefs", "prefs.sapp")];

fn sample_text() -> String {
    (1..=120).map(|n| format!("line {n:03} of the sample file\n")).collect()
}

pub fn prepare(release: bool) -> Result<PathBuf> {
    let dir = util::build_dir().join("sdk-e2e");
    let _ = std::fs::remove_dir_all(&dir);
    let mut resources: Vec<(String, Vec<u8>)> = Vec::new();
    for (name, template, file) in APPS {
        let project = dir.join(name);
        crate::sdk::generate_with(name, &project, template)?;
        let package = std::fs::read(crate::sdk::package_project(&project, release)?)?;
        resources.push((format!("{PACKAGES}/{file}"), crate::trust::sign(&package)?));
    }
    resources.push(crate::trust::resource());
    resources.push((format!("{PACKAGES}/sample.txt"), sample_text().into_bytes()));
    resources.push((format!("{PACKAGES}/binary.txt"), b"text\0with a NUL byte\n".to_vec()));
    crate::build_image_with_resources(release, &[], None, &[], &[], Some("stoatos-sdk.img"), &resources)
}

pub fn run(release: bool, tcg: bool, memory_mib: u32) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    // The SDK fixture embeds signed packages and their sample documents.
    crate::LARGE_PAYLOAD_OK.store(memory_mib >= 512, std::sync::atomic::Ordering::Relaxed);
    let image = prepare(release)?;
    let evidence = util::build_dir().join("validation").join("sdk");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    let mut report = Report { rows: Vec::new() };
    let shots = evidence.join("screenshots");
    println!("boot 1: install and drive three SDK applications...");
    let mut guest = crate::smoke::boot_guest(image.clone(), data.clone(), evidence.join("serial1.log"), memory_mib, tcg, false)?;
    let outcome = first_boot(&mut guest, &shots, &mut report);
    if let Err(error) = &outcome {
        report.check("boot 1 scenario completed", false, error.to_string());
    }
    if outcome.is_ok() {
        let _ = guest.child.wait();
    } else {
        let _ = guest.child.kill();
    }
    drop(guest);
    if outcome.is_ok() {
        println!("boot 2: the preferences survived the power cycle...");
        let mut guest = crate::smoke::boot_guest(image, data, evidence.join("serial2.log"), memory_mib, tcg, false)?;
        let outcome = second_boot(&mut guest, &shots, &mut report);
        if let Err(error) = &outcome {
            report.check("boot 2 scenario completed", false, error.to_string());
        }
        let _ = guest.child.kill();
    }
    println!("\n{} checks, {} failed", report.rows.len(), report.failures());
    println!("evidence: {}", evidence.display());
    if report.failures() == 0 {
        util::remove_disposable_images(&evidence);
    }
    if report.failures() > 0 { err("the SDK scenario failed") } else { Ok(()) }
}

pub(crate) fn type_command(d: &mut Driver<'_>, terminal: u32, line: &str, label: &str, expected: &str) -> Result<bool> {
    focus(d, terminal)?;
    let mark = d.mark();
    d.type_line(line)?;
    Ok(d.expect(label, mark, expected))
}

/// Starts an installed app from the Terminal; returns the log mark, the
/// process id and the window ids whose title contains `title` (in open order).
pub(crate) fn launch(
    d: &mut Driver<'_>,
    terminal: u32,
    id: &str,
    ready: &str,
    title: &str,
    windows: usize,
) -> Result<(usize, u32, Vec<u32>)> {
    focus(d, terminal)?;
    let mark = d.mark();
    d.type_line(&format!("launch {id}"))?;
    d.guest.wait_after(mark, ready, WAIT)?;
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let log = d.guest.log();
        let tail = log.get(mark..).unwrap_or("");
        let ids: Vec<u32> = tail
            .lines()
            .filter_map(|line| {
                let (wid, t) = line.split("wm: open window ").nth(1)?.split_once(' ')?;
                t.contains(title).then(|| wid.parse().ok()).flatten()
            })
            .collect();
        if ids.len() >= windows {
            let short = id.rsplit('.').next().unwrap_or(id);
            let pid = tail
                .lines()
                .find(|l| l.contains("process: spawn pid=") && l.contains(&format!(" {short} entry=")))
                .and_then(|l| l.split("spawn pid=").nth(1)?.split_whitespace().next()?.parse::<u32>().ok())
                .ok_or("the launch did not log a process id")?;
            std::thread::sleep(Duration::from_millis(300));
            return Ok((mark, pid, ids));
        }
        if std::time::Instant::now() > deadline {
            return Err(format!("expected {windows} window(s) titled {title:?} after launching {id}").into());
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}

/// Window content origin on the screen.
pub(crate) fn origin(d: &Driver<'_>, window: u32) -> Result<(i32, i32)> {
    let (x, y, _, _) = d.frame(window)?;
    Ok((x + 1, y + d.layout.title_h))
}

pub(crate) fn click_in(d: &mut Driver<'_>, window: u32, p: (i32, i32)) -> Result<()> {
    let (ox, oy) = origin(d, window)?;
    d.click_at((ox + p.0, oy + p.1))
}

/// The number after `key=` in the last line containing `needle` after `mark`.
pub(crate) fn value_after(d: &Driver<'_>, mark: usize, needle: &str, key: &str) -> Option<i64> {
    let log = d.guest.log();
    let line = log.get(mark..)?.lines().rev().find(|l| l.contains(needle))?;
    line.split(&format!("{key}=")).nth(1)?.split(|c: char| !c.is_ascii_digit() && c != '-').next()?.parse().ok()
}

fn first_boot(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    std::thread::sleep(Duration::from_millis(1500));

    for (name, _, file) in APPS {
        type_command(
            &mut d,
            terminal,
            &format!("install {PACKAGES}/{file}"),
            &format!("{name} installs from its .sapp"),
            &format!("installer: installed {name}"),
        )?;
    }
    type_command(&mut d, terminal, "apps", "all three SDK applications are registered", "apps: 3 installed, 0 incomplete")?;

    viewer(&mut d, terminal)?;
    multi_window(&mut d, terminal)?;
    prefs(&mut d, terminal)?;
    type_command(&mut d, terminal, "shutdown", "the guest powers off cleanly", "powering off")?;
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while d.guest.child.try_wait()?.is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(300));
    }
    let log = d.guest.log();
    d.report.check("no kernel panic or exception during the run", !log.contains("KERNEL PANIC") && !log.contains("EXCEPTION"), "");
    Ok(())
}

fn reaped(d: &mut Driver<'_>, label: &str, mark: usize, pid: u32) {
    d.expect(label, mark, &format!("process: reaped pid={pid} "));
}

/// File Viewer: native picker (cancel, error, open, filter), scrolling, clean exit.
fn viewer(d: &mut Driver<'_>, terminal: u32) -> Result<()> {
    let (mark, pid, ids) = launch(d, terminal, "file-viewer", "file-viewer WINDOW 640x440", "File Viewer", 1)?;
    let win = ids[0];
    focus(d, win)?;
    d.shot("09-01-viewer-empty")?;
    // A click on Open shows the picker; Cancel leaves the viewer empty.
    let at = mark;
    click_in(d, win, (58, 22))?;
    d.expect("clicking Open shows the native file picker", at, "file-viewer PICKER OPEN");
    d.shot("09-02-viewer-picker")?;
    d.qmp.send_key(&["esc"], 60)?;
    d.expect("Escape cancels the picker", at, "file-viewer PICKER CANCELLED");
    let opened = d.guest.log().get(at..).unwrap_or("").contains("file-viewer OPENED");
    d.report.check("a cancelled picker opens nothing", !opened, "");

    // A binary file is refused with a reason; the viewer stays usable.
    let at = d.mark();
    d.qmp.send_key(&["ctrl", "o"], 60)?;
    d.expect("Ctrl+O shows the picker", at, "file-viewer PICKER OPEN");
    d.qmp.type_text(&format!("{PACKAGES}/binary.txt"))?;
    d.qmp.send_key(&["ret"], 60)?;
    d.expect(
        "a binary file is refused with a clear error",
        at,
        "file-viewer ERROR /usr/share/packages/binary.txt: This looks like a binary file",
    );
    d.shot("09-03-viewer-error")?;

    // A text file opens and scrolls.
    let at = d.mark();
    d.qmp.send_key(&["ctrl", "o"], 60)?;
    d.expect("the picker opens again", at, "file-viewer PICKER OPEN");
    d.qmp.type_text(&format!("{PACKAGES}/sample.txt"))?;
    d.qmp.send_key(&["ret"], 60)?;
    let text = sample_text();
    d.expect(
        "the chosen file is read completely",
        at,
        &format!("file-viewer OPENED /usr/share/packages/sample.txt {} bytes 120 lines", text.len()),
    );
    let at = d.mark();
    d.qmp.send_key(&["pgdn"], 60)?;
    d.expect("Page Down scrolls", at, "file-viewer SCROLL top=");
    let page = value_after(d, at, "file-viewer SCROLL", "top").unwrap_or(0);
    d.report.check("Page Down moves by a screenful", (10..=40).contains(&page), format!("top={page}"));
    let at = d.mark();
    d.qmp.send_key(&["end"], 60)?;
    d.expect("End jumps to the last page", at, "file-viewer SCROLL top=");
    let end = value_after(d, at, "file-viewer SCROLL", "top").unwrap_or(0);
    d.report.check("the last page ends at the last line", (90..=119).contains(&end) && end > page, format!("top={end}"));
    d.shot("09-04-viewer-scrolled")?;

    let at = d.mark();
    d.qmp.send_key(&["esc"], 60)?;
    reaped(d, "the viewer exits and its process is reaped", at, pid);
    Ok(())
}

/// Multi-window: separate state, closing one keeps the rest, cleanup on the last.
fn multi_window(d: &mut Driver<'_>, terminal: u32) -> Result<()> {
    let (mark, pid, ids) = launch(d, terminal, "multi-window", "multi-window WINDOW", "Multi Window", 2)?;
    let (w1, w2) = (ids[0], ids[1]);
    d.shot("09-05-multi-two-windows")?;
    let count = (99, 114);
    focus(d, w1)?;
    let at = d.mark();
    click_in(d, w1, count)?;
    d.expect("window 1 counts its own click", at, "CLICK total=1");
    focus(d, w2)?;
    let at = d.mark();
    click_in(d, w2, count)?;
    d.expect("window 2 starts at one: its state is separate", at, "CLICK total=1");
    let at = d.mark();
    click_in(d, w2, count)?;
    d.expect("window 2 counts on to two", at, "CLICK total=2");
    // A third window from the keyboard.
    let at = d.mark();
    d.qmp.send_key(&["ctrl", "n"], 60)?;
    d.expect("Ctrl+N opens a third window", at, "OPENED number=3");
    let third = latest_window(d.guest.log().get(at..).unwrap_or(""), "Multi Window").ok_or("no third window")?;
    d.shot("09-06-multi-three-windows")?;
    // Close the first window only.
    let at = d.mark();
    d.click_at(d.title_button(w1, 0)?)?;
    d.expect("closing window 1 leaves two running", at, "CLOSED remaining=2");
    let exited = d.guest.log().get(at..).unwrap_or("").contains("EXIT no windows left");
    d.report.check("the program did not exit with windows still open", !exited, "");
    focus(d, w2)?;
    let at = d.mark();
    click_in(d, w2, count)?;
    d.expect("the surviving window kept its own state", at, "CLICK total=3");
    let at = d.mark();
    d.click_at(d.title_button(w2, 0)?)?;
    d.expect("closing window 2 leaves one", at, "CLOSED remaining=1");
    focus(d, third)?;
    let at = d.mark();
    d.qmp.send_key(&["esc"], 60)?;
    d.expect("closing the last window ends the program", at, "EXIT no windows left");
    reaped(d, "the multi-window process is reaped", mark, pid);
    let log = d.guest.log();
    let tail = log.get(mark..).unwrap_or("");
    let all_closed = [w1, w2, third].iter().all(|w| tail.contains(&format!("wm: close window {w}")));
    d.report.check("every window the program opened was closed by the window manager", all_closed, "");
    Ok(())
}

/// Preferences: written on every change, restored by the next run.
fn prefs(d: &mut Driver<'_>, terminal: u32) -> Result<()> {
    let (mark, pid, ids) = launch(d, terminal, "prefs-demo", "prefs-demo WINDOW 460x290", "Prefs Demo", 1)?;
    let win = ids[0];
    d.expect("the first run has no saved settings and starts at launch 1", mark, "prefs-demo PREFS LOADED launches=1 accent=0 note=");
    d.expect("it saves them immediately", mark, "prefs-demo PREFS SAVED accent=0 launches=1");
    focus(d, win)?;
    let at = d.mark();
    click_in(d, win, (119, 128))?;
    d.expect("clicking the accent button changes and saves the accent", at, "prefs-demo PREFS SAVED accent=1 launches=1");
    d.qmp.type_text("hello")?;
    let at = d.mark();
    d.qmp.send_key(&["ret"], 60)?;
    d.expect("Enter saves the typed note", at, "prefs-demo PREFS SAVED accent=1 launches=1 note=hello");
    d.shot("09-07-prefs")?;
    let at = d.mark();
    d.qmp.send_key(&["esc"], 60)?;
    reaped(d, "the preferences app exits cleanly", at, pid);
    // A second run restores what the first saved.
    let (_, pid2, _) = launch(d, terminal, "prefs-demo", "prefs-demo WINDOW 460x290", "Prefs Demo", 1)?;
    let log = d.guest.log();
    d.report.check(
        "the next run restores accent, note and counts launch 2",
        log.contains("prefs-demo PREFS LOADED launches=2 accent=1 note=hello"),
        log.lines().rev().find(|l| l.contains("PREFS LOADED")).unwrap_or("").to_string(),
    );
    let _ = pid2;
    d.qmp.send_key(&["esc"], 60)?;
    std::thread::sleep(Duration::from_millis(500));
    Ok(())
}

fn second_boot(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    std::thread::sleep(Duration::from_millis(1500));
    type_command(&mut d, terminal, "apps", "the applications survived the reboot", "apps: 3 installed, 0 incomplete")?;
    let (mark, _, _) = launch(&mut d, terminal, "prefs-demo", "prefs-demo WINDOW 460x290", "Prefs Demo", 1)?;
    d.expect("after a reboot the preferences come back from disk", mark, "prefs-demo PREFS LOADED launches=3 accent=1 note=hello");
    d.shot("09-08-prefs-after-reboot")?;
    Ok(())
}
