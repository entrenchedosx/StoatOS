//! Screenshot tour (`cargo xtask shots`): boots the desktop, opens each
//! application and a few overlays, and saves a screenshot after each step.
//! There are no assertions about pixels; the point is to look at the images.
use std::path::Path;
use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout, verify_userspace};
use crate::scenario02::{focus, latest_window};
use crate::smoke::{Guest, Report};
use crate::util::Result;

fn settle() {
    std::thread::sleep(Duration::from_millis(900));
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
    d.shot("s01-terminal")?;

    // Clean desktop: hide everything with Super+D, then bring it back.
    d.key_down("meta_l")?;
    d.key_down("d")?;
    std::thread::sleep(Duration::from_millis(80));
    d.key_up("d")?;
    d.key_up("meta_l")?;
    settle();
    d.shot("s02-clean-desktop")?;
    d.key_down("meta_l")?;
    d.key_down("d")?;
    std::thread::sleep(Duration::from_millis(80));
    d.key_up("d")?;
    d.key_up("meta_l")?;
    settle();

    for (command, window, name) in [
        ("open files", "Files", "s03-files"),
        ("open notes /home/stoat/scratch.txt", "Notes", "s04-notes"),
        ("open settings", "Settings", "s05-settings"),
        ("open processes", "Processes", "s06-processes"),
        ("open about", "System Information", "s07-about"),
    ] {
        focus(&mut d, terminal)?;
        let mark = d.mark();
        d.type_line(command)?;
        d.expect(&format!("{window} opens"), mark, "gui: attached");
        settle();
        d.shot(name)?;
        let _ = latest_window(&d.guest.log(), window);
    }

    let settings = latest_window(&d.guest.log(), "Settings").ok_or("Settings window missing")?;
    focus(&mut d, settings)?;
    d.qmp.send_key(&["tab"], 50)?;
    let mark = d.mark();
    d.qmp.send_key(&["spc"], 50)?;
    d.expect("Light appearance applied", mark, "mode light");
    settle();
    d.shot("s13-light-appearance")?;
    let mark = d.mark();
    d.qmp.send_key(&["spc"], 50)?;
    d.expect("Dark appearance restored", mark, "mode dark");
    settle();
    // Everything overlapping now (cascaded windows).
    d.shot("s08-overlapping")?;

    // Launcher.
    d.key_down("meta_l")?;
    std::thread::sleep(Duration::from_millis(60));
    d.key_up("meta_l")?;
    settle();
    d.shot("s09-launcher")?;
    d.qmp.send_key(&["esc"], 40)?;
    settle();

    // Desktop context menu: hide the windows first so the right-click lands on
    // the desktop itself.
    d.key_down("meta_l")?;
    d.key_down("d")?;
    std::thread::sleep(Duration::from_millis(80));
    d.key_up("d")?;
    d.key_up("meta_l")?;
    settle();
    d.right_click_at((760, 380))?;
    settle();
    d.shot("s10-context-menu")?;
    d.qmp.send_key(&["esc"], 40)?;
    settle();
    d.key_down("meta_l")?;
    d.key_down("d")?;
    std::thread::sleep(Duration::from_millis(80));
    d.key_up("d")?;
    d.key_up("meta_l")?;
    settle();

    // Notification: a background program finishing raises one.
    focus(&mut d, terminal)?;
    d.type_line("c-sleeper 1200")?;
    d.qmp.send_key(&["ctrl", "alt", "t"], 40)?;
    std::thread::sleep(Duration::from_millis(5000));
    d.shot("s11-notification")?;

    // Tooltip over the dock launcher.
    d.goto(d.layout.launcher_button)?;
    std::thread::sleep(Duration::from_millis(1500));
    d.shot("s12-tooltip")?;
    // Drag smoothness: move the Files window around while the compositor
    // reports its per-second composition cost in the guest log.
    let files = latest_window(&d.guest.log(), "Files").ok_or("Files window missing")?;
    focus(&mut d, files)?;
    let mark = d.mark();
    for _ in 0..3 {
        let from = d.title_point(files)?;
        d.drag(from, (260, 40))?;
        let from = d.title_point(files)?;
        d.drag(from, (-260, -40))?;
    }
    std::thread::sleep(Duration::from_millis(2500));
    let log = d.guest.log();
    let stats: Vec<&str> = log.get(mark..).unwrap_or("").lines().filter(|l| l.contains("desktop: compose:")).collect();
    d.report.check("compose statistics logged during the drags", !stats.is_empty(), stats.join(" | "));
    for (command, window, name) in [("open browser", "Browser", "s14-browser"), ("open apps", "Apps", "s15-apps")] {
        focus(&mut d, terminal)?;
        let mark = d.mark();
        d.type_line(command)?;
        d.expect(&format!("{window} opens"), mark, "gui: attached");
        settle();
        d.shot(name)?;
        // The guest limits simultaneous windows. Close Browser before opening
        // Apps so a screenshot can never silently record an earlier window.
        if window == "Browser" {
            d.qmp.send_key(&["alt", "f4"], 50)?;
            settle();
        }
    }

    // Free the windows opened for the early tour. The guest caps concurrent
    // windows and client surfaces, and a full desktop makes the next app fail
    // window creation instead of appearing.
    for window in ["Apps", "Files", "Notes", "Processes", "System Information"] {
        if let Some(target) = latest_window(&d.guest.log(), window) {
            focus(&mut d, target)?;
            d.qmp.send_key(&["alt", "f4"], 50)?;
            settle();
        }
    }
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line("install stoatcode")?;
    d.expect("Code package installed", mark, "installed stoatcode");
    settle();

    // Documents and tools that need a real file argument. Each is captured in
    // dark mode, then closed before the next app so the window limit and the
    // cascade never hide the app under test.
    let dark_apps = [
        ("open calculator", "Calculator", "s16-calculator"),
        ("open help", "Help", "s17-help"),
        ("open code", "Code", "s18-code"),
        ("image /home/stoat/Documents/pictures/alpha.png", "alpha.png", "s19-image"),
        ("open pdf /home/stoat/Documents/pdfs/stoat.pdf", "stoat.pdf", "s20-pdf"),
        ("open stoatsheet /home/stoat/sheet-keep.csv", "StoatSheet", "s21-sheet"),
        ("archive /home/stoat/Documents/arc-fixtures/ux-archive.zip", "Archive", "s22-archive"),
    ];
    for (command, window, name) in dark_apps {
        focus(&mut d, terminal)?;
        settle();
        let mark = d.mark();
        d.type_line(command)?;
        d.expect(&format!("{window} opens"), mark, "gui: attached");
        settle();
        d.shot(name)?;
        d.qmp.send_key(&["alt", "f4"], 50)?;
        settle();
    }

    // One light pass over every first-party application. The Settings window
    // keeps keyboard focus on the appearance toggle after the earlier switch,
    // so Space alone applies light mode again.
    let settings = latest_window(&d.guest.log(), "Settings").ok_or("Settings window missing")?;
    focus(&mut d, settings)?;
    let mark = d.mark();
    d.qmp.send_key(&["spc"], 50)?;
    d.expect("Light appearance applied", mark, "mode light");
    settle();
    d.shot("s23-settings-light")?;

    let light_apps = [
        ("open files", "Files", "s24-files-light"),
        ("open notes /home/stoat/scratch.txt", "Notes", "s25-notes-light"),
        ("open processes", "Processes", "s26-processes-light"),
        ("open about", "System Information", "s27-about-light"),
        ("open calculator", "Calculator", "s28-calculator-light"),
        ("open help", "Help", "s29-help-light"),
        ("open code", "Code", "s30-code-light"),
        ("image /home/stoat/Documents/pictures/alpha.png", "alpha.png", "s31-image-light"),
        ("open pdf /home/stoat/Documents/pdfs/stoat.pdf", "stoat.pdf", "s32-pdf-light"),
        ("open stoatsheet /home/stoat/sheet-keep.csv", "StoatSheet", "s33-sheet-light"),
        ("archive /home/stoat/Documents/arc-fixtures/ux-archive.zip", "Archive", "s34-archive-light"),
        ("open browser", "Browser", "s35-browser-light"),
        ("open apps", "Apps", "s36-apps-light"),
    ];
    for (command, window, name) in light_apps {
        focus(&mut d, terminal)?;
        settle();
        let mark = d.mark();
        d.type_line(command)?;
        d.expect(&format!("{window} opens"), mark, "gui: attached");
        settle();
        d.shot(name)?;
        d.qmp.send_key(&["alt", "f4"], 50)?;
        settle();
    }
    d.qmp.quit();
    Ok(())
}
