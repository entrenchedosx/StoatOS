//! `cargo xtask app-store`: the optional desktop applications ship as signed
//! packages on the data volume, not in the boot image.
//!
//! The gate is the acceptance test for that composition. It builds the shipped
//! product image, checks that the initramfs really does not contain Browser,
//! Help, Calculator or About, and then boots a brand-new data volume created by
//! the same provisioning step `cargo xtask run` uses. The guest has to:
//!
//! 1. install the data volume's packages through the ordinary StoatPKG pass
//!    before the desktop appears,
//! 2. open them through the ordinary launcher path, with no `/bin` copy,
//! 3. open them again after a full restart, without reinstalling,
//! 4. upgrade one from a newer package with `install --update`,
//! 5. uninstall it, and fail to open it with the package name,
//! 6. stay uninstalled after another restart while the other app still works.
//!
//! Nothing is rebuilt between boots: the image and the disk are byte-identical
//! inputs to every boot, which is what proves the applications live outside the
//! kernel and initramfs.

use std::path::Path;
use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout};
use crate::scenario02::focus;
use crate::smoke::{Guest, Report};
use crate::util::{self, Result};

/// The applications the guest must install, open and manage. Browser is the
/// largest executable formerly in the boot image; Help and Calculator prove
/// that the same package path covers the smaller optional set.
const BROWSER: &str = "stoat-browser";
const HELP: &str = "stoat-help";
const CALCULATOR: &str = "stoat-calculator";
/// The newer version the update step installs.
const UPDATE_VERSION: &str = "1.0.1";

fn app(id: &str) -> &'static crate::desktoppkgs::App {
    crate::desktoppkgs::APPS.iter().find(|app| app.id == id).expect("a known optional application")
}

fn boot(image: &Path, data: &Path, serial: &Path, memory_mib: u32, tcg: bool) -> Result<Guest> {
    crate::smoke::boot_guest(image.to_path_buf(), data.to_path_buf(), serial.to_path_buf(), memory_mib, tcg, false)
}

pub fn run(opts: &crate::Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let memory_mib = opts.memory_mib.unwrap_or(512);

    // The shipped composition is the one users get: the optional set is absent
    // by construction, not by an extra flag this gate passes.
    crate::set_image_profile(crate::ImageProfile::Product);
    let image = crate::build_image_with_resources(opts.release, &[], None, &[], &[], Some("stoatos-desktop-apps.img"), &[])?;
    let initramfs = std::fs::read(util::build_dir().join("initramfs.tar"))?;
    let initramfs_kib = initramfs.len() / 1024;

    let mut report = Report { rows: Vec::new() };
    for optional in crate::desktoppkgs::APPS {
        let marker = format!("/bin/{}.elf", optional.binary);
        let present = initramfs.windows(marker.len()).any(|window| window == marker.as_bytes());
        report.check(
            &format!("the shipped initramfs does not contain /bin/{}.elf", optional.binary),
            !present,
            format!("{initramfs_kib} KiB initramfs"),
        );
    }

    let packages = crate::desktoppkgs::packages(opts.release, crate::desktoppkgs::VERSION)?;
    let update = crate::desktoppkgs::package(app(HELP), opts.release, "1.0.1")?;
    let total: usize = packages.iter().map(|package| package.bytes.len()).sum();
    println!(
        "shipped initramfs: {initramfs_kib} KiB; optional packages on the data volume: {} KiB across {} packages",
        total / 1024,
        packages.len()
    );

    let evidence = util::build_dir().join("validation").join("app-store");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    // The same creation path every boot uses, plus the newer package a user
    // would have downloaded and put in Downloads.
    crate::image::create_data_volume(&data, 128, &[(format!("updates/{}", update.file), update.bytes.clone())])?;

    println!("boot 1: a fresh volume provisions and opens {} and {}...", app(HELP).name, app(CALCULATOR).name);
    if let Err(error) = first_boot(&image, &data, &evidence, memory_mib, opts.tcg, &mut report) {
        report.check("boot 1 scenario completed", false, error.to_string());
        return finish(&report, &evidence, "the fresh volume did not provision the optional applications");
    }

    println!("boot 2: they persist, {} updates, {} uninstalls...", app(HELP).name, app(HELP).name);
    if let Err(error) = second_boot(&image, &data, &evidence, memory_mib, opts.tcg, &mut report) {
        report.check("boot 2 scenario completed", false, error.to_string());
        return finish(&report, &evidence, "the managed application did not survive its second boot");
    }

    println!("boot 3: the uninstall sticks and the other application still works...");
    if let Err(error) = third_boot(&image, &data, &evidence, memory_mib, opts.tcg, &mut report) {
        report.check("boot 3 scenario completed", false, error.to_string());
    }
    finish(&report, &evidence, "the uninstalled application came back or the other one broke")
}

fn driver<'a>(guest: &'a mut Guest, evidence: &Path, report: &'a mut Report) -> Result<Driver<'a>> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    if find_window(&log, "Terminal").is_none() {
        return Err("the startup Terminal window is missing".into());
    }
    let qmp = Qmp::from_child(&mut guest.child)?;
    Ok(Driver { guest, qmp, layout, shots: evidence.join("screenshots"), report })
}

fn terminal(d: &mut Driver) -> Result<u32> {
    let terminal = find_window(&d.guest.log(), "Terminal").ok_or("Terminal window id missing")?;
    focus(d, terminal)?;
    Ok(terminal)
}

fn open_and_check(d: &mut Driver, id: &str, shot: &str) -> Result<()> {
    let app = app(id);
    let mark = d.mark();
    d.type_line(&format!("open {}", app.binary.strip_prefix("stoat-").expect("stoat- prefix")))?;
    d.expect(
        &format!("{} starts through the launcher path with no /bin copy", app.name),
        mark,
        &format!("launched {} as isolated pid=", app.binary),
    );
    d.expect(&format!("the kernel records {} as an installed application", app.name), mark, &format!("launched installed app {}", app.id));
    d.expect(&format!("{} attaches its window", app.name), mark, "wm: open window ");
    let log = d.guest.log();
    match latest_window(&log, app.name) {
        Some(window) => d.report.check(&format!("{} paints window {window}", app.name), true, String::new()),
        None => d.report.check(&format!("{} has a window", app.name), false, String::new()),
    }
    d.shot(shot)?;
    Ok(())
}

fn first_boot(image: &Path, data: &Path, evidence: &Path, memory_mib: u32, tcg: bool, report: &mut Report) -> Result<()> {
    let mut guest = boot(image, data, &evidence.join("serial1.log"), memory_mib, tcg)?;
    let result = (|| -> Result<()> {
        let mut d = driver(&mut guest, evidence, report)?;
        let mark = 0;
        d.expect(
            "the fresh volume installs Help through StoatPKG",
            mark,
            &format!("provision: installed {} {} ", app(HELP).id, crate::desktoppkgs::VERSION),
        );
        d.expect(
            "the fresh volume installs Calculator through StoatPKG",
            mark,
            &format!("provision: installed {} {} ", app(CALCULATOR).id, crate::desktoppkgs::VERSION),
        );
        d.expect(
            "the fresh volume installs Browser through StoatPKG",
            mark,
            &format!("provision: installed {} {} ", app(BROWSER).id, crate::desktoppkgs::VERSION),
        );
        d.expect(
            "every staged package is accounted for",
            mark,
            &format!(
                "provision: desktop applications provisioning finished: {} installed, 0 refused",
                crate::desktoppkgs::APPS.len()
            ),
        );
        terminal(&mut d)?;
        open_and_check(&mut d, BROWSER, "01-browser")?;
        terminal(&mut d)?;
        open_and_check(&mut d, HELP, "02-help")?;
        terminal(&mut d)?;
        open_and_check(&mut d, CALCULATOR, "03-calculator")?;
        Ok(())
    })();
    let log = guest.log();
    let _ = std::fs::write(evidence.join("serial1.log"), &log);
    let _ = guest.child.kill();
    let _ = guest.child.wait();
    result
}

fn second_boot(image: &Path, data: &Path, evidence: &Path, memory_mib: u32, tcg: bool, report: &mut Report) -> Result<()> {
    let mut guest = boot(image, data, &evidence.join("serial2.log"), memory_mib, tcg)?;
    let result = (|| -> Result<()> {
        let mut d = driver(&mut guest, evidence, report)?;
        let mark = 0;
        d.expect("the volume is not provisioned twice", mark, "provision: desktop applications already provisioned; nothing to do");
        terminal(&mut d)?;
        open_and_check(&mut d, BROWSER, "04-browser-after-restart")?;
        terminal(&mut d)?;
        open_and_check(&mut d, HELP, "05-help-after-restart")?;
        terminal(&mut d)?;
        open_and_check(&mut d, CALCULATOR, "06-calculator-after-restart")?;

        // Upgrade through the ordinary command from a downloaded package.
        terminal(&mut d)?;
        let mark = d.mark();
        d.type_line(&format!("install /home/.stoatos/updates/{HELP}-{UPDATE_VERSION}.sapp --update"))?;
        d.expect("Help upgrades to the newer package", mark, "installer: installed stoat-help 1.0.1");
        d.shot("07-help-updated")?;

        // Removal must take the launcher's ability to start it with it.
        terminal(&mut d)?;
        let mark = d.mark();
        d.type_line(&format!("uninstall {}", app(HELP).id))?;
        d.expect("Help uninstalls", mark, &format!("installer: uninstalled {} ", app(HELP).id));
        let mark = d.mark();
        d.type_line("open help")?;
        d.expect(
            "opening it again names the package instead of a missing file",
            mark,
            "cannot launch Help: Help isn't installed. Install the Help package from Apps.",
        );
        d.shot("08-help-removed")?;
        Ok(())
    })();
    let log = guest.log();
    let _ = std::fs::write(evidence.join("serial2.log"), &log);
    let _ = guest.child.kill();
    let _ = guest.child.wait();
    result
}

fn third_boot(image: &Path, data: &Path, evidence: &Path, memory_mib: u32, tcg: bool, report: &mut Report) -> Result<()> {
    let mut guest = boot(image, data, &evidence.join("serial3.log"), memory_mib, tcg)?;
    let result = (|| -> Result<()> {
        let mut d = driver(&mut guest, evidence, report)?;
        let mark = 0;
        d.expect("the uninstall survives a full restart", mark, "provision: desktop applications already provisioned; nothing to do");
        terminal(&mut d)?;
        let mark = d.mark();
        d.type_line("open help")?;
        d.expect(
            "the removed application is not resurrected",
            mark,
            "cannot launch Help: Help isn't installed. Install the Help package from Apps.",
        );
        terminal(&mut d)?;
        open_and_check(&mut d, BROWSER, "09-browser-still-installed")?;
        terminal(&mut d)?;
        open_and_check(&mut d, CALCULATOR, "10-calculator-still-installed")?;
        Ok(())
    })();
    let log = guest.log();
    let _ = std::fs::write(evidence.join("serial3.log"), &log);
    let _ = guest.child.kill();
    let _ = guest.child.wait();
    result
}

/// Id of the most recently opened window whose title contains `needle`.
fn latest_window(log: &str, needle: &str) -> Option<u32> {
    log.lines()
        .filter_map(|line| {
            let rest = line.split("wm: open window ").nth(1)?;
            let (id, title) = rest.split_once(' ')?;
            title.contains(needle).then(|| id.parse().ok()).flatten()
        })
        .next_back()
}

fn finish(report: &Report, evidence: &Path, failure: &str) -> Result<()> {
    let mut text = format!("StoatOS desktop-applications gate: {} checks, {} failed\n", report.rows.len(), report.failures());
    for (name, ok, detail) in &report.rows {
        text.push_str(&format!("[{}] {name} {detail}\n", if *ok { "PASS" } else { "FAIL" }));
    }
    let _ = std::fs::write(evidence.join("results.txt"), text);
    println!("\n{} checks, {} failed", report.rows.len(), report.failures());
    println!("app-store evidence: {}", evidence.display());
    if report.failures() > 0 {
        return crate::util::err(failure);
    }
    Ok(())
}
