//! Test-only probe: the kernel is armed to refuse the next native window
//! attachment. A client that already owns a validated GUI surface must be told
//! by a failing call instead of waiting for input forever, and the surface,
//! its handle and every quota it consumed must be released.
#![no_std]
#![no_main]

#[path = "gui_probe_support.rs"]
mod support;

use tiger_rt::{
    self as rt,
    protocol::{CreateSpec, event_kind},
};

rt::entry!(main);

const PIXELS: [u32; 16] = [0xff2e_86de; 16];

fn present(handle: usize) -> rt::Result<()> {
    rt::window_present(handle, 0, 0, 4, 4, 4, &PIXELS)
}

/// Waits for the compositor's attachment events on `handle`.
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

fn main() -> ! {
    support::check(rt::version() == Ok(rt::ABI_VERSION), "ABI version");
    let baseline = support::server_state().unwrap_or_else(|| support::fail("read /sys/gui"));
    support::check(support::owned_windows(rt::pid()) == Some(0), "the probe starts without a window");
    let spec = CreateSpec::new(160, 120, 5, "GUI attach fault probe").unwrap_or_else(|_| support::fail("create specification"));
    let handle = rt::window_create(&spec).unwrap_or_else(|_| support::fail("request the window"));
    rt::print("gui-attach-fault: window requested with the attach fault armed\n");

    // The desktop services the pending window on its next pass. The injected
    // failure releases the validated surface, so the next presentation - the
    // only progress a client can make without input - is rejected with EBADF.
    let mut rejected = 0;
    for _ in 0..400 {
        match present(handle) {
            Ok(()) => {
                let _ = rt::sleep(5);
            }
            Err(error) => {
                rejected = error.0;
                break;
            }
        }
    }
    support::check(rejected == -9, "presentation after the injected attach failure must fail with EBADF");
    rt::print("gui-attach-fault: presentation rejected with EBADF after attach failure\n");

    support::check(support::handle_present(handle) == Some(false), "the released handle must leave /sys/gui");
    support::check(support::owned_windows(rt::pid()) == Some(0), "the probe must own no window after the failure");
    let after = support::server_state().unwrap_or_else(|| support::fail("re-read /sys/gui"));
    support::check(after.windows == baseline.windows, "the global window quota must return to its baseline");
    support::check(after.surface_bytes == baseline.surface_bytes, "the surface budget must return to its baseline");
    rt::print("gui-attach-fault: surface reclaimed, quotas at baseline\n");

    // The fault is one-shot. A later window from the same process must attach,
    // which also proves that the failure did not consume the owner's quota.
    let recovered = rt::window_create(&spec).unwrap_or_else(|_| support::fail("request the recovery window"));
    support::check(wait_attached(recovered, 3000), "the compositor must attach the next window");
    support::check(present(recovered).is_ok(), "the recovery window must accept pixels");
    rt::print("gui-attach-fault: recovery window attached after the injected failure\n");
    rt::window_destroy(recovered).unwrap_or_else(|_| support::fail("destroy the recovery window"));
    support::wait_until("the recovery window's surface is released", 3000, || support::handle_present(recovered) == Some(false));
    let end = support::server_state().unwrap_or_else(|| support::fail("final /sys/gui"));
    support::check(end.windows == baseline.windows, "the window quota must end at its baseline");
    support::check(end.surface_bytes == baseline.surface_bytes, "the surface budget must end at its baseline");
    rt::print("gui-attach-fault PASS request failed surface released quota baseline recovery attached\n");
    rt::exit(0)
}
