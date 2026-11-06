//! Kernel logging: every record goes to the serial port and into an in-memory
//! ring that the terminal's `dmesg` command can display.

use core::fmt::{self, Write};
use core::sync::atomic::{AtomicU8, Ordering};

use tiger_util::ringlog::RingLog;

use crate::arch::serial;
use crate::sync::SpinLock;

/// Capacity of the in-memory log ring.
pub const RING_BYTES: usize = 64 * 1024;

/// Severity of a log record.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[repr(u8)]
pub enum Level {
    Error = 0,
    Warn = 1,
    Info = 2,
    Debug = 3,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Level::Error => "ERROR",
            Level::Warn => "WARN ",
            Level::Info => "INFO ",
            Level::Debug => "DEBUG",
        }
    }
}

static MAX_LEVEL: AtomicU8 = AtomicU8::new(Level::Debug as u8);
static RING: SpinLock<RingLog<RING_BYTES>> = SpinLock::new("kernel-log", RingLog::new());

/// Sets the most verbose level that is recorded.
pub fn set_max_level(level: Level) {
    MAX_LEVEL.store(level as u8, Ordering::Relaxed);
}

/// Writes to serial and the ring simultaneously.
struct Sink<'a> {
    ring: Option<&'a mut RingLog<RING_BYTES>>,
}

impl Write for Sink<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        serial::write_str(s);
        if let Some(ring) = self.ring.as_mut() {
            ring.push(s.as_bytes());
        }
        Ok(())
    }
}

fn write_record(sink: &mut Sink<'_>, level: Level, target: &str, args: fmt::Arguments<'_>) {
    let us = crate::time::uptime_us();
    let _ = writeln!(
        sink,
        "[{:>5}.{:06}] {} {}: {}",
        us / 1_000_000,
        us % 1_000_000,
        level.label(),
        target,
        args
    );
}

/// Records a message. Use the `info!`/`warn!`/... macros instead of calling
/// this directly.
pub fn log(level: Level, target: &str, args: fmt::Arguments<'_>) {
    if level as u8 > MAX_LEVEL.load(Ordering::Relaxed) {
        return;
    }
    let mut ring = RING.lock();
    let mut sink = Sink { ring: Some(&mut ring) };
    write_record(&mut sink, level, target, args);
}

/// Logging for fatal paths: never blocks. If the log lock is held (for
/// example by the code that just faulted) the record goes to serial only.
pub fn emergency(args: fmt::Arguments<'_>) {
    match RING.try_lock() {
        Some(mut ring) => {
            let mut sink = Sink { ring: Some(&mut ring) };
            let _ = sink.write_fmt(args);
        }
        None => {
            let mut sink = Sink { ring: None };
            let _ = sink.write_fmt(args);
        }
    }
}

/// Copies the retained log into `out` (oldest first) in two chunks.
pub fn read_ring(mut out: impl FnMut(&[u8])) {
    let ring = RING.lock();
    let (a, b) = ring.as_slices();
    out(a);
    out(b);
}

macro_rules! log_error {
    ($target:expr, $($arg:tt)*) => {
        $crate::log::log($crate::log::Level::Error, $target, ::core::format_args!($($arg)*))
    };
}
macro_rules! log_warn {
    ($target:expr, $($arg:tt)*) => {
        $crate::log::log($crate::log::Level::Warn, $target, ::core::format_args!($($arg)*))
    };
}
macro_rules! log_info {
    ($target:expr, $($arg:tt)*) => {
        $crate::log::log($crate::log::Level::Info, $target, ::core::format_args!($($arg)*))
    };
}
macro_rules! log_debug {
    ($target:expr, $($arg:tt)*) => {
        $crate::log::log($crate::log::Level::Debug, $target, ::core::format_args!($($arg)*))
    };
}

#[allow(unused_imports)]
pub(crate) use {log_debug as debug, log_error as error, log_info as info, log_warn as warn};
