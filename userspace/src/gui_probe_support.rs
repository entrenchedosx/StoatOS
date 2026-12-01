//! Shared helpers for the test-only graphical fault probes.
//!
//! The probes synchronise on guest state the kernel publishes for them: the
//! window-server counters in `/sys/gui` and the events their own windows
//! receive. They never guess how long the desktop needs to service a window.

#![allow(dead_code)]

use stoat_rt as rt;

/// Snapshot of the kernel window server's live counters.
pub struct ServerState {
    pub windows: u64,
    pub surface_bytes: u64,
    /// Present only in a `fault-test-gui-attach` build.
    pub closed_evicted: Option<u64>,
}

/// Largest `/sys/gui` this probe accepts. The header plus eight window rows is
/// under 1 KiB today; twice that leaves room without hiding a runaway listing.
const STATUS_BYTES: usize = 2048;

fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace().find_map(|word| word.strip_prefix(key)?.strip_prefix('='))
}

fn read_text(buffer: &mut [u8; STATUS_BYTES]) -> Option<&str> {
    let length = rt::read_file("/sys/gui", buffer).ok()?;
    core::str::from_utf8(buffer.get(..length)?).ok()
}

/// Current server counters, or `None` if `/sys/gui` cannot be read.
pub fn server_state() -> Option<ServerState> {
    let mut buffer = [0u8; STATUS_BYTES];
    let text = read_text(&mut buffer)?;
    let mut state = ServerState { windows: u64::MAX, surface_bytes: u64::MAX, closed_evicted: None };
    for line in text.lines() {
        if let Some(value) = field(line, "windows") {
            state.windows = value.parse().ok()?;
        }
        if let Some(value) = field(line, "surface_bytes") {
            state.surface_bytes = value.parse().ok()?;
        }
        if let Some(value) = field(line, "closed_evicted") {
            state.closed_evicted = value.parse().ok();
        }
    }
    (state.windows != u64::MAX && state.surface_bytes != u64::MAX).then_some(state)
}

/// Whether the server still tracks `handle` at all.
pub fn handle_present(handle: usize) -> Option<bool> {
    let mut buffer = [0u8; STATUS_BYTES];
    let text = read_text(&mut buffer)?;
    Some(
        text.lines()
            .any(|line| line.starts_with("handle=") && field(line, "handle").and_then(|v| v.parse::<u64>().ok()) == Some(handle as u64)),
    )
}

/// How many live windows `pid` owns.
pub fn owned_windows(pid: usize) -> Option<u64> {
    let mut buffer = [0u8; STATUS_BYTES];
    let text = read_text(&mut buffer)?;
    Some(
        text.lines()
            .filter(|line| line.starts_with("handle=") && field(line, "owner").and_then(|v| v.parse::<u64>().ok()) == Some(pid as u64))
            .count() as u64,
    )
}

pub fn fail(message: &str) -> ! {
    rt::print("gui fault probe FAILED: ");
    rt::print(message);
    rt::print("\n");
    rt::exit(1)
}

pub fn check(ok: bool, message: &str) {
    if !ok {
        fail(message);
    }
}

/// Polls `done` until it accepts, bounded by guest uptime rather than a count of
/// sleeps: the deadline is the same clock the kernel logs against.
pub fn wait_until(what: &str, timeout_ms: usize, mut done: impl FnMut() -> bool) {
    let deadline = rt::time_ms().saturating_add(timeout_ms);
    while rt::time_ms() < deadline {
        if done() {
            return;
        }
        let _ = rt::sleep(5);
    }
    if done() {
        return;
    }
    rt::print("gui fault probe timed out: ");
    rt::print(what);
    rt::print("\n");
    rt::exit(1)
}

fn append(buffer: &mut [u8], length: &mut usize, bytes: &[u8]) {
    let end = *length + bytes.len();
    buffer[*length..end].copy_from_slice(bytes);
    *length = end;
}

/// Writes `prefix`, a decimal number and `suffix` with a single write syscall,
/// so the whole message is one kernel log record. Two writes would split the
/// number into a separate log line and make host-side parsing ambiguous.
pub fn print_number(prefix: &str, mut value: u64, suffix: &str) {
    let mut buffer = [0u8; 160];
    let mut length = 0;
    append(&mut buffer, &mut length, prefix.as_bytes());
    let mut digits = [0u8; 20];
    let mut count = 0;
    loop {
        digits[count] = b'0' + (value % 10) as u8;
        count += 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    for digit in digits[..count].iter().rev() {
        append(&mut buffer, &mut length, &[*digit]);
    }
    append(&mut buffer, &mut length, suffix.as_bytes());
    let _ = rt::write(&buffer[..length]);
}
