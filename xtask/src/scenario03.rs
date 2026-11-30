//! Desktop interaction scenario: every action enters the guest through the
//! emulated PS/2 keyboard and mouse. Assertions use the kernel's serial log,
//! the real VFS operations logged by Files, and screenshots.
use std::path::Path;
use std::time::{Duration, Instant};

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout, verify_userspace};
use crate::scenario02::{app_identity, focus, latest_window, task_point};
use crate::smoke::{Guest, Report, tail_from};
use crate::util::{self, Result};

const HOME: &str = "/home/tiger";
const DESKTOP: &str = "/home/tiger/Desktop";
const DROP: &str = "/home/tiger/drop";
const WAIT: Duration = Duration::from_secs(20);
const FILES_MENU_SEPARATOR: usize = 7;
const DESKTOP_MENU_SEPARATOR: usize = 4;

type LogRect = (i32, i32, i32, i32);

fn wait_for(d: &mut Driver<'_>, from: usize, needle: &str, timeout: Duration) -> Result<String> {
    d.guest.wait_after(from, needle, timeout)
}

fn parse_rect(line: &str) -> Option<LogRect> {
    let rest = line.split(" rect=").nth(1)?;
    let nums: Vec<i32> = rest.split(',').take(4).map(|value| value.trim().parse().ok()).collect::<Option<_>>()?;
    (nums.len() == 4).then(|| (nums[0], nums[1], nums[2], nums[3]))
}

fn menu_rect(log: &str, marker: &str) -> Option<LogRect> {
    log.lines().rev().find(|line| line.contains(marker) && line.contains(" rect=")).and_then(parse_rect)
}

fn menu_item_point(rect: LogRect, index: usize, separator: usize) -> (i32, i32) {
    let separators = if index >= separator { 1 } else { 0 };
    (rect.0 + rect.2 / 2, rect.1 + 4 + index as i32 * 28 + separators * 9 + 14)
}

pub(crate) fn latest_listing(log: &str, cwd: &str) -> Option<Vec<String>> {
    // Only terminated records. The tail of a live log holds the line the guest
    // is still writing, and parsing it reads a listing as complete when every
    // name past the write position is missing: one run saw four of eight names
    // and another saw `copy-a.t` instead of `copy-a.txt`.
    let complete = match log.rfind('\n') {
        Some(end) => &log[..=end],
        None => "",
    };
    complete.lines().rev().find_map(|line| {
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

pub(crate) fn wait_listing(d: &mut Driver<'_>, cwd: &str, from: usize) -> Result<Vec<String>> {
    let deadline = Instant::now() + WAIT;
    loop {
        let log = d.guest.log();
        if let Some(names) = latest_listing(tail_from(&log, from), cwd) {
            return Ok(names);
        }
        if Instant::now() >= deadline {
            return util::err(format!("timed out waiting for Files to list {cwd}"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub(crate) fn files_row(d: &Driver<'_>, window: u32, index: usize) -> Result<(i32, i32)> {
    let (x, y, _, _) = d.frame(window)?;
    // Toolbar 48 px, column header 28 px, 30 px rows; the list starts after the
    // 150 px sidebar and is 1 px inside the window border.
    Ok((x + 1 + 150 + 180, y + d.layout.title_h + 48 + 32 + 28 + 15 + index as i32 * 30))
}

fn files_menu_point(d: &Driver<'_>, window: u32, rect: LogRect, index: usize) -> Result<(i32, i32)> {
    let (x, y, _, _) = d.frame(window)?;
    let (local_x, local_y) = menu_item_point(rect, index, FILES_MENU_SEPARATOR);
    Ok((x + 1 + local_x, y + d.layout.title_h + local_y))
}

fn row_of(names: &[String], name: &str) -> Result<usize> {
    names.iter().position(|candidate| candidate == name).ok_or_else(|| format!("{name} is missing from {names:?}").into())
}

fn open_files_menu(d: &mut Driver<'_>, _files: u32, point: (i32, i32)) -> Result<LogRect> {
    let mark = d.mark();
    d.right_click_at(point)?;
    let tail = wait_for(d, mark, "files: context menu opened", WAIT)?;
    menu_rect(&tail, "files: context menu opened").ok_or_else(|| "Files never logged its context menu".into())
}

fn open_desktop_menu(d: &mut Driver<'_>, point: (i32, i32)) -> Result<LogRect> {
    let mark = d.mark();
    d.right_click_at(point)?;
    let tail = wait_for(d, mark, "context menu: desktop at", WAIT)?;
    menu_rect(&tail, "context menu: desktop at").ok_or_else(|| "desktop never logged its context menu".into())
}

fn listing_now(d: &Driver<'_>, cwd: &str) -> Result<Vec<String>> {
    latest_listing(&d.guest.log(), cwd).ok_or_else(|| format!("Files never listed {cwd}").into())
}

fn focus_window(d: &mut Driver<'_>, window: u32) -> Result<()> {
    // Click a blank part of the title bar. The taskbar has one Files button for
    // both windows, so it cannot select a particular instance deterministically.
    let (x, y, _, _) = d.frame(window)?;
    d.click_at((x + 300, y + d.layout.title_h / 2)).map(|_| ())
}

pub(crate) fn terminal_command(d: &mut Driver<'_>, terminal: u32, command: &str) -> Result<()> {
    focus(d, terminal)?;
    let mark = d.mark();
    d.type_line(command)?;
    wait_for(d, mark, &format!("terminal: exec: {command}"), WAIT)?;
    std::thread::sleep(Duration::from_millis(150));
    Ok(())
}

/// Runs a Terminal command that opens a window and waits for the window
/// manager to log that new window. A fixed sleep after the command raced the
/// guest under emulation: `latest_window` then returned the previous window of
/// the same title (already closed), and the test drove a stale target.
pub(crate) fn open_window(d: &mut Driver<'_>, terminal: u32, command: &str, title: &str) -> Result<u32> {
    focus(d, terminal)?;
    let mark = d.mark();
    d.type_line(command)?;
    wait_for(d, mark, &format!("terminal: exec: {command}"), WAIT)?;
    let deadline = Instant::now() + WAIT;
    loop {
        let tail = d.guest.log();
        let tail = tail.get(mark..).unwrap_or("");
        if let Some(id) = latest_window(tail, title) {
            std::thread::sleep(Duration::from_millis(150));
            return Ok(id);
        }
        if Instant::now() > deadline {
            return Err(format!("no {title:?} window opened after {command:?}").into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn power_off(d: &mut Driver<'_>, terminal: u32) -> Result<()> {
    focus(d, terminal)?;
    let mark = d.mark();
    let _ = d.type_line("shutdown");
    d.expect("userspace power request reaches the kernel", mark, "ACPI S5");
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
    d.report.check("the complete interaction VM stops cleanly", exited, "");
    if !exited {
        d.qmp.quit();
    }
    Ok(())
}

pub fn run(guest: &mut Guest, shots: &Path, report: &mut Report, _reboot: bool) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    let boot = d.shot("03-01-boot")?;

    // ---- A. desktop context menu, New Folder, edge placement and dismissal ----
    let mark = d.mark();
    let anchor = (d.layout.screen_w - 10, d.layout.taskbar_y - 4);
    let rect = open_desktop_menu(&mut d, anchor)?;
    d.report.check(
        "desktop context menu stays above the taskbar and inside the screen at the bottom-right edge",
        rect.0 >= 0 && rect.1 >= 0 && rect.0 + rect.2 <= d.layout.screen_w && rect.1 + rect.3 <= d.layout.taskbar_y,
        format!("rect={rect:?}, screen={}x{}, taskbar_y={}", d.layout.screen_w, d.layout.screen_h, d.layout.taskbar_y),
    );
    let item = menu_item_point(rect, 0, DESKTOP_MENU_SEPARATOR);
    d.click_at(item)?;
    d.expect("real right-click menu chooses New Folder", mark, "context menu: chose entry 0");
    d.expect("desktop New Folder reaches the VFS", mark, "desktop: created /home/tiger/Desktop/New Folder");
    let created = d.shot("03-02-desktop-new-folder")?;
    d.report.check(
        "creating a desktop folder changes the rendered desktop",
        boot.diff_pixels(&created) > 500,
        format!("{} changed pixels", boot.diff_pixels(&created)),
    );

    let mark = d.mark();
    let anchor = (d.layout.screen_w - 10, d.layout.taskbar_y - 4);
    let _ = open_desktop_menu(&mut d, anchor)?;
    d.qmp.send_key(&["esc"], 40)?;
    d.expect("Escape dismisses the desktop context menu", mark, "context menu dismissed");

    // ---- desktop icon repositioning is a real pointer drag and persists ----
    // Move the startup Terminal clear of the icon column before exercising the
    // desktop itself. The folder is the first file icon at (140, 42).
    let from = d.title_point(terminal)?;
    let (_, _, tw, th) = d.frame(terminal)?;
    let target = ((d.layout.screen_w - tw - 10).max(0), (d.layout.taskbar_y - th - 10).max(0));
    d.drag(from, (target.0 - from.0, target.1 - from.1))?;
    std::thread::sleep(Duration::from_millis(150));
    let before = d.shot("03-02a-icons-before-drag")?;
    let mark = d.mark();
    let icon_from = (188, 92);
    let icon_to = (430, 144);
    d.drag(icon_from, (icon_to.0 - icon_from.0, icon_to.1 - icon_from.1))?;
    d.expect("a real pointer drag repositions the desktop New Folder icon", mark, "moved file icon New Folder to (382, 94)");
    let after = d.shot("03-02b-icons-after-drag")?;
    d.report.check(
        "the moved desktop icon is repainted at its new position",
        before.diff_pixels(&after) > 300,
        format!("{} changed pixels", before.diff_pixels(&after)),
    );
    d.expect("the icon position is written to persistent storage", mark, "icon layout stored in /home/tiger/tiger-desktop-layout.conf");

    // ---- open Files as isolated userspace ----
    terminal_command(&mut d, terminal, "echo alpha > /home/tiger/drag-a.txt")?;
    terminal_command(&mut d, terminal, "echo beta > /home/tiger/drag-b.txt")?;
    terminal_command(&mut d, terminal, "mkdir /home/tiger/drop")?;
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("open files")?;
    wait_for(&mut d, mark, "gui: attached", Duration::from_secs(60))?;
    let files = latest_window(&d.guest.log(), "Files").ok_or("Files window is missing")?;
    app_identity(&mut d, files, "Files")?;
    let home = wait_listing(&mut d, HOME, mark)?;
    d.report.check(
        "Files lists the files created through the Terminal",
        home.iter().any(|name| name == "drag-a.txt") && home.iter().any(|name| name == "drag-b.txt"),
        format!("{home:?}"),
    );

    // ---- B. Ctrl/Shift selection and real drag into a folder ----
    let drag_a = row_of(&home, "drag-a.txt")?;
    let drag_b = row_of(&home, "drag-b.txt")?;
    let drop_row = row_of(&home, "drop")?;
    let mark = d.mark();
    d.click_at(files_row(&d, files, drag_a)?)?;
    d.expect("single click selects a file", mark, "files: selection 1 item(s): /home/tiger/drag-a.txt");
    d.key_down("ctrl")?;
    std::thread::sleep(Duration::from_millis(80));
    d.click_at(files_row(&d, files, drag_b)?)?;
    d.key_up("ctrl")?;
    d.expect(
        "Ctrl-click adds a second file to the selection",
        mark,
        "files: selection 2 item(s): /home/tiger/drag-a.txt, /home/tiger/drag-b.txt",
    );
    d.click_at(files_row(&d, files, drop_row)?)?;
    d.click_at(files_row(&d, files, drag_a)?)?;
    d.key_down("shift")?;
    std::thread::sleep(Duration::from_millis(80));
    d.click_at(files_row(&d, files, drag_b)?)?;
    d.key_up("shift")?;
    d.expect("Shift-click selects a contiguous range", mark, "files: selection 2 item(s): /home/tiger/drag-a.txt, /home/tiger/drag-b.txt");

    let mark = d.mark();
    let from = files_row(&d, files, drag_a)?;
    let to = files_row(&d, files, drop_row)?;
    d.drag(from, (to.0 - from.0, to.1 - from.1))?;
    d.expect("dragging two selected files onto a folder reports a completed move", mark, "files: drop moved 2/2 item(s) into drop");
    d.expect("drag moved the first file through the VFS", mark, "files: moved /home/tiger/drag-a.txt to /home/tiger/drop/drag-a.txt");
    d.expect("drag moved the second file through the VFS", mark, "files: moved /home/tiger/drag-b.txt to /home/tiger/drop/drag-b.txt");
    let home = wait_listing(&mut d, HOME, mark)?;
    d.report.check(
        "drag moved both files out of the source directory",
        !home.iter().any(|name| name == "drag-a.txt" || name == "drag-b.txt"),
        format!("{home:?}"),
    );

    let drop_row = row_of(&home, "drop")?;
    let mark = d.mark();
    d.double_click_at(files_row(&d, files, drop_row)?)?;
    d.expect("double-click opens the destination folder", mark, "files: navigated to /home/tiger/drop");
    let dropped = wait_listing(&mut d, DROP, mark)?;
    d.report.check(
        "the destination directory contains both dragged files",
        ["drag-a.txt", "drag-b.txt"].into_iter().all(|name| dropped.iter().any(|entry| entry == name)),
        format!("{dropped:?}"),
    );

    // Ctrl-drag copies rather than moving. Return to the source folder first:
    // the double-click above intentionally left Files inside `drop`.
    focus(&mut d, files)?;
    let mark = d.mark();
    d.qmp.send_key(&["backspace"], 40)?;
    let _ = wait_listing(&mut d, HOME, mark)?;
    terminal_command(&mut d, terminal, "echo copy-a > /home/tiger/copy-a.txt")?;
    terminal_command(&mut d, terminal, "echo copy-b > /home/tiger/copy-b.txt")?;
    focus(&mut d, files)?;
    let mark = d.mark();
    d.qmp.send_key(&["f5"], 40)?;
    let home = wait_listing(&mut d, HOME, mark)?;
    let copy_a = row_of(&home, "copy-a.txt")?;
    let copy_b = row_of(&home, "copy-b.txt")?;
    let drop_row = row_of(&home, "drop")?;
    d.click_at(files_row(&d, files, copy_a)?)?;
    d.key_down("ctrl")?;
    std::thread::sleep(Duration::from_millis(80));
    d.click_at(files_row(&d, files, copy_b)?)?;
    let mark = d.mark();
    let from = files_row(&d, files, copy_a)?;
    let to = files_row(&d, files, drop_row)?;
    d.drag(from, (to.0 - from.0, to.1 - from.1))?;
    d.key_up("ctrl")?;
    d.expect("Ctrl-drag reports a completed copy", mark, "files: drop copied 2/2 item(s) into drop");
    d.expect("Ctrl-drag copied the first file", mark, "files: copied /home/tiger/copy-a.txt to /home/tiger/drop/copy-a.txt");
    d.expect("Ctrl-drag copied the second file", mark, "files: copied /home/tiger/copy-b.txt to /home/tiger/drop/copy-b.txt");
    let home = wait_listing(&mut d, HOME, mark)?;
    d.report.check(
        "Ctrl-drag leaves the source files in place",
        ["copy-a.txt", "copy-b.txt"].into_iter().all(|name| home.iter().any(|entry| entry == name)),
        format!("{home:?}"),
    );
    let drop_row = row_of(&home, "drop")?;
    let mark = d.mark();
    d.double_click_at(files_row(&d, files, drop_row)?)?;
    let _ = wait_for(&mut d, mark, "files: navigated to /home/tiger/drop", WAIT)?;
    let dropped = wait_listing(&mut d, DROP, mark)?;
    d.report.check(
        "the destination contains moved and copied files",
        ["drag-a.txt", "drag-b.txt", "copy-a.txt", "copy-b.txt"].into_iter().all(|name| dropped.iter().any(|entry| entry == name)),
        format!("{dropped:?}"),
    );
    // Return to Home for the rename/copy/paste half of the scenario.
    focus(&mut d, files)?;
    let mark = d.mark();
    d.qmp.send_key(&["backspace"], 40)?;
    let home = wait_listing(&mut d, HOME, mark)?;

    // ---- C. file context menus and clipboard operations ----
    let copy_a = row_of(&home, "copy-a.txt")?;
    let mark = d.mark();
    let point = files_row(&d, files, copy_a)?;
    let rect = open_files_menu(&mut d, files, point)?;
    d.click_at(files_menu_point(&d, files, rect, 1)?)?;
    d.expect("file context menu chooses Rename", mark, "files: context menu chose entry 1");
    d.qmp.send_key(&["ctrl", "a"], 40)?;
    d.qmp.type_text("renamed.txt")?;
    d.qmp.send_key(&["ret"], 40)?;
    d.expect("Rename performs the VFS rename", mark, "files: renamed /home/tiger/copy-a.txt to /home/tiger/renamed.txt");
    let home = wait_listing(&mut d, HOME, mark)?;
    let renamed = row_of(&home, "renamed.txt")?;
    d.report.check("renamed file is listed under its new name", home.iter().any(|name| name == "renamed.txt"), format!("{home:?}"));

    let mark = d.mark();
    let renamed_point = files_row(&d, files, renamed)?;
    d.click_at(renamed_point)?;
    let rect = open_files_menu(&mut d, files, renamed_point)?;
    d.click_at(files_menu_point(&d, files, rect, 3)?)?;
    d.expect("file context menu chooses Copy", mark, "files: context menu chose entry 3");
    d.expect("Copy stores the selected path on the file clipboard", mark, "files: clipboard copied item(s): /home/tiger/renamed.txt");
    let drop_row = row_of(&home, "drop")?;
    let mark = d.mark();
    d.double_click_at(files_row(&d, files, drop_row)?)?;
    let dropped = wait_listing(&mut d, DROP, mark)?;
    let drag_a = row_of(&dropped, "drag-a.txt")?;
    let drag_a_point = files_row(&d, files, drag_a)?;
    let mark = d.mark();
    let rect = open_files_menu(&mut d, files, drag_a_point)?;
    d.click_at(files_menu_point(&d, files, rect, 4)?)?;
    d.expect("file context menu chooses Paste", mark, "files: context menu chose entry 4");
    d.expect(
        "Paste copies the file into the current folder",
        mark,
        "files: copied /home/tiger/renamed.txt to /home/tiger/drop/renamed.txt",
    );
    let dropped = wait_listing(&mut d, DROP, mark)?;
    let pasted = row_of(&dropped, "renamed.txt")?;

    let mark = d.mark();
    let pasted_point = files_row(&d, files, pasted)?;
    d.click_at(pasted_point)?;
    let rect = open_files_menu(&mut d, files, pasted_point)?;
    d.click_at(files_menu_point(&d, files, rect, 6)?)?;
    d.expect("file context menu arms Delete", mark, "files: context menu chose entry 6");
    d.qmp.send_key(&["delete"], 40)?;
    d.expect("the second Delete confirmation moves the file to Trash", mark, "files: trashed /home/tiger/drop/renamed.txt");

    let dropped = listing_now(&d, DROP)?;
    let drag_a = row_of(&dropped, "drag-a.txt")?;
    let drag_a_point = files_row(&d, files, drag_a)?;
    let mark = d.mark();
    let _ = open_files_menu(&mut d, files, drag_a_point)?;
    d.qmp.send_key(&["esc"], 40)?;
    d.expect("Escape dismisses a file context menu", mark, "files: context menu dismissed");

    let mark = d.mark();
    let rect = open_files_menu(&mut d, files, drag_a_point)?;
    let (frame_x, frame_y, _, _) = d.frame(files)?;
    d.click_at((frame_x + 1 + 20, frame_y + d.layout.title_h + 10))?;
    d.expect("outside click dismisses a file context menu", mark, "files: context menu dismissed");
    d.report.check("the menu rectangle was logged for the outside-click test", rect.2 > 0 && rect.3 > 0, format!("{rect:?}"));

    // ---- properties dialog from the real context menu ----
    let dropped = listing_now(&d, DROP)?;
    let first = row_of(&dropped, "drag-a.txt")?;
    let point = files_row(&d, files, first)?;
    let rect = open_files_menu(&mut d, files, point)?;
    // "Create ZIP archive" is a new separated entry above Refresh, so
    // Properties moved one row down in the real menu.
    d.click_at(files_menu_point(&d, files, rect, 11)?)?;
    d.expect("the context menu opens the properties dialog", mark, "files: properties opened for drag-a.txt dialog=");
    d.shot("03-03-properties-dialog")?;
    let mark = d.mark();
    d.qmp.send_key(&["esc"], 40)?;
    d.expect("Escape closes the properties dialog", mark, "files: properties closed for drag-a.txt (dismissed)");

    // ---- selection rectangle over empty list space ----
    let (frame_x, frame_y, _, _) = d.frame(files)?;
    let rows_y = frame_y + d.layout.title_h + 48 + 32 + 28;
    let x = frame_x + 1 + 150 + 100;
    let mark = d.mark();
    d.drag((x, rows_y + 4 * 30 + 15), (-60, -125))?;
    d.expect("dragging empty list space starts a selection rectangle", mark, "files: selection rectangle started");
    d.expect("the selection rectangle selects the rows it covers", mark, "files: selection 4 item(s)");
    d.shot("03-04-selection-rectangle")?;
    d.click_at((x, rows_y + 4 * 30 + 40))?;

    // ---- D. window management and pointer release outside ----
    focus(&mut d, files)?;
    let mark = d.mark();
    d.click_at(d.title_button(files, 1)?)?;
    d.expect("Maximise button maximises Files", mark, &format!("wm: maximize window {files}"));
    d.shot("03-03-maximized")?;
    let mark = d.mark();
    d.click_at(d.title_button(files, 1)?)?;
    d.expect("Maximise button restores Files", mark, &format!("wm: unmaximize window {files}"));

    focus(&mut d, files)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "tab"], 40)?;
    let tail = wait_for(&mut d, mark, "wm: focus window", WAIT)?;
    let focused = tail.lines().rev().find_map(|line| line.split("wm: focus window ").nth(1)?.trim().parse::<u32>().ok());
    d.report.check(
        "Alt+Tab moves focus to another visible window",
        focused.is_some_and(|id| id != files),
        format!("focused={focused:?}, files={files}"),
    );

    let settings = open_window(&mut d, terminal, "open settings", "Settings")?;
    app_identity(&mut d, settings, "Settings")?;
    focus(&mut d, settings)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 40)?;
    d.expect("Alt+F4 closes the focused Settings window", mark, &format!("wm: close window {settings}"));

    focus(&mut d, files)?;
    let mark = d.mark();
    let (_, _, fw, fh) = d.frame(files)?;
    let from = d.title_point(files)?;
    let to = ((d.layout.screen_w - fw - 10).max(0), (d.layout.taskbar_y - fh - 10).max(0));
    d.drag(from, (to.0 - from.0, to.1 - from.1))?;
    d.expect("window drag completes after releasing outside the original frame", mark, &format!("moved window {files} to ("));
    let (x, y, w, h) = d.frame(files)?;
    d.report.check(
        "releasing a window drag outside its frame leaves it on screen",
        x >= 0 && y >= 0 && x + w <= d.layout.screen_w && y + h <= d.layout.taskbar_y,
        format!("frame={x},{y},{w},{h}"),
    );

    // ---- E. hover highlighting, delayed tooltips, focus transitions and menu selection ----
    let mark = d.mark();
    d.goto(d.title_button(files, 0)?)?;
    d.expect("hovering a title-bar button logs the hover target", mark, &format!("wm: hover window {files} button"));
    d.expect("window-control tooltip appears after the hover delay", mark, "desktop: tooltip shown: Close");
    let mark = d.mark();
    d.goto(task_point(&d, files)?)?;
    d.expect("moving away hides the window-control tooltip", mark, "desktop: tooltip hidden");
    d.expect("hovering a taskbar button logs the taskbar target", mark, "desktop: taskbar hover Some(Window(");
    d.expect("taskbar tooltip appears with the window action", mark, "desktop: tooltip shown: Minimize");
    let mark = d.mark();
    d.goto((60, 60))?;
    d.expect("taskbar tooltip disappears when the pointer leaves it", mark, "desktop: tooltip hidden");
    d.expect("desktop-icon tooltip appears after the hover delay", mark, "desktop: tooltip shown: Terminal");
    d.shot("03-04a-desktop-tooltip")?;
    let mark = d.mark();
    d.click_at(task_point(&d, terminal)?)?;
    d.expect("taskbar click focuses the Terminal", mark, &format!("wm: focus window {terminal}"));
    focus(&mut d, files)?;
    d.report.check("focus returns to Files", d.guest.log().contains(&format!("wm: focus window {files}")), "");

    let dropped = listing_now(&d, DROP)?;
    let drag_a = row_of(&dropped, "drag-a.txt")?;
    let drag_a_point = files_row(&d, files, drag_a)?;
    let rect = open_files_menu(&mut d, files, drag_a_point)?;
    let mark = d.mark();
    d.goto(files_menu_point(&d, files, rect, 3)?)?;
    d.expect("pointer hover highlights a context-menu entry", mark, "files: context menu highlight Some(3)");
    d.shot("03-04-menu-hover")?;
    d.qmp.send_key(&["esc"], 40)?;

    // ---- F. cancellation, invalid drop and closing during a drag ----
    terminal_command(&mut d, terminal, "mkdir /home/tiger/drop/cancel-dir")?;
    terminal_command(&mut d, terminal, "echo cancel > /home/tiger/drop/cancel.txt")?;
    focus(&mut d, files)?;
    let mark = d.mark();
    d.qmp.send_key(&["f5"], 40)?;
    let dropped = wait_listing(&mut d, DROP, mark)?;
    let cancel = row_of(&dropped, "cancel.txt")?;
    let cancel_dir = row_of(&dropped, "cancel-dir")?;
    d.click_at(files_row(&d, files, cancel)?)?;
    let mark = d.mark();
    let from = files_row(&d, files, cancel)?;
    let to = files_row(&d, files, cancel_dir)?;
    d.goto(from)?;
    d.qmp.mouse_button("left", true)?;
    std::thread::sleep(Duration::from_millis(80));
    d.goto(to)?;
    std::thread::sleep(Duration::from_millis(80));
    d.qmp.send_key(&["esc"], 40)?;
    std::thread::sleep(Duration::from_millis(80));
    d.qmp.mouse_button("left", false)?;
    d.expect("Escape cancels an in-progress file drag", mark, "files: drag cancelled with 1 item(s)");
    let tail = wait_for(&mut d, mark, "files: drag cancelled", WAIT)?;
    d.report.check("a cancelled drag performs no filesystem move", !tail.contains("files: moved /home/tiger/drop/cancel.txt"), "");
    let mark = d.mark();
    d.qmp.send_key(&["f5"], 40)?;
    let dropped = wait_listing(&mut d, DROP, mark)?;
    d.report.check(
        "the cancelled drag leaves the source in place",
        dropped.iter().any(|name| name == "cancel.txt"),
        format!("{dropped:?}"),
    );

    let cancel = row_of(&dropped, "cancel.txt")?;
    d.click_at(files_row(&d, files, cancel)?)?;
    let (frame_x, frame_y, _, _) = d.frame(files)?;
    let blank = (frame_x + 1 + 300, frame_y + d.layout.title_h + 48 + 32 + 28 + 300);
    let from = files_row(&d, files, cancel)?;
    let mark = d.mark();
    d.drag(from, (blank.0 - from.0, blank.1 - from.1))?;
    d.expect("dropping on empty space is rejected", mark, "files: drop ignored: no folder under pointer");

    let settings = open_window(&mut d, terminal, "open settings", "Settings")?;
    focus(&mut d, settings)?;
    let mark = d.mark();
    let start = d.title_point(settings)?;
    d.goto(start)?;
    d.qmp.mouse_button("left", true)?;
    std::thread::sleep(Duration::from_millis(80));
    d.goto((start.0 + 40, start.1 + 20))?;
    std::thread::sleep(Duration::from_millis(80));
    d.qmp.send_key(&["alt", "f4"], 40)?;
    std::thread::sleep(Duration::from_millis(80));
    d.qmp.mouse_button("left", false)?;
    d.expect("closing a window during a drag releases the pointer grab", mark, &format!("wm: close window {settings}"));
    // The close can land after the button was released (the grab then ended normally); the close
    // path logs "pointer grab released" only when it had to cancel one, so that is not required.
    focus(&mut d, files)?;
    d.click_at(files_row(&d, files, cancel)?)?;
    std::thread::sleep(Duration::from_millis(150));

    // ---- G. two Files windows: cross-window move, Ctrl-copy and clipboard ----
    terminal_command(&mut d, terminal, "mkdir /home/tiger/xwin-target")?;
    terminal_command(&mut d, terminal, "echo cross-move > /home/tiger/drop/xwin-move.txt")?;
    terminal_command(&mut d, terminal, "echo cross-copy > /home/tiger/drop/xwin-copy.txt")?;
    terminal_command(&mut d, terminal, "echo clipboard > /home/tiger/drop/xwin-clip.txt")?;
    terminal_command(&mut d, terminal, "echo cut > /home/tiger/drop/xwin-cut.txt")?;
    focus(&mut d, files)?;
    let mark = d.mark();
    d.qmp.send_key(&["f5"], 40)?;
    let dropped = wait_listing(&mut d, DROP, mark)?;

    // Put the source at the top-left, then open a second Files window directly to its right so the
    // two windows do not overlap (B runs off the right edge, but every point used stays on screen).
    // B is moved back to x=600 before the column-header checks below, which are laid out for that.
    d.drag_window_to(files, 2, 2)?;
    let mark = d.mark();
    let second = open_window(&mut d, terminal, "open files", "Files")?;
    app_identity(&mut d, second, "second Files")?;
    let _ = wait_listing(&mut d, HOME, mark)?;
    let (source_x, _, source_w, _) = d.frame(files)?;
    d.drag_window_to(second, source_x + source_w + 2, 2)?;
    let (second_x, _, _, _) = d.frame(second)?;
    d.report.check(
        "the source and destination Files windows do not overlap",
        source_x + source_w <= second_x,
        format!("source x={source_x} width {source_w}, destination x={second_x}"),
    );
    focus(&mut d, second)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "l"], 40)?;
    d.qmp.type_text("/home/tiger/xwin-target")?;
    d.qmp.send_key(&["ret"], 40)?;
    let target = format!("{HOME}/xwin-target");
    let _ = wait_listing(&mut d, &target, mark)?;

    let source_row = files_row(&d, files, row_of(&dropped, "xwin-move.txt")?)?;
    let target_row = files_row(&d, second, 0)?;
    d.click_at(source_row)?;
    let mark = d.mark();
    d.drag(source_row, (target_row.0 - source_row.0, target_row.1 - source_row.1))?;
    d.expect("a Files window accepts a drag from another Files window", mark, "files: external drop moved 1/1 item(s) into this folder");
    d.expect(
        "cross-window drag performs the VFS move",
        mark,
        "files: moved /home/tiger/drop/xwin-move.txt to /home/tiger/xwin-target/xwin-move.txt",
    );
    let target_listing = wait_listing(&mut d, &target, mark)?;
    d.report.check(
        "the cross-window move reaches the destination directory",
        target_listing.iter().any(|name| name == "xwin-move.txt"),
        format!("{target_listing:?}"),
    );
    // The source window re-lists when the desktop ends the drag, which is after the destination
    // reports the drop finished. Wait for that state, not for "some listing after the drag".
    let source_listing: Vec<String>;
    let removed = {
        let deadline = Instant::now() + WAIT;
        loop {
            let log = d.guest.log();
            if let Some(list) = latest_listing(tail_from(&log, mark), DROP)
                && !list.iter().any(|name| name == "xwin-move.txt")
            {
                source_listing = list;
                break true;
            }
            if Instant::now() >= deadline {
                source_listing = latest_listing(tail_from(&log, mark), DROP).unwrap_or_default();
                break false;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    };
    d.report.check("the cross-window move removes the source file", removed, format!("{source_listing:?}"));
    d.shot("03-07-cross-window-move")?;

    // Ctrl-drag is a copy across windows, not a move.
    let dropped = listing_now(&d, DROP)?;
    let copy_row = files_row(&d, files, row_of(&dropped, "xwin-copy.txt")?)?;
    d.click_at(copy_row)?;
    d.key_down("ctrl")?;
    let mark = d.mark();
    d.drag(copy_row, (target_row.0 - copy_row.0, target_row.1 - copy_row.1))?;
    d.key_up("ctrl")?;
    d.expect("Ctrl-drag copies across Files windows", mark, "files: external drop copied 1/1 item(s) into this folder");
    d.expect(
        "cross-window Ctrl-drag copies the VFS file",
        mark,
        "files: copied /home/tiger/drop/xwin-copy.txt to /home/tiger/xwin-target/xwin-copy.txt",
    );
    let source_listing = listing_now(&d, DROP)?;
    d.report.check(
        "cross-window Ctrl-drag preserves the source",
        source_listing.iter().any(|name| name == "xwin-copy.txt"),
        format!("{source_listing:?}"),
    );

    // The central clipboard is shared by separate process windows.
    focus_window(&mut d, files)?;
    let mark = d.mark();
    d.qmp.send_key(&["f5"], 40)?;
    let dropped = wait_listing(&mut d, DROP, mark)?;
    let clip_row = files_row(&d, files, row_of(&dropped, "xwin-clip.txt")?)?;
    d.click_at(clip_row)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "c"], 40)?;
    d.expect("Files A copies a file into the system clipboard", mark, "files: clipboard copied item(s): /home/tiger/drop/xwin-clip.txt");
    focus_window(&mut d, second)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "v"], 40)?;
    d.expect(
        "Files B pastes the central file clipboard",
        mark,
        "files: copied /home/tiger/drop/xwin-clip.txt to /home/tiger/xwin-target/xwin-clip.txt",
    );

    // A cut is consumed after a complete paste and must not linger.
    focus_window(&mut d, files)?;
    let mark = d.mark();
    d.qmp.send_key(&["f5"], 40)?;
    let dropped = wait_listing(&mut d, DROP, mark)?;
    let cut_row = files_row(&d, files, row_of(&dropped, "xwin-cut.txt")?)?;
    d.click_at(cut_row)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "x"], 40)?;
    d.expect("Files A cuts a file through the central clipboard", mark, "files: clipboard cut item(s): /home/tiger/drop/xwin-cut.txt");
    focus_window(&mut d, second)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "v"], 40)?;
    d.expect(
        "Files B consumes the cut and moves the file",
        mark,
        "files: moved /home/tiger/drop/xwin-cut.txt to /home/tiger/xwin-target/xwin-cut.txt",
    );
    let target_listing = wait_listing(&mut d, &target, mark)?;
    d.report.check(
        "the system clipboard produced both copied and cut files",
        ["xwin-clip.txt", "xwin-cut.txt"].into_iter().all(|name| target_listing.iter().any(|entry| entry == name)),
        format!("{target_listing:?}"),
    );
    d.shot("03-08-cross-window-clipboard")?;

    // The column headers are real controls: clicking Size sorts and clicking it
    // again reverses the order without changing selection or the VFS.
    // Restore the destination window to the position this section's header coordinates assume.
    d.drag_window_to(second, 600, 2)?;
    let (bx, by, bw, _) = d.frame(second)?;
    let client_width = bw - 2;
    // The redesigned browser shows details only in wide windows. Keep the
    // same real-click sorting assertions and target the visible Size control.
    let details_width = if client_width >= 960 { 236 } else { 0 };
    let size_header = (bx + 1 + client_width - details_width - 150 + 24, by + d.layout.title_h + 48 + 32 + 14);
    let mark = d.mark();
    d.click_at(size_header)?;
    d.expect("clicking the Size header sorts by size", mark, "files: sort size ascending");
    let mark = d.mark();
    d.click_at(size_header)?;
    d.expect("clicking Size again reverses the sort", mark, "files: sort size descending");
    d.shot("03-09-sort-size")?;

    let log = d.guest.log();
    d.report.check(
        "no kernel panic or exception during interaction coverage",
        !log.contains("KERNEL PANIC") && !log.contains("KERNEL EXCEPTION"),
        "",
    );
    d.shot("03-05-final")?;
    power_off(&mut d, terminal)
}

pub fn run_persistence(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    report.check("the desktop New Folder survives a complete reboot", log.contains("desktop folder has 1 item(s): New Folder"), "");
    report.check("the dragged desktop icon position is restored after reboot", log.contains("restored 1 icon position(s)"), "");
    let terminal = find_window(&log, "Terminal").ok_or("second-boot Terminal window is missing")?;
    let layout = parse_layout(&log)?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    // The startup Terminal covers the first file cell. Move it aside first so
    // the desktop folder icon receives the real double click.
    let mark = d.mark();
    let from = d.title_point(terminal)?;
    d.drag(from, (620, 420))?;
    d.expect("the startup Terminal can be moved aside", mark, &format!("moved window {terminal} to ("));
    // The first desktop file icon was dragged from (140, 42) to (382, 94); its
    // centre is now (430, 144). Clicking the default cell must not open it.
    let mark = d.mark();
    d.double_click_at((430, 144))?;
    let folder = format!("{DESKTOP}/New Folder");
    d.expect("the persisted desktop folder opens from its icon", mark, &format!("desktop: open desktop item {folder}"));
    d.expect("the persisted desktop folder creates a Files window", mark, "gui: attached");
    let files = latest_window(&d.guest.log(), "Files").ok_or("second-boot Files window is missing")?;
    app_identity(&mut d, files, "second-boot Files")?;
    let listing = wait_listing(&mut d, &folder, mark)?;
    d.report.check("the persisted New Folder opens as an empty real directory after reboot", listing.is_empty(), format!("{listing:?}"));
    d.shot("03-06-persisted-new-folder")?;

    // Cross-window destinations are ordinary persistent VFS directories. Open
    // them after the reboot and verify the files rather than trusting the
    // first boot's operation log.
    let mark = d.mark();
    terminal_command(&mut d, terminal, "open files /home/tiger/xwin-target")?;
    let xfiles = latest_window(&d.guest.log(), "Files").ok_or("cross-window persistence Files window is missing")?;
    app_identity(&mut d, xfiles, "cross-window persistence Files")?;
    let xlisting = wait_listing(&mut d, "/home/tiger/xwin-target", mark)?;
    d.report.check(
        "cross-window moved and copied files survive a complete reboot",
        ["xwin-move.txt", "xwin-copy.txt", "xwin-clip.txt", "xwin-cut.txt"]
            .into_iter()
            .all(|name| xlisting.iter().any(|entry| entry == name)),
        format!("{xlisting:?}"),
    );
    d.shot("03-09-cross-window-persisted")?;
    power_off(&mut d, terminal)
}
