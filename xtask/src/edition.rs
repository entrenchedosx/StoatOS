//! `cargo xtask security-edition`: prove the installable TigerOS Security edition.
//!
//! 1. Build the live installer, the Desktop installed image and the Security
//!    installed image (same kernel, same desktop, different provisioned package
//!    set and `/etc/edition`).
//! 2. Boot the live medium against a brand-new, zero-filled SATA target, open
//!    Tiger Installer through the launcher, choose the Security edition, install,
//!    and confirm the written disk is byte-identical to the Security image.
//! 3. Boot that disk alone (no installer medium). Its first boot installs the
//!    signed ENT and YARA packages through TigerPKG, then both tools run on
//!    controlled files.
//! 4. Reboot: the tools are still installed and still run. Uninstall one and
//!    reboot again: it is not resurrected by provisioning.
//! 5. Boot the Desktop image and confirm the Security tools are absent.
//!
//! All disks are new files under `build/validation`; no host device is used.

use std::path::Path;
use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::{find_window, parse_layout};
use crate::scenario02::focus;
use crate::smoke::{Guest, Report};
use crate::util::{self, Result};

const YARA: &str = "/home/tiger/Applications/org.tigeros.yara";
const ENT: &str = "/home/tiger/Applications/org.tigeros.ent/bin/ent";

pub fn command(opts: &crate::Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    println!("building the installer medium, Desktop image and Security image...");
    let (installer, desktop, security) = crate::build_installer_images_full(opts.release, &[], None, true, opts.package_key.as_deref())?;
    let security = security.ok_or("the Security install image was not built")?;
    let evidence = util::build_dir().join("validation").join("security-edition");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let shots = evidence.join("screenshots");
    let mut report = Report { rows: Vec::new() };
    let memory_mib = opts.memory_mib.unwrap_or(1024);
    let tcg = opts.tcg;

    // ---- 1. graphical install of the Security edition --------------------
    let security_bytes = std::fs::read(&security)?;
    let target = evidence.join("install-target.img");
    let file = std::fs::File::create(&target)?;
    file.set_len(security_bytes.len() as u64)?;
    drop(file);
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    println!("boot 1: graphical installer, Security edition...");
    if let Err(error) = live_install(&installer, &data, &target, &shots, memory_mib, tcg, &mut report) {
        report.check("the graphical installer completed the Security install", false, error.to_string());
    } else {
        let written = std::fs::read(&target)?;
        report.check(
            "the installed disk is byte-identical to the Security image",
            written == security_bytes,
            format!("{} bytes", written.len()),
        );
        if written != security_bytes {
            return finish(&report, &evidence);
        }
        println!("boot 2: installed Security edition, installer medium removed...");
        let boot = |data: &Path, name: &str, phase: u8, report: &mut Report| -> Result<()> {
            let mut guest = crate::smoke::boot_guest(security.clone(), data.to_path_buf(), evidence.join(name), memory_mib, tcg, false)?;
            let outcome = security_session(&mut guest, &shots, report, phase);
            if let Err(error) = &outcome {
                report.check("the installed Security system reached its desktop", false, error.to_string());
            }
            if outcome.is_ok() {
                let _ = guest.child.wait();
            } else {
                let _ = guest.child.kill();
            }
            Ok(())
        };
        if boot(&data, "serial-security-first.log", 0, &mut report).is_ok() {
            // boot 3 uses the same persistent data disk: the tool must survive.
            boot(&data, "serial-security-second.log", 1, &mut report)?;
            // boot 4 must not resurrect the tool that was uninstalled.
            boot(&data, "serial-security-third.log", 2, &mut report)?;
        }
    }

    // ---- 5. Desktop must not contain the Security collection -------------
    let desktop_data = evidence.join("desktop-data.img");
    crate::image::ensure_data_image_mib(&desktop_data, 128)?;
    println!("boot 5: Desktop edition control...");
    let mut guest = crate::smoke::boot_guest(desktop, desktop_data, evidence.join("serial-desktop.log"), memory_mib, tcg, false)?;
    if let Err(error) = desktop_control(&mut guest, &shots, &mut report) {
        report.check("the Desktop edition reached its desktop", false, error.to_string());
    }
    let _ = guest.child.kill();
    finish(&report, &evidence)
}

fn live_install(installer: &Path, data: &Path, target: &Path, shots: &Path, memory_mib: u32, tcg: bool, report: &mut Report) -> Result<()> {
    let serial = shots.parent().unwrap_or(Path::new(".")).join("installer-security.log");
    let mut guest = crate::smoke::boot_guest_with_sata(
        installer.to_path_buf(),
        data.to_path_buf(),
        target.to_path_buf(),
        serial,
        memory_mib,
        tcg,
        true,
    )?;
    let mut qmp = Qmp::from_child(&mut guest.child)?;
    let outcome = (|| -> Result<()> {
        guest.wait_for("desktop ready", Duration::from_secs(240))?;
        let mark = guest.log().len();
        qmp.send_key(&["meta_l"], 30)?;
        qmp.type_text("installer")?;
        guest.wait_after(mark, "launcher search \"installer\" matches=1", Duration::from_secs(30))?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: page welcome", Duration::from_secs(60))?;
        for page in ["locale", "hardware", "edition"] {
            qmp.send_key(&["ret"], 30)?;
            guest.wait_after(mark, &format!("installer: page {page}"), Duration::from_secs(20))?;
        }
        // The edition page is the second card; Right selects Security.
        qmp.send_key(&["right"], 30)?;
        guest.wait_after(mark, "installer: edition selected TigerOS Security", Duration::from_secs(20))?;
        report.check("the installer selected the Security edition", true, "");
        qmp.screendump(&shots.join("installer-security-edition.png"), "png")?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: page target", Duration::from_secs(20))?;
        let log = guest.log();
        let target_line = log.lines().rev().find(|line| line.contains("installer: target sectors=")).unwrap_or("");
        report.check(
            "the installer found the blank writable target",
            target_line.contains("blank=true") && target_line.contains("writable=true"),
            target_line.to_string(),
        );
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: page confirm", Duration::from_secs(10))?;
        qmp.send_key(&["spc"], 30)?;
        guest.wait_after(mark, "installer: confirmation armed=true", Duration::from_secs(10))?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: install started", Duration::from_secs(20))?;
        guest.wait_after(mark, "installer: write complete", Duration::from_secs(300))?;
        guest.wait_after(mark, "installer: verify complete", Duration::from_secs(300))?;
        guest.wait_after(mark, "installer: installed ", Duration::from_secs(60))?;
        report.check("the installer verified every sector of the Security image", true, "");
        qmp.screendump(&shots.join("installer-security-done.png"), "png")?;
        Ok(())
    })();
    let log = guest.log();
    qmp.quit();
    let _ = guest.child.wait();
    drop(guest);
    if let Err(error) = &outcome {
        for line in log.lines().rev().take(30).collect::<Vec<_>>().into_iter().rev() {
            println!("{line}");
        }
        return Err(format!("{error}").into());
    }
    Ok(())
}

fn type_command(d: &mut crate::scenario::Driver<'_>, terminal: u32, line: &str, label: &str, expected: &str) -> Result<bool> {
    focus(d, terminal)?;
    let mark = d.mark();
    d.type_line(line)?;
    Ok(d.expect(label, mark, expected))
}

/// One boot of the installed Security edition. The first call provisions (the
/// marker is absent); later calls must not.
fn security_session(guest: &mut Guest, shots: &Path, report: &mut Report, phase: u8) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(240))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    if phase == 0 {
        report.check("first boot provisioned the signed ENT package", log.contains("provision: installed org.tigeros.ent"), "");
        report.check("first boot provisioned the signed YARA package", log.contains("provision: installed org.tigeros.yara"), "");
        report.check(
            "first boot recorded the provisioning result and wrote its marker",
            log.contains("Security edition provisioning finished: 2 installed, 0 refused"),
            "",
        );
    } else {
        report.check(
            "a later boot did not run provisioning again",
            log.contains("Security edition already provisioned; nothing to do"),
            "",
        );
    }
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = crate::scenario::Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    std::thread::sleep(Duration::from_millis(1500));

    if phase == 0 {
        type_command(&mut d, terminal, "apps", "both security tools are installed on first boot", "apps: 2 installed, 0 incomplete")?;
        let log = d.guest.log();
        d.report.check(
            "the provisioning marker was written",
            log.contains("provision: first-boot marker written to /home/tiger/.security-provisioned")
                && !log.contains("could not write /home/tiger/.security-provisioned"),
            "",
        );
        // Open the Security Tools window through the real launcher and let it
        // read the actual registry; the window logs what it found.
        let mark = d.mark();
        d.qmp.send_key(&["meta_l"], 30)?;
        d.qmp.type_text("security")?;
        let _ = d.expect("the launcher finds Tiger Security Tools", mark, "launcher search \"security\" matches=1");
        d.qmp.send_key(&["ret"], 30)?;
        let _ = d.expect(
            "Tiger Security Tools lists the two installed tools from the registry",
            mark,
            "security-tools: registry: 2 installed of 2 known, 0 incomplete",
        );
        d.qmp.send_key(&["ret"], 30)?;
        let _ = d.expect(
            "Tiger Security Tools starts an installed tool through the native spawn path",
            mark,
            "security-tools: launched org.tigeros.",
        );
        type_command(
            &mut d,
            terminal,
            &format!("run {ENT} {YARA}/share/example.bin"),
            "the preinstalled ENT runs on a controlled file",
            "Entropy = ",
        )?;
        type_command(
            &mut d,
            terminal,
            &format!("run {YARA}/bin/yara {YARA}/share/example.yar {YARA}/share/example.bin"),
            "the preinstalled YARA compiles rules and matches the fixture",
            "tiger_demo",
        )?;
        type_command(
            &mut d,
            terminal,
            "uninstall org.tigeros.yara",
            "a preinstalled tool can be removed with TigerPKG",
            "uninstalled org.tigeros.yara",
        )?;
        type_command(&mut d, terminal, "apps", "the uninstall is reflected in the registry", "apps: 1 installed, 0 incomplete")?;
    } else if phase == 1 {
        type_command(&mut d, terminal, "apps", "the remaining tool is still installed after a reboot", "apps: 1 installed, 0 incomplete")?;
        type_command(
            &mut d,
            terminal,
            &format!("run {ENT} /bin/tiger-status.elf"),
            "the installed ENT still runs after a reboot",
            "Entropy = ",
        )?;
        type_command(
            &mut d,
            terminal,
            "uninstall org.tigeros.ent",
            "the last preinstalled tool uninstalls cleanly",
            "uninstalled org.tigeros.ent",
        )?;
        type_command(&mut d, terminal, "apps", "the registry is empty", "apps: 0 installed, 0 incomplete")?;
    } else {
        type_command(
            &mut d,
            terminal,
            "apps",
            "an uninstalled preinstalled tool is not resurrected on the next boot",
            "apps: 0 installed, 0 incomplete",
        )?;
        let log = d.guest.log();
        d.report.check(
            "the marker still records the one-time provisioning pass",
            !log.contains("provision: installed"),
            "no package was reinstalled on this boot",
        );
    }
    type_command(&mut d, terminal, "shutdown", "the guest powers off cleanly", "powering off")?;
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while d.guest.child.try_wait()?.is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(300));
    }
    let log = d.guest.log();
    d.report.check(
        "no kernel panic or exception during the Security session",
        !log.contains("KERNEL PANIC") && !log.contains("EXCEPTION"),
        "",
    );
    Ok(())
}

fn desktop_control(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(240))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = crate::scenario::Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    std::thread::sleep(Duration::from_millis(1500));
    type_command(&mut d, terminal, "apps", "the Desktop edition has no preinstalled applications", "apps: 0 installed, 0 incomplete")?;
    type_command(&mut d, terminal, "cat /etc/edition", "the Desktop edition carries no Security edition marker", "no such file")?;
    type_command(&mut d, terminal, "shutdown", "the Desktop guest powers off cleanly", "powering off")?;
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while d.guest.child.try_wait()?.is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(300));
    }
    Ok(())
}

fn finish(report: &Report, evidence: &Path) -> Result<()> {
    let mut text = format!("TigerOS Security edition acceptance: {} checks, {} failed\n", report.rows.len(), report.failures());
    for (name, ok, detail) in &report.rows {
        text.push_str(&format!("[{}] {name} {detail}\n", if *ok { "PASS" } else { "FAIL" }));
    }
    let _ = std::fs::write(evidence.join("results.txt"), text);
    println!("\n{} checks, {} failed", report.rows.len(), report.failures());
    println!("security edition evidence: {}", evidence.display());
    if report.failures() > 0 { util::err("the Security edition acceptance failed") } else { Ok(()) }
}
