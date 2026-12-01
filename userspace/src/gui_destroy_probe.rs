//! Test-only probe: destroying a GUI handle must remove the native window
//! without waiting for the process to exit. The same process then proves it can
//! still create and use windows.
#![no_std]
#![no_main]

#[path = "gui_probe_support.rs"]
mod support;

use stoat_rt::{
    self as rt,
    protocol::{CreateSpec, event_kind},
};

rt::entry!(main);

const PIXELS: [u32; 16] = [0xffc0_5e2a; 16];

fn present(handle: usize) -> rt::Result<()> {
    rt::window_present(handle, 0, 0, 4, 4, 4, &PIXELS)
}

fn wait_attached(handle: usize, timeout_ms: usize) -> bool {
    let deadline = rt::time_ms().saturating_add(timeout_ms);
    let mut attached = false;
    while rt::time_ms() < deadline && !attached {
        while let Some(event) = rt::window_event(handle).unwrap_or_else(|_| support::fail("read window event")) {
            attached |= matches!(event.kind, event_kind::FOCUS | event_kind::RESIZE);
        }
        if !attached {
            let _ = rt::gui_wait(handle, 20);
        }
    }
    attached
}

fn expect_baseline(baseline: &support::ServerState, when: &str) {
    let now = support::server_state().unwrap_or_else(|| support::fail("read /sys/gui"));
    if now.windows != baseline.windows || now.surface_bytes != baseline.surface_bytes {
        rt::print("gui-destroy-probe FAILED after ");
        rt::print(when);
        rt::print("\n");
        support::fail("window count or surface budget did not return to baseline");
    }
}

fn main() -> ! {
    support::check(rt::version() == Ok(rt::ABI_VERSION), "ABI version");
    let baseline = support::server_state().unwrap_or_else(|| support::fail("read /sys/gui"));
    support::check(support::owned_windows(rt::pid()) == Some(0), "the probe starts without a window");
    let spec = CreateSpec::new(240, 160, 5, "GUI destroy probe").unwrap_or_else(|_| support::fail("create specification"));
    let handle = rt::window_create(&spec).unwrap_or_else(|_| support::fail("create window"));
    support::check(wait_attached(handle, 3000), "the compositor must attach the probe window");
    support::check(present(handle).is_ok(), "the attached window must accept pixels");
    rt::print("gui-destroy-probe: window attached and painted\n");

    rt::window_destroy(handle).unwrap_or_else(|_| support::fail("destroy the window"));
    support::wait_until("the destroyed handle leaves /sys/gui", 3000, || support::handle_present(handle) == Some(false));
    support::check(support::owned_windows(rt::pid()) == Some(0), "no window may remain owned by the probe");
    expect_baseline(&baseline, "the handle destroy");
    rt::print("gui-destroy-probe: handle destroyed, surface released, process still running\n");

    // Remain alive while the host checks that the native window, its focus and
    // its taskbar entry are gone. This is evidence, not synchronisation: every
    // assertion here is made from guest state, not elapsed time.
    let _ = rt::sleep(250);
    support::check(support::handle_present(handle) == Some(false), "the handle must stay released");
    expect_baseline(&baseline, "staying alive without the window");
    rt::print("gui-destroy-probe: still executing without the window\n");

    // Destroying a handle must not poison the client: a new window attaches and
    // the quota it used is available again.
    let second = rt::window_create(&spec).unwrap_or_else(|_| support::fail("create a second window"));
    support::check(second != handle, "a destroyed handle is never reused");
    support::check(wait_attached(second, 3000), "a new window must attach in the same process");
    support::check(present(second).is_ok(), "the new window must accept pixels");
    rt::print("gui-destroy-probe: new window attached in the same process\n");
    rt::window_destroy(second).unwrap_or_else(|_| support::fail("destroy the second window"));
    support::wait_until("the second handle leaves /sys/gui", 3000, || support::handle_present(second) == Some(false));
    expect_baseline(&baseline, "the second handle destroy");
    rt::print("gui-destroy-probe PASS window gone focus released process alive new window attached\n");
    rt::exit(0)
}
