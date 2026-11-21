//! Application platform scenarios.
//!
//! `cargo xtask apps` runs the whole developer-and-user story with real input:
//! a project is generated with `new-app`, built and packaged with the SDK
//! commands, and its package (plus deliberately broken ones) is put into a test
//! image. In the guest the packages are installed through Tiger Files and the
//! Terminal, the application is started from the launcher search, updated,
//! uninstalled from the Tiger Apps window, and reinstalled; then the machine is
//! powered off and booted again to prove the installation persists.
//!
//! `cargo xtask app-run` is the same boot for one package.
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout, verify_userspace};
use crate::scenario02::{focus, latest_window};
use crate::smoke::{Guest, Report};
use crate::util::{self, Result, err};

const PACKAGES: &str = "/usr/share/packages";
const GUI_PACKAGES: &str = "/usr/share/packages-gui";
const ID: &str = "org.example.hello-tiger";

pub struct Fixtures {
    pub image: PathBuf,
}

fn tapp_name(version: &str) -> String {
    format!("hello-{version}.tapp")
}

/// Recomputes a package's trailing checksum after a test alters its bytes, so
/// the fixture reaches the signature check instead of being refused as damaged.
fn retrail(bytes: &mut [u8]) {
    use sha2::{Digest, Sha256};
    let len = bytes.len();
    let digest = Sha256::digest(&bytes[..len - 32]);
    bytes[len - 32..].copy_from_slice(&digest);
}

fn set_manifest_version(project: &Path, version: &str) -> Result<()> {
    let path = project.join("tapp.manifest");
    let text = std::fs::read_to_string(&path)?;
    let updated: Vec<String> =
        text.lines().map(|l| if l.trim_start().starts_with("version") { format!("version = {version}") } else { l.to_string() }).collect();
    std::fs::write(path, updated.join("\n") + "\n")?;
    Ok(())
}

/// Generates, builds and packages the sample app, and writes the broken packages.
pub fn prepare(release: bool) -> Result<Fixtures> {
    let dir = util::build_dir().join("apps-e2e");
    let _ = std::fs::remove_dir_all(&dir);
    let project = dir.join("hello-tiger");
    crate::sdk::generate("hello-tiger", &project)?;
    let mut resources: Vec<(String, Vec<u8>)> = Vec::new();
    let mut add = |path: String, bytes: Vec<u8>| resources.push((path, bytes));
    let v1 = crate::sdk::package_project(&project, release)?;
    let unsigned = std::fs::read(&v1)?;
    let v1_bytes = crate::trust::sign(&unsigned)?;
    add(format!("{PACKAGES}/{}", tapp_name("0.1.0")), v1_bytes.clone());
    add(format!("{GUI_PACKAGES}/hello-gui.tapp"), v1_bytes.clone());
    set_manifest_version(&project, "0.2.0")?;
    let v2 = crate::sdk::package_project(&project, release)?;
    add(format!("{PACKAGES}/{}", tapp_name("0.2.0")), crate::trust::sign(&std::fs::read(&v2)?)?);
    // Trust negative fixtures: nothing signed, signed by a key this image does
    // not trust, and altered after signing (with the checksum recomputed).
    add(format!("{PACKAGES}/unsigned.tapp"), unsigned);
    add(format!("{PACKAGES}/foreign.tapp"), crate::trust::sign_with(&std::fs::read(&v1)?, &crate::trust::foreign_key())?);
    let mut tampered = v1_bytes.clone();
    let at = tampered.windows(5).position(|window| window == b"0.1.0").ok_or("the version string is not in the package")?;
    tampered[at + 4] = b'1';
    retrail(&mut tampered);
    add(format!("{PACKAGES}/tampered.tapp"), tampered);
    // Broken packages, each wrong in a different way.
    let mut corrupt = v1_bytes.clone();
    let middle = corrupt.len() / 2;
    corrupt[middle] ^= 0x5a;
    add(format!("{PACKAGES}/corrupt.tapp"), corrupt);
    add(format!("{PACKAGES}/truncated.tapp"), v1_bytes[..v1_bytes.len() * 6 / 10].to_vec());
    // A package whose icon file is damaged (cut short): refused whole, nothing installed.
    let abi = (tiger_protocol::abi::ABI_MAJOR, tiger_protocol::abi::ABI_MINOR);
    let parsed = tiger_pkg::parse(&v1_bytes, abi).map_err(|e| e.to_string())?;
    let mut with_bad_icon: Vec<(String, Vec<u8>)> = parsed.files.iter().map(|f| (f.path.clone(), f.data.to_vec())).collect();
    for file in &mut with_bad_icon {
        if file.0 == tiger_pkg::icon::ICON_FILE {
            file.1.truncate(40);
        }
    }
    add(format!("{PACKAGES}/badicon.tapp"), tiger_pkg::build(&parsed.manifest, &with_bad_icon).map_err(|e| e.to_string())?);
    let manifest = |capabilities: Vec<String>| tiger_pkg::Manifest {
        id: "org.example.bad".to_string(),
        name: "Bad".to_string(),
        version: tiger_pkg::Version { major: 1, minor: 0, patch: 0 },
        description: String::new(),
        publisher: String::new(),
        exec: "bin/bad".to_string(),
        min_abi: (1, 12),
        capabilities,
        depends: Vec::new(),
    };
    let mut dependent_manifest = parsed.manifest.clone();
    dependent_manifest.id = "org.example.needs-base".to_string();
    dependent_manifest.name = "Needs Base".to_string();
    dependent_manifest.depends = vec!["org.example.base".to_string()];
    let dependent_files: Vec<(String, Vec<u8>)> = parsed.files.iter().map(|file| (file.path.clone(), file.data.to_vec())).collect();
    add(
        format!("{PACKAGES}/dependent.tapp"),
        crate::trust::sign(&tiger_pkg::build(&dependent_manifest, &dependent_files).map_err(|e| e.to_string())?)?,
    );
    let script = tiger_pkg::build(&manifest(Vec::new()), &[("bin/bad".to_string(), b"#!/bin/sh\necho not an executable\n".to_vec())])?;
    add(format!("{PACKAGES}/notelf.tapp"), script);
    let elf =
        std::fs::read(project.join("target/x86_64-unknown-none").join(if release { "release" } else { "debug" }).join("hello-tiger"))?;
    let privileged =
        tiger_pkg::build(&manifest(vec!["settings".to_string()]), &[("bin/bad".to_string(), elf)]).map_err(|e| e.to_string())?;
    add(format!("{PACKAGES}/privileged.tapp"), privileged);
    // The one publisher this image trusts: the validation key.
    resources.push(crate::trust::resource());
    let image = crate::build_image_with_resources(release, &[], None, &[], &[], Some("tigeros-apps.img"), &resources)?;
    Ok(Fixtures { image })
}

fn type_command(d: &mut Driver<'_>, terminal: u32, line: &str, label: &str, expected: &str) -> Result<bool> {
    focus(d, terminal)?;
    let mark = d.mark();
    d.type_line(line)?;
    Ok(d.expect(label, mark, expected))
}

fn tap(d: &mut Driver<'_>, key: &str) -> Result<()> {
    d.key_down(key)?;
    std::thread::sleep(Duration::from_millis(60));
    d.key_up(key)?;
    std::thread::sleep(Duration::from_millis(200));
    Ok(())
}

/// Opens the launcher with the mouse, types `query`, and presses Enter.
fn launch_from_search(d: &mut Driver<'_>, query: &str, matches: usize) -> Result<usize> {
    let mark = d.mark();
    d.click_at(d.layout.launcher_button)?;
    d.expect("the launcher opens", mark, "launcher opened");
    d.qmp.type_text(query)?;
    d.expect(
        &format!("the launcher search for {query:?} finds {matches} match(es)"),
        mark,
        &format!("launcher search \"{query}\" matches={matches}"),
    );
    Ok(mark)
}

pub fn run(release: bool, tcg: bool, memory_mib: u32) -> Result<()> {
    // A validation fixture at 512 MiB, not a product image: it carries the SDK
    // packages and their installed copies, so it exceeds the 128 MiB module
    // budget on purpose. `cargo xtask bootlimit` checks the product image.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let _lock = util::ValidationLock::acquire()?;
    let fixtures = prepare(release)?;
    let evidence = util::build_dir().join("validation").join("apps");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    let mut report = Report { rows: Vec::new() };
    let shots = evidence.join("screenshots");
    println!("boot 1: install, launch, update, uninstall...");
    let mut guest = crate::smoke::boot_guest(fixtures.image.clone(), data.clone(), evidence.join("serial1.log"), memory_mib, tcg, false)?;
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
        println!("boot 2: the installation survived the power cycle...");
        let mut guest = crate::smoke::boot_guest(fixtures.image, data, evidence.join("serial2.log"), memory_mib, tcg, false)?;
        let outcome = second_boot(&mut guest, &shots, &mut report);
        if let Err(error) = &outcome {
            report.check("boot 2 scenario completed", false, error.to_string());
        }
        let _ = guest.child.kill();
    }
    println!("\n{} checks, {} failed", report.rows.len(), report.failures());
    println!("evidence: {}", evidence.display());
    if report.failures() > 0 { err("the application platform scenario failed") } else { Ok(()) }
}

fn first_boot(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    std::thread::sleep(Duration::from_millis(1500));

    // 0. `run` starts an ELF program through the native fork+exec launcher.
    type_command(
        &mut d,
        terminal,
        "run hello world",
        "the Terminal launches a child through fork+exec",
        "via fork+exec launcher: /bin/c-hello.elf",
    )?;

    // 1. Nothing is installed yet, and no broken package changes that.
    type_command(&mut d, terminal, "apps", "a fresh system has no installed applications", "apps: 0 installed, 0 incomplete")?;
    for (name, why) in [
        ("corrupt", "the package is damaged"),
        ("truncated", "the package is incomplete"),
        ("notelf", "cannot run on TigerOS"),
        ("privileged", "asks for the"),
        ("badicon", "icon is invalid"),
        ("unsigned", "not signed by any trusted publisher"),
        ("foreign", "no trusted publisher signed this package"),
        ("tampered", "no trusted publisher signed this package"),
        ("dependent", "needs org.example.base"),
    ] {
        type_command(&mut d, terminal, &format!("install {PACKAGES}/{name}.tapp"), &format!("the {name} package is refused: {why}"), why)?;
    }
    let log = d.guest.log();
    d.report.check("no broken package was installed", !log.contains("installer: installed"), "");
    type_command(&mut d, terminal, "apps", "the broken packages left nothing behind", "apps: 0 installed, 0 incomplete")?;

    // 2. Double-click a package in Tiger Files: the installer opens and installs it.
    type_command(&mut d, terminal, &format!("open files {GUI_PACKAGES}"), "Tiger Files opens the package folder", "gui: attached")?;
    std::thread::sleep(Duration::from_millis(1500));
    let files = latest_window(&d.guest.log(), "Tiger Files").ok_or("no Tiger Files window")?;
    let (fx, fy, _, _) = d.frame(files)?;
    let mark = d.mark();
    d.double_click_at((fx + 1 + 150 + 180, fy + d.layout.title_h + 48 + 28 + 15))?;
    d.expect("double-clicking a .tapp in Files opens it in Tiger Apps", mark, "open package");
    std::thread::sleep(Duration::from_millis(1500));
    d.shot("a01-installer-review")?;
    let installer = latest_window(&d.guest.log(), "Tiger Apps").ok_or("the installer window did not open")?;
    focus(&mut d, installer)?;
    let mark = d.mark();
    tap(&mut d, "ret")?;
    d.expect("the installer installs the reviewed package", mark, &format!("installer: installed {ID} 0.1.0"));
    std::thread::sleep(Duration::from_millis(800));
    d.shot("a02-installer-done")?;
    type_command(&mut d, terminal, "apps", "the application is registered", "apps: 1 installed, 0 incomplete")?;

    // 3. The launcher shows the package's own icon; Ctrl+P pins it to the dock;
    // Enter launches it, and its window works.
    launch_from_search(&mut d, "hello", 1)?;
    std::thread::sleep(Duration::from_millis(600));
    let shot = d.shot("a03a-launcher-icon")?;
    let (icon_x, icon_y) = (d.layout.launcher_row0.0 - 138, d.layout.launcher_row0.1);
    let [r, g, b] = shot.pixel(icon_x as usize, icon_y as usize);
    d.report.check(
        "the launcher row shows the package's orange icon, not the generic one",
        r > 180 && (90..200).contains(&g) && b < 110,
        format!("pixel at ({icon_x},{icon_y}) = {r},{g},{b}"),
    );
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "p"], 40)?;
    d.expect("Ctrl+P in the launcher pins the application to the dock", mark, &format!("desktop: dock: pinned {ID}"));
    d.expect("the dock shows the new pin after the defaults", mark, "desktop: dock pins: Tiger Files, Tiger Terminal, Hello Tiger");
    std::thread::sleep(Duration::from_millis(500));
    let mark = d.mark();
    d.qmp.send_key(&["ret"], 20)?;
    d.expect("the launcher starts the installed application", mark, &format!("launcher: open installed app {ID}"));
    d.expect("the application opens its window", mark, "hello-tiger WINDOW 480x320");
    std::thread::sleep(Duration::from_millis(1200));
    let app = latest_window(&d.guest.log(), "Hello Tiger").ok_or("the installed app has no window")?;
    d.shot("a03-installed-app")?;
    let (ax, ay, _, _) = d.frame(app)?;
    let mark = d.mark();
    d.click_at((ax + 1 + 120, ay + d.layout.title_h + 170))?;
    d.expect("the installed application receives mouse input", mark, "hello-tiger CLICK");

    // 4. Same version again is refused; an update replaces it.
    type_command(
        &mut d,
        terminal,
        &format!("install {PACKAGES}/{}", tapp_name("0.1.0")),
        "installing the same version again is refused",
        "already installed",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("install {PACKAGES}/{}", tapp_name("0.2.0")),
        "a newer package updates the application",
        &format!("installer: installed {ID} 0.2.0"),
    )?;
    focus(&mut d, app)?;
    let mark = d.mark();
    tap(&mut d, "esc")?;
    d.expect("the application closes on request", mark, &format!("{ID} status=0"));
    std::thread::sleep(Duration::from_millis(800));

    // 5. Uninstall from the Tiger Apps window (two clicks: the second confirms).
    type_command(&mut d, terminal, "open apps", "the application manager opens", "gui: attached")?;
    std::thread::sleep(Duration::from_millis(1500));
    let manager = latest_window(&d.guest.log(), "Tiger Apps").ok_or("no Tiger Apps window")?;
    let (mx, my, _, _) = d.frame(manager)?;
    d.shot("a04-manager")?;
    let uninstall = (mx + 1 + 20 + 600 - 112 + 50, my + d.layout.title_h + 64 + 12 + 9 + 16);
    d.click_at(uninstall)?;
    std::thread::sleep(Duration::from_millis(500));
    let mark = d.mark();
    d.click_at(uninstall)?;
    d.expect("the second click confirms the uninstall", mark, &format!("installer: uninstalled {ID}"));
    d.expect("the dock drops the pin of the uninstalled application", mark, "desktop: dock: removed 1 pin(s) whose application is gone");
    type_command(&mut d, terminal, "apps", "the application is gone from the registry", "apps: 0 installed, 0 incomplete")?;
    launch_from_search(&mut d, "hello", 0)?;
    tap(&mut d, "esc")?;

    // 6. Reinstall, pin it again, then power off for the persistence check.
    type_command(
        &mut d,
        terminal,
        &format!("install {PACKAGES}/{}", tapp_name("0.1.0")),
        "the application can be installed again, and the Terminal names the verified publisher",
        "signed by TigerOS Test Publisher",
    )?;
    launch_from_search(&mut d, "hello", 1)?;
    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "p"], 40)?;
    d.expect("the application is pinned again", mark, &format!("desktop: dock: pinned {ID}"));
    tap(&mut d, "esc")?;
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
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    std::thread::sleep(Duration::from_millis(1500));
    type_command(&mut d, terminal, "apps", "after a reboot the application is still installed", "apps: 1 installed, 0 incomplete")?;
    launch_from_search(&mut d, "hello", 1)?;
    let mark = d.mark();
    d.qmp.send_key(&["ret"], 20)?;
    d.expect("after a reboot it still launches from the launcher", mark, "hello-tiger WINDOW 480x320");
    std::thread::sleep(Duration::from_millis(1200));
    d.shot("a05-after-reboot")?;
    let log = d.guest.log();
    d.report.check("the interrupted-install recovery pass found nothing to clean", !log.contains("cleaned up"), "");
    d.report.check(
        "the dock pin survived the reboot",
        log.contains("desktop: dock pins: Tiger Files, Tiger Terminal, Hello Tiger"),
        log.lines().filter(|l| l.contains("dock pins")).collect::<Vec<_>>().join(" | "),
    );
    d.shot("a06-dock-after-reboot")?;
    Ok(())
}

/// `cargo xtask app-run`: install and launch one package.
pub fn run_single(package: PathBuf, id: &str, name: &str, tcg: bool, memory_mib: u32, data_mib: u32, release: bool) -> Result<()> {
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let _lock = util::ValidationLock::acquire()?;
    let file = package.file_name().ok_or("bad package path")?.to_string_lossy().into_owned();
    let resources = vec![(format!("{PACKAGES}/{file}"), crate::trust::sign(&std::fs::read(&package)?)?), crate::trust::resource()];
    let image = crate::build_image_with_resources(release, &[], None, &[], &[], Some("tigeros-app-run.img"), &resources)?;
    let evidence = util::build_dir().join("validation").join("app-run");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, data_mib)?;
    let mut guest = crate::smoke::boot_guest(image, data, evidence.join("serial.log"), memory_mib, tcg, false)?;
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
        let ok = type_command(
            &mut d,
            terminal,
            &format!("install {PACKAGES}/{file}"),
            "the package installs",
            &format!("installer: installed {id}"),
        )?;
        if ok {
            launch_from_search(&mut d, name.replace('-', " ").split(' ').next().unwrap_or(name), 1)?;
            let mark = d.mark();
            d.qmp.send_key(&["ret"], 20)?;
            d.expect("the application starts and opens a window", mark, &format!("{name} WINDOW"));
            std::thread::sleep(Duration::from_millis(1500));
            d.shot("app-run")?;
        }
        Ok(())
    })();
    if let Err(error) = outcome {
        report.check("scenario completed", false, error.to_string());
    }
    let _ = guest.child.kill();
    println!("\n{} checks, {} failed; screenshot in {}", report.rows.len(), report.failures(), evidence.join("screenshots").display());
    if report.failures() > 0 { err("app-run failed") } else { Ok(()) }
}
