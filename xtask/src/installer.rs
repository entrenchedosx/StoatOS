//! `cargo xtask install-test`: the graphical-installer-to-reboot acceptance gate.
//!
//! Boot 1 is the installer live medium with a freshly created, zero-filled SATA
//! target. The driver opens Install StoatOS through the real launcher search,
//! advances its graphical pages with keyboard input, acknowledges the
//! destructive confirmation and starts the install. The guest verifies every
//! written sector by reading it back. After shutdown the host also checks that
//! the target is byte-identical to the installable image.
//!
//! Boot 2 attaches that target as the normal boot disk with the same data disk.
//! It must reach StoatGlass without the installer medium, read the persistence
//! marker through Notes, and Boot 3 must read the same marker again after
//! a complete VM restart.
//!
//! Every disk is a newly created file under `build/validation`; no host block
//! device or existing virtual disk is touched.

use std::path::Path;
use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::verify_userspace;
use crate::smoke::{Guest, Report};
use crate::util::{self, Result, err};

const PROOF: &str = "/home/stoat/installer-proof.txt";
/// "installed by the StoatOS graphical installer\n"
const PROOF_BYTES: usize = 45;

pub fn run(release: bool, tcg: bool, memory_mib: u32) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let (installer_image, install_image) = crate::build_installer_images(release, &[], None)?;
    let install_bytes = std::fs::read(&install_image)?;
    let evidence = util::build_dir().join("validation").join(format!(
        "installer-{}-{}-{memory_mib}m",
        if release { "release" } else { "debug" },
        if tcg { "tcg" } else { "auto" }
    ));
    let mut run = 1;
    let mut evidence = evidence.clone();
    while evidence.exists() {
        run += 1;
        evidence = evidence.with_file_name(format!("{}-run{run}", evidence.file_name().unwrap_or_default().to_string_lossy()));
    }
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let shots = evidence.join("screenshots");

    // A brand-new target, exactly the image size so its backup GPT sits at the
    // disk end. This file has never held user data and is not a host device.
    let target = evidence.join("install-target.img");
    let target_file = std::fs::File::create(&target)?;
    target_file.set_len(install_bytes.len() as u64)?;
    drop(target_file);
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;

    let mut report = Report { rows: Vec::new() };
    println!(
        "installer: live medium {} MiB, installed image {} MiB, target {}",
        std::fs::metadata(&installer_image)?.len() / (1024 * 1024),
        install_bytes.len() / (1024 * 1024),
        target.display()
    );

    let live = run_live(&installer_image, &data, &target, &shots, memory_mib, tcg, &mut report);
    if let Err(error) = &live {
        report.check("graphical install completed", false, error.to_string());
    }
    if live.is_ok() {
        let written = std::fs::read(&target)?;
        let identical = written == install_bytes;
        report.check("the installed disk is byte-identical to the installable image", identical, format!("{} bytes", written.len()));
        if !identical {
            return finish(&report, &evidence, "the target differs after the installer reported verification");
        }
    } else {
        return finish(&report, &evidence, "the graphical install did not complete");
    }

    // Destructive safety: a target that already has a partition table and one
    // too small for the image must both be identified and refused without a
    // single write. These are real SATA images, not mocked device tables.
    let protected = evidence.join("protected-existing-gpt.img");
    std::fs::copy(&install_image, &protected)?;
    let protected_before = std::fs::read(&protected)?;
    if let Err(error) = run_refusal(
        RefusalCase {
            installer_image: &installer_image,
            data: &data,
            target: &protected,
            shots: &shots,
            label: "existing partition table",
            expected: "blank=false",
        },
        memory_mib,
        tcg,
        &mut report,
    ) {
        report.check("the installer refused an existing partition table", false, error.to_string());
        return finish(&report, &evidence, "the existing-partition refusal did not complete");
    }
    report.check("the existing-partition target was not modified", std::fs::read(&protected)? == protected_before, "");

    let small = evidence.join("undersized-target.img");
    let small_file = std::fs::File::create(&small)?;
    small_file.set_len(4 * 1024 * 1024)?;
    drop(small_file);
    let small_before = std::fs::read(&small)?;
    if let Err(error) = run_refusal(
        RefusalCase {
            installer_image: &installer_image,
            data: &data,
            target: &small,
            shots: &shots,
            label: "undersized target",
            expected: "sectors=8192",
        },
        memory_mib,
        tcg,
        &mut report,
    ) {
        report.check("the installer refused an undersized target", false, error.to_string());
        return finish(&report, &evidence, "the undersized-target refusal did not complete");
    }
    report.check("the undersized target was not modified", std::fs::read(&small)? == small_before, "");
    if report.failures() != 0 {
        return finish(&report, &evidence, "a destructive-safety check failed");
    }

    for boot in 1..=2 {
        let serial = evidence.join(if boot == 1 { "installed-serial.log" } else { "installed-reboot-serial.log" });
        let label = if boot == 1 { "installed system" } else { "installed system after another restart" };
        println!("booting {label}...");
        let mut guest = match crate::smoke::boot_guest(target.clone(), data.clone(), serial.clone(), memory_mib, tcg, true) {
            Ok(guest) => guest,
            Err(error) => {
                report.check(&format!("{label} boot"), false, error.to_string());
                break;
            }
        };
        let outcome = installed_boot(&mut guest, &shots, boot, &mut report);
        let log = guest.log();
        let _ = std::fs::write(&serial, &log);
        if let Err(error) = &outcome {
            report.check(&format!("{label} acceptance"), false, error.to_string());
            for line in log.lines().rev().take(30).collect::<Vec<_>>().into_iter().rev() {
                println!("{line}");
            }
        }
        // Guest::drop terminates this QEMU and releases the disk handles before
        // the next boot opens the same persistent image.
        drop(guest);
        if outcome.is_err() || report.failures() != 0 {
            break;
        }
    }
    if report.failures() == 0
        && let Err(error) = verify_legacy_home(&target, &evidence, memory_mib, tcg, &mut report)
    {
        report.check("existing installation migration", false, error.to_string());
    }
    finish(&report, &evidence, "installer acceptance failed")
}

fn verify_legacy_home(image: &Path, evidence: &Path, memory_mib: u32, tcg: bool, report: &mut Report) -> Result<()> {
    use stoat_vfs::FileSystem;
    use stoat_vfs::snapshot::{BlockDevice, crc32};

    let path = evidence.join("legacy-data.img");
    // A blank file, not a provisioned volume: `cowfs::mount` writes the seed
    // below only when it formats a truly blank disk. The image helper formats
    // and provisions the volumes it creates, so it would swallow this seed.
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
    file.set_len(16 * 1024 * 1024)?;
    file.sync_all()?;
    drop(file);
    let open = || std::fs::OpenOptions::new().read(true).write(true).open(&path).map(|file| crate::image::FileDisk { file });
    let mut seed = stoat_vfs::ramfs::RamFs::new();
    let proof = b"previously saved document\n";
    seed.create_dir("/tiger").map_err(|error| error.to_string())?;
    seed.create_dir("/tiger/Documents").map_err(|error| error.to_string())?;
    seed.write_file("/tiger/Documents/migration-proof.txt", proof).map_err(|error| error.to_string())?;
    seed.write_file("/tiger/tiger-desktop.conf", b"clock_24h=false\n").map_err(|error| error.to_string())?;
    drop(stoat_vfs::cowfs::mount(open()?, seed).map_err(|error| error.to_string())?);
    let mut disk = open()?;
    for sector in 0..2 {
        let mut header = [0; 512];
        disk.read_sector(sector, &mut header).map_err(|error| error.to_string())?;
        header[..8].copy_from_slice(b"TIGRCOW2");
        let checksum = crc32(&header[..52]);
        header[52..56].copy_from_slice(&checksum.to_le_bytes());
        disk.write_sector(sector, &header).map_err(|error| error.to_string())?;
    }
    disk.flush().map_err(|error| error.to_string())?;
    drop(disk);

    for boot in 1..=2 {
        let serial = evidence.join(format!("migration-boot{boot}.log"));
        let mut guest = crate::smoke::boot_guest(image.to_path_buf(), path.clone(), serial, memory_mib, tcg, true)?;
        guest.wait_for("desktop ready", Duration::from_secs(120))?;
        guest.wait_for("clock 12-hour", Duration::from_secs(30))?;
        let mut qmp = Qmp::from_child(&mut guest.child)?;
        let mark = guest.log().len();
        qmp.send_key(&["ctrl", "alt", "t"], 30)?;
        guest.wait_after(mark, "wm: open window", Duration::from_secs(60))?;
        qmp.type_text("open notes /home/stoat/Documents/migration-proof.txt")?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(
            mark,
            &format!("notes: opened /home/stoat/Documents/migration-proof.txt ({} bytes)", proof.len()),
            Duration::from_secs(60),
        )?;
        qmp.quit();
        let _ = guest.child.wait();
        let disk = stoat_vfs::cowfs::mount(open()?, stoat_vfs::ramfs::RamFs::new()).map_err(|error| error.to_string())?;
        let document = disk.read_file("/stoat/Documents/migration-proof.txt").map_err(|error| error.to_string())?;
        report.check(&format!("legacy document and settings are available on boot {boot}"), document == proof, "");
    }
    Ok(())
}

pub fn migration_test(image: Option<&Path>, tcg: bool, memory_mib: u32) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let default_image = util::build_dir().join("stoatos-install.img");
    let image = image.unwrap_or(&default_image).canonicalize()?;
    let validation = util::build_dir().join("validation");
    std::fs::create_dir_all(&validation)?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis();
    let evidence = validation.join(format!("home-migration-{stamp}"));
    std::fs::create_dir(&evidence)?;
    let mut report = Report { rows: Vec::new() };
    if let Err(error) = verify_legacy_home(&image, &evidence, memory_mib, tcg, &mut report) {
        report.check("existing installation migration", false, error.to_string());
    }
    finish(&report, &evidence, "existing installation migration failed")
}

fn run_live(
    installer_image: &Path,
    data: &Path,
    target: &Path,
    shots: &Path,
    memory_mib: u32,
    tcg: bool,
    report: &mut Report,
) -> Result<()> {
    let serial = shots.parent().unwrap_or(Path::new(".")).join("installer-serial.log");
    let mut guest = crate::smoke::boot_guest_with_sata(
        installer_image.to_path_buf(),
        data.to_path_buf(),
        target.to_path_buf(),
        serial.clone(),
        memory_mib,
        tcg,
        true,
    )?;
    let mut qmp = Qmp::from_child(&mut guest.child)?;
    let result = (|| -> Result<()> {
        guest.wait_for("desktop ready", Duration::from_secs(240))?;
        verify_userspace(&mut guest, report)?;
        report.check("the installer live medium booted StoatGlass", true, "");
        let mark = guest.log().len();

        // The same launcher search a user performs; no hidden command channel.
        qmp.send_key(&["meta_l"], 30)?;
        qmp.type_text("installer")?;
        guest.wait_after(mark, "launcher search \"installer\" matches=1", Duration::from_secs(30))?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: os installer opened", Duration::from_secs(60))?;
        guest.wait_after(mark, "installer: page welcome", Duration::from_secs(10))?;
        report.check("Install StoatOS opened from the graphical launcher", true, "");

        qmp.screendump(&shots.join("installer-welcome.png"), "png")?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: page locale", Duration::from_secs(10))?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: page hardware", Duration::from_secs(10))?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: page edition", Duration::from_secs(10))?;
        report.check(
            "the installer offers the Desktop and Security editions",
            guest.log().contains("security_source_bytes=") && !guest.log().contains("security_source_bytes=0"),
            "",
        );
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: page target", Duration::from_secs(20))?;
        let target_log = guest.log();
        let target_line = target_log.lines().rev().find(|line| line.contains("installer: target sectors=")).unwrap_or("").to_string();
        report.check(
            "the installer found the blank writable target",
            target_line.contains("blank=true") && target_line.contains("writable=true"),
            target_line,
        );
        qmp.screendump(&shots.join("installer-target.png"), "png")?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: page confirm", Duration::from_secs(10))?;
        qmp.send_key(&["spc"], 30)?;
        guest.wait_after(mark, "installer: confirmation armed=true", Duration::from_secs(10))?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: install started", Duration::from_secs(20))?;
        report.check("the installer required and received explicit confirmation", true, "");
        guest.wait_after(mark, "installer: write complete", Duration::from_secs(300))?;
        guest.wait_after(mark, "installer: verify complete", Duration::from_secs(300))?;
        guest.wait_after(mark, "installer: installed ", Duration::from_secs(60))?;
        report.check("the guest verified every sector it wrote", true, "");
        qmp.screendump(&shots.join("installer-complete.png"), "png")?;
        Ok(())
    })();
    let log = guest.log();
    let _ = std::fs::write(&serial, &log);
    qmp.quit();
    let _ = guest.child.wait();
    drop(guest);
    if let Err(error) = &result {
        for line in log.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev() {
            println!("{line}");
        }
        return Err(format!("{error}").into());
    }
    Ok(())
}

/// Opens the live installer against a target that must be refused. The guest
/// must reach the target page, log the measured reason, and stay out of the
/// installation state. The host independently checks the file did not change.
struct RefusalCase<'a> {
    installer_image: &'a Path,
    data: &'a Path,
    target: &'a Path,
    shots: &'a Path,
    label: &'a str,
    expected: &'a str,
}

fn run_refusal(case: RefusalCase<'_>, memory_mib: u32, tcg: bool, report: &mut Report) -> Result<()> {
    let serial = case.shots.parent().unwrap_or(Path::new(".")).join(format!("refusal-{}.log", case.label.replace(' ', "-")));
    let mut guest = crate::smoke::boot_guest_with_sata(
        case.installer_image.to_path_buf(),
        case.data.to_path_buf(),
        case.target.to_path_buf(),
        serial.clone(),
        memory_mib,
        tcg,
        true,
    )?;
    let mut qmp = Qmp::from_child(&mut guest.child)?;
    let result = (|| -> Result<()> {
        guest.wait_for("desktop ready", Duration::from_secs(240))?;
        let mark = guest.log().len();
        qmp.send_key(&["meta_l"], 30)?;
        qmp.type_text("installer")?;
        guest.wait_after(mark, "launcher search \"installer\" matches=1", Duration::from_secs(30))?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: page welcome", Duration::from_secs(60))?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: page locale", Duration::from_secs(10))?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: page hardware", Duration::from_secs(10))?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: page edition", Duration::from_secs(10))?;
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: page target", Duration::from_secs(20))?;
        let log = guest.log();
        let target_line = log.lines().rev().find(|line| line.contains("installer: target sectors=")).unwrap_or("").to_string();
        report.check(&format!("the installer identified the {}", case.label), target_line.contains(case.expected), target_line.clone());
        if !target_line.contains(case.expected) {
            return Err(format!("target report did not contain {:?}: {target_line}", case.expected).into());
        }
        qmp.send_key(&["ret"], 30)?;
        guest.wait_after(mark, "installer: cannot continue", Duration::from_secs(10))?;
        std::thread::sleep(Duration::from_millis(400));
        let after = guest.log();
        let tail = after.get(mark..).unwrap_or("");
        if tail.contains("installer: install started") || tail.contains("installer: write complete") {
            return Err(format!("the {} reached the destructive path", case.label).into());
        }
        report.check(&format!("the installer did not write to the {}", case.label), true, "no install started");
        qmp.screendump(&case.shots.join(format!("refusal-{}.png", case.label.replace(' ', "-"))), "png")?;
        Ok(())
    })();
    let log = guest.log();
    let _ = std::fs::write(&serial, &log);
    qmp.quit();
    let _ = guest.child.wait();
    drop(guest);
    if let Err(error) = &result {
        for line in log.lines().rev().take(30).collect::<Vec<_>>().into_iter().rev() {
            println!("{line}");
        }
        return Err(format!("{error}").into());
    }
    Ok(())
}

fn installed_boot(guest: &mut Guest, shots: &Path, boot: u32, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(240))?;
    verify_userspace(guest, report)?;
    report.check(
        if boot == 1 {
            "the installed disk booted StoatGlass without the installation medium"
        } else {
            "the installed disk booted StoatGlass again after a complete restart"
        },
        true,
        "",
    );
    let mut qmp = Qmp::from_child(&mut guest.child)?;
    let mark = guest.log().len();
    // The ordinary desktop shortcut opens the real Terminal; this is not a
    // scripted guest process or a special test command.
    qmp.send_key(&["ctrl", "alt", "t"], 30)?;
    guest.wait_after(mark, "wm: open window", Duration::from_secs(60))?;
    qmp.type_text(&format!("open notes {PROOF}"))?;
    qmp.send_key(&["ret"], 30)?;
    guest.wait_after(mark, &format!("notes: opened {PROOF} ({PROOF_BYTES} bytes)"), Duration::from_secs(60))?;
    report.check(
        if boot == 1 {
            "the installed system read the installer's persistent marker"
        } else {
            "the marker persisted across another full restart"
        },
        true,
        PROOF,
    );
    qmp.screendump(&shots.join(format!("installed-boot{boot}.png")), "png")?;
    qmp.quit();
    let _ = guest.child.wait();
    Ok(())
}

fn finish(report: &Report, evidence: &Path, failure: &str) -> Result<()> {
    let mut text = format!("StoatOS graphical installer acceptance: {} checks, {} failed\n", report.rows.len(), report.failures());
    for (name, ok, detail) in &report.rows {
        text.push_str(&format!("[{}] {name} {detail}\n", if *ok { "PASS" } else { "FAIL" }));
    }
    let _ = std::fs::write(evidence.join("results.txt"), text);
    println!("\n{} checks, {} failed", report.rows.len(), report.failures());
    println!("installer evidence: {}", evidence.display());
    if report.failures() > 0 {
        return err(failure);
    }
    Ok(())
}
