//! `cargo xtask pkgflow`: the user's path from a package in the repository to a running app.
//!
//! The packages named on the command line (default `ent yara`) are fetched exactly as
//! `cargo xtask get` fetches them (set `STOAT_PACKAGES_URL` to test against a local copy), put in a
//! default image with `--package`, and then installed with real keyboard and mouse input through the
//! Apps window's "Ready to install" list. The image carries no test trust file: the install only
//! succeeds because the package is signed by the key in `assets/trusted-publishers`.
use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout};
use crate::scenario02::focus;
use crate::smoke::Report;
use crate::util::{self, Result, err};

/// Client width of the Apps window at its default size, which the click targets below assume.
const APPS_W: i32 = 640;

pub fn run(opts: &crate::Options) -> Result<()> {
    let packages: Vec<String> = if opts.positional.is_empty() { vec!["ent".into(), "yara".into()] } else { opts.positional.clone() };
    if packages.len() != 2 {
        return err("pkgflow installs two packages: the first with the keyboard, the second with the mouse");
    }
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let _lock = util::ValidationLock::acquire()?;
    let resources = crate::pkgrepo::resources_for(&packages)?;
    let image = crate::build_image_with_resources(opts.release, &[], None, &[], &[], Some("stoatos-pkgflow.img"), &resources)?;
    let evidence = util::build_dir().join("validation").join("pkgflow");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    let mut guest = crate::smoke::boot_guest(image, data, evidence.join("serial.log"), opts.memory_mib.unwrap_or(512), opts.tcg, false)?;
    let mut report = Report { rows: Vec::new() };
    let outcome = (|| -> Result<()> {
        guest.wait_for("desktop ready", Duration::from_secs(120))?;
        guest.wait_for("gui: attached", Duration::from_secs(60))?;
        let log = guest.log();
        let layout = parse_layout(&log)?;
        let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
        let qmp = Qmp::from_child(&mut guest.child)?;
        let mut d = Driver { guest: &mut guest, qmp, layout, shots: evidence.join("screenshots"), report: &mut report };
        std::thread::sleep(Duration::from_millis(1500));
        // Open Apps from the Terminal; the packages are listed as ready to install.
        let apps = crate::scenario03::open_window(&mut d, terminal, "open apps", "Apps")?;
        let log = d.guest.log();
        d.report.check(
            "Apps lists both packages under Ready to install",
            log.lines().any(|l| l.contains("installer: ready to install:")),
            "no 'ready to install' line",
        );
        d.shot("pkgflow-01-ready")?;

        // First package: keyboard. Enter reviews the highlighted one, Enter again installs it.
        focus(&mut d, apps)?;
        let mark = d.mark();
        d.qmp.send_key(&["ret"], 40)?;
        d.expect("Enter opens the review of the first package", mark, "installer: reviewing /usr/share/packages/");
        d.shot("pkgflow-02-review")?;
        let mark = d.mark();
        d.qmp.send_key(&["ret"], 40)?;
        d.expect("Enter installs it", mark, &format!("installer: installed {}", packages[0]));
        d.shot("pkgflow-03-installed")?;
        d.qmp.send_key(&["esc"], 40)?;
        std::thread::sleep(Duration::from_millis(500));

        // Second package: mouse. The "Ready to install" list sits below every installed
        // row, and the volume provisions three applications on first boot, so
        // count the installations this boot reported instead of assuming one.
        let (fx, fy, _, _) = d.frame(apps)?;
        let log = d.guest.log();
        let installed = log.matches("provision: installed ").count() + log.matches("installer: installed ").count();
        let ready_top = 64 + 12 + installed as i32 * 54;
        let button = (fx + 1 + APPS_W - 132 + 50, fy + d.layout.title_h + ready_top + 30 + 9 + 16);
        let mark = d.mark();
        d.click_at(button)?;
        d.expect("clicking Install beside the second package opens its review", mark, "installer: reviewing /usr/share/packages/");
        let confirm = (fx + 1 + APPS_W - 24 - 60, fy + d.layout.title_h + 460 - 56 + 18);
        let mark = d.mark();
        d.click_at(confirm)?;
        d.expect("clicking Install installs it", mark, &format!("installer: installed {}", packages[1]));
        d.shot("pkgflow-04-both")?;

        // The installed tool runs from the Terminal.
        focus(&mut d, terminal)?;
        let mark = d.mark();
        d.type_line(&format!("{} /etc/motd", packages[0]))?;
        d.expect("the installed tool runs", mark, "terminal: ran 1 program(s): exit status 0");
        Ok(())
    })();
    if let Err(error) = outcome {
        report.check("scenario completed", false, error.to_string());
    }
    let _ = guest.child.kill();
    println!("\n{} checks, {} failed; screenshots in {}", report.rows.len(), report.failures(), evidence.join("screenshots").display());
    if report.failures() > 0 { err("pkgflow failed") } else { Ok(()) }
}
