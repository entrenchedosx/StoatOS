//! Ring 3 side of the desktop's cross-window file drag. The payload is encoded
//! by the clipboard module, copied into the kernel by DRAG_BEGIN, and read back
//! through DRAG_GET only by the window the desktop selected as the destination.

use alloc::string::String;
use alloc::vec::Vec;

const MAX_PAYLOAD: usize = tiger_rt::protocol::MAX_FILE_TRANSFER_BYTES;

pub fn begin(window: usize, paths: &[String], copy: bool) -> bool {
    if window == 0 {
        return false;
    }
    // `encode_files` names its first argument after clipboard cut semantics;
    // a drag's `copy` flag is the opposite.
    let Some(payload) = crate::clipboard::encode_files(!copy, paths) else {
        crate::log::info!("drag", "refused an invalid or oversized file payload");
        return false;
    };
    match tiger_rt::drag_begin(window, &payload, copy) {
        Ok(()) => {
            crate::log::info!("drag", "kernel owns {} item(s), {}", paths.len(), if copy { "copy" } else { "move" });
            true
        }
        Err(error) => {
            crate::log::info!("drag", "begin refused: {}", error.0);
            false
        }
    }
}

pub fn payload(window: usize) -> Option<(bool, Vec<String>)> {
    if window == 0 {
        return None;
    }
    let mut bytes = alloc::vec![0u8; MAX_PAYLOAD];
    let count = match tiger_rt::drag_get(window, &mut bytes) {
        Ok(count) if count <= bytes.len() => count,
        Ok(_) => {
            crate::log::info!("drag", "payload reply exceeded buffer");
            return None;
        }
        Err(error) => {
            crate::log::info!("drag", "payload unavailable: {}", error.0);
            return None;
        }
    };
    let text = core::str::from_utf8(&bytes[..count]).ok()?;
    crate::clipboard::decode_files(text)
}

pub fn cancel(window: usize) {
    if window != 0 {
        let _ = tiger_rt::drag_cancel(window);
    }
}
