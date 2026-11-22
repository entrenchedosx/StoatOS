//! TigerGlass comparison-scene evidence (`cargo xtask glasslab`).
//!
//! Boots the real desktop, shows the compositor's App-Library comparison scene
//! (Ctrl+Alt+G), captures its dark and light backgrounds, then puts real glass
//! windows over it and drags one across the groups. The screenshots are QEMU
//! framebuffer dumps; the scene is rendered by the same `ui::glass` pipeline
//! as the dock, menus and windows, not by a pre-rendered image.

use std::time::Duration;

use crate::scenario::{Driver, find_window, parse_layout};
use crate::smoke::{Report, boot_guest};
use crate::util::{self, Result};

fn settle(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn super_d(d: &mut Driver<'_>) -> Result<()> {
    d.key_down("meta_l")?;
    d.key_down("d")?;
    settle(80);
    d.key_up("d")?;
    d.key_up("meta_l")?;
    settle(900);
    Ok(())
}

pub fn run(release: bool, tcg: bool, memory_mib: u32) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let image = crate::build_image_with_resources(
        release,
        &[],
        None,
        &[],
        &[],
        Some("tigeros-glasslab.img"),
        &[],
    )?;
    let evidence = util::build_dir().join("validation").join("glasslab");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    let mut guest = boot_guest(image, data, evidence.join("serial.log"), memory_mib, tcg, false)?;
    guest.wait_for("desktop ready", Duration::from_secs(180))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let terminal = find_window(&log, "Terminal").ok_or("startup Terminal is missing")?;
    let qmp = crate::qemu::Qmp::from_child(&mut guest.child)?;
    let mut report = Report { rows: Vec::new() };
    let shots = evidence.join("screenshots");
    let mut d = Driver { guest: &mut guest, qmp, layout, shots: shots.clone(), report: &mut report };
    settle(1200);

    // A baseline before the scene, for the before/after pair.
    d.shot("glasslab-00-baseline")?;
    super_d(&mut d)?;

    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "alt", "g"], 40)?;
    d.expect("the glass lab scene becomes visible", mark, "glass lab visible: dark");
    settle(1200);
    d.shot("glasslab-01-dark")?;

    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "alt", "l"], 40)?;
    d.expect("Ctrl+Alt+L switches the scene to its light background", mark, "glass lab appearance: light");
    settle(1200);
    d.shot("glasslab-02-light")?;

    let mark = d.mark();
    d.qmp.send_key(&["ctrl", "alt", "l"], 40)?;
    d.expect("the scene returns to its dark background", mark, "glass lab appearance: dark");
    settle(900);

    // Real windows over the scene: the window glass now refracts the groups.
    super_d(&mut d)?;
    crate::scenario02::focus(&mut d, terminal)?;
    let files = crate::scenario08::open_app(&mut d, terminal, "open files", "Tiger Files")?;
    settle(900);
    d.drag_window_to(files, 96, 220)?;
    settle(700);
    d.shot("glasslab-03-files-over-groups")?;

    // Shrink Files so both a window and the underlying group stay visible, then
    // carry it sideways in small steps. Each dump is a fresh composition; the
    // window's glass samples a different part of the colourful groups each time.
    let (fx, fy, fw, fh) = d.frame(files)?;
    d.drag((fx + fw - 2, fy + fh - 2), (-250, -170))?;
    settle(700);
    let (fx, fy, _, _) = d.frame(files)?;
    let from = d.title_point(files)?;
    d.goto(from)?;
    d.qmp.mouse_button("left", true)?;
    settle(60);
    let mut at = from;
    for step in 0..6 {
        let target = (fx + 40 + step * 34, fy + 10 + step * 8);
        d.drag_to(at, target)?;
        at = target;
        settle(60);
        let ppm = shots.join(format!("seq-glasslab-drag-{step:02}.ppm"));
        d.qmp.screendump(&ppm, "ppm")?;
    }
    d.qmp.mouse_button("left", false)?;
    settle(800);
    d.shot("glasslab-04-dragged-over-glass")?;

    let calculator = crate::scenario08::open_app(&mut d, terminal, "open calculator", "Tiger Calculator")?;
    settle(700);
    d.drag_window_to(calculator, 900, 170)?;
    settle(700);
    d.shot("glasslab-05-overlapping-windows")?;

    let log = d.guest.log();
    let visible = log.contains("glass lab visible: dark") && log.contains("glass lab appearance: light");
    d.report.check("the comparison scene was driven from the real keyboard", visible, "dark, light and dark states logged");
    let panics = log.lines().filter(|line| line.contains("KERNEL PANIC") || line.contains("KERNEL EXCEPTION")).count();
    d.report.check("the comparison scene does not panic", panics == 0, format!("{panics} panic line(s)"));
    d.qmp.quit();

    let summary = format!(
        "configuration: {} build, {memory_mib} MiB, {}, 1280x800\nscene: Ctrl+Alt+G, appearance: Ctrl+Alt+L\nshots: 00 baseline, 01 dark, 02 light, 03 files, 04 dragged, 05 overlapping\n{}\n",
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
    println!("\n{summary}evidence: {}", evidence.display());
    if d.report.rows.iter().all(|row| row.1) {
        Ok(())
    } else {
        util::err("the glass lab comparison scene failed")
    }
}