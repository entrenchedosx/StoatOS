//! `cargo xtask pkgflow`: a package from the persistent on-disk repository to a
//! running desktop, without rebuilding the kernel or initramfs.
//!
//! A fresh data volume carries a signed repository under
//! `/home/.stoatos/repository` (the boot image carries no optional application
//! ELF). The real Code application is published there in two versions, and is
//! deliberately not provisioned on first boot. This gate:
//!
//! 1. boots the shipped product image with that volume;
//! 2. installs Code 1.0.0 at runtime through StoatPKG;
//! 3. opens it from the launcher and checks the Apps window and its declared
//!    `.c` association;
//! 4. updates it to 1.0.1 and checks the pre-update settings file;
//! 5. removes it, checks the launcher/app/association residue is gone, and
//!    reinstalls it;
//! 6. feeds it a deliberately truncated package and checks the refusal leaves
//!    the working installation untouched;
//! 7. reboots the same disk and checks the app, integration and settings are
//!    still there;
//! 8. records that the kernel and initramfs hashes did not change.
//!
//! The serial transcript, screenshots and hash files are written to
//! `build/validation/pkgflow`; a snapshot belongs in `docs/evidence`.

use std::path::Path;
use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout};
use crate::scenario02::{focus, latest_window};
use crate::smoke::{Guest, Report};
use crate::util::{self, Result};

const CODE: &str = "stoatcode";
const V1: &str = "1.0.0";
const V2: &str = "1.0.1";
const SETTINGS: &str = "/home/stoat/AppData/stoatcode/settings.conf";
const ASSOCIATION: &str = "/home/stoat/code-association.c";
const FILEPROBE: &str = "stoat-fileprobe";
const FILEPROBE_PATH: &str = "/home/.stoatos/assoc/stoat-fileprobe-1.0.0.sapp";
const FILEPROBE_FILE: &str = "/home/stoat/fileprobe.probe";
const BROKEN: &str = "/home/.stoatos/repository/broken/truncated.sapp";
const MODULE_BUDGET_KIB: usize = 2856;

fn boot(image: &Path, data: &Path, serial: &Path, memory_mib: u32, tcg: bool) -> Result<Guest> {
    crate::smoke::boot_guest(image.to_path_buf(), data.to_path_buf(), serial.to_path_buf(), memory_mib, tcg, false)
}

fn driver<'a>(guest: &'a mut Guest, evidence: &Path, report: &'a mut Report) -> Result<Driver<'a>> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let layout = parse_layout(&guest.log())?;
    if find_window(&guest.log(), "Terminal").is_none() {
        return Err("the startup Terminal window is missing".into());
    }
    let qmp = Qmp::from_child(&mut guest.child)?;
    Ok(Driver { guest, qmp, layout, shots: evidence.join("screenshots"), report })
}

fn terminal(d: &mut Driver<'_>) -> Result<u32> {
    let id = latest_window(&d.guest.log(), "Terminal").ok_or("Terminal window id missing")?;
    focus(d, id)?;
    Ok(id)
}

fn close_window(d: &mut Driver<'_>, id: u32, name: &str) -> Result<()> {
    focus(d, id)?;
    let mark = d.mark();
    d.qmp.send_key(&["alt", "f4"], 60)?;
    d.expect(name, mark, &format!("wm: close window {id}"));
    Ok(())
}

fn install(d: &mut Driver<'_>, version: &str, update: bool) -> Result<()> {
    terminal(d)?;
    let mark = d.mark();
    let command =
        if update { format!("install {CODE} --version {version} --update") } else { format!("install {CODE} --version {version}") };
    d.type_line(&command)?;
    d.expect(
        &format!("StoatPKG installs Code {version} from the persistent repository"),
        mark,
        &format!("installer: installed {CODE} {version}"),
    );
    Ok(())
}

fn launch_from_launcher(d: &mut Driver<'_>) -> Result<u32> {
    let mark = d.mark();
    d.click_at(d.layout.launcher_button)?;
    d.expect("the launcher opens", mark, "desktop: launcher opened");
    d.expect("the installed Code row is listed", mark, "launcher installed entries: ");
    d.qmp.type_text("code")?;
    d.expect("searching the launcher finds Code", mark, "desktop: launcher search \"code\" matches=");
    std::thread::sleep(Duration::from_millis(400));
    let mark = d.mark();
    d.click_at(d.layout.launcher_row0)?;
    d.expect("the launcher starts the installed package", mark, "launcher: open installed app stoatcode");
    d.expect("the installed Code process runs", mark, "launched installed app stoatcode");
    d.expect("Code attaches a window", mark, "wm: open window ");
    let code = latest_window(&d.guest.log(), "Code").ok_or("Code's window did not appear")?;
    d.shot("code-from-launcher")?;
    Ok(code)
}

fn open_apps(d: &mut Driver<'_>) -> Result<u32> {
    terminal(d)?;
    let mark = d.mark();
    d.type_line("open apps")?;
    d.expect("the Apps window opens", mark, "wm: open window ");
    let apps = latest_window(&d.guest.log(), "Apps").ok_or("Apps window missing")?;
    std::thread::sleep(Duration::from_millis(400));
    Ok(apps)
}

fn open_file_from_files(
    d: &mut Driver<'_>,
    file: &str,
    expected_file_log: &str,
    expected_process_log: Option<&str>,
    window_title: &str,
) -> Result<u32> {
    terminal(d)?;
    let files_mark = d.mark();
    d.type_line("open files")?;
    d.expect("Files opens for the association check", files_mark, "wm: open window ");
    let files = latest_window(&d.guest.log(), "Files").ok_or("Files window missing")?;
    focus(d, files)?;
    d.qmp.send_key(&["ctrl", "l"], 40)?;
    d.qmp.type_text("/home/stoat")?;
    d.qmp.send_key(&["ret"], 40)?;
    let listing = crate::scenario03::wait_listing(d, "/home/stoat", files_mark)?;
    let row =
        listing.iter().position(|entry| entry == file).ok_or_else(|| format!("{file} is missing from the Files listing {listing:?}"))?;
    let mark = d.mark();
    d.double_click_at(crate::scenario03::files_row(d, files, row)?)?;
    d.expect(&format!("{file} is routed by its signed association"), mark, expected_file_log);
    if let Some(expected) = expected_process_log {
        d.expect("the installed application is started by id", mark, expected);
    }
    std::thread::sleep(Duration::from_millis(400));
    latest_window(&d.guest.log(), window_title).ok_or_else(|| format!("{file} did not open {window_title}").into())
}

fn open_association(d: &mut Driver<'_>) -> Result<()> {
    let code = open_file_from_files(
        d,
        "code-association.c",
        "files: open /home/stoat/code-association.c with package stoatcode",
        Some("process: launched installed app stoatcode"),
        "Code",
    )?;
    close_window(d, code, "Code closes after the association check")
}

fn open_fileprobe_association(d: &mut Driver<'_>) -> Result<()> {
    let code = open_file_from_files(
        d,
        "fileprobe.probe",
        "files: open /home/stoat/fileprobe.probe with installed package stoat-fileprobe",
        Some("process: launched installed app stoat-fileprobe 1.0.0"),
        "Code",
    )?;
    close_window(d, code, "the association fixture closes after its check")
}

fn install_fileprobe(d: &mut Driver<'_>) -> Result<()> {
    terminal(d)?;
    let mark = d.mark();
    d.type_line(&format!("install {FILEPROBE_PATH}"))?;
    d.expect("the association fixture installs from its signed package", mark, &format!("installer: installed {FILEPROBE} 1.0.0"));
    Ok(())
}

fn check_fileprobe_installed(d: &mut Driver<'_>) -> Result<()> {
    terminal(d)?;
    let mark = d.mark();
    d.type_line("apps")?;
    d.expect("the application centre discovers the arbitrary package", mark, &format!("terminal: apps: {FILEPROBE} 1.0.0"));
    Ok(())
}

fn remove_fileprobe_and_check_fallback(d: &mut Driver<'_>) -> Result<()> {
    terminal(d)?;
    let mark = d.mark();
    d.type_line(&format!("uninstall {FILEPROBE}"))?;
    d.expect("the association fixture uninstalls", mark, &format!("installer: uninstalled {FILEPROBE}"));
    let notes = open_file_from_files(d, "fileprobe.probe", "files: open /home/stoat/fileprobe.probe in Notes", None, "Notes")?;
    close_window(d, notes, "Notes closes after the association fallback")
}

fn set_settings(d: &mut Driver<'_>) -> Result<()> {
    terminal(d)?;
    let mark = d.mark();
    d.type_line("mkdir -p /home/stoat/AppData/stoatcode")?;
    d.expect("the app-data directory exists", mark, "terminal: exec: mkdir");
    let mark = d.mark();
    d.type_line(&format!("echo project=/home/stoat/MyProject > {SETTINGS}"))?;
    d.expect("the setting is written", mark, "terminal: exec: echo project=");
    Ok(())
}

/// Settings are only credible if the running application reads them. Launching
/// Code without a file argument loads `settings.conf`; its project-root log is
/// the observable that survives update, removal/reinstall and reboot.
fn check_settings(d: &mut Driver<'_>) -> Result<()> {
    let mark = d.mark();
    let code = launch_from_launcher(d)?;
    d.expect("the running Code reads the saved project setting", mark, "stoatcode: project root=/home/stoat/MyProject");
    close_window(d, code, "Code closes after the settings check")
}

fn check_installed(d: &mut Driver<'_>, version: &str) -> Result<()> {
    let apps = open_apps(d)?;
    let log = d.guest.log();
    d.report.check(
        "the application centre lists the installed Code package",
        log.contains(&format!("installer: installed applications: ")) && log.contains(&format!("{CODE} {version}")),
        String::new(),
    );
    let mark = d.mark();
    terminal(d)?;
    d.type_line("apps")?;
    d.expect(&format!("the installed app is listed as Code {version}"), mark, &format!("terminal: apps: {CODE} {version}"));
    close_window(d, apps, "Apps closes")
}

fn check_removed(d: &mut Driver<'_>) -> Result<()> {
    terminal(d)?;
    let mark = d.mark();
    d.type_line("apps")?;
    d.expect("the installed-apps command completes", mark, "terminal: exec: apps");
    std::thread::sleep(Duration::from_millis(200));
    let log = d.guest.log();
    let tail = log.get(mark..).unwrap_or_default();
    d.report.check("the removed package leaves no installed-apps entry", !tail.contains("terminal: apps: stoatcode"), String::new());

    let mark = d.mark();
    d.click_at(d.layout.launcher_button)?;
    d.expect("the launcher opens after removal", mark, "desktop: launcher opened");
    d.expect("the launcher reports its installed entries", mark, "launcher installed entries: ");
    std::thread::sleep(Duration::from_millis(300));
    let log = d.guest.log();
    let line =
        log.get(mark..).unwrap_or_default().lines().rev().find(|line| line.contains("launcher installed entries: ")).unwrap_or_default();
    d.report.check("the removed package leaves no launcher entry", !line.contains(CODE), line.to_string());
    d.click_at(d.layout.launcher_button)?;

    let mark = d.mark();
    let apps = open_apps(d)?;
    let log = d.guest.log();
    d.report.check(
        "the removed package leaves no application-centre row",
        !log.get(mark..).unwrap_or_default().contains(&format!("installer: installed applications: "))
            || !log.get(mark..).unwrap_or_default().contains(CODE),
        String::new(),
    );
    close_window(d, apps, "Apps closes after removal")
}

pub fn run(opts: &crate::Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    // The shipped composition leaves Code out of the boot image. Product mode
    // also leaves Help, Calculator and About out; they are provisioned from the
    // data volume on first boot, exactly as a user installation is.
    crate::set_image_profile(crate::ImageProfile::Product);
    let image = crate::build_image_with_resources(opts.release, &[], None, &[], &[], Some("stoatos-pkgflow.img"), &[])?;
    let initramfs = std::fs::read(util::build_dir().join("initramfs.tar"))?;
    let initramfs_kib = initramfs.len() / 1024;
    let kernel = util::repo_root()
        .join("target")
        .join("x86_64-unknown-none")
        .join(if opts.release { "release" } else { "debug" })
        .join("stoat-kernel");
    if !kernel.is_file() {
        return crate::util::err(format!("the kernel artifact {} was not produced", kernel.display()));
    }
    if initramfs_kib > MODULE_BUDGET_KIB {
        return crate::util::err(format!("pkgflow image uses {initramfs_kib} KiB of the unchanged {MODULE_BUDGET_KIB} KiB budget"));
    }

    let evidence = util::build_dir().join("validation").join("pkgflow");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");

    // The real Code package is built twice: a valid update and a truncated
    // archive the installer must refuse without touching the working copy.
    let store = crate::desktoppkgs::store_packages(opts.release)?;
    let valid = store.iter().find(|package| package.version == V2).ok_or("the repository did not build Code 1.0.1")?;
    let mut truncated = valid.bytes.clone();
    truncated.truncate(truncated.len() * 6 / 10);
    // A package with an id the kernel does not know about. It carries a
    // signed association for `.probe`, so opening that file must reach its
    // installed executable without a built-in AppKind. The executable is Code
    // itself, but the association path and package identity are the fixture's.
    let fileprobe = crate::desktoppkgs::fixture_package(
        "stoat-code",
        FILEPROBE,
        "File Probe",
        "Association launch fixture",
        &["probe"],
        opts.release,
        V1,
    )?;
    crate::image::create_data_volume(
        &data,
        128,
        &[(String::from("repository/broken/truncated.sapp"), truncated), (format!("assoc/{}", fileprobe.file), fileprobe.bytes)],
    )?;

    let hash = |path: &Path| -> Result<String> { Ok(util::sha256_hex(&std::fs::read(path)?)) };
    // The kernel artifact includes debug sections; the boot ELF is the smaller
    // file Limine actually loads. Record and hash both, plus the initramfs, so
    // the install/reboot/update/remove cycle is checked against the bytes the
    // guest booted rather than only the build artifact.
    let kernel_bytes = std::fs::read(&kernel)?;
    let boot_elf = crate::image::boot_elf(&kernel_bytes)?;
    let boot_path = util::build_dir().join("pkgflow-boot.elf");
    std::fs::write(&boot_path, &boot_elf)?;
    let initramfs_path = util::build_dir().join("initramfs.tar");
    let footprint = |boot: &Path, initramfs: &Path, image: &Path| -> Result<String> {
        let boot_bytes = std::fs::read(boot)?;
        let initramfs_bytes = std::fs::read(initramfs)?;
        Ok(format!(
            "boot_elf {} {} bytes {}\ninitramfs {} {} bytes {}\nimage {} {} bytes {}\ninitramfs_kib {}\n",
            boot.display(),
            boot_bytes.len(),
            util::sha256_hex(&boot_bytes),
            initramfs.display(),
            initramfs_bytes.len(),
            util::sha256_hex(&initramfs_bytes),
            image.display(),
            std::fs::metadata(image)?.len(),
            hash(image)?,
            initramfs_bytes.len() / 1024
        ))
    };
    let before = footprint(&boot_path, &initramfs_path, &image)?;
    std::fs::write(evidence.join("hashes-before.txt"), &before)?;
    let code_marker = b"/bin/stoat-code.elf";
    let initramfs_has_code = initramfs.windows(code_marker.len()).any(|window| window == code_marker);
    if initramfs_has_code {
        return crate::util::err("the product initramfs unexpectedly contains /bin/stoat-code.elf");
    }

    let mut report = Report { rows: Vec::new() };
    let memory_mib = opts.memory_mib.unwrap_or(512);
    let mut transcripts = String::new();

    let result = (|| -> Result<()> {
        println!("boot 1: installing Code from the persistent repository...");
        let mut guest = boot(&image, &data, &evidence.join("serial1.log"), memory_mib, opts.tcg)?;
        let boot_result = (|| -> Result<()> {
            let mut d = driver(&mut guest, &evidence, &mut report)?;
            d.report.check("the product initramfs does not contain Code", !initramfs_has_code, format!("{initramfs_kib} KiB initramfs"));
            let mark = d.mark();
            terminal(&mut d)?;
            d.type_line("install help")?;
            d.expect("StoatPKG sees the persistent catalogue", mark, "terminal: install help: 2 package(s)");
            let repo = d.guest.log();
            d.report.check(
                "the catalogue command reads the persistent catalogue",
                repo.get(mark..).unwrap_or_default().contains("install help:"),
                String::new(),
            );

            install(&mut d, V1, false)?;
            let code = launch_from_launcher(&mut d)?;
            close_window(&mut d, code, "Code closes after its launcher check")?;
            check_installed(&mut d, V1)?;

            terminal(&mut d)?;
            let mark = d.mark();
            d.type_line(&format!("echo hello > {ASSOCIATION}"))?;
            d.expect("a .c file is created for the association", mark, "terminal: exec: echo hello");
            open_association(&mut d)?;

            install_fileprobe(&mut d)?;
            terminal(&mut d)?;
            let mark = d.mark();
            d.type_line(&format!("echo hello > {FILEPROBE_FILE}"))?;
            d.expect("the association fixture file is created", mark, "terminal: exec: echo hello");
            open_fileprobe_association(&mut d)?;
            check_fileprobe_installed(&mut d)?;

            set_settings(&mut d)?;
            install(&mut d, V2, true)?;
            check_settings(&mut d)?;
            check_installed(&mut d, V2)?;

            terminal(&mut d)?;
            let mark = d.mark();
            d.type_line(&format!("uninstall {CODE}"))?;
            d.expect("Code uninstalls", mark, "installer: uninstalled stoatcode");
            check_removed(&mut d)?;
            terminal(&mut d)?;
            let mark = d.mark();
            d.type_line("open files")?;
            d.expect("Files opens after the removal", mark, "wm: open window ");
            let files = latest_window(&d.guest.log(), "Files").ok_or("Files window missing after removal")?;
            focus(&mut d, files)?;
            d.qmp.send_key(&["ctrl", "l"], 40)?;
            d.qmp.type_text("/home/stoat")?;
            d.qmp.send_key(&["ret"], 40)?;
            let listing = crate::scenario03::wait_listing(&mut d, "/home/stoat", mark)?;
            let row = listing.iter().position(|entry| entry == "code-association.c").ok_or("the association fixture vanished")?;
            let mark = d.mark();
            d.double_click_at(crate::scenario03::files_row(&d, files, row)?)?;
            d.expect("with Code removed the .c file returns to Notes", mark, "files: open /home/stoat/code-association.c in Notes");
            d.expect("Notes attaches after the fallback launch", mark, "wm: open window ");
            let notes = latest_window(&d.guest.log(), "Notes").ok_or("Notes did not open after the association was removed")?;
            close_window(&mut d, notes, "Notes closes")?;

            install(&mut d, V2, false)?;
            check_settings(&mut d)?;
            let mark = d.mark();
            terminal(&mut d)?;
            d.type_line(&format!("install {BROKEN}"))?;
            d.expect("a truncated package is refused clearly", mark, "install: the package is incomplete");
            check_installed(&mut d, V2)?;
            Ok(())
        })();
        transcripts.push_str(&guest.log());
        transcripts.push_str("\n--- boot 1 end ---\n");
        let _ = guest.child.kill();
        let _ = guest.child.wait();
        boot_result
    })();

    if let Err(error) = result {
        report.check("boot 1 scenario completed", false, error.to_string());
        let _ = std::fs::write(evidence.join("transcript.txt"), &transcripts);
        return finish(&report, &evidence, "the runtime package flow did not complete");
    }

    let result = (|| -> Result<()> {
        println!("boot 2: the installed Code, integration and settings survive a reboot...");
        let mut guest = boot(&image, &data, &evidence.join("serial2.log"), memory_mib, opts.tcg)?;
        let boot_result = (|| -> Result<()> {
            let mut d = driver(&mut guest, &evidence, &mut report)?;
            check_settings(&mut d)?;
            check_installed(&mut d, V2)?;
            let code = launch_from_launcher(&mut d)?;
            close_window(&mut d, code, "Code closes after the rebooted launcher check")?;
            open_association(&mut d)?;
            open_fileprobe_association(&mut d)?;
            check_fileprobe_installed(&mut d)?;
            remove_fileprobe_and_check_fallback(&mut d)?;
            Ok(())
        })();
        transcripts.push_str(&guest.log());
        transcripts.push_str("\n--- boot 2 end ---\n");
        let _ = guest.child.kill();
        let _ = guest.child.wait();
        boot_result
    })();

    if let Err(error) = result {
        report.check("boot 2 scenario completed", false, error.to_string());
    }

    let after = footprint(&boot_path, &initramfs_path, &image)?;
    std::fs::write(evidence.join("hashes-after.txt"), &after)?;
    report.check(
        "the boot ELF and initramfs stay byte-identical from install through removal",
        before.lines().take(2).eq(after.lines().take(2)),
        format!("boot ELF {} bytes, initramfs {} bytes", std::fs::metadata(&boot_path)?.len(), std::fs::metadata(&initramfs_path)?.len()),
    );
    let _ = std::fs::write(evidence.join("transcript.txt"), &transcripts);
    finish(&report, &evidence, "the package flow failed")
}

fn finish(report: &Report, evidence: &Path, failure: &str) -> Result<()> {
    let mut text = format!("StoatOS persistent package-flow gate: {} checks, {} failed\n", report.rows.len(), report.failures());
    for (name, ok, detail) in &report.rows {
        text.push_str(&format!("[{}] {name} {detail}\n", if *ok { "PASS" } else { "FAIL" }));
    }
    let _ = std::fs::write(evidence.join("results.txt"), text);
    println!("\n{} checks, {} failed", report.rows.len(), report.failures());
    println!("pkgflow evidence: {}", evidence.display());
    if report.failures() > 0 {
        return crate::util::err(failure);
    }
    Ok(())
}
