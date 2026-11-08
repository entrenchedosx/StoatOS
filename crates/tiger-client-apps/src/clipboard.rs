use alloc::string::String;
use alloc::vec::Vec;

use tiger_rt::protocol::file_transfer;

pub fn clear() {
    set("");
}

pub fn set(text: &str) {
    match tiger_rt::clipboard_set(text) {
        Ok(()) => crate::log::info!("clipboard", "copied {} bytes", text.len()),
        Err(error) => crate::log::info!("clipboard", "copy failed: {}", error.0),
    }
}

/// Encodes paths in the versioned, line-oriented file-transfer format. Paths
/// are checked here so a malformed selection never reaches the kernel.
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

pub fn decode_files(text: &str) -> Option<(bool, Vec<String>)> {
    let transfer = file_transfer::parse_file_transfer(text).ok()?;
    let mut paths = Vec::new();
    for path in transfer.paths() {
        paths.push(String::from(path));
    }
    Some((transfer.copy(), paths))
}

/// Copies a typed file list into the central clipboard. The kernel owns the
/// bytes, so closing the source application cannot invalidate them.
pub fn set_files(cut: bool, paths: &[String]) -> bool {
    let Some(text) = encode_files(cut, paths) else {
        crate::log::info!("clipboard", "refused {} invalid file path(s)", paths.len());
        return false;
    };
    set(&text);
    true
}

/// Returns `(cut, paths)`: the first boolean is clipboard semantics, not the
/// encoded copy flag. Drag payloads use [`decode_files`] directly because
/// there the flag means "copy operation".
pub fn get_files() -> Option<(bool, Vec<String>)> {
    let text = get();
    decode_files(&text).map(|(copy, paths)| (!copy, paths))
}

pub fn get() -> String {
    let mut output = alloc::vec![0u8; 64 * 1024];
    match tiger_rt::clipboard_get(&mut output) {
        Ok(count) if count <= output.len() => {
            crate::log::info!("clipboard", "pasted {count} bytes");
            String::from_utf8_lossy(&output[..count]).into_owned()
        }
        Err(error) => {
            crate::log::info!("clipboard", "paste failed: {}", error.0);
            String::new()
        }
        _ => {
            crate::log::info!("clipboard", "invalid clipboard response");
            String::new()
        }
    }
}
