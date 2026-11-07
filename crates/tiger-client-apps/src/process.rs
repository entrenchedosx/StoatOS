use alloc::{format, string::String};

pub fn spawn_path(path: &str) -> Result<u64, String> {
    tiger_rt::spawn(path).map(|pid| pid as u64).map_err(message)
}
pub fn kill(pid: u64) -> Result<(), String> {
    tiger_rt::kill(pid as usize).map_err(message)
}
/// Like [`kill`], but reports the kernel's error number for the caller to explain.
pub fn kill_code(pid: u64) -> Result<(), i64> {
    tiger_rt::kill(pid as usize).map_err(|error| error.0)
}
pub fn send_input(pid: u64, input: &[u8]) -> Result<(), String> {
    tiger_rt::send_input(pid as usize, input).map(|_| ()).map_err(message)
}
pub fn send_input_code(pid: u64, input: &[u8]) -> Result<(), i64> {
    tiger_rt::send_input(pid as usize, input).map(|_| ()).map_err(|error| error.0)
}
/// Raw PROCESS_MESSAGES records; see `tiger_rt::process_messages`.
pub fn messages() -> String {
    let mut output = alloc::vec![0u8; 16 * 1024];
    match tiger_rt::process_messages(&mut output) {
        Ok(count) if count <= output.len() => String::from_utf8_lossy(&output[..count]).into_owned(),
        _ => String::new(),
    }
}
pub fn snapshot() -> String {
    let mut output = alloc::vec![0u8; 16 * 1024];
    match tiger_rt::process_info(&mut output) {
        Ok(count) if count <= output.len() => String::from_utf8_lossy(&output[..count]).into_owned(),
        Err(error) => format!("ps: {}", message(error)),
        _ => String::from("ps: malformed kernel response"),
    }
}
fn message(error: tiger_rt::Error) -> String {
    match error.0 {
        -2 => String::from("process or executable not found"),
        -12 => String::from("out of memory"),
        -16 => String::from("process input queue is full"),
        -22 => String::from("invalid process or executable"),
        _ => format!("system call failed ({})", error.0),
    }
}
