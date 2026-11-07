//! Graphical applications are driven through emulated PS/2 input. Assertions
//! correlate compositor windows with real Ring 3 PIDs and private CR3 values.
use std::path::Path;
use std::time::{Duration, Instant};
use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, note_fingerprint, parse_layout, verify_userspace};
use crate::smoke::{Guest, Report};
use crate::util::{self, Result};

const PREFIX: &str = "TIGER02 ";
const DOCUMENT: &str = "/home/tiger/scratch.txt";
const CLIPBOARD_FILE: &str = "/home/tiger/clipboard02.txt";

fn value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace().find_map(|word| word.strip_prefix(key)?.strip_prefix('='))
}

fn owner(log: &str, window: u32) -> Option<u64> {
    log.lines().filter(|line| line.contains("gui: attached "))
        .find_map(|line| (value(line, "window")?.parse::<u32>().ok()? == window)
            .then(|| value(line, "pid")?.parse().ok()).flatten())
}

fn ring3_address_space(log: &str, pid: u64) -> Option<&str> {
    let entered = format!("ring3: entered pid={pid} ");
    if !log.lines().any(|line| line.contains(&entered) && line.contains("cs=0x23")) { return None; }
    log.lines().find(|line| line.contains(&format!("spawn pid={pid} ")))
        .and_then(|line| value(line, "cr3"))
}

fn latest_window(log: &str, needle: &str) -> Option<u32> {
    log.lines().rev().find_map(|line| {
        let (id, title) = line.split("wm: open window ").nth(1)?.split_once(' ')?;
        title.contains(needle).then(|| id.parse().ok()).flatten()
    })
}

fn task_point(d: &Driver<'_>, window: u32) -> Result<(i32, i32)> {
    let log = d.guest.log();
    // Authoritative desktop geometry handles shrinking task buttons at low
    // resolutions and removal of a terminated application's buttons.
    if let Some(point) = log.lines().rev().find_map(|line| {
        if !line.contains("desktop: task ") || value(line, "window")?.parse::<u32>().ok()? != window { return None; }
        let nums: Vec<i32> = value(line, "rect")?.split(',').map(str::parse).collect::<std::result::Result<_, _>>().ok()?;
        (nums.len() == 4).then(|| (nums[0] + nums[2] / 2, nums[1] + nums[3] / 2))
    }) { return Ok(point); }
    Err(format!("desktop never logged taskbar geometry for window {window}").into())
}

fn focus(d: &mut Driver<'_>, window: u32) -> Result<()> {
    let log = d.guest.log();
    let focused = log.lines().rev().find_map(|line| line.split("wm: focus window ").nth(1)?.trim().parse::<u32>().ok());
    let minimized = log.lines().rev().find_map(|line| {
        if line.contains(&format!("wm: minimize window {window}")) { Some(true) }
        else if line.contains(&format!("wm: restore window {window}")) { Some(false) }
        else { None }
    }).unwrap_or(false);
    if focused == Some(window) && !minimized { return Ok(()); }
    d.click_at(task_point(d, window)?)?;
    // Window events are queued asynchronously for their owning process.
    std::thread::sleep(Duration::from_millis(150));
    Ok(())
}

/// True once the probe's crashing window has closed and `window` regained
/// focus afterwards. The probe reports success before the compositor reaps its
/// windows, so typing straight away would deliver the first key to a window
/// that is about to disappear.
fn focus_restored_after_probe(tail: &str, window: u32) -> bool {
    let mut closed = false;
    for line in tail.lines() {
        if line.contains("wm: close window ") && line.contains("GUI probe deliberate crash") {
            closed = true;
        } else if closed
            && let Some(id) = line.split("wm: focus window ").nth(1).and_then(|rest| rest.trim().parse::<u32>().ok())
        {
            return id == window;
        }
    }
    false
}

fn wait_for_probe_windows_closed(d: &mut Driver<'_>, mark: usize, window: u32) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let log = d.guest.log();
        if log.get(mark..).is_some_and(|tail| focus_restored_after_probe(tail, window)) {
            // Cross-process key events travel asynchronously to the owner.
            std::thread::sleep(Duration::from_millis(150));
            return Ok(());
        }
        if Instant::now() >= deadline {
            return util::err("probe windows never closed and returned focus to the Terminal");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn app_identity(d: &mut Driver<'_>, window: u32, name: &str) -> Result<u64> {
    let log = d.guest.log();
    let pid = owner(&log, window).ok_or_else(|| format!("{name} window {window} has no userspace owner"))?;
    let cr3 = ring3_address_space(&log, pid);
    d.report.check(&format!("{name} renders from an isolated Ring 3 ELF"), cr3.is_some(), format!("window={window} pid={pid} cr3={cr3:?}"));
    if cr3.is_none() { return util::err(format!("{name} never entered Ring 3")); }
    Ok(pid)
}

fn expected_document() -> Result<String> {
    let original = std::fs::read_to_string(util::repo_root().join("assets/initramfs/home/tiger/scratch.txt"))?;
    Ok(format!("{PREFIX}{}", original.replace("\r\n", "\n").replace('\r', "\n")))
}

fn check_document(d: &mut Driver<'_>, from: usize, label: &str) -> Result<()> {
    let expected = expected_document()?;
    d.expect(label, from, &format!("notes: opened {DOCUMENT} ({} bytes)", expected.len()));
    d.expect("document content fingerprint matches the edited text", from, &format!("hash={:#x}", note_fingerprint(expected.as_bytes())));
    Ok(())
}

fn power_off(d: &mut Driver<'_>, terminal: u32, reboot: bool) -> Result<()> {
    focus(d, terminal)?;
    let mark = d.mark();
    // QEMU may close the input pipe immediately after the final Enter.
    let _ = d.type_line(if reboot { "reboot" } else { "shutdown" });
    d.expect("real userspace power request reaches the kernel", mark, if reboot { "power: restarting" } else { "ACPI S5" });
    let deadline = Instant::now() + Duration::from_secs(30);
    let exited = loop {
        if d.guest.child.try_wait()?.is_some() { break true; }
        if Instant::now() >= deadline { break false; }
        std::thread::sleep(Duration::from_millis(100));
    };
    d.report.check("the complete VM stops before persistence reboot", exited, "");
    if !exited { d.qmp.quit(); }
    Ok(())
}

pub fn run(guest: &mut Guest, shots: &Path, report: &mut Report, reboot: bool) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal never created a window")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    let terminal_pid = app_identity(&mut d, terminal, "Tiger Terminal")?;
    let boot = d.shot("02-01-boot")?;
    d.report.check("native desktop has real rendered content", boot.lit_fraction() > 0.9 && boot.distinct_colors() > 300, format!("{}x{}, {} colours", boot.width, boot.height, boot.distinct_colors()));
    let dark_top_rows = (0..boot.height.min(100)).filter(|&y| (0..boot.width).step_by(7).all(|x| boot.pixel(x, y).iter().all(|&c| c < 8))).count();
    d.report.check("guest framebuffer has no large black band above desktop", dark_top_rows < 8, format!("{dark_top_rows} wholly black rows among top100"));

    // Launcher and file navigation create separate real application processes.
    let mark = d.mark();
    d.click_at(d.layout.launcher_button)?;
    d.expect("mouse opens the native launcher", mark, "launcher opened");
    d.shot("02-02-launcher")?;
    d.click_at((d.layout.launcher_row0.0, d.layout.launcher_row0.1 + d.layout.launcher_row_pitch))?;
    d.expect("launcher starts Tiger Files", mark, "launcher: open Tiger Files");
    d.expect("Tiger Files creates a user graphical window", mark, "gui: attached");
    let files = latest_window(&d.guest.log(), "Tiger Files").ok_or("Files window missing")?;
    let files_pid = app_identity(&mut d, files, "Tiger Files")?;
    let mark = d.mark();
    d.qmp.send_key(&["down"], 40)?;
    d.qmp.send_key(&["down"], 40)?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("userspace Files opens a document in separate Notes", mark, &format!("files: open {DOCUMENT} in Tiger Notes"));
    d.expect("userspace Notes reads the document", mark, &format!("notes: opened {DOCUMENT}"));
    d.expect("Notes window attaches to compositor", mark, "gui: attached");
    let notes = latest_window(&d.guest.log(), "Tiger Notes").ok_or("Notes window missing")?;
    let notes_pid = app_identity(&mut d, notes, "Tiger Notes")?;
    let log = d.guest.log();
    let cr3s: std::collections::HashSet<_> = [terminal_pid, files_pid, notes_pid].into_iter().filter_map(|pid| ring3_address_space(&log, pid)).collect();
    d.report.check("three graphical processes have distinct private page tables", cr3s.len() == 3 && terminal_pid != files_pid && files_pid != notes_pid, format!("Terminal={terminal_pid}, Files={files_pid}, Notes={notes_pid}"));

    let mark = d.mark();
    d.qmp.type_text(PREFIX)?;
    d.qmp.send_key(&["ctrl", "z"], 40)?;
    d.expect("userspace Notes undo restores an edit", mark, "notes: undo:");
    d.qmp.send_key(&["ctrl", "y"], 40)?;
    d.expect("userspace Notes redo restores text", mark, "notes: redo:");
    d.qmp.send_key(&["ctrl", "s"], 40)?;
    let expected = expected_document()?;
    d.expect("userspace Notes saves persistent document", mark, &format!("notes: saved {DOCUMENT} ({} bytes)", expected.len()));
    d.expect("saved bytes have expected fingerprint", mark, &format!("hash={:#x}", note_fingerprint(expected.as_bytes())));
    d.shot("02-03-notes-saved")?;

    let mark = d.mark();
    d.click_at(d.title_button(notes, 2)?)?;
    d.expect("user-owned Notes window minimises", mark, &format!("minimize window {notes}"));
    d.click_at(task_point(&d, notes)?)?;
    d.expect("taskbar restores the user-owned Notes window", mark, &format!("restore window {notes}"));
    d.qmp.send_key(&["ctrl", "home"], 40)?;
    std::thread::sleep(Duration::from_millis(150));
    for _ in 0..PREFIX.len() { d.qmp.send_key(&["shift", "right"], 40)?; std::thread::sleep(Duration::from_millis(50)); }
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.shot("02-03b-notes-selection")?;
    std::thread::sleep(Duration::from_millis(200));
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.qmp.type_text("echo ")?;
    d.qmp.send_key(&["ctrl", "v"], 40)?;
    std::thread::sleep(Duration::from_millis(200));
    d.type_line(&format!(" > {CLIPBOARD_FILE}"))?;
    d.expect("clipboard transfers selected Notes text into Terminal", mark, &format!("terminal: exec: echo {PREFIX} > {CLIPBOARD_FILE}"));

    // Original command editing, completion, history and filesystem operations
    // now execute in the isolated Terminal through the public syscall API.
    for cmd in ["help", "ps", "pwd", "uptime", "ls /home/tiger", "cat /home/tiger/clipboard02.txt", "mounts", "df"] {
        let mark = d.mark(); d.type_line(cmd)?;
        d.expect(&format!("userspace Terminal executes `{cmd}`"), mark, &format!("terminal: exec: {cmd}"));
    }
    let mark = d.mark();
    d.type_line(&format!("open notes {CLIPBOARD_FILE}"))?;
    d.expect("pasted text reaches a separate application through a real file", mark, &format!("notes: opened {CLIPBOARD_FILE} (8 bytes)"));
    d.expect("clipboard output has exact content", mark, &format!("hash={:#x}", note_fingerprint(b"TIGER02\n")));
    d.expect("clipboard verification Notes creates its own window", mark, "gui: attached");
    let pasted = latest_window(&d.guest.log(), "Tiger Notes").ok_or("clipboard verification Notes missing")?;
    d.shot("02-04-clipboard-concurrent")?;
    d.click_at(d.title_button(pasted, 0)?)?;
    d.expect("closing a user window exits its application", mark, &format!("close window {pasted}"));

    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line(&format!("kill {notes_pid}"))?;
    d.expect("Terminal terminates Notes without terminating desktop", mark, &format!("terminal: terminated PID {notes_pid}"));
    d.expect("process exit reclaims graphical window", mark, &format!("close window {notes}"));
    d.expect("process exit reclaims private memory", mark, &format!("reaped pid={notes_pid} "));
    let mark = d.mark();
    d.type_line(&format!("open notes {DOCUMENT}"))?;
    check_document(&mut d, mark, "relaunching Notes reopens the saved document")?;
    d.expect("relaunched Notes receives a new graphical window", mark, "gui: attached");
    let notes = latest_window(&d.guest.log(), "Tiger Notes").ok_or("relaunched Notes missing")?;
    let new_pid = app_identity(&mut d, notes, "relaunched Tiger Notes")?;
    d.report.check("relaunch allocates a new process identity", new_pid != notes_pid, format!("old={notes_pid} new={new_pid}"));
    let mark = d.mark();
    let (x, y, _, _) = d.frame(notes)?;
    d.drag(d.title_point(notes)?, (60, 30))?;
    d.expect("dragging a user window works", mark, &format!("moved window {notes} to ({}, {})", x + 60, y + 30));
    let (_, _, w, h) = d.frame(notes)?;
    let (x, y, _, _) = d.frame(notes)?;
    d.drag((x + w - 2, y + h - 2), (30, 20))?;
    d.expect("resizing a user window sends geometry updates", mark, &format!("resized window {notes} to {}x{}", w + 30, h + 20));
    d.shot("02-05-relaunched-notes")?;

    focus(&mut d, files)?;
    let mark = d.mark();
    d.qmp.send_key(&["f2"], 40)?; d.qmp.type_text("smoke02-dir")?; d.qmp.send_key(&["ret"], 40)?;
    d.expect("userspace Files creates a persistent directory", mark, "files: created /home/tiger/smoke02-dir");
    d.qmp.send_key(&["delete"], 40)?;
    d.expect("userspace Files deletes the selected directory", mark, "files: deleted /home/tiger/smoke02-dir");

    focus(&mut d, terminal)?;
    let mark = d.mark(); d.type_line("run /bin/fault-null.elf")?;
    d.expect("another userspace page fault remains contained", mark, "fault contained: pid=");
    let mark = d.mark(); d.type_line("echo desktop-survived")?;
    d.expect("desktop and Terminal remain usable after process fault", mark, "terminal: exec: echo desktop-survived");
    let mark = d.mark(); d.type_line("run /bin/gui-probe.elf")?;
    let probes = d.guest.wait_after(mark, "gui isolation probes PASS ownership dimensions pointers crash cleanup", Duration::from_secs(90));
    d.report.check("malformed graphical IPC, ownership and GUI-crash cleanup probes", probes.is_ok(), probes.err().map_or(String::new(), |e| e.to_string()));
    d.expect("foreign window handles are denied before child crashes", mark, "gui child PASS foreign handles denied; deliberate UD2 follows");
    let closed = wait_for_probe_windows_closed(&mut d, mark, terminal);
    d.report.check("probe windows close and the Terminal regains focus", closed.is_ok(), closed.err().map_or(String::new(), |e| e.to_string()));
    let mark = d.mark(); d.type_line("run /bin/storage-test.elf")?;
    let storage = d.guest.wait_after(mark, "storage-test create PASS six MiB document synced", Duration::from_secs(180));
    d.report.check("real userspace creates and syncs a file larger than four MiB", storage.is_ok(), storage.err().map_or(String::new(), |e| e.to_string()));
    d.expect("directory, truncate, rename, delete and capacity errors propagate", mark, "storage-test operations PASS create read write truncate rename delete capacity errors");
    d.expect("every byte of the six MiB file is read and checked", mark, "storage-test six MiB integrity PASS bytes=6291456 hash=0xb18c45c6ce6a0685");
    let capacity_log = d.guest.log();
    if capacity_log.contains("storage-test exhausted disk PASS") {
        d.report.check("actual disk exhaustion preserves existing documents", true, "standalone probe reached ENOSPC and removed its fixture");
    }
    let mark = d.mark(); d.type_line("echo ipc-storage-survived")?;
    d.expect("desktop remains responsive after hostile GUI and disk probes", mark, "terminal: exec: echo ipc-storage-survived");
    let log = d.guest.log();
    d.report.check("no kernel panic or exception during graphical application session", !log.contains("KERNEL PANIC") && !log.contains("KERNEL EXCEPTION"), "");
    power_off(&mut d, terminal, reboot)
}

pub fn run_persistence(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let terminal = find_window(&log, "Terminal").ok_or("second boot Terminal missing")?;
    let layout = parse_layout(&log)?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    app_identity(&mut d, terminal, "second-boot Tiger Terminal")?;
    let mark = d.mark();
    d.type_line(&format!("open notes {DOCUMENT}"))?;
    check_document(&mut d, mark, "saved document survives complete TigerOS reboot")?;
    d.expect("second-boot Notes is an actual userspace graphical process", mark, "gui: attached");
    let notes = latest_window(&d.guest.log(), "Tiger Notes").ok_or("second-boot Notes missing")?;
    app_identity(&mut d, notes, "second-boot Tiger Notes")?;
    let shot = d.shot("02-06-persisted-after-reboot")?;
    d.report.check("persistent document renders through graphical IPC after reboot", shot.distinct_colors() > 300 && shot.lit_fraction() > 0.9, "");
    focus(&mut d, terminal)?;
    let mark = d.mark(); d.type_line("run /bin/storage-test.elf")?;
    let storage = d.guest.wait_after(mark, "storage-test reboot recovery PASS existing six MiB document was not recreated", Duration::from_secs(180));
    d.report.check("six MiB data survives reboot without recreating the file", storage.is_ok(), storage.err().map_or(String::new(), |e| e.to_string()));
    d.expect("reboot verifies all large-file bytes and content fingerprint", mark, "storage-test six MiB integrity PASS bytes=6291456 hash=0xb18c45c6ce6a0685");
    power_off(&mut d, terminal, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn probe_focus_return_requires_close_before_focus() {
        let early = "wm: focus window 1
wm: open window 7 \"GUI probe deliberate crash\" at (1, 2)
";
        assert!(!focus_restored_after_probe(early, 1));
        let closing = "wm: close window 6 \"GUI isolation probe\"
wm: close window 7 \"GUI probe deliberate crash\"
";
        assert!(!focus_restored_after_probe(closing, 1));
        let done = format!("{closing}wm: focus window 1
");
        assert!(focus_restored_after_probe(&done, 1));
        assert!(!focus_restored_after_probe(&done, 2));
        assert!(!focus_restored_after_probe(&format!("{closing}wm: focus window 10
"), 1));
    }
    #[test]
    fn graphical_identity_requires_real_ring3_entry() {
        let log = "process: spawn pid=41 parent=0 tiger-notes entry=0x400000 cr3=0x123000\nprocess: ring3: entered pid=41 tiger-notes cs=0x23\ngui: attached pid=41 handle=9 window=3 kind=2\n";
        assert_eq!(owner(log, 3), Some(41));
        assert_eq!(ring3_address_space(log, 41), Some("0x123000"));
        assert_eq!(ring3_address_space(log, 42), None);
        assert_eq!(ring3_address_space("process: spawn pid=1 parent=0 cr3=0x123000", 1), None);
    }
}
