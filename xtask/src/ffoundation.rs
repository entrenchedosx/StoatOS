//! `cargo xtask firefox-foundation`: runs the guest suite that validates the
//! kernel services a native multiprocess browser depends on.
//!
//! The guest image contains only the suite's own programs. `c-ff-runner` is
//! started at boot by the kernel and runs every test as a separate Ring 3
//! process; this harness decides nothing on the guest's behalf. It reads the
//! serial log, requires every `ff: PASS` line and rejects any `ff: FAIL`, kernel
//! exception or panic, then keeps the guest's measurements and the serial log as
//! evidence.
//!
//! The suite needs more memory than the 128 MiB base boot (it deliberately fills
//! a content process's quota and runs repeated multi-process waves), so this
//! command defaults to 1 GiB. That is a test configuration, not a change to the
//! product image's memory requirement.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::cbuild;
use crate::qemu;
use crate::smoke::Report;
use crate::util::{self, Result, err};

/// Every check the guest must report as PASS.
const EXPECTED: &[&str] = &[
    "kernel-kernel-threads",
    "kernel-no-fatal",
    "kernel-supervisor-protections",
    "sys/sandbox",
    "sys/random",
    "sys/meminfo",
    "sys/files",
    "sys/selftest",
    "ff-jit",
    "ff-ipc",
    "ff-sandbox",
    "ff-stress",
    "ff-mitigations",
];

/// Measurements the guest must have produced.
const MEASUREMENTS: &[&str] = &[
    "fork_latency",
    "spawn_latency",
    "thread_create_latency",
    "unix_socket_throughput",
    "shm_notify_latency",
    "page_fault_cost",
    "munmap_cost",
    "nanosleep_20ms_error",
];

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
    pub data_mib: u32,
}

fn evidence_dir() -> PathBuf {
    util::build_dir().join("firefox-foundation")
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
            return err("the kernel reported a fatal error before the suite finished");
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
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn guest_lines<'a>(log: &'a str, prefix: &str) -> Vec<&'a str> {
    log.lines().filter_map(|line| line.find(prefix).map(|at| &line[at..])).collect()
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let toolchain = cbuild::Toolchain::find()?;
    println!("C toolchain: {}", toolchain.describe());
    let libc = cbuild::build_libc(&toolchain)?;
    let programs = cbuild::build_named(&toolchain, &libc, &["ff-runner", "ff-jit", "ff-ipc", "ff-sandbox", "ff-stress", "ff-mitigations"])?;
    println!("Firefox foundation suite: {} MiB guest, {} test programs", opts.memory_mib, programs.len());
    // This suite boots a deliberately larger guest than the 128 MiB product
    // image, so the host-side 128 MiB payload budget does not apply. Other
    // large-guest gates declare the same allowance; it changes no runtime
    // protection.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let image = crate::build_image_with_apps(
        opts.release,
        &[],
        None,
        &programs,
        &["c-ff-runner".to_string()],
        Some("tigeros-firefox-foundation.img"),
    )?;

    let evidence = evidence_dir();
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    // This disk belongs to the suite and may contain files a previous run left
    // in /tmp or /home; start from a fresh one each time.
    let _ = std::fs::remove_file(&data);
    crate::image::ensure_data_image_mib(&data, opts.data_mib)?;

    let serial = evidence.join("serial.log");
    let _ = std::fs::remove_file(&serial);
    println!("booting the guest ({} MiB, {})...", opts.memory_mib, if opts.tcg { "TCG" } else { "auto accelerator" });
    let config = qemu::Config {
        network: true,
        image,
        data_image: data,
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        absolute_pointer: true,
    };
    let mut child = qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;

    let finished = wait_for(&mut child, &serial, "ff: DONE", Duration::from_secs(1800));
    std::thread::sleep(Duration::from_millis(300));
    let log = read_log(&serial);
    qmp.quit();
    let _ = child.wait();

    let mut report = Report { rows: Vec::new() };
    report.check("guest suite completed", finished.is_ok(), finished.err().map(|e| e.to_string()).unwrap_or_default());
    let lines = guest_lines(&log, "ff: ");
    // `forward` prints the mitigation evidence verbatim, without the `ff: `
    // prefix, so it is collected separately from the PASS/FAIL summary lines.
    let mitigation_lines = guest_lines(&log, "ff-mitigations:");
    for name in EXPECTED {
        let pass = lines.iter().any(|line| **line == format!("ff: PASS {name}"));
        let failure = lines.iter().find(|line| line.starts_with(&format!("ff: FAIL {name}:")));
        report.check(name, pass && failure.is_none(), failure.map(|line| line.to_string()).unwrap_or_default());
    }
    let unexpected: Vec<&&str> = lines.iter().filter(|line| line.starts_with("ff: FAIL")).collect();
    report.check("no failed guest checks", unexpected.is_empty(), format!("{unexpected:?}"));
    report.check(
        "guest summary reports zero failures",
        lines.iter().any(|line| line.starts_with("ff: SUMMARY") && line.ends_with("fail=0")),
        "",
    );
    report.check("no kernel exception or panic", !log.contains("KERNEL EXCEPTION") && !log.contains("KERNEL PANIC"), "");
    report.check("kernel sandbox log shows confined processes", log.contains("sandbox: pid=") && log.contains("restricted root="), "");
    // Mitigation evidence is checked from the boot log and the guest's own
    // adversarial observations. The KASLR check rejects both a missing line
    // and a zero slide, so a kernel that silently stopped being relocatable
    // fails instead of passing on the link address.
    let kaslr_slide = log
        .lines()
        .find(|line| line.contains("KASLR: kernel base"))
        .and_then(|line| line.rsplit_once("slide "))
        .map(|(_, slide)| slide.trim().to_string());
    report.check(
        "mitigation-kaslr",
        kaslr_slide.as_deref().is_some_and(|slide| slide != "0x0" && slide != "0x0000000000000000"),
        format!("kernel KASLR base/slide line: {kaslr_slide:?}"),
    );
    report.check(
        "mitigation-aslr",
        mitigation_lines.iter().any(|line| line.contains("layout") && line.contains("stack_ok=1 arena_ok=1 tls_ok=1")),
        "guest did not observe a randomized stack, mmap arena and TLS base",
    );
    report.check(
        "mitigation-canary",
        mitigation_lines.iter().any(|line| line.contains("canary") && line.contains("PASS"))
            && log.contains("*** stack smashing detected ***"),
        "deliberate stack smash did not reach the stack-protector failure path",
    );
    report.check(
        "mitigation-relro",
        mitigation_lines.iter().any(|line| line.contains("relro") && line.contains("write_attempt") && line.contains("PASS")),
        "write to a PT_GNU_RELRO page did not fault",
    );
    let measurements = guest_lines(&log, "MEASURE ");
    for name in MEASUREMENTS {
        let present = measurements.iter().any(|line| line.starts_with(&format!("MEASURE {name} ")));
        report.check(&format!("measurement {name}"), present, "");
    }

    let measurements_text = measurements.join("\n") + "\n";
    std::fs::write(evidence.join("measurements.txt"), &measurements_text)?;
    let failures = report.failures();
    let verdict = format!(
        "TigerOS Firefox foundation suite: {}\nchecks={} failures={}\nmemory={} MiB\naccel={}\nserial={}\n",
        if failures == 0 { "PASS" } else { "FAIL" },
        report.rows.len(),
        failures,
        opts.memory_mib,
        if opts.tcg { "TCG" } else { "auto" },
        serial.display()
    );
    std::fs::write(evidence.join("result.txt"), &verdict)?;
    println!("{verdict}");
    for line in &measurements {
        println!("  {line}");
    }
    if failures > 0 {
        for (name, _, detail) in report.rows.iter().filter(|row| !row.1) {
            println!("  FAILED {name}: {detail}");
        }
        for line in lines.iter().filter(|line| line.contains("FAIL")) {
            println!("  guest: {line}");
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let kept = util::build_dir().join(format!("firefox-foundation-failed-{stamp}"));
        if std::fs::create_dir_all(&kept).is_ok() {
            for name in ["serial.log", "result.txt", "measurements.txt"] {
                let _ = std::fs::copy(evidence.join(name), kept.join(name));
            }
            println!("  failing run's evidence kept in {}", kept.display());
        }
        return err(format!("{failures} Firefox foundation check(s) failed; evidence in {}", evidence.display()));
    }
    Ok(())
}
