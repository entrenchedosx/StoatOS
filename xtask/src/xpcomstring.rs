//! `cargo xtask xpcom-string`: build the genuine Mozilla XPCOM string layer
//! (`xpcom/string`, `xpcom/ds/nsTArray.cpp`, `xpcom/base/nsCRTGlue.cpp`), the
//! real Rust `nsstring` bridge, and the Mozilla units they reference from the
//! pinned Gecko tree, then execute the acceptance program in TigerOS.
//!
//! This is a component slice, not libxul: no XPCOM component manager, no
//! nsDebugImpl and no Gecko runtime is claimed. Every C++ and Rust source in
//! the build comes from the pinned Mozilla revision; the only platform file is
//! `userland/ports/xpcomstring/oom_abort.cpp`, which supplies the documented
//! `NS_ABORT_OOM` crash contract because nsDebugImpl is not part of the slice.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::cbuild;
use crate::gatelog;
use crate::mozilla_native::{MOZILLA_REVISION, NATIVE_TARGET, revision, run_logged};
use crate::qemu;
use crate::util::{self, Result, err};
use crate::xpcom_build::{self, Compiler};

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
    pub data_mib: u32,
}

/// Every check the guest must report exactly once. A deleted, duplicated or
/// skipped case fails the gate even if every remaining line says PASS.
const EXPECTED_CHECKS: &[&str] = &[
    "literal-assign-and-append",
    "truncate-and-set-length",
    "append-int-decimal-and-hex",
    "utf8-to-utf16-bmp",
    "utf8-to-utf16-surrogate-pair",
    "utf16-to-utf8-astral",
    "utf16-to-utf8-mixed",
    "utf8-roundtrip",
    "invalid-utf8-becomes-replacement",
    "truncated-utf8-becomes-replacement",
    "append-utf16-to-utf8",
    "formatter-string-int-double",
    "formatter-width-flags-and-leading-zero",
    "formatter-utf16-string",
    "formatter-64-bit-integer",
    "copy-on-write-isolation",
    "replace-literal",
    "compress-whitespace",
    "dependent-cstring-find",
    "case-insensitive-compare",
    "tarray-storage-sort-remove",
];

fn stage_dir() -> PathBuf {
    util::build_dir().join("xpcom-string")
}

fn ensure_headers(gecko: &Path, include: &Path, python: &Path, stage: &Path) -> Result<()> {
    xpcom_build::generate_error_list(gecko, include, python, stage)?;
    let idls: Vec<PathBuf> = [
        "xpcom/base/nsISupports.idl",
        "xpcom/base/nsrootidl.idl",
        "xpcom/io/nsIInputStream.idl",
        "xpcom/io/nsIOutputStream.idl",
    ]
    .iter()
    .map(|path| gecko.join(path))
    .collect();
    xpcom_build::generate_idl_headers(
        gecko,
        include,
        python,
        stage,
        &idls,
        &[gecko.join("xpcom/base"), gecko.join("xpcom/io")],
        "xpidl",
    )?;

    // Mozilla's export step maps these headers into `dist/include/mozilla`;
    // the JS configure does not produce them, so copy the pinned files. A few
    // headers live outside the sparse checkout and come from the pinned blob.
    let exports: [(&str, &str); 3] = [
        ("xpcom/base/Logging.h", "mozilla/Logging.h"),
        ("xpcom/threads/StaticString.h", "mozilla/StaticString.h"),
        ("xpcom/ds/ArrayIterator.h", "mozilla/ArrayIterator.h"),
    ];
    for (source, destination) in exports {
        xpcom_build::export_header(gecko, include, source, destination)?;
    }
    let remove_paren = include.join("mozilla/dom/quota/RemoveParen.h");
    std::fs::create_dir_all(remove_paren.parent().expect("header directory"))?;
    std::fs::write(&remove_paren, xpcom_build::pinned_blob(gecko, "dom/quota/RemoveParen.h")?)?;
    let region = include.join("nsRegionFwd.h");
    std::fs::write(&region, xpcom_build::pinned_blob(gecko, "gfx/src/nsRegionFwd.h")?)?;
    Ok(())
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let root = util::repo_root();
    let gecko = root.join("build/ext/gecko-dev");
    let stage = stage_dir();
    // Evidence must describe this run, not a previous source list.
    let logs = stage.join("logs");
    xpcom_build::reset_dir(&logs, "XPCOM logs")?;
    util::reset_file(&stage.join("result.txt"), "XPCOM result")?;
    util::reset_file(&stage.join("serial.log"), "XPCOM serial log")?;
    util::reset_file(&stage.join("xpcom-string-test.elf"), "XPCOM test ELF")?;

    println!("gate 1/5: pinned Mozilla source and configured headers");
    let actual = revision(&gecko)?;
    if actual != MOZILLA_REVISION {
        return err(format!("Mozilla is at {actual}, expected pinned {MOZILLA_REVISION}"));
    }
    // Host-executed Python and Cargo sources must not be silently modified.
    xpcom_build::clear_python_caches(&gecko)?;
    xpcom_build::verify_gecko_integrity(&root, &gecko)?;
    let dist_include = root.join("build/ext/gecko-build/dist/include");
    if !dist_include.join("mozilla/Assertions.h").is_file() {
        return err(
            "the Mozilla object directory has no exported headers; run the documented js/src configure (build/gecko-configure.sh) first",
        );
    }
    let python = xpcom_build::moz_python()?;
    let include = stage.join("include");
    // Recreate the header tree so a stale generated header cannot shadow a
    // current one.
    xpcom_build::reset_dir(&include, "XPCOM headers")?;
    ensure_headers(&gecko, &include, &python, &stage)?;
    println!("Mozilla revision: {actual}");

    println!("gate 2/5: C/C++ toolchain and runtime");
    let toolchain = cbuild::Toolchain::find()?;
    println!("C toolchain: {}", toolchain.describe());
    let libc = cbuild::build_libc(&toolchain)?;
    let cxx = libc.cxx.clone().ok_or("the pinned libc++ sources are missing; run `cargo xtask fetch-libcxx`")?;
    // Read the selected toolchain and regenerate both driver wrappers. A stale
    // `build/tigeros-*.bat` must never be executed just because it exists.
    let (cc_wrapper, cxx_wrapper) = cbuild::fresh_compiler_wrappers(&stage, &toolchain)?;
    let nspr = util::build_dir().join("c/ports/nspr/libnspr4.a");
    if !nspr.is_file() {
        return err("the guest NSPR archive is missing; run `cargo xtask nspr` once to build it");
    }

    let compiler = Compiler {
        cxx: cxx_wrapper.clone(),
        includes: vec![
            include.clone(),
            dist_include.clone(),
            gecko.join("xpcom/string"),
            gecko.join("xpcom/base"),
            gecko.join("xpcom/build"),
            gecko.join("xpcom/ds"),
            gecko.join("gfx/src"),
            gecko.join("mfbt"),
            root.join("userland/libc/include"),
            root.join("build/ext/nspr-4.35/nspr/pr/include"),
            root.join("build/ext/nspr-4.35/nspr/lib/libc/include"),
            root.join("build/ext/nspr-4.35/tiger-src/pr/include"),
        ],
        stage: stage.clone(),
    };
    let objects = stage.join("obj");
    xpcom_build::reset_dir(&objects, "XPCOM objects")?;
    let defines = ["MOZILLA_CLIENT", "MOZILLA_INTERNAL_API", "XP_UNIX=1", "HAVE_64BIT_BUILD=1", "NDEBUG=1"];

    println!("gate 3/5: compile the genuine XPCOM string layer and its dependencies");
    let mut built = xpcom_build::compile_string_layer(&compiler, &gecko, &objects, &defines, &[])?;
    let test_source = root.join("userland/ports/xpcomstring/string_test.cpp");
    let test_object = objects.join("string-test.o");
    compiler.compile_checked(&test_source, &test_object, &defines, &[], "string-test")?;
    built.push(test_object);
    let oom_object = objects.join("oom-abort.o");
    compiler.compile_checked(&root.join("userland/ports/xpcomstring/oom_abort.cpp"), &oom_object, &defines, &[], "oom-abort")?;
    built.push(oom_object);

    println!("gate 4/5: build the Rust nsstring bridge and link");
    let rust_archive = xpcom_build::build_rust_nsstring(
        &gecko,
        &stage,
        &root.join(NATIVE_TARGET),
        &cxx_wrapper,
        &cc_wrapper,
        toolchain.ar(),
    )?;
    println!("Rust nsstring archive: {} ({} bytes)", rust_archive.display(), std::fs::metadata(&rust_archive)?.len());
    let elf = stage.join("xpcom-string-test.elf");
    let mut link = Command::new(toolchain.lld());
    link.args(["--image-base=0x400000", "-e", "_start"])
        .args(["-z", "max-page-size=4096", "-z", "separate-code", "-z", "norelro"])
        .args(["--no-dynamic-linker", "--build-id=none", "--gc-sections", "-static", "--eh-frame-hdr"])
        .args(["-z", "stack-size=262144"])
        .arg("-o")
        .arg(&elf)
        .arg(&libc.crt0)
        .args(&built)
        .arg(&rust_archive)
        .arg(&nspr)
        .arg(&cxx)
        .arg(&libc.archive);
    run_logged(link, &stage.join("logs/link.log"), "XPCOM string link")?;
    cbuild::verify_executable(&elf)?;
    println!("test ELF: {} ({} bytes)", elf.display(), std::fs::metadata(&elf)?.len());

    println!("gate 5/5: boot TigerOS and execute the XPCOM string suite");
    let extra_apps = vec![("xpcom-string-test".to_string(), elf)];
    let startup = vec!["xpcom-string-test".to_string()];
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let image = crate::build_image_with_resources(opts.release, &[], None, &extra_apps, &startup, Some("tigeros-xpcom.img"), &[])?;
    let data = stage.join("data.img");
    util::reset_file(&data, "XPCOM data image")?;
    crate::image::ensure_data_image_mib(&data, opts.data_mib)?;
    let serial = stage.join("serial.log");
    util::reset_file(&serial, "XPCOM serial log")?;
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
    let mut qmp = qemu::qmp_for_gate(&mut child)?;
    let done_wait = wait_for(&mut child, &serial, "XPCOM-DONE", "xpcom-string-test", Duration::from_secs(900));
    let exit_wait: Result<()> = if done_wait.is_ok() {
        wait_for_app_exit(&mut child, &serial, "xpcom-string-test", Duration::from_secs(30))
    } else {
        Err("the suite did not reach its DONE marker".into())
    };
    let shutdown = qemu::shutdown(&mut qmp, &mut child, Duration::from_secs(10));
    let log = std::fs::read(&serial).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
    let report = gatelog::parse(
        &log,
        &gatelog::Expectation {
            prefix: "XPCOM",
            app: "xpcom-string-test",
            names: EXPECTED_CHECKS,
            require_mem: false,
        },
    );

    for line in log.lines() {
        if let Some(rest) = line.find("XPCOM-PASS ").map(|at| line[at + 11..].trim_end()) {
            println!("  [PASS] {rest}");
        } else if let Some(rest) = line.find("XPCOM-FAIL ").map(|at| line[at + 11..].trim_end()) {
            println!("  [FAIL] {rest}");
        }
    }
    let totals_match = report.done_totals == Some((report.passed, report.failures));
    let done = report.done_count == 1;
    println!(
        "XPCOM string checks: {} passed, {} failed, done={done}, totals_match={totals_match}, missing={}, duplicates={}, unexpected={}, app_exit={}",
        report.passed,
        report.failures,
        report.missing.len(),
        report.duplicates.len(),
        report.unexpected.len(),
        report.app_exit_ok
    );
    let result = done_wait.is_ok() && exit_wait.is_ok() && shutdown.is_ok() && report.accepted();
    let verdict = format!(
        "TigerOS XPCOM string layer: {}\nchecks={}/{} failures={}\nserial={}\n",
        if result { "GUEST-VERIFIED" } else { "FAILED" },
        report.passed,
        EXPECTED_CHECKS.len(),
        report.failures,
        serial.display()
    );
    std::fs::write(stage.join("result.txt"), &verdict)?;
    println!("{verdict}");
    if !result {
        if let Err(error) = done_wait {
            println!("  boot error: {error}");
        }
        if let Err(error) = exit_wait {
            println!("  exit error: {error}");
        }
        if let Err(error) = shutdown {
            println!("  shutdown error: {error}");
        }
        if !report.missing.is_empty() {
            println!("  missing checks: {:?}", report.missing);
        }
        if !report.duplicates.is_empty() {
            println!("  duplicate checks: {:?}", report.duplicates);
        }
        if !report.unexpected.is_empty() {
            println!("  unexpected checks: {:?}", report.unexpected);
        }
        if !report.unknown.is_empty() {
            println!("  unrecognised suite output: {:?}", report.unknown);
        }
        return err("the XPCOM string suite did not complete successfully");
    }
    Ok(())
}

fn wait_for_app_exit(child: &mut std::process::Child, serial: &Path, app: &str, timeout: Duration) -> Result<()> {
    let started = Instant::now();
    loop {
        let log = std::fs::read(serial).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
        // Only the kernel's process-exit record counts; a test banner that
        // happens to contain the app name and status must not end the wait.
        if let Some(status) = gatelog::app_status(&log, app) {
            if status == 0 {
                return Ok(());
            }
            return err(format!("{app} exited with status {status}"));
        }
        if log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            return err("the kernel reported a fatal error before the XPCOM suite exited");
        }
        if let Some(status) = child.try_wait()? {
            return err(format!("QEMU exited ({status}) before {app} reported its exit status"));
        }
        if started.elapsed() > timeout {
            return err(format!("timed out waiting for {app} to exit"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn wait_for(child: &mut std::process::Child, serial: &Path, needle: &str, app: &str, timeout: Duration) -> Result<()> {
    let started = Instant::now();
    loop {
        let log = std::fs::read(serial).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
        if log.contains(needle) {
            return Ok(());
        }
        if let Some(status) = gatelog::app_status(&log, app) {
            return err(format!("{app} exited with status {status} before {needle:?} appeared"));
        }
        if log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            return err("the kernel reported a fatal error before the XPCOM suite finished");
        }
        if let Some(status) = child.try_wait()? {
            return err(format!("QEMU exited ({status}) before {needle:?} appeared"));
        }
        if started.elapsed() > timeout {
            let tail: Vec<&str> = log.lines().rev().take(12).collect();
            return err(format!("timed out waiting for {needle:?}; last lines, newest first: {tail:?}"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_expected_check_is_unique_and_present_once_in_the_guest_source() {
        let source = include_str!("../../userland/ports/xpcomstring/string_test.cpp");
        let mut seen = std::collections::BTreeSet::new();
        for name in EXPECTED_CHECKS {
            assert!(seen.insert(*name), "duplicate expected check: {name}");
            let needle = format!("check(\"{name}\"");
            assert_eq!(source.matches(&needle).count(), 1, "guest source does not call {name} exactly once");
        }
    }
}
