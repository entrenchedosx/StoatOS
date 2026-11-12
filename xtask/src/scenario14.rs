//! Repeated cold boots with a classified outcome (`cargo xtask bootstress`).
//!
//! Each boot waits for the kernel's `userspace: verified` self-test marker and records host and
//! guest time at each stage. A boot that does not verify is classified from its own log, so a
//! missing marker is not just "timeout":
//!
//! * no kernel line at all: firmware or bootloader startup failure;
//! * kernel started but no `desktop ready`: kernel initialisation did not finish;
//! * the kernel's own `userspace not verified` line (docs/BOOT_SELFTEST.md): a self-test input is
//!   missing, with the worker preemption counts and the clock state it saw;
//! * none of those and the guest clock far behind the host clock: a stalled or starved guest;
//! * otherwise: the marker is missing from a log that is still advancing.
//!
//! The serial log of every failing boot is kept under `build/failures/`. The number of boots is a
//! bounded sample (`TIGEROS_BOOTS`, default 10); a clean run proves nothing beyond those boots.
use std::time::{Duration, Instant};

use crate::smoke::Report;
use crate::util::{self, Result};

const HOST_TIMEOUT: Duration = Duration::from_secs(120);

fn stamp_s(line: &str) -> Option<f64> {
    line.strip_prefix('[')?.split(']').next()?.trim().parse().ok()
}

fn first_stamp(log: &str, needle: &str) -> Option<f64> {
    log.lines().find(|l| l.contains(needle)).and_then(stamp_s)
}

fn last_stamp(log: &str) -> Option<f64> {
    log.lines().rev().find_map(stamp_s)
}

fn preemptions(log: &str, worker: &str) -> Option<u64> {
    log.lines().find_map(|line| line.split(&format!("{worker} status=0 preemptions=")).nth(1)?.split_whitespace().next()?.parse().ok())
}

struct Outcome {
    verified: bool,
    class: String,
    host_ready_s: Option<f64>,
    host_verified_s: Option<f64>,
}

fn boot_once(image: &std::path::Path, memory_mib: u32, tcg: bool, evidence: &std::path::Path, n: usize) -> Result<(Outcome, String)> {
    let data = evidence.join(format!("boot{n}.img"));
    // The size of the persistent disk is part of what the boot does (the filesystem is mounted before
    // the workers' self-test window), so it is selectable: TIGEROS_BOOT_DATA_MIB, default 16.
    let data_mib: u32 = std::env::var("TIGEROS_BOOT_DATA_MIB").ok().and_then(|v| v.parse().ok()).unwrap_or(16);
    crate::image::ensure_data_image_mib(&data, data_mib)?;
    let serial = evidence.join(format!("boot{n}.log"));
    let started = Instant::now();
    let mut guest = crate::smoke::boot_guest(image.to_path_buf(), data.clone(), serial, memory_mib, tcg, false)?;
    let mut host_ready = None;
    let mut host_verified = None;
    let log = loop {
        let log = guest.log();
        if host_ready.is_none() && log.contains("desktop ready") {
            host_ready = Some(started.elapsed().as_secs_f64());
        }
        if log.contains("userspace: verified") {
            host_verified = Some(started.elapsed().as_secs_f64());
            break log;
        }
        if log.contains("userspace not verified after") || started.elapsed() > HOST_TIMEOUT {
            break log;
        }
        if guest.child.try_wait()?.is_some() {
            break guest.log();
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let host_elapsed = started.elapsed().as_secs_f64();
    let _ = guest.child.kill();
    let _ = guest.child.wait();
    let _ = std::fs::remove_file(&data);
    let verified = log.contains("userspace: verified");
    let class = if verified {
        let (a, b) = (preemptions(&log, "worker-a"), preemptions(&log, "worker-b"));
        format!("verified; worker preemptions a={a:?} b={b:?}")
    } else if !log.contains("kernel: TigerOS") {
        String::from("FIRMWARE/BOOTLOADER: the kernel never started")
    } else if !log.contains("desktop ready") {
        format!("KERNEL INIT: no 'desktop ready'; last guest stamp {:?}", last_stamp(&log))
    } else if let Some(line) = log.lines().find(|l| l.contains("userspace not verified after")) {
        format!("SELF-TEST INPUT MISSING: {}", line.split("selftest:").nth(1).unwrap_or(line).trim())
    } else {
        let guest_s = last_stamp(&log).unwrap_or(0.0);
        if guest_s < host_elapsed / 4.0 {
            format!("GUEST STALLED OR STARVED: guest clock {guest_s:.1} s after {host_elapsed:.1} s of host time")
        } else {
            format!("MARKER MISSING: log still advancing (guest {guest_s:.1} s, host {host_elapsed:.1} s)")
        }
    };
    Ok((Outcome { verified, class, host_ready_s: host_ready, host_verified_s: host_verified }, log))
}

pub fn run(release: bool, tcg: bool, memory_mib: u32) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let boots: usize = std::env::var("TIGEROS_BOOTS").ok().and_then(|v| v.parse().ok()).unwrap_or(10);
    let evidence = util::build_dir().join("validation").join("bootstress");
    let failures = util::build_dir().join("failures");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(&evidence)?;
    std::fs::create_dir_all(&failures)?;
    let image = crate::build_image_with_resources(release, &[], None, &[], &[], Some("tigeros-bootstress.img"), &[])?;
    let mut report = Report { rows: Vec::new() };
    let mut lines = Vec::new();
    for n in 0..boots {
        let (outcome, log) = boot_once(&image, memory_mib, tcg, &evidence, n)?;
        let guest_ready = first_stamp(&log, "desktop ready");
        let guest_verified = first_stamp(&log, "userspace: verified");
        // The guest's own measurement of the host timer it was given (see docs/BOOT_SELFTEST.md).
        let timer = log.lines().find(|l| l.contains("due ticks arrived")).map_or_else(
            || String::from("timer ticks: full rate"),
            |l| format!("timer ticks: {}", l.split("selftest: timer: ok, but ").nth(1).unwrap_or(l).trim()),
        );
        let line = format!(
            "boot {n}: host ready {:?} s, host verified {:?} s, guest ready {:?} s, guest verified {:?} s, {timer} - {}",
            outcome.host_ready_s.map(|v| (v * 10.0).round() / 10.0),
            outcome.host_verified_s.map(|v| (v * 10.0).round() / 10.0),
            guest_ready,
            guest_verified,
            outcome.class
        );
        println!("{line}");
        lines.push(line);
        report.check(&format!("boot {n} reaches userspace: verified at {memory_mib} MiB"), outcome.verified, outcome.class.clone());
        if !outcome.verified {
            let kept = failures.join(format!("bootstress-{}-boot{n}.log", std::process::id()));
            std::fs::write(&kept, &log)?;
            println!("  failing serial log kept: {}", kept.display());
        }
    }
    std::fs::write(evidence.join("results.txt"), lines.join("\n") + "\n")?;
    println!("\n{} boots, {} not verified", boots, report.failures());
    let _ = std::fs::remove_file(util::build_dir().join("tigeros-bootstress.img"));
    if report.failures() > 0 { util::err("some boots did not reach userspace: verified (logs in build/failures)") } else { Ok(()) }
}
