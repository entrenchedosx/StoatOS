//! An independently built StoatOS 3.1 application.
//!
//! It is deliberately outside `userspace/` and links only through the public
//! `stoat-rt`/`stoat-ui` crates. The demo performs a persistent filesystem
//! round trip, opens a shared-memory window, paints it, and publishes markers
//! that `cargo xtask native --run` checks from the serial log.
#![no_std]
#![no_main]

use stoat_rt as rt;
use stoat_ui::{
    Window,
    gfx::{
        Color, Paint, Point, Rect,
        fonts::{INTER_REGULAR_13, INTER_SEMIBOLD_20},
    },
};

rt::entry!(main);

const PATH: &str = "/home/stoat/native-gallery.txt";
const BODY: &[u8] = b"StoatOS native gallery filesystem roundtrip\n";

fn fail(message: &str) -> ! {
    rt::print("native-gallery FAILED: ");
    rt::print(message);
    rt::print("\n");
    rt::exit(1)
}

fn filesystem_roundtrip() {
    if rt::write_file(PATH, BODY).is_err() {
        fail("write");
    }
    let mut output = [0u8; 64];
    let read = rt::read_file(PATH, &mut output).unwrap_or(0);
    if read != BODY.len() || &output[..read] != BODY {
        fail("read");
    }
    if rt::remove(PATH).is_err() {
        fail("remove");
    }
}

fn paint(window: &mut Window) {
    let size = window.size();
    let mut canvas = window.canvas();
    canvas.fill_rect_paint(Rect::new(0, 0, size.w, size.h), Paint::Vertical(Color::rgb(18, 22, 29), Color::rgb(8, 10, 14)));
    canvas.fill_rounded_rect(Rect::new(28, 28, size.w - 56, size.h - 56), 18, Color::rgba(40, 45, 55, 235));
    canvas.stroke_rect(Rect::new(28, 28, size.w - 56, size.h - 56), 1, Color::rgb(92, 72, 36));
    canvas.fill_rounded_rect(Rect::new(52, 54, 148, 148), 20, Color::rgb(232, 166, 54));
    canvas.fill_rounded_rect(Rect::new(76, 78, 100, 100), 14, Color::rgb(30, 34, 42));
    canvas.fill_rounded_rect(Rect::new(96, 98, 60, 60), 10, Color::rgb(232, 166, 54));
    canvas.draw_text(&INTER_SEMIBOLD_20, Point::new(224, 62), "Native Gallery", Color::WHITE);
    canvas.draw_text(&INTER_REGULAR_13, Point::new(224, 96), "Independently compiled for StoatOS 3.1", Color::rgb(198, 204, 216));
    canvas.draw_text(&INTER_REGULAR_13, Point::new(224, 126), "shared-memory surface + persistent /home", Color::rgb(150, 158, 174));
    for (index, color) in [Color::rgb(232, 166, 54), Color::rgb(94, 160, 210), Color::rgb(214, 105, 96)].into_iter().enumerate() {
        canvas.fill_rounded_rect(Rect::new(224 + index as i32 * 112, 172, 96, 18), 9, color);
    }
    canvas.hline(52, 228, size.w - 104, Color::rgb(68, 74, 86));
    canvas.draw_text(
        &INTER_REGULAR_13,
        Point::new(52, 252),
        "Built outside the StoatOS workspace and deployed from /etc/startup-apps.",
        Color::rgb(198, 204, 216),
    );
    canvas.draw_text(&INTER_REGULAR_13, Point::new(52, 278), "fs: /home/stoat/native-gallery.txt  OK", Color::rgb(138, 190, 132));
}

fn main() -> ! {
    if rt::version() != Ok(rt::ABI_VERSION) {
        fail("ABI version");
    }
    filesystem_roundtrip();
    let mut window = match Window::create("Native Gallery", 640, 360, rt::protocol::app_kind::ABOUT) {
        Ok(window) => window,
        Err(_) => fail("window create"),
    };
    paint(&mut window);
    if window.present_redrawn().is_err() {
        fail("present");
    }
    rt::print(if window.is_shared() { "native-gallery WINDOW 640x360 shared\n" } else { "native-gallery WINDOW 640x360 copied\n" });
    // Leave the window on screen long enough for the host to capture it, while
    // still exiting so the deployment test has a definite completion marker.
    for _ in 0..8 {
        let _ = rt::sleep(1000);
    }
    rt::print("native-gallery PASS fs gui external-build\n");
    rt::exit(0)
}
