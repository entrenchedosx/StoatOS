//! `cargo xtask ctest`: boots TigerOS in QEMU with the C test programs and
//! reports what the guest itself printed.
//!
//! The guest runs `c-runner` (from `userland/programs/runner.c`) at boot. It
//! starts the other C programs as separate processes, checks their output and
//! exit statuses, and prints `ctest: PASS <name>` / `ctest: FAIL <name>` lines
//! on the console. This harness only reads the serial log; it decides nothing
//! on the guest's behalf. The machine is booted twice on the same data disk:
//! the first boot writes a file and flushes it, QEMU is then stopped without any
//! orderly shutdown, and the second boot must read the same bytes back.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::cbuild;
use crate::qemu;
use crate::smoke::Report;
use crate::util::{self, Result, err};

/// Checks the first boot must print, in the order the runner prints them.
const FIRST_BOOT: &[&str] = &[
    "abi-info",
    "hello-console",
    "hello-output",
    "arguments-environment-cwd",
    "cwd-inherited",
    "exit-status",
    "fileio",
    "heap",
    "fmt",
    "misc",
    "wide-io",
    "fdtest",
    "badptr",
    "threads",
    "mmaptest",
    "mremaptest",
    "timerfdtest",
    "vmtest",
    "cachetest",
    "forktest",
    "execve",
    "dynamic-elf",
    "proc-lifecycle",
    "fdpass",
    "iowait",
    "selecttest",
    "randtest",
    "unixsockettest",
    "sigtest",
    "sigtest-unhandled",
    "shmtest",
    "shmiso",
    "cxxrt",
    "cxxrt-static-destructor-at-exit",
    "pthreads",
    "pthread-exit-main",
    "pthread-exit-status",
    "pthread-crash-contained",
    "crashes-contained",
    "kernel-survives-crashes",
    "process-isolation",
    "descriptor-cleanup-exit",
    "descriptor-cleanup-crash",
    "descriptor-cleanup-kill",
    "pipeline",
    "stdin-pipe",
    "stdin-file-large",
    "stdout-to-file",
    "console-stdin",
    "spawn-failures",
    "malformed-executables",
    "process-memory",
    "lowmem",
    "many-processes",
    "benchmarks",
    "zlib-example",
    "minigzip-files",
    "minigzip-streams",
    "nspr",
    "persistence-written",
];

const SECOND_BOOT: &[&str] = &["abi-info", "persistence-verified-after-restart"];

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
    pub data_mib: u32,
}

fn evidence_dir() -> PathBuf {
    util::build_dir().join("ctest")
}

/// Starts QEMU headless and returns the child with the serial log it writes.
fn boot(image: &Path, data: &Path, serial: &Path, opts: &Options) -> Result<std::process::Child> {
    let _ = std::fs::remove_file(serial);
    let config = qemu::Config {
        network: true,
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

/// Waits until `needle` appears in the serial log, failing early if QEMU exits
/// or the kernel reports a fatal error.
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
            let tail: Vec<&str> = log.lines().rev().take(6).collect();
            return err(format!(
                "timed out after {:.0} s waiting for {needle:?}; last log lines, newest first: {tail:?}",
                started.elapsed().as_secs_f64()
            ));
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// The `ctest:` lines the guest printed, with the log prefix removed.
fn guest_lines(log: &str) -> Vec<&str> {
    log.lines().filter_map(|line| line.find("ctest: ").map(|at| &line[at..])).collect()
}

fn check_boot(report: &mut Report, log: &str, expected: &[&str], label: &str) {
    let lines = guest_lines(log);
    for name in expected {
        let pass = lines.iter().any(|l| *l == format!("ctest: PASS {name}"));
        let fail = lines.iter().find(|l| l.starts_with(&format!("ctest: FAIL {name}:")));
        report.check(&format!("{label}: {name}"), pass && fail.is_none(), fail.map(|l| l.to_string()).unwrap_or_default());
    }
    let unexpected: Vec<&&str> = lines.iter().filter(|l| l.starts_with("ctest: FAIL")).collect();
    report.check(&format!("{label}: no failure lines"), unexpected.is_empty(), format!("{unexpected:?}"));
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    // This image is a validation fixture, not a bootable product image: it
    // carries dozens of test executables and is booted at 1 GiB. The 128 MiB
    // product budget is measured on the real product image by `bootlimit`, so
    // the fixture declares itself large instead of the product limit being
    // raised or the guard being skipped silently.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let toolchain = cbuild::Toolchain::find()?;
    println!("C toolchain: {}", toolchain.describe());
    let libc = cbuild::build_libc(&toolchain)?;
    let programs = cbuild::build_programs(&toolchain, &libc)?;
    // The runtime-plus programs are exercised by `firefox-runtime` at its larger
    // memory budget; only `cxxrt`, zlib/minigzip and NSPR are part of the C gate below.
    // Keeping the much larger C++/SQLite/dynamic-runtime executables out of this
    // image preserves the 128 MiB boot payload margin.
    // The audio player belongs to the image that has a codec (`cargo xtask
    // audiotest`); packing it here only spends the boot payload margin on a
    // program the C gate never runs.
    const RUNTIME_ONLY: &[&str] =
        &["c-rt-cxx", "c-rt-cxx-dso", "c-rt-sqlite", "c-dyntest", "c-rt-libm", "c-rt-posix", "c-rt-runner", "c-tone"];
    let mut extra: Vec<(String, PathBuf)> = programs.into_iter().filter(|(name, _)| !RUNTIME_ONLY.contains(&name.as_str())).collect();
    extra.extend(crate::cports::build_all(&toolchain, &libc)?);
    // Genuine Mozilla NSPR is part of the normal C gate: the guest runs its own
    // NSPR test executable, and the host reads the guest's summary line.
    // The fixture-dependent network and integration checks need the host
    // servers that `cargo xtask nspr` starts; this gate runs the rest.
    let nspr = crate::nspr::build(&toolchain, &libc)?;
    extra.push(("c-nsprtest".to_string(), nspr.test));
    // Phase 25: the interpreter, the PIE demo and the dynamically linked
    // acceptance programs; the interpreter's C library and test scripts are
    // image resources, not part of the product image.
    let interp = cbuild::build_interp(&toolchain, &libc)?;
    extra.extend(interp.programs.iter().cloned());
    let resources = cbuild::phase25_resources(&interp)?;
    let image = crate::build_image_with_resources(
        opts.release,
        &[],
        None,
        &extra,
        &["c-runner".to_string()],
        Some("tigeros-ctest.img"),
        &resources,
    )?;

    let evidence = evidence_dir();
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    // This disk belongs to the test: it must start empty so the first boot
    // writes and the second verifies. It is never a user's disk.
    let _ = std::fs::remove_file(&data);
    crate::image::ensure_data_image_mib(&data, opts.data_mib)?;
    let mut report = Report { rows: Vec::new() };

    println!("boot 1: running every C test in the guest ({} MiB)...", opts.memory_mib);
    let serial1 = evidence.join("boot1-serial.log");
    let mut child = boot(&image, &data, &serial1, opts)?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let first = (|| -> Result<()> {
        wait_for(&mut child, &serial1, "ctest: DONE", Duration::from_secs(1500))?;
        // The flush finished before the runner said "persistence-written": stop
        // the virtual machine the hard way, as a power cut would.
        Ok(())
    })();
    std::thread::sleep(Duration::from_millis(300));
    let log1 = read_log(&serial1);
    qmp.quit();
    let _ = child.wait();
    if let Err(e) = &first {
        report.check("boot 1 completed", false, e.to_string());
    } else {
        report.check("boot 1 completed", true, "");
    }
    check_boot(&mut report, &log1, FIRST_BOOT, "boot 1");
    report.check(
        "boot 1: guest summary reports zero failures",
        guest_lines(&log1).iter().any(|l| l.starts_with("ctest: SUMMARY") && l.ends_with("fail=0")),
        "",
    );
    report.check(
        "boot 1: console output of a C program reached the serial log",
        log1.contains("c-hello: Hello from C on TigerOS! argc=2 argv0=/bin/c-hello.elf"),
        "",
    );
    report.check("boot 1: no kernel exception or panic", !log1.contains("KERNEL EXCEPTION") && !log1.contains("KERNEL PANIC"), "");
    report_measurements(&log1);

    println!("boot 2: same disk after a hard stop, verifying persistence...");
    let serial2 = evidence.join("boot2-serial.log");
    let mut child = boot(&image, &data, &serial2, opts)?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let second = wait_for(&mut child, &serial2, "ctest: DONE", Duration::from_secs(900));
    std::thread::sleep(Duration::from_millis(300));
    let log2 = read_log(&serial2);
    qmp.quit();
    let _ = child.wait();
    report.check("boot 2 completed", second.is_ok(), second.err().map(|e| e.to_string()).unwrap_or_default());
    check_boot(&mut report, &log2, SECOND_BOOT, "boot 2");
    report.check("boot 2: no kernel exception or panic", !log2.contains("KERNEL EXCEPTION") && !log2.contains("KERNEL PANIC"), "");

    let failures = report.failures();
    let verdict = format!(
        "TigerOS C test run: {}\nchecks={} failures={}\nmemory={} MiB\nboot1={}\nboot2={}\n",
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
        for line in guest_lines(&log1).iter().filter(|l| l.contains("FAIL")) {
            println!("  guest: {line}");
        }
        // A failed assertion names its file and line on the console, not in the
        // runner's one-line summary; show it, and keep this run's logs under a
        // name later runs will not overwrite (an intermittent failure's only
        // evidence is the run that failed).
        for line in log1.lines().filter(|l| l.contains("check failed") || l.contains("wanted -1 errno") || l.contains("wanted NULL")) {
            println!("  guest console: {line}");
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let kept = util::build_dir().join(format!("ctest-failed-{stamp}"));
        if std::fs::create_dir_all(&kept).is_ok() {
            for name in ["boot1-serial.log", "boot2-serial.log", "result.txt"] {
                let _ = std::fs::copy(evidence.join(name), kept.join(name));
            }
            println!("  failing run's logs kept in {}", kept.display());
        }
        return err(format!("{failures} C test check(s) failed; evidence in {}", evidence.display()));
    }
    Ok(())
}

/// Prints the measurement lines the guest produced, so they appear in the run output.
fn report_measurements(log: &str) {
    for line in guest_lines(log).iter().filter(|l| {
        l.starts_with("ctest: MEASURE")
            || l.starts_with("ctest: isolation")
            || l.starts_with("ctest: malformed")
            || l.starts_with("ctest: minigzip")
            || l.starts_with("ctest: zlib")
    }) {
        println!("  {line}");
    }
    for line in log.lines().filter(|l| l.contains("c-lowmem: lowmem:") || l.contains("c-runner: ctest: lowmem")) {
        if let Some(at) = line.find("lowmem:") {
            println!("  ctest: {}", &line[at..]);
        }
    }
}
