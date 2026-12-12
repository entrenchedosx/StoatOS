//! The end-to-end smoke scenario.
//!
//! Drives the guest only through emulated hardware (PS/2 keyboard and mouse via
//! QMP) and judges the result from the kernel's serial log and from screenshots.
//! Positions of controls come from the layout line the kernel logs at start-up,
//! so this script does not duplicate the desktop's geometry.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::qemu::Qmp;
use crate::smoke::{Guest, Report, Screenshot};
use crate::util::{self, Result, err};

/// Geometry of the shell, as logged by the kernel.
#[derive(Debug, Clone)]
pub(crate) struct Layout {
    pub(crate) screen_w: i32,
    pub(crate) screen_h: i32,
    pub(crate) taskbar_y: i32,
    pub(crate) panel_h: i32,
    pub(crate) launcher_button: (i32, i32),
    pub(crate) launcher_row0: (i32, i32),
    pub(crate) launcher_row_pitch: i32,
    pub(crate) launcher_shutdown: (i32, i32),
    pub(crate) title_h: i32,
    pub(crate) button_w: i32,
    pub(crate) button_margin: i32,
    pub(crate) button_gap: i32,
}

fn token<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace().find_map(|t| t.strip_prefix(key)?.strip_prefix('='))
}

fn pair(text: &str) -> Option<(i32, i32)> {
    let (a, b) = text.split_once(',')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

pub(crate) fn parse_layout(log: &str) -> Result<Layout> {
    let line = log.lines().find(|l| l.contains("desktop: layout:")).ok_or("kernel never logged its layout")?;
    let get = |key: &str| token(line, key).ok_or_else(|| format!("layout line lacks {key}"));
    let num = |key: &str| -> Result<i32> { Ok(get(key)?.parse()?) };
    let xy = |key: &str| -> Result<(i32, i32)> { pair(get(key)?).ok_or_else(|| format!("bad pair for {key}").into()) };
    let screen = get("screen")?;
    let (screen_w, screen_h) = screen.split_once('x').ok_or("bad screen size")?;
    let (screen_w, screen_h): (i32, i32) = (screen_w.parse()?, screen_h.parse()?);
    Ok(Layout {
        screen_w,
        screen_h,
        taskbar_y: num("taskbar_y")?,
        panel_h: token(line, "panel_h").and_then(|s| s.parse().ok()).unwrap_or(0),
        launcher_button: xy("launcher_button")?,
        launcher_row0: xy("launcher_row0")?,
        launcher_row_pitch: num("launcher_row_pitch")?,
        launcher_shutdown: xy("launcher_shutdown")?,
        title_h: num("title_h")?,
        button_w: num("button_w")?,
        button_margin: num("button_margin")?,
        button_gap: num("button_gap")?,
    })
}

type Frame = (i32, i32, i32, i32);

/// Id of the first window whose title contains `needle`.
pub(crate) fn find_window(log: &str, needle: &str) -> Option<u32> {
    log.lines().find_map(|line| {
        let rest = line.split("wm: open window ").nth(1)?;
        let (id, title) = rest.split_once(' ')?;
        title.contains(needle).then(|| id.parse().ok()).flatten()
    })
}

/// Window that most recently received focus after byte offset `from`.
fn focused_after(log: &str, from: usize) -> Option<u32> {
    log.get(from..)?.lines().filter_map(|l| l.split("wm: focus window ").nth(1)?.trim().parse().ok()).next_back()
}

/// Current frame of a window, replayed from the kernel's `wm:` log lines.
fn window_frame(log: &str, id: u32, layout: &Layout) -> Option<Frame> {
    let mut frame: Option<Frame> = None;
    let mut before_maximize: Option<Frame> = None;
    let open = format!("open window {id} ");
    let moved = format!("moved window {id} to (");
    let resized = format!("resized window {id} to ");
    let maximize = format!("wm: maximize window {id}");
    let unmaximize = format!("wm: unmaximize window {id}");
    let placed = format!("wm: window {id} now at (");
    for line in log.lines() {
        if let Some(rest) = line.split(&placed).nth(1) {
            // `x, y) WxH`: the authoritative geometry after any change.
            let (xy, size) = rest.split_once(") ")?;
            let (x, y) = xy.split_once(", ")?;
            let (w, h) = size.trim().split_once('x')?;
            frame = Some((x.parse().ok()?, y.parse().ok()?, w.parse().ok()?, h.parse().ok()?));
        } else if line.trim_end().ends_with(&maximize) {
            before_maximize = frame;
            frame = Some((0, layout.panel_h, layout.screen_w, layout.taskbar_y - layout.panel_h));
        } else if line.trim_end().ends_with(&unmaximize) {
            frame = before_maximize.take();
        } else if let Some(rest) = line.split(&open).nth(1) {
            // `"Title" at (x, y) WxH`
            let at = rest.split(" at (").nth(1)?;
            let (xy, size) = at.split_once(") ")?;
            let (x, y) = xy.split_once(", ")?;
            let (w, h) = size.trim().split_once('x')?;
            frame = Some((x.parse().ok()?, y.parse().ok()?, w.parse().ok()?, h.parse().ok()?));
        } else if let Some(rest) = line.split(&moved).nth(1) {
            let (x, y) = rest.trim_end_matches(')').split_once(", ")?;
            if let Some(f) = frame.as_mut() {
                f.0 = x.parse().ok()?;
                f.1 = y.parse().ok()?;
            }
        } else if let Some(rest) = line.split(&resized).nth(1) {
            let (w, h) = rest.trim().split_once('x')?;
            if let Some(f) = frame.as_mut() {
                f.2 = w.parse().ok()?;
                f.3 = h.parse().ok()?;
            }
        }
    }
    frame
}

pub(crate) struct Driver<'a> {
    pub(crate) guest: &'a mut Guest,
    pub(crate) qmp: Qmp,
    pub(crate) layout: Layout,
    pub(crate) shots: PathBuf,
    pub(crate) report: &'a mut Report,
}

const WAIT: Duration = Duration::from_secs(20);

impl Driver<'_> {
    /// Current end of the serial log: later `expect`s only look past this.
    pub(crate) fn mark(&self) -> usize {
        self.guest.log().len()
    }

    /// Records whether `needle` appeared in the log after `from`.
    pub(crate) fn expect(&mut self, name: &str, from: usize, needle: &str) -> bool {
        match self.guest.wait_after(from, needle, WAIT) {
            Ok(_) => {
                self.report.check(name, true, "");
                true
            }
            Err(e) => {
                self.report.check(name, false, e.to_string());
                false
            }
        }
    }

    pub(crate) fn shot(&mut self, name: &str) -> Result<Screenshot> {
        // A navigation logs its title as soon as layout finishes, before the
        // compositor has presented the new frame. Wait for a fresh present, then
        // for the compositor to go quiet: no animation, scroll or client repaint
        // may still be in flight. Pausing the VM for the dumps removes the last
        // race, where a paint could update the framebuffer during the capture.
        let mark = self.mark();
        let _ = self.guest.wait_after(mark, "desktop: compose:", Duration::from_secs(5));
        self.wait_for_settled();
        let ppm = self.shots.join(format!("{name}.ppm"));
        self.qmp.stop()?;
        let dumped = self.qmp.screendump(&ppm, "ppm").and_then(|_| self.qmp.screendump(&self.shots.join(format!("{name}.png")), "png"));
        let resumed = self.qmp.cont();
        dumped?;
        resumed?;
        Screenshot::load(&ppm)
    }

    /// Waits until no new composition has started for a quiet interval. The
    /// desktop only composes when something is damaged, so silence means the
    /// launcher fade, a scroll and a client repaint have all finished.
    fn wait_for_settled(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut seen = self.guest.log().len();
        let mut quiet_since = Instant::now();
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
            let log = self.guest.log();
            if log.get(seen..).is_some_and(|tail| tail.lines().any(|line| line.contains("desktop: compose:"))) {
                quiet_since = Instant::now();
            }
            seen = log.len();
            if quiet_since.elapsed() >= Duration::from_millis(600) {
                break;
            }
        }
    }

    /// Moves the pointer to an absolute position: pin it in the top-left
    /// corner (the kernel clamps to the screen) and travel from there.
    pub(crate) fn goto(&mut self, (x, y): (i32, i32)) -> Result<()> {
        if self.guest.absolute_pointer {
            return self.qmp.mouse_abs((x, y), (self.layout.screen_w, self.layout.screen_h));
        }
        self.qmp.mouse_move(-4000, -4000)?;
        self.qmp.mouse_move(x, y)
    }

    /// Moves the held pointer by `(dx, dy)` from `from` (a drag in progress).
    fn move_by(&mut self, from: (i32, i32), (dx, dy): (i32, i32)) -> Result<()> {
        if self.guest.absolute_pointer {
            self.qmp.mouse_abs((from.0 + dx, from.1 + dy), (self.layout.screen_w, self.layout.screen_h))
        } else {
            self.qmp.mouse_move(dx, dy)
        }
    }

    /// Moves a held pointer from `from` to `to` as one relative step.
    ///
    /// [`goto`](Self::goto) pins a relative pointer in the top-left corner and
    /// travels from there, which is fine for aiming at something but wrong in
    /// the middle of a drag: the corner is a pointer position like any other,
    /// so parking there drags the window into the corner and back on every step.
    /// A held pointer therefore moves by its delta, the way a mouse does.
    pub(crate) fn drag_to(&mut self, from: (i32, i32), to: (i32, i32)) -> Result<()> {
        self.move_by(from, (to.0 - from.0, to.1 - from.1))
    }

    pub(crate) fn click_at(&mut self, p: (i32, i32)) -> Result<()> {
        self.goto(p)?;
        self.qmp.click("left")
    }

    /// Moves the pointer to `p` and presses the left button without releasing it.
    /// Used by the `:active` checks, which need the held state to be observable.
    pub(crate) fn press_at(&mut self, p: (i32, i32)) -> Result<()> {
        self.goto(p)?;
        self.qmp.mouse_button("left", true)
    }

    pub(crate) fn release_at(&mut self) -> Result<()> {
        self.qmp.mouse_button("left", false)
    }

    pub(crate) fn double_click_at(&mut self, p: (i32, i32)) -> Result<()> {
        self.goto(p)?;
        self.qmp.click("left")?;
        self.qmp.click("left")
    }

    pub(crate) fn right_click_at(&mut self, p: (i32, i32)) -> Result<()> {
        self.goto(p)?;
        self.qmp.click("right")
    }

    /// Holds a modifier key over the pointer actions that follow.
    pub(crate) fn key_down(&mut self, qcode: &str) -> Result<()> {
        self.qmp.key_event(qcode, true)
    }

    pub(crate) fn key_up(&mut self, qcode: &str) -> Result<()> {
        self.qmp.key_event(qcode, false)
    }

    pub(crate) fn drag(&mut self, from: (i32, i32), delta: (i32, i32)) -> Result<()> {
        self.goto(from)?;
        self.qmp.mouse_button("left", true)?;
        std::thread::sleep(Duration::from_millis(80));
        self.move_by(from, delta)?;
        std::thread::sleep(Duration::from_millis(80));
        self.qmp.mouse_button("left", false)?;
        std::thread::sleep(Duration::from_millis(80));
        Ok(())
    }

    /// A flick: press, move and release with no pause between the events, the way a fast user (or a
    /// busy guest that processes input late) produces them. Callers wait on guest state afterwards.
    pub(crate) fn drag_fast(&mut self, from: (i32, i32), delta: (i32, i32)) -> Result<()> {
        self.goto(from)?;
        self.qmp.mouse_button("left", true)?;
        self.move_by(from, delta)?;
        self.qmp.mouse_button("left", false)
    }

    /// Drags a window by its title bar so its top-left corner is at `(x, y)`, then waits until the guest
    /// has logged that position. A bare `drag` returns after the button release, but the guest may
    /// not have processed the move yet; computing later pointer positions from the stale frame sent
    /// a cross-window drop to the wrong place in about one run in five.
    pub(crate) fn drag_window_to(&mut self, id: u32, x: i32, y: i32) -> Result<()> {
        // The window manager keeps a window's title bar below the top panel.
        let y = y.max(self.layout.panel_h);
        let (fx, fy, _, _) = self.frame(id)?;
        let from = self.title_point(id)?;
        self.drag(from, (x - fx, y - fy))?;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let (nx, ny, _, _) = self.frame(id)?;
            if (nx - x).abs() <= 2 && (ny - y).abs() <= 2 {
                return Ok(());
            }
            if Instant::now() > deadline {
                return err(format!("window {id} did not reach ({x}, {y}) after being dragged; the guest last logged ({nx}, {ny})"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub(crate) fn type_line(&mut self, text: &str) -> Result<()> {
        self.qmp.type_text(text)?;
        self.qmp.send_key(&["ret"], 20)?;
        std::thread::sleep(Duration::from_millis(100));
        Ok(())
    }

    /// Types one line without outrunning a guest that is busy starting page
    /// scripts. Real addresses are only 20-70 characters, so the extra time is
    /// small next to the load itself.
    pub(crate) fn type_line_slow(&mut self, text: &str) -> Result<()> {
        self.qmp.type_text_slow(text)?;
        self.qmp.send_key(&["ret"], 20)?;
        std::thread::sleep(Duration::from_millis(200));
        Ok(())
    }

    pub(crate) fn frame(&self, id: u32) -> Result<Frame> {
        window_frame(&self.guest.log(), id, &self.layout).ok_or_else(|| format!("no frame logged for window {id}").into())
    }

    /// Centre of title-bar button `slot` (0 = close, 1 = maximise, 2 = minimise).
    pub(crate) fn title_button(&self, id: u32, slot: i32) -> Result<(i32, i32)> {
        let (x, y, w, _) = self.frame(id)?;
        let l = &self.layout;
        let left = w - l.button_margin - l.button_w * (slot + 1) - l.button_gap * slot;
        Ok((x + left + l.button_w / 2, y + l.title_h / 2))
    }

    /// A point on a window's title bar clear of its icon and buttons.
    pub(crate) fn title_point(&self, id: u32) -> Result<(i32, i32)> {
        let (x, y, _, _) = self.frame(id)?;
        Ok((x + 130, y + self.layout.title_h / 2))
    }
}

/// Runs the whole scenario.
pub fn run(guest: &mut Guest, shots: &Path, report: &mut Report, reboot: bool) -> Result<()> {
    // ---- boot ----
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    let log = guest.log();
    for (name, needle) in [
        ("exceptions: GDT/TSS/IDT + breakpoint handled", "exceptions: ok"),
        ("frame allocator self-test", "frames: ok"),
        ("paging self-test", "paging: ok"),
        ("kernel protections (W^X, guard pages)", "protections: ok"),
        ("heap self-test (growth, no leaks)", "heap: ok"),
        ("timer interrupts arriving", "timer: ok"),
        ("initramfs unpacked into the RAM filesystem", "initramfs unpacked"),
        ("PS/2 keyboard and mouse initialised", "keyboard: true, mouse: true"),
    ] {
        report.check(name, log.contains(needle), "");
    }
    report.check("no kernel panic during boot", !log.contains("KERNEL PANIC") && !log.contains("KERNEL EXCEPTION"), "");

    let layout = parse_layout(&log)?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };

    let boot = d.shot("01-boot")?;
    d.report.check("framebuffer has a sensible size", boot.width >= 640 && boot.height >= 480, format!("{}x{}", boot.width, boot.height));
    d.report.check(
        "desktop is not blank",
        boot.lit_fraction() > 0.9 && boot.distinct_colors() > 300,
        format!("{} colours", boot.distinct_colors()),
    );
    let (lbx, lby) = d.layout.launcher_button;
    d.report.check(
        "Stoat mark visible in the taskbar",
        boot.contains_color((lbx - 50) as usize, (lby - 14) as usize, (lbx + 50) as usize, (lby + 14) as usize, [0xF3, 0xEE, 0xE0], 25),
        "",
    );
    d.report.check("taskbar is dark", boot.pixel((d.layout.screen_w - 20) as usize, 10).iter().all(|&c| c < 80), "");

    // ---- keyboard: type commands into the focused Terminal ----
    let mark = d.mark();
    d.type_line("help")?;
    d.expect("keyboard: typed command reaches the terminal (help)", mark, "terminal: exec: help");
    for cmd in ["mem", "uptime", "echo stoat > /tmp/smoke.txt", "ls /sys", "cat /sys/version"] {
        let mark = d.mark();
        d.type_line(cmd)?;
        d.expect(&format!("terminal executes `{cmd}`"), mark, &format!("terminal: exec: {cmd}"));
    }
    let terminal = d.shot("02-terminal")?;
    let changed = boot.diff_pixels(&terminal);
    d.report.check("terminal output repainted on screen", changed > 4000, format!("{changed} pixels changed"));

    // ---- mouse wheel scrolls the terminal's scrollback ----
    let (tx, ty, tw, th) = d.frame(1)?;
    d.goto((tx + tw / 2, ty + th / 2))?;
    for _ in 0..4 {
        d.qmp.wheel(true)?;
    }
    let scrolled = d.shot("02b-wheel")?;
    d.report.check(
        "mouse wheel scrolls the terminal",
        terminal.diff_pixels(&scrolled) > 4000,
        format!("{} pixels changed", terminal.diff_pixels(&scrolled)),
    );

    // ---- mouse: launcher ----
    let mark = d.mark();
    d.click_at(d.layout.launcher_button)?;
    d.expect("mouse: clicking the dock launcher opens the launcher", mark, "launcher opened");
    let launcher = d.shot("03-launcher")?;
    d.report.check("launcher menu painted", terminal.diff_pixels(&launcher) > 20_000, "");

    let mark = d.mark();
    let files_row = (d.layout.launcher_row0.0, d.layout.launcher_row0.1 + d.layout.launcher_row_pitch);
    d.click_at(files_row)?;
    d.expect("launcher opens Files", mark, "launcher: open Files");
    d.expect("window manager creates and focuses the Files window", mark, "focus window 2");

    // ---- window dragging ----
    let (x0, y0, _, _) = d.frame(2)?;
    let mark = d.mark();
    let from = d.title_point(2)?;
    d.drag(from, (140, 60))?;
    d.expect("dragging a title bar moves the window", mark, &format!("moved window 2 to ({}, {})", x0 + 140, y0 + 60));

    // ---- Files: keyboard navigation opens a file in Notes ----
    // The home listing also holds the application directories an installed
    // package creates (Applications, AppData), so walk the selection until
    // Files reports the file instead of assuming a fixed row.
    let start = d.mark();
    let mut reached = false;
    for _ in 0..12 {
        d.qmp.send_key(&["down"], 15)?;
        // Read the selection only after the guest has processed and logged the
        // key, so a key still in flight cannot move past the file afterwards.
        std::thread::sleep(Duration::from_millis(120));
        let log = d.guest.log();
        let last = log[start..].lines().rev().find(|line| line.contains("files: selection 1 item(s): ")).unwrap_or_default();
        if last.ends_with("/scratch.txt") {
            reached = true;
            break;
        }
    }
    d.report.check("Files: keyboard selection reaches scratch.txt", reached, String::new());
    let mark = d.mark();
    d.qmp.send_key(&["ret"], 20)?;
    d.expect("Files: keyboard selection + Enter opens the file in Notes", mark, "files: open /home/stoat/scratch.txt in Notes");
    d.expect("Notes loads the file through the VFS", mark, "notes: opened /home/stoat/scratch.txt");

    // ---- Notes: typing and saving ----
    let original = std::fs::metadata(crate::util::repo_root().join("assets/initramfs/home/stoat/scratch.txt"))?.len() as usize;
    let mark = d.mark();
    d.qmp.type_text("STOAT ")?;
    d.qmp.send_key(&["ctrl", "z"], 40)?;
    d.expect("Notes: Ctrl+Z undoes an edit", mark, "notes: undo:");
    d.qmp.send_key(&["ctrl", "y"], 40)?;
    d.expect("Notes: Ctrl+Y restores the edit", mark, "notes: redo:");
    d.qmp.send_key(&["ctrl", "s"], 40)?;
    d.expect(
        "Notes: typed text is saved to the file system",
        mark,
        &format!("notes: saved /home/stoat/scratch.txt ({} bytes)", original + 6),
    );
    let notes = d.shot("04-notes")?;
    d.report.check("multiple windows on screen", launcher.diff_pixels(&notes) > 50_000, "");

    // ---- redirected terminal output is a real file ----
    let mark = d.mark();
    d.click_at(d.title_point(1)?)?;
    d.expect("clicking a window's title focuses it", mark, "focus window 1");
    d.type_line("open notes /tmp/smoke.txt")?;
    d.expect("file written by `echo > file` is readable by Notes (6 bytes)", mark, "notes: opened /tmp/smoke.txt (6 bytes)");

    // ---- Terminal: Tab completes a command name ----
    // (`open notes` moved focus to the new Notes window, so refocus the terminal first.)
    d.click_at(d.title_point(1)?)?;
    let mark = d.mark();
    d.qmp.type_text("ab")?;
    d.qmp.send_key(&["tab"], 20)?;
    std::thread::sleep(Duration::from_millis(150));
    d.qmp.send_key(&["ret"], 20)?;
    d.expect("terminal: Tab completes `ab` to `about`", mark, "terminal: exec: about");

    // ---- Files: create and delete a folder from the keyboard ----
    let mark = d.mark();
    d.click_at(crate::scenario02::dock_point(&d, 2)?)?;
    d.expect("dock entry focuses the Files window", mark, "focus window 2");
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "n"], 20)?;
    d.qmp.type_text("tmpdir")?;
    d.qmp.send_key(&["ret"], 20)?;
    d.expect("Files: Ctrl+N + name + Enter creates a folder", mark, "files: created /home/stoat/tmpdir");
    let mark = d.mark();
    d.qmp.send_key(&["delete"], 20)?;
    std::thread::sleep(Duration::from_millis(100));
    d.qmp.send_key(&["delete"], 20)?;
    d.expect("Files: Delete moves the selected folder to Trash", mark, "files: trashed /home/stoat/tmpdir");

    // ---- Alt+Tab: the window that gets focus is on top, so its controls are reachable ----
    let mark = d.mark();
    d.qmp.send_key(&["alt", "tab"], 60)?;
    d.expect("Alt+Tab switches focus", mark, "focus window");
    let top = focused_after(&d.guest.log(), mark).ok_or("Alt+Tab did not log a focus change")?;

    // ---- minimise / restore via title button and taskbar ----
    let mark = d.mark();
    d.click_at(d.title_button(top, 2)?)?;
    d.expect("minimise button hides the window", mark, &format!("minimize window {top}"));
    let task_center = crate::scenario02::dock_point(&d, top)?;
    d.click_at(task_center)?;
    d.expect("dock entry restores the minimised window", mark, &format!("restore window {top}"));
    let taskbar = d.shot("05-taskbar")?;
    d.report.check(
        "taskbar shows one entry per running application",
        taskbar.contains_color(150, (d.layout.taskbar_y + 8) as usize, 1000, (d.layout.taskbar_y + 12) as usize, [0x22, 0x25, 0x2B], 24),
        "",
    );

    // ---- maximise / restore by double-clicking the title ----
    let mark = d.mark();
    d.double_click_at(d.title_point(top)?)?;
    d.expect("double-clicking a title bar maximises", mark, &format!("maximize window {top}"));
    let maximized = d.shot("06-maximized")?;
    d.report.check("maximised window fills the work area", maximized.diff_pixels(&notes) > 100_000, "");
    let mark = d.mark();
    d.double_click_at(d.title_point(top)?)?;
    d.expect("double-clicking again restores", mark, &format!("unmaximize window {top}"));

    // ---- resizing from the bottom-right corner ----
    let (fx, fy, fw, fh) = d.frame(top)?;
    let mark = d.mark();
    d.drag((fx + fw - 2, fy + fh - 2), (60, 40))?;
    d.expect("dragging a corner resizes the window", mark, &format!("resized window {top} to {}x{}", fw + 60, fh + 40));

    // ---- Settings app changes the live theme ----
    let mark = d.mark();
    d.click_at(d.layout.launcher_button)?;
    let settings_row = (d.layout.launcher_row0.0, d.layout.launcher_row0.1 + 3 * d.layout.launcher_row_pitch);
    d.click_at(settings_row)?;
    d.expect("launcher opens Settings", mark, "launcher: open Settings");
    let settings = find_window(&d.guest.log(), "Settings").ok_or("Settings window never opened")?;
    let (sx, sy, _, _) = d.frame(settings)?;
    let mark = d.mark();
    // Swatch 5 ("Mist") in the Appearance section; the client starts one pixel in, below the title bar.
    // The presets are the identity palette in `theme::ACCENT_PRESETS`; this index and
    // the expected name must move together when that list changes.
    d.click_at((sx + 1 + 28 + 5 * 46 + 19, sy + d.layout.title_h + 74 + 19))?;
    d.expect("Settings: choosing an accent recolours the desktop", mark, "appearance changed: accent Mist");
    let themed = d.shot("07-settings")?;
    d.report.check("theme change visible on screen", maximized.diff_pixels(&themed) > 50_000, "");

    // ---- closing a window ----
    let mark = d.mark();
    d.click_at(d.title_button(settings, 0)?)?;
    d.expect("close button closes the window", mark, &format!("close window {settings}"));

    // ---- About shows live system information ----
    // Package-backed built-ins are listed after the remaining built-in rows,
    // so find this one through the search field instead of a fixed row index.
    let mark = d.mark();
    d.click_at(d.layout.launcher_button)?;
    d.expect("launcher reopens for System Information", mark, "desktop: launcher opened");
    d.qmp.type_text("about")?;
    std::thread::sleep(Duration::from_millis(150));
    d.qmp.send_key(&["ret"], 20)?;
    d.expect("launcher opens System Information", mark, "launcher: open installed app stoat-about");
    let about = d.shot("08-about")?;
    d.report.check("About window painted", themed.diff_pixels(&about) > 30_000, "");

    // ---- live kernel data is readable through /sys ----
    let top = find_window(&d.guest.log(), "Terminal").ok_or("terminal window missing")?;
    d.click_at(d.title_point(top)?)?;
    for cmd in ["cat /sys/interrupts", "cat /sys/memmap", "cat /sys/render", "dmesg -n 5"] {
        let mark = d.mark();
        d.type_line(cmd)?;
        d.expect(&format!("terminal executes `{cmd}`"), mark, &format!("terminal: exec: {cmd}"));
    }
    let sysfs = d.shot("09-sysfs")?;
    d.report.check("terminal shows /sys output", about.diff_pixels(&sysfs) > 10_000, "");

    // ---- native application launch, graphical IPC and process lifecycle ----
    let mark = d.mark();
    d.type_line("ps")?;
    d.expect("terminal lists real process metadata", mark, "terminal: exec: ps");
    let mark = d.mark();
    d.type_line("install help")?;
    d.expect("terminal lists the package catalogue", mark, "terminal: install help:");
    let mark = d.mark();
    d.type_line("pkg verify")?;
    d.expect("terminal verifies installed packages", mark, "terminal: pkg verify:");
    let mark = d.mark();
    d.type_line("run /bin/stoat-status.elf")?;
    d.expect("terminal launches an external Rust ELF", mark, "terminal: started PID ");
    // Expected from the same mark as the spawn: the kernel may write the exec
    // line into the log in the same poll batch as the launcher's own line, so a
    // mark taken after the first expectation would already be past it.
    d.expect("launcher execs the requested program", mark, "process: exec pid=");
    // `run` starts c-execrun, which forks the requested program. Input belongs
    // to the program, so target the PID it reports after exec rather than the
    // launcher waiting on it.
    let log = d.guest.log();
    let launched = log
        .lines()
        .rev()
        .filter(|line| line.contains("process: exec pid=") && line.contains("image=stoat-status"))
        .find_map(|line| {
            let start = "process: exec pid=".len() + line.find("process: exec pid=")?;
            line[start..].split_whitespace().next()?.parse::<u32>().ok()
        })
        .or_else(|| {
            log.get(mark..)
                .unwrap_or("")
                .lines()
                .find_map(|line| line.split("terminal: started PID ").nth(1)?.split_whitespace().next()?.parse::<u32>().ok())
        })
        .ok_or("launched native application PID missing from log")?;
    let mark = d.mark();
    d.type_line(&format!("send {launched} Hello from Terminal"))?;
    d.expect("terminal routes standard input to a userspace process", mark, &format!("terminal: queued input PID {launched}"));
    d.expect("userspace runtime consumes actual standard input", mark, "stoat-status stdin received");
    let mark = d.mark();
    d.type_line("open processes")?;
    d.expect("desktop opens the native application monitor", mark, "Processes");
    let processes = find_window(&d.guest.log(), "Processes").ok_or("process monitor window missing")?;
    let process_shot = d.shot("09b-processes")?;
    d.report.check("process monitor and userspace text IPC rendered", sysfs.diff_pixels(&process_shot) > 10_000, "09b-processes.png");
    d.click_at(d.title_button(processes, 0)?)?;
    d.click_at(d.title_point(top)?)?;
    let mark = d.mark();
    d.type_line(&format!("kill {launched}"))?;
    d.expect("terminal terminates the launched userspace process", mark, &format!("terminal: terminated PID {launched}"));

    if reboot {
        // ---- restart through the terminal: real 8042 reset ----
        let top = find_window(&d.guest.log(), "Terminal").ok_or("terminal window missing")?;
        d.click_at(d.title_point(top)?)?;
        let mark = d.mark();
        d.type_line("reboot")?;
        d.expect("terminal `reboot` starts a restart", mark, "power: restarting");
    } else {
        // ---- shutdown through the launcher: real ACPI power-off ----
        let mark = d.mark();
        d.click_at(d.layout.launcher_button)?;
        d.goto(d.layout.launcher_shutdown)?;
        // The guest may power the VM off between the press and the release reaching
        // QEMU, so a failure to deliver the click's second half is expected.
        let _ = d.qmp.click("left");
        d.expect("launcher Shut down starts ACPI power-off", mark, "ACPI S5");
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    let exited = loop {
        if d.guest.child.try_wait()?.is_some() {
            break true;
        }
        if Instant::now() > deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    d.report.check(
        if reboot { "the machine resets (QEMU exits under -no-reboot)" } else { "ACPI power-off terminates the virtual machine" },
        exited,
        "",
    );
    if !exited {
        d.qmp.quit();
    }
    Ok(())
}

/// The kernel summary is emitted only after real Ring 3 workers, syscall and
/// page-fault tests complete and their address spaces have been reclaimed.
pub(crate) fn verify_userspace(guest: &mut Guest, report: &mut Report) -> Result<()> {
    guest.wait_for("userspace: verified", Duration::from_secs(60))?;
    let log = guest.log();
    for (name, needle) in [
        ("standalone ELF applications enter Ring 3", "ring3: entered"),
        ("first independently scheduled userspace worker completes", "worker-a status=0 preemptions="),
        ("second independently scheduled userspace worker completes", "worker-b status=0 preemptions="),
        ("userspace syscall and pointer validation tests", "syscall-test PASS pointers filesystem allocation sleep ABI"),
        ("userspace panic-safety probes", "panic-safety probes PASS mmap mremap mprotect munmap madvise sigaltstack shm socket gui abi"),
        ("hostile ELF isolation (null, readonly, NX, SYSCALL, CLI)", "isolation probes PASS null write NX syscall privileged"),
        ("userspace page fault contained", "fault contained: pid="),
        ("terminated processes release address-space frames", "reaped pid="),
        ("preemption, sleep, IPC and lifecycle boot checks", "userspace: verified"),
        ("separate writable disk mounted", "persistent /home mounted"),
    ] {
        report.check(name, log.contains(needle), "");
    }
    report.check("x87 and XMM15 state isolated between both workers", log.matches("worker FPU isolation PASS x87 XMM15").count() >= 2, "");
    let preemptions = |name: &str| {
        log.lines()
            .find_map(|line| line.split(&format!("{name} status=0 preemptions=")).nth(1)?.split_whitespace().next()?.parse::<u64>().ok())
    };
    let (a, b) = (preemptions("worker-a").unwrap_or(0), preemptions("worker-b").unwrap_or(0));
    // The same criterion the kernel applies (stoat_util::selftest); see docs/BOOT_SELFTEST.md.
    let verdict = stoat_util::selftest::preemption_verdict(a, b);
    report.check(
        "both workers receive fair timer preemption",
        verdict.passed(),
        format!("worker-a={a}, worker-b={b} ({})", verdict.describe()),
    );
    Ok(())
}

pub(crate) fn note_fingerprint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3))
}

/// A complete second boot, after the first emulator has powered off. Open the
/// document saved by Notes and verify its content fingerprint, not merely its
/// filename or length. This boot receives no command to recreate that content.
pub fn run_persistence(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    let log = guest.log();
    report.check("second boot remains free of kernel exceptions", !log.contains("KERNEL PANIC") && !log.contains("KERNEL EXCEPTION"), "");
    let layout = parse_layout(&log)?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    let original = std::fs::read_to_string(util::repo_root().join("assets/initramfs/home/stoat/scratch.txt"))?;
    let expected = format!("STOAT {}", original.replace("\r\n", "\n").replace('\r', "\n"));
    let mark = d.mark();
    d.type_line("open notes /home/stoat/scratch.txt")?;
    d.expect(
        "Notes reopens the document after a complete reboot",
        mark,
        &format!("notes: opened /home/stoat/scratch.txt ({} bytes)", expected.len()),
    );
    d.expect("reopened document has exactly the saved content", mark, &format!("hash={:#x}", note_fingerprint(expected.as_bytes())));
    let screenshot = d.shot("10-persisted-notes")?;
    d.report.check(
        "persisted Notes document painted after reboot",
        screenshot.distinct_colors() > 300 && screenshot.lit_fraction() > 0.9,
        "10-persisted-notes.png",
    );
    // Finish with a real power-off again, leaving the data image intact.
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "alt", "t"], 40)?;
    std::thread::sleep(Duration::from_millis(200));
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

/// Smoke scenario for a kernel built with a deliberate fault: verifies the
/// diagnostics, the on-screen report and (for stack overflow) the guard page.
pub fn run_fault(guest: &mut Guest, shots: &Path, report: &mut Report, kind: &str) -> Result<()> {
    if let Err(error) = guest.wait_for("desktop ready", Duration::from_secs(120)) {
        // Preserve what the failed boot actually displayed. Without this a
        // loader error looks identical to a kernel that never reached serial.
        if let Ok(mut qmp) = Qmp::from_child(&mut guest.child) {
            let ppm = shots.join(format!("fault-{kind}-boot-failure.ppm"));
            let _ = qmp.screendump(&ppm, "ppm");
            let _ = qmp.screendump(&shots.join(format!("fault-{kind}-boot-failure.png")), "png");
            std::thread::sleep(Duration::from_millis(300));
            if let Ok(shot) = Screenshot::load(&ppm) {
                report.check(
                    "failed fault boot preserved its screen for diagnosis",
                    true,
                    format!("{}x{}, {} colours", shot.width, shot.height, shot.distinct_colors()),
                );
            }
            qmp.quit();
        }
        return Err(error);
    }
    guest.wait_for("*** system halted ***", Duration::from_secs(180))?;
    let log = guest.log();
    // (headline expected in the report, text naming the cause, whether a register dump is expected)
    let (name, cause, registers) = match kind {
        "pagefault" => ("Page Fault (#PF)", "null pointer dereference", true),
        "stack-overflow" => ("Double Fault (#DF)", "kernel stack overflow", true),
        "oom" => ("KERNEL PANIC", "memory allocation of", false),
        other => return crate::util::err(format!("unknown fault kind {other}")),
    };
    report.check(&format!("kernel reports: {name}"), log.contains(name), "");
    report.check(&format!("diagnostic names the cause ({cause})"), log.contains(cause), "");
    report.check("backtrace printed", log.contains("Backtrace"), "");
    if registers {
        report.check("register dump printed", log.contains("RIP ") && log.contains("CR2 "), "");
    }
    if kind == "oom" {
        report.check("the allocator logged the failed request", log.contains("heap: allocation of"), "");
    }
    report.check("kernel halted instead of continuing", log.contains("*** system halted ***"), "");

    let mut qmp = Qmp::from_child(&mut guest.child)?;
    std::thread::sleep(Duration::from_millis(500));
    let ppm = shots.join(format!("fault-{kind}.ppm"));
    qmp.screendump(&ppm, "ppm")?;
    qmp.screendump(&shots.join(format!("fault-{kind}.png")), "png")?;
    std::thread::sleep(Duration::from_millis(400));
    let shot = Screenshot::load(&ppm)?;
    report.check(
        "fatal-error screen replaces the desktop (dark red background)",
        shot.pixel(8, 300) == [0x12, 0x0A, 0x0C],
        format!("{:?}", shot.pixel(8, 300)),
    );
    report.check(
        "fatal-error screen has the amber header bar",
        shot.pixel(300, 2) == [0xF5, 0xA5, 0x24],
        format!("{:?}", shot.pixel(300, 2)),
    );
    report.check("fatal-error text is drawn", shot.contains_color(40, 100, 700, 400, [0xE8, 0xE9, 0xEC], 30), "");
    qmp.quit();
    Ok(())
}
