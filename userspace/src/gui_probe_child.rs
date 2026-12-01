//! A separate Ring 3 address space attacks its parent's numerical window ID.
#![no_std]
#![no_main]

use core::mem::size_of;
use stoat_rt::{
    self as rt, number as n,
    protocol::{ARGB8888, CreateSpec, Event, PresentSpec},
};

rt::entry!(main);

fn check(ok: bool, message: &str) {
    if !ok {
        rt::print("gui-probe-child FAILED: ");
        rt::print(message);
        rt::print("\n");
        rt::exit(1);
    }
}

fn raw(number: usize, a: usize, b: usize, c: usize, d: usize) -> i64 {
    // SAFETY: buffers are valid process-owned objects; the window ID is
    // intentionally owned by another PID and must be rejected by the kernel.
    unsafe { rt::syscall(number, a, b, c, d) }
}

fn main() -> ! {
    const MARKER: &str = "/tmp/gui-probe-owner";
    let mut marker = [0u8; 24];
    check(rt::read_file(MARKER, &mut marker) == Ok(16), "read parent marker");
    let owner = u64::from_le_bytes(marker[..8].try_into().unwrap_or([0; 8])) as usize;
    let foreign = u64::from_le_bytes(marker[8..16].try_into().unwrap_or([0; 8])) as usize;
    check(owner > 0 && owner != rt::pid() && foreign > 0, "independent process identity");
    let pixels = [0xff00_44ffu32; 4];
    let tile = PresentSpec { x: 0, y: 0, w: 2, h: 2, stride: 2, format: ARGB8888, pixels: pixels.as_ptr() as u64, byte_len: 16 };
    let mut event = Event::default();
    check(raw(n::WINDOW_DESTROY, foreign, 0, 0, 0) == -1, "foreign destroy denied");
    check(raw(n::WINDOW_TITLE, foreign, b"hijacked".as_ptr() as usize, 8, 0) == -1, "foreign title denied");
    check(raw(n::WINDOW_PRESENT, foreign, &tile as *const _ as usize, size_of::<PresentSpec>(), 0) == -1, "foreign present denied");
    check(raw(n::WINDOW_EVENT, foreign, &mut event as *mut _ as usize, size_of::<Event>(), 0) == -1, "foreign event dequeue denied");
    check(raw(n::GUI_WAIT, foreign, 0, 0, 0) == -1, "foreign event wait denied");
    check(raw(n::WINDOW_CANCEL_CLOSE, foreign, 0, 0, 0) == -1, "foreign close cancellation denied");
    let spec = CreateSpec::new(64, 64, 5, "GUI probe deliberate crash").unwrap_or_else(|_| rt::exit(2));
    let handle = rt::window_create(&spec).unwrap_or_else(|_| {
        rt::print("gui-probe-child FAILED: own window\n");
        rt::exit(3)
    });
    check(rt::window_present(handle, 0, 0, 2, 2, 2, &pixels).is_ok(), "own window present");
    marker[16..24].copy_from_slice(&(handle as u64).to_le_bytes());
    check(rt::write_file(MARKER, &marker) == Ok(marker.len()), "record window for cleanup assertion");
    // Let the desktop attach the pending window and exercise a genuine
    // compositor-to-process event before testing destruction on #UD.
    let deadline = rt::time_ms().saturating_add(1000);
    let mut attached = false;
    while rt::time_ms() < deadline && !attached {
        while let Some(event) = rt::window_event(handle).unwrap_or_else(|_| rt::exit(4)) {
            check(event.reserved == 0, "event reserved fields");
            attached |= matches!(event.kind, rt::protocol::event_kind::FOCUS | rt::protocol::event_kind::RESIZE);
        }
        if !attached {
            check(rt::gui_wait(handle, 25).is_ok(), "wait for compositor attachment");
        }
    }
    check(attached, "compositor focus or resize event delivered");
    check(rt::window_present(handle, 0, 0, 2, 2, 2, &pixels).is_ok(), "present after compositor attachment");
    rt::print("gui child PASS foreign handles denied; deliberate UD2 follows\n");
    // SAFETY: intentional unprivileged #UD. Only this process must terminate;
    // the parent's wait result and subsequent GUI calls prove containment.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}
