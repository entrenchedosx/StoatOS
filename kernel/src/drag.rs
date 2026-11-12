//! Kernel-owned cross-window drag state.
//!
//! A source application supplies a versioned file-list payload once. The GUI
//! server validates and copies it; the window manager owns pointer routing and
//! the destination application can only read the payload for the window the
//! manager selected. No user-space pointer is ever retained.

use alloc::string::String;
use alloc::vec::Vec;

use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};

use tiger_protocol::file_transfer;

use crate::sync::SpinLock;

/// Pointer state as the window system last saw it. The source application starts a drag with a
/// system call *after* it has processed a pointer move, so the real button may already be up by
/// the time `begin` runs (docs/DND.md). These let `begin` notice that instead of leaving a drag
/// that no button release will ever end.
static LEFT_DOWN: AtomicBool = AtomicBool::new(false);
static POINTER_X: AtomicI32 = AtomicI32::new(0);
static POINTER_Y: AtomicI32 = AtomicI32::new(0);
/// The destination window whose DROP event the client has read but not yet finished handling
/// (handle + 1; 0 = none). The client handles events synchronously, so its *next* event read
/// proves the handler returned: that is the completion signal sent on to the source.
static DROP_TAKEN: AtomicU64 = AtomicU64::new(0);
/// Set when the destination finished handling the drop.
static DROP_DONE: AtomicBool = AtomicBool::new(false);
/// Sequence number of the drag, to correlate the `dnd:` diagnostic lines.
static SEQUENCE: AtomicU32 = AtomicU32::new(0);

/// Records every pointer event the shell routes.
pub fn note_pointer(x: i32, y: i32, left: Option<bool>) {
    POINTER_X.store(x, Ordering::Relaxed);
    POINTER_Y.store(y, Ordering::Relaxed);
    if let Some(down) = left {
        LEFT_DOWN.store(down, Ordering::Relaxed);
    }
}

pub fn pointer() -> (i32, i32) {
    (POINTER_X.load(Ordering::Relaxed), POINTER_Y.load(Ordering::Relaxed))
}

pub fn sequence() -> u32 {
    SEQUENCE.load(Ordering::Relaxed)
}

/// Called for every event read by window `handle`. `popped` is the kind of the event it just took,
/// if the queue was not empty. See [`DROP_TAKEN`].
pub fn note_event_read(handle: u64, popped: Option<u32>) {
    if DROP_TAKEN.load(Ordering::Acquire) == handle + 1 {
        DROP_TAKEN.store(0, Ordering::Release);
        DROP_DONE.store(true, Ordering::Release);
        crate::log::info!("dnd", "#{} destination {handle} finished handling the drop", SEQUENCE.load(Ordering::Relaxed));
    }
    if popped == Some(tiger_protocol::event_kind::DROP) {
        DROP_TAKEN.store(handle + 1, Ordering::Release);
    }
}

/// Returns true once when the destination finished handling the last drop.
pub fn take_drop_done() -> bool {
    DROP_DONE.swap(false, Ordering::AcqRel)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Dragging,
    Dropped,
}

pub struct Drag {
    pub source_handle: u64,
    pub copy: bool,
    pub paths: Vec<String>,
    payload: String,
    destination: Option<u64>,
    phase: Phase,
}

static DRAG: SpinLock<Option<Drag>> = SpinLock::new("file-drag", None);

/// Starts a drag after validating the payload and the requesting window. A
/// previous `Dropped` payload is replaceable; a live drag is not.
pub fn begin(_pid: u64, handle: u64, payload: &str, copy: bool) -> Result<(), i64> {
    let transfer = file_transfer::parse_file_transfer(payload).map_err(|_| -22i64)?;
    if transfer.operation() != if copy { file_transfer::TRANSFER_COPY } else { file_transfer::TRANSFER_MOVE } {
        return Err(-22);
    }
    let mut paths = Vec::new();
    paths.try_reserve_exact(transfer.len()).map_err(|_| -12i64)?;
    for path in transfer.paths() {
        paths.push(String::from(path));
    }
    let mut state = DRAG.lock();
    if state.as_ref().is_some_and(|drag| drag.phase == Phase::Dragging) {
        crate::log::warn!("dnd", "begin refused: a drag is already live (source={:?})", state.as_ref().map(|d| d.source_handle));
        return Err(-16);
    }
    let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed) + 1;
    let late = !LEFT_DOWN.load(Ordering::Relaxed);
    let (x, y) = pointer();
    crate::log::info!(
        "dnd",
        "#{seq} begin source={handle} copy={copy} items={} left_down={} pointer=({x}, {y}){}",
        paths.len(),
        !late,
        if late { " LATE: the button was already released when the source started the drag (not resolved; see docs/DND.md)" } else { "" }
    );
    *state = Some(Drag { source_handle: handle, copy, paths, payload: String::from(payload), destination: None, phase: Phase::Dragging });
    Ok(())
}

pub fn is_dragging() -> bool {
    DRAG.lock().as_ref().is_some_and(|drag| drag.phase == Phase::Dragging)
}

pub fn source_handle() -> Option<u64> {
    DRAG.lock().as_ref().filter(|drag| drag.phase == Phase::Dragging).map(|drag| drag.source_handle)
}

pub fn copy_operation() -> bool {
    DRAG.lock().as_ref().is_some_and(|drag| drag.phase == Phase::Dragging && drag.copy)
}

/// Summary for the compositor's drag preview: item count and copy/move.
pub fn summary() -> Option<(usize, bool)> {
    DRAG.lock().as_ref().filter(|drag| drag.phase == Phase::Dragging).map(|drag| (drag.paths.len(), drag.copy))
}

pub fn set_destination(handle: Option<u64>) {
    match DRAG.lock().as_mut() {
        Some(drag) if drag.phase == Phase::Dragging => drag.destination = handle,
        _ => {}
    }
}

/// Marks a successful client drop. The payload remains readable by the target
/// until the next drag starts, so an event delivered after the pointer release
/// cannot race a cleared kernel object.
pub fn finish_drop(target: u64) {
    DROP_TAKEN.store(0, Ordering::Release);
    DROP_DONE.store(false, Ordering::Release);
    if let Some(drag) = DRAG.lock().as_mut() {
        drag.destination = Some(target);
        drag.phase = Phase::Dropped;
    }
}

/// Reads the payload for `handle`. Only the current destination may read it.
pub fn get(handle: u64) -> Option<String> {
    let state = DRAG.lock();
    let drag = state.as_ref()?;
    (drag.destination == Some(handle)).then(|| drag.payload.clone())
}

/// Takes a payload for a desktop drop. This is only valid while the pointer is
/// still held and no client window has claimed the drag.
pub fn take_desktop() -> Option<Drag> {
    let mut state = DRAG.lock();
    if state.as_ref().is_some_and(|drag| drag.phase == Phase::Dragging && drag.destination.is_none()) { state.take() } else { None }
}

/// Cancels a drag. Returns true when the caller owned it.
pub fn cancel_source(handle: u64) -> bool {
    let mut state = DRAG.lock();
    if state.as_ref().is_some_and(|drag| drag.source_handle == handle) {
        *state = None;
        true
    } else {
        false
    }
}

pub fn clear() {
    *DRAG.lock() = None;
}
