//! System-wide text clipboard shared by all applications.

use alloc::string::String;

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
