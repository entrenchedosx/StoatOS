//! A graphical client that stops reading its event queue while input keeps
//! arriving. The kernel must bound the queue, tell the client that events were
//! dropped, and keep serving the window afterwards.
#![no_std]
#![no_main]

use stoat_rt::{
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

/// `(queued_events, dropped_events)` the kernel reports for `handle` in `/sys/gui`.
fn window_counters(handle: usize) -> Option<(u64, u64)> {
    let mut buffer = [0u8; 2048];
    let length = rt::read_file("/sys/gui", &mut buffer).ok()?;
    let text = core::str::from_utf8(buffer.get(..length)?).ok()?;
    let field = |line: &str, key: &str| -> Option<u64> { line.split_whitespace().find_map(|word| word.strip_prefix(key)?.parse().ok()) };
    text.lines().find_map(|line| {
        (field(line, "handle=")? == handle as u64).then(|| Some((field(line, "queued_events=")?, field(line, "dropped_events=")?)))?
    })
}

/// Waits, without reading the queue, until the kernel reports an overflow and
/// the stream of new events has stopped. Observable state replaces a fixed
/// sleep: a guest's idea of a second is not a host's under emulation.
fn wait_for_overflow(handle: usize) {
    let (mut last_queued, mut steady) = (u64::MAX, 0);
    for _ in 0..1200 {
        check(rt::sleep(100).is_ok(), "sleep");
        if let Some((queued, dropped)) = window_counters(handle)
            && dropped > 0
        {
            steady = if queued == last_queued { steady + 1 } else { 0 };
            last_queued = queued;
            // One second without new events: the harness has stopped typing.
            if steady >= 10 {
                return;
            }
        }
    }
    check(false, "the kernel never reported an overflow");
}

fn main() -> ! {
    let spec = CreateSpec::new(320, 200, 2, "GUI flood probe").unwrap_or_else(|_| rt::exit(2));
    let handle = rt::window_create(&spec);
    check(handle.is_ok(), "create window");
    let handle = handle.unwrap_or(0);
    rt::print("gui-flood ready: not reading events until the queue overflows\n");
    // Ignore the queue while the harness types far more than 64 events.
    wait_for_overflow(handle);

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
