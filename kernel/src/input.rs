//! Central input event queue.
//!
//! Interrupt handlers (the producers) push decoded keyboard and pointer events;
//! the desktop's main loop (the consumer) drains them. A short interrupt-safe
//! critical section guards the ring, so a consumer can never observe a
//! half-written event and a handler can never deadlock against the consumer.

use core::sync::atomic::{AtomicU64, Ordering};

use tiger_input::{Buttons, InputEvent, PointerEvent, PointerKind};

use crate::sync::SpinLock;

/// Maximum events buffered between two passes of the main loop.
const CAPACITY: usize = 256;

const BLANK: InputEvent = InputEvent::Pointer(PointerEvent { kind: PointerKind::Move, x: 0, y: 0, buttons: Buttons::none() });

struct Queue {
    events: [InputEvent; CAPACITY],
    /// When each event was queued (a `latency::now()` reading), for latency statistics.
    stamps: [u64; CAPACITY],
    head: usize,
    len: usize,
}

impl Queue {
    const fn new() -> Self {
        Self { events: [BLANK; CAPACITY], stamps: [0; CAPACITY], head: 0, len: 0 }
    }

    fn push(&mut self, event: InputEvent) -> bool {
        // Consecutive pointer moves collapse into one: only the final position
        // matters, and a flood of motion must never crowd out clicks and keys.
        if let InputEvent::Pointer(new) = event
            && new.kind == PointerKind::Move
            && self.len > 0
        {
            let last = (self.head + self.len - 1) % CAPACITY;
            if let InputEvent::Pointer(old) = self.events[last]
                && old.kind == PointerKind::Move
                && old.buttons == new.buttons
            {
                self.events[last] = event;
                self.stamps[last] = crate::latency::now();
                return true;
            }
        }
        if self.len == CAPACITY {
            return false;
        }
        let at = (self.head + self.len) % CAPACITY;
        self.events[at] = event;
        self.stamps[at] = crate::latency::now();
        self.len += 1;
        true
    }

    fn pop(&mut self) -> Option<InputEvent> {
        if self.len == 0 {
            return None;
        }
        let event = self.events[self.head];
        crate::latency::note_input(self.stamps[self.head]);
        // Pointer events carry their arrival into the drag measurement, so the
        // wait from the interrupt to the window moving is one number.
        if matches!(event, InputEvent::Pointer(_)) {
            crate::latency::note_pointer(self.stamps[self.head]);
        }
        self.head = (self.head + 1) % CAPACITY;
        self.len -= 1;
        Some(event)
    }
}

static QUEUE: SpinLock<Queue> = SpinLock::new("input-queue", Queue::new());
static DROPPED: AtomicU64 = AtomicU64::new(0);
static TOTAL: AtomicU64 = AtomicU64::new(0);

/// Queues an event (called from interrupt handlers). If the queue is full the
/// event is dropped and counted.
pub fn push(event: InputEvent) {
    TOTAL.fetch_add(1, Ordering::Relaxed);
    if !QUEUE.lock().push(event) {
        DROPPED.fetch_add(1, Ordering::Relaxed);
    }
}

/// Removes the oldest event, if any.
pub fn pop() -> Option<InputEvent> {
    QUEUE.lock().pop()
}

/// Whether events are waiting.
pub fn has_pending() -> bool {
    QUEUE.lock().len > 0
}

/// Events dropped because the queue was full.
pub fn dropped() -> u64 {
    DROPPED.load(Ordering::Relaxed)
}

/// Events ever pushed (including coalesced and dropped ones).
pub fn total() -> u64 {
    TOTAL.load(Ordering::Relaxed)
}
