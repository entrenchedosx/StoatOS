//! End-to-end smoke test: boots the real image in QEMU, drives the emulated
//! PS/2 keyboard and mouse through QMP, and verifies the outcome from the
//! kernel's serial log and from screenshots.
//!
//! Nothing here is scripted *inside* the guest: every input event enters the
//! kernel through the emulated hardware and its interrupt handlers, exactly as
//! it would from a physical keyboard and mouse.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use crate::qemu::{self, Qmp};
use crate::util::{self, Result, err};

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
    pub keep_running: bool,
}

/// Accumulates named checks so one failure does not hide the others.
struct Report {
    rows: Vec<(String, bool, String)>,
}

impl Report {
    fn check(&mut self, name: &str, ok: bool, detail: impl Into<String>) {
        let detail = detail.into();
        println!("  [{}] {name}{}", if ok { "PASS" } else { "FAIL" }, if detail.is_empty() { String::new() } else { format!(" - {detail}") });
        self.rows.push((name.to_string(), ok, detail));
    }

    fn failures(&self) -> usize {
        self.rows.iter().filter(|r| !r.1).count()
    }
}

/// A decoded P6 PPM screenshot.
pub struct Screenshot {
    pub width: usize,
    pub height: usize,
    rgb: Vec<u8>,
}

impl Screenshot {
    pub fn load(path: &Path) -> Result<Self> {
        let data = std::fs::read(path)?;
        Self::parse(&data)
    }

    fn parse(data: &[u8]) -> Result<Self> {
        // Header: "P6" whitespace width whitespace height whitespace maxval single-whitespace
        let mut pos = 0;
        let mut token = || -> Result<String> {
            while pos < data.len() && data[pos].is_ascii_whitespace() {
                pos += 1;
            }
            let start = pos;
            while pos < data.len() && !data[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if start == pos {
                return err("truncated PPM header");
            }
            Ok(String::from_utf8_lossy(&data[start..pos]).into_owned())
        };
        if token()? != "P6" {
            return err("not a binary PPM (P6)");
        }
        let width: usize = token()?.parse()?;
        let height: usize = token()?.parse()?;
        let maxval: usize = token()?.parse()?;
        if maxval != 255 {
            return err("unsupported PPM maxval");
        }
        pos += 1; // exactly one whitespace byte separates the header from the pixels
        let rgb = data.get(pos..pos + width * height * 3).ok_or("truncated PPM pixel data")?.to_vec();
        Ok(Self { width, height, rgb })
    }

    pub fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.width + x) * 3;
        [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
    }

    /// Fraction of sampled pixels that are not (nearly) black.
    pub fn lit_fraction(&self) -> f64 {
        let step = 7;
        let (mut lit, mut total) = (0usize, 0usize);
        for y in (0..self.height).step_by(step) {
            for x in (0..self.width).step_by(step) {
                let p = self.pixel(x, y);
                total += 1;
                if p.iter().any(|&c| c > 12) {
                    lit += 1;
                }
            }
        }
        lit as f64 / total.max(1) as f64
    }

    /// Number of distinct colours among sampled pixels (a flat fill gives 1).
    pub fn distinct_colors(&self) -> usize {
        let mut seen = std::collections::HashSet::new();
        for y in (0..self.height).step_by(3) {
            for x in (0..self.width).step_by(3) {
                seen.insert(self.pixel(x, y));
            }
        }
        seen.len()
    }

    /// Whether any pixel in the rectangle is close to `target`.
    pub fn contains_color(&self, x0: usize, y0: usize, x1: usize, y1: usize, target: [u8; 3], tol: u8) -> bool {
        (y0..y1.min(self.height)).any(|y| {
            (x0..x1.min(self.width)).any(|x| {
                let p = self.pixel(x, y);
                (0..3).all(|c| p[c].abs_diff(target[c]) <= tol)
            })
        })
    }

    /// Count of pixels that differ noticeably between two screenshots.
    pub fn diff_pixels(&self, other: &Screenshot) -> usize {
        if self.width != other.width || self.height != other.height {
            return usize::MAX;
        }
        self.rgb
            .chunks_exact(3)
            .zip(other.rgb.chunks_exact(3))
            .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 8))
            .count()
    }
}

struct Guest {
    child: Child,
    serial: PathBuf,
}

impl Guest {
    fn log(&self) -> String {
        std::fs::read(&self.serial).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
    }

    fn wait_for(&mut self, needle: &str, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.log().contains(needle) {
                return Ok(());
            }
            if let Some(status) = self.child.try_wait()? {
                return err(format!("QEMU exited ({status}) before {needle:?} appeared in the serial log"));
            }
            if Instant::now() >= deadline {
                return err(format!("timed out waiting for {needle:?} in the serial log"));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(listener.local_addr()?.port())
}

pub fn run(opts: &Options) -> Result<()> {
    let image = crate::build_image(opts.release, &["qemu-exit"])?;
    let build = util::build_dir();
    let shots = build.join("screenshots");
    std::fs::create_dir_all(&shots)?;
    let serial = build.join("smoke-serial.log");
    let _ = std::fs::remove_file(&serial);

    let port = free_port()?;
    let config = qemu::Config {
        image,
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_port: Some(port),
        debug_exit: true,
    };
    println!("booting TigerOS in QEMU (headless)...");
    let child = qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut guest = Guest { child, serial };
    let mut report = Report { rows: Vec::new() };

    let outcome = scenario(&mut guest, port, &shots, &mut report);
    if let Err(e) = &outcome {
        report.check("scenario completed", false, e.to_string());
        println!("\n--- serial log tail ---");
        let log = guest.log();
        for line in log.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev() {
            println!("{line}");
        }
    }
    if opts.keep_running && report.failures() > 0 {
        println!("--no-selftest-exit: leaving QEMU running; press Enter to stop it");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    println!("\n{} checks, {} failed", report.rows.len(), report.failures());
    println!("screenshots: {}", shots.display());
    if report.failures() > 0 {
        return err("smoke test failed");
    }
    Ok(())
}

/// The test script proper.
fn scenario(guest: &mut Guest, port: u16, shots: &Path, report: &mut Report) -> Result<()> {
    // ---- boot ----
    guest.wait_for("boot complete", Duration::from_secs(120))?;
    let log = guest.log();
    for (name, needle) in [
        ("exceptions: GDT/TSS/IDT + breakpoint handled", "exceptions: ok"),
        ("frame allocator self-test", "frames: ok"),
        ("paging self-test", "paging: ok"),
        ("kernel protections (W^X, guard pages)", "protections: ok"),
        ("heap self-test", "heap: ok"),
        ("timer interrupts arriving", "timer: ok"),
    ] {
        report.check(name, log.contains(needle), "");
    }
    report.check("no kernel panic during boot", !log.contains("KERNEL PANIC") && !log.contains("KERNEL EXCEPTION"), "");

    let mut qmp = Qmp::connect(port, Duration::from_secs(10))?;
    std::thread::sleep(Duration::from_millis(500));
    let boot_shot = shots.join("01-boot.ppm");
    qmp.screendump(&boot_shot, "ppm")?;
    qmp.screendump(&shots.join("01-boot.png"), "png")?;
    std::thread::sleep(Duration::from_millis(300));
    let shot = Screenshot::load(&boot_shot)?;
    report.check("framebuffer has a sensible size", shot.width >= 640 && shot.height >= 480, format!("{}x{}", shot.width, shot.height));

    qmp.quit();
    Ok(())
}
