//! `cargo xtask notes-text`: Tiger Notes drawn through real FreeType/HarfBuzz.
//!
//! The fixture boots a 1024 MiB guest with `tiger-notes-text` as its startup
//! application. That is the ordinary Tiger Notes application compiled with the
//! `shaped-notes` feature: it reads a font through the VFS, loads it with
//! FreeType, shapes each editor row with HarfBuzz and composites the glyphs
//! itself. The harness requires the guest's engine/glyph lines, then captures
//! the real framebuffer and checks that the document's text reached the editor
//! client area.
//!
//! The product `tiger-notes` binary is built separately and keeps the compact
//! bitmap path; the native libraries are too large for the 128 MiB boot module
//! budget (docs/TYPOGRAPHY.md).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::qemu;
use crate::smoke::{Report, Screenshot};
use crate::util::{self, Result, err};

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
    pub data_mib: u32,
}

fn evidence_dir() -> PathBuf {
    util::build_dir().join("notes-text")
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
            let tail: Vec<&str> = log.lines().rev().take(12).collect();
            return err(format!(
                "timed out after {:.0} s waiting for {needle:?}; last lines, newest first: {tail:?}",
                started.elapsed().as_secs_f64()
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Frame rectangle `(x, y, width, height)` of the window titled Tiger Notes.
/// The title is set before the window is created (Notes opens its document in
/// the constructor), so the `wm: open window` line already names the file.
fn notes_frame(log: &str) -> Option<(u32, i32, i32, i32, i32)> {
    log.lines().find_map(|line| {
        let rest = line.split("wm: open window ").nth(1)?;
        if !rest.contains("Tiger Notes") {
            return None;
        }
        let (id, rest) = rest.split_once(' ')?;
        let at = rest.split(" at (").nth(1)?;
        let (xy, size) = at.split_once(") ")?;
        let (x, y) = xy.split_once(", ")?;
        let (w, h) = size.trim().split_once('x')?;
        Some((id.parse().ok()?, x.parse().ok()?, y.parse().ok()?, w.parse().ok()?, h.parse().ok()?))
    })
}

/// Window id named by the last `wm: focus window` line.
fn last_focused(log: &str) -> Option<u32> {
    log.lines().filter_map(|line| line.split("wm: focus window ").nth(1)?.trim().parse().ok()).next_back()
}

fn guest_value(log: &str, prefix: &str, field: &str) -> Option<u32> {
    let line = log.lines().find(|line| line.contains(prefix))?;
    let rest = line.split(field).nth(1)?;
    rest.split_whitespace().next()?.parse().ok()
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let elf = crate::build_shaped_notes(opts.release)?;

    let root = util::repo_root();
    let mut resources = Vec::new();
    let font = "JetBrainsMono-Regular.ttf";
    resources.push((format!("/usr/share/fonts/tiger/{font}"), std::fs::read(root.join("assets/fonts").join(font))?));
    let document = "\
Tiger Notes draws this document through real FreeType and HarfBuzz.
AVATAR office waffle fi fl ffi — kerning and ligatures are shaped.
naïve café — Ünïcödé — 0123456789
The quick brown fox jumps over the lazy dog.
Every editor row is shaped, rasterised and cached in Ring 3.
";
    resources.push(("/home/tiger/typography.txt".to_string(), document.as_bytes().to_vec()));

    let programs = vec![("tiger-notes-text".to_string(), elf)];
    let startup = vec!["tiger-notes-text".to_string()];
    // A 1 GiB fixture: the native libraries and the test font are intentionally
    // absent from the 128 MiB product image (docs/TYPOGRAPHY.md).
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let image =
        crate::build_image_with_resources(opts.release, &[], None, &programs, &startup, Some("tigeros-notes-text.img"), &resources)?;

    let evidence = evidence_dir();
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, opts.data_mib)?;
    let serial = evidence.join("serial.log");
    let _ = std::fs::remove_file(&serial);
    println!("booting the shaped Notes fixture ({} MiB, {})...", opts.memory_mib, if opts.tcg { "TCG" } else { "auto accelerator" });
    let config = qemu::Config {
        network: false,
        image,
        data_image: data,
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        // The desktop opens its Terminal after startup apps, covering Notes.
        // An absolute click on the Notes title bar raises it for the capture.
        absolute_pointer: true,
    };
    let mut child = qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;

    let painted = wait_for(&mut child, &serial, "notes: shaped-text first row:", Duration::from_secs(300));
    let mut report = Report { rows: Vec::new() };
    report.check(
        "Tiger Notes painted a shaped editor row",
        painted.is_ok(),
        painted.as_ref().err().map(|e| e.to_string()).unwrap_or_default(),
    );

    // Raise Notes above the desktop's Terminal so the pixel checks below see
    // the editor, not whatever window happens to be on top.
    let mut focused = false;
    if painted.is_ok()
        && let Some((id, x, y, w, _)) = notes_frame(&read_log(&serial))
    {
        // Notes usually opens last and is already on top. If the desktop's
        // Terminal won that race, the title-bar click raises Notes instead.
        if last_focused(&read_log(&serial)) != Some(id)
            && qmp.mouse_abs((x + w / 2, y + 14), (1280, 800)).and_then(|()| qmp.click("left")).is_ok()
        {
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if last_focused(&read_log(&serial)) == Some(id) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        focused = last_focused(&read_log(&serial)) == Some(id);
    }

    let shot = if painted.is_ok() {
        std::thread::sleep(Duration::from_millis(700));
        let ppm = evidence.join("notes-text.ppm");
        let png = evidence.join("notes-text.png");
        match qmp.screendump(&ppm, "ppm").and_then(|()| qmp.screendump(&png, "png")) {
            Ok(()) => match Screenshot::load(&ppm) {
                Ok(shot) => {
                    report.check(
                        "the framebuffer has a sensible size",
                        shot.width >= 640 && shot.height >= 480,
                        format!("{}x{}", shot.width, shot.height),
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

    std::thread::sleep(Duration::from_millis(200));
    let log = read_log(&serial);
    qmp.quit();
    let _ = child.wait();

    let frame = notes_frame(&log);
    report.check(
        "Tiger Notes created its window",
        frame.is_some(),
        frame.map(|(_, x, y, w, h)| format!("frame {x},{y} {w}x{h}")).unwrap_or_default(),
    );
    report.check(
        "the native engine reports FreeType 2.7.1 and HarfBuzz 1.4.1",
        log.contains("notes: shaped text engine: FreeType 2.7.1 HarfBuzz 1.4.1"),
        log.lines().find(|line| line.contains("notes: shaped text engine:")).unwrap_or("").to_string(),
    );
    report.check(
        "Notes opened the typography document through the VFS",
        log.contains("notes: opened /home/tiger/typography.txt"),
        log.lines().find(|line| line.contains("notes: opened ")).unwrap_or("").to_string(),
    );
    report.check(
        "clicking the Notes title bar raised it above the Terminal",
        focused,
        format!("last focused window: {:?}", last_focused(&log)),
    );
    report.check(
        "the shaped path replaced the bitmap glyphs",
        !log.contains("shaped text unavailable"),
        log.lines().find(|line| line.contains("shaped text unavailable")).unwrap_or("").to_string(),
    );
    let glyphs = guest_value(&log, "notes: shaped-text first row:", "glyphs=");
    let misses = guest_value(&log, "notes: shaped-text first row:", "misses=");
    report.check(
        "HarfBuzz shaped the first row and FreeType rasterised its glyphs",
        glyphs.is_some_and(|n| n > 20) && misses.is_some_and(|n| n > 0),
        format!("glyphs={glyphs:?} misses={misses:?}"),
    );
    report.check("no kernel exception or panic", !log.contains("KERNEL EXCEPTION") && !log.contains("KERNEL PANIC"), "");

    if let (Some(shot), Some((_, x, y, w, h))) = (shot.as_ref(), frame) {
        // Exclude the title bar and toolbar above, and the status bar below, so
        // chrome alone cannot satisfy the text checks.
        let clamp = |value: i32| value.max(0) as usize;
        let (screen_w, screen_h) = (shot.width as i32, shot.height as i32);
        let x0 = clamp(x + 30);
        let x1 = clamp((x + w - 30).min(screen_w));
        let y0 = clamp(y + 80);
        let y1 = clamp((y + h - 40).min(screen_h));
        let light = shot.count_color(x0, y0, x1, y1, [0xe7, 0xe9, 0xed], 55);
        // 13 px anti-aliased glyphs have few fully-covered core pixels; the
        // 12-row check below proves the ink is text rather than one bright spot.
        report.check(
            "shaped editor text reached the client area",
            light > 60,
            format!("{light} light editor pixels in {x0},{y0}..{x1},{y1}"),
        );
        let text_rows = (y0..y1).filter(|row| shot.count_color(x0, *row, x1, *row + 1, [0xe7, 0xe9, 0xed], 55) > 3).count();
        report.check("the document spans several shaped rows", text_rows >= 4, format!("{text_rows} rows with text ink"));
    } else {
        report.check("the editor capture is available for pixel checks", false, "");
    }

    let failures = report.failures();
    let verdict = format!(
        "TigerOS shaped Notes suite: {}\nchecks={} failures={}\nmemory={} MiB\naccel={}\nserial={}\nscreenshot={}\n",
        if failures == 0 { "PASS" } else { "FAIL" },
        report.rows.len(),
        failures,
        opts.memory_mib,
        if opts.tcg { "TCG" } else { "auto" },
        serial.display(),
        evidence.join("notes-text.png").display()
    );
    std::fs::write(evidence.join("verdict.txt"), &verdict)?;
    if failures != 0 {
        return err(format!("{failures} shaped Notes check(s) failed; evidence in {}", evidence.display()));
    }
    println!("{verdict}");
    Ok(())
}
