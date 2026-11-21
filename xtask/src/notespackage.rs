//! `cargo xtask notes-package`: install the shaped-Notes `.tapp` in a guest.
//!
//! Phase 29 built and structurally validated the package but never installed
//! it. This harness closes that gap with the system's own application platform:
//! the package is placed in the image's read-only package folder, the Terminal's
//! `install` command installs it through `tiger_pkg`, `launch` starts the
//! installed executable, the shaped engine loads the fonts from the package's
//! own `share/` directory, the document is edited and saved back into that
//! directory, the application is closed and started again (the reopened file
//! must have the saved length), and finally it is uninstalled.
//!
//! Every judgement comes from the guest's serial log and from real QEMU
//! framebuffer captures; nothing is asserted on the host on the guest's behalf.

use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout, verify_userspace};
use crate::scenario02::focus;
use crate::smoke::Report;
use crate::util::{self, Result, err};

const PACKAGES: &str = "/usr/share/packages";
const ID: &str = "tiger.notes.text";
const VERSION: &str = "1.0.0";
const INSTALLED: &str = "/home/tiger/Applications/tiger.notes.text";

fn type_command(d: &mut Driver<'_>, terminal: u32, line: &str, label: &str, expected: &str) -> Result<bool> {
    focus(d, terminal)?;
    let mark = d.mark();
    d.type_line(line)?;
    Ok(d.expect(label, mark, expected))
}

/// Byte length the guest reported in a `notes: saved <path> (<n> bytes)` line
/// or `notes: opened <path> (<n> bytes)` line.
fn notes_bytes(log: &str, verb: &str) -> Option<usize> {
    log.lines().rev().find_map(|line| {
        let rest = line.split(&format!("notes: {verb} {INSTALLED}/share/typography.txt (")).nth(1)?;
        rest.split(" bytes").next()?.parse().ok()
    })
}

pub fn run(release: bool, tcg: bool, memory_mib: u32) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let package = crate::textnotes::build_package(release)?;
    let bytes = crate::trust::sign(&std::fs::read(&package)?)?;
    let tapp = format!("{PACKAGES}/{ID}-{VERSION}.tapp");
    println!("package: {} ({} KiB, signed)", package.display(), bytes.len() / 1024);
    let resources = vec![(tapp.clone(), bytes), crate::trust::resource()];

    // A validation fixture at 1 GiB, like the typography and Notes fixtures:
    // the shaped libraries are deliberately absent from the 128 MiB product
    // image, and here they travel inside the package instead of the initramfs.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let image = crate::build_image_with_resources(release, &[], None, &[], &[], Some("tigeros-notes-package.img"), &resources)?;

    let evidence = util::build_dir().join("notes-package");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    let serial = evidence.join("serial.log");
    let mut report = Report { rows: Vec::new() };

    println!("booting TigerOS at {memory_mib} MiB: install, launch, edit, restart, uninstall...");
    let mut guest = crate::smoke::boot_guest(image, data, serial.clone(), memory_mib, tcg, true)?;
    let outcome = scenario(&mut guest, &evidence.join("screenshots"), &mut report);

    if let Err(error) = &outcome {
        report.check("the package acceptance run completed", false, error.to_string());
    }
    let log = guest.log();
    let _ = std::fs::write(evidence.join("serial.log"), &log);
    let _ = guest.child.kill();
    let _ = guest.child.wait();

    println!("\n{} checks, {} failed", report.rows.len(), report.failures());
    println!("evidence: {}", evidence.display());
    if report.failures() > 0 {
        return err("the shaped-Notes package acceptance failed");
    }
    outcome
}

fn scenario(guest: &mut crate::smoke::Guest, shots: &std::path::Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(180))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("the startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    std::thread::sleep(Duration::from_millis(1500));

    // 1. The package is installed by the Terminal's ordinary command.
    type_command(
        &mut d,
        terminal,
        &format!("install {PACKAGES}/{ID}-{VERSION}.tapp"),
        "the package manager installs the shaped-Notes package",
        &format!("installer: installed {ID} {VERSION}"),
    )?;
    type_command(&mut d, terminal, "apps", "the installed application is registered", "apps: 1 installed, 0 incomplete")?;

    // 2. Launch it through the normal application path and check that the
    //    shaped engine came from the package's own files.
    let desktop = d.shot("p01-before-launch")?;
    let mark = d.mark();
    d.type_line(&format!("launch {ID}"))?;
    d.expect("the installed application starts", mark, "wm: open window");
    d.expect("Tiger Notes opens the packaged document", mark, &format!("notes: opened {INSTALLED}/share/typography.txt"));
    d.expect("the shaped engine loads the package's own font faces", mark, "notes: shaped text engine: FreeType");
    d.expect("the document is laid out with Unicode bidi", mark, "notes: bidi row: base=1");
    std::thread::sleep(Duration::from_millis(800));
    let notes = d.shot("p02-installed-notes")?;
    let changed = desktop.diff_pixels(&notes);
    d.report.check("the shaped Notes window is drawn on the real framebuffer", changed > 50_000, format!("{changed} pixels changed"));
    let notes_window = crate::scenario02::latest_window(&d.guest.log(), "Tiger Notes").ok_or("no Tiger Notes window")?;

    // 3. Editing: the caret is placed with a click, the typed text is shaped,
    //    undo/redo go through the document history, and Ctrl+S writes the file
    //    back into the installed package's share directory.
    focus(&mut d, notes_window)?;
    let (nx, ny, nw, _) = d.frame(notes_window)?;
    d.click_at((nx + nw / 2, ny + d.layout.title_h + 200))?;
    std::thread::sleep(Duration::from_millis(300));
    let mark = d.mark();
    d.qmp.type_text("TIGER ")?;
    d.qmp.send_key(&["ctrl", "z"], 40)?;
    d.expect("the installed editor undoes an edit", mark, "notes: undo:");
    d.qmp.send_key(&["ctrl", "y"], 40)?;
    d.expect("the installed editor redoes an edit", mark, "notes: redo:");
    d.qmp.send_key(&["ctrl", "s"], 40)?;
    d.expect("the document is saved inside the installed package", mark, &format!("notes: saved {INSTALLED}/share/typography.txt ("));
    let saved = notes_bytes(&d.guest.log(), "saved").ok_or("the save line did not report a byte length")?;
    d.report.check("the saved document has content", saved > 100, format!("{saved} bytes"));
    d.shot("p03-edited-and-saved")?;

    // 4. Close the application; the window must be gone from the desktop.
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 40)?;
    d.expect("the application closes on request", mark, &format!("wm: close window {notes_window}"));
    std::thread::sleep(Duration::from_millis(800));

    // 5. Start it again: the reopened file must be the one that was saved.
    let mark = d.mark();
    d.type_line(&format!("launch {ID}"))?;
    d.expect("the application starts again", mark, "wm: open window");
    d.expect("the reopened document is the saved package file", mark, &format!("notes: opened {INSTALLED}/share/typography.txt"));
    let reopened = notes_bytes(&d.guest.log(), "opened").ok_or("the reopen line did not report a byte length")?;
    d.report.check("a restart sees the data saved before it", reopened == saved, format!("saved {saved} bytes, reopened {reopened}"));
    std::thread::sleep(Duration::from_millis(600));
    d.shot("p04-restarted")?;
    let second = crate::scenario02::latest_window(&d.guest.log(), "Tiger Notes").ok_or("the restarted application has no window")?;
    focus(&mut d, second)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 40)?;
    d.expect("the restarted application closes", mark, &format!("wm: close window {second}"));
    std::thread::sleep(Duration::from_millis(500));

    // 6. Uninstall removes the application from the registry.
    focus(&mut d, terminal)?;
    let mark = d.mark();
    d.type_line(&format!("uninstall {ID}"))?;
    d.expect("the package manager uninstalls the application", mark, &format!("installer: uninstalled {ID}"));
    type_command(&mut d, terminal, "apps", "the application is gone from the registry", "apps: 0 installed, 0 incomplete")?;
    Ok(())
}
