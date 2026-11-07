//! A graphical child that paints continuously so its parent can terminate it in
//! the middle of the present/event loop. Its GUI surface must be reclaimed
//! without leaving a stale native window or leaking quota.
#![no_std]
#![no_main]

#[path = "gui_probe_support.rs"]
mod support;

use tiger_rt::{
    self as rt,
    protocol::{CreateSpec, event_kind},
};

rt::entry!(main);

const MARKER: &str = "/tmp/gui-stress-child-ready";

fn main() -> ! {
    let spec = CreateSpec::new(96, 96, 5, "GUI stress child").unwrap_or_else(|_| rt::exit(2));
    let handle = rt::window_create(&spec).unwrap_or_else(|_| rt::exit(3));
    let deadline = rt::time_ms().saturating_add(3000);
    let mut attached = false;
    while rt::time_ms() < deadline && !attached {
        while let Some(event) = rt::window_event(handle).unwrap_or_else(|_| rt::exit(4)) {
            attached |= matches!(event.kind, event_kind::FOCUS | event_kind::RESIZE);
        }
        if !attached {
            let _ = rt::gui_wait(handle, 20);
        }
    }
    if !attached || rt::write_file(MARKER, b"attached") != Ok(8) {
        rt::exit(5);
    }
    rt::print("gui-stress-child: window attached; painting until terminated\n");
    let mut phase = 0u32;
    loop {
        let tile = [0xff00_0000 | ((phase & 0xff) * 0x0001_0101); 16];
        let _ = rt::window_present(handle, 0, 0, 4, 4, 4, &tile);
        while let Ok(Some(_)) = rt::window_event(handle) {}
        phase = phase.wrapping_add(1);
        let _ = rt::sleep(5);
    }
}
