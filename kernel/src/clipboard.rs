//! System-wide clipboard shared by all applications. File selections use the
//! same bounded, kernel-owned store as text, in a versioned line format.

use alloc::string::String;
use alloc::vec::Vec;

use tiger_protocol::file_transfer;

use crate::sync::SpinLock;

static CLIPBOARD: SpinLock<String> = SpinLock::new("clipboard", String::new());

/// Replaces the clipboard contents.
pub fn set(text: &str) {
    let mut clip = CLIPBOARD.lock();
    clip.clear();
    clip.push_str(text);
}

/// A copy of the clipboard contents.
pub fn get() -> String {
    CLIPBOARD.lock().clone()
}

/// Clears the central clipboard. Used after a successful cut paste so stale
/// ownership metadata cannot delete a later file at the same path.
pub fn clear() {
    set("");
}

pub fn encode_files(cut: bool, paths: &[String]) -> Option<String> {
    let mut text = String::from(file_transfer::FILE_TRANSFER_PREFIX);
    text.push_str(if cut { "move" } else { "copy" });
    text.push('\n');
    for path in paths {
        if !file_transfer::valid_transfer_path(path) || text.len() + path.len() + 1 > file_transfer::MAX_FILE_TRANSFER_BYTES {
            return None;
        }
        text.push_str(path);
        text.push('\n');
    }
    (paths.len() <= file_transfer::MAX_FILE_PATHS).then_some(text)
}

pub fn set_files(cut: bool, paths: &[String]) -> bool {
    let Some(text) = encode_files(cut, paths) else { return false };
    set(&text);
    true
}

/// Decodes and validates a typed file list, rejecting foreign text.
pub fn get_files() -> Option<(bool, Vec<String>)> {
    let text = get();
    let transfer = file_transfer::parse_file_transfer(&text).ok()?;
    let mut paths = Vec::new();
    for path in transfer.paths() {
        paths.push(String::from(path));
    }
    Some((!transfer.copy(), paths))
}
