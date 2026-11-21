//! Installation on a nearly full disk, in a booted guest (`cargo xtask diskfull`).
//!
//! The guest gets a disposable 8 MiB data disk that this scenario creates; the
//! persistent development disk is never touched. Packages with deliberately
//! large payloads are installed through the Terminal:
//!
//! 1. an app that fits installs;
//! 2. an upgrade that cannot fit is refused and the installed version keeps
//!    running (launched afterwards, version checked);
//! 3. a new app that cannot fit is refused;
//! 4. space was not leaked by the failures: another app that fits installs;
//! 5. a failed uninstall (unknown id) changes nothing;
//! 6. after a power cycle the registry is still consistent and nothing
//!    incomplete is reported.
//!
//! What this does not prove: the installer checks free space *before* it writes,
//! so these refusals exercise that check on a real disk, not a write that fails
//! half-way (that is covered only by host failure injection), and nothing here
//! claims crash consistency across a power loss during an install.
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout, verify_userspace};
use crate::scenario09::{launch, type_command};
use crate::smoke::{Guest, Report};
use crate::util::{self, Result, err};

const PACKAGES: &str = "/usr/share/packages";
const DISK_MIB: u32 = 8;

/// Deterministic incompressible-looking bytes (xorshift), so a package really
/// occupies this much on the disk.
fn blob(mib: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    (0..mib * 1024 * 1024)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}

fn set_manifest(project: &Path, key: &str, value: &str) -> Result<()> {
    let path = project.join("tapp.manifest");
    let text = std::fs::read_to_string(&path)?;
    let lines: Vec<String> = text
        .lines()
        .map(|l| if l.trim_start().starts_with(&format!("{key} ")) { format!("{key} = {value}") } else { l.to_string() })
        .collect();
    std::fs::write(path, lines.join("\n") + "\n")?;
    Ok(())
}

/// Builds a package of the prefs template with an asset of `mib` MiB.
fn package(dir: &Path, name: &str, id: &str, version: &str, mib: usize, seed: u64) -> Result<Vec<u8>> {
    let project = dir.join(name);
    let _ = std::fs::remove_dir_all(&project);
    crate::sdk::generate_with(name, &project, "prefs")?;
    set_manifest(&project, "id", id)?;
    set_manifest(&project, "version", version)?;
    std::fs::create_dir_all(project.join("assets"))?;
    std::fs::write(project.join("assets/blob.bin"), blob(mib, seed))?;
    let bytes = std::fs::read(crate::sdk::package_project(&project, false)?)?;
    crate::trust::sign(&bytes)
}

pub fn run(release: bool, tcg: bool, memory_mib: u32) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let dir = util::build_dir().join("diskfull-e2e");
    let _ = std::fs::remove_dir_all(&dir);
    let resources = vec![
        (format!("{PACKAGES}/a1.tapp"), package(&dir, "app-a", "org.example.app-a", "0.1.0", 3, 11)?),
        (format!("{PACKAGES}/a2.tapp"), package(&dir, "app-a", "org.example.app-a", "0.2.0", 5, 12)?),
        (format!("{PACKAGES}/huge.tapp"), package(&dir, "app-huge", "org.example.app-huge", "0.1.0", 9, 13)?),
        (format!("{PACKAGES}/b.tapp"), package(&dir, "app-b", "org.example.app-b", "0.1.0", 3, 14)?),
        (format!("{PACKAGES}/c.tapp"), package(&dir, "app-c", "org.example.app-c", "0.1.0", 3, 15)?),
        crate::trust::resource(),
    ];
    // These fixtures are large on purpose and the guest boots with 512 MiB.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let image = crate::build_image_with_resources(release, &[], None, &[], &[], Some("tigeros-diskfull.img"), &resources)?;
    let evidence = util::build_dir().join("validation").join("diskfull");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    // A disposable disk: created here, deleted with the evidence directory.
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, DISK_MIB)?;
    let mut report = Report { rows: Vec::new() };
    let shots = evidence.join("screenshots");
    println!("boot 1: install on a {DISK_MIB} MiB disk until it is nearly full...");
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
        println!("boot 2: the registry after a power cycle...");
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
    if report.failures() > 0 { err("the disk-full scenario failed") } else { Ok(()) }
}

fn boot_driver<'a>(guest: &'a mut Guest, shots: &Path, report: &'a mut Report) -> Result<(Driver<'a>, u32)> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let driver = Driver { guest, qmp, layout, shots: PathBuf::from(shots), report };
    std::thread::sleep(Duration::from_millis(1500));
    Ok((driver, terminal))
}

fn first_boot(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    let (mut d, terminal) = boot_driver(guest, shots, report)?;
    let ok = |d: &mut Driver<'_>, line: &str, label: &str, needle: &str| type_command(d, terminal, line, label, needle);

    ok(
        &mut d,
        &format!("install {PACKAGES}/a1.tapp"),
        "1. an app that fits installs on the small disk",
        "installer: installed org.example.app-a 0.1.0",
    )?;
    d.shot("10-01-installed")?;

    // 2. The upgrade needs more than is free: refused with the real numbers; v1 untouched.
    let mark = d.mark();
    d.type_line(&format!("install {PACKAGES}/a2.tapp"))?;
    d.expect("2. an upgrade that cannot fit is refused", mark, "installer: install of org.example.app-a failed: not enough disk space");
    d.shot("10-02-upgrade-refused")?;
    let line = d.guest.log().get(mark..).unwrap_or("").lines().find(|l| l.contains("not enough disk space")).unwrap_or("").to_string();
    d.report.check(
        "the refusal states the space needed and the space free",
        line.contains("KiB needed") && line.contains("KiB free"),
        line,
    );
    let mark = d.mark();
    ok(&mut d, "apps", "2. the registry still lists exactly the old app, none incomplete", "apps: 1 installed, 0 incomplete")?;
    d.expect("2. and it is still version 0.1.0, not the refused 0.2.0", mark, "terminal: apps: org.example.app-a 0.1.0");
    let (_, _, _) = launch(&mut d, terminal, "org.example.app-a", "app-a WINDOW", "App A", 1)?;
    d.report.check("the previous version still launches after the failed upgrade", true, "");
    d.shot("10-03-old-version-runs")?;
    d.qmp.send_key(&["esc"], 60)?;

    // 3. A new app that cannot fit.
    let mark = d.mark();
    d.type_line(&format!("install {PACKAGES}/huge.tapp"))?;
    d.expect(
        "3. a new app larger than the disk is refused",
        mark,
        "installer: install of org.example.app-huge failed: not enough disk space",
    );
    ok(&mut d, "apps", "3. nothing of the refused app is registered", "apps: 1 installed, 0 incomplete")?;

    // 4. The failures left the space intact: another app of the same size as the first still fits.
    ok(
        &mut d,
        &format!("install {PACKAGES}/b.tapp"),
        "4. after the failures an app that fits still installs (no space was leaked)",
        "installer: installed org.example.app-b 0.1.0",
    )?;
    // ... and the disk really is nearly full now: a third such app is refused (the control).
    let mark = d.mark();
    d.type_line(&format!("install {PACKAGES}/c.tapp"))?;
    d.expect(
        "4. with the disk nearly full the next app is refused (control)",
        mark,
        "installer: install of org.example.app-c failed: not enough disk space",
    );
    ok(&mut d, "apps", "4. two applications are installed, none incomplete", "apps: 2 installed, 0 incomplete")?;

    // 5. A failed uninstall changes nothing.
    let mark = d.mark();
    d.type_line("uninstall org.example.no-such-app")?;
    d.expect("5. uninstalling an unknown id fails with a message", mark, "installer: uninstall of org.example.no-such-app failed");
    ok(&mut d, "apps", "5. the failed uninstall removed nothing", "apps: 2 installed, 0 incomplete")?;

    type_command(&mut d, terminal, "shutdown", "the guest powers off cleanly", "powering off")?;
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while d.guest.child.try_wait()?.is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(300));
    }
    let log = d.guest.log();
    d.report.check("no kernel panic or exception during the run", !log.contains("KERNEL PANIC") && !log.contains("EXCEPTION"), "");
    Ok(())
}

fn second_boot(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    let (mut d, terminal) = boot_driver(guest, shots, report)?;
    type_command(
        &mut d,
        terminal,
        "apps",
        "6. after the reboot both applications are registered and none is incomplete",
        "apps: 2 installed, 0 incomplete",
    )?;
    let log = d.guest.log();
    d.report.check("6. start-up recovery had nothing to clean up (no partial install existed)", !log.contains("cleaned up"), "");
    let (_, _, _) = launch(&mut d, terminal, "org.example.app-a", "app-a WINDOW", "App A", 1)?;
    d.report.check("6. the first application still launches after the reboot", true, "");
    let log = d.guest.log();
    d.report.check("6. and it is still version 0.1.0", log.contains("terminal: apps: org.example.app-a 0.1.0"), "");
    d.shot("10-04-after-reboot")?;
    Ok(())
}
