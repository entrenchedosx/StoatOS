//! Graphical applications are driven through emulated PS/2 input. Assertions
//! correlate compositor windows with real Ring 3 PIDs and private CR3 values.
use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, note_fingerprint, parse_layout, verify_userspace};
use crate::smoke::{Guest, Report};
use crate::util::{self, Result};
use std::path::Path;
use std::time::{Duration, Instant};

const PREFIX: &str = "STOAT02 ";
const DOCUMENT: &str = "/home/stoat/scratch.txt";
const CLIPBOARD_FILE: &str = "/home/stoat/clipboard02.txt";

fn value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace().find_map(|word| word.strip_prefix(key)?.strip_prefix('='))
}

fn owner(log: &str, window: u32) -> Option<u64> {
    log.lines()
        .filter(|line| line.contains("gui: attached "))
        .find_map(|line| (value(line, "window")?.parse::<u32>().ok()? == window).then(|| value(line, "pid")?.parse().ok()).flatten())
}

fn ring3_address_space(log: &str, pid: u64) -> Option<&str> {
    let entered = format!("ring3: entered pid={pid} ");
    if !log.lines().any(|line| line.contains(&entered) && line.contains("cs=0x23")) {
        return None;
    }
    log.lines().find(|line| line.contains(&format!("spawn pid={pid} "))).and_then(|line| value(line, "cr3"))
}

pub(crate) fn latest_window(log: &str, needle: &str) -> Option<u32> {
    log.lines().rev().find_map(|line| {
        let (id, title) = line.split("wm: open window ").nth(1)?.split_once(' ')?;
        title.contains(needle).then(|| id.parse().ok()).flatten()
    })
}

pub(crate) struct DockEntry {
    pub(crate) key: String,
    pub(crate) pinned: bool,
    pub(crate) focused: bool,
    pub(crate) running: bool,
    pub(crate) windows: Vec<u32>,
    pub(crate) rect: (i32, i32, i32, i32),
}

fn entry_windows(line: &str) -> Option<Vec<u32>> {
    let value = value(line, "windows")?;
    if value == "-" {
        return Some(Vec::new());
    }
    value.split(',').map(str::parse).collect::<std::result::Result<_, _>>().ok()
}

/// The merged dock entry that owns `window`, from the desktop's authoritative
/// geometry. A pinned application and an unpinned running application both use
/// this one contract.
pub(crate) fn dock_entry(d: &Driver<'_>, window: u32) -> Result<DockEntry> {
    let log = d.guest.log();
    log.lines()
        .rev()
        .find_map(|line| {
            if !line.contains("desktop: dock entry=") {
                return None;
            }
            let windows = entry_windows(line)?;
            if !windows.contains(&window) {
                return None;
            }
            let rect: Vec<i32> = value(line, "rect")?.split(',').map(str::parse).collect::<std::result::Result<_, _>>().ok()?;
            (rect.len() == 4).then(|| DockEntry {
                key: value(line, "entry").unwrap_or_default().to_string(),
                pinned: value(line, "pinned") == Some("1"),
                focused: value(line, "focused") == Some("1"),
                running: value(line, "running") == Some("1"),
                windows,
                rect: (rect[0], rect[1], rect[2], rect[3]),
            })
        })
        .ok_or_else(|| format!("desktop never logged a dock entry for window {window}").into())
}

pub(crate) fn dock_point(d: &Driver<'_>, window: u32) -> Result<(i32, i32)> {
    let entry = dock_entry(d, window)?;
    let (x, y, w, h) = entry.rect;
    Ok((x + w / 2, y + h / 2))
}

/// Centre of a pin row, including a pin with no open window. Used to prove
/// that activating a pinned application launches only when it has none.
pub(crate) fn dock_pin_point(d: &Driver<'_>, app: &str) -> Result<(i32, i32)> {
    let log = d.guest.log();
    log.lines()
        .rev()
        .find_map(|line| {
            if !line.contains("desktop: dock entry=") || value(line, "pinned") != Some("1") || value(line, "app") != Some(app) {
                return None;
            }
            let rect: Vec<i32> = value(line, "rect")?.split(',').map(str::parse).collect::<std::result::Result<_, _>>().ok()?;
            (rect.len() == 4).then(|| (rect[0] + rect[2] / 2, rect[1] + rect[3] / 2))
        })
        .ok_or_else(|| format!("desktop never logged a pinned dock entry for {app}").into())
}

/// Whether any dock entry still lists `window`. Used to prove that closing an
/// unpinned application's last window removes its row.
pub(crate) fn dock_window_present(log: &str, window: u32) -> bool {
    log.lines().filter(|line| line.contains("desktop: dock entry=")).filter_map(entry_windows).any(|windows| windows.contains(&window))
}

pub(crate) fn focus(d: &mut Driver<'_>, window: u32) -> Result<()> {
    // Let queued close/focus events settle before deciding whether the
    // taskbar entry would toggle the window into a minimized state.
    std::thread::sleep(Duration::from_millis(200));
    let log = d.guest.log();
    let focused = log.lines().rev().find_map(|line| line.split("wm: focus window ").nth(1)?.trim().parse::<u32>().ok());
    let minimized = log
        .lines()
        .rev()
        .find_map(|line| {
            if line.contains(&format!("wm: minimize window {window}")) {
                Some(true)
            } else if line.contains(&format!("wm: restore window {window}")) {
                Some(false)
            } else {
                None
            }
        })
        .unwrap_or(false);
    if focused == Some(window) && !minimized {
        return Ok(());
    }
    d.click_at(dock_point(d, window)?)?;
    // Window events are queued asynchronously for their owning process.
    std::thread::sleep(Duration::from_millis(150));
    Ok(())
}

/// True once windows whose title starts with `title_prefix` have opened and
/// every one of them has closed again. A probe reports success before the
/// compositor reaps its windows, and whether a crashing child manages to attach
/// a window first varies with scheduling, so this tracks whichever windows
/// actually opened rather than assuming a fixed pair. Typing earlier would
/// deliver the first key to a window that is about to disappear.
pub(crate) fn probe_windows_closed(tail: &str, title_prefix: &str) -> bool {
    let marked = format!("\"{title_prefix}");
    let id_of = |line: &str, marker: &str| line.split(marker).nth(1)?.split_whitespace().next()?.parse::<u32>().ok();
    let mut open = Vec::new();
    let mut seen = false;
    for line in tail.lines() {
        if let Some(id) = id_of(line, "wm: open window ").filter(|_| line.contains(&marked)) {
            open.push(id);
            seen = true;
        } else if let Some(id) = id_of(line, "wm: close window ") {
            open.retain(|&w| w != id);
        }
    }
    seen && open.is_empty()
}

/// Polls the serial log written after `mark` until `done` accepts it, then lets
/// cross-process input settle (key events travel asynchronously to their owner).
fn wait_until(d: &mut Driver<'_>, mark: usize, what: &str, done: impl Fn(&str) -> bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let log = d.guest.log();
        if done(crate::smoke::tail_from(&log, mark)) {
            std::thread::sleep(Duration::from_millis(300));
            return Ok(());
        }
        if Instant::now() >= deadline {
            return util::err(format!("timed out waiting until {what}"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_for_probe_windows_closed(d: &mut Driver<'_>, mark: usize, title_prefix: &str) -> Result<()> {
    wait_until(d, mark, &format!("windows titled {title_prefix:?} have closed"), |tail| probe_windows_closed(tail, title_prefix))
}

/// A process that dies instantly never gets its window attached by the
/// compositor, so the only evidence of cleanup is the kernel destroying its
/// surface after the process announced the crash.
fn crash_window_reclaimed(tail: &str, announcement: &str) -> bool {
    tail.split_once(announcement).is_some_and(|(_, after)| after.contains("gui: destroy pid="))
}

pub(crate) fn app_identity(d: &mut Driver<'_>, window: u32, name: &str) -> Result<u64> {
    let log = d.guest.log();
    let pid = owner(&log, window).ok_or_else(|| format!("{name} window {window} has no userspace owner"))?;
    let cr3 = ring3_address_space(&log, pid);
    d.report.check(&format!("{name} renders from an isolated Ring 3 ELF"), cr3.is_some(), format!("window={window} pid={pid} cr3={cr3:?}"));
    if cr3.is_none() {
        return util::err(format!("{name} never entered Ring 3"));
    }
    Ok(pid)
}

/// Records the kernel's memory accounting at this point of the scenario: runs
/// `memprobe` in the Terminal and reports free frames, the low-water mark and
/// the biggest consumers, so every run leaves a memory profile behind.
fn probe_memory(d: &mut Driver<'_>, terminal: u32, label: &str) -> Result<()> {
    // The probe runs in the Terminal; hand the focus back afterwards so the
    // steps that follow still talk to the application they expect.
    let previous = d.guest.log().lines().rev().find_map(|line| line.split("wm: focus window ").nth(1)?.trim().parse::<u32>().ok());
    focus(d, terminal)?;
    let mark = d.mark();
    d.type_line("run /bin/memprobe.elf")?;
    let done = d.guest.wait_after(mark, "memprobe end", Duration::from_secs(30));
    let detail = match &done {
        Ok(tail) => {
            let get = |key: &str| tail.lines().find_map(|line| value(line, key)).unwrap_or("?");
            format!(
                "free_frames={} min_free_frames={} heap_kib={} process_frames_kib={} gui_surface_kib={} wm_backing_kib={} unaccounted_kib={}",
                get("frames_free"),
                get("frames_min_free"),
                get("kernel_heap_kib"),
                get("process_frames_kib"),
                get("gui_server_surface_kib"),
                get("wm_backing_kib"),
                get("unaccounted_kib")
            )
        }
        Err(e) => e.to_string(),
    };
    d.report.check(&format!("memory profile: {label}"), done.is_ok(), detail);
    if let Some(previous) = previous.filter(|&window| window != terminal) {
        focus(d, previous)?;
    }
    Ok(())
}

fn expected_document() -> Result<String> {
    let original = std::fs::read_to_string(util::repo_root().join("assets/initramfs/home/stoat/scratch.txt"))?;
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
        if d.guest.child.try_wait()?.is_some() {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    d.report.check("the complete VM stops before persistence reboot", exited, "");
    if !exited {
        d.qmp.quit();
    }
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
    let terminal_pid = app_identity(&mut d, terminal, "Terminal")?;
    probe_memory(&mut d, terminal, "Terminal only")?;
    let boot = d.shot("02-01-boot")?;
    d.report.check(
        "native desktop has real rendered content",
        boot.lit_fraction() > 0.9 && boot.distinct_colors() > 300,
        format!("{}x{}, {} colours", boot.width, boot.height, boot.distinct_colors()),
    );
    let dark_top_rows =
        (0..boot.height.min(100)).filter(|&y| (0..boot.width).step_by(7).all(|x| boot.pixel(x, y).iter().all(|&c| c < 8))).count();
    d.report.check(
        "guest framebuffer has no large black band above desktop",
        dark_top_rows < 8,
        format!("{dark_top_rows} wholly black rows among top100"),
    );

    // Launcher and file navigation create separate real application processes.
    let mark = d.mark();
    d.click_at(d.layout.launcher_button)?;
    d.expect("mouse opens the native launcher", mark, "launcher opened");
    d.shot("02-02-launcher")?;
    d.click_at((d.layout.launcher_row0.0, d.layout.launcher_row0.1 + d.layout.launcher_row_pitch))?;
    d.expect("launcher starts Files", mark, "launcher: open Files");
    d.expect("Files creates a user graphical window", mark, "gui: attached");
    let files = latest_window(&d.guest.log(), "Files").ok_or("Files window missing")?;
    let files_pid = app_identity(&mut d, files, "Files")?;
    // Capture the release composition using real pointer gestures, then restore
    // both frames so the functional scenario retains its established geometry.
    let original_files = d.frame(files)?;
    let original_terminal = d.frame(terminal)?;
    let move_to = |d: &mut Driver<'_>, id, x, y| -> Result<()> {
        focus(d, id)?;
        let (old_x, old_y, _, _) = d.frame(id)?;
        d.drag((old_x + 90, old_y + 18), (x - old_x, y - old_y))
    };
    let sw = d.layout.screen_w;
    let sh = d.layout.screen_h;
    move_to(&mut d, terminal, 34, (sh / 4).max(100))?;
    move_to(&mut d, files, (sw - original_files.2 - 36).max(160), 65)?;
    d.shot("02-02b-premium-desktop")?;
    move_to(&mut d, terminal, original_terminal.0, original_terminal.1)?;
    move_to(&mut d, files, original_files.0, original_files.1)?;

    // The compositor has attached the window, but the app's event loop may not
    // yet own the keyboard; let the focus handoff settle before typing.
    std::thread::sleep(Duration::from_millis(250));
    let mark = d.mark();
    // Home contains Desktop and Documents directories first, then files.
    // Third row is scratch.txt.
    d.qmp.send_key(&["down"], 40)?;
    d.qmp.send_key(&["down"], 40)?;
    d.qmp.send_key(&["down"], 40)?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("userspace Files opens a document in separate Notes", mark, &format!("files: open {DOCUMENT} in Notes"));
    d.expect("userspace Notes reads the document", mark, &format!("notes: opened {DOCUMENT}"));
    d.expect("Notes window attaches to compositor", mark, "gui: attached");
    let notes = latest_window(&d.guest.log(), "Notes").ok_or("Notes window missing")?;
    let notes_pid = app_identity(&mut d, notes, "Notes")?;
    probe_memory(&mut d, terminal, "Terminal, Files and Notes")?;
    let log = d.guest.log();
    let cr3s: std::collections::HashSet<_> =
        [terminal_pid, files_pid, notes_pid].into_iter().filter_map(|pid| ring3_address_space(&log, pid)).collect();
    d.report.check(
        "three graphical processes have distinct private page tables",
        cr3s.len() == 3 && terminal_pid != files_pid && files_pid != notes_pid,
        format!("Terminal={terminal_pid}, Files={files_pid}, Notes={notes_pid}"),
    );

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
    d.click_at(dock_point(&d, notes)?)?;
    d.expect("dock restores the user-owned Notes window", mark, &format!("restore window {notes}"));
    d.qmp.send_key(&["ctrl", "home"], 40)?;
    std::thread::sleep(Duration::from_millis(150));
    for _ in 0..PREFIX.len() {
        d.qmp.send_key(&["shift", "right"], 40)?;
        std::thread::sleep(Duration::from_millis(50));
    }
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
    for cmd in ["help", "ps", "pwd", "uptime", "ls /home/stoat", "cat /home/stoat/clipboard02.txt", "mounts", "df"] {
        let mark = d.mark();
        d.type_line(cmd)?;
        d.expect(&format!("userspace Terminal executes `{cmd}`"), mark, &format!("terminal: exec: {cmd}"));
    }
    let mark = d.mark();
    d.type_line(&format!("open notes {CLIPBOARD_FILE}"))?;
    d.expect("pasted text reaches a separate application through a real file", mark, &format!("notes: opened {CLIPBOARD_FILE} (8 bytes)"));
    d.expect("clipboard output has exact content", mark, &format!("hash={:#x}", note_fingerprint(b"STOAT02\n")));
    d.expect("clipboard verification Notes creates its own window", mark, "gui: attached");
    let pasted = latest_window(&d.guest.log(), "Notes").ok_or("clipboard verification Notes missing")?;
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
    let notes = latest_window(&d.guest.log(), "Notes").ok_or("relaunched Notes missing")?;
    let new_pid = app_identity(&mut d, notes, "relaunched Notes")?;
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
    d.qmp.send_key(&["ctrl", "n"], 40)?;
    d.qmp.type_text("smoke02-dir")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("userspace Files creates a persistent directory", mark, "files: created /home/stoat/smoke02-dir");
    // Delete is two-step: the first press arms confirmation, the second
    // press performs the removal.
    d.qmp.send_key(&["delete"], 40)?;
    d.qmp.send_key(&["delete"], 40)?;
    d.expect("userspace Files moves the selected directory to Trash", mark, "files: trashed /home/stoat/smoke02-dir");

    // Enter routes image files to the isolated viewer. An empty image should
    // produce a clear error and leave the Files window usable.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "n"], 40)?;
    d.qmp.type_text("assoc.png")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("userspace Files creates a file", mark, "files: created /home/stoat/assoc.png");
    let mark = d.mark();
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("Files routes the PNG through the image association", mark, "files: open image /home/stoat/assoc.png");
    d.expect("the viewer reports an unreadable image", mark, "viewer: error path=/home/stoat/assoc.png");
    d.expect("the viewer opens its diagnostic window", mark, "\"assoc.png — can't display\"");
    let viewer = latest_window(&d.guest.log(), "assoc.png — can't display").ok_or("image diagnostic window missing")?;
    app_identity(&mut d, viewer, "Image Viewer")?;
    focus(&mut d, viewer)?;
    d.qmp.send_key(&["alt", "f4"], 40)?;
    focus(&mut d, files)?;
    let mark = d.mark();
    d.qmp.send_key(&["delete"], 40)?;
    d.qmp.send_key(&["delete"], 40)?;
    d.expect("userspace Files moves the test file to Trash", mark, "files: trashed /home/stoat/assoc.png");

    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("run /bin/fault-null.elf")?;
    d.expect("another userspace page fault remains contained", mark, "fault contained: pid=");
    let mark = d.mark();
    d.type_line("echo desktop-survived")?;
    d.expect("desktop and Terminal remain usable after process fault", mark, "terminal: exec: echo desktop-survived");

    // C programs run from the Terminal: arguments, exit status, crashes, pipes and redirection.
    for (command, label, expected) in [
        ("c-hello", "the Terminal runs a C program by name and waits for it", "terminal: ran 1 program(s): exit status 0"),
        ("c-exitcode 7", "the Terminal reports a C program's exit status", "terminal: ran 1 program(s): exit status 7"),
        (
            "c-crash null",
            "the Terminal reports a crashed C program without disturbing the desktop",
            "exit status 142 (crashed: page fault)",
        ),
        ("c-args one two", "the Terminal passes arguments to a C program", "terminal: output: argc=3"),
        (
            "c-gen 9000 | c-count > /tmp/terminal-pipe.txt",
            "the Terminal connects two C programs with a pipe and redirects the result",
            "terminal: output: bytes=9000 lines=0 pattern=ok",
        ),
        (
            "echo piped through the terminal | c-upper",
            "a Terminal builtin feeds a C program through a pipe",
            "terminal: output: PIPED THROUGH THE TERMINAL",
        ),
        (
            "c-wc < /etc/motd",
            "the Terminal redirects a file into a C program's standard input",
            "terminal: ran 1 program(s): exit status 0",
        ),
    ] {
        let mark = d.mark();
        d.type_line(command)?;
        d.expect(label, mark, expected);
    }
    // A line may join commands with `;`, `&&` and `||`. Commands after the
    // first are expanded only when their turn comes, so an assignment or `$?`
    // earlier on the line reaches them.
    let mark = d.mark();
    d.type_line("echo list-first; echo list-second")?;
    d.expect("a `;` list runs its first command", mark, "terminal: exec: echo list-first");
    d.expect("a `;` list runs its second command", mark, "terminal: exec: echo list-second");
    let log = d.guest.log();
    let tail = crate::smoke::tail_from(&log, mark);
    let order = tail.find("terminal: exec: echo list-first").zip(tail.find("terminal: exec: echo list-second"));
    d.report.check("a `;` list runs its commands in order", order.is_some_and(|(a, b)| a < b), "");

    let mark = d.mark();
    d.type_line("c-hello && echo and-ran")?;
    d.expect("a successful program lets the rest of an `&&` list run", mark, "terminal: exec: echo and-ran");
    let mark = d.mark();
    d.type_line("c-exitcode 7 && echo and-skipped")?;
    d.expect("a failed program skips the rest of an `&&` list", mark, "terminal: skipped: echo and-skipped");
    let log = d.guest.log();
    let tail = crate::smoke::tail_from(&log, mark);
    d.report.check("a skipped command never runs", !tail.contains("terminal: exec: echo and-skipped"), "");

    let mark = d.mark();
    d.type_line("c-exitcode 7 || echo or-ran")?;
    d.expect("a failed program lets the rest of an `||` list run", mark, "terminal: exec: echo or-ran");
    let mark = d.mark();
    d.type_line("echo fine || echo or-skipped")?;
    d.expect("a successful command skips the rest of an `||` list", mark, "terminal: skipped: echo or-skipped");

    // Expansion is observed through a program's exit status: a literal `$?` or
    // `$SMOKE02` reaches `c-exitcode` as text, and `atoi` then exits 0.
    let mark = d.mark();
    d.type_line("cd /no-such-dir-smoke02; c-exitcode $?")?;
    d.expect("`$?` on a list sees the command before it", mark, "terminal: ran 1 program(s): exit status 1");
    let mark = d.mark();
    d.type_line("SMOKE02=7; c-exitcode $SMOKE02")?;
    d.expect("an assignment reaches a later command on the same line", mark, "terminal: ran 1 program(s): exit status 7");

    let mark = d.mark();
    d.type_line("echo broken;; echo never")?;
    d.expect("a missing command between separators is reported", mark, "terminal: error shown: parse error: missing command next to");
    let log = d.guest.log();
    let tail = crate::smoke::tail_from(&log, mark);
    d.report.check(
        "a malformed list runs nothing",
        !tail.contains("terminal: exec: echo broken") && !tail.contains("terminal: exec: echo never"),
        "",
    );

    let mark = d.mark();
    d.type_line("echo after-c-programs")?;
    d.expect("the Terminal keeps working after running C programs", mark, "terminal: exec: echo after-c-programs");
    let mark = d.mark();
    d.type_line("run /bin/gui-probe.elf")?;
    let probes = d.guest.wait_after(mark, "gui isolation probes PASS ownership dimensions pointers crash cleanup", Duration::from_secs(90));
    d.report.check(
        "malformed graphical IPC, ownership and GUI-crash cleanup probes",
        probes.is_ok(),
        probes.err().map_or(String::new(), |e| e.to_string()),
    );
    d.expect(
        "foreign window handles are denied before child crashes",
        mark,
        "gui child PASS foreign handles denied; deliberate UD2 follows",
    );
    let closed = wait_for_probe_windows_closed(&mut d, mark, "GUI ");
    d.report.check("probe windows are closed and reclaimed", closed.is_ok(), closed.err().map_or(String::new(), |e| e.to_string()));

    // ---- shared-memory surfaces: hostile clients, then what presenting costs ----
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("run /bin/surface-probe.elf")?;
    // Both outcomes print a line starting with the program name; only PASS is success.
    let hostile = d.guest.wait_after(mark, "surface-probe: surface-probe ", Duration::from_secs(150));
    let verdict =
        hostile.as_ref().map(|tail| tail.lines().find(|line| line.contains("surface-probe: surface-probe ")).unwrap_or("").to_string());
    d.report.check(
        "hostile shared-surface clients (invalid, foreign, overflowing, wrong-buffer, NX, use-after-destroy, crashing, exhausting) are contained and every frame reclaimed",
        verdict.as_ref().is_ok_and(|line| line.contains("surface-probe PASS")),
        verdict.as_ref().map_or_else(|e| e.to_string(), |line| line.split("surface-probe: ").nth(1).unwrap_or("").to_string()),
    );
    if let Ok(tail) = &hostile {
        let faults = tail.matches("fault contained").count();
        d.report.check(
            "the NX, use-after-destroy and crash children each ended in a contained fault",
            faults >= 3,
            format!("{faults} contained faults while the probe ran"),
        );
    }
    // Three runs: a single one is too noisy to compare strategies by (the
    // client clock has millisecond resolution and the desktop competes for the CPU).
    for run in 1..=3 {
        focus(&mut d, terminal)?;
        let mark = d.mark();
        d.type_line("run /bin/gui-bench.elf")?;
        let bench = d.guest.wait_after(mark, "gui-bench PASS", Duration::from_secs(120));
        d.report.check(
            &format!("presentation benchmark run {run}: copying, shared and zero-copy windows"),
            bench.is_ok(),
            bench.as_ref().err().map_or(String::new(), |e| e.to_string()),
        );
        if let Ok(tail) = &bench {
            for line in tail.lines().filter(|line| line.contains("gui-bench mode=")) {
                d.report.check("gui-bench measurement", true, line.split("gui-bench ").nth(1).unwrap_or("").to_string());
            }
        }
    }
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("run /bin/storage-test.elf")?;
    let storage = d.guest.wait_after(mark, "storage-test create PASS six MiB document synced", Duration::from_secs(180));
    d.report.check(
        "real userspace creates and syncs a file larger than four MiB",
        storage.is_ok(),
        storage.err().map_or(String::new(), |e| e.to_string()),
    );
    d.expect(
        "directory, truncate, rename, delete and capacity errors propagate",
        mark,
        "storage-test operations PASS create read write truncate rename delete capacity errors",
    );
    d.expect(
        "every byte of the six MiB file is read and checked",
        mark,
        "storage-test six MiB integrity PASS bytes=6291456 hash=0xb18c45c6ce6a0685",
    );
    let capacity_log = d.guest.log();
    if capacity_log.contains("storage-test exhausted disk PASS") {
        d.report.check(
            "actual disk exhaustion preserves existing documents",
            true,
            "standalone probe reached ENOSPC and removed its fixture",
        );
    }
    // ---- paged directory reads above the 240-record transfer bound ----
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("run /bin/dir-page-test.elf")?;
    let paged = d.guest.wait_after(mark, "dir-page-test PASS 241 entries across 2 pages", Duration::from_secs(120));
    d.report.check(
        "a 241-entry directory is retrieved completely through paged reads",
        paged.is_ok(),
        paged.err().map_or(String::new(), |e| e.to_string()),
    );
    // ---- capabilities, file-write policy and crash notification ----
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("run /bin/cap-test.elf")?;
    let caps = d.guest.wait_after(mark, "cap-test PASS capabilities, file-write policy and parent/child control", Duration::from_secs(60));
    d.report.check(
        "an unprivileged process is denied kill, power, launch, settings, input and system-file writes",
        caps.is_ok(),
        caps.err().map_or(String::new(), |e| e.to_string()),
    );
    d.expect(
        "abnormal exit of a graphical process raises a desktop notification",
        mark,
        "desktop: notice: Processes stopped: The program stopped unexpectedly (code 134).",
    );
    // The card slides in over 260 ms of guest time, so a screenshot taken the
    // instant the notice is logged can catch it still below the taskbar.
    std::thread::sleep(Duration::from_millis(500));
    let toast = d.shot("02-07-crash-notice")?;
    let (card_right, card_bottom) = (d.layout.screen_w - 14, d.layout.taskbar_y - 14);
    d.report.check(
        "the notification card with the accent bar is drawn above the taskbar",
        toast.contains_color(
            (card_right - 344 + 6) as usize,
            (card_bottom - 74 + 14) as usize,
            (card_right - 344 + 10) as usize,
            (card_bottom - 14) as usize,
            [167, 195, 170],
            24,
        ),
        "02-07-crash-notice.png",
    );
    let closed = wait_until(&mut d, mark, "the crashed process's surface is destroyed", |tail| {
        crash_window_reclaimed(tail, "cap-test crashing with an open window")
    });
    d.report.check("the crashed process's window is reclaimed", closed.is_ok(), closed.err().map_or(String::new(), |e| e.to_string()));

    // ---- input-queue overflow and resource exhaustion ----
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("run /bin/gui-flood.elf")?;
    d.expect("a client that never reads events creates its window", mark, "gui-flood ready");
    d.expect("the non-reading client's window attaches to the compositor", mark, "gui: attached");
    std::thread::sleep(Duration::from_millis(300));
    // 40 key taps are 80 press/release events, well beyond the 64-event queue.
    for _ in 0..40 {
        d.qmp.send_key(&["a"], 20)?;
    }
    let flood = d.guest.wait_after(
        mark,
        "gui-flood PASS queue bounded, overflow reported, newest events kept, window still serviced",
        Duration::from_secs(60),
    );
    d.report.check(
        "a stalled client's event queue stays bounded, reports overflow and keeps its newest events",
        flood.is_ok(),
        flood.err().map_or(String::new(), |e| e.to_string()),
    );
    let closed = wait_for_probe_windows_closed(&mut d, mark, "GUI flood probe");
    d.report.check("the flood client's window is reclaimed", closed.is_ok(), closed.err().map_or(String::new(), |e| e.to_string()));

    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("run /bin/exhaust-test.elf")?;
    let exhausted = d.guest.wait_after(
        mark,
        "exhaust-test PASS memory, process table and window surfaces recover after exhaustion",
        Duration::from_secs(120),
    );
    d.report.check(
        "memory, process-table and surface exhaustion fail with errors and recover without leaking frames",
        exhausted.is_ok(),
        exhausted.err().map_or(String::new(), |e| e.to_string()),
    );
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("echo after-exhaustion")?;
    d.expect("the desktop and Terminal keep working after resource exhaustion", mark, "terminal: exec: echo after-exhaustion");

    // ---- the desktop keeps working during sustained disk I/O ----
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("run /bin/io-load.elf")?;
    d.expect("sustained 16 MiB file I/O starts", mark, "io-load start");
    // While the disk is busy: type commands, switch windows, move the pointer.
    for round in 0..5 {
        focus(&mut d, files)?;
        d.goto((300 + round * 40, 300))?;
        focus(&mut d, terminal)?;
        d.type_line(&format!("echo during-io-{round}"))?;
    }
    let load = d.guest.wait_after(mark, "io-load PASS", Duration::from_secs(120));
    d.report.check(
        "16 MiB written, flushed and read back byte for byte under load",
        load.is_ok(),
        load.as_ref().err().map_or(String::new(), |e| e.to_string()),
    );
    if let Ok(tail) = &load {
        let line = tail.lines().find(|line| line.contains("io-load PASS")).unwrap_or("");
        let get = |key: &str| value(line, key).unwrap_or("?");
        let probe = tail.lines().find(|line| line.contains("tick-probe result")).unwrap_or("");
        let probe_get = |key: &str| value(probe, key).unwrap_or("?");
        // Typed commands the Terminal executed while the transfer was running.
        let running = tail.split("io-load PASS").next().unwrap_or("");
        let during = (0..5).filter(|round| running.contains(&format!("terminal: exec: echo during-io-{round}"))).count();
        d.report.check(
            "typing, window switching and pointer motion proceed during the transfer",
            during >= 1,
            format!(
                "{during}/5 typed commands ran before the write finished; write_ms={} read_ms={} slowest_call_ms={} \
                 tick_probe: wakeups={} max_gap_ms={} mean_gap_ms_x10={}; kernel: irq_off_max_us={} (syscall {} / lock {}) \
                 sections_over_1ms={} input_events={} input_latency_max_us={} io_requests={} io_interrupts={} \
                 slow_calls={} slowest={} lock={}",
                get("write_ms"),
                get("read_ms"),
                get("slowest_call_ms"),
                probe_get("wakeups"),
                probe_get("max_gap_ms"),
                probe_get("mean_gap_ms_x10"),
                get("irq_off_max_us"),
                get("irq_off_syscall_max_us"),
                get("irq_off_lock_max_us"),
                get("irq_off_over_1ms"),
                get("input_events"),
                get("input_latency_max_us"),
                get("io_requests"),
                get("io_interrupts"),
                get("slow_syscalls_total"),
                get("slowest_syscalls_us"),
                get("lock"),
            ),
        );
        let number = |key: &str| get(key).parse::<u64>().ok();
        let (requests, interrupts, polled, timeouts) =
            (number("io_requests"), number("io_interrupts"), number("io_by_poll"), number("io_timeouts"));
        // The disk-stall build injects exactly one hang, which must show up as one timeout.
        let injected = d.guest.log().contains("fault-test-disk: stalling the device");
        let expected = u64::from(injected);
        d.report.check(
            "disk requests complete through the completion interrupt, not by polling; timeouts only where one was injected",
            matches!((requests, interrupts, polled, timeouts), (Some(r), Some(i), Some(p), Some(t)) if r > 0 && i > 0 && p * 10 <= r && t == expected),
            format!(
                "requests={} interrupts={} completed_by_poll={} in_irq={} timeouts={} (expected {expected})",
                get("io_requests"),
                get("io_interrupts"),
                get("io_by_poll"),
                get("io_in_irq"),
                get("io_timeouts")
            ),
        );
        let suppressed = number("io_suppressed_with_sleepers");
        d.report.check(
            "interrupt suppression never hides a sleeping waiter's completion",
            suppressed == Some(0),
            format!("suppressions_requested_while_sleeping={}", get("io_suppressed_with_sleepers")),
        );
        let sleepers = number("io_sleepers");
        d.report.check(
            "the sleeping-waiter suppression hold is released after I/O completes",
            sleepers == Some(0),
            format!("sleepers={}", get("io_sleepers")),
        );
    }
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("echo after-io-load")?;
    d.expect("the Terminal still answers after the load", mark, "terminal: exec: echo after-io-load");

    // ---- concurrent requests, out-of-order completions, a writer killed mid-stream ----
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("run /bin/io-stress.elf")?;
    let concurrent = d.guest.wait_after(mark, "io-stress PASS", Duration::from_secs(150));
    d.report.check(
        "four concurrent streams verify byte for byte and an unclean writer leaves no torn data",
        concurrent.is_ok(),
        concurrent.as_ref().err().map_or(String::new(), |e| e.to_string()),
    );
    if let Ok(tail) = &concurrent {
        let line = tail.lines().find(|line| line.contains("io-stress PASS")).unwrap_or("");
        d.report.check(
            "the concurrent streams submitted real parallel storage traffic",
            value(line, "requests").and_then(|requests| requests.parse::<u64>().ok()).is_some_and(|requests| requests > 0),
            line.to_string(),
        );
    }

    // ---- System Information, Settings and Processes as isolated processes ----
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("open about")?;
    d.expect("System Information window is created by a userspace process", mark, "gui: attached");
    let about = latest_window(&d.guest.log(), "System Information").ok_or("About window missing")?;
    app_identity(&mut d, about, "System Information")?;
    probe_memory(&mut d, terminal, "plus About")?;
    let about_shot = d.shot("02-08-about")?;
    d.report.check(
        "System Information renders system information from Ring 3",
        about_shot.distinct_colors() > 300 && about_shot.lit_fraction() > 0.9,
        "02-08-about.png",
    );

    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("open settings")?;
    d.expect("Settings window is created by a userspace process", mark, "gui: attached");
    let settings = latest_window(&d.guest.log(), "Settings").ok_or("Settings window missing")?;
    app_identity(&mut d, settings, "Settings")?;
    probe_memory(&mut d, terminal, "plus Settings")?;
    let (frame_x, frame_y, _, _) = d.frame(settings)?;
    // Client origin is inside the 1-pixel border and below the title bar; the
    // sixth accent swatch ("Mist") is the app's own layout constant.
    let swatch = (frame_x + 1 + 28 + 5 * 46 + 19, frame_y + d.layout.title_h + 74 + 19);
    let mark = d.mark();
    d.click_at(swatch)?;
    d.expect("an isolated Settings process changes the desktop accent", mark, "desktop: appearance changed: accent Mist");
    d.expect("other isolated applications adopt the broadcast settings", mark, "adopted desktop settings revision");
    d.expect("changed settings are stored on the persistent disk", mark, "desktop: settings stored in /home/stoat/stoat-desktop.conf");
    d.shot("02-09-settings")?;

    // The accent is one control; wallpaper, clock format and pointer speed are
    // separate ones and each has to reach the live desktop by itself.
    let (_, _, frame_w, _) = d.frame(settings)?;
    let client_w = frame_w - 2;
    // The strip leaves a 20 px paging chevron and a 6 px gap at each end.
    let card_w = ((client_w - 2 * 28 - 2 * (20 + 6) - 4 * 12) / 5).clamp(56, 170);
    let client = (frame_x + 1, frame_y + d.layout.title_h);
    // The third wallpaper card is "Midnight" (the app's own layout constant).
    let wallpaper = (client.0 + 28 + 20 + 6 + 2 * (card_w + 12) + card_w / 2, client.1 + 142 + 38);
    let mark = d.mark();
    d.click_at(wallpaper)?;
    d.expect("choosing a wallpaper re-renders the desktop backdrop", mark, "desktop: appearance changed: accent Mist, wallpaper Midnight");

    let mark = d.mark();
    d.click_at((client.0 + client_w - 28 - 44 + 22, client.1 + 14 + 12))?;
    d.expect(
        "choosing light appearance updates the desktop",
        mark,
        "desktop: appearance changed: accent Mist, wallpaper Midnight, mode light",
    );

    // The strip pages instead of growing the Settings page: the chevron exposes
    // the photographic scenes, and choosing one decodes its JPEG into the
    // desktop backdrop. Paging back restores the procedural selection.
    let chevron = |right: bool| (if right { client.0 + client_w - 28 - 10 } else { client.0 + 28 + 10 }, client.1 + 142 + 38);
    let first_card = (client.0 + 28 + 20 + 6 + card_w / 2, client.1 + 142 + 38);
    let midnight_card = (first_card.0 + 2 * (card_w + 12), first_card.1);
    let mark = d.mark();
    d.click_at(chevron(true))?;
    d.click_at(first_card)?;
    d.expect("a photographic wallpaper is reachable on the second page", mark, "wallpaper Alpine");
    let mark = d.mark();
    d.click_at(chevron(false))?;
    d.click_at(midnight_card)?;
    d.expect("paging back restores the procedural selection", mark, "wallpaper Midnight");

    // The clock-format switch on the right of the Desktop section. Clicking a
    // control also sets the app's keyboard focus, so the mouse is used here
    // rather than counting Tab stops from whatever was clicked last.
    let clock = (client.0 + client_w - 28 - 44 + 22, client.1 + 408 + 12);
    let mark = d.mark();
    d.click_at(clock)?;
    d.expect("the clock-format switch changes the taskbar clock", mark, "desktop: clock format 12-hour");

    // The pointer-speed slider: its midpoint is 24/16 for the default range.
    let slider_w = client_w - 2 * 28 - 70;
    let slider = (client.0 + 28 + slider_w / 2, client.1 + 512 + 10);
    let mark = d.mark();
    d.click_at(slider)?;
    d.expect("the pointer-speed slider changes the live pointer speed", mark, "desktop: pointer speed set to 24/16");
    // The changed speed scales every relative PS/2 report, so the harness's
    // absolute pointer aiming no longer lands where it asks. The slider keeps
    // keyboard focus after the click; eight Left presses put it back to 16/16.
    let mark = d.mark();
    for _ in 0..8 {
        d.qmp.send_key(&["left"], 40)?;
    }
    d.expect("the pointer-speed slider is adjustable from the keyboard", mark, "desktop: pointer speed set to 16/16");

    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("open processes")?;
    d.expect("Processes window is created by a userspace process", mark, "gui: attached");
    let processes = latest_window(&d.guest.log(), "Processes").ok_or("Processes window missing")?;
    let processes_pid = app_identity(&mut d, processes, "Processes")?;
    probe_memory(&mut d, terminal, "all six applications")?;
    focus(&mut d, processes)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "r"], 40)?;
    let started = d.guest.wait_after(mark, &format!("parent={processes_pid} stoat-status"), Duration::from_secs(30));
    d.report.check(
        "Processes starts a child process of its own",
        started.is_ok(),
        started.as_ref().err().map_or(String::new(), |e| e.to_string()),
    );
    let worker = started.ok().and_then(|tail| {
        tail.lines()
            .find(|line| line.contains(&format!("parent={processes_pid} stoat-status")))
            .and_then(|line| value(line, "pid")?.parse::<u64>().ok())
    });
    if let Some(worker) = worker {
        let mark = d.mark();
        // Ending a process asks for confirmation: the second press ends it.
        d.qmp.send_key(&["delete"], 40)?;
        std::thread::sleep(Duration::from_millis(200));
        d.qmp.send_key(&["delete"], 40)?;
        d.expect(
            "Processes ends the selected child through the kill syscall",
            mark,
            &format!("process: exit pid={worker} stoat-status status=137"),
        );
    } else {
        d.report.check("Processes reports the PID of the child it started", false, "no spawn line found");
    }
    d.shot("02-10-processes")?;

    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("echo ipc-storage-survived")?;
    d.expect("desktop remains responsive after hostile GUI and disk probes", mark, "terminal: exec: echo ipc-storage-survived");
    let log = d.guest.log();
    d.report.check(
        "no kernel panic or exception during graphical application session",
        !log.contains("KERNEL PANIC") && !log.contains("KERNEL EXCEPTION"),
        "",
    );
    power_off(&mut d, terminal, reboot)
}

pub fn run_persistence(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    report.check(
        "the appearance settings chosen in the isolated Settings app survive a complete reboot",
        log.contains("desktop: settings in force: accent Mist, wallpaper Midnight, pointer speed 16/16, clock 12-hour, mode light"),
        "",
    );
    let terminal = find_window(&log, "Terminal").ok_or("second boot Terminal missing")?;
    let layout = parse_layout(&log)?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    app_identity(&mut d, terminal, "second-boot Terminal")?;
    let mark = d.mark();
    d.type_line(&format!("open notes {DOCUMENT}"))?;
    check_document(&mut d, mark, "saved document survives complete StoatOS reboot")?;
    d.expect("second-boot Notes is an actual userspace graphical process", mark, "gui: attached");
    let notes = latest_window(&d.guest.log(), "Notes").ok_or("second-boot Notes missing")?;
    app_identity(&mut d, notes, "second-boot Notes")?;
    let shot = d.shot("02-06-persisted-after-reboot")?;
    d.report.check(
        "persistent document renders through graphical IPC after reboot",
        shot.distinct_colors() > 300 && shot.lit_fraction() > 0.9,
        "",
    );
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("run /bin/storage-test.elf")?;
    let storage =
        d.guest.wait_after(mark, "storage-test reboot recovery PASS existing six MiB document was not recreated", Duration::from_secs(180));
    d.report.check(
        "six MiB data survives reboot without recreating the file",
        storage.is_ok(),
        storage.err().map_or(String::new(), |e| e.to_string()),
    );
    d.expect(
        "reboot verifies all large-file bytes and content fingerprint",
        mark,
        "storage-test six MiB integrity PASS bytes=6291456 hash=0xb18c45c6ce6a0685",
    );
    power_off(&mut d, terminal, false)
}

/// Short, independent visual check; the complete smoke02 suite is unchanged.
pub fn run_visual(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let layout = parse_layout(&guest.log())?;
    let terminal = find_window(&guest.log(), "Terminal").ok_or("Terminal missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    app_identity(&mut d, terminal, "Terminal")?;
    let mark = d.mark();
    d.click_at(d.layout.launcher_button)?;
    d.expect("launcher responds", mark, "launcher opened");
    d.click_at((d.layout.launcher_row0.0, d.layout.launcher_row0.1 + d.layout.launcher_row_pitch))?;
    d.expect("Files launches", mark, "launcher: open Files");
    d.guest.wait_after(mark, "gui: attached", Duration::from_secs(30))?;
    let files = latest_window(&d.guest.log(), "Files").ok_or("Files missing")?;
    app_identity(&mut d, files, "Files")?;
    focus(&mut d, terminal)?;
    let (x, y, _, _) = d.frame(terminal)?;
    d.drag((x + 90, y + 18), (34 - x, d.layout.screen_h / 4 - y))?;
    focus(&mut d, files)?;
    let (x, y, w, _) = d.frame(files)?;
    d.drag((x + 90, y + 18), ((d.layout.screen_w - w - 36).max(160) - x, 65 - y))?;
    let screenshot = d.shot("premium-desktop")?;
    d.report.check(
        "real composition fills requested framebuffer",
        screenshot.width == d.layout.screen_w as usize
            && screenshot.height == d.layout.screen_h as usize
            && screenshot.distinct_colors() > 1000,
        format!("{}x{}", screenshot.width, screenshot.height),
    );
    focus(&mut d, terminal)?;
    d.type_line("shutdown")?;
    d.guest.wait_for("power: powering off", Duration::from_secs(20))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn probe_windows_are_closed_only_when_every_opened_window_is_gone() {
        let open6 = "wm: open window 6 \"GUI isolation probe\" at (1, 2) 64x64\nwm: focus window 6\n";
        assert!(!probe_windows_closed(open6, "GUI "), "window still open");
        let closed6 = format!("{open6}wm: close window 6 \"GUI isolation probe: validated\"\n");
        assert!(probe_windows_closed(&closed6, "GUI "));
        // The crashing child's window may or may not have attached.
        let child = format!("{open6}wm: open window 7 \"GUI probe deliberate crash\" at (3, 4) 64x64\nwm: close window 6 \"x\"\n");
        assert!(!probe_windows_closed(&child, "GUI "), "child window still open");
        let child_closed = format!("{child}wm: close window 7 \"GUI probe deliberate crash\"\n");
        assert!(probe_windows_closed(&child_closed, "GUI "));
        // Other windows never count, and window 10 is not window 1.
        assert!(!probe_windows_closed("wm: close window 1 \"Terminal\"\n", "GUI "), "no probe window ever opened");
        let ten = "wm: open window 10 \"GUI probe\" at (0, 0) 64x64\nwm: close window 1 \"Terminal\"\n";
        assert!(!probe_windows_closed(ten, "GUI "), "closing window 1 must not close window 10");
        assert!(probe_windows_closed(
            "wm: open window 3 \"Crash notice probe\" at (0, 0) 1x1\nwm: close window 3 \"Crash notice probe\"\n",
            "Crash notice probe"
        ));
    }
    #[test]
    fn crash_cleanup_is_the_destroy_after_the_announcement() {
        let announce = "cap-test crashing with an open window";
        assert!(!crash_window_reclaimed("gui: destroy pid=3 handle=1\n", announce), "unrelated destroy");
        assert!(!crash_window_reclaimed(&format!("{announce}\nprocess: exit pid=9\n"), announce), "not destroyed yet");
        assert!(crash_window_reclaimed(&format!("gui: destroy pid=3\n{announce}\ngui: destroy pid=9 handle=4\n"), announce));
    }

    #[test]
    fn graphical_identity_requires_real_ring3_entry() {
        let log = "process: spawn pid=41 parent=0 stoat-notes entry=0x400000 cr3=0x123000\nprocess: ring3: entered pid=41 stoat-notes cs=0x23\ngui: attached pid=41 handle=9 window=3 kind=2\n";
        assert_eq!(owner(log, 3), Some(41));
        assert_eq!(ring3_address_space(log, 41), Some("0x123000"));
        assert_eq!(ring3_address_space(log, 42), None);
        assert_eq!(ring3_address_space("process: spawn pid=1 parent=0 cr3=0x123000", 1), None);
    }
}
