//! Desktop usability acceptance scenario (`cargo xtask ux`).
//!
//! Every action enters the guest through the emulated PS/2 keyboard and mouse,
//! and every assertion is read back from what the guest itself reported on its
//! serial console (window-manager, Terminal, Files and Notes log lines) or from
//! the persistent disk after a complete power cycle. Screenshots are kept as
//! evidence but nothing is asserted from pixels alone.
//!
//! The workflows follow the 0.8 brief: A text editing, B file management,
//! C multitasking, D terminal, E failure recovery, F input stress. The
//! coherence pass added G, Settings and System Information by keyboard.
use std::path::Path;
use std::time::{Duration, Instant};

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, note_fingerprint, parse_layout, verify_userspace};
use crate::scenario02::{app_identity, focus, latest_window, task_point};
use crate::smoke::{Guest, Report};
use crate::util::{self, Result};

const HOME: &str = "/home/tiger";
const WAIT: Duration = Duration::from_secs(25);
const NOTE: &str = "/home/tiger/ux-notes.txt";
const NOTE_TEXT: &str = "alpha beta\ngamma delta\nalpha beta\n";

fn focused_window(d: &Driver<'_>) -> Option<u32> {
    d.guest.log().lines().rev().find_map(|line| line.split("wm: focus window ").nth(1)?.trim().parse().ok())
}

/// Types `line` into the focused Terminal and waits for the log line that
/// proves the command ran.
fn run_in_terminal(d: &mut Driver<'_>, terminal: u32, line: &str, label: &str, expected: &str) -> Result<()> {
    focus(d, terminal)?;
    let mark = d.mark();
    d.type_line(line)?;
    d.expect(label, mark, expected);
    Ok(())
}

/// Presses and releases `key` through the same QMP path as `key_down`/`key_up`.
///
/// QEMU's `send-key` queues a key's release behind a timer, while
/// `input-send-event` delivers at once; mixing the two while a modifier is held
/// can reorder a chord (seen once at 128 MiB: the D arrived after Super was
/// released and was typed into the launcher). Chords with a held modifier
/// therefore use `input-send-event` for every key.
fn tap_key(d: &mut Driver<'_>, key: &str) -> Result<()> {
    d.key_down(key)?;
    std::thread::sleep(Duration::from_millis(60));
    d.key_up(key)?;
    std::thread::sleep(Duration::from_millis(60));
    Ok(())
}

/// Presses a key while holding Super (the Windows/command key).
fn with_super(d: &mut Driver<'_>, key: &str) -> Result<()> {
    d.key_down("meta_l")?;
    std::thread::sleep(Duration::from_millis(60));
    tap_key(d, key)?;
    d.key_up("meta_l")?;
    std::thread::sleep(Duration::from_millis(150));
    Ok(())
}

fn tap_super(d: &mut Driver<'_>) -> Result<()> {
    d.key_down("meta_l")?;
    std::thread::sleep(Duration::from_millis(40));
    d.key_up("meta_l")?;
    std::thread::sleep(Duration::from_millis(150));
    Ok(())
}

fn frame_now(d: &Driver<'_>, window: u32) -> Result<(i32, i32, i32, i32)> {
    d.frame(window)
}

fn latest_listing(log: &str, cwd: &str) -> Option<Vec<String>> {
    log.lines().rev().find_map(|line| {
        let rest = line.split("files: listed ").nth(1)?;
        let (path, tail) = rest.split_once(" (")?;
        if path != cwd {
            return None;
        }
        let (_, names) = tail.split_once(" items):")?;
        let names = names.trim();
        Some(if names.is_empty() { Vec::new() } else { names.split(", ").map(String::from).collect() })
    })
}

fn wait_listing(d: &mut Driver<'_>, cwd: &str, from: usize) -> Result<Vec<String>> {
    let deadline = Instant::now() + WAIT;
    loop {
        let log = d.guest.log();
        if let Some(names) = latest_listing(log.get(from..).unwrap_or(""), cwd) {
            return Ok(names);
        }
        if Instant::now() >= deadline {
            return util::err(format!("timed out waiting for Files to list {cwd}"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn run(guest: &mut Guest, shots: &Path, report: &mut Report, reboot: bool) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    app_identity(&mut d, terminal, "Terminal")?;
    d.shot("04-01-boot")?;
    std::thread::sleep(Duration::from_millis(300));

    // ======================= D. Terminal ==============================
    let t = terminal;
    run_in_terminal(
        &mut d,
        t,
        "c-hello",
        "D1 the Terminal runs a C program by command name",
        "terminal: output: Hello from C on TigerOS! argc=1",
    )?;
    run_in_terminal(
        &mut d,
        t,
        "hello",
        "D2 a program also runs without its c- prefix",
        "terminal: output: Hello from C on TigerOS! argc=1",
    )?;
    run_in_terminal(
        &mut d,
        t,
        "/bin/c-hello.elf",
        "D3 a program runs by absolute path",
        "terminal: output: Hello from C on TigerOS! argc=1",
    )?;
    run_in_terminal(&mut d, t, "c-args one 'two words'", "D4 arguments with quoting reach the program", "terminal: output: argc=3")?;
    run_in_terminal(&mut d, t, "export UX=ux-env-value", "D5 export sets a variable", "terminal: exec: export UX=ux-env-value")?;
    run_in_terminal(&mut d, t, "printenv UX", "D5 the variable reaches a C program's environment", "terminal: output: ux-env-value")?;
    run_in_terminal(
        &mut d,
        t,
        "echo $UX > /tmp/ux-env.txt",
        "D6 $NAME expands before the command runs",
        "terminal: exec: echo $UX > /tmp/ux-env.txt",
    )?;
    run_in_terminal(&mut d, t, "c-cat /tmp/ux-env.txt", "D6 the expanded value was written to the file", "terminal: output: ux-env-value")?;
    run_in_terminal(&mut d, t, "c-exitcode 7", "D7 a program's exit status is reported", "terminal: ran 1 program(s): exit status 7")?;
    run_in_terminal(
        &mut d,
        t,
        "echo $? > /tmp/ux-status.txt",
        "D7 $? holds the last status",
        "terminal: exec: echo $? > /tmp/ux-status.txt",
    )?;
    run_in_terminal(&mut d, t, "c-cat /tmp/ux-status.txt", "D7 the status 7 was written", "terminal: output: 7")?;
    run_in_terminal(&mut d, t, "c-hello > /home/tiger/ux-hello.txt", "D8 program output redirects to a file", "terminal: redirected")?;
    run_in_terminal(
        &mut d,
        t,
        "c-cat /home/tiger/ux-hello.txt",
        "D8 the redirected file reads back",
        "terminal: output: Hello from C on TigerOS! argc=1 argv0=",
    )?;
    run_in_terminal(
        &mut d,
        t,
        "c-gen 9000 | c-count",
        "D9 two programs run as a pipeline",
        "terminal: output: bytes=9000 lines=0 pattern=ok",
    )?;
    // A program that prompts and reads from the keyboard.
    focus(&mut d, t)?;
    let mark = d.mark();
    d.type_line("c-greet")?;
    d.expect("D10 an interactive program starts in the foreground", mark, "terminal: foreground program started: c-greet");
    std::thread::sleep(Duration::from_millis(600));
    let before_answer = d.shot("04-02-greet-prompt")?;
    d.qmp.type_text("Ada")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("D10 the typed line reaches the running program's standard input", mark, "terminal: sent 4 byte(s) of keyboard input");
    std::thread::sleep(Duration::from_millis(500));
    let answered = d.shot("04-03-greet-answer")?;
    d.report.check(
        "D10 the prompt and the program's reply are drawn live in the Terminal",
        before_answer.diff_pixels(&answered) > 200,
        format!("{} changed pixels", before_answer.diff_pixels(&answered)),
    );
    d.qmp.send_key(&["ctrl", "d"], 40)?;
    d.expect("D10 Ctrl+D closes the program's input", mark, "terminal: Ctrl+D closes the program's input");
    d.expect("D10 the program answered with the name it read from the keyboard", mark, "terminal: output: Hello, Ada! Welcome to TigerOS.");
    d.expect("D10 the program ended normally at end of input", mark, "terminal: ran 1 program(s): exit status 0");
    // Ctrl+C ends a program that is waiting for input.
    let mark = d.mark();
    d.type_line("c-greet")?;
    d.expect("D11 a second interactive program starts", mark, "terminal: foreground program started: c-greet");
    std::thread::sleep(Duration::from_millis(500));
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.expect("D11 Ctrl+C ends the running program", mark, "terminal: ran 1 program(s): exit status 137 (ended by the system)");
    run_in_terminal(&mut d, t, "echo shell-ready-again", "D11 the shell accepts commands again", "terminal: exec: echo shell-ready-again")?;
    // A program that finishes while the Terminal is in the background posts a
    // notification; one that finishes in front of the user does not (D11 above
    // produced no notice).
    let quiet_before = d.guest.log().matches("The program completed without errors").count();
    let mark = d.mark();
    d.type_line("c-sleeper 2500")?;
    d.expect("D13 a timed program starts", mark, "terminal: foreground program started: c-sleeper 2500");
    d.shot("04-04a-terminal-running")?;
    // Bring up the launcher's neighbour: open Notes from the keyboard shortcut
    // so the Terminal loses focus while the program is still running.
    let focus_mark = d.mark();
    d.qmp.send_key(&["ctrl", "alt", "t"], 40)?;
    d.expect("D13 Ctrl+Alt+T opens a second Terminal, taking focus from the first", focus_mark, "gui: attached");
    d.expect("D13 the background program finishes", mark, "terminal: ran 1 program(s): exit status 0");
    d.expect(
        "D13 finishing in the background posts a notification",
        mark,
        "desktop: notice: c-sleeper finished: The program completed without errors.",
    );
    let noisy_after = d.guest.log().matches("The program completed without errors").count();
    d.report.check(
        "D13 the foreground programs earlier in the run posted no notification",
        quiet_before == 0 && noisy_after == 1,
        format!("before={quiet_before} after={noisy_after}"),
    );
    // Close the extra Terminal again so the window arithmetic below is unchanged.
    let extra = latest_window(&d.guest.log(), "Terminal").ok_or("second Terminal window missing")?;
    d.report.check("D13 the second Terminal is a different window", extra != terminal, format!("window {extra}"));
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("D13 Alt+F4 closes the second Terminal", mark, &format!("wm: close window {extra}"));
    std::thread::sleep(Duration::from_millis(300));
    // Source files are not programs; unknown names get a useful message.
    run_in_terminal(&mut d, t, "echo int x > /tmp/ux.c", "D12 create a C source file", "terminal: exec: echo int x > /tmp/ux.c")?;
    run_in_terminal(
        &mut d,
        t,
        "/tmp/ux.c",
        "D12 a .c source file is explained, not executed",
        "terminal: error shown: /tmp/ux.c: this is C source code, not a program",
    )?;
    // Tab completes an installed program name (a unique prefix) and Enter runs it.
    focus(&mut d, t)?;
    let mark = d.mark();
    d.qmp.type_text("c-hel")?;
    d.qmp.send_key(&["tab"], 40)?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("D14 Tab completes `c-hel` to the installed program c-hello", mark, "terminal: exec: c-hello");
    d.expect("D14 and the completed command runs", mark, "terminal: output: Hello from C on TigerOS! argc=1");
    run_in_terminal(
        &mut d,
        t,
        "no-such-program",
        "E1 an unknown command names the problem and where programs live",
        "terminal: error shown: no-such-program: command not found",
    )?;
    d.shot("04-04-terminal-done")?;

    // ======================= A. Notes: everyday editing =================
    let mark = d.mark();
    run_in_terminal(&mut d, t, "open notes", "A1 Notes opens from the Terminal", "terminal: exec: open notes")?;
    d.expect("A1 Notes attaches a window", mark, "gui: attached");
    std::thread::sleep(Duration::from_millis(700));
    let notes = latest_window(&d.guest.log(), "Notes").ok_or("Notes window missing")?;
    app_identity(&mut d, notes, "Notes")?;
    // Type three lines. The second "alpha beta" is typed twice so copy and
    // paste can be compared with typed text.
    for (i, line) in ["alpha beta", "gamma delta"].iter().enumerate() {
        d.qmp.type_text(line)?;
        if i == 0 {
            d.qmp.send_key(&["ret"], 40)?;
        }
    }
    let mark = d.mark();
    // Undo removes the last word, then the rest, one word at a time.
    d.qmp.send_key(&["ctrl", "z"], 40)?;
    d.expect("A2 Ctrl+Z undoes the last typed word, not one letter", mark, "notes: undo: 17 bytes");
    d.qmp.send_key(&["ctrl", "y"], 40)?;
    d.expect("A2 Ctrl+Y redoes it", mark, "notes: redo: 22 bytes");
    // Select the first line with the keyboard and duplicate it by copy/paste.
    d.qmp.send_key(&["ctrl", "end"], 40)?;
    d.qmp.send_key(&["ret"], 40)?;
    d.qmp.send_key(&["ctrl", "home"], 40)?;
    d.qmp.send_key(&["shift", "end"], 40)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.qmp.send_key(&["ctrl", "end"], 40)?;
    d.qmp.send_key(&["ctrl", "v"], 40)?;
    d.qmp.send_key(&["ret"], 40)?;
    d.shot("04-05-notes-edited")?;
    // Save As (since 2.3 a native picker): type a name, press Enter.
    d.qmp.send_key(&["ctrl", "shift", "s"], 40)?;
    d.guest.wait_after(mark, "notes: picker opened: save", Duration::from_secs(20))?;
    d.qmp.send_key(&["ctrl", "a"], 40)?;
    d.qmp.type_text("ux-notes.txt")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect(
        "A3 Save As writes the typed text to the chosen name",
        mark,
        &format!("notes: saved {NOTE} ({} bytes) hash={:#x}", NOTE_TEXT.len(), note_fingerprint(NOTE_TEXT.as_bytes())),
    );
    // A dirty document cannot be closed or replaced silently.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "end"], 40)?;
    d.qmp.type_text("unsaved")?;
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("E2 closing a modified document asks first", mark, "notes: error shown: Unsaved document: choose Save, Discard or Cancel");
    let still_open = !d.guest.log().get(mark..).unwrap_or("").contains(&format!("close window {notes}"));
    d.report.check("E2 the window stays open while the question is shown", still_open, "");
    d.qmp.send_key(&["esc"], 60)?;
    std::thread::sleep(Duration::from_millis(300));
    let still_open = !d.guest.log().get(mark..).unwrap_or("").contains(&format!("close window {notes}"));
    d.report.check("E2 Escape cancels the close and keeps the unsaved text", still_open, "");
    // Open another file with unsaved changes: the first press only warns.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "o"], 40)?;
    d.qmp.send_key(&["ctrl", "a"], 40)?;
    d.qmp.type_text("/home/tiger/ux-hello.txt")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect(
        "E3 opening another file with unsaved edits warns instead of discarding them",
        mark,
        "notes: error shown: Unsaved changes. Press Open again to discard them and open the file",
    );
    let replaced = d.guest.log().get(mark..).unwrap_or("").contains("notes: opened /home/tiger/ux-hello.txt");
    d.report.check("E3 the unsaved document was not replaced by the first press", !replaced, "");
    d.qmp.send_key(&["alt", "tab"], 40)?; // leave the dialog state: focus moves away and back
    std::thread::sleep(Duration::from_millis(200));
    d.qmp.send_key(&["alt", "tab"], 40)?;
    // Discard through the close dialog, then reopen the saved file.
    focus(&mut d, notes)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    std::thread::sleep(Duration::from_millis(300));
    d.qmp.send_key(&["d"], 60)?;
    d.expect("A4 Discard closes the window", mark, &format!("close window {notes}"));
    run_in_terminal(
        &mut d,
        t,
        &format!("open notes {NOTE}"),
        "A5 the saved document reopens",
        &format!("notes: opened {NOTE} ({} bytes) hash={:#x}", NOTE_TEXT.len(), note_fingerprint(NOTE_TEXT.as_bytes())),
    )?;
    std::thread::sleep(Duration::from_millis(600));
    let notes = latest_window(&d.guest.log(), "Notes").ok_or("reopened Notes window missing")?;
    d.shot("04-06-notes-reopened")?;
    // Right-click menu in the editor.
    let (nx, ny, _, _) = frame_now(&d, notes)?;
    let mark = d.mark();
    d.right_click_at((nx + 300, ny + 140))?;
    d.expect("A6 right-click opens the editor context menu", mark, "notes: context menu opened");
    d.qmp.send_key(&["esc"], 40)?;
    d.expect("A6 Escape dismisses the menu", mark, "notes: context menu dismissed");
    // Mouse selection. Metrics from the editor: text starts 49 px right of the
    // window's left edge, 20 px per line, 8 px per character.
    let (nx, ny, _, _) = frame_now(&d, notes)?;
    let at = |line: i32, col: i32| (nx + 1 + 48 + col * 8 + 3, ny + 36 + 46 + 4 + line * 20 + 10);
    let mark = d.mark();
    d.double_click_at(at(1, 2))?;
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.expect("A7 double click selects the word under the pointer", mark, "clipboard: copied 5 bytes");
    std::thread::sleep(Duration::from_millis(700));
    let mark = d.mark();
    d.goto(at(1, 3))?;
    d.qmp.click("left")?;
    d.qmp.click("left")?;
    d.qmp.click("left")?;
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.expect("A8 triple click selects the whole line", mark, "clipboard: copied 11 bytes");
    std::thread::sleep(Duration::from_millis(700));
    let mark = d.mark();
    d.click_at(at(0, 0))?;
    d.key_down("shift")?;
    d.click_at(at(1, 5))?;
    d.key_up("shift")?;
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.expect("A9 Shift+click extends the selection from the caret (two lines)", mark, "clipboard: copied 16 bytes");

    // ======================= B. Files: file management ==================
    let mark = d.mark();
    run_in_terminal(
        &mut d,
        t,
        &format!("open files {HOME}"),
        "B1 Files opens from the Terminal",
        "terminal: exec: open files /home/tiger",
    )?;
    d.expect("B1 Files attaches a window", mark, "files: listed /home/tiger");
    std::thread::sleep(Duration::from_millis(700));
    let files = latest_window(&d.guest.log(), "Files").ok_or("Files window missing")?;
    app_identity(&mut d, files, "Files")?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "n"], 40)?;
    d.qmp.type_text("ux-dir")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("B2 Ctrl+N creates a folder", mark, "files: created /home/tiger/ux-dir");
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "n"], 40)?;
    d.qmp.type_text("ux-a.txt")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("B3 Ctrl+Shift+N creates a text file", mark, "files: created /home/tiger/ux-a.txt");
    let mark = d.mark();
    d.qmp.send_key(&["f2"], 40)?;
    d.qmp.type_text("ux-b.txt")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("B4 F2 renames the selected file", mark, "files: renamed /home/tiger/ux-a.txt to /home/tiger/ux-b.txt");
    // Copy and paste into the same folder never overwrites: it makes a copy.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.qmp.send_key(&["ctrl", "v"], 40)?;
    d.expect(
        "B5 pasting a copy into its own folder creates a renamed copy instead of failing",
        mark,
        "files: copied /home/tiger/ux-b.txt to /home/tiger/ux-b copy.txt",
    );
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "d"], 40)?;
    d.expect("B6 Ctrl+D duplicates the selection", mark, "files: duplicated /home/tiger/ux-b copy.txt to /home/tiger/ux-b copy 2.txt");
    // Name conflicts and invalid names produce explanations.
    let mark = d.mark();
    d.qmp.send_key(&["f2"], 40)?;
    d.qmp.type_text("ux-b.txt")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("E4 renaming onto an existing name is refused with an explanation", mark, "files: error shown: Couldn't rename: ");
    d.qmp.send_key(&["esc"], 40)?;
    let mark = d.mark();
    d.qmp.send_key(&["f2"], 40)?;
    d.qmp.type_text("bad/name")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("E5 an invalid name is refused with an explanation", mark, "files: error shown: That isn't a valid name");
    d.qmp.send_key(&["esc"], 40)?;
    // Delete the duplicate: two presses, the first only asks.
    let mark = d.mark();
    d.qmp.send_key(&["delete"], 40)?;
    std::thread::sleep(Duration::from_millis(150));
    let deleted_early = d.guest.log().get(mark..).unwrap_or("").contains("files: deleted");
    d.report.check("B7 the first Delete only asks for confirmation", !deleted_early, "");
    d.qmp.send_key(&["delete"], 40)?;
    d.expect("B7 the second Delete removes the duplicate", mark, "files: deleted /home/tiger/ux-b copy 2.txt");
    let listing = wait_listing(&mut d, HOME, 0)?;
    d.report.check(
        "B8 the folder lists the new names",
        ["ux-dir", "ux-b.txt", "ux-b copy.txt"].iter().all(|name| listing.iter().any(|n| n == name)),
        format!("{listing:?}"),
    );
    d.shot("04-07-files-ops")?;
    // Select the folder row with the mouse, duplicate it, then try to paste it
    // into itself.
    let row = listing.iter().position(|n| n == "ux-dir").ok_or("ux-dir missing from the listing")?;
    let (fx, fy, _, _) = frame_now(&d, files)?;
    let folder_row = (fx + 1 + 150 + 180, fy + d.layout.title_h + 48 + 28 + 15 + row as i32 * 30);
    d.click_at(folder_row)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "d"], 40)?;
    d.expect("B10 Ctrl+D duplicates a folder with its contents", mark, "files: duplicated /home/tiger/ux-dir to /home/tiger/ux-dir copy");
    d.click_at(folder_row)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.qmp.send_key(&["ret"], 40)?; // open the folder
    d.expect("B11 Enter opens the selected folder", mark, "files: listed /home/tiger/ux-dir");
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "v"], 40)?;
    d.expect("B11 a folder cannot be pasted into itself", mark, "files: error shown: Pasted 0 of 1 item. Can't put ux-dir inside itself");
    let mark = d.mark();
    d.qmp.send_key(&["backspace"], 40)?;
    d.expect("B11 Backspace goes up one folder", mark, "files: listed /home/tiger ");
    let mark = d.mark();
    d.qmp.send_key(&["alt", "home"], 40)?;
    d.expect("B12 Alt+Home goes to the home folder", mark, "files: listed /home/tiger ");

    // ======================= C. Multitasking ===========================
    // Three windows are open: Terminal (oldest), Notes, Files (newest, focused).
    let log = d.guest.log();
    let notes_now = latest_window(&log, "Notes").ok_or("Notes window missing")?;
    let files_now = latest_window(&log, "Files").ok_or("Files window missing")?;
    let mark = d.mark();
    focus(&mut d, files_now)?;
    d.qmp.send_key(&["alt", "tab"], 60)?;
    std::thread::sleep(Duration::from_millis(250));
    let after = focused_window(&d).unwrap_or(0);
    d.report.check(
        "C1 Alt+Tab goes to the previously used window (the Terminal, used just before Files), not the oldest (Notes)",
        after == terminal,
        format!("focused window {after}; files={files_now} notes={notes_now} terminal={terminal}"),
    );
    let _ = mark;
    // Holding Alt and pressing Tab twice walks two steps back.
    focus(&mut d, files_now)?;
    std::thread::sleep(Duration::from_millis(250));
    let mark = d.mark();
    d.key_down("alt")?;
    std::thread::sleep(Duration::from_millis(60));
    tap_key(&mut d, "tab")?;
    tap_key(&mut d, "tab")?;
    d.key_up("alt")?;
    std::thread::sleep(Duration::from_millis(250));
    let walked = focused_window(&d).unwrap_or(0);
    let focus_changes = d.guest.log().get(mark..).unwrap_or("").matches("wm: focus window").count();
    d.report.check(
        "C2 Alt held with two Tab presses walks two windows down the list (to the Notes window)",
        walked == notes_now && focus_changes >= 2,
        format!("focused {walked} after {focus_changes} focus change(s); notes={notes_now}"),
    );
    // Shift+Alt+Tab goes the other way.
    let mark = d.mark();
    d.key_down("alt")?;
    d.key_down("shift")?;
    std::thread::sleep(Duration::from_millis(60));
    tap_key(&mut d, "tab")?;
    d.key_up("shift")?;
    d.key_up("alt")?;
    std::thread::sleep(Duration::from_millis(250));
    d.report.check("C3 Alt+Shift+Tab moves focus the other way", d.guest.log().get(mark..).unwrap_or("").contains("wm: focus window"), "");
    // Snapping with Super+Arrow.
    focus(&mut d, notes_now)?;
    let work_w = d.layout.screen_w;
    let mark = d.mark();
    with_super(&mut d, "left")?;
    d.expect("C4 Super+Left snaps the window to the left half", mark, &format!("wm: snap window {notes_now} left"));
    let (x, _, w, _) = frame_now(&d, notes_now)?;
    d.report.check("C4 the snapped frame is the left half of the screen", x == 0 && w == work_w / 2, format!("x={x} w={w}"));
    d.shot("04-08-snapped-left")?;
    let mark = d.mark();
    with_super(&mut d, "right")?;
    d.expect("C5 Super+Right on a left-snapped window restores it", mark, &format!("wm: restore window {notes_now} to its previous size"));
    let mark = d.mark();
    with_super(&mut d, "right")?;
    d.expect("C5 Super+Right again snaps it to the right half", mark, &format!("wm: snap window {notes_now} right"));
    let (x, _, w, _) = frame_now(&d, notes_now)?;
    d.report.check("C5 the right-snapped frame is the right half", x + w == work_w && w == work_w / 2, format!("x={x} w={w}"));
    let mark = d.mark();
    with_super(&mut d, "up")?;
    d.expect("C6 Super+Up maximises", mark, &format!("wm: maximize window {notes_now}"));
    let mark = d.mark();
    with_super(&mut d, "down")?;
    d.expect("C6 Super+Down restores the original size", mark, &format!("wm: restore window {notes_now} to its previous size"));
    let (_, _, w, _) = frame_now(&d, notes_now)?;
    d.report.check("C6 the restored width is not a half-screen width", w != work_w / 2, format!("w={w}"));
    // Show desktop and back.
    let mark = d.mark();
    with_super(&mut d, "d")?;
    d.expect("C7 Super+D hides every window", mark, "wm: show desktop: hid 3 window(s)");
    let mark = d.mark();
    with_super(&mut d, "d")?;
    d.expect("C7 Super+D again restores them", mark, "wm: show desktop: restored 3 window(s)");
    // A tap of Super opens the launcher; Escape closes it.
    let mark = d.mark();
    tap_super(&mut d)?;
    d.expect("C8 tapping Super opens the launcher", mark, "desktop: launcher opened");
    d.qmp.send_key(&["esc"], 40)?;
    d.expect("C8 Escape closes the launcher", mark, "desktop: launcher closed");
    // Edge snapping by dragging.
    focus(&mut d, notes_now)?;
    let from = d.title_point(notes_now)?;
    let mark = d.mark();
    d.drag(from, (-from.0 - 20, 40))?;
    d.expect("C9 dragging a title bar to the left edge snaps the window", mark, &format!("wm: snap window {notes_now} left"));
    let from = d.title_point(notes_now)?;
    let mark = d.mark();
    d.drag(from, (260, 120))?;
    d.expect(
        "C10 dragging a snapped window away restores its size and keeps dragging",
        mark,
        &format!("wm: pulled window {notes_now} out of its snapped or maximised state"),
    );
    let from = d.title_point(notes_now)?;
    let mark = d.mark();
    d.drag(from, (0, -from.1 - 30))?;
    d.expect("C11 dragging to the top edge maximises", mark, &format!("wm: maximize window {notes_now}"));
    let mark = d.mark();
    with_super(&mut d, "down")?;
    d.expect("C11 and Super+Down restores it", mark, &format!("wm: restore window {notes_now} to its previous size"));
    // Resizing from the top edge.
    let (x, y, w, h) = frame_now(&d, notes_now)?;
    let mark = d.mark();
    d.drag((x + w / 2, y + 2), (0, 40))?;
    d.expect("C12 the top edge resizes the window", mark, &format!("wm: window {notes_now} now at ({x}, {}) {w}x{}", y + 40, h - 40));
    // Double-click maximises and restores.
    let title = d.title_point(notes_now)?;
    let mark = d.mark();
    d.double_click_at(title)?;
    d.expect("C13 double-clicking the title bar maximises", mark, &format!("wm: maximize window {notes_now}"));
    let title = d.title_point(notes_now)?;
    let mark = d.mark();
    d.double_click_at(title)?;
    d.expect("C13 double-clicking again restores", mark, &format!("wm: unmaximize window {notes_now}"));
    // Alt+F4 closes the focused window and focus lands on a remaining one.
    focus(&mut d, files_now)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect("C14 Alt+F4 closes the focused window", mark, &format!("wm: close window {files_now}"));
    std::thread::sleep(Duration::from_millis(250));
    let heir = focused_window(&d).unwrap_or(0);
    d.report.check(
        "C14 focus passes to a remaining window",
        heir != files_now && (heir == notes_now || heir == terminal),
        format!("focused {heir}"),
    );
    d.shot("04-09-after-multitasking")?;

    // ======================= F. Input stress ===========================
    // Type quickly into the Terminal while switching windows and opening menus.
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.qmp.type_text("echo stress-0123456789-abcdefghijklmnopqrstuvwxyz")?;
    // The guest runs several times slower than the host under emulation, so
    // wait for each switch to be reported instead of sleeping a fixed time.
    let switch_mark = d.mark();
    d.qmp.send_key(&["alt", "tab"], 20)?;
    d.expect("F1 Alt+Tab in the middle of a typed line switches windows", switch_mark, &format!("wm: focus window {notes_now}"));
    let switch_mark = d.mark();
    d.qmp.send_key(&["alt", "tab"], 20)?;
    d.expect("F1 Alt+Tab again returns to the Terminal", switch_mark, &format!("wm: focus window {terminal}"));
    d.qmp.send_key(&["ret"], 40)?;
    d.expect(
        "F1 rapid typing interleaved with window switches loses no characters",
        mark,
        "terminal: exec: echo stress-0123456789-abcdefghijklmnopqrstuvwxyz",
    );
    with_super(&mut d, "d")?;
    let anchor = (d.layout.screen_w / 2, d.layout.taskbar_y - 200);
    let mark = d.mark();
    d.right_click_at(anchor)?;
    d.expect("F2 a desktop context menu opens", mark, "context menu: desktop at");
    d.click_at((anchor.0 - 300, anchor.1 - 100))?;
    d.expect("F2 clicking elsewhere dismisses it", mark, "context menu dismissed");
    with_super(&mut d, "d")?;
    run_in_terminal(
        &mut d,
        terminal,
        "echo input-still-works",
        "F3 input still reaches the Terminal afterwards",
        "terminal: exec: echo input-still-works",
    )?;
    d.shot("04-10-input-stress")?;

    // ======================= G. Settings and System Information =======
    // Everything on the Settings page can be reached and changed from the
    // keyboard, and System Information keeps technical detail on its own page.
    let settings = crate::scenario03::open_window(&mut d, terminal, "open settings", "Settings")?;
    focus(&mut d, settings)?;
    let mark = d.mark();
    // Tab visits every control in reading order: 7 accents, 3 wallpapers, 5
    // transparency levels, then "Reduce animations" as the 16th stop.
    for _ in 0..16 {
        d.qmp.send_key(&["tab"], 40)?;
    }
    d.qmp.send_key(&["spc"], 40)?;
    d.expect("G1 Tab and Space switch on Reduce animations without the mouse", mark, "desktop: reduced motion on");
    let mark = d.mark();
    d.qmp.send_key(&["spc"], 40)?;
    d.expect("G2 Space switches it off again", mark, "desktop: reduced motion off");
    d.shot("04-11-settings-keyboard")?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 40)?;
    d.expect("G3 Alt+F4 closes Settings", mark, &format!("wm: close window {settings}"));

    let about = crate::scenario03::open_window(&mut d, terminal, "open about", "System Information")?;
    focus(&mut d, about)?;
    let mark = d.mark();
    d.qmp.send_key(&["d"], 40)?;
    d.expect("G4 D shows the technical details page", mark, "about: showing technical details");
    d.shot("04-12-system-information-details")?;
    let mark = d.mark();
    d.qmp.send_key(&["d"], 40)?;
    d.expect("G5 D returns to the summary", mark, "about: showing the summary");
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 40)?;
    d.expect("G6 Alt+F4 closes System Information", mark, &format!("wm: close window {about}"));
    focus(&mut d, terminal)?;

    // ======================= measurements ==============================
    // Guest-clock figures read back from the serial log. They are measured
    // under TCG emulation, which runs several times slower than hardware, so
    // they show relative cost and regressions, not real-machine latency.
    let log = d.guest.log();
    let stamp = |line: &str| -> Option<f64> { line.trim_start().strip_prefix('[')?.split(']').next()?.trim().parse().ok() };
    let mut launches: Vec<(String, f64)> = Vec::new();
    for line in log.lines() {
        let Some(rest) = line.split("gui: launch ").nth(1) else { continue };
        let Some((name, tail)) = rest.split_once(" pid=") else { continue };
        let Some(pid) = tail.split(';').next() else { continue };
        let attached = log.lines().find(|l| l.contains(&format!("gui: attached pid={pid} ")));
        if let (Some(start), Some(end)) = (stamp(line), attached.and_then(stamp)) {
            launches.push((name.to_string(), (end - start) * 1000.0));
        }
    }
    if !launches.is_empty() {
        let worst = launches.iter().map(|l| l.1).fold(0.0, f64::max);
        let mean = launches.iter().map(|l| l.1).sum::<f64>() / launches.len() as f64;
        let detail = launches.iter().map(|(n, ms)| format!("{n}={ms:.0}ms")).collect::<Vec<_>>().join(", ");
        d.report.check(
            "perf: application launch to first window (guest clock, TCG)",
            worst < 5_000.0,
            format!("{} launches, mean {mean:.0} ms, worst {worst:.0} ms: {detail}", launches.len()),
        );
    }
    let perf_lines: Vec<&str> = log.lines().filter(|l| l.contains("terminal: perf:")).collect();
    d.report.check(
        "perf: Terminal start-up and keyboard round trip of an interactive program (guest clock, TCG)",
        perf_lines.iter().any(|l| l.contains("reply")),
        perf_lines.iter().map(|l| l.split("terminal: perf: ").nth(1).unwrap_or("")).collect::<Vec<_>>().join("; "),
    );
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("run /bin/gui-bench.elf")?;
    let bench = d.guest.wait_after(mark, "gui-bench PASS", Duration::from_secs(180));
    let detail = bench
        .as_ref()
        .map(|tail| {
            tail.lines()
                .filter(|l| l.contains("frame_p50_us"))
                .map(|l| l.split("gui-bench").last().unwrap_or("").trim().to_string())
                .collect::<Vec<_>>()
                .join(" || ")
        })
        .unwrap_or_else(|e| e.to_string());
    d.report.check("perf: compositor frame times from gui-bench (guest clock, TCG, one client, full-window frames)", bench.is_ok(), detail);
    std::thread::sleep(Duration::from_millis(500));

    // ======================= power cycle ===============================
    focus(&mut d, terminal)?;
    let mark = d.mark();
    let _ = d.type_line(if reboot { "reboot" } else { "shutdown" });
    d.expect("userspace power request reaches the kernel", mark, if reboot { "reset" } else { "ACPI S5" });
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
    d.report.check("the complete UX VM stops cleanly", exited, "");
    if !exited {
        d.qmp.quit();
    }
    let _ = task_point;
    Ok(())
}

/// Second boot on the same disk: everything the first boot created must still
/// be there, with the exact bytes.
pub fn run_persistence(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    let log = guest.log();
    report.check("second boot remains free of kernel exceptions", !log.contains("KERNEL PANIC") && !log.contains("KERNEL EXCEPTION"), "");
    let layout = parse_layout(&log)?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    let mark = d.mark();
    d.type_line(&format!("open notes {NOTE}"))?;
    d.expect(
        "B9 the document saved from Notes survives a power cycle byte for byte",
        mark,
        &format!("notes: opened {NOTE} ({} bytes) hash={:#x}", NOTE_TEXT.len(), note_fingerprint(NOTE_TEXT.as_bytes())),
    );
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "alt", "t"], 40)?;
    std::thread::sleep(Duration::from_millis(400));
    d.type_line("c-cat /home/tiger/ux-hello.txt")?;
    d.expect(
        "B9 a file written by a C program through the Terminal survives",
        mark,
        "terminal: output: Hello from C on TigerOS! argc=1 argv0=",
    );
    let mark = d.mark();
    d.type_line(&format!("open files {HOME}"))?;
    let names = wait_listing(&mut d, HOME, mark)?;
    d.report.check(
        "B9 folders and files created, renamed, copied and moved in Files persist; the deleted duplicate is gone",
        ["ux-dir", "ux-b.txt", "ux-b copy.txt"].iter().all(|name| names.iter().any(|n| n == name))
            && !names.iter().any(|n| n == "ux-b copy 2.txt")
            && !names.iter().any(|n| n == "ux-a.txt"),
        format!("{names:?}"),
    );
    d.shot("04-11-persisted")?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "alt", "t"], 40)?;
    std::thread::sleep(Duration::from_millis(400));
    d.type_line("shutdown")?;
    d.expect("second boot performs ACPI shutdown", mark, "ACPI S5");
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
    d.report.check("second VM powers off cleanly", exited, "");
    if !exited {
        d.qmp.quit();
    }
    Ok(())
}
