//! `cargo xtask js`: boot StoatOS with the genuine SpiderMonkey shell and run
//! the JavaScript acceptance script natively. The shell is deliberately not
//! part of the base 128 MiB image; this image is explicitly a large-payload
//! test image and boots with 1 GiB.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::cbuild;
use crate::qemu;
use crate::util::{self, Result, err};

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
    pub data_mib: u32,
}

fn evidence_dir() -> PathBuf {
    util::build_dir().join("js-shell")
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
            return err("the kernel reported a fatal error before the js shell finished");
        }
        if let Some(status) = child.try_wait()? {
            return err(format!("QEMU exited ({status}) before {needle:?} appeared"));
        }
        if started.elapsed() > timeout {
            let tail: Vec<&str> = log.lines().rev().take(10).collect();
            return err(format!(
                "timed out after {:.0} s waiting for {needle:?}; last lines, newest first: {tail:?}",
                started.elapsed().as_secs_f64()
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let toolchain = cbuild::Toolchain::find()?;
    println!("C toolchain: {}", toolchain.describe());
    let libc = cbuild::build_libc(&toolchain)?;
    let shell = util::repo_root().join("build/ext/gecko-build/dist/bin/js");
    if !shell.is_file() {
        return err(format!("SpiderMonkey shell is not linked at {}; run the Mozilla build first", shell.display()));
    }
    let shell_bytes = std::fs::read(&shell)?;
    if !shell_bytes.starts_with(b"\x7fELF") {
        return err("the SpiderMonkey shell is not an ELF executable");
    }
    println!("SpiderMonkey shell: {} ({} bytes)", shell.display(), shell_bytes.len());

    let programs = cbuild::build_named(&toolchain, &libc, &["js-runner"])?;
    if !programs.iter().any(|(name, _)| name == "c-js-runner") {
        return err("c-js-runner was not built");
    }
    let mut extra_apps = programs;
    extra_apps.push(("js".to_string(), shell.clone()));
    let smoke = util::repo_root().join("userland/js/smoke.js");
    let resources = vec![("/js/smoke.js".to_string(), std::fs::read(&smoke)?)];

    // This is a dedicated large test image; the base OS image keeps the 128 MiB
    // initramfs budget. The shell is never packed into the product image.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let image = crate::build_image_with_resources(
        opts.release,
        &[],
        None,
        &extra_apps,
        &["c-js-runner".to_string()],
        Some("stoatos-js.img"),
        &resources,
    )?;

    let evidence = evidence_dir();
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    let _ = std::fs::remove_file(&data);
    crate::image::ensure_data_image_mib(&data, opts.data_mib)?;
    let serial = evidence.join("serial.log");
    let _ = std::fs::remove_file(&serial);
    println!("booting the guest ({} MiB, {})...", opts.memory_mib, if opts.tcg { "TCG" } else { "auto accelerator" });
    let config = qemu::Config {
        network: false,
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
    let finished = wait_for(&mut child, &serial, "js-runner: DONE", Duration::from_secs(1800));
    std::thread::sleep(Duration::from_millis(300));
    let log = read_log(&serial);
    qmp.quit();
    let _ = child.wait();

    let mut failures = 0usize;
    let mut passed = 0usize;
    for line in log.lines().filter(|line| line.contains("JS-")) {
        if let Some(rest) = line.find("JS-PASS ").map(|at| &line[at + 8..]) {
            println!("  [PASS] {rest}");
            passed += 1;
        } else if let Some(rest) = line.find("JS-FAIL ").map(|at| &line[at + 8..]) {
            println!("  [FAIL] {rest}");
            failures += 1;
        } else if let Some(rest) = line.find("JS-SKIP ").map(|at| &line[at + 8..]) {
            println!("  [SKIP] {rest}");
        }
    }
    let done = log.lines().any(|line| line.contains("JS-DONE"));
    let exit_zero = log.lines().any(|line| line.contains("js-runner: EXIT 0"));
    let no_kernel_fault = !log.contains("KERNEL EXCEPTION") && !log.contains("KERNEL PANIC");
    println!("JavaScript checks: {passed} passed, {failures} failed, done={done}, exit0={exit_zero}");
    let serial_ok = finished.is_ok();
    let result = serial_ok && done && exit_zero && failures == 0 && no_kernel_fault && passed > 0;
    let verdict = format!(
        "StoatOS SpiderMonkey shell: {}\nchecks={passed} failures={failures}\nserial={}\n",
        if result { "GUEST-VERIFIED" } else { "FAILED" },
        serial.display()
    );
    std::fs::write(evidence.join("result.txt"), &verdict)?;
    println!("{verdict}");
    if !result {
        if let Err(error) = finished {
            println!("  boot error: {error}");
        }
        return err("SpiderMonkey shell did not complete successfully");
    }
    Ok(())
}
