//! `cargo xtask debugflow`: the in-guest ABI 1.20 tracing acceptance gate.
//!
//! Builds a validation image containing `debugtest` and its multi-function
//! target, boots it headless, and reads the guest's own `debugflow:` verdicts
//! from the serial log. The test is a Ring 3 program: it starts traced children
//! through the real syscalls, sets a software breakpoint found in the target's
//! ELF symbol table, reads registers and memory, steps, observes a normal exit
//! and a genuine #PF, and proves unauthorized tracing is refused.
//!
//! No host instrumentation stands in for any of those operations.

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
}

const CHECKS: &[&str] = &[
    "target-present",
    "trace-spawn-returns-child",
    "initial-stop",
    "initial-registers",
    "elf-symbol-address",
    "breakpoint-set",
    "continue",
    "breakpoint-hit",
    "breakpoint-registers",
    "target-memory-read",
    "breakpoint-clear",
    "step-request",
    "step-completed",
    "continue-to-exit",
    "normal-exit-record",
    "dead-target-refused",
    "unauthorized-trace-refused",
    "crash-target-spawn",
    "crash-initial-stop",
    "crash-continue",
    "fault-stop",
    "fault-registers",
    "kill",
    "kill-exit-record",
    "ordinary-spawn",
    "ordinary-execution-unaffected",
];

fn evidence_dir() -> PathBuf {
    util::build_dir().join("debugflow")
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
        absolute_pointer: false,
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
            let tail: Vec<&str> = log.lines().rev().take(10).collect();
            return err(format!(
                "timed out after {:.0} s waiting for {needle:?}; last log lines, newest first: {tail:?}",
                started.elapsed().as_secs_f64()
            ));
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn guest_lines(log: &str) -> Vec<&str> {
    log.lines().filter_map(|line| line.find("debugflow: ").map(|at| &line[at..])).collect()
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    // This is a development fixture: it carries the C SDK and two extra
    // executables. It is not the 128 MiB product image; the verdict says so.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);

    let toolchain = cbuild::Toolchain::find()?;
    println!("C toolchain: {}", toolchain.describe());
    let libc = cbuild::build_libc(&toolchain)?;
    let mut apps = cbuild::build_named(&toolchain, &libc, &["debugtest"])?;
    if apps.len() != 1 {
        return err("debugtest was not built");
    }
    // The target is linked without `-s` so the guest debugger can resolve the
    // function names it tests. Product executables remain stripped.
    let object_dir = util::build_dir().join("c/debugflow-obj");
    std::fs::create_dir_all(&object_dir)?;
    let object = object_dir.join("debugtarget.o");
    cbuild::compile(
        &toolchain,
        &cbuild::Compile {
            source: &util::repo_root().join("userland/programs/debugtarget.c"),
            object: &object,
            include_dirs: &[util::repo_root().join("userland/programs"), util::repo_root().join("userland/rt")],
            defines: &[],
            strict: true,
        },
    )?;
    let target = cbuild::link_unstripped(&toolchain, &libc, &cbuild::LinkSpec { name: "debugtarget", objects: &[object], stack_kib: 64 })?;
    apps.push((String::from("c-debugtarget"), target));
    let image = crate::build_image_with_apps(
        opts.release,
        &[],
        None,
        &apps,
        &["c-debugtest".to_string()],
        Some("stoatos-debugflow.img"),
    )?;

    let evidence = evidence_dir();
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    let serial = evidence.join("serial.log");

    println!("boot: trace, breakpoint, step, fault and ordinary execution inside StoatOS ({} MiB)...", opts.memory_mib);
    let mut child = boot(&image, &data, &serial, opts)?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let completed = wait_for(&mut child, &serial, "debugflow: DONE", Duration::from_secs(900));
    std::thread::sleep(Duration::from_millis(300));
    let log = read_log(&serial);
    qmp.quit();
    let _ = child.wait();

    let mut report = Report { rows: Vec::new() };
    report.check(
        "trace acceptance completed",
        completed.is_ok(),
        completed.as_ref().err().map(|error| error.to_string()).unwrap_or_default(),
    );
    let lines = guest_lines(&log);
    for name in CHECKS {
        let pass = lines.iter().any(|line| *line == format!("debugflow: PASS {name}"));
        let fail = lines.iter().find(|line| line.starts_with(&format!("debugflow: FAIL {name}:")));
        report.check(
            name,
            pass && fail.is_none(),
            fail.map(|line| line.to_string()).unwrap_or_else(|| "the check did not run".to_string()),
        );
    }
    report.check(
        "guest summary reports zero failures",
        lines.iter().any(|line| line.starts_with("debugflow: SUMMARY") && line.ends_with("fail=0")),
        "",
    );
    report.check("no kernel exception or panic", !log.contains("KERNEL EXCEPTION") && !log.contains("KERNEL PANIC"), "");
    let failures = report.failures();
    let verdict = format!(
        "StoatOS native tracing run: {}\nchecks={} failures={}\nmemory={} MiB (large-payload development fixture; not the 128 MiB product boot)\nserial={}\n",
        if failures == 0 { "PASS" } else { "FAIL" },
        report.rows.len(),
        failures,
        opts.memory_mib,
        serial.display()
    );
    std::fs::write(evidence.join("result.txt"), &verdict)?;
    println!("{verdict}");
    if failures > 0 {
        for row in report.rows.iter().filter(|row| !row.1) {
            println!("  FAIL {}: {}", row.0, row.2);
        }
        for line in lines.iter().filter(|line| line.starts_with("debugflow: FAIL")) {
            println!("  guest: {line}");
        }
        return err(format!("{failures} native tracing check(s) failed; evidence in {}", evidence.display()));
    }
    Ok(())
}
