use alloc::string::String;

pub fn set(text: &str) {
    match tiger_rt::clipboard_set(text) {
        Ok(()) => crate::log::info!("clipboard", "copied {} bytes", text.len()),
        Err(error) => crate::log::info!("clipboard", "copy failed: {}", error.0),
    }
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
