//! `cargo xtask app-store <app>`: an optional desktop application supplied by a
//! signed package instead of the boot image.
//!
//! The gate is the acceptance test for the installed-package launch path. It
//! builds the product image twice: once as shipped, and once with the chosen
//! application's ELF deliberately left out of `/bin`. The second image is
//! booted with a prepared data disk that carries the application's signed
//! `.sapp` under `/home/packages`. The guest then:
//!
//! 1. installs the package with the ordinary `install` command,
//! 2. opens the application through the ordinary launcher path (`open help`),
//!    which has no `/bin` copy and must resolve the installed package,
//! 3. restarts and opens it again, so the install survives a reboot,
//! 4. uninstalls it and opens it again, which must fail with the package name
//!    rather than a generic missing-executable error.
//!
//! The two initramfs sizes are printed together, so the boot-image saving for
//! the omitted application is measured rather than asserted.

use std::path::{Path, PathBuf};
use std::time::Duration;

use stoat_vfs::FileSystem;

use crate::qemu::Qmp;
use crate::scenario::{find_window, parse_layout};
use crate::scenario02::focus;
use crate::smoke::{Guest, Report};
use crate::util::{self, Result};

/// Where the prepared data disk carries the package. The data disk is mounted
/// at `/home`, so a disk path `/packages/x.sapp` is `/home/packages/x.sapp`.
const DISK_PACKAGES: &str = "/packages";

/// An application this gate can install instead of boot.
struct App {
    /// The userspace binary name, which is also the `/bin` file the image omits.
    binary: &'static str,
    /// The signed package id, which is the installed directory name too.
    id: &'static str,
    name: &'static str,
    description: &'static str,
    /// The Terminal command that opens it and the window title it creates.
    open: &'static str,
    title: &'static str,
}

const APPS: &[App] = &[
    App {
        binary: "stoat-help",
        id: "stoat-help",
        name: "Help",
        description: "Guides, keyboard shortcuts and package documentation",
        open: "open help",
        title: "Help",
    },
    App {
        binary: "stoat-calculator",
        id: "stoat-calculator",
        name: "Calculator",
        description: "Arithmetic with keyboard and pointer input",
        open: "open calculator",
        title: "Calculator",
    },
    App {
        binary: "stoat-about",
        id: "stoat-about",
        name: "About",
        description: "System information and StoatOS version details",
        open: "open about",
        title: "System Information",
    },
];

fn abi() -> (u32, u32) {
    (stoat_protocol::abi::ABI_MAJOR, stoat_protocol::abi::ABI_MINOR)
}

/// Builds and signs the application's package with the validation publisher,
/// exactly as the security tools are packaged.
fn package(app: &App, release: bool) -> Result<PathBuf> {
    let apps = crate::build_userspace(release)?;
    let (_, elf) =
        apps.iter().find(|(name, _)| *name == app.binary).ok_or_else(|| format!("{} was not built by the userspace build", app.binary))?;
    let manifest = stoat_pkg::Manifest {
        id: app.id.to_string(),
        name: app.name.to_string(),
        version: stoat_pkg::Version::parse("1.0.0").expect("a valid version"),
        description: app.description.to_string(),
        publisher: String::from("StoatOS"),
        exec: format!("bin/{}.elf", app.binary),
        min_abi: abi(),
        capabilities: Vec::new(),
        depends: Vec::new(),
    };
    let files = vec![(format!("bin/{}.elf", app.binary), std::fs::read(elf)?)];
    let unsigned = stoat_pkg::build(&manifest, &files).map_err(|error| format!("cannot build the package: {error}"))?;
    let signed = crate::trust::sign(&unsigned)?;
    let parsed = stoat_pkg::parse(&signed, abi()).map_err(|error| format!("the package fails validation: {error}"))?;
    let out = util::build_dir().join("packages");
    std::fs::create_dir_all(&out)?;
    let path = out.join(format!("{}-1.0.0.sapp", app.id));
    std::fs::write(&path, &signed)?;
    println!(
        "app package: {} ({} KiB, id {}, exec {}, sha256 {})",
        path.display(),
        signed.len() / 1024,
        parsed.manifest.id,
        parsed.manifest.exec,
        &stoat_pkg::hex(&parsed.body_digest)[..16]
    );
    Ok(path)
}

/// Creates every component of `path` in the seed, because `create_dir` does not
/// create parents.
fn ensure_dir(seed: &mut stoat_vfs::ramfs::RamFs, path: &str) -> Result<()> {
    let mut so_far = String::new();
    for part in path.split('/').filter(|part| !part.is_empty()) {
        so_far.push('/');
        so_far.push_str(part);
        match seed.create_dir(&so_far) {
            Ok(()) => {}
            Err(stoat_vfs::VfsError::AlreadyExists) => {}
            Err(error) => return Err(format!("seeding {so_far}: {error}").into()),
        }
    }
    Ok(())
}

fn add_tree(seed: &mut stoat_vfs::ramfs::RamFs, dir: &Path, prefix: &str) -> Result<()> {
    ensure_dir(seed, prefix)?;
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let target = format!("{prefix}/{name}");
        if path.is_dir() {
            add_tree(seed, &path, &target)?;
        } else {
            seed.write_file(&target, &std::fs::read(&path)?).map_err(|error| format!("seeding {target}: {error}"))?;
        }
    }
    Ok(())
}

/// Prepares a brand-new data disk: the same `/home` seed the kernel would copy
/// into a blank disk, plus the application package under `/packages`.
///
/// A real installation medium would place the same payload on the target's
/// data volume; this is the host-side equivalent, and it is why the boot image
/// can be built without the application.
fn prepare_data_disk(disk: &Path, package_name: &str, package_bytes: &[u8]) -> Result<()> {
    crate::image::ensure_data_image_mib(disk, 128)?;
    let mut seed = stoat_vfs::ramfs::RamFs::new();
    add_tree(&mut seed, &util::repo_root().join("assets/initramfs/home"), "")?;
    ensure_dir(&mut seed, DISK_PACKAGES)?;
    seed.write_file(&format!("{DISK_PACKAGES}/{package_name}"), package_bytes).map_err(|error| format!("seeding the package: {error}"))?;
    let file = std::fs::OpenOptions::new().read(true).write(true).open(disk)?;
    let mounted =
        stoat_vfs::cowfs::mount(crate::image::FileDisk { file }, seed).map_err(|error| format!("preparing the data disk: {error}"))?;
    drop(mounted);
    Ok(())
}

fn boot(image: &Path, data: &Path, serial: &Path, memory_mib: u32, tcg: bool) -> Result<Guest> {
    crate::smoke::boot_guest(image.to_path_buf(), data.to_path_buf(), serial.to_path_buf(), memory_mib, tcg, false)
}

pub fn run(opts: &crate::Options) -> Result<()> {
    let wanted = opts.positional.first().map(String::as_str).unwrap_or("help");
    let app =
        APPS.iter().find(|app| app.binary == wanted || app.id == wanted || app.name.eq_ignore_ascii_case(wanted)).ok_or_else(|| {
            format!("app-store does not know {wanted:?}; available: {}", APPS.iter().map(|app| app.binary).collect::<Vec<_>>().join(", "))
        })?;
    let _lock = util::ValidationLock::acquire()?;
    let package = package(app, opts.release)?;
    let package_name = package.file_name().ok_or("bad package path")?.to_string_lossy().into_owned();
    let package_bytes = std::fs::read(&package)?;
    let memory_mib = opts.memory_mib.unwrap_or(512);

    // Measure the shipped composition and the same composition without the
    // application, on the same tree and profile, so the printed difference is
    // the application's real cost in the boot module.
    // The package above is signed by the validation publisher, so these images
    // trust exactly that key and nothing else. This is the same trust resource
    // the security-tool gates install; a production image keeps its own list.
    let resources = [crate::trust::resource()];
    crate::set_image_profile(crate::ImageProfile::Product);
    // The shipped image is only built to measure against; the guest boots the
    // image with the application omitted.
    let _product_image =
        crate::build_image_with_resources(opts.release, &[], None, &[], &[], Some("stoatos-appstore-product.img"), &resources)?;
    let product_kib = std::fs::metadata(util::build_dir().join("initramfs.tar"))?.len() / 1024;
    crate::omit_app(app.binary);
    let image = crate::build_image_with_resources(opts.release, &[], None, &[], &[], Some("stoatos-appstore.img"), &resources)?;
    let omitted_kib = std::fs::metadata(util::build_dir().join("initramfs.tar"))?.len() / 1024;
    println!(
        "boot image without {}: initramfs {} KiB (shipped {} KiB, saved {} KiB); {} KiB package on the data disk",
        app.name,
        omitted_kib,
        product_kib,
        product_kib.saturating_sub(omitted_kib),
        package_bytes.len() / 1024
    );

    let evidence = util::build_dir().join("validation").join("app-store");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    prepare_data_disk(&data, &package_name, &package_bytes)?;

    let mut report = Report { rows: Vec::new() };
    println!("boot 1: install {} from the data disk and open it...", app.name);
    let first = boot_once(&image, &data, &evidence, 1, app, &package_name, memory_mib, opts.tcg, &mut report);
    if let Err(error) = &first {
        report.check("boot 1 scenario completed", false, error.to_string());
    }
    if first.is_err() {
        return finish(&report, &evidence, "the installed-package launch failed");
    }

    println!("boot 2: the same package after a full restart...");
    let second = boot_again(&image, &data, &evidence, app, memory_mib, opts.tcg, &mut report);
    if let Err(error) = &second {
        report.check("boot 2 scenario completed", false, error.to_string());
    }
    finish(&report, &evidence, "the installed package did not survive a restart")
}

fn driver<'a>(guest: &'a mut Guest, evidence: &Path, report: &'a mut Report) -> Result<crate::scenario::Driver<'a>> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    if find_window(&log, "Terminal").is_none() {
        return Err("the startup Terminal window is missing".into());
    }
    let qmp = Qmp::from_child(&mut guest.child)?;
    Ok(crate::scenario::Driver { guest, qmp, layout, shots: evidence.join("screenshots"), report })
}

fn boot_once(
    image: &Path,
    data: &Path,
    evidence: &Path,
    run: u32,
    app: &App,
    package_name: &str,
    memory_mib: u32,
    tcg: bool,
    report: &mut Report,
) -> Result<()> {
    let mut guest = boot(image, data, &evidence.join(format!("serial{run}.log")), memory_mib, tcg)?;
    let result = (|| -> Result<()> {
        let mut d = driver(&mut guest, evidence, report)?;
        let terminal = find_window(&d.guest.log(), "Terminal").ok_or("Terminal window id missing")?;
        focus(&mut d, terminal)?;

        // Install through the ordinary command, from the prepared data disk.
        let mark = d.mark();
        d.type_line(&format!("install /home{}/{package_name}", DISK_PACKAGES))?;
        d.expect("the package installs from the data disk", mark, &format!("installer: installed {}", app.id));
        d.shot(&format!("app-store-{run}-installed"))?;

        // Open it exactly as a user would. There is no /bin copy in this image.
        let mark = d.mark();
        d.type_line(app.open)?;
        d.expect("the package executable starts through the launcher path", mark, &format!("launched {} as isolated pid=", app.binary));
        d.expect("the kernel records the installed application", mark, &format!("launched installed app {}", app.id));
        d.expect("its window is attached", mark, &format!("wm: open window "));
        let log = d.guest.log();
        if let Some(window) = latest_window(&log, app.title) {
            d.report.check("the installed application opens its own window", true, format!("window {window} {}", app.title));
        } else {
            d.report.check("the installed application opens its own window", false, format!("no {} window", app.title));
        }
        d.shot(&format!("app-store-{run}-opened"))?;
        Ok(())
    })();
    let log = guest.log();
    let _ = std::fs::write(evidence.join(format!("serial{run}.log")), &log);
    let _ = guest.child.kill();
    let _ = guest.child.wait();
    result
}

fn boot_again(image: &Path, data: &Path, evidence: &Path, app: &App, memory_mib: u32, tcg: bool, report: &mut Report) -> Result<()> {
    let mut guest = boot(image, data, &evidence.join("serial-reboot.log"), memory_mib, tcg)?;
    let result = (|| -> Result<()> {
        let mut d = driver(&mut guest, evidence, report)?;
        let terminal = find_window(&d.guest.log(), "Terminal").ok_or("Terminal window id missing")?;
        focus(&mut d, terminal)?;
        let mark = d.mark();
        d.type_line(app.open)?;
        d.expect(
            "the installed application opens after a full restart without reinstalling",
            mark,
            &format!("launched {} as isolated pid=", app.binary),
        );
        d.shot("app-store-02-reboot")?;

        // Opening the application focused it, so commands go back to the
        // Terminal before removal is typed.
        focus(&mut d, terminal)?;

        // Removal must also remove the launcher's ability to start it, and the
        // failure must name the package rather than a bare missing file.
        let mark = d.mark();
        d.type_line(&format!("uninstall {}", app.id))?;
        d.expect("the package uninstalls", mark, &format!("installer: uninstalled {}", app.id));
        let mark = d.mark();
        d.type_line(app.open)?;
        d.expect(
            "opening it again fails with the package name",
            mark,
            &format!("cannot launch {}: {} isn't installed. Install the {} package from Apps.", app.name, app.name, app.name),
        );
        Ok(())
    })();
    let log = guest.log();
    let _ = std::fs::write(evidence.join("serial-reboot.log"), &log);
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
    let mut text = format!("StoatOS installed-application gate: {} checks, {} failed\n", report.rows.len(), report.failures());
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
