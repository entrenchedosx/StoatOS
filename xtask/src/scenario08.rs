//! Productivity scenario (`cargo xtask productivity`): Terminal selection,
//! copy, paste and Find; Notes word wrap, Find, Replace all and Go to line,
//! with real pointer and keyboard input in a booted guest. Every check reads
//! what the guest itself logged, and the document checks compare the content
//! fingerprint of the saved file, not just its length.
use std::path::Path;
use std::time::{Duration, Instant};

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, note_fingerprint, parse_layout, verify_userspace};
use crate::scenario02::{focus, latest_window};
use crate::smoke::{Guest, Report};
use crate::util::Result;

pub(crate) const WAIT: Duration = Duration::from_secs(20);

pub(crate) fn settle() {
    std::thread::sleep(Duration::from_millis(600));
}

/// `key=value` from a log line.
fn number(line: &str, key: &str) -> Option<i32> {
    let rest = line.split(&format!("{key}=")).nth(1)?;
    rest.split(|c: char| !c.is_ascii_digit() && c != '-').next()?.parse().ok()
}

/// Opens an app from the Terminal and waits for its window; returns its id.
pub(crate) fn open_app(d: &mut Driver<'_>, terminal: u32, command: &str, title: &str) -> Result<u32> {
    focus(d, terminal)?;
    let mark = d.mark();
    d.type_line(command)?;
    d.guest.wait_after(mark, &format!("terminal: exec: {command}"), WAIT)?;
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let log = d.guest.log();
        if let Some(id) = latest_window(log.get(mark..).unwrap_or(""), title) {
            std::thread::sleep(Duration::from_millis(300));
            return Ok(id);
        }
        if std::time::Instant::now() > deadline {
            return Err(format!("no {title:?} window after {command:?}").into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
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
    settle();

    terminal_selection(&mut d, terminal)?;
    notes_editing(&mut d, terminal)?;
    files_navigation(&mut d, terminal)?;
    alt_tab_overlay(&mut d)?;
    desktop_menu(&mut d)?;
    system_monitor(&mut d, terminal)?;
    utilities(&mut d, terminal)?;
    d.qmp.quit();
    Ok(())
}

/// Mouse selection, copy, paste and Find in the Terminal.
fn terminal_selection(d: &mut Driver<'_>, terminal: u32) -> Result<()> {
    focus(d, terminal)?;
    let log = d.guest.log();
    let metrics = log.lines().find(|l| l.contains("terminal: metrics:")).ok_or("Terminal did not log its metrics")?;
    let cell = number(metrics, "cell").ok_or("no cell width")?;
    let line_h = number(metrics, "line_h").ok_or("no line height")?;
    let padding = number(metrics, "padding").ok_or("no padding")?;

    // A cleared transcript has a known shape: row 0 the echoed command, row 1
    // its output, row 2 the prompt.
    let run_marker = |d: &mut Driver<'_>| -> Result<()> {
        d.qmp.send_key(&["ctrl", "l"], 40)?;
        std::thread::sleep(Duration::from_millis(200));
        let mark = d.mark();
        d.type_line("echo marker-one")?;
        d.guest.wait_after(mark, "terminal: exec: echo marker-one", WAIT)?;
        std::thread::sleep(Duration::from_millis(400));
        Ok(())
    };
    let point = |d: &Driver<'_>, row: i32, col: i32| -> Result<(i32, i32)> {
        let (fx, fy, _, _) = d.frame(terminal)?;
        Ok((fx + 1 + padding + col * cell + cell / 4, fy + d.layout.title_h + padding + row * line_h + line_h / 2))
    };

    run_marker(d)?;
    d.shot("08-01-terminal-before-select")?;
    let mark = d.mark();
    let from = point(d, 1, 0)?;
    d.drag(from, (10 * cell, 0))?;
    d.expect("dragging across an output line selects exactly its text", mark, "terminal: selected 10 character(s) of output");
    d.shot("08-02-terminal-selected")?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "c"], 40)?;
    d.expect("Ctrl+Shift+C copies the selection", mark, "terminal: copied 10 character(s) of output to the clipboard");
    let mark = d.mark();
    d.qmp.type_text("echo P-")?;
    d.qmp.send_key(&["ctrl", "shift", "v"], 40)?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("Ctrl+Shift+V pastes the copied output into the command line", mark, "terminal: exec: echo P-marker-one");

    // Multi-line selection, from the start of the echo line to the end of the output.
    run_marker(d)?;
    let mark = d.mark();
    let from = point(d, 0, 0)?;
    d.drag(from, (10 * cell, line_h))?;
    d.expect(
        "a drag across two lines selects both (prompt, command, newline and output)",
        mark,
        "terminal: selected 43 character(s) of output",
    );
    d.qmp.send_key(&["ctrl", "shift", "c"], 40)?;
    d.expect("the multi-line selection copies with its line break", mark, "terminal: copied 43 character(s) of output");

    // Select all, then Find.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "a"], 40)?;
    d.expect("Ctrl+Shift+A selects all output", mark, "terminal: selected all output");
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "f"], 40)?;
    d.qmp.type_text("marker")?;
    d.expect("Find reports the newest match first", mark, "terminal: find: match 2 of 2");
    let bar = d.guest.wait_after(mark, "terminal: find bar: bottom=", WAIT)?;
    let (bottom, top) = (number(&bar, "bottom").unwrap_or(0), number(&bar, "output_top").unwrap_or(0));
    d.report.check(
        "the Find bar does not cover the output (output starts below the bar)",
        top >= bottom,
        format!("bar bottom={bottom} output top={top}"),
    );
    d.shot("08-03-terminal-find")?;
    let mark = d.mark();
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("Enter moves to the next match, wrapping around", mark, "terminal: find: match 1 of 2");
    let mark = d.mark();
    d.qmp.send_key(&["shift", "ret"], 40)?;
    d.expect("Shift+Enter goes back", mark, "terminal: find: match 2 of 2");
    let mark = d.mark();
    d.qmp.send_key(&["esc"], 40)?;
    d.expect("Escape closes Find", mark, "terminal: find closed");

    // A running command keeps its output while the transcript is searched and
    // the terminal stays usable afterwards.
    let mark = d.mark();
    d.type_line("echo still-works")?;
    d.expect("the terminal accepts commands after Find", mark, "terminal: exec: echo still-works");

    // Word movement on the command line: Ctrl+Left twice lands before "two".
    let mark = d.mark();
    d.qmp.type_text("echo one two three")?;
    d.qmp.send_key(&["ctrl", "left"], 40)?;
    d.qmp.send_key(&["ctrl", "left"], 40)?;
    d.qmp.type_text("X")?;
    d.qmp.send_key(&["ctrl", "right"], 40)?;
    d.qmp.type_text("Y")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("Ctrl+Left and Ctrl+Right move the caret by words", mark, "terminal: exec: echo one XtwoY three");

    // The context menu: Select all from a right click.
    let mark = d.mark();
    let (fx, fy, _, _) = d.frame(terminal)?;
    d.right_click_at((fx + 200, fy + d.layout.title_h + 60))?;
    let line = d.guest.wait_after(mark, "terminal: context menu opened rect=", WAIT)?;
    d.shot("08-03b-terminal-menu")?;
    let v: Vec<i32> = line
        .split("rect=")
        .nth(1)
        .unwrap_or("")
        .split_whitespace()
        .next()
        .unwrap_or("")
        .split(',')
        .filter_map(|n| n.parse().ok())
        .collect();
    if v.len() == 4 {
        // Entries: Copy, Paste, Select all (separated), Find, Clear (separated).
        let (ox, oy) = (fx + 1, fy + d.layout.title_h);
        let select_all = (ox + v[0] + v[2] / 2, oy + v[1] + 4 + 2 * 28 + 9 + 14);
        let mark = d.mark();
        d.click_at(select_all)?;
        d.expect("the context menu's Select all selects the whole transcript", mark, "terminal: context menu chose entry 2");
        d.expect("and the transcript is selected", mark, "terminal: selected all output");
    } else {
        d.report.check("the context menu logged its rectangle", false, line);
    }
    d.qmp.send_key(&["esc"], 40)?;
    Ok(())
}

/// Word wrap, Find, Replace all, Go to line and a saved/reopened document in Notes.
fn notes_editing(d: &mut Driver<'_>, terminal: u32) -> Result<()> {
    let notes = open_app(d, terminal, "open notes", "Tiger Notes")?;
    focus(d, notes)?;
    // Name the file, then type into the editor.
    d.qmp.send_key(&["ctrl", "l"], 40)?;
    d.qmp.type_text("/home/tiger/wrap.txt")?;
    d.qmp.send_key(&["esc"], 40)?;
    let sentence = "the quick brown fox jumps over the lazy dog ";
    let text = sentence.repeat(3);
    let mark = d.mark();
    d.qmp.type_text(&text)?;
    d.shot("08-04-notes-unwrapped")?;

    d.qmp.send_key(&["alt", "z"], 40)?;
    let line = d.guest.wait_after(mark, "notes: word wrap on: line 1 spans", WAIT)?;
    let rows: i32 = line.split("spans ").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse().ok()).unwrap_or(0);
    d.report.check("word wrap splits the 132-character line into display rows", rows >= 2, format!("rows={rows}"));
    d.shot("08-05-notes-wrapped")?;

    // Replace all: one undo step, content hash verified after saving.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "h"], 40)?;
    d.qmp.type_text("quick")?;
    d.qmp.send_key(&["tab"], 40)?;
    d.qmp.type_text("slow")?;
    d.qmp.send_key(&["ctrl", "ret"], 40)?;
    d.expect("Replace all replaces every match", mark, "notes: replace all: 3 replacement(s)");
    d.shot("08-06-notes-replaced")?;
    d.qmp.send_key(&["esc"], 40)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "s"], 40)?;
    let expected = text.replace("quick", "slow");
    d.expect(
        "the saved file has the replaced text, with no wrap line breaks inserted",
        mark,
        &format!("notes: saved /home/tiger/wrap.txt ({} bytes) hash={:#x}", expected.len(), note_fingerprint(expected.as_bytes())),
    );

    // Go to line and Find.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "g"], 40)?;
    d.qmp.type_text("1")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("Go to line moves the caret", mark, "notes: go to line 1");
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "f"], 40)?;
    d.qmp.type_text("slow")?;
    d.expect("Find selects the first match", mark, "notes: find: match 1 of 3 at line=1 col=5");
    d.qmp.send_key(&["f3"], 40)?;
    d.expect("F3 moves to the next match", mark, "notes: find: match 2 of 3 at line=1 col=");
    d.qmp.send_key(&["esc"], 40)?;

    // Close and reopen: the same bytes come back.
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 40)?;
    d.expect("an unmodified Notes window closes without a prompt", mark, &format!("wm: close window {notes}"));
    let notes = open_app(d, terminal, "open notes /home/tiger/wrap.txt", "Tiger Notes")?;
    let log = d.guest.log();
    d.report.check(
        "reopening shows the saved document",
        log.contains(&format!(
            "notes: opened /home/tiger/wrap.txt ({} bytes) hash={:#x}",
            expected.len(),
            note_fingerprint(expected.as_bytes())
        )),
        "",
    );
    d.shot("08-07-notes-reopened")?;
    notes_picker(d, notes, &expected)
}

/// The shared file picker inside Notes: cancel changes nothing, Save As writes
/// the chosen name, Open asks before discarding edits. Pointer and keyboard.
fn notes_picker(d: &mut Driver<'_>, notes: u32, original: &str) -> Result<()> {
    focus(d, notes)?;
    d.qmp.send_key(&["ctrl", "home"], 40)?;
    d.qmp.type_text("X")?;
    let edited = format!("X{original}");

    // Cancel with Escape: nothing is written.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "s"], 60)?;
    d.expect("Ctrl+Shift+S opens the Save As picker", mark, "notes: picker opened: save in /home/tiger");
    d.shot("08-08-notes-save-picker")?;
    d.qmp.send_key(&["esc"], 60)?;
    d.expect("Escape cancels the picker", mark, "notes: picker cancelled: document unchanged");
    std::thread::sleep(Duration::from_millis(200));
    let wrote = d.guest.log().get(mark..).unwrap_or("").contains("notes: saved ");
    d.report.check("a cancelled Save As writes nothing", !wrote, "");

    // Cancel with the pointer on the Cancel button.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "s"], 60)?;
    let line = d.guest.wait_after(mark, "notes: picker opened: save", WAIT)?;
    let rect = |key: &str| -> Option<[i32; 4]> {
        let v: Vec<i32> =
            line.split(&format!("{key}=")).nth(1)?.split_whitespace().next()?.split(',').filter_map(|n| n.parse().ok()).collect();
        (v.len() == 4).then(|| [v[0], v[1], v[2], v[3]])
    };
    let cancel = rect("cancel").ok_or("picker did not log its Cancel button")?;
    let (fx, fy, _, _) = d.frame(notes)?;
    let origin = (fx + 1, fy + d.layout.title_h);
    d.click_at((origin.0 + cancel[0] + cancel[2] / 2, origin.1 + cancel[1] + cancel[3] / 2))?;
    d.expect("clicking Cancel closes the picker", mark, "notes: picker cancelled: document unchanged");
    let wrote = d.guest.log().get(mark..).unwrap_or("").contains("notes: saved ");
    d.report.check("clicking Cancel writes nothing", !wrote, "");

    // Save As with a typed name.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "s"], 60)?;
    d.guest.wait_after(mark, "notes: picker opened: save", WAIT)?;
    d.qmp.send_key(&["ctrl", "a"], 40)?;
    d.qmp.type_text("picked.txt")?;
    d.qmp.send_key(&["ret"], 60)?;
    d.expect("Enter in the picker chooses the typed name", mark, "notes: picker chose /home/tiger/picked.txt (save)");
    d.expect(
        "Save As writes the document to the chosen file (content hash)",
        mark,
        &format!("notes: saved /home/tiger/picked.txt ({} bytes) hash={:#x}", edited.len(), note_fingerprint(edited.as_bytes())),
    );

    // Open with unsaved edits: the Discard dialog protects them.
    d.qmp.send_key(&["ctrl", "home"], 40)?;
    d.qmp.type_text("Y")?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "o"], 60)?;
    let line = d.guest.wait_after(mark, "notes: picker opened: open", WAIT)?;
    let list = line
        .split("list=")
        .nth(1)
        .and_then(|r| r.split_whitespace().next())
        .map(|r| r.split(',').filter_map(|n| n.parse::<i32>().ok()).collect::<Vec<_>>())
        .filter(|v| v.len() == 4)
        .ok_or("picker did not log its list")?;
    let names = line.split("entries=[").nth(1).and_then(|r| r.split(']').next()).unwrap_or("");
    let row = names.split('|').position(|n| n == "wrap.txt").ok_or("wrap.txt is not listed in the picker")?;
    d.shot("08-09-notes-open-picker")?;
    let (fx, fy, _, _) = d.frame(notes)?;
    d.double_click_at((fx + 1 + list[0] + 40, fy + d.layout.title_h + list[1] + row as i32 * 28 + 14))?;
    d.expect("double-clicking a file chooses it", mark, "notes: picker chose /home/tiger/wrap.txt (open)");
    std::thread::sleep(Duration::from_millis(300));
    d.shot("08-10-notes-discard-dialog")?;
    d.qmp.send_key(&["esc"], 60)?;
    d.expect("Escape in the dialog keeps editing", mark, "notes: discard dialog: kept editing");
    let replaced = d.guest.log().get(mark..).unwrap_or("").contains("notes: opened ");
    d.report.check("keeping the edits did not open the file", !replaced, "");

    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "shift", "o"], 60)?;
    d.guest.wait_after(mark, "notes: picker opened: open", WAIT)?;
    d.qmp.type_text("wrap.txt")?;
    d.qmp.send_key(&["ret"], 60)?;
    d.expect("the typed name chooses the file", mark, "notes: picker chose /home/tiger/wrap.txt (open)");
    d.qmp.send_key(&["ret"], 60)?;
    d.expect("Enter on the default button discards and opens", mark, "notes: discard dialog: discard and open");
    d.expect(
        "the original document is back (content hash)",
        mark,
        &format!("notes: opened /home/tiger/wrap.txt ({} bytes) hash={:#x}", original.len(), note_fingerprint(original.as_bytes())),
    );
    Ok(())
}

/// Breadcrumb navigation and type-ahead filtering in Tiger Files.
fn files_navigation(d: &mut Driver<'_>, terminal: u32) -> Result<()> {
    let files = open_app(d, terminal, "open files /home/tiger", "Tiger Files")?;
    focus(d, files)?;
    std::thread::sleep(Duration::from_millis(800));
    let log = d.guest.log();
    let crumbs = log
        .lines()
        .rev()
        .find(|l| l.contains("files: crumbs:") && l.contains("tiger@"))
        .ok_or("Files did not log its breadcrumbs")?
        .to_string();
    let crumb = |label: &str| -> Option<(i32, i32, i32, i32)> {
        let token = crumbs.split("crumbs: ").nth(1)?.split(' ').find(|t| t.starts_with(&format!("{label}@")))?;
        let nums: Vec<i32> = token.split('@').nth(1)?.split(',').filter_map(|n| n.parse().ok()).collect();
        (nums.len() == 4).then(|| (nums[0], nums[1], nums[2], nums[3]))
    };
    d.report.check(
        "the path bar shows one crumb per folder",
        crumb("/").is_some() && crumb("home").is_some() && crumb("tiger").is_some(),
        &crumbs,
    );
    d.shot("08-08-files-breadcrumbs")?;
    let (fx, fy, _, _) = d.frame(files)?;
    let click_crumb = |d: &mut Driver<'_>, label: &str| -> Result<()> {
        let (x, y, w, h) = crumb(label).ok_or_else(|| format!("no {label} crumb"))?;
        d.click_at((fx + 1 + x + w / 2, fy + d.layout.title_h + y + h / 2))
    };
    let mark = d.mark();
    click_crumb(d, "home")?;
    d.expect("clicking a parent crumb navigates there", mark, "files: breadcrumb to /home");
    d.expect("and the listing changes to that folder", mark, "files: navigated to /home");
    let crumbs_now = d.guest.wait_after(mark, "files: crumbs: /@", WAIT).unwrap_or_default();
    let crumbs_now = crumbs_now.lines().find(|l| l.contains("files: crumbs:")).unwrap_or("").to_string();
    d.report.check("the breadcrumbs follow the new folder", crumbs_now.contains("home@") && !crumbs_now.contains("tiger@"), &crumbs_now);

    // Type-ahead: type part of a name, open the match.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "l"], 40)?;
    d.qmp.type_text("/home/tiger")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("the location bar still navigates", mark, "files: navigated to /home/tiger");
    let mark = d.mark();
    d.qmp.type_text("doc")?;
    d.expect("typing filters the listing to matching names", mark, "files: filter \"doc\": 1 of");
    d.shot("08-09-files-filter")?;
    let mark = d.mark();
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("Enter opens the filtered match", mark, "files: navigated to /home/tiger/Documents");
    let mark = d.mark();
    d.qmp.type_text("zzzz")?;
    d.expect("a filter with no match says so", mark, "files: error shown: No name contains");
    d.qmp.send_key(&["esc"], 40)?;
    d.expect("Escape clears the filter", mark, "files: filter cleared");
    Ok(())
}

/// The Alt+Tab overlay: it appears while Alt is held, lists every window, moves
/// with Tab and Shift+Tab, and disappears when Alt is released.
fn alt_tab_overlay(d: &mut Driver<'_>) -> Result<()> {
    let mark = d.mark();
    d.key_down("alt")?;
    std::thread::sleep(Duration::from_millis(100));
    d.qmp.send_key(&["tab"], 40)?;
    let line = d.guest.wait_after(mark, "desktop: switcher:", WAIT)?;
    let count: usize = line.split("switcher: ").nth(1).and_then(|r| r.split(' ').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
    d.report.check("Alt+Tab shows an overlay listing the open windows", count >= 3, &line);
    std::thread::sleep(Duration::from_millis(500));
    d.shot("08-10-alt-tab")?;
    let mark2 = d.mark();
    d.qmp.send_key(&["tab"], 40)?;
    d.expect("a second Tab moves the selection", mark2, "desktop: switcher:");
    let mark3 = d.mark();
    d.qmp.send_key(&["shift", "tab"], 40)?;
    d.expect("Shift+Tab moves it back", mark3, "desktop: switcher:");
    std::thread::sleep(Duration::from_millis(400));
    d.shot("08-11-alt-tab-selected")?;
    let mark4 = d.mark();
    d.key_up("alt")?;
    d.expect("releasing Alt dismisses the overlay", mark4, "desktop: switcher closed");
    Ok(())
}

/// Tiger Calculator (keyboard and mouse) and Tiger Help (search and navigation).
fn utilities(d: &mut Driver<'_>, terminal: u32) -> Result<()> {
    let calc = open_app(d, terminal, "open calculator", "Tiger Calculator")?;
    focus(d, calc)?;
    let mark = d.mark();
    d.qmp.type_text("2+3*4")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("the calculator applies operator precedence", mark, "calculator: 2+3*4 = 14");
    d.shot("08-12-calculator")?;
    // Mouse: 7 * 6 =, using the button grid (4 columns by 5 rows).
    let (fx, fy, _, _) = d.frame(calc)?;
    let (origin_x, origin_y) = (fx + 1, fy + d.layout.title_h);
    let (w, h) = (330, 470);
    let (area_x, area_y, area_w, area_h) = (14, 104 + 14, w - 28, h - 104 - 28);
    let (key_w, key_h) = ((area_w - 24) / 4, (area_h - 32) / 5);
    let button =
        |row: i32, col: i32| (origin_x + area_x + col * (key_w + 8) + key_w / 2, origin_y + area_y + row * (key_h + 8) + key_h / 2);
    d.qmp.send_key(&["esc"], 40)?;
    let mark = d.mark();
    for (row, col) in [(1, 0), (2, 3), (2, 2), (4, 2)] {
        d.click_at(button(row, col))?;
        std::thread::sleep(Duration::from_millis(150));
    }
    d.expect("clicking 7, x, 6 and = calculates 42", mark, "calculator: 7*6 = 42");
    d.qmp.send_key(&["esc"], 40)?;
    let mark = d.mark();
    d.qmp.type_text("8/0")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("dividing by zero reports an error instead of a number", mark, "calculator: error: Cannot divide by zero");
    d.shot("08-13-calculator-error")?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 40)?;
    d.expect("the calculator closes", mark, &format!("wm: close window {calc}"));

    let help = open_app(d, terminal, "open help", "Tiger Help")?;
    focus(d, help)?;
    d.expect("Tiger Help opens on its first topic with all topics listed", 0, "help: topic \"Getting started\" (1 of 9)");
    d.shot("08-14-help")?;
    let mark = d.mark();
    d.qmp.type_text("wrap")?;
    d.expect("searching narrows the topics", mark, "help: search \"wrap\" -> 1 topic(s)");
    d.expect("and selects the matching one", mark, "help: topic \"Tiger Notes\" (1 of 1)");
    d.shot("08-15-help-search")?;
    let mark = d.mark();
    d.qmp.send_key(&["esc"], 40)?;
    d.expect("Escape clears the search", mark, "help: search \"\" -> 9 topic(s)");
    let (fx, fy, _, _) = d.frame(help)?;
    let mark = d.mark();
    d.click_at((fx + 1 + 110, fy + d.layout.title_h + 56 + 30 + 14))?;
    d.expect("clicking a topic opens it", mark, "help: topic \"Desktop shortcuts\" (2 of 9)");
    Ok(())
}

/// The `x,y,w,h` of `label@` in a logged control list.
fn control_rect(line: &str, label: &str) -> Option<[i32; 4]> {
    let rest = line.split(&format!(" {label}@")).nth(1)?;
    let v: Vec<i32> = rest.split_whitespace().next()?.split(',').filter_map(|n| n.parse().ok()).collect();
    (v.len() == 4).then(|| [v[0], v[1], v[2], v[3]])
}

/// Tiger Processes: sortable columns, the System tab, and its numbers compared
/// with the kernel's own boot record.
fn system_monitor(d: &mut Driver<'_>, terminal: u32) -> Result<()> {
    let mark = d.mark();
    let win = open_app(d, terminal, "open processes", "Tiger Processes")?;
    focus(d, win)?;
    let line = d.guest.wait_after(mark, "processes: controls: columns:", WAIT)?;
    let (fx, fy, _, _) = d.frame(win)?;
    let origin = (fx + 1, fy + d.layout.title_h);
    let centre = |r: [i32; 4]| (origin.0 + r[0] + r[2] / 2, origin.1 + r[1] + r[3] / 2);
    let column = |name: &str| control_rect(&line, name).ok_or_else(|| format!("no {name} column logged"));
    d.shot("08-13-processes")?;

    let mark = d.mark();
    d.click_at(centre(column("Memory")?))?;
    d.expect("clicking the Memory header sorts ascending", mark, "processes: sorted by Memory ascending");
    d.click_at(centre(column("Memory")?))?;
    d.expect("clicking it again reverses the order", mark, "processes: sorted by Memory descending");
    d.click_at(centre(column("Name")?))?;
    d.expect("another column sorts by that column", mark, "processes: sorted by Name ascending");
    d.shot("08-14-processes-sorted")?;

    let mark = d.mark();
    let system = control_rect(&line, "System").ok_or("no System tab logged")?;
    d.click_at(centre(system))?;
    d.expect("clicking the System tab shows it", mark, "processes: tab System");
    let reported = d.guest.wait_after(mark, "processes: system: frames_total=", WAIT)?;
    d.shot("08-15-system-tab")?;
    d.qmp.send_key(&["down"], 40)?;
    d.shot("08-16-system-scroll")?;
    let log = d.guest.log();
    let boot_frames: i64 = log
        .lines()
        .find(|l| l.contains("INFO  frames: ") && l.contains("frames tracked"))
        .and_then(|l| l.split(" MiB usable RAM, ").nth(1)?.split_whitespace().next()?.parse().ok())
        .ok_or("no boot frame count in the log")?;
    let field = |key: &str| number(&reported, key).map(i64::from);
    // `number` parses i32; the total fits.
    d.report.check(
        "the System tab's RAM total equals the kernel's boot record",
        field("frames_total") == Some(boot_frames),
        format!("tab={:?} boot={boot_frames}", field("frames_total")),
    );
    let free = field("frames_free").unwrap_or(-1);
    d.report.check("free memory is plausible (between zero and the total)", free > 0 && free < boot_frames, format!("free={free}"));
    d.report.check("the frame size is 4096", field("frame_size") == Some(4096), "");
    d.report.check("uptime is reported", reported.contains("uptime=[") && reported.contains("seconds"), reported.clone());
    d.report.check(
        "online CPU and boot/interrupt/network fields are reported",
        reported.contains("online=[")
            && reported.contains("boot=[")
            && reported.contains("interrupts=[")
            && reported.contains("network=[")
            && !reported.contains("network=[unavailable]"),
        reported.clone(),
    );
    d.report.check("PCI device count is reported", field("pci_devices").is_some_and(|n| n > 0), reported.clone());

    // Back to the table; the tab key chord works too.
    d.qmp.send_key(&["ctrl", "tab"], 60)?;
    d.expect("Ctrl+Tab cycles back to the process table", mark, "processes: tab Processes");
    d.click_at(d.title_button(win, 0)?)?;
    Ok(())
}

/// The desktop's right-click menu opens a Terminal.
fn desktop_menu(d: &mut Driver<'_>) -> Result<()> {
    let mark = d.mark();
    // Far right, clear of every window the scenario has opened.
    d.right_click_at((d.layout.screen_w - 40, 300))?;
    let line = d.guest.wait_after(mark, "context menu: desktop at", WAIT)?;
    let v: Vec<i32> = line
        .split("rect=")
        .nth(1)
        .unwrap_or("")
        .split_whitespace()
        .next()
        .unwrap_or("")
        .split(',')
        .filter_map(|n| n.parse().ok())
        .collect();
    if v.len() != 4 {
        d.report.check("the desktop menu logged its rectangle", false, line);
        return Ok(());
    }
    d.shot("08-16-desktop-menu")?;
    // Entries: New folder, Refresh, icons, wallpaper, Open Terminal (separated), Open Settings.
    let mark = d.mark();
    d.click_at((v[0] + v[2] / 2, v[1] + 4 + 4 * 28 + 9 + 14))?;
    d.expect("the desktop menu chooses Open Terminal", mark, "context menu: chose entry 4");
    let opened = {
        let deadline = Instant::now() + WAIT;
        loop {
            if log_has_terminal(&d.guest.log(), mark) {
                break true;
            }
            if Instant::now() > deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    d.report.check("and a new Terminal window opens", opened, "");
    Ok(())
}

fn log_has_terminal(log: &str, mark: usize) -> bool {
    log.get(mark..).unwrap_or("").lines().any(|l| l.contains("wm: open window") && l.contains("Terminal"))
}
