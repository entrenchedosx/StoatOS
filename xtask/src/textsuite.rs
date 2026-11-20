//! `cargo xtask text-suite`: the shared Tiger Type library's native tests.
//!
//! Boots a real TigerOS guest with the genuine FreeType/HarfBuzz/ICU library,
//! the two installed test faces and `tiger-text-test`, a normal Ring 3 binary.
//! The program prints one `tt: PASS|FAIL name` line per check; this gate fails
//! on any FAIL, a non-zero summary, or a kernel panic. No framebuffer is
//! involved: these are exact shaping/cluster/bidi references, not pixel counts.

use std::path::PathBuf;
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

fn evidence_dir() -> PathBuf {
    util::build_dir().join("text-suite")
}

fn read_log(serial: &std::path::Path) -> String {
    std::fs::read(serial).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

/// Builds `tiger-text-test` against the shared library.
pub fn build_test(release: bool) -> Result<PathBuf> {
    let root = util::repo_root();
    let toolchain = cbuild::Toolchain::find()?;
    let (include, inputs) = crate::cports::tiger_text_link_inputs(&toolchain)?;
    let libc = cbuild::build_libc(&toolchain)?;
    let out = root.join("build/c/ports/tiger-text-test");
    std::fs::create_dir_all(&out)?;
    let object = out.join("tiger_text_test.o");
    cbuild::compile(
        &toolchain,
        &cbuild::Compile {
            source: &root.join("userland/programs/tiger_text_test.c"),
            object: &object,
            include_dirs: &[include],
            defines: &[],
            strict: true,
        },
    )?;
    let mut objects = vec![object];
    objects.extend(inputs);
    let elf = cbuild::link(&toolchain, &libc, &cbuild::LinkSpec { name: "tiger-text-test", objects: &objects, stack_kib: 512 })?;
    println!(
        "tiger-text-test: {} ({} bytes, {})",
        elf.display(),
        std::fs::metadata(&elf)?.len(),
        if release { "release" } else { "debug" }
    );
    Ok(elf)
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let elf = build_test(opts.release)?;
    let root = util::repo_root();
    let mut resources = Vec::new();
    for font in ["JetBrainsMono-Regular.ttf", "NotoNaskhArabic-Regular.ttf"] {
        resources.push((format!("/usr/share/fonts/tiger/{font}"), std::fs::read(root.join("assets/fonts").join(font))?));
    }
    let programs = vec![("tiger-text-test".to_string(), elf)];
    let startup = vec!["tiger-text-test".to_string()];
    // The native archives and fonts are a test payload, not the product image.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let image =
        crate::build_image_with_resources(opts.release, &[], None, &programs, &startup, Some("tigeros-text-suite.img"), &resources)?;

    let evidence = evidence_dir();
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, opts.data_mib)?;
    let serial = evidence.join("serial.log");
    let _ = std::fs::remove_file(&serial);
    println!("booting the text suite ({} MiB, {})...", opts.memory_mib, if opts.tcg { "TCG" } else { "auto accelerator" });
    let config = qemu::Config {
        network: false,
        image,
        data_image: data,
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: false,
        absolute_pointer: false,
    };
    let mut child = qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let started = Instant::now();
    loop {
        let log = read_log(&serial);
        if log.contains("tt: SUMMARY") || log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            break;
        }
        if let Some(status) = child.try_wait()? {
            let _ = status;
            break;
        }
        if started.elapsed() > Duration::from_secs(240) {
            let _ = child.kill();
            let _ = child.wait();
            return err(format!("timed out waiting for the text suite; serial log: {}", serial.display()));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    std::thread::sleep(Duration::from_millis(300));
    let _ = child.kill();
    let _ = child.wait();
    let log = read_log(&serial);

    let mut report = Report { rows: Vec::new() };
    report.check(
        "the native engine reports FreeType 2.7.1, HarfBuzz 1.4.1 and ICU 58",
        log.contains("hb=1.4.1") && log.contains("icu=58"),
        log.lines().find(|line| line.contains("tt: PASS engine-versions")).unwrap_or("").to_string(),
    );
    report.check(
        "no guest check failed",
        log.lines().all(|line| !line.contains("tt: FAIL")),
        format!("{} FAIL line(s)", log.lines().filter(|line| line.contains("tt: FAIL")).count()),
    );
    let summary = log.lines().rev().find(|line| line.contains("tt: SUMMARY")).unwrap_or("").trim().to_string();
    report.check("the suite ran to a zero-failure summary", summary.ends_with("fail=0"), summary.clone());
    report.check(
        "bidi, fallback, clusters, cache and malformed-font checks all ran",
        log.contains("tt: PASS bidi-rtl-base")
            && log.contains("tt: PASS bidi-mixed-visual")
            && log.contains("tt: PASS fallback-arabic")
            && log.contains("tt: PASS grapheme-cluster")
            && log.contains("tt: PASS cache-eviction")
            && log.contains("tt: PASS malformed-fonts"),
        String::new(),
    );
    report.check("no kernel exception or panic", !log.contains("KERNEL EXCEPTION") && !log.contains("KERNEL PANIC"), "");

    let failures = report.failures();
    let verdict = format!(
        "TigerOS text suite: {}\nchecks={} failures={}\nguest={}\nserial={}\n",
        if failures == 0 { "PASS" } else { "FAIL" },
        report.rows.len(),
        failures,
        summary,
        serial.display()
    );
    std::fs::write(evidence.join("verdict.txt"), &verdict)?;
    if failures != 0 {
        return err(format!("{failures} text-suite check(s) failed; serial log: {}", serial.display()));
    }
    println!("{verdict}");
    Ok(())
}
