//! Test-only stress probe for the graphical failure paths.
//!
//! * create/destroy churn must return the window quota and surface budget to
//!   baseline on every iteration;
//! * attach/destroy churn must do the same while native windows really exist;
//! * destroying more handles than the test build's closed-handle ring holds must
//!   exercise the overflow eviction path, after which the Tick fallback still
//!   removes every native window;
//! * a child terminated in the middle of painting must release its surface with
//!   no stale window, and the probe must still be able to open one afterwards.
#![no_std]
#![no_main]

#[path = "gui_probe_number.rs"]
mod number;
#[path = "gui_probe_support.rs"]
mod support;

use stoat_rt::{
    self as rt,
    protocol::{CreateSpec, event_kind},
};

rt::entry!(main);

const PIXELS: [u32; 16] = [0xff37_47ab; 16];
const CHILD: &str = "/bin/gui-stress-child.elf";
const CHILD_MARKER: &str = "/tmp/gui-stress-child-ready";
/// One iteration owns the whole per-process window quota (four windows).
const BATCH: usize = 4;

fn spec(title: &'static str) -> CreateSpec {
    CreateSpec::new(120, 96, 5, title).unwrap_or_else(|_| support::fail("create specification"))
}

fn present(handle: usize) -> rt::Result<()> {
    rt::window_present(handle, 0, 0, 4, 4, 4, &PIXELS)
}

fn create(title: &'static str) -> usize {
    rt::window_create(&spec(title)).unwrap_or_else(|_| support::fail("create window"))
}

fn wait_attached(handle: usize, timeout_ms: usize) {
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
    support::check(attached, "the compositor never attached a stress window");
}

fn destroy(handle: usize) {
    rt::window_destroy(handle).unwrap_or_else(|_| support::fail("destroy window"));
    support::wait_until("a destroyed handle stays gone", 3000, || support::handle_present(handle) == Some(false));
}

fn baseline() -> support::ServerState {
    support::server_state().unwrap_or_else(|| support::fail("read /sys/gui"))
}

fn expect_baseline(start: &support::ServerState, phase: &str) {
    let now = baseline();
    if now.windows != start.windows || now.surface_bytes != start.surface_bytes {
        rt::print("gui-stress FAILED in phase ");
        rt::print(phase);
        rt::print("\n");
        support::fail("window count or surface budget did not return to baseline");
    }
}

fn main() -> ! {
    support::check(rt::version() == Ok(rt::ABI_VERSION), "ABI version");
    let start = baseline();
    support::check(start.closed_evicted.is_some(), "a fault-injection build must report closed_evicted");
    support::check(support::owned_windows(rt::pid()) == Some(0), "the probe starts without a window");

    // ---- create/destroy churn, mostly before the desktop can attach them ----
    for _ in 0..24 {
        let mut handles = [0usize; BATCH];
        for handle in &mut handles {
            *handle = create("GUI stress churn");
            support::check(present(*handle).is_ok(), "a churned window must accept pixels");
        }
        for handle in handles {
            destroy(handle);
        }
        expect_baseline(&start, "create/destroy churn");
    }
    rt::print("gui-stress: churn phase complete, quota at baseline\n");

    // ---- attach/destroy churn: every iteration owns a real native window ----
    for _ in 0..8 {
        let handle = create("GUI stress attach");
        wait_attached(handle, 3000);
        support::check(present(handle).is_ok(), "an attached stress window must accept pixels");
        destroy(handle);
        expect_baseline(&start, "attach/destroy churn");
    }
    rt::print("gui-stress: attach phase complete, focus and quota released\n");

    // ---- overflow the destroyed-handle ring ----
    // The test build's ring holds two entries. Four windows are destroyed in a
    // single burst, so the desktop's next drain must evict handles; those
    // native windows are then closed by the client-tick fallback.
    let evicted_before = start.closed_evicted.unwrap_or(0);
    let mut overflowed = false;
    for _ in 0..40 {
        let mut handles = [0usize; BATCH];
        for handle in &mut handles {
            *handle = create("GUI stress overflow");
        }
        for handle in handles {
            wait_attached(handle, 4000);
        }
        for handle in handles {
            rt::window_destroy(handle).unwrap_or_else(|_| support::fail("destroy an overflow window"));
        }
        for handle in handles {
            support::wait_until("an overflow handle stays gone", 3000, || support::handle_present(handle) == Some(false));
        }
        expect_baseline(&start, "destroyed-handle overflow");
        if baseline().closed_evicted.unwrap_or(0) > evicted_before {
            overflowed = true;
            break;
        }
    }
    support::check(overflowed, "the destroyed-handle ring never overflowed");
    rt::print("gui-stress: closed-handle ring overflowed, no window or quota leaked\n");

    // ---- terminate a child in the middle of painting ----
    let _ = rt::remove(CHILD_MARKER);
    let child = rt::spawn(CHILD).unwrap_or_else(|_| support::fail("spawn the stress child"));
    number::print_number("gui-stress: spawned child pid=", child as u64, "\n");
    let deadline = rt::time_ms().saturating_add(5000);
    let mut ready = false;
    while rt::time_ms() < deadline && !ready {
        let mut marker = [0u8; 8];
        ready = rt::read_file(CHILD_MARKER, &mut marker) == Ok(8);
        if !ready {
            let _ = rt::sleep(5);
        }
    }
    support::check(ready, "the stress child never attached its window");
    support::check(support::owned_windows(child) == Some(1), "the stress child must own exactly one window");
    rt::kill(child).unwrap_or_else(|_| support::fail("kill the stress child"));
    let status = rt::wait(child).unwrap_or_else(|_| support::fail("wait for the stress child"));
    support::check(status == 137, "the killed child must report the kill status");
    support::wait_until("the child's surface is reclaimed", 5000, || support::owned_windows(child) == Some(0));
    expect_baseline(&start, "process exit during IPC");
    let _ = rt::remove(CHILD_MARKER);
    rt::print("gui-stress: child reclaimed during IPC, quota at baseline\n");

    // ---- the module still works after every failure ----
    let handle = create("GUI stress final");
    wait_attached(handle, 3000);
    support::check(present(handle).is_ok(), "the final window must accept pixels");
    destroy(handle);
    expect_baseline(&start, "final recovery");
    let evicted = baseline().closed_evicted.unwrap_or(0);
    support::check(evicted > evicted_before, "the overflow eviction path must have run");
    number::print_number(
        "gui-stress PASS churn attach-churn overflow evicted=",
        evicted - evicted_before,
        " kill-during-ipc quotas-baseline\n",
    );
    rt::exit(0)
}
