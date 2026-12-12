//! Deterministic same-frame glass-cache acceptance (`cargo xtask glasscheck`).
//!
//! The kernel image is built with `glass-cache-check`: after every composition
//! it paints the identical desktop state again with all retained glass bodies
//! bypassed and compares the two complete framebuffers before presentation.
//! This scenario drives real input through a glass window and checks the
//! guest's absolute pixel diagnostics. `--fault glass-cache` builds the
//! test-only icon-invalidation defect and requires the comparator to report it.

use std::time::Duration;

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout};
use crate::smoke::{Report, boot_guest};
use crate::util::{self, Result};

fn mismatch_lines(log: &str) -> usize {
    log.lines().filter(|line| line.contains("glass-check") && line.contains("MISMATCH")).count()
}

fn comparisons(log: &str) -> usize {
    log.lines()
        .filter(|line| line.contains("glass-check: compared frame="))
        .filter_map(|line| line.split("frame=").nth(1)?.split_whitespace().next()?.parse::<usize>().ok())
        .max()
        .unwrap_or(0)
}

fn log_tail(log: &str, needle: &str) -> String {
    log.lines().filter(|line| line.contains(needle)).take(4).collect::<Vec<_>>().join(" | ")
}

/// Drags one window edge by `delta`, then lets the compositor present the
/// result before the next pointer gesture. Every edge uses a point that the
/// window manager's resize band accepts rather than a title-bar or clientarea
/// point.
fn resize(d: &mut Driver<'_>, id: u32, corner: bool, edge: char, delta: (i32, i32)) -> Result<()> {
    let (x, y, w, h) = d.frame(id)?;
    let point = if corner {
        (x + w - 1, y + h - 1)
    } else {
        match edge {
            'r' => (x + w - 1, y + h / 2),
            'l' => (x, y + h / 2),
            'b' => (x + w / 2, y + h - 1),
            't' => (x + w / 2, y),
            _ => (x + w - 1, y + h - 1),
        }
    };
    d.drag(point, delta)?;
    std::thread::sleep(Duration::from_millis(700));
    Ok(())
}

pub fn run(release: bool, tcg: bool, memory_mib: u32, fault: bool, direct: bool) -> Result<()> {
    // This scene drives the product desktop. Packing the full probe set into
    // its initramfs pushes the image past the Limine boot-module budget.
    crate::set_image_profile(crate::ImageProfile::Product);
    let mut features = vec!["glass-cache-check"];
    if fault {
        features.push("glass-cache-check-fault");
    }
    if direct {
        features.push("glass-cache-check-off");
    }
    let image = crate::build_image_with_resources(
        release,
        &features,
        None,
        &[],
        &[],
        Some(match (fault, direct) {
            (true, _) => "stoatos-glasscheck-fault.img",
            (_, true) => "stoatos-glasscheck-direct.img",
            _ => "stoatos-glasscheck.img",
        }),
        &[],
    )?;
    let name = match (fault, direct) {
        (true, _) => "glasscheck-fault",
        (_, true) => "glasscheck-direct",
        _ => "glasscheck",
    };
    let evidence = util::build_dir().join("validation").join(name);
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    let mut guest = boot_guest(image, data, evidence.join("serial.log"), memory_mib, tcg, false)?;
    guest.wait_for("desktop ready", Duration::from_secs(180))?;
    guest.wait_for("same-frame reference enabled", Duration::from_secs(60))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut report = Report { rows: Vec::new() };
    let mut d = Driver { guest: &mut guest, qmp, layout, shots: evidence.join("screenshots"), report: &mut report };
    std::thread::sleep(Duration::from_millis(800));

    // Keep the icon column clear, then move the Terminal over the destination.
    // The icon begins outside the glass and is dragged underneath it, which is
    // exactly the dependency a cached backdrop must notice.
    d.drag_window_to(terminal, 470, 120)?;
    std::thread::sleep(Duration::from_millis(800));
    let (fx, fy, _, _) = d.frame(terminal)?;
    // The first application shortcut (cell centre). It always exists, unlike
    // a file icon, and the source is left of the moved Terminal; the
    // destination is under its glass.
    let icon_from = (66, 68);
    let icon_to = ((fx + 300).min(d.layout.screen_w - 120), (fy + 220).min(d.layout.taskbar_y - 80));
    let mark = d.mark();
    d.drag(icon_from, (icon_to.0 - icon_from.0, icon_to.1 - icon_from.1))?;
    std::thread::sleep(Duration::from_millis(1200));
    let _ = d.shot("glasscheck-01-icon-under-glass")?;
    let icon_scene = d.guest.log();
    let icon_moved = icon_scene.get(mark..).unwrap_or_default().lines().any(|line| line.contains("moved shortcut"));
    d.report.check(
        "the desktop shortcut really moved underneath the Terminal glass",
        icon_moved,
        if icon_moved { "moved shortcut logged" } else { "no moved-shortcut record" },
    );

    if !fault {
        // Exercise the geometry and lifetime transitions the retained body cache
        // must invalidate: all four edges, the corner, shrinking and expanding,
        // then a window partly outside the framebuffer.
        for (edge, delta, label) in [
            ('r', (80, 0), "right"),
            ('l', (70, 0), "left"),
            ('b', (0, 50), "bottom"),
            ('t', (0, 45), "top"),
            ('r', (-60, 0), "shrink-right"),
            ('b', (-40, 0), "shrink-bottom"),
        ] {
            resize(&mut d, terminal, false, edge, delta)?;
            let _ = d.shot(&format!("glasscheck-02-resize-{label}"))?;
        }
        resize(&mut d, terminal, true, 'r', (55, 35))?;
        let _ = d.shot("glasscheck-03-resize-corner")?;
        let (fx, fy, _, _) = d.frame(terminal)?;
        d.drag(d.title_point(terminal)?, (20 - (fx + 130), 4 - (fy + 12)))?;
        std::thread::sleep(Duration::from_millis(700));
        let _ = d.shot("glasscheck-04-partly-offscreen")?;
        d.drag_window_to(terminal, 470, 120)?;
        std::thread::sleep(Duration::from_millis(700));

        // A second, third and fourth glass window overlap the Terminal. Opening
        // each one changes focus and z-order; moving Files across the Terminal
        // rebuilds the lower and upper backdrops in both directions.
        let files = crate::scenario08::open_app(&mut d, terminal, "open files", "Files")?;
        let (tx, ty, _, _) = d.frame(terminal)?;
        d.drag_window_to(files, tx + 120, ty + 80)?;
        std::thread::sleep(Duration::from_millis(700));
        d.click_at(d.title_point(terminal)?)?;
        std::thread::sleep(Duration::from_millis(400));
        d.click_at(d.title_point(files)?)?;
        std::thread::sleep(Duration::from_millis(400));
        d.click_at(d.title_button(files, 2)?)?;
        std::thread::sleep(Duration::from_millis(500));
        d.click_at(crate::scenario02::dock_point(&d, files)?)?;
        std::thread::sleep(Duration::from_millis(500));

        let notes = crate::scenario08::open_app(&mut d, terminal, "open notes", "Notes")?;
        let settings = crate::scenario08::open_app(&mut d, terminal, "open settings", "Settings")?;
        d.click_at(d.title_button(settings, 2)?)?;
        std::thread::sleep(Duration::from_millis(500));
        d.click_at(crate::scenario02::dock_point(&d, settings)?)?;
        std::thread::sleep(Duration::from_millis(500));
        let _ = d.shot("glasscheck-05-four-windows")?;

        // Reach the eight-window configuration used by the product stress test.
        let _calculator = crate::scenario08::open_app(&mut d, terminal, "open calculator", "Calculator")?;
        let _help = crate::scenario08::open_app(&mut d, terminal, "open help", "Help")?;
        let _about = crate::scenario08::open_app(&mut d, terminal, "open about", "System Information")?;
        let processes = crate::scenario08::open_app(&mut d, terminal, "open processes", "Processes")?;
        let _ = d.shot("glasscheck-06-eight-windows")?;
        let eight = d.guest.log().matches("wm: open window ").count();
        d.report.check("the scene reached eight simultaneously open windows", eight >= 8, format!("{eight} window-open records"));

        // Window destruction through the normal close path, then a userspace
        // client crash while its glass pixels are on screen.
        let mark_close = d.mark();
        d.qmp.send_key(&["alt", "f4"], 40)?;
        // Closing goes through the client's own shutdown path. Under TCG a
        // correctly recomposed frame can take hundreds of milliseconds, so the
        // close record is observed after the event loop has had several frames
        // to deliver it; 800 ms was shorter than one full close in slow runs.
        std::thread::sleep(Duration::from_millis(3000));
        let closed = d.guest.log().get(mark_close..).unwrap_or_default().contains(&format!("wm: close window {processes}"));
        d.report.check("Alt+F4 destroys a cached glass window", closed, format!("window {processes}"));
        let files_pid = crate::scenario02::app_identity(&mut d, files, "Files")?;
        d.click_at(d.title_point(terminal)?)?;
        std::thread::sleep(Duration::from_millis(300));
        d.type_line(&format!("kill {files_pid}"))?;
        std::thread::sleep(Duration::from_millis(1200));
        let crashed = d.guest.log().contains(&format!("close window {files}"));
        d.report.check("a crashed client's glass window is reclaimed", crashed, format!("pid {files_pid}"));

        // Content changes behind an overlapping glass window: Files is
        // raised over the Terminal while a foreground C program keeps writing
        // output underneath it. Scrolling then changes the Terminal's client
        // surface again through a normal input-driven path.
        d.click_at(d.title_point(notes)?)?;
        std::thread::sleep(Duration::from_millis(300));
        d.click_at(d.title_point(terminal)?)?;
        std::thread::sleep(Duration::from_millis(300));
        d.type_line("c-gen 1200")?;
        let _ = crate::scenario08::open_app(&mut d, terminal, "open files", "Files")?;
        std::thread::sleep(Duration::from_millis(2500));
        d.click_at(d.title_point(terminal)?)?;
        std::thread::sleep(Duration::from_millis(300));
        d.qmp.send_key(&["shift", "pgup"], 40)?;
        std::thread::sleep(Duration::from_millis(500));
        d.qmp.send_key(&["shift", "pgdn"], 40)?;
        std::thread::sleep(Duration::from_millis(500));

        // Rapid create/destroy: two complete Notes lifetimes after the larger
        // scene has been reduced again.
        for cycle in 0..2 {
            let id = crate::scenario08::open_app(&mut d, terminal, "open notes", "Notes")?;
            d.qmp.send_key(&["alt", "f4"], 40)?;
            std::thread::sleep(Duration::from_millis(1600));
            d.report.check(
                &format!("rapid create/destroy cycle {} reclaims its window", cycle + 1),
                d.guest.log().contains(&format!("wm: close window {id}")),
                format!("window {id}"),
            );
        }
        let _ = d.shot("glasscheck-07-after-cycles")?;
    }

    let scene = d.guest.log();
    let mismatches = mismatch_lines(&scene);
    let compared = comparisons(&scene);
    let first = log_tail(&scene, "MISMATCH");

    if fault {
        d.report.check(
            "the deliberately skipped icon invalidation produces a stale pixel",
            mismatches > 0,
            if mismatches == 0 { format!("no MISMATCH after {compared} comparisons") } else { first.clone() },
        );
        d.report.check(
            "the comparator reports exact coordinates and RGBA values",
            scene.lines().any(|line| line.contains("MISMATCH") && line.contains("cached=#") && line.contains("reference=#")),
            first,
        );
    } else {
        d.report.check(
            "cached and uncached complete framebuffers match after the icon moves under glass",
            mismatches == 0,
            if mismatches == 0 { format!("{compared} comparisons, no mismatches") } else { first },
        );
        d.report.check("the same-frame comparator actually ran", compared >= 4, format!("{compared} complete framebuffer comparisons"));
    }

    let panics = scene.lines().filter(|line| line.contains("KERNEL PANIC") || line.contains("KERNEL EXCEPTION")).count();
    d.report.check("the cache-check scene does not panic", panics == 0, format!("{panics} panic line(s)"));
    d.qmp.quit();
    let summary = format!(
        "configuration: {} build, {memory_mib} MiB, {}, fault={fault}\ncomparisons={compared} mismatches={mismatches}\n{}\n",
        if release { "release" } else { "debug" },
        if tcg { "TCG" } else { "host acceleration if available" },
        d.report
            .rows
            .iter()
            .map(|(name, passed, detail)| format!("[{}] {name} - {detail}", if *passed { "PASS" } else { "FAIL" }))
            .collect::<Vec<_>>()
            .join("\n")
    );
    std::fs::write(evidence.join("results.txt"), &summary)?;
    println!("\n{summary}\nevidence: {}", evidence.display());
    if fault {
        // The fault image is supposed to fail; a clean comparator would mean
        // the deliberate defect did not reach the code path under test.
        if mismatches == 0 {
            return util::err("the injected stale-cache defect was not detected");
        }
        Ok(())
    } else if d.report.rows.iter().all(|row| row.1) {
        Ok(())
    } else {
        util::err("the same-frame cache check failed")
    }
}
