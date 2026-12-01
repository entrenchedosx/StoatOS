//! `cargo xtask devflow`: the in-OS development acceptance gate.
//!
//! Builds a dedicated validation image containing the TinyCC port and the
//! StoatOS SDK, boots it twice on a persistent data disk, and reads the
//! guest's own `devflow:` verdicts from the serial log. The first boot creates
//! a C source under `/home`, compiles and runs it; the host then stops the VM
//! without a shutdown, and the second boot edits, recompiles and re-runs.
//!
//! This is a large-payload fixture (compiler + SDK + demo programs), not the
//! 128 MiB Desktop product image. The configuration is labelled in the verdict.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::cbuild;
use crate::qemu;
use crate::smoke::Report;
use crate::util::{self, Result, err};

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
    pub data_mib: u32,
}

const FIRST_BOOT: &[&str] = &[
    "compiler-present",
    "sdk-headers-present",
    "sdk-libraries-present",
    "compiler-version",
    "hello-source-written",
    "hello-compiled",
    "hello-elf-produced",
    "hello-executed",
    "hello-stdout",
    "hello-exit-status",
    "invalid-c-rejected",
    "invalid-c-diagnostic",
    "invalid-c-no-output",
    "multi-source-compiled",
    "multi-source-executed",
    "separate-objects-compiled",
    "separate-objects-linked",
    "separate-objects-executed",
    "libm-compiled",
    "libm-executed",
    "lab-compiled",
    "lab-executed",
    "lab-file-written",
    "lab-argument-error",
    "source-persisted",
];

const SECOND_BOOT: &[&str] = &[
    "source-survived-reboot",
    "source-modified",
    "recompile-after-reboot",
    "new-binary-executed",
    "new-behaviour",
    "old-binary-retained",
];

fn evidence_dir() -> PathBuf {
    util::build_dir().join("devflow")
}

fn boot(image: &Path, data: &Path, serial: &Path, opts: &Options) -> Result<std::process::Child> {
    let _ = std::fs::remove_file(serial);
    let config = qemu::Config {
        network: false,
        image: image.to_path_buf(),
        data_image: data.to_path_buf(),
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.to_path_buf()),
        qmp_stdio: true,
        absolute_pointer: true,
    };
    qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}").into())
}

fn read_log(serial: &Path) -> String {
    std::fs::read(serial).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

fn wait_for(child: &mut std::process::Child, serial: &Path, needle: &str, timeout: Duration) -> Result<()> {
    let started = Instant::now();
    loop {
        let log = read_log(serial);
        if log.contains(needle) {
            return Ok(());
        }
        if log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            return err(format!("the kernel failed before {needle:?} appeared"));
        }
        if let Some(status) = child.try_wait()? {
            return err(format!("QEMU exited ({status}) before {needle:?} appeared"));
        }
        if started.elapsed() > timeout {
            let tail: Vec<&str> = log.lines().rev().take(8).collect();
            return err(format!(
                "timed out after {:.0} s waiting for {needle:?}; last log lines, newest first: {tail:?}",
                started.elapsed().as_secs_f64()
            ));
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn guest_lines(log: &str) -> Vec<&str> {
    log.lines().filter_map(|line| line.find("devflow: ").map(|at| &line[at..])).collect()
}

fn check_boot(report: &mut Report, log: &str, expected: &[&str], label: &str) {
    let lines = guest_lines(log);
    for name in expected {
        let pass = lines.iter().any(|line| *line == format!("devflow: PASS {name}"));
        let fail = lines.iter().find(|line| line.starts_with(&format!("devflow: FAIL {name}:")));
        report.check(
            &format!("{label}: {name}"),
            pass && fail.is_none(),
            fail.map(|line| line.to_string()).unwrap_or_else(|| "the check did not run".to_string()),
        );
    }
    let unexpected: Vec<&&str> = lines.iter().filter(|line| line.starts_with("devflow: FAIL")).collect();
    report.check(&format!("{label}: no failure lines"), unexpected.is_empty(), format!("{unexpected:?}"));
    report.check(
        &format!("{label}: guest summary reports zero failures"),
        lines.iter().any(|line| line.starts_with("devflow: SUMMARY") && line.ends_with("fail=0")),
        "",
    );
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    // The compiler, the SDK archive, headers and demo programs are far larger
    // than the product initramfs budget. This fixture boots at 512 MiB by
    // default and says so; it is not evidence about the 128 MiB product image.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);

    let toolchain = cbuild::Toolchain::find()?;
    println!("C toolchain: {}", toolchain.describe());
    let libc = cbuild::build_libc(&toolchain)?;
    let sdk = crate::tcc::build(&toolchain, &libc)?;
    let devtest = cbuild::build_named(&toolchain, &libc, &["devtest"])?;
    let devtest = devtest.into_iter().next().ok_or("devtest was not built")?;

    let resources = sdk.resources()?;
    println!("SDK payload: {} files", resources.len());
    let image = crate::build_image_with_resources(
        opts.release,
        &[],
        None,
        &[devtest],
        &["c-devtest".to_string()],
        Some("stoatos-devflow.img"),
        &resources,
    )?;

    let evidence = evidence_dir();
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    // This disk belongs to the test: it must start empty so boot 1 writes and
    // boot 2 verifies after a hard stop. It is never a user's disk.
    let _ = std::fs::remove_file(&data);
    crate::image::ensure_data_image_mib(&data, opts.data_mib)?;
    let mut report = Report { rows: Vec::new() };

    println!("boot 1: compile and run C inside StoatOS ({} MiB)...", opts.memory_mib);
    let serial1 = evidence.join("boot1-serial.log");
    let mut child = boot(&image, &data, &serial1, opts)?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let first = wait_for(&mut child, &serial1, "devflow: DONE", Duration::from_secs(1500));
    std::thread::sleep(Duration::from_millis(300));
    let log1 = read_log(&serial1);
    // A power cut, not an orderly shutdown: boot 2 must rely on persisted bytes.
    qmp.quit();
    let _ = child.wait();
    report.check(
        "boot 1 completed",
        first.is_ok(),
        first.err().map(|error| error.to_string()).unwrap_or_default(),
    );
    check_boot(&mut report, &log1, FIRST_BOOT, "boot 1");
    report.check(
        "boot 1: no kernel exception or panic",
        !log1.contains("KERNEL EXCEPTION") && !log1.contains("KERNEL PANIC"),
        "",
    );

    println!("boot 2: reopen, modify and recompile after a hard restart...");
    let serial2 = evidence.join("boot2-serial.log");
    let mut child = boot(&image, &data, &serial2, opts)?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let second = wait_for(&mut child, &serial2, "devflow: DONE", Duration::from_secs(900));
    std::thread::sleep(Duration::from_millis(300));
    let log2 = read_log(&serial2);
    qmp.quit();
    let _ = child.wait();
    report.check(
        "boot 2 completed",
        second.is_ok(),
        second.err().map(|error| error.to_string()).unwrap_or_default(),
    );
    check_boot(&mut report, &log2, SECOND_BOOT, "boot 2");
    report.check(
        "boot 2: no kernel exception or panic",
        !log2.contains("KERNEL EXCEPTION") && !log2.contains("KERNEL PANIC"),
        "",
    );

    let failures = report.failures();
    let verdict = format!(
        "StoatOS in-OS C development run: {}\nchecks={} failures={}\nmemory={} MiB (large-payload fixture; not the 128 MiB product boot)\nboot1={}\nboot2={}\n",
        if failures == 0 { "PASS" } else { "FAIL" },
        report.rows.len(),
        failures,
        opts.memory_mib,
        serial1.display(),
        serial2.display()
    );
    std::fs::write(evidence.join("result.txt"), &verdict)?;
    println!("{verdict}");
    if failures > 0 {
        for line in guest_lines(&log1).iter().filter(|line| line.starts_with("devflow: FAIL")) {
            println!("  guest: {line}");
        }
        for line in guest_lines(&log2).iter().filter(|line| line.starts_with("devflow: FAIL")) {
            println!("  guest: {line}");
        }
        return err(format!("{failures} in-OS development check(s) failed; evidence in {}", evidence.display()));
    }
    Ok(())
}
