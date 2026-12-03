//! Boot-memory limit check (`cargo xtask bootlimit`).
//!
//! Reproduces the mechanism behind the 2.3 "128 MiB debug ctest hangs before the kernel
//! prints anything" failure and guards the budget that prevents it (docs/BOOT_MEMORY.md):
//!
//! 1. an initramfs larger than the free hole Limine can use at 128 MiB must stop in the
//!    bootloader with "High memory allocator: Out of memory" (Limine's own verbose output);
//! 2. the *same image* must boot at 512 MiB, which shows the cause is the memory layout of
//!    the small machine and not a damaged archive or kernel;
//! 3. the shipped product image must reach the desktop at 128 MiB;
//! 4. an initramfs at the build budget (`MODULE_BUDGET_KIB`) must boot at 128 MiB.
//!
//! If Limine, OVMF or QEMU change so that (1) no longer fails, the scenario says so, because
//! the budget constants may then be too strict and should be re-measured.
use std::time::{Duration, Instant};

use crate::smoke::Report;
use crate::util::{self, Result, err};

/// Initramfs size used for the failing case: clearly above the 7168 KiB hole.
const OVER_KIB: usize = 7600;

fn strip_escapes(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                while let Some(&n) = chars.peek() {
                    chars.next();
                    if n.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else if c != '\r' {
            out.push(c);
        }
    }
    out
}

/// Boots an image and returns what happened first: the kernel starting, or the bootloader failing.
fn boot_outcome(image: &std::path::Path, memory_mib: u32, evidence: &std::path::Path, name: &str, tcg: bool) -> Result<(bool, String)> {
    let data = evidence.join(format!("{name}.img"));
    crate::image::ensure_data_image_mib(&data, 16)?;
    let mut guest =
        crate::smoke::boot_guest(image.to_path_buf(), data.clone(), evidence.join(format!("{name}.log")), memory_mib, tcg, false)?;
    let deadline = Instant::now() + Duration::from_secs(90);
    let mut result = (false, String::from("no output within 90 s"));
    while Instant::now() < deadline {
        let text = strip_escapes(&guest.log());
        if text.contains("kernel: StoatOS") {
            result = (true, String::from("the kernel started"));
            break;
        }
        if let Some(i) = text.find("PANIC:") {
            let line: String = text[i..].chars().take_while(|c| *c != '\n').take(80).collect();
            result = (false, line.split("Stacktrace").next().unwrap_or(&line).trim().to_string());
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let _ = guest.child.kill();
    let _ = guest.child.wait();
    let _ = std::fs::remove_file(&data);
    Ok(result)
}

/// Boots an image and returns its serial log once the desktop is ready (or the boot fails or times out).
fn boot_to_desktop(image: &std::path::Path, memory_mib: u32, evidence: &std::path::Path, name: &str, tcg: bool) -> Result<String> {
    let data = evidence.join(format!("{name}.img"));
    crate::image::ensure_data_image_mib(&data, 16)?;
    let mut guest =
        crate::smoke::boot_guest(image.to_path_buf(), data.clone(), evidence.join(format!("{name}.log")), memory_mib, tcg, false)?;
    let deadline = Instant::now() + Duration::from_secs(90);
    let mut text = String::new();
    while Instant::now() < deadline {
        text = strip_escapes(&guest.log());
        if text.contains("desktop ready") || text.contains("PANIC:") || text.contains("KERNEL PANIC") || text.contains("KERNEL EXCEPTION") {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let _ = guest.child.kill();
    let _ = guest.child.wait();
    let _ = std::fs::remove_file(&data);
    Ok(text)
}

pub fn run(release: bool, tcg: bool) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    // The budget measures the product image, not the probe-rich suite image.
    crate::set_image_profile(crate::ImageProfile::Product);
    let evidence = util::build_dir().join("validation").join("bootlimit");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(&evidence)?;
    let mut report = Report { rows: Vec::new() };

    // Limine prints its own diagnostics so the failure can be recognised, not guessed.
    crate::LIMINE_VERBOSE.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);

    // Baseline size of the initramfs without padding, so the padded sizes are exact.
    let base_image = crate::build_image_with_resources(release, &[], None, &[], &[], Some("stoatos-bootlimit-base.img"), &[])?;
    let base_kib = std::fs::metadata(util::build_dir().join("initramfs.tar"))?.len() as usize / 1024;
    // The shipped image, not only the padded boundary image, must bring up the
    // desktop on the 128 MiB configuration. Its data volume is the normal
    // provisioning path and carries the Browser package.
    let product_log = boot_to_desktop(&base_image, 128, &evidence, "product-128", tcg)?;
    report.check(
        &format!("the shipped {base_kib} KiB product image reaches the desktop at 128 MiB"),
        product_log.contains("desktop ready") && !product_log.contains("KERNEL PANIC") && !product_log.contains("KERNEL EXCEPTION"),
        "",
    );
    drop(base_image);
    let padded = |target_kib: usize| -> Result<(std::path::PathBuf, usize)> {
        // One tar member adds a 512-byte header and pads its body to 512.
        let pad = (target_kib.saturating_sub(base_kib) * 1024).saturating_sub(1024);
        let name = format!("stoatos-bootlimit-{target_kib}.img");
        let image = crate::build_image_with_resources(
            release,
            &[],
            None,
            &[],
            &[],
            Some(&name),
            &[(String::from("/usr/share/boot-pad.bin"), vec![0u8; pad])],
        )?;
        Ok((image, std::fs::metadata(util::build_dir().join("initramfs.tar"))?.len() as usize / 1024))
    };

    let (over_image, over_actual) = padded(OVER_KIB)?;
    let (outcome_ok, what) = boot_outcome(&over_image, 128, &evidence, "over-128", tcg)?;
    report.check(&format!("initramfs of {over_actual} KiB does not boot at 128 MiB"), !outcome_ok, &what);
    report.check(
        "the failure is Limine's own: High memory allocator: Out of memory",
        what.contains("High memory allocator: Out of memory"),
        &what,
    );
    let (ok, what) = boot_outcome(&over_image, 512, &evidence, "over-512", tcg)?;
    report.check(&format!("the same {over_actual} KiB initramfs boots at 512 MiB (a memory-layout limit, not a damaged image)"), ok, &what);

    let (budget_image, budget_actual) = padded(crate::MODULE_BUDGET_KIB)?;
    let (ok, what) = boot_outcome(&budget_image, 128, &evidence, "budget-128", tcg)?;
    report.check(&format!("initramfs of {budget_actual} KiB (the budget) boots at 128 MiB"), ok, &what);

    // Optional content that is damaged must not stop the boot: the kernel skips the member and names it.
    crate::ALLOW_DAMAGED_MEMBERS.store(true, std::sync::atomic::Ordering::Relaxed);
    let damaged = crate::build_image_with_resources(
        release,
        &[],
        None,
        &[],
        &[],
        Some("stoatos-bootlimit-damaged.img"),
        &[(String::from("/usr/share/damaged-test.bin.z"), b"this is not a zlib stream".to_vec())],
    )?;
    crate::ALLOW_DAMAGED_MEMBERS.store(false, std::sync::atomic::Ordering::Relaxed);
    let log = boot_to_desktop(&damaged, 128, &evidence, "damaged-128", tcg)?;
    report.check(
        "an image with a damaged compressed member still boots to the desktop at 128 MiB",
        log.contains("desktop ready") && !log.contains("KERNEL PANIC") && !log.contains("KERNEL EXCEPTION"),
        "",
    );
    report.check(
        "the kernel names the skipped member and the reason",
        log.contains("initramfs member /usr/share/damaged-test.bin.z skipped: not a valid zlib stream"),
        "",
    );
    report.check(
        "the damaged member is not unpacked under either name",
        log.contains("initramfs unpacked:") && !log.contains("damaged-test.bin: "),
        "",
    );

    for image in [
        "stoatos-bootlimit-damaged.img",
        "stoatos-bootlimit-base.img",
        &format!("stoatos-bootlimit-{OVER_KIB}.img"),
        &format!("stoatos-bootlimit-{}.img", crate::MODULE_BUDGET_KIB),
    ] {
        let _ = std::fs::remove_file(util::build_dir().join(image));
    }
    println!(
        "
{} checks, {} failed",
        report.rows.len(),
        report.failures()
    );
    std::fs::write(
        evidence.join("results.txt"),
        report
            .rows
            .iter()
            .map(|(n, ok, d)| {
                format!(
                    "{} {n} {d}
",
                    if *ok { "PASS" } else { "FAIL" }
                )
            })
            .collect::<String>(),
    )?;
    if report.failures() > 0 { err("the boot-limit scenario failed") } else { Ok(()) }
}
