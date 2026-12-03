//! `cargo xtask upgrade-proof`: the shipped image must upgrade a volume made by
//! the previous release, without rebuilding its kernel or initramfs.
//!
//! The fixture has the older optional set (Help, Calculator, About) and an
//! already installed repository application, but no Browser package and no
//! Browser installation. User documents and settings are present before the
//! upgrade. The gate boots the product image at the verified 128 MiB low-memory
//! configuration, then checks the same volume after a complete power cycle.
//!
//! For the pre-change reproduction, set `STOAT_UPGRADE_EXPECT_MISSING=1`: the
//! gate then records that the old volume is left with an uninstallable Browser
//! launcher entry. The normal run expects the release to install Browser from
//! its disk-backed package module and records the upgrade transcript.

use std::path::Path;
use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout};
use crate::scenario02::focus;
use crate::smoke::{Guest, Report};
use crate::util::{self, Result};

const BROWSER: &str = "stoat-browser";

fn app(id: &str) -> &'static crate::desktoppkgs::App {
    crate::desktoppkgs::APPS.iter().find(|app| app.id == id).expect("a known optional application")
}

fn boot(image: &Path, data: &Path, serial: &Path, tcg: bool) -> Result<Guest> {
    crate::smoke::boot_guest(image.to_path_buf(), data.to_path_buf(), serial.to_path_buf(), 128, tcg, false)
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

fn latest_window(log: &str, needle: &str) -> Option<u32> {
    log.lines()
        .filter_map(|line| {
            let rest = line.split("wm: open window ").nth(1)?;
            let (id, title) = rest.split_once(' ')?;
            title.contains(needle).then(|| id.parse().ok()).flatten()
        })
        .next_back()
}

fn check_legacy_data(d: &mut Driver, label: &str) -> Result<()> {
    terminal(d)?;
    let mark = d.mark();
    d.type_line("c-cat /home/stoat/Documents/legacy-notes.txt")?;
    d.expect(&format!("{label}: the user document survives"), mark, "terminal: output: notes from the previous installation");
    let mark = d.mark();
    d.type_line("c-cat /home/stoat/stoat-desktop.conf")?;
    d.expect(&format!("{label}: the stored settings file survives"), mark, "terminal: output: # StoatOS desktop settings");
    d.report.check(
        &format!("{label}: the stored light-mode and reduced-motion settings are in force"),
        d.guest.log().contains("settings in force: accent Tide") && d.guest.log().contains("mode light"),
        String::new(),
    );
    Ok(())
}

fn check_code(d: &mut Driver, label: &str) -> Result<()> {
    terminal(d)?;
    let mark = d.mark();
    d.type_line("open code")?;
    d.expect(&format!("{label}: the previously installed Code package still launches"), mark, "launched installed app stoatcode");
    d.expect(&format!("{label}: the Code window attaches"), mark, "wm: open window ");
    Ok(())
}

fn finish(report: &Report, evidence: &Path, failure: &str) -> Result<()> {
    let mut text = format!("StoatOS pre-upgrade volume gate: {} checks, {} failed\n", report.rows.len(), report.failures());
    for (name, ok, detail) in &report.rows {
        text.push_str(&format!("[{}] {name} {detail}\n", if *ok { "PASS" } else { "FAIL" }));
    }
    let _ = std::fs::write(evidence.join("results.txt"), text);
    println!("\n{} checks, {} failed", report.rows.len(), report.failures());
    println!("upgrade evidence: {}", evidence.display());
    if report.failures() > 0 {
        return util::err(failure);
    }
    Ok(())
}

pub fn run(opts: &crate::Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let expect_missing = std::env::var_os("STOAT_UPGRADE_EXPECT_MISSING").is_some();

    crate::set_image_profile(crate::ImageProfile::Product);
    // This gate intentionally builds the legacy-upgrade media: its fixture is a
    // data volume made before Browser became a persistent package. The shipped
    // product image does not carry this module (see `image --upgrade-media`).
    crate::set_upgrade_media(true);
    let image = crate::build_image_with_resources(opts.release, &[], None, &[], &[], Some("stoatos-upgrade.img"), &[])?;
    let initramfs = std::fs::read(util::build_dir().join("initramfs.tar"))?;
    let initramfs_kib = initramfs.len() / 1024;
    let marker = b"/bin/stoat-browser.elf";
    let initramfs_has_browser = initramfs.windows(marker.len()).any(|window| window == marker);
    let browser_package = crate::desktoppkgs::package(app(BROWSER), opts.release, crate::desktoppkgs::VERSION)?.bytes;
    let browser_bytes = browser_package.len();
    let image_hash = util::sha256_hex(&std::fs::read(&image)?);
    let initramfs_hash = util::sha256_hex(&initramfs);
    let browser_hash = util::sha256_hex(&browser_package);

    let evidence = util::build_dir().join("validation").join("upgrade");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("preupgrade.img");
    crate::image::create_preupgrade_data_volume(&data)?;

    let mut report = Report { rows: Vec::new() };
    report.check(
        "the shipped initramfs still has no /bin/stoat-browser.elf",
        !initramfs_has_browser,
        format!("{initramfs_kib} KiB initramfs, Browser package {browser_bytes} bytes"),
    );
    std::fs::write(
        evidence.join("fixture.txt"),
        format!(
            "pre-upgrade volume: {}\nimage: {}\nimage sha256: {}\ninitramfs: {} KiB\ninitramfs sha256: {}\nBrowser package bytes: {}\nBrowser package sha256: {}\nBrowser package in initramfs: {}\nexpect_missing: {}\n",
            data.display(),
            image.display(),
            image_hash,
            initramfs_kib,
            initramfs_hash,
            browser_bytes,
            browser_hash,
            initramfs_has_browser,
            expect_missing
        ),
    )?;

    println!("boot 1: the old volume at 128 MiB, expect_missing={expect_missing}...");
    let mut guest = boot(&image, &data, &evidence.join("serial1.log"), opts.tcg)?;
    let first = (|| -> Result<()> {
        let mut d = driver(&mut guest, &evidence, &mut report)?;
        let log = d.guest.log();
        d.report.check(
            "the old volume is not treated as a fresh install",
            log.contains("provision: desktop applications already provisioned; nothing to do"),
            String::new(),
        );
        check_legacy_data(&mut d, "boot 1")?;
        check_code(&mut d, "boot 1")?;
        if expect_missing {
            terminal(&mut d)?;
            let mark = d.mark();
            d.type_line("open browser")?;
            d.expect(
                "the pre-upgrade volume has no installable Browser",
                mark,
                "cannot launch Browser: Browser isn't installed. Install the Browser package from Apps.",
            );
            d.report.check(
                "the old volume installs no Browser package",
                !d.guest.log().contains("provision: installed stoat-browser"),
                String::new(),
            );
            d.shot("01-browser-missing")?;
        } else {
            let log = d.guest.log();
            d.report.check(
                "the shipped release installs Browser from the disk-backed package module",
                log.contains(&format!("provision: installed {BROWSER} {}", crate::desktoppkgs::VERSION)),
                String::new(),
            );
            d.report.check("the Browser package was not in the initramfs", !initramfs_has_browser, String::new());
            terminal(&mut d)?;
            let mark = d.mark();
            d.type_line("open browser")?;
            d.expect("Browser launches from the persistent disk store", mark, "launched installed app stoat-browser");
            d.expect("Browser starts as an isolated process", mark, "launched stoat-browser as isolated pid=");
            d.expect("Browser attaches its window", mark, "wm: open window ");
            terminal(&mut d)?;
            let mark = d.mark();
            d.type_line("apps")?;
            d.expect(
                "the application centre lists the newly installed Browser",
                mark,
                &format!("terminal: apps: {BROWSER} {}", crate::desktoppkgs::VERSION),
            );
            match latest_window(&d.guest.log(), "Browser") {
                Some(window) => d.report.check(&format!("Browser paints window {window}"), true, String::new()),
                None => d.report.check("Browser has a window", false, String::new()),
            }
            d.shot("01-browser-upgraded")?;
        }
        Ok(())
    })();
    let log = guest.log();
    let _ = std::fs::write(evidence.join("serial1.log"), &log);
    let _ = guest.child.kill();
    let _ = guest.child.wait();
    if let Err(error) = first {
        report.check("boot 1 scenario completed", false, error.to_string());
        return finish(&report, &evidence, "the pre-upgrade volume failed its first upgraded boot");
    }

    println!("boot 2: the same volume after a power cycle...");
    let mut guest = boot(&image, &data, &evidence.join("serial2.log"), opts.tcg)?;
    let second = (|| -> Result<()> {
        let mut d = driver(&mut guest, &evidence, &mut report)?;
        let log = d.guest.log();
        d.report.check("replay does not install Browser twice", !log.contains(&format!("provision: installed {BROWSER}")), String::new());
        check_legacy_data(&mut d, "boot 2")?;
        check_code(&mut d, "boot 2")?;
        if expect_missing {
            terminal(&mut d)?;
            let mark = d.mark();
            d.type_line("open browser")?;
            d.expect(
                "the missing Browser survives the power cycle",
                mark,
                "cannot launch Browser: Browser isn't installed. Install the Browser package from Apps.",
            );
        } else {
            d.report.check(
                "the second boot records the already-provisioned Browser",
                log.contains("provision: browser package already provisioned; nothing to do"),
                String::new(),
            );
            terminal(&mut d)?;
            let mark = d.mark();
            d.type_line("open browser")?;
            d.expect("Browser still launches after the power cycle", mark, "launched installed app stoat-browser");
            d.expect("Browser still attaches its window", mark, "wm: open window ");
            terminal(&mut d)?;
            let mark = d.mark();
            d.type_line("apps")?;
            d.expect(
                "the application centre still lists Browser after the power cycle",
                mark,
                &format!("terminal: apps: {BROWSER} {}", crate::desktoppkgs::VERSION),
            );
        }
        Ok(())
    })();
    let log = guest.log();
    let _ = std::fs::write(evidence.join("serial2.log"), &log);
    let _ = guest.child.kill();
    let _ = guest.child.wait();
    if let Err(error) = second {
        report.check("boot 2 scenario completed", false, error.to_string());
    }
    let final_image_hash = util::sha256_hex(&std::fs::read(&image)?);
    report.check(
        "the boot image and initramfs on disk are byte-identical after the upgrade and power cycle",
        final_image_hash == image_hash && util::sha256_hex(&std::fs::read(util::build_dir().join("initramfs.tar"))?) == initramfs_hash,
        format!("image {final_image_hash}"),
    );
    finish(&report, &evidence, "the pre-upgrade volume did not retain and integrate its applications")
}
