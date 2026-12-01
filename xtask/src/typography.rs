//! `cargo xtask typography`: boots the real desktop and runs the native
//! FreeType + HarfBuzz demonstration as a startup application.
//!
//! The guest prints one `fontdemo: PASS|FAIL <check>` line per invariant. This
//! harness requires every expected PASS, rejects any FAIL, then captures the
//! actual QEMU framebuffer with `screendump` and checks that the shaped text
//! reached the compositor. The demo runs in a normal Ring 3 process with the
//! same font files a desktop application would load from `/usr/share/fonts`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::cbuild;
use crate::cports;
use crate::qemu;
use crate::smoke::{Report, Screenshot};
use crate::util::{self, Result, err};

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
    pub data_mib: u32,
}

/// Every check the guest must report, in addition to `SUMMARY fail=0`.
const EXPECTED: &[&str] = &[
    "freetype-version",
    "harfbuzz-version",
    "font-load",
    "glyph-map",
    "font-metrics",
    "glyph-raster",
    "arabic-joining",
    "arabic-ligature",
    "arabic-marks",
    "kerning",
    "combining-mark",
    "opentype-feature",
    "invalid-utf8",
    "malformed-font",
    "glyph-cache",
    "pixel-output",
    "window-create",
    "window-present",
];

fn evidence_dir() -> PathBuf {
    util::build_dir().join("typography")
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
            return err(format!("the kernel reported a fatal error before {needle:?}"));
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
    let (_, elf) = cports::build_fontdemo(&toolchain, &libc)?;
    println!("fontdemo: {}", elf.display());

    let root = util::repo_root();
    let mut resources = Vec::new();
    for name in ["Inter-Regular.ttf", "Inter-SemiBold.ttf", "NotoNaskhArabic-Regular.ttf"] {
        resources.push((format!("/usr/share/fonts/stoat/{name}"), std::fs::read(root.join("assets/fonts").join(name))?));
    }
    let programs = vec![("fontdemo".to_string(), elf)];
    // The startup list is read from the trusted initramfs by the kernel. It is
    // the same deployment path the external-app SDK uses.
    let startup = vec!["fontdemo".to_string()];
    // This is a 1 GiB test fixture, not the 128 MiB product image: the desktop,
    // the built-in applications and the demo exceed Limine's 2800 KiB payload
    // budget. The product image and `bootlimit` are built by their own gates
    // and are unaffected.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let image =
        crate::build_image_with_resources(opts.release, &[], None, &programs, &startup, Some("stoatos-typography.img"), &resources)?;

    let evidence = evidence_dir();
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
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

    let ready = wait_for(&mut child, &serial, "fontdemo: READY", Duration::from_secs(300));
    let mut report = Report { rows: Vec::new() };
    report.check(
        "the demo created and presented its window",
        ready.is_ok(),
        ready.as_ref().err().map(|e| e.to_string()).unwrap_or_default(),
    );

    let shot = if ready.is_ok() {
        std::thread::sleep(Duration::from_millis(800));
        let ppm = evidence.join("fontdemo.ppm");
        let png = evidence.join("fontdemo.png");
        let captured = qmp.screendump(&ppm, "ppm").and_then(|()| qmp.screendump(&png, "png"));
        match captured {
            Ok(()) => match Screenshot::load(&ppm) {
                Ok(shot) => {
                    report.check(
                        "the framebuffer has a sensible size",
                        shot.width >= 640 && shot.height >= 480,
                        format!("{}x{}", shot.width, shot.height),
                    );
                    report.check(
                        "the composited window is not blank",
                        shot.distinct_colors() > 200 && shot.lit_fraction() > 0.2,
                        format!("{} colours, {:.2} lit", shot.distinct_colors(), shot.lit_fraction()),
                    );
                    // The WM opens this window at (184, 42); exclude the title
                    // bar, dock, desktop icons and wallpaper so a blank client
                    // surface cannot pass on chrome pixels alone.
                    let glyph_pixels = shot.count_color(205, 105, 1115, 700, [0xd8, 0xe0, 0xee], 50);
                    report.check(
                        "anti-aliased light text reached the window client area",
                        glyph_pixels > 600,
                        format!("{glyph_pixels} light client pixels"),
                    );
                    let accent_pixels = shot.count_color(205, 105, 1115, 700, [0x5e, 0xc8, 0xff], 60);
                    report.check(
                        "the typography accent reached the window client area",
                        accent_pixels > 50,
                        format!("{accent_pixels} accent client pixels"),
                    );
                    Some(shot)
                }
                Err(error) => {
                    report.check("the screenshot decodes", false, error.to_string());
                    None
                }
            },
            Err(error) => {
                report.check("the screenshot was captured", false, error.to_string());
                None
            }
        }
    } else {
        None
    };

    let finished = wait_for(&mut child, &serial, "fontdemo: SUMMARY", Duration::from_secs(120));
    std::thread::sleep(Duration::from_millis(200));
    let log = read_log(&serial);
    qmp.quit();
    let _ = child.wait();

    // The kernel prefixes guest output with `user: pid=... fontdemo: `, so the
    // last occurrence is the program's own line, not the logger's tag.
    let lines: Vec<&str> = log.lines().filter_map(|line| line.rfind("fontdemo: ").map(|at| &line[at..])).collect();
    for name in EXPECTED {
        let pass = lines.iter().any(|line| **line == format!("fontdemo: PASS {name}"));
        let failure = lines.iter().find(|line| line.starts_with(&format!("fontdemo: FAIL {name}:")));
        report.check(name, pass && failure.is_none(), failure.map(|line| line.to_string()).unwrap_or_default());
    }
    let failed: Vec<&&str> = lines.iter().filter(|line| line.starts_with("fontdemo: FAIL")).collect();
    report.check("no failed guest checks", failed.is_empty(), format!("{failed:?}"));
    report.check(
        "guest summary reports zero failures",
        finished.is_ok() && lines.iter().any(|line| line.starts_with("fontdemo: SUMMARY") && line.ends_with("fail=0")),
        finished.err().map(|e| e.to_string()).unwrap_or_default(),
    );
    report.check("no kernel exception or panic", !log.contains("KERNEL EXCEPTION") && !log.contains("KERNEL PANIC"), "");

    let failures = report.failures();
    let verdict = format!(
        "StoatOS typography suite: {}\nchecks={} failures={}\nmemory={} MiB\naccel={}\nserial={}\nscreenshot={}\n",
        if failures == 0 { "PASS" } else { "FAIL" },
        report.rows.len(),
        failures,
        opts.memory_mib,
        if opts.tcg { "TCG" } else { "auto" },
        serial.display(),
        evidence.join("fontdemo.png").display()
    );
    std::fs::write(evidence.join("verdict.txt"), &verdict)?;
    if failures != 0 {
        return err(format!("{failures} typography check(s) failed; evidence in {}", evidence.display()));
    }
    println!("{verdict}");
    let _ = shot;
    Ok(())
}
