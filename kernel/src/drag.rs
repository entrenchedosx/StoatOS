//! Kernel-owned cross-window drag state.
//!
//! A source application supplies a versioned file-list payload once. The GUI
//! server validates and copies it; the window manager owns pointer routing and
//! the destination application can only read the payload for the window the
//! manager selected. No user-space pointer is ever retained.

use alloc::string::String;
use alloc::vec::Vec;

use tiger_protocol::file_transfer;

use crate::sync::SpinLock;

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
        return Err(-16);
    }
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
