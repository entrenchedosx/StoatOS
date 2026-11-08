//! Kernel logging: every record is formatted once into a small stack buffer,
//! appended to the in-memory ring under `kernel-log`, and only afterwards
//! written to COM1 with the ring lock released.
//!
//! Serial output is the slow part (about 87 us per byte at 115200 baud, less
//! when the FIFO absorbs a burst). Holding the ring lock across it made a
//! single log record the longest lock hold in the kernel; keeping the wire
//! outside the lock bounds that hold to the memcpy into the ring.

use core::fmt::{self, Write};
use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use tiger_util::ringlog::RingLog;

use crate::arch::serial;
use crate::sync::SpinLock;

/// Capacity of the in-memory log ring.
pub const RING_BYTES: usize = 64 * 1024;

/// Longest record kept on the stack. Longer records are truncated so that no
/// single record can stall a caller; the ring and the wire both stay bounded.
const RECORD_BYTES: usize = 256;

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
/// Serialises bytes on the wire so records from different callers never
/// interleave. Never held together with `RING`.
static WIRE: SpinLock<()> = SpinLock::new("kernel-wire", ());

static RECORDS: AtomicU64 = AtomicU64::new(0);
/// Longest time the ring lock was held (microseconds).
static RING_MAX_US: AtomicU64 = AtomicU64::new(0);
/// Longest time the wire lock was held, which includes the UART write.
static WIRE_MAX_US: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static TRUNCATED: AtomicU64 = AtomicU64::new(0);

/// One formatted record, ready for both the ring and the wire.
struct Record {
    bytes: [u8; RECORD_BYTES],
    len: usize,
    truncated: bool,
}

impl Record {
    const fn new() -> Self {
        Self { bytes: [0; RECORD_BYTES], len: 0, truncated: false }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl Write for Record {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &byte in s.as_bytes() {
            if self.len == RECORD_BYTES {
                self.truncated = true;
                return Ok(());
            }
            self.bytes[self.len] = byte;
            self.len += 1;
        }
        Ok(())
    }
}

/// Writes straight to the ring and the wire. Only used for records that do not
/// fit the stack buffer, so the slow path costs nothing in normal operation.
struct Sink<'a> {
    ring: &'a mut RingLog<RING_BYTES>,
    bytes: u64,
}

impl Write for Sink<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.ring.push(s.as_bytes());
        self.bytes += s.len() as u64;
        serial::write_bytes(s.as_bytes());
        Ok(())
    }
}

fn write_record(record: &mut dyn Write, level: Level, target: &str, args: fmt::Arguments<'_>) {
    let us = crate::time::uptime_us();
    let _ = writeln!(record, "[{:>5}.{:06}] {} {}: {}", us / 1_000_000, us % 1_000_000, level.label(), target, args);
}

/// Records a message. Use the `info!`/`warn!`/... macros instead of calling
/// this directly.
pub fn log(level: Level, target: &str, args: fmt::Arguments<'_>) {
    if level as u8 > MAX_LEVEL.load(Ordering::Relaxed) {
        DROPPED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let mut record = Record::new();
    write_record(&mut record, level, target, args);
    if record.truncated {
        // Too long for the stack buffer: format it again in full. Holding both
        // locks keeps the record contiguous; no other path takes them in the
        // opposite order.
        TRUNCATED.fetch_add(1, Ordering::Relaxed);
        let mut ring = RING.lock();
        let _wire = WIRE.lock();
        let mut sink = Sink { ring: &mut ring, bytes: 0 };
        write_record(&mut sink, level, target, args);
        RECORDS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(sink.bytes, Ordering::Relaxed);
        return;
    }
    RECORDS.fetch_add(1, Ordering::Relaxed);
    BYTES.fetch_add(record.len as u64, Ordering::Relaxed);
    let queued = crate::time::uptime_us();
    {
        let mut ring = RING.lock();
        ring.push(record.as_bytes());
    }
    let wired = crate::time::uptime_us();
    RING_MAX_US.fetch_max(wired.saturating_sub(queued), Ordering::Relaxed);
    // The wire is slow; hold its own lock, never the ring lock, across it.
    let wire = WIRE.lock();
    serial::write_bytes(record.as_bytes());
    drop(wire);
    let done = crate::time::uptime_us();
    WIRE_MAX_US.fetch_max(done.saturating_sub(wired), Ordering::Relaxed);
}

/// Logging for fatal paths: never blocks. If the log lock is held (for
/// example by the code that just faulted) the record goes to serial only.
pub fn emergency(args: fmt::Arguments<'_>) {
    let mut record = Record::new();
    let _ = record.write_fmt(args);
    if let Some(mut ring) = RING.try_lock() {
        ring.push(record.as_bytes());
    }
    let _wire = WIRE.try_lock();
    serial::write_bytes(record.as_bytes());
}

/// Copies the retained log into `out` (oldest first) in two chunks.
pub fn read_ring(mut out: impl FnMut(&[u8])) {
    let ring = RING.lock();
    let (a, b) = ring.as_slices();
    out(a);
    out(b);
}

/// Counters describing everything the logger has handled so far.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub records: u64,
    pub bytes: u64,
    pub dropped: u64,
    pub truncated: u64,
    pub max_ring_us: u64,
    pub max_wire_us: u64,
}

pub fn stats() -> Stats {
    Stats {
        records: RECORDS.load(Ordering::Relaxed),
        bytes: BYTES.load(Ordering::Relaxed),
        dropped: DROPPED.load(Ordering::Relaxed),
        truncated: TRUNCATED.load(Ordering::Relaxed),
        max_ring_us: RING_MAX_US.load(Ordering::Relaxed),
        max_wire_us: WIRE_MAX_US.load(Ordering::Relaxed),
    }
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
