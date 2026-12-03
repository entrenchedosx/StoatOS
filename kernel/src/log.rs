//! Kernel logging: every record is formatted once into a small stack buffer,
//! appended to the in-memory ring under `kernel-log`, and then queued for COM1.
//!
//! Serial output is the slow part (about 87 us per byte at 115200 baud, and
//! several microseconds per byte of emulated port I/O under QEMU). Writing a
//! record to the wire inside the caller is what made a single console write
//! the longest interrupt-off section in the kernel: a 16 KiB console record
//! measured 42.5 ms with interrupts disabled, because every byte waited for
//! the transmitter. Records are therefore queued in [`PENDING`] and handed to
//! the UART in bounded chunks, never waiting for it: [`drain`] runs from the
//! desktop loop and the filesystem worker, where the port can be serviced
//! while other work continues. Order is preserved because every producer and
//! the drainer use the same queue.
//!
//! When the queue is full the record is written directly, as before. That is
//! backpressure, not a lost line: a machine producing output faster than the
//! wire can carry it pays for the difference in the producer.

use core::fmt::{self, Write};
use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use stoat_util::ringlog::RingLog;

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

/// Room for output that has been produced but not yet accepted by the UART.
/// Boot writes about 26 KiB of log, so this holds a whole boot burst with
/// headroom; a full queue falls back to writing directly. Keeping the queue a
/// page smaller than the old 32 KiB leaves the Limine low-memory budget a full
/// page for kernel code after the package-launch ABI was added.
const PENDING_BYTES: usize = 28 * 1024;
/// Most bytes one call hands to the UART. A larger chunk holds the pending
/// lock (interrupts disabled) for longer without carrying more output, because
/// the transmitter accepts only what its FIFO can take.
pub(crate) const FLUSH_CHUNK: usize = 128;

/// Bytes waiting for the transmitter, oldest first, with `\n` already expanded
/// to `\r\n` so the drainer writes raw bytes and needs no per-byte decision.
struct Pending {
    bytes: [u8; PENDING_BYTES],
    head: usize,
    len: usize,
}

impl Pending {
    const fn new() -> Self {
        Self { bytes: [0; PENDING_BYTES], head: 0, len: 0 }
    }

    fn push(&mut self, bytes: &[u8]) -> usize {
        let mut taken = 0;
        for &byte in bytes {
            let expanded = if byte == b'\n' { 2 } else { 1 };
            if self.len + expanded > PENDING_BYTES {
                break;
            }
            let put = |value: u8, this: &mut Self| {
                let at = (this.head + this.len) % PENDING_BYTES;
                this.bytes[at] = value;
                this.len += 1;
            };
            if expanded == 2 {
                put(b'\r', self);
                put(b'\n', self);
            } else {
                put(byte, self);
            }
            taken += 1;
        }
        taken
    }

    /// Whether all of `bytes` fits once newlines are expanded to CRLF.
    fn fits(&self, bytes: &[u8]) -> bool {
        let room = PENDING_BYTES - self.len;
        let mut needed = 0;
        for &byte in bytes {
            needed += if byte == b'\n' { 2 } else { 1 };
            if needed > room {
                return false;
            }
        }
        true
    }

    fn peek(&self) -> Option<u8> {
        (self.len != 0).then(|| self.bytes[self.head])
    }

    fn advance(&mut self) {
        if self.len != 0 {
            self.head = (self.head + 1) % PENDING_BYTES;
            self.len -= 1;
        }
    }
}

static PENDING: SpinLock<Pending> = SpinLock::new("serial-pending", Pending::new());

static RECORDS: AtomicU64 = AtomicU64::new(0);
/// Longest time the ring lock was held (microseconds).
static RING_MAX_US: AtomicU64 = AtomicU64::new(0);
/// Longest time the wire lock was held, which includes the UART write.
static WIRE_MAX_US: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static TRUNCATED: AtomicU64 = AtomicU64::new(0);
/// Records that never reached the wire because the UART was too far behind.
/// Whole records only: a partial line must never be emitted.
static WIRE_DROPS: AtomicU64 = AtomicU64::new(0);
static WIRE_LOST: AtomicU64 = AtomicU64::new(0);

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
        queue(s.as_bytes());
        Ok(())
    }
}

fn write_record(record: &mut dyn Write, level: Level, target: &str, args: fmt::Arguments<'_>) {
    let us = crate::time::uptime_us();
    let _ = writeln!(record, "[{:>5}.{:06}] {} {}: {}", us / 1_000_000, us % 1_000_000, level.label(), target, args);
}

/// Hands up to `budget` queued bytes to the UART, stopping as soon as the
/// transmitter cannot take another one. Never waits, so the interrupt-off
/// section it runs in is bounded by port I/O alone and not by the baud rate.
/// Returns how many bytes were written.
pub fn drain(budget: usize) -> usize {
    if !serial::is_present() {
        return 0;
    }
    let mut pending = PENDING.lock();
    let mut written = 0;
    while written < budget {
        let Some(byte) = pending.peek() else { break };
        if !serial::write_ready(byte) {
            break;
        }
        pending.advance();
        written += 1;
    }
    written
}

/// Bytes produced but not yet accepted by the UART.
pub fn pending_bytes() -> usize {
    PENDING.lock().len
}

/// Queues `bytes` for the wire and hands the UART what it can take now.
///
/// Order is guaranteed by the queue alone: every writer takes bytes from the
/// head, so two contexts writing at once still emit the log in order. That is
/// what lets a full queue be relieved in bounded pieces instead of one long
/// blocking write while the lock is held.
fn queue(bytes: &[u8]) {
    if !serial::is_present() {
        return;
    }
    // Make room for the whole record before taking any of it. A record is queued
    // all or nothing: half a line on the wire reads as a complete line to every
    // consumer, and a test that parsed one as complete saw four of eight names.
    let mut stalled = 0;
    while !PENDING.lock().fits(bytes) {
        // The wire is the bottleneck: wait for it in one bounded chunk, so no
        // interrupt-off section is longer than `FLUSH_CHUNK` bytes on the wire.
        if drain_blocking(FLUSH_CHUNK) == 0 {
            stalled += 1;
            if stalled > 4 {
                WIRE_DROPS.fetch_add(1, Ordering::Relaxed);
                WIRE_LOST.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                return;
            }
        } else {
            stalled = 0;
        }
    }
    let queued = PENDING.lock().push(bytes);
    debug_assert_eq!(queued, bytes.len(), "a record that fits was only partly queued");
    drain(FLUSH_CHUNK);
}

/// Writes up to `budget` queued bytes, waiting for the transmitter. Each byte
/// is written under the queue's lock, so the caller's interrupt-off section is
/// bounded by `budget` and not by however much output is backed up.
fn drain_blocking(budget: usize) -> usize {
    let mut pending = PENDING.lock();
    let mut written = 0;
    while written < budget {
        let Some(byte) = pending.peek() else { break };
        if !serial::write_blocking(byte) {
            // The transmitter is stuck: keep the byte queued for the next try
            // rather than dropping it and cutting the record's line in half.
            break;
        }
        pending.advance();
        written += 1;
    }
    written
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
        drain(FLUSH_CHUNK);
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
    // The record is queued and only as much of it as the transmitter accepts
    // now is written, so this section cannot be stretched by the baud rate.
    let wire = WIRE.lock();
    queue(record.as_bytes());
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
    // Nothing may be left behind: finish the queue, then the record, before a
    // panic or triple fault stops the machine. This path waits for the wire on
    // purpose.
    flush();
    serial::write_expanded(record.as_bytes());
}

/// Writes everything queued, waiting for the transmitter. Used by the fatal
/// path and before power off; ordinary logging never blocks on the wire. The
/// lock is held for the whole backlog on purpose: the machine is about to stop
/// and a complete record matters more than the length of that section.
pub fn flush() {
    loop {
        if drain_blocking(FLUSH_CHUNK) == 0 {
            return;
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

/// Counters describing everything the logger has handled so far.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub records: u64,
    pub bytes: u64,
    pub dropped: u64,
    pub truncated: u64,
    /// Records dropped whole because the wire could not keep up, and the bytes
    /// they held. Zero means every record reached the UART complete.
    pub wire_drops: u64,
    pub wire_lost: u64,
    pub max_ring_us: u64,
    pub max_wire_us: u64,
    /// Bytes produced but not yet accepted by the UART.
    pub pending: usize,
}

pub fn stats() -> Stats {
    Stats {
        records: RECORDS.load(Ordering::Relaxed),
        bytes: BYTES.load(Ordering::Relaxed),
        dropped: DROPPED.load(Ordering::Relaxed),
        truncated: TRUNCATED.load(Ordering::Relaxed),
        wire_drops: WIRE_DROPS.load(Ordering::Relaxed),
        wire_lost: WIRE_LOST.load(Ordering::Relaxed),
        max_ring_us: RING_MAX_US.load(Ordering::Relaxed),
        max_wire_us: WIRE_MAX_US.load(Ordering::Relaxed),
        pending: pending_bytes(),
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
