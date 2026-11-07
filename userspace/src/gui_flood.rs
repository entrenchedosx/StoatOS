//! A graphical client that stops reading its event queue while input keeps
//! arriving. The kernel must bound the queue, tell the client that events were
//! dropped, and keep serving the window afterwards.
#![no_std]
#![no_main]

use tiger_rt::{
    self as rt,
    protocol::{CreateSpec, event_kind},
};

rt::entry!(main);

/// The kernel queues at most this many events per window plus one overflow marker.
const QUEUE_BOUND: usize = 64 + 1;

fn check(ok: bool, message: &str) {
    if !ok {
        rt::print("gui-flood FAILED: ");
        rt::print(message);
        rt::print("\n");
        rt::exit(1);
    }
}

fn main() -> ! {
    let spec = CreateSpec::new(320, 200, 2, "GUI flood probe").unwrap_or_else(|_| rt::exit(2));
    let handle = rt::window_create(&spec);
    check(handle.is_ok(), "create window");
    let handle = handle.unwrap_or(0);
    rt::print("gui-flood ready: not reading events for 6 s\n");
    // Ignore the queue while the harness types far more than 64 events.
    check(rt::sleep(6000).is_ok(), "sleep");

    let (mut total, mut keys, mut overflows, mut dropped) = (0usize, 0usize, 0usize, 0i32);
    loop {
        match rt::window_event(handle) {
            Ok(Some(event)) => {
                total += 1;
                match event.kind {
                    event_kind::KEY => keys += 1,
                    event_kind::OVERFLOW => {
                        overflows += 1;
                        dropped = event.a;
                    }
                    _ => {}
                }
                check(total <= 4 * QUEUE_BOUND, "queue yielded an unbounded number of events");
            }
            Ok(None) => break,
            Err(_) => check(false, "event read failed"),
        }
    }
    check(total <= QUEUE_BOUND, "queued events exceeded the documented bound");
    check(overflows >= 1 && dropped > 0, "no overflow notification after the queue filled");
    check(keys > 0, "the newest key events were not preserved after the overflow");

    // The window still works after an overflow.
    check(rt::window_title(handle, "GUI flood probe: recovered").is_ok(), "title update after overflow");
    check(rt::window_event(handle) == Ok(None), "queue is empty after draining");
    rt::print("gui-flood PASS queue bounded, overflow reported, newest events kept, window still serviced\n");
    rt::exit(0)
}
