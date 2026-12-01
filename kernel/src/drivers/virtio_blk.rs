//! virtio-blk over the legacy PCI I/O transport, with interrupt-driven completion.
//!
//! Requests are submitted to the virtqueue and the submitting kernel thread
//! sleeps until the device's interrupt reports completion, so the CPU runs other
//! tasks while the disk works. Up to [`SLOTS`] requests are in flight at once
//! (each owns three descriptors and a private 4 KiB DMA buffer), which lets a
//! multi-block transfer overlap its blocks.
//!
//! Two safety nets keep a lost interrupt from hanging the system: a sleeping
//! waiter wakes every [`POLL_INTERVAL_MS`] and re-reads the used ring itself, and
//! a request with no completion after [`REQUEST_TIMEOUT_MS`] resets the device
//! and starts over with a clean queue. Before the scheduler runs (the boot-time
//! mount) and wherever sleeping is not allowed, completion is polled instead,
//! bounded by a wall-clock deadline.
//!
//! Layout follows the OASIS virtio specification: descriptor table, available
//! ring, then the used ring on its own page boundary, followed by the request
//! headers, status bytes and data buffers this driver adds in the same arena.

use alloc::string::String;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering, fence};

use stoat_vfs::snapshot::{BlockDevice, SECTOR_SIZE};
use stoat_vfs::{Result, VfsError};
use x86_64::instructions::port::Port;

use crate::arch::interrupts::register_irq_named;
use crate::drivers::dma::DmaBuffer;
use crate::pci::Claim as PciClaim;
use crate::sync::SpinLock;

/// Requests that can be in flight at once.
const SLOTS: usize = 8;
const DESCRIPTORS_PER_SLOT: usize = 3;
/// One request's payload. Larger than a file-system block on purpose: the COW
/// filesystem coalesces neighbouring blocks, and every extra request costs a
/// device notification (and, without suppression, an interrupt).
const MAX_TRANSFER: usize = 32 * 1024;
const HEADER_BYTES: usize = 16;
/// Hang bound for one request. A host flush of a big image can take hundreds of
/// milliseconds; this only has to tell "slow" from "never". The stall-injection
/// test build shortens it so the recovery path runs quickly.
const REQUEST_TIMEOUT_MS: u64 = if cfg!(feature = "fault-test-disk") { 2_000 } else { 10_000 };
/// A sleeping waiter re-checks the used ring this often even without an interrupt.
const POLL_INTERVAL_MS: u64 = 10;
/// ... and this often when no completion interrupt is available at all.
const POLLED_INTERVAL_MS: u64 = 1;
/// How long a waiter spins on the used ring before it sleeps. The device is
/// emulated, so a sleep costs a context switch plus an interrupt injection;
/// a longer poll is cheaper for the requests that finish promptly.
const SPIN_MICROS: u64 = 500;
/// Available-ring flag asking the device not to interrupt us. Waiters set it
/// while they poll and clear it before going to sleep.
const VIRTQ_AVAIL_F_NO_INTERRUPT: u16 = 1;
const RESET_TIMEOUT_MS: u64 = 1_000;

const F_RO: u32 = 1 << 5;
const F_FLUSH: u32 = 1 << 9;

const REQ_READ: u32 = 0;
const REQ_WRITE: u32 = 1;
const REQ_FLUSH: u32 = 4;
const REQ_GET_ID: u32 = 8;

// Legacy register offsets.
const REG_DEVICE_FEATURES: u16 = 0;
const REG_GUEST_FEATURES: u16 = 4;
const REG_QUEUE_PFN: u16 = 8;
const REG_QUEUE_SIZE: u16 = 12;
const REG_QUEUE_SELECT: u16 = 14;
const REG_QUEUE_NOTIFY: u16 = 16;
const REG_STATUS: u16 = 18;
const REG_ISR: u16 = 19;
const REG_CONFIG: u16 = 20;
/// With MSI-X enabled the config-vector and queue-vector registers sit here.
const REG_QUEUE_VECTOR: u16 = 22;
const NO_VECTOR: u16 = 0xffff;

// Counters for `/sys/storage`.
static REQUESTS: AtomicU64 = AtomicU64::new(0);
static TOTAL_MICROS: AtomicU64 = AtomicU64::new(0);
static SLOWEST_MICROS: AtomicU64 = AtomicU64::new(0);
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
static COMPLETED_IN_IRQ: AtomicU64 = AtomicU64::new(0);
static COMPLETED_BY_POLL: AtomicU64 = AtomicU64::new(0);
static COMPLETED_BY_SPIN: AtomicU64 = AtomicU64::new(0);
static TIMEOUTS: AtomicU64 = AtomicU64::new(0);
static RECOVERIES: AtomicU64 = AtomicU64::new(0);
static PEAK_IN_FLIGHT: AtomicU64 = AtomicU64::new(0);
static IN_FLIGHT: AtomicU64 = AtomicU64::new(0);
static SLEEPS: AtomicU64 = AtomicU64::new(0);
static POLLED_WAITS: AtomicU64 = AtomicU64::new(0);
/// Times a submit wanted to suppress interrupts while another waiter slept.
/// The invariant is that this never happens; the counter makes a violation
/// visible in `/sys/storage` instead of hiding a completion for a poll interval.
static SUPPRESSED_WITH_SLEEPERS: AtomicU64 = AtomicU64::new(0);
static IRQ_LINE: AtomicU64 = AtomicU64::new(u64::MAX);
static IRQ_GSI: AtomicU64 = AtomicU64::new(u64::MAX);
/// Boot-time verification deliberately leaves completion interrupts enabled so
/// the probe observes a real device interrupt instead of a suppressed poll.
static VERIFYING: AtomicBool = AtomicBool::new(false);
/// Completions that the ordinary wait path reaped by polling while the boot
/// verification was waiting for its interrupt. The verification is designed so
/// that this stays zero: it must not be able to collect the completion itself
/// before the interrupt handler does, or a delivered interrupt would be scored
/// as missing.
static VERIFY_POLLED: AtomicU64 = AtomicU64::new(0);
/// How completions reach the driver: nothing arrives (polling), the PCI INTx
/// line through the PIC, a message-signalled interrupt, or the same INTx line
/// delivered through an IOAPIC redirection entry.
const MODE_POLLED: u8 = 0;
const MODE_INTX: u8 = 1;
const MODE_MSIX: u8 = 2;
const MODE_IOAPIC: u8 = 3;
static IRQ_MODE: AtomicU8 = AtomicU8::new(MODE_POLLED);
/// Vector assigned by the IOAPIC allocator, 0xff when the route is the PIC.
static IRQ_VECTOR: AtomicU8 = AtomicU8::new(0xff);
/// Bus/slot/function of the data disk, packed; `u32::MAX` until discovered.
static LOCATION: AtomicU32 = AtomicU32::new(u32::MAX);
/// The device's legacy I/O base, so the completion doorbell can be rung without
/// taking the queue lock. Zero until the device is discovered.
static IO_BASE: core::sync::atomic::AtomicU16 = core::sync::atomic::AtomicU16::new(0);
/// Longest single doorbell write, in microseconds (a VM exit when virtualised).
static NOTIFY_MAX_US: AtomicU64 = AtomicU64::new(0);

/// Rings the queue doorbell. Safe to call without the queue lock: it only
/// writes the notify register, and an extra ring is ignored by the device.
fn notify_device() {
    let io = IO_BASE.load(Ordering::Relaxed);
    if io != 0 {
        // SAFETY: `io` was validated as an I/O BAR during initialisation.
        unsafe { Port::<u16>::new(io + REG_QUEUE_NOTIFY).write(0) }
    }
}

/// Test-only fault: after a warm-up the device stops being told about new
/// requests (the notification register is never written), as if the host had
/// stalled, until the driver resets it. Exercises the timeout, reset and retry
/// path with real requests. Absent from production builds.
#[cfg(feature = "fault-test-disk")]
mod stall {
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    /// Writes that go through normally before the stall begins.
    const WRITES_BEFORE_STALL: u64 = 500;
    static WRITES: AtomicU64 = AtomicU64::new(0);
    static STALLED: AtomicBool = AtomicBool::new(false);

    pub fn skip_notify(is_write: bool) -> bool {
        if STALLED.load(Ordering::Relaxed) {
            return true;
        }
        if is_write && WRITES.fetch_add(1, Ordering::Relaxed) == WRITES_BEFORE_STALL {
            crate::log::warn!("virtio-blk", "fault-test-disk: stalling the device from this write on");
            STALLED.store(true, Ordering::Relaxed);
            return true;
        }
        false
    }

    pub fn reset() {
        STALLED.store(false, Ordering::Relaxed);
    }
}

/// Time spent inside the queue lock by each phase of [`wait`], so a long hold is
/// attributed to collection, the completion copy or a reset instead of guessed.
static REAP_MAX_US: AtomicU64 = AtomicU64::new(0);
static COPY_MAX_US: AtomicU64 = AtomicU64::new(0);
static RECOVER_MAX_US: AtomicU64 = AtomicU64::new(0);
static REAP_CALLS: AtomicU64 = AtomicU64::new(0);
static COPY_CALLS: AtomicU64 = AtomicU64::new(0);
/// Submission phases: the payload copy now runs with the lock released, so the
/// two are timed separately to show which side of the lock the time went to.
static SUBMIT_COPY_MAX_US: AtomicU64 = AtomicU64::new(0);
static SUBMIT_COPY_CALLS: AtomicU64 = AtomicU64::new(0);
static SUBMIT_PUBLISH_MAX_US: AtomicU64 = AtomicU64::new(0);
/// Timeouts whose reset was postponed because a slot was still being filled.
static DEFERRED_RECOVERIES: AtomicU64 = AtomicU64::new(0);

/// Request counters and latency for `/sys/storage`.
pub fn io_stats_text() -> alloc::string::String {
    let mut text = base_io_stats_text();
    // Which phase of a wait held the queue lock longest: collection, the
    // completion copy, or a reset after a timeout.
    text.push_str(&alloc::format!(
        "io_lock_reap_max_us={}\nio_lock_copy_max_us={}\nio_lock_recover_max_us={}\nio_lock_reap_calls={}\nio_lock_copy_calls={}\n\
         io_submit_copy_max_us={}\nio_submit_copy_calls={}\nio_submit_publish_max_us={}\nio_deferred_recoveries={}\nio_notify_max_us={}\n",
        REAP_MAX_US.load(Ordering::Relaxed),
        COPY_MAX_US.load(Ordering::Relaxed),
        RECOVER_MAX_US.load(Ordering::Relaxed),
        REAP_CALLS.load(Ordering::Relaxed),
        COPY_CALLS.load(Ordering::Relaxed),
        SUBMIT_COPY_MAX_US.load(Ordering::Relaxed),
        SUBMIT_COPY_CALLS.load(Ordering::Relaxed),
        SUBMIT_PUBLISH_MAX_US.load(Ordering::Relaxed),
        DEFERRED_RECOVERIES.load(Ordering::Relaxed),
        NOTIFY_MAX_US.load(Ordering::Relaxed),
    ));
    text.push_str("io_dma=contiguous-page-aligned-legacy32; freed_after_reset; no_iommu_isolation\n");
    text
}

fn base_io_stats_text() -> alloc::string::String {
    let requests = REQUESTS.load(Ordering::Relaxed);
    let total = TOTAL_MICROS.load(Ordering::Relaxed);
    let line = IRQ_LINE.load(Ordering::Relaxed);
    let sleepers = QUEUE.lock().as_ref().map_or(0, |queue| queue.sleepers);
    alloc::format!(
        "io_requests={requests}\nio_total_us={total}\nio_mean_us={}\nio_slowest_us={}\nio_irq_mode={}\nio_irq_line={}\nio_interrupts={}\n\
         io_completed_in_irq={}\nio_completed_by_poll={}\nio_completed_by_spin={}\n         io_sleeps={}\nio_polled_waits={}\nio_in_flight={}\nio_peak_in_flight={}\nio_timeouts={}\nio_recoveries={}\n\
         io_suppressed_with_sleepers={}\nio_sleepers={}\n",
        total.checked_div(requests).unwrap_or(0),
        SLOWEST_MICROS.load(Ordering::Relaxed),
        match IRQ_MODE.load(Ordering::Relaxed) {
            MODE_MSIX => "msix",
            MODE_INTX => "intx-pic",
            MODE_IOAPIC => "intx-ioapic",
            _ => "polled",
        },
        if line == u64::MAX { alloc::string::String::from("none") } else { alloc::format!("{line}") },
        INTERRUPTS.load(Ordering::Relaxed),
        COMPLETED_IN_IRQ.load(Ordering::Relaxed),
        COMPLETED_BY_POLL.load(Ordering::Relaxed),
        COMPLETED_BY_SPIN.load(Ordering::Relaxed),
        SLEEPS.load(Ordering::Relaxed),
        POLLED_WAITS.load(Ordering::Relaxed),
        IN_FLIGHT.load(Ordering::Relaxed),
        PEAK_IN_FLIGHT.load(Ordering::Relaxed),
        TIMEOUTS.load(Ordering::Relaxed),
        RECOVERIES.load(Ordering::Relaxed),
        SUPPRESSED_WITH_SLEEPERS.load(Ordering::Relaxed),
        sleepers,
    )
}

#[derive(Clone, Copy)]
struct Pci {
    bus: u8,
    slot: u8,
    function: u8,
}

impl Pci {
    fn rust_address(self) -> crate::pci::Address {
        crate::pci::Address { segment: 0, bus: self.bus, device: self.slot, function: self.function }
    }

    fn address(self, register: u8) -> u32 {
        0x8000_0000 | (self.bus as u32) << 16 | (self.slot as u32) << 11 | (self.function as u32) << 8 | (register as u32 & !3)
    }
    fn read(self, register: u8) -> u32 {
        // SAFETY: CF8/CFC are the standard PCI configuration mechanism. The
        // probe runs once at boot on the single CPU, before anything else uses them.
        unsafe {
            Port::<u32>::new(0xcf8).write(self.address(register));
            Port::<u32>::new(0xcfc).read()
        }
    }
    fn write(self, register: u8, value: u32) {
        // SAFETY: same PCI configuration protocol as read().
        unsafe {
            Port::<u32>::new(0xcf8).write(self.address(register));
            Port::<u32>::new(0xcfc).write(value);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotState {
    Free,
    /// Claimed by a submitter copying its payload with the queue lock released.
    /// Invisible to the device and unclaimable by any other submitter.
    Filling,
    Pending,
    /// The device finished; holds the status byte it wrote.
    Done(u8),
}

#[derive(Clone, Copy)]
struct Slot {
    state: SlotState,
    started: u64,
    /// Kernel thread sleeping until this request finishes.
    waiter: Option<usize>,
}

/// Threads to wake once the queue lock is released.
struct Wakeups {
    tasks: [usize; SLOTS],
    len: usize,
}

impl Wakeups {
    const fn new() -> Self {
        Self { tasks: [0; SLOTS], len: 0 }
    }
    fn push(&mut self, task: usize) {
        if self.len < SLOTS {
            self.tasks[self.len] = task;
            self.len += 1;
        }
    }
    fn is_empty(&self) -> bool {
        self.len == 0
    }
    fn wake_all(&self) {
        for &task in &self.tasks[..self.len] {
            crate::process::wake_kernel(task);
        }
    }
}

/// Byte offsets of the regions of the DMA arena.
#[derive(Clone, Copy)]
struct Layout {
    avail: usize,
    used: usize,
    headers: usize,
    statuses: usize,
    data: usize,
    pages: usize,
}

impl Layout {
    fn new(queue_size: usize) -> Self {
        let align = |value: usize| value.div_ceil(4096) * 4096;
        let avail = 16 * queue_size;
        let used = align(avail + 6 + 2 * queue_size);
        let headers = used + align(6 + 8 * queue_size);
        let statuses = headers + SLOTS * HEADER_BYTES;
        let data = align(statuses + SLOTS);
        Self { avail, used, headers, statuses, data, pages: (data + SLOTS * MAX_TRANSFER) / 4096 }
    }
}

struct Queue {
    io: u16,
    /// Exclusive ownership of the PCI function and its I/O BAR. These are
    /// released even when a later probe step fails.
    _device_claim: Option<PciClaim>,
    _io_claim: Option<PciClaim>,
    dma: DmaBuffer,
    size: usize,
    layout: Layout,
    available: u16,
    last_used: u16,
    slots: [Slot; SLOTS],
    in_flight: usize,
    sectors: u64,
    /// The device stopped answering and could not be reset: it is never used again.
    dead: bool,
    /// The queue's completion interrupt is a message-signalled vector (bound again after every reset).
    msix: bool,
    /// The available ring currently asks the device not to interrupt.
    suppressed: bool,
    /// Waiters that have marked themselves asleep. Suppression is only legal
    /// while this is zero: a device completion must interrupt a sleeper.
    sleepers: usize,
}

/// The device queue, shared by the submitting threads and the interrupt handler.
static QUEUE: SpinLock<Option<Queue>> = SpinLock::new("virtio-blk", None);

impl Queue {
    fn r8(&self, offset: u16) -> u8 {
        // SAFETY: `io` is a validated PCI I/O BAR and the offsets are legacy virtio registers.
        unsafe { Port::<u8>::new(self.io + offset).read() }
    }
    fn r16(&self, offset: u16) -> u16 {
        // SAFETY: as for r8; register width matches the specification.
        unsafe { Port::<u16>::new(self.io + offset).read() }
    }
    fn r32(&self, offset: u16) -> u32 {
        // SAFETY: as for r8; register width matches the specification.
        unsafe { Port::<u32>::new(self.io + offset).read() }
    }
    fn w8(&self, offset: u16, value: u8) {
        // SAFETY: as for r8; callers supply a valid status transition.
        unsafe { Port::<u8>::new(self.io + offset).write(value) }
    }
    fn w16(&self, offset: u16, value: u16) {
        // SAFETY: as for r8; queue selection and notification are 16-bit.
        unsafe { Port::<u16>::new(self.io + offset).write(value) }
    }
    fn w32(&self, offset: u16, value: u32) {
        // SAFETY: as for r8; guest features and the queue PFN are 32-bit.
        unsafe { Port::<u32>::new(self.io + offset).write(value) }
    }
    fn ptr(&self, offset: usize) -> *mut u8 {
        self.dma.ptr(offset)
    }
    fn dma_address(&self, offset: usize) -> u64 {
        self.dma.physical().as_u64() + offset as u64
    }

    /// Resets the device and brings the queue up from scratch. Used for the
    /// first initialisation and for recovery after a hung request.
    fn handshake(&mut self) -> Result<()> {
        #[cfg(feature = "fault-test-disk")]
        stall::reset();
        self.w8(REG_STATUS, 0);
        let mut deadline = crate::time::Deadline::after_ms(RESET_TIMEOUT_MS);
        while self.r8(REG_STATUS) != 0 {
            if deadline.expired() {
                return Err(VfsError::Io);
            }
            core::hint::spin_loop();
        }
        // SAFETY: the device is reset, so nothing else writes the arena.
        unsafe { core::ptr::write_bytes(self.ptr(0), 0, self.layout.pages * 4096) };
        self.available = 0;
        self.last_used = 0;
        self.slots = [Slot { state: SlotState::Free, started: 0, waiter: None }; SLOTS];
        self.in_flight = 0;
        self.suppressed = false;
        self.sleepers = 0;
        IN_FLIGHT.store(0, Ordering::Relaxed);
        self.w8(REG_STATUS, 1); // ACKNOWLEDGE
        self.w8(REG_STATUS, 3); // DRIVER
        let features = self.r32(REG_DEVICE_FEATURES);
        if features & F_RO != 0 || features & F_FLUSH == 0 {
            return Err(VfsError::Unsupported);
        }
        self.w32(REG_GUEST_FEATURES, F_FLUSH);
        self.w16(REG_QUEUE_SELECT, 0);
        if usize::from(self.r16(REG_QUEUE_SIZE)) != self.size || self.r32(REG_QUEUE_PFN) != 0 {
            return Err(VfsError::Unsupported);
        }
        self.w32(REG_QUEUE_PFN, (self.dma.physical().as_u64() >> 12) as u32);
        self.w8(REG_STATUS, 7); // DRIVER_OK (the legacy transport has no FEATURES_OK)
        if self.msix {
            // A reset forgets the vector assignment; bind queue 0 to table entry 0 again.
            self.bind_msix_vector();
        }
        Ok(())
    }

    fn init(pci: Pci) -> Result<Self> {
        let bar = pci.read(0x10);
        if bar & 1 == 0 || bar & !3 > 0xffc0 {
            return Err(VfsError::Unsupported);
        }
        let io = (bar & !3) as u16;
        IO_BASE.store(io, Ordering::Relaxed);
        // Enable I/O-space decoding and bus mastering and make sure legacy INTx
        // interrupts are not disabled (bit 10: firmware may leave it set on a
        // device it does not use), preserving the other command bits and
        // writing zero to the status half (write-one-to-clear).
        pci.write(4, ((pci.read(4) & 0xffff) | 5) & !(1 << 10));
        crate::log::info!(
            "virtio-blk",
            "PCI command {:#06x}, interrupt line {} pin {}",
            pci.read(4) & 0xffff,
            pci.read(0x3c) & 0xff,
            (pci.read(0x3c) >> 8) & 0xff
        );
        // Probe the queue size before sizing the arena.
        // SAFETY: `io` was validated above; selecting queue 0 and reading its size are side-effect free.
        let size = unsafe {
            Port::<u16>::new(io + REG_QUEUE_SELECT).write(0);
            usize::from(Port::<u16>::new(io + REG_QUEUE_SIZE).read())
        };
        if !(3 * SLOTS..=256).contains(&size) || !size.is_power_of_two() {
            return Err(VfsError::Unsupported);
        }
        let layout = Layout::new(size);
        let dma = DmaBuffer::allocate_legacy(layout.pages, 1).ok_or(VfsError::NoSpace)?;
        debug_assert_eq!(dma.pages(), layout.pages);
        let mut queue = Self {
            io,
            _device_claim: None,
            _io_claim: None,
            dma,
            size,
            layout,
            available: 0,
            last_used: 0,
            slots: [Slot { state: SlotState::Free, started: 0, waiter: None }; SLOTS],
            in_flight: 0,
            sectors: 0,
            dead: false,
            msix: false,
            suppressed: false,
            sleepers: 0,
        };
        queue.handshake()?;
        // Capacity is a little-endian 64-bit field; no MSI-X vector is enabled,
        // so the device configuration starts at offset 20.
        queue.sectors = u64::from(queue.r32(REG_CONFIG)) | u64::from(queue.r32(REG_CONFIG + 4)) << 32;
        if queue.sectors == 0 {
            return Err(VfsError::Io);
        }
        Ok(queue)
    }

    /// Binds queue 0's completions to MSI-X table entry 0. Clears `msix` if the
    /// device refuses (it answers NO_VECTOR), leaving the other paths in charge.
    fn bind_msix_vector(&mut self) {
        self.w16(REG_QUEUE_SELECT, 0);
        self.w16(REG_QUEUE_VECTOR, 0);
        if self.r16(REG_QUEUE_VECTOR) != 0 {
            self.w16(REG_QUEUE_VECTOR, NO_VECTOR);
            self.msix = false;
        }
    }

    fn descriptor(&self, index: usize, address: u64, len: u32, flags: u16, next: u16) {
        let offset = index * 16;
        // SAFETY: the descriptor table lies in our private arena; a slot's
        // descriptors are only rewritten while that slot is not in flight.
        unsafe {
            write_volatile(self.ptr(offset).cast::<u64>(), address);
            write_volatile(self.ptr(offset + 8).cast::<u32>(), len);
            write_volatile(self.ptr(offset + 12).cast::<u16>(), flags);
            write_volatile(self.ptr(offset + 14).cast::<u16>(), next);
        }
    }

    fn free_slot(&self) -> Option<usize> {
        self.slots.iter().position(|slot| slot.state == SlotState::Free)
    }

    /// Asks the device to suppress (or resume) completion interrupts. The
    /// caller holds the queue lock, so no completion can slip between the flag
    /// write and the ring check that follows it.
    fn set_interrupt_suppressed(&mut self, suppress: bool) {
        if suppress && self.sleepers != 0 {
            // A completion for the sleeper must still raise an interrupt. Do
            // not let a concurrent submitter hide it behind the shared
            // available-ring flag; make sure the device is interrupting.
            SUPPRESSED_WITH_SLEEPERS.fetch_add(1, Ordering::Relaxed);
            self.set_interrupt_suppressed(false);
            return;
        }
        if self.suppressed == suppress {
            return;
        }
        self.suppressed = suppress;
        let flags = if suppress { VIRTQ_AVAIL_F_NO_INTERRUPT } else { 0 };
        // SAFETY: the available-ring flags field is the first aligned u16 of
        // our private arena and is not concurrently written by anyone else.
        unsafe { write_volatile(self.ptr(self.layout.avail).cast::<u16>(), flags) };
        fence(Ordering::SeqCst);
    }
    /// Publishes a request whose payload is already in the slot's DMA buffer:
    /// writes the header and descriptors, moves the available index and tells
    /// the device. Deliberately short — the caller copies the payload outside
    /// the queue lock, because a 64 KiB copy is the longest part of a write.
    fn publish(&mut self, slot: usize, kind: u32, sector: u64, data_len: usize) -> bool {
        let header = self.layout.headers + slot * HEADER_BYTES;
        let status = self.layout.statuses + slot;
        let data = self.layout.data + slot * MAX_TRANSFER;
        let first = slot * DESCRIPTORS_PER_SLOT;

        // SAFETY: the slot's header, status and data buffers are inside our
        // arena and the device does not touch them while the slot is filling.
        unsafe {
            write_volatile(self.ptr(header).cast::<u32>(), kind);
            write_volatile(self.ptr(header + 4).cast::<u32>(), 0);
            write_volatile(self.ptr(header + 8).cast::<u64>(), sector);
            write_volatile(self.ptr(status), 0xff);
        }
        let has_data = kind != REQ_FLUSH;
        self.descriptor(
            first,
            self.dma_address(header),
            HEADER_BYTES as u32,
            1,
            if has_data { first as u16 + 1 } else { first as u16 + 2 },
        );
        if has_data {
            // Descriptor flags: 1 = NEXT, 2 = WRITE (device writes into the buffer).
            let device_writes = kind != REQ_WRITE;
            self.descriptor(first + 1, self.dma_address(data), data_len as u32, 1 | if device_writes { 2 } else { 0 }, first as u16 + 2);
        }
        self.descriptor(first + 2, self.dma_address(status), 1, 2, 0);
        // SAFETY: the available ring slot and index are aligned fields of our arena.
        unsafe {
            write_volatile(self.ptr(self.layout.avail + 4 + (self.available as usize % self.size) * 2).cast::<u16>(), first as u16);
        }
        // The descriptors and ring entry must be visible before the index moves.
        fence(Ordering::SeqCst);
        self.available = self.available.wrapping_add(1);
        // SAFETY: as above; the index is the device-visible publication point.
        unsafe { write_volatile(self.ptr(self.layout.avail + 2).cast::<u16>(), self.available) };
        fence(Ordering::SeqCst);
        self.slots[slot] = Slot { state: SlotState::Pending, started: crate::time::tsc_now(), waiter: None };
        self.in_flight += 1;
        IN_FLIGHT.store(self.in_flight as u64, Ordering::Relaxed);
        PEAK_IN_FLIGHT.fetch_max(self.in_flight as u64, Ordering::Relaxed);
        #[cfg(feature = "fault-test-disk")]
        if stall::skip_notify(kind == REQ_WRITE) {
            return false;
        }
        // The doorbell is rung by the caller once the lock is released: under
        // virtualization that port write is a VM exit and was the longest part
        // of the hold. Ringing twice is harmless; missing it is not.
        true
    }

    /// Collects every request the device has finished. Safe to call from the
    /// interrupt handler and from a polling waiter alike. Returns how many it found.
    fn reap(&mut self, wake: &mut Wakeups) -> usize {
        let mut found = 0;
        loop {
            // SAFETY: the used index is an aligned field written by the device.
            let used = unsafe { read_volatile(self.ptr(self.layout.used + 2).cast::<u16>()) };
            if used == self.last_used {
                return found;
            }
            // The index is published after the element and status are written.
            fence(Ordering::Acquire);
            let entry = self.layout.used + 4 + (self.last_used as usize % self.size) * 8;
            // SAFETY: a used-ring element is two aligned u32 fields written by the device.
            let id = unsafe { read_volatile(self.ptr(entry).cast::<u32>()) } as usize;
            self.last_used = self.last_used.wrapping_add(1);
            let slot = id / DESCRIPTORS_PER_SLOT;
            if !id.is_multiple_of(DESCRIPTORS_PER_SLOT) || slot >= SLOTS || self.slots[slot].state != SlotState::Pending {
                // A completion nobody asked for: the device is confused. Leave
                // the slots alone; the waiters will time out and reset it.
                crate::log::error!("virtio-blk", "completion for unknown descriptor {id}");
                continue;
            }
            // SAFETY: the status byte is in the slot's DMA area, written before the used index moved.
            let status = unsafe { read_volatile(self.ptr(self.layout.statuses + slot)) };
            let micros = crate::time::tsc_micros_since(self.slots[slot].started);
            REQUESTS.fetch_add(1, Ordering::Relaxed);
            TOTAL_MICROS.fetch_add(micros, Ordering::Relaxed);
            SLOWEST_MICROS.fetch_max(micros, Ordering::Relaxed);
            if let Some(task) = self.slots[slot].waiter.take() {
                wake.push(task);
            }
            self.slots[slot].state = SlotState::Done(status);
            self.in_flight -= 1;
            IN_FLIGHT.store(self.in_flight as u64, Ordering::Relaxed);
            found += 1;
        }
    }

    /// Copies a finished read's bytes out of the slot's DMA buffer.
    fn take_data(&self, slot: usize, out: &mut [u8]) {
        // SAFETY: the request completed, so the device no longer writes the buffer.
        unsafe { core::ptr::copy_nonoverlapping(self.ptr(self.layout.data + slot * MAX_TRANSFER), out.as_mut_ptr(), out.len()) };
    }

    /// Gives up on everything in flight: the device did not answer in time.
    /// Resets it and rebuilds the queue; requests that were pending fail.
    fn recover(&mut self, wake: &mut Wakeups) {
        if self.slots.iter().any(|slot| slot.state == SlotState::Filling) {
            // A submitter is copying into its slot with the lock released and
            // a reset would pull the arena out from under it. The timed-out
            // caller still fails; the next timeout resets once the copy ends.
            DEFERRED_RECOVERIES.fetch_add(1, Ordering::Relaxed);
            return;
        }
        TIMEOUTS.fetch_add(1, Ordering::Relaxed);
        for slot in &mut self.slots {
            if let Some(task) = slot.waiter.take() {
                wake.push(task);
            }
        }
        match self.handshake() {
            Ok(()) => {
                RECOVERIES.fetch_add(1, Ordering::Relaxed);
                crate::log::warn!("virtio-blk", "request timed out; device reset and queue rebuilt");
                crate::gui::notify(
                    "Storage error",
                    "The disk stopped responding and was reset. Recent changes were retried; check that your files are intact.",
                );
            }
            Err(error) => {
                self.dead = true;
                crate::log::error!("virtio-blk", "request timed out and the device did not reset ({error}); storage disabled");
            }
        }
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        // Release the interrupt resource before resetting the device. A route
        // whose GSI is masked and whose vector is cleared cannot deliver a
        // late completion into freed DMA memory.
        match IRQ_MODE.swap(MODE_POLLED, Ordering::AcqRel) {
            MODE_IOAPIC => {
                crate::arch::interrupts::unregister_ioapic_irq(IRQ_VECTOR.load(Ordering::Relaxed));
                IRQ_VECTOR.store(0xff, Ordering::Relaxed);
            }
            MODE_INTX => {
                let line = IRQ_LINE.load(Ordering::Relaxed);
                if line < 16 {
                    crate::arch::interrupts::unregister_irq(line as u8);
                }
            }
            _ => {}
        }
        self.w8(REG_STATUS, 0);
        // A reset acknowledgement ends the device's ownership of the arena. If
        // it never comes, leak the arena rather than allow DMA into freed memory.
        let mut deadline = crate::time::Deadline::after_ms(RESET_TIMEOUT_MS);
        while !deadline.expired() {
            if self.r8(REG_STATUS) == 0 {
                return;
            }
            core::hint::spin_loop();
        }
        crate::log::error!("virtio-blk", "reset timeout; leaking the DMA arena");
        self.dma.leak();
    }
}

fn status_error(status: u8) -> VfsError {
    if status == 2 { VfsError::Unsupported } else { VfsError::Io }
}

/// Interrupt handler: acknowledge the device, collect completions, wake waiters.
fn interrupt() {
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    // Device completion timing is an entropy source the kernel already has; it
    // is accumulated lock-free because this runs in interrupt context.
    crate::random::stir(crate::time::tsc_now());
    let mut wake = Wakeups::new();
    {
        let mut guard = QUEUE.lock();
        if let Some(queue) = guard.as_mut() {
            let _ = queue.r8(REG_ISR); // reading acknowledges the interrupt
            let found = queue.reap(&mut wake);
            COMPLETED_IN_IRQ.fetch_add(found as u64, Ordering::Relaxed);
        }
    }
    wake.wake_all();
}

/// Releases a sleeping waiter's suppression hold. Every return path from
/// [`wait`] must call this once after a sleep, or `sleepers` would stay above
/// zero and permanently disable interrupt suppression.
fn leave_sleep(queue: &mut Queue, slept: &mut bool) {
    if *slept {
        queue.sleepers = queue.sleepers.saturating_sub(1);
        *slept = false;
    }
}

/// Waits for `slot` to finish, sleeping when the caller may sleep and polling
/// otherwise, and returns the device's status byte. A request that outlives
/// [`REQUEST_TIMEOUT_MS`] resets the device and fails.
fn wait(slot: usize, out: Option<&mut [u8]>) -> Result<()> {
    let sleepable = crate::process::can_sleep();
    let mut out = out;
    let mut deadline = crate::time::Deadline::after_ms(REQUEST_TIMEOUT_MS);
    if !sleepable {
        POLLED_WAITS.fetch_add(1, Ordering::Relaxed);
    }
    let spin_started = crate::time::tsc_now();
    // Whether the last pass was a spin (not a sleep): a completion found then
    // was caught by the brief spin rather than by an interrupt or a timed wake.
    let mut spun = false;
    let mut slept = false;
    loop {
        let mut wake = Wakeups::new();
        let mut guard = QUEUE.lock();
        let held_started = crate::time::tsc_now();
        let Some(queue) = guard.as_mut() else { return Err(VfsError::Io) };
        // Back from a sleep: this waiter no longer requires interrupts to stay
        // unsuppressed, so a submitter may suppress them again.
        leave_sleep(queue, &mut slept);
        let reaped = queue.reap(&mut wake);
        REAP_MAX_US.fetch_max(crate::time::tsc_micros_since(held_started), Ordering::Relaxed);
        REAP_CALLS.fetch_add(1, Ordering::Relaxed);
        if reaped > 0 && sleepable {
            let counter = if spun { &COMPLETED_BY_SPIN } else { &COMPLETED_BY_POLL };
            counter.fetch_add(reaped as u64, Ordering::Relaxed);
        }
        if reaped > 0 && VERIFYING.load(Ordering::Relaxed) {
            VERIFY_POLLED.fetch_add(reaped as u64, Ordering::Relaxed);
        }
        match queue.slots[slot].state {
            SlotState::Done(status) => {
                if status == 0
                    && let Some(buffer) = out.take()
                {
                    let copy_started = crate::time::tsc_now();
                    queue.take_data(slot, buffer);
                    COPY_MAX_US.fetch_max(crate::time::tsc_micros_since(copy_started), Ordering::Relaxed);
                    COPY_CALLS.fetch_add(1, Ordering::Relaxed);
                }
                queue.slots[slot].state = SlotState::Free;
                leave_sleep(queue, &mut slept);
                drop(guard);
                if !wake.is_empty() {
                    wake.wake_all();
                }
                return if status == 0 { Ok(()) } else { Err(status_error(status)) };
            }
            SlotState::Free => {
                leave_sleep(queue, &mut slept);
                return Err(VfsError::Io);
            }
            // Published by its submitter once the payload copy finishes; from
            // a waiter's point of view it is simply not done yet.
            SlotState::Filling | SlotState::Pending => {}
        }
        if queue.dead {
            leave_sleep(queue, &mut slept);
            return Err(VfsError::Io);
        }
        if deadline.expired() {
            leave_sleep(queue, &mut slept);
            let recover_started = crate::time::tsc_now();
            queue.recover(&mut wake);
            RECOVER_MAX_US.fetch_max(crate::time::tsc_micros_since(recover_started), Ordering::Relaxed);
            drop(guard);
            if !wake.is_empty() {
                wake.wake_all();
            }
            return Err(VfsError::Io);
        }
        if sleepable && crate::time::tsc_micros_since(spin_started) < SPIN_MICROS {
            // A device that answers within microseconds is cheaper to wait for
            // than a context switch. Interrupts are enabled between looks (the
            // queue lock is dropped), so this never delays another task for long.
            drop(guard);
            if !wake.is_empty() {
                wake.wake_all();
            }
            core::hint::spin_loop();
            spun = true;
        } else if sleepable {
            if queue.suppressed {
                // Stop suppressing interrupts and check the ring once more
                // before sleeping: a completion that happened since the last
                // look is seen here, and one after it will interrupt us.
                queue.set_interrupt_suppressed(false);
                drop(guard);
                if !wake.is_empty() {
                    wake.wake_all();
                }
                continue;
            }
            SLEEPS.fetch_add(1, Ordering::Relaxed);
            spun = false;
            queue.slots[slot].waiter = Some(crate::process::current_task());
            // Marked asleep while the queue lock (and so the interrupt handler)
            // is excluded: a completion after this point finds a sleeper to wake.
            // While any waiter sleeps, no submitter may suppress interrupts.
            queue.sleepers += 1;
            slept = true;
            // Without a working completion interrupt the thread polls often.
            let interval = if IRQ_MODE.load(Ordering::Relaxed) == MODE_POLLED { POLLED_INTERVAL_MS } else { POLL_INTERVAL_MS };
            crate::process::prepare_kernel_sleep(crate::time::uptime_ms() + interval);
            drop(guard);
            if !wake.is_empty() {
                wake.wake_all();
            }
            crate::process::kernel_yield();
        } else {
            drop(guard);
            if !wake.is_empty() {
                wake.wake_all();
            }
            core::hint::spin_loop();
        }
    }
}

/// Finds a free slot, waiting a moment if every one is busy.
fn acquire_slot() -> Result<usize> {
    let mut deadline = crate::time::Deadline::after_ms(REQUEST_TIMEOUT_MS);
    loop {
        {
            let guard = QUEUE.lock();
            let Some(queue) = guard.as_ref() else { return Err(VfsError::Io) };
            if queue.dead {
                return Err(VfsError::Io);
            }
            if let Some(slot) = queue.free_slot() {
                return Ok(slot);
            }
        }
        if deadline.expired() {
            return Err(VfsError::Busy);
        }
        if crate::process::can_sleep() {
            crate::process::sleep_kernel_ms(1);
        } else {
            core::hint::spin_loop();
        }
    }
}

fn submit(kind: u32, sector: u64, write_data: Option<&[u8]>, data_len: usize) -> Result<usize> {
    // Interrupts are masked while the queue lock is held, so decide this first.
    let sleepable = crate::process::can_sleep();
    let slot = acquire_slot()?;
    // Reserve the slot briefly, then copy the payload with the lock released.
    // A `Filling` slot belongs to this caller alone: no submitter may claim it
    // and the device has no descriptor for it, so nothing observes the bytes
    // until `publish` moves the available index. `recover` refuses to reset the
    // device while any slot fills, so the arena cannot move under the copy.
    let data = {
        let mut guard = QUEUE.lock();
        let Some(queue) = guard.as_mut() else { return Err(VfsError::Io) };
        if queue.slots[slot].state != SlotState::Free {
            return Err(VfsError::Busy);
        }
        queue.slots[slot].state = SlotState::Filling;
        queue.ptr(queue.layout.data + slot * MAX_TRANSFER)
    };
    if let Some(bytes) = write_data {
        let copy_started = crate::time::tsc_now();
        // SAFETY: the arena is mapped for the kernel, this slot is exclusively
        // ours and no descriptor points at it yet.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len()) };
        SUBMIT_COPY_MAX_US.fetch_max(crate::time::tsc_micros_since(copy_started), Ordering::Relaxed);
        SUBMIT_COPY_CALLS.fetch_add(1, Ordering::Relaxed);
    }
    let mut guard = QUEUE.lock();
    let Some(queue) = guard.as_mut() else { return Err(VfsError::Io) };
    if queue.slots[slot].state != SlotState::Filling {
        return Err(VfsError::Busy);
    }
    // Suppression and publication stay under one lock hold: no completion can
    // slip between the flag write and the ring entry that follows it.
    // A boot-time verification must observe a real interrupt; the normal
    // suppression optimization would otherwise hide the completion it checks.
    if sleepable && !VERIFYING.load(Ordering::Acquire) {
        queue.set_interrupt_suppressed(true);
    }
    let publish_started = crate::time::tsc_now();
    let notify = queue.publish(slot, kind, sector, data_len);
    SUBMIT_PUBLISH_MAX_US.fetch_max(crate::time::tsc_micros_since(publish_started), Ordering::Relaxed);
    drop(guard);
    if notify {
        let notify_started = crate::time::tsc_now();
        notify_device();
        NOTIFY_MAX_US.fetch_max(crate::time::tsc_micros_since(notify_started), Ordering::Relaxed);
    }
    Ok(slot)
}

/// Handle to the data disk. The queue itself is global so the interrupt handler can reach it.
pub struct VirtioBlk {
    sectors: u64,
}

/// Byte range of the `part`-th 4 KiB piece of a transfer `total` bytes long.
fn part_range(part: usize, total: usize) -> core::ops::Range<usize> {
    part * MAX_TRANSFER..((part + 1) * MAX_TRANSFER).min(total)
}

/// Runs `parts` requests with up to [`SLOTS`] in flight at once: `start(part)`
/// submits one and returns its slot, `finish(slot, part)` waits for the oldest
/// outstanding one. After the first error nothing new is submitted, but every
/// request already in flight is still waited for, so no slot or buffer is
/// abandoned while the device may still use it.
fn pipeline(parts: usize, mut start: impl FnMut(usize) -> Result<usize>, mut finish: impl FnMut(usize, usize) -> Result<()>) -> Result<()> {
    let mut ring = [(0usize, 0usize); SLOTS];
    let (mut head, mut count, mut next) = (0usize, 0usize, 0usize);
    let mut first_error = None;
    while next < parts || count > 0 {
        while next < parts && count < SLOTS && first_error.is_none() {
            match start(next) {
                Ok(slot) => {
                    ring[(head + count) % SLOTS] = (slot, next);
                    count += 1;
                    next += 1;
                }
                Err(error) => first_error = Some(error),
            }
        }
        if count == 0 {
            break;
        }
        let (slot, part) = ring[head];
        head = (head + 1) % SLOTS;
        count -= 1;
        if let Err(error) = finish(slot, part) {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Runs `operation`; if it fails because the device hung and was reset, runs it
/// once more. Reads, writes of the same bytes and flushes are all safe to repeat.
fn retrying(mut operation: impl FnMut() -> Result<()>) -> Result<()> {
    let recoveries = RECOVERIES.load(Ordering::Relaxed);
    match operation() {
        Err(_) if RECOVERIES.load(Ordering::Relaxed) != recoveries => operation(),
        result => result,
    }
}

impl VirtioBlk {
    fn single(&mut self, kind: u32, sector: u64) -> Result<()> {
        retrying(|| wait(submit(kind, sector, None, 0)?, None))
    }

    fn check_range(&self, sector: u64, len: usize) -> Result<()> {
        if !len.is_multiple_of(SECTOR_SIZE) || sector.checked_add((len / SECTOR_SIZE) as u64).is_none_or(|end| end > self.sectors) {
            return Err(VfsError::Io);
        }
        Ok(())
    }
}

impl BlockDevice for VirtioBlk {
    fn sector_count(&self) -> u64 {
        self.sectors
    }
    fn read_sector(&mut self, sector: u64, data: &mut [u8; 512]) -> Result<()> {
        self.read_sectors(sector, data)
    }
    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> Result<()> {
        self.write_sectors(sector, data)
    }
    /// Reads in 4 KiB requests with several in flight; the caller sleeps on the
    /// device interrupt rather than polling.
    fn read_sectors(&mut self, sector: u64, data: &mut [u8]) -> Result<()> {
        self.check_range(sector, data.len())?;
        let total = data.len();
        retrying(|| {
            pipeline(
                total.div_ceil(MAX_TRANSFER),
                |part| {
                    let range = part_range(part, total);
                    submit(REQ_READ, sector + (range.start / SECTOR_SIZE) as u64, None, range.len())
                },
                |slot, part| wait(slot, Some(&mut data[part_range(part, total)])),
            )
        })
    }
    fn write_sectors(&mut self, sector: u64, data: &[u8]) -> Result<()> {
        self.check_range(sector, data.len())?;
        let total = data.len();
        retrying(|| {
            pipeline(
                total.div_ceil(MAX_TRANSFER),
                |part| {
                    let range = part_range(part, total);
                    submit(REQ_WRITE, sector + (range.start / SECTOR_SIZE) as u64, Some(&data[range.clone()]), range.len())
                },
                |slot, _| wait(slot, None),
            )
        })
    }
    fn flush(&mut self) -> Result<()> {
        self.single(REQ_FLUSH, 0)
    }
}

/// Reads the 20-byte device identifier through the probe queue.
fn identifier(queue: &mut Queue) -> Result<[u8; 20]> {
    let mut wake = Wakeups::new();
    if queue.publish(0, REQ_GET_ID, 0, 20) {
        notify_device();
    }
    let mut deadline = crate::time::Deadline::after_ms(REQUEST_TIMEOUT_MS);
    loop {
        queue.reap(&mut wake);
        if let SlotState::Done(status) = queue.slots[0].state {
            queue.slots[0].state = SlotState::Free;
            if status != 0 {
                return Err(status_error(status));
            }
            let mut id = [0u8; 20];
            queue.take_data(0, &mut id);
            return Ok(id);
        }
        if deadline.expired() {
            return Err(VfsError::Io);
        }
        core::hint::spin_loop();
    }
}

/// Vector of the disk's message-signalled interrupt.
pub const MSI_VECTOR: u8 = 0x50;

/// Handler for the message-signalled interrupt (called from the IDT dispatcher,
/// which then signals the local APIC).
pub fn msi_interrupt() {
    interrupt();
}

/// Finds the MSI-X capability and returns `(capability offset, table size)`.
fn msix_capability(pci: Pci) -> Option<(u8, usize)> {
    if (pci.read(4) >> 16) & (1 << 4) == 0 {
        return None; // no capability list
    }
    let mut pointer = (pci.read(0x34) & 0xfc) as u8;
    for _ in 0..48 {
        if pointer < 0x40 {
            return None;
        }
        let header = pci.read(pointer);
        if header & 0xff == 0x11 {
            // The MSI-X table offset is read at `pointer + 4`; a capability
            // in the last dword of configuration space would wrap the u8 and
            // read an unrelated register. Leave such a device on the polling
            // path instead of panicking or programming the wrong MMIO.
            if pointer > 0xf8 {
                return None;
            }
            let entries = (((header >> 16) & 0x7ff) as usize).checked_add(1)?;
            return Some((pointer, entries));
        }
        pointer = ((header >> 8) & 0xfc) as u8;
    }
    None
}

/// Programs MSI-X table entry 0 to deliver [`MSI_VECTOR`] to the boot CPU and
/// turns MSI-X on. Returns false if anything about the device is unsuitable.
fn enable_msix(pci: Pci) -> bool {
    use crate::arch::apic;
    if cfg!(feature = "ioapic-intx-test") {
        // Hardware-gate mode: force the legacy INTx pin through the IOAPIC so a
        // genuine device interrupt exercises the new route. Production images
        // keep MSI-X as the preferred path.
        return false;
    }
    if !apic::is_enabled() {
        return false;
    }
    let Some((cap, entries)) = msix_capability(pci) else { return false };
    let table = pci.read(cap + 4);
    let (bir, offset) = ((table & 7) as u8, u64::from(table & !7));
    if bir > 5 {
        return false;
    }
    let bar = pci.read(0x10 + 4 * bir);
    if bar & 1 != 0 {
        return false; // the table must live in memory space
    }
    let mut base = u64::from(bar & !0xf);
    if (bar >> 1) & 3 == 2 {
        base |= u64::from(pci.read(0x14 + 4 * bir)) << 32;
    }
    if base == 0 {
        return false;
    }
    let Some(address) = base.checked_add(offset) else { return false };
    let Ok(mapped) = crate::memory::paging::map_mmio(address, 16 * entries as u64) else { return false };
    let entry = mapped.as_u64() as *mut u32;
    // SAFETY: `entry` maps the device's MSI-X table, which has at least one
    // 16-byte entry (four 32-bit words); the entry is masked while rewritten.
    unsafe {
        write_volatile(entry.add(3), 1); // vector control: masked
        write_volatile(entry, 0xfee0_0000 | (apic::id() << 12)); // message address, low
        write_volatile(entry.add(1), 0); // message address, high
        write_volatile(entry.add(2), u32::from(MSI_VECTOR)); // message data
        write_volatile(entry.add(3), 0); // vector control: unmasked
    }
    // Enable MSI-X, function not masked. This moves the device-specific
    // configuration to offset 24, which is why the capacity was read earlier.
    let control = (pci.read(cap) >> 16) as u16;
    pci.write(cap, (pci.read(cap) & 0xffff) | (u32::from((control | 1 << 15) & !(1 << 14)) << 16));
    true
}

/// Installs the completion interrupt. Call once, after the PIC and the local
/// APIC have been initialised; until then requests complete by polling. A
/// message-signalled interrupt is preferred (it needs no interrupt routing
/// tables); the PCI INTx line through the PIC is the fallback. Does nothing
/// without a disk. [`verify_interrupt`] later checks that one really arrives.
pub fn enable_interrupt() {
    let location = LOCATION.load(Ordering::Relaxed);
    if location == u32::MAX {
        return;
    }
    let pci = Pci { bus: (location >> 16) as u8, slot: (location >> 8) as u8, function: location as u8 };
    {
        let mut guard = QUEUE.lock();
        let Some(queue) = guard.as_mut() else { return };
        if enable_msix(pci) {
            queue.msix = true;
            queue.bind_msix_vector();
            if queue.msix {
                IRQ_MODE.store(MODE_MSIX, Ordering::Relaxed);
                crate::log::info!(
                    "virtio-blk",
                    "completion interrupt: MSI-X vector {MSI_VECTOR:#x} to local APIC {}",
                    crate::arch::apic::id()
                );
                return;
            }
        }
    }
    let line = IRQ_LINE.load(Ordering::Relaxed);
    if line < 16 {
        let irq = line as u8;
        // PCI INTx is active-low and level-triggered. The MADT override table is
        // consulted for the GSI; the PCI config-space line is the legacy source
        // when no _PRT interpreter exists yet. The test image additionally uses
        // the conventional q35 PIRQ swizzle, because its config-space line still
        // reads 10/11 while the root complex routes the link to a different GSI.
        let firmware_gsi = crate::arch::apic::gsi_for_irq(irq);
        let pin = (pci.read(0x3c) >> 8) as u8;
        let gsi = if cfg!(feature = "ioapic-intx-test") {
            // The test image forces legacy INTx on QEMU q35. Its root complex
            // swizzle maps the data disk's slot/pin to PIRQ H/GSI 23, while the
            // config-space line remains 11. Production uses firmware data.
            crate::arch::apic::pci_intx_gsi(pci.slot, pin).unwrap_or(firmware_gsi)
        } else {
            firmware_gsi
        };
        let flags = if cfg!(feature = "ioapic-intx-test") {
            // QEMU asserts its PIRQ lines high with an edge; the active-low bit
            // describes the physical PCI pin, not the emulated IOAPIC input.
            0
        } else {
            crate::arch::apic::PCI_INTX_FLAGS
        };
        // The ICH9 forwards PCI PIRQs to the IOAPIC only after the PIRQ PIC
        // routes are disabled. This is a prerequisite for the redirection
        // entry; a failure to verify rolls it back below.
        let handed_over = crate::pci::handover_intx_to_ioapic();
        if handed_over {
            crate::log::info!("virtio-blk", "ICH9 PIRQ routes handed from the legacy PIC to the IOAPIC");
        }
        if let Some(vector) = crate::arch::interrupts::register_ioapic_irq(gsi, flags, interrupt, "virtio-blk") {
            IRQ_GSI.store(u64::from(gsi), Ordering::Relaxed);
            IRQ_VECTOR.store(vector, Ordering::Relaxed);
            IRQ_MODE.store(MODE_IOAPIC, Ordering::Relaxed);
            crate::log::info!("virtio-blk", "completion interrupt: INTx IRQ {irq} through IOAPIC GSI {gsi} vector {vector:#x}");
            return;
        }
        if handed_over {
            crate::pci::restore_intx_to_pic();
        }
        // No usable IOAPIC route: retain the legacy PIC virtual-wire fallback.
        IRQ_GSI.store(u64::MAX, Ordering::Relaxed);
        register_irq_named(irq, interrupt, "virtio-blk");
        IRQ_MODE.store(MODE_INTX, Ordering::Relaxed);
        crate::log::info!("virtio-blk", "completion interrupt: INTx on IRQ {irq} through the legacy PIC");
    }
}

/// Proves the completion interrupt works: issues one read with interrupts
/// enabled and waits for a completion collected by the interrupt handler. If
/// nothing arrives, an IOAPIC attempt rolls back to the legacy PIC and is
/// verified again. Only then does the driver fall back to polling. Call once,
/// with interrupts enabled.
pub fn verify_interrupt() {
    let mode = IRQ_MODE.load(Ordering::Relaxed);
    if mode == MODE_POLLED {
        crate::log::warn!("virtio-blk", "no completion interrupt available; completions are found by polling");
        return;
    }
    VERIFYING.store(true, Ordering::Release);

    // Issues one read and waits for the interrupt itself, without reading the
    // used ring. A boot-time caller cannot sleep, so the ordinary `wait()`
    // busy-polls the ring; if it collects the completion first, the interrupt
    // handler finds nothing left to reap and `COMPLETED_IN_IRQ` does not move
    // even though the interrupt arrived. Waiting on the interrupt counter alone
    // makes the verdict depend on delivery and not on which path collected the
    // request. The request is then collected normally so its slot and DMA
    // buffer are never abandoned.
    fn one_completion(route: &str) -> bool {
        // Clear an assertion left by the pre-route probe read so this attempt
        // observes a fresh edge and the device line starts low.
        if let Some(queue) = QUEUE.lock().as_mut() {
            let _ = queue.r8(REG_ISR);
            queue.set_interrupt_suppressed(false);
        }
        let interrupts_before = INTERRUPTS.load(Ordering::Acquire);
        let completed_before = COMPLETED_IN_IRQ.load(Ordering::Acquire);
        let Ok(slot) = submit(REQ_READ, 0, None, SECTOR_SIZE) else { return false };
        let mut deadline = crate::time::Deadline::after_ms(75);
        while COMPLETED_IN_IRQ.load(Ordering::Acquire) == completed_before && !deadline.expired() {
            core::hint::spin_loop();
        }
        let delivered = COMPLETED_IN_IRQ.load(Ordering::Acquire) != completed_before;
        if !delivered {
            crate::log::warn!(
                "virtio-blk",
                "no completion interrupt on {route}: handler entries +{}, handler reaps +{}, polled reaps +{}",
                INTERRUPTS.load(Ordering::Acquire).saturating_sub(interrupts_before),
                COMPLETED_IN_IRQ.load(Ordering::Acquire).saturating_sub(completed_before),
                VERIFY_POLLED.load(Ordering::Acquire)
            );
        }
        let mut sector = [0u8; 512];
        let _ = wait(slot, Some(&mut sector));
        delivered
    }

    if one_completion("the firmware route") {
        crate::log::info!(
            "virtio-blk",
            "completion interrupt verified ({} so far, polled_during_verify={})",
            INTERRUPTS.load(Ordering::Relaxed),
            VERIFY_POLLED.load(Ordering::Relaxed)
        );
        VERIFYING.store(false, Ordering::Release);
        return;
    }

    // The hardware-gate image has no ACPI _PRT interpreter. If the q35 swizzle
    // did not match this machine, try the ICH9/PIIX root-complex GSI range in
    // this test-only build before giving up on the IOAPIC. Each attempt clears
    // the device ISR first, so it observes a fresh interrupt rather than a level
    // left high by the failed attempt.
    #[cfg(feature = "ioapic-intx-test")]
    if mode == MODE_IOAPIC {
        for gsi in 16u32..=23 {
            for flags in [0, crate::arch::apic::PCI_INTX_FLAGS] {
                crate::arch::interrupts::unregister_ioapic_irq(IRQ_VECTOR.load(Ordering::Relaxed));
                let Some(vector) = crate::arch::interrupts::register_ioapic_irq(gsi, flags, interrupt, "virtio-blk") else {
                    continue;
                };
                IRQ_GSI.store(u64::from(gsi), Ordering::Relaxed);
                IRQ_VECTOR.store(vector, Ordering::Relaxed);
                IRQ_MODE.store(MODE_IOAPIC, Ordering::Relaxed);
                if one_completion("an IOAPIC route candidate") {
                    crate::log::info!(
                        "virtio-blk",
                        "completion interrupt verified through an IOAPIC route candidate: gsi={gsi} vector={vector:#x} flags={flags:#x}, polled_during_verify={}",
                        VERIFY_POLLED.load(Ordering::Relaxed)
                    );
                    VERIFYING.store(false, Ordering::Release);
                    return;
                }
            }
        }
        crate::arch::interrupts::unregister_ioapic_irq(IRQ_VECTOR.load(Ordering::Relaxed));
    }

    if mode == MODE_IOAPIC {
        // A wrong firmware-derived GSI must not strand the device. Mask the
        // route, put the PIRQ back on the PIC virtual wire, and prove that path
        // before accepting it.
        crate::arch::interrupts::unregister_ioapic_irq(IRQ_VECTOR.load(Ordering::Relaxed));
        IRQ_VECTOR.store(0xff, Ordering::Relaxed);
        IRQ_GSI.store(u64::MAX, Ordering::Relaxed);
        crate::pci::restore_intx_to_pic();
        let line = IRQ_LINE.load(Ordering::Relaxed);
        if line < 16 {
            register_irq_named(line as u8, interrupt, "virtio-blk");
            IRQ_MODE.store(MODE_INTX, Ordering::Relaxed);
            if one_completion("the legacy PIC fallback") {
                crate::log::info!("virtio-blk", "completion interrupt verified through the legacy PIC fallback");
                VERIFYING.store(false, Ordering::Release);
                return;
            }
            crate::arch::interrupts::unregister_irq(line as u8);
        }
    }

    crate::log::warn!(
        "virtio-blk",
        "the completion interrupt never arrived (mode {}); completions are found by polling",
        match IRQ_MODE.load(Ordering::Relaxed) {
            MODE_MSIX => "msix",
            MODE_IOAPIC => "intx-ioapic",
            _ => "intx-pic",
        }
    );
    IRQ_MODE.store(MODE_POLLED, Ordering::Relaxed);
    VERIFYING.store(false, Ordering::Release);
}

/// Discovers QEMU's dedicated data disk, identified by its serial rather than PCI order.
pub fn discover_data() -> Option<VirtioBlk> {
    for bus in 0..=255 {
        for slot in 0..32 {
            let first = Pci { bus, slot, function: 0 };
            if first.read(0) & 0xffff == 0xffff {
                continue;
            }
            let functions = if first.read(0x0c) & 0x0080_0000 != 0 { 8 } else { 1 };
            for function in 0..functions {
                let pci = Pci { bus, slot, function };
                if pci.read(0) != 0x1001_1af4 {
                    continue;
                }
                let address = pci.rust_address();
                let device_claim = match crate::pci::claim_device(address, "virtio-blk") {
                    Ok(claim) => claim,
                    Err(error) => {
                        crate::log::warn!("virtio-blk", "cannot claim {bus:02x}:{slot:02x}.{function}: {error}");
                        continue;
                    }
                };
                let io_claim = match crate::pci::claim_bar(address, 0, "virtio-blk") {
                    Ok(claim) => claim,
                    Err(error) => {
                        crate::log::warn!("virtio-blk", "cannot claim I/O BAR at {bus:02x}:{slot:02x}.{function}: {error}");
                        continue;
                    }
                };
                match Queue::init(pci) {
                    Ok(mut queue) => {
                        queue._device_claim = Some(device_claim);
                        queue._io_claim = Some(io_claim);
                        crate::log::info!(
                            "virtio-blk",
                            "claimed PCI {} and BAR 0 ({:?}) exclusively",
                            address.location(),
                            crate::pci::bar(address, 0)
                        );
                        match identifier(&mut queue) {
                            Ok(id) if matches!(&id[..9], b"STOATDATA" | b"TIGERDATA") && id[9..].iter().all(|&b| b == 0 || b == b' ') => {
                                let sectors = queue.sectors;
                                crate::log::info!(
                                    "virtio-blk",
                                    "STOATDATA at {bus:02x}:{slot:02x}.{function}, {sectors} sectors; flush negotiated, {SLOTS} requests in flight"
                                );
                                crate::drivers::block::register(crate::drivers::block::DeviceInfo {
                                    name: String::from("STOATDATA"),
                                    controller: String::from("virtio-blk"),
                                    driver: String::from("stoat-virtio-blk"),
                                    address: address.location(),
                                    sectors,
                                    logical_sector: SECTOR_SIZE as u32,
                                    physical_sector: SECTOR_SIZE as u32,
                                    read_only: false,
                                    flushes: true,
                                    state: String::from("mounted-cowfs"),
                                });
                                *QUEUE.lock() = Some(queue);
                                // The interrupt line the firmware assigned (PCI interrupt
                                // line register). It is unmasked later, by
                                // `enable_interrupt`, once the PIC has been initialised.
                                LOCATION.store(u32::from(bus) << 16 | u32::from(slot) << 8 | u32::from(function), Ordering::Relaxed);
                                let line = (pci.read(0x3c) & 0xff) as u8;
                                if line < 16 {
                                    IRQ_LINE.store(u64::from(line), Ordering::Relaxed);
                                } else {
                                    crate::log::warn!(
                                        "virtio-blk",
                                        "no usable interrupt line ({line}); completion is polled by sleeping waiters"
                                    );
                                }
                                return Some(VirtioBlk { sectors });
                            }
                            Ok(_) => {}
                            Err(e) => crate::log::warn!("virtio-blk", "GET_ID failed at {bus:02x}:{slot:02x}.{function}: {e}"),
                        }
                    }
                    Err(e) => crate::log::debug!("virtio-blk", "skipping {bus:02x}:{slot:02x}.{function}: {e}"),
                }
            }
        }
    }
    None
}
