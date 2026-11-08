//! Presentation cost of the copying path versus shared-memory surfaces.
//!
//! Draws the same 60 full-window frames at 800x600 through three presentation
//! strategies, one window at a time, and prints for each: client time per frame,
//! the bytes the kernel copied to present, the compositor's read of the window
//! (count, microseconds, bytes) and the longest time interrupts stayed off. The
//! kernel counters come from `/sys/gui` and `/sys/latency`, so the figures are
//! measured by the kernel, not estimated here.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use tiger_gfx::color::Color;
use tiger_rt::{self as rt};
use tiger_ui::Window;

rt::entry!(main);

const WIDTH: u32 = 800;
const HEIGHT: u32 = 600;
const FRAMES: usize = 120;
/// Pause between presents. A tight present loop coalesces every frame into a
/// single composition, so the histogram would hold one sample; pacing the loop
/// lets the compositor run once per frame, which is what a real client does.
const FRAME_PAUSE_MS: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// GUI v1: pixels copied through `WINDOW_PRESENT` in tiles.
    Copy,
    /// Shared buffers; the kernel copies the damage into the retiring buffer.
    SharedSync,
    /// Shared buffers; the client redraws everything, so nothing is copied.
    SharedRedrawn,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Copy => "copy",
            Mode::SharedSync => "shared-sync",
            Mode::SharedRedrawn => "shared-zero-copy",
        }
    }
}

fn read_sys(path: &str) -> String {
    let mut buffer = [0u8; 4096];
    match rt::read_file(path, &mut buffer) {
        Ok(length) => String::from_utf8_lossy(&buffer[..length]).into_owned(),
        Err(_) => String::new(),
    }
}

fn field(report: &str, key: &str) -> u64 {
    report
        .lines()
        .find_map(|line| line.split_whitespace().find_map(|word| word.strip_prefix(key)?.strip_prefix('=')?.parse().ok()))
        .unwrap_or(0)
}

#[derive(Clone, Copy, Default)]
struct Gui {
    copy_bytes: u64,
    sync_bytes: u64,
    paints: u64,
    paint_us: u64,
    paint_bytes: u64,
}

fn gui() -> Gui {
    let report = read_sys("/sys/gui");
    Gui {
        copy_bytes: field(&report, "present_copy_bytes"),
        sync_bytes: field(&report, "present_sync_bytes"),
        paints: field(&report, "compose_paints"),
        paint_us: field(&report, "compose_us"),
        paint_bytes: field(&report, "compose_bytes"),
    }
}

fn run(mode: Mode) {
    let title = format!("GUI bench {}", mode.name());
    let created =
        if mode == Mode::Copy { Window::create_private(&title, WIDTH, HEIGHT, 5) } else { Window::create(&title, WIDTH, HEIGHT, 5) };
    let mut window = created.unwrap_or_else(|_| {
        rt::print("gui-bench FAILED: create window\n");
        rt::exit(1)
    });
    if window.is_shared() != (mode != Mode::Copy) {
        rt::print(&format!("gui-bench FAILED: {} window has the wrong backing\n", mode.name()));
        rt::exit(2);
    }
    // Let the desktop attach the window so its compositions are counted.
    let _ = rt::sleep(400);
    let _ = read_sys("/sys/latency-reset");
    let before = gui();
    // Client cost only: the pacing sleeps are time the client is not drawing.
    let mut client_ms: usize = 0;
    for frame in 0..FRAMES {
        let started = rt::time_ms();
        window.canvas().clear(Color(0xff00_0000 | (frame as u32 * 0x0001_0203)));
        let result = if mode == Mode::SharedRedrawn { window.present_redrawn() } else { window.present() };
        if let Err(error) = result {
            rt::print(&format!("gui-bench FAILED: present {} ({})\n", frame, error.0));
            rt::exit(3);
        }
        client_ms += rt::time_ms().saturating_sub(started);
        let _ = rt::sleep(FRAME_PAUSE_MS);
    }
    let latency = read_sys("/sys/latency");
    // Give the compositor time to draw the window a few times, then read the
    // frame distribution: the frames are composed during this wait.
    let _ = rt::sleep(600);
    let timing = read_sys("/sys/latency");
    let after = gui();
    let status = read_sys("/sys/gui");
    let handle_line = status.lines().find(|line| line.contains(&format!("owner={}", rt::pid()))).unwrap_or("");
    let window_bytes = field(handle_line, "bytes");
    rt::print(&format!(
        "gui-bench mode={} frames={FRAMES} size={WIDTH}x{HEIGHT} client_ms_per_frame_x10={} kernel_copy_kib_per_frame={} sync_kib_per_frame={} \
         compose_paints={} compose_us_per_paint={} compose_kib_per_paint={} irq_off_max_us={} irq_off_syscall_max_us={} \
         irq_off_lock_max_us={} irq_off_over_1ms={} irq_off_sections={} kernel_window_kib={} client_private_kib={} \
         frames={} frames_preempted={} frame_p50_us={} frame_p95_us={} frame_p99_us={} frame_max_us={} {}\n",
        mode.name(),
        client_ms * 10 / FRAMES,
        (after.copy_bytes - before.copy_bytes) / 1024 / FRAMES as u64,
        (after.sync_bytes - before.sync_bytes) / 1024 / FRAMES as u64,
        after.paints - before.paints,
        (after.paint_us - before.paint_us).checked_div(after.paints - before.paints).unwrap_or(0),
        (after.paint_bytes - before.paint_bytes).checked_div(after.paints - before.paints).unwrap_or(0) / 1024,
        field(&latency, "irq_off_max_us"),
        field(&latency, "irq_off_syscall_max_us"),
        field(&latency, "irq_off_lock_max_us"),
        field(&latency, "irq_off_under_10ms") + field(&latency, "irq_off_under_100ms") + field(&latency, "irq_off_over_100ms"),
        field(&latency, "irq_off_sections"),
        window_bytes / 1024,
        if mode == Mode::Copy { u64::from(WIDTH) * u64::from(HEIGHT) * 4 / 1024 } else { 0 },
        field(&timing, "frames"),
        field(&timing, "frames_preempted"),
        field(&timing, "frame_p50_us"),
        field(&timing, "frame_p95_us"),
        field(&timing, "frame_p99_us"),
        field(&timing, "frame_max_us"),
        // Printed verbatim: which system call spent the longest interrupt-off
        // section, not only how long it was.
        latency.lines().find(|line| line.starts_with("slowest_syscalls_us=")).unwrap_or("slowest_syscalls_us=none"),
    ));
    drop(window);
    let _ = rt::sleep(200);
}

fn main() -> ! {
    for mode in [Mode::Copy, Mode::SharedSync, Mode::SharedRedrawn] {
        run(mode);
    }
    rt::print("gui-bench PASS\n");
    rt::exit(0)
}
