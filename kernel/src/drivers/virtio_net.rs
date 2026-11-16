//! virtio-net over the legacy PCI I/O transport.
//!
//! The driver owns two split virtqueues: queue 0 receives frames into a fixed
//! pool of DMA buffers and queue 1 transmits from a bounded pool of slots. Frames
//! are copied out of (and into) the DMA arena synchronously, so a network stack
//! never holds a pointer the device could still write. Everything the device can
//! touch is physically contiguous memory obtained from the frame allocator, and
//! the arena is only released after the device acknowledged a reset.
//!
//! This is the legacy transport (device id 0x1000, I/O BAR, queue PFN). The QEMU
//! harness selects it with `disable-modern=on`, which is the mode this driver
//! declares support for; a modern-only device is reported and left alone rather
//! than driven through a transport it does not implement.

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering, fence};

use x86_64::instructions::port::Port;

use crate::arch::interrupts::register_irq;
use crate::drivers::dma::DmaBuffer;

/// Largest Ethernet frame, excluding the FCS.
pub const MAX_FRAME: usize = 1514;
/// Receive buffers posted at once. 64 x 2 KiB = 128 KiB of DMA memory.
const RX_BUFFERS: usize = 64;
const RX_BUFFER_BYTES: usize = 2048;
/// Legacy virtio-net header (no mergeable receive buffers negotiated).
const RX_HEADER: usize = 10;
const TX_HEADER: usize = 10;
/// Transmit frames that may be in flight at once.
const TX_SLOTS: usize = 32;
const RESET_TIMEOUT_MS: u64 = 1_000;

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
const REG_QUEUE_VECTOR: u16 = 22;
const NO_VECTOR: u16 = 0xffff;

/// Virtio-net feature bits this driver negotiates.
const F_MAC: u32 = 1 << 5;
const F_STATUS: u32 = 1 << 16;

const DESC_WRITE: u16 = 2;
const DESC_NEXT: u16 = 1;

/// Vector of the NIC's message-signalled interrupt (the disk uses 0x50).
pub const MSI_VECTOR: u8 = 0x51;

static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
static RX_PENDING: AtomicBool = AtomicBool::new(false);
static RX_FRAMES: AtomicU64 = AtomicU64::new(0);
static TX_FRAMES: AtomicU64 = AtomicU64::new(0);
static RX_BYTES: AtomicU64 = AtomicU64::new(0);
static TX_BYTES: AtomicU64 = AtomicU64::new(0);
static RX_DROPPED: AtomicU64 = AtomicU64::new(0);
static TX_DROPPED: AtomicU64 = AtomicU64::new(0);
static DEVICE_ERRORS: AtomicU64 = AtomicU64::new(0);
static IO_BASE: AtomicU16 = AtomicU16::new(0);
static LOCATION: AtomicU32 = AtomicU32::new(u32::MAX);
static IRQ_LINE: AtomicU64 = AtomicU64::new(u64::MAX);
static IRQ_MODE: AtomicU8 = AtomicU8::new(0);
const MODE_INTX: u8 = 1;
const MODE_MSIX: u8 = 2;

/// A snapshot of the driver's counters for the interface report.
#[derive(Clone, Copy, Debug, Default)]
pub struct NetStats {
    pub rx_frames: u64,
    pub tx_frames: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_dropped: u64,
    pub tx_dropped: u64,
    pub interrupts: u64,
    pub errors: u64,
}

pub fn stats() -> NetStats {
    NetStats {
        rx_frames: RX_FRAMES.load(Ordering::Relaxed),
        tx_frames: TX_FRAMES.load(Ordering::Relaxed),
        rx_bytes: RX_BYTES.load(Ordering::Relaxed),
        tx_bytes: TX_BYTES.load(Ordering::Relaxed),
        rx_dropped: RX_DROPPED.load(Ordering::Relaxed),
        tx_dropped: TX_DROPPED.load(Ordering::Relaxed),
        interrupts: INTERRUPTS.load(Ordering::Relaxed),
        errors: DEVICE_ERRORS.load(Ordering::Relaxed),
    }
}

pub fn interrupt_mode() -> &'static str {
    match IRQ_MODE.load(Ordering::Relaxed) {
        MODE_MSIX => "msix",
        MODE_INTX => "intx",
        _ => "polled",
    }
}

fn align_up(value: usize, align: usize) -> usize {
    value.div_ceil(align) * align
}

#[derive(Clone, Copy)]
struct Pci {
    bus: u8,
    slot: u8,
    function: u8,
}

impl Pci {
    fn address(self, register: u8) -> u32 {
        0x8000_0000 | (self.bus as u32) << 16 | (self.slot as u32) << 11 | (self.function as u32) << 8 | (register as u32 & !3)
    }
    fn read(self, register: u8) -> u32 {
        // SAFETY: CF8/CFC are the standard PCI configuration mechanism; the
        // probe and interrupt setup run on the single boot CPU.
        unsafe {
            Port::<u32>::new(0xcf8).write(self.address(register));
            Port::<u32>::new(0xcfc).read()
        }
    }
    fn write(self, register: u8, value: u32) {
        // SAFETY: same PCI configuration protocol as `read`.
        unsafe {
            Port::<u32>::new(0xcf8).write(self.address(register));
            Port::<u32>::new(0xcfc).write(value);
        }
    }
}

/// Byte offsets of the two queues and the packet buffers inside the arena.
#[derive(Clone, Copy)]
struct Layout {
    rx_used: usize,
    tx_start: usize,
    tx_used: usize,
    rx_data: usize,
    tx_data: usize,
    tx_headers: usize,
    pages: usize,
}

impl Layout {
    fn new(size: usize) -> Self {
        let rx_used = align_up(16 * size + 4 + 2 * size, 4096);
        let tx_start = align_up(rx_used + 4 + 8 * size, 4096);
        let tx_used = tx_start + align_up(16 * size + 4 + 2 * size, 4096);
        let rx_data = align_up(tx_used + 4 + 8 * size, 4096);
        let tx_data = align_up(rx_data + RX_BUFFERS * RX_BUFFER_BYTES, 16);
        let tx_headers = align_up(tx_data + TX_SLOTS * MAX_FRAME, 16);
        let pages = align_up(tx_headers + TX_SLOTS * TX_HEADER, 4096) / 4096;
        Self { rx_used, tx_start, tx_used, rx_data, tx_data, tx_headers, pages }
    }
}

/// The NIC. One instance exists for the lifetime of the kernel network stack.
pub struct VirtioNet {
    io: u16,
    /// Owns the contiguous, legacy-32-bit DMA arena. The guard frees every
    /// frame only after the device has acknowledged a reset; `leak` keeps the
    /// arena alive when ownership cannot be recovered.
    dma: DmaBuffer,
    size: usize,
    layout: Layout,
    mac: [u8; 6],
    link_up: bool,
    has_status: bool,
    rx_last_used: u16,
    rx_available: u16,
    tx_last_used: u16,
    tx_available: u16,
    tx_free: [bool; TX_SLOTS],
    msix: bool,
    dead: bool,
}

impl VirtioNet {
    fn r8(&self, offset: u16) -> u8 {
        // SAFETY: `io` is a validated PCI I/O BAR and the offsets are legacy
        // virtio registers of the matching width.
        unsafe { Port::<u8>::new(self.io + offset).read() }
    }
    fn r16(&self, offset: u16) -> u16 {
        // SAFETY: as for `r8`.
        unsafe { Port::<u16>::new(self.io + offset).read() }
    }
    fn r32(&self, offset: u16) -> u32 {
        // SAFETY: as for `r8`.
        unsafe { Port::<u32>::new(self.io + offset).read() }
    }
    fn w8(&self, offset: u16, value: u8) {
        // SAFETY: as for `r8`; callers use valid status transitions.
        unsafe { Port::<u8>::new(self.io + offset).write(value) }
    }
    fn w16(&self, offset: u16, value: u16) {
        // SAFETY: as for `r8`; queue selection and notification are 16-bit.
        unsafe { Port::<u16>::new(self.io + offset).write(value) }
    }
    fn w32(&self, offset: u16, value: u32) {
        // SAFETY: as for `r8`; features and queue PFN are 32-bit.
        unsafe { Port::<u32>::new(self.io + offset).write(value) }
    }
    fn ptr(&self, offset: usize) -> *mut u8 {
        assert!(offset < self.layout.pages * 4096, "virtio-net offset outside the arena");
        self.dma.ptr(offset)
    }
    fn dma_address(&self, offset: usize) -> u64 {
        self.dma.physical().as_u64() + offset as u64
    }
    fn descriptor(&self, base: usize, index: usize, address: u64, len: u32, flags: u16, next: u16) {
        let offset = base + index * 16;
        // SAFETY: the descriptor table is inside our private arena and only
        // rewritten for a descriptor the device does not currently own.
        unsafe {
            write_volatile(self.ptr(offset).cast::<u64>(), address);
            write_volatile(self.ptr(offset + 8).cast::<u32>(), len);
            write_volatile(self.ptr(offset + 12).cast::<u16>(), flags);
            write_volatile(self.ptr(offset + 14).cast::<u16>(), next);
        }
    }

    pub fn mac(&self) -> [u8; 6] {
        self.mac
    }

    pub fn link_up(&mut self) -> bool {
        if self.has_status {
            // Config: mac[6], status u16. Bit 0 is VIRTIO_NET_S_LINK_UP.
            // Enabling MSI-X shifts the device-specific configuration window
            // by four bytes (the legacy transport has no MSI-X capability),
            // so the status word moves from offset 26 to 30.
            let config = REG_CONFIG + if self.msix { 4 } else { 0 };
            let status = self.r16(config + 6);
            self.link_up = status & 1 != 0;
        }
        self.link_up
    }

    /// Copies one received frame out of the DMA arena and immediately re-posts
    /// its buffer. The closure must not retain the slice.
    pub fn receive_frame<R>(&mut self, consume: impl FnOnce(&[u8]) -> R) -> Option<R> {
        if self.dead {
            return None;
        }
        // SAFETY: the used index is written by the device; the acquire fence
        // below orders it against the used-ring element and the frame bytes.
        let used = unsafe { read_volatile(self.ptr(self.layout.rx_used + 2).cast::<u16>()) };
        if used == self.rx_last_used {
            return None;
        }
        fence(Ordering::Acquire);
        let entry = self.layout.rx_used + 4 + (self.rx_last_used as usize % self.size) * 8;
        // SAFETY: used-ring elements are two aligned u32 fields in our arena.
        let id = unsafe { read_volatile(self.ptr(entry).cast::<u32>()) } as usize;
        // SAFETY: as above; the length is written with the id.
        let written = unsafe { read_volatile(self.ptr(entry + 4).cast::<u32>()) } as usize;
        self.rx_last_used = self.rx_last_used.wrapping_add(1);
        if id >= RX_BUFFERS || !(RX_HEADER..=RX_BUFFER_BYTES).contains(&written) {
            RX_DROPPED.fetch_add(1, Ordering::Relaxed);
            DEVICE_ERRORS.fetch_add(1, Ordering::Relaxed);
            crate::log::warn!("virtio-net", "discarding malformed receive completion id={id} len={written}");
            self.repost(id);
            return None;
        }
        let length = written - RX_HEADER;
        if length > MAX_FRAME {
            RX_DROPPED.fetch_add(1, Ordering::Relaxed);
            self.repost(id);
            return None;
        }
        // SAFETY: buffer `id` belongs to the receive pool and the device has
        // finished writing it; the length was validated above.
        let slice = unsafe { core::slice::from_raw_parts(self.ptr(self.layout.rx_data + id * RX_BUFFER_BYTES + RX_HEADER), length) };
        let result = consume(slice);
        RX_FRAMES.fetch_add(1, Ordering::Relaxed);
        RX_BYTES.fetch_add(length as u64, Ordering::Relaxed);
        self.repost(id);
        Some(result)
    }

    /// Returns buffer `id` to the device's available ring.
    fn repost(&mut self, id: usize) {
        if id >= RX_BUFFERS || self.size == 0 {
            return;
        }
        self.descriptor(0, id, self.dma_address(self.layout.rx_data + id * RX_BUFFER_BYTES), RX_BUFFER_BYTES as u32, DESC_WRITE, 0);
        let slot = self.rx_available as usize % self.size;
        // SAFETY: the available-ring entry and index are aligned fields of the arena.
        unsafe {
            write_volatile(self.ptr(16 * self.size + 4 + slot * 2).cast::<u16>(), id as u16);
        }
        fence(Ordering::Release);
        self.rx_available = self.rx_available.wrapping_add(1);
        // SAFETY: the index is the device-visible publication point.
        unsafe { write_volatile(self.ptr(16 * self.size + 2).cast::<u16>(), self.rx_available) };
        fence(Ordering::SeqCst);
        self.w16(REG_QUEUE_NOTIFY, 0);
    }

    /// Whether a transmit slot is free after collecting completions.
    pub fn has_transmit_space(&mut self) -> bool {
        if self.dead {
            return false;
        }
        self.reap_transmit();
        self.tx_free.iter().any(|free| *free)
    }

    /// Reclaims transmit slots the device has finished with.
    pub fn reap_transmit(&mut self) {
        if self.dead {
            return;
        }
        loop {
            // SAFETY: aligned used-ring field written by the device.
            let used = unsafe { read_volatile(self.ptr(self.layout.tx_used + 2).cast::<u16>()) };
            if used == self.tx_last_used {
                return;
            }
            fence(Ordering::Acquire);
            let entry = self.layout.tx_used + 4 + (self.tx_last_used as usize % self.size) * 8;
            // SAFETY: used-ring element in our arena.
            let id = unsafe { read_volatile(self.ptr(entry).cast::<u32>()) } as usize;
            self.tx_last_used = self.tx_last_used.wrapping_add(1);
            let slot = id / 2;
            if !id.is_multiple_of(2) || slot >= TX_SLOTS {
                DEVICE_ERRORS.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            if self.tx_free[slot] {
                // A pending slot is naturally not free. Seeing an already-free
                // slot here means the device reported the same chain twice.
                TX_DROPPED.fetch_add(1, Ordering::Relaxed);
                DEVICE_ERRORS.fetch_add(1, Ordering::Relaxed);
                crate::log::warn!("virtio-net", "double completion for transmit slot {slot}");
            }
            self.tx_free[slot] = true;
        }
    }

    /// Fills a free transmit slot from `fill` and publishes it. Returns false
    /// when the frame is too large or no slot is free (it is then dropped).
    pub fn transmit_with(&mut self, length: usize, fill: impl FnOnce(&mut [u8])) -> bool {
        if self.dead || length == 0 || length > MAX_FRAME {
            TX_DROPPED.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        self.reap_transmit();
        let Some(slot) = self.tx_free.iter().position(|free| *free) else {
            TX_DROPPED.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        self.tx_free[slot] = false;
        let header = self.layout.tx_headers + slot * TX_HEADER;
        let data = self.layout.tx_data + slot * MAX_FRAME;
        // SAFETY: this slot is reserved for us and has no descriptor in flight;
        // the regions are inside the private arena.
        unsafe {
            core::ptr::write_bytes(self.ptr(header), 0, TX_HEADER);
            let frame = core::slice::from_raw_parts_mut(self.ptr(data), MAX_FRAME);
            fill(&mut frame[..length]);
        }
        if TX_FRAMES.load(Ordering::Relaxed) < 8 {
            crate::log::info!("virtio-net", "tx slot={slot} len={length} head={}", slot * 2);
        }
        let head = slot * 2;
        self.descriptor(self.layout.tx_start, head, self.dma_address(header), TX_HEADER as u32, DESC_NEXT, head as u16 + 1);
        self.descriptor(self.layout.tx_start, head + 1, self.dma_address(data), length as u32, 0, 0);
        let ring = self.layout.tx_start + 16 * self.size + 4 + (self.tx_available as usize % self.size) * 2;
        // SAFETY: available-ring entry in our arena.
        unsafe { write_volatile(self.ptr(ring).cast::<u16>(), head as u16) };
        fence(Ordering::Release);
        self.tx_available = self.tx_available.wrapping_add(1);
        // SAFETY: the available index is the publication point for the device.
        unsafe { write_volatile(self.ptr(self.layout.tx_start + 16 * self.size + 2).cast::<u16>(), self.tx_available) };
        fence(Ordering::SeqCst);
        self.w16(REG_QUEUE_NOTIFY, 1);
        TX_FRAMES.fetch_add(1, Ordering::Relaxed);
        TX_BYTES.fetch_add(length as u64, Ordering::Relaxed);
        true
    }

    fn handshake(&mut self, pci: Pci) -> Result<(), &'static str> {
        self.w8(REG_STATUS, 0);
        let mut deadline = crate::time::Deadline::after_ms(RESET_TIMEOUT_MS);
        while self.r8(REG_STATUS) != 0 {
            if deadline.expired() {
                return Err("device did not reset");
            }
            core::hint::spin_loop();
        }
        self.rx_last_used = 0;
        self.tx_last_used = 0;
        self.rx_available = 0;
        self.tx_available = 0;
        self.tx_free = [true; TX_SLOTS];
        self.w8(REG_STATUS, 1); // ACKNOWLEDGE
        self.w8(REG_STATUS, 3); // DRIVER
        let features = self.r32(REG_DEVICE_FEATURES);
        if features & F_MAC == 0 {
            return Err("device has no MAC address feature");
        }
        self.has_status = features & F_STATUS != 0;
        // Negotiate only the MAC and, when available, link status. Notably
        // mergeable receive buffers are not negotiated, so the legacy 10-byte
        // header applies to every frame.
        self.w32(REG_GUEST_FEATURES, features & (F_MAC | F_STATUS));

        self.w16(REG_QUEUE_SELECT, 0);
        if usize::from(self.r16(REG_QUEUE_SIZE)) != self.size || self.r32(REG_QUEUE_PFN) != 0 {
            return Err("receive queue size changed");
        }
        // The legacy PFN register holds a 32-bit page-frame number. Shift the
        // full physical address before narrowing; narrowing first turns a
        // 4 GiB-aligned arena into PFN 0 and programs the device to DMA into
        // unrelated low memory. `DmaBuffer::allocate_legacy` already rejects
        // any arena whose end crosses the 4 GiB legacy boundary.
        let rx_pfn = self.dma.physical().as_u64() >> 12;
        let tx_pfn = self.dma_address(self.layout.tx_start) >> 12;
        if rx_pfn > u64::from(u32::MAX) || tx_pfn > u64::from(u32::MAX) {
            return Err("NIC DMA arena is outside the legacy PFN range");
        }
        self.w32(REG_QUEUE_PFN, rx_pfn as u32);
        self.w16(REG_QUEUE_SELECT, 1);
        if usize::from(self.r16(REG_QUEUE_SIZE)) != self.size || self.r32(REG_QUEUE_PFN) != 0 {
            return Err("transmit queue size changed");
        }
        self.w32(REG_QUEUE_PFN, tx_pfn as u32);

        // Publish the receive buffers before the device is started.
        for id in 0..RX_BUFFERS {
            self.descriptor(0, id, self.dma_address(self.layout.rx_data + id * RX_BUFFER_BYTES), RX_BUFFER_BYTES as u32, DESC_WRITE, 0);
            let slot = id % self.size;
            // SAFETY: available-ring entry in our arena.
            unsafe { write_volatile(self.ptr(16 * self.size + 4 + slot * 2).cast::<u16>(), id as u16) };
            self.rx_available = self.rx_available.wrapping_add(1);
        }
        fence(Ordering::SeqCst);
        // SAFETY: the receive index is published once, before DRIVER_OK.
        unsafe { write_volatile(self.ptr(16 * self.size + 2).cast::<u16>(), self.rx_available) };
        fence(Ordering::SeqCst);

        self.w8(REG_STATUS, 7); // DRIVER_OK
        self.w16(REG_QUEUE_NOTIFY, 0);
        if self.msix {
            self.bind_msix_vector();
        }
        let _ = pci;
        Ok(())
    }

    fn bind_msix_vector(&mut self) {
        self.w16(REG_QUEUE_SELECT, 0);
        self.w16(REG_QUEUE_VECTOR, 0);
        if self.r16(REG_QUEUE_VECTOR) != 0 {
            self.w16(REG_QUEUE_VECTOR, NO_VECTOR);
            self.msix = false;
            return;
        }
        self.w16(REG_QUEUE_SELECT, 1);
        self.w16(REG_QUEUE_VECTOR, 1);
        if self.r16(REG_QUEUE_VECTOR) != 1 {
            self.w16(REG_QUEUE_VECTOR, NO_VECTOR);
            self.msix = false;
        }
    }

    fn init(pci: Pci) -> Result<Self, &'static str> {
        let bar = pci.read(0x10);
        if bar & 1 == 0 || bar & !3 > 0xffc0 {
            return Err("legacy virtio-net needs an I/O BAR");
        }
        let io = (bar & !3) as u16;
        // Enable I/O space and bus mastering; make sure legacy INTx is not
        // disabled by firmware.
        pci.write(4, ((pci.read(4) & 0xffff) | 5) & !(1 << 10));
        // SAFETY: `io` was validated above; selecting queue 0 and reading its
        // size are side-effect free.
        let size = unsafe {
            Port::<u16>::new(io + REG_QUEUE_SELECT).write(0);
            usize::from(Port::<u16>::new(io + REG_QUEUE_SIZE).read())
        };
        if !(RX_BUFFERS..=1024).contains(&size) || !size.is_power_of_two() {
            return Err("unsupported virtqueue size");
        }
        let layout = Layout::new(size);
        // A legacy virtio function uses a 32-bit PFN; allocate with the same
        // checked ownership guard as the other DMA drivers so an arena that
        // crosses 4 GiB is refused rather than truncated or aliased.
        let dma = DmaBuffer::allocate_legacy(layout.pages, 1).ok_or("no legacy-32-bit DMA arena for the NIC")?;
        let mut device = Self {
            io,
            dma,
            size,
            layout,
            mac: [0; 6],
            link_up: true,
            has_status: false,
            rx_last_used: 0,
            rx_available: 0,
            tx_last_used: 0,
            tx_available: 0,
            tx_free: [true; TX_SLOTS],
            msix: false,
            dead: false,
        };
        // The allocator hands back whatever was in the frames. A stale used
        // index would look like a completed receive; reset the device and clear
        // every ring before publishing a single buffer.
        // SAFETY: the arena belongs to this device and is not shared yet.
        unsafe { core::ptr::write_bytes(device.ptr(0), 0, layout.pages * 4096) };
        device.handshake(pci)?;
        // MAC is the first six bytes of the device configuration. It is read
        // with MSI-X still disabled, so the legacy offset 20 applies.
        let mut mac = [0u8; 6];
        for (index, byte) in mac.iter_mut().enumerate() {
            *byte = device.r8(REG_CONFIG + index as u16);
        }
        device.mac = mac;
        if device.mac == [0; 6] || device.mac[0] & 1 != 0 {
            device.dead = true;
            return Err("device reported an unusable MAC address");
        }
        let _ = device.link_up();
        IO_BASE.store(io, Ordering::Relaxed);
        LOCATION.store(u32::from(pci.bus) << 16 | u32::from(pci.slot) << 8 | u32::from(pci.function), Ordering::Relaxed);
        let line = (pci.read(0x3c) & 0xff) as u8;
        if line < 16 {
            IRQ_LINE.store(u64::from(line), Ordering::Relaxed);
        }
        crate::log::info!(
            "virtio-net",
            "legacy device at {:02x}:{:02x}.{}, MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}, queue size {}, link {}",
            pci.bus,
            pci.slot,
            pci.function,
            device.mac[0],
            device.mac[1],
            device.mac[2],
            device.mac[3],
            device.mac[4],
            device.mac[5],
            size,
            if device.link_up { "up" } else { "down" }
        );
        Ok(device)
    }
}

impl Drop for VirtioNet {
    fn drop(&mut self) {
        self.w8(REG_STATUS, 0);
        let mut deadline = crate::time::Deadline::after_ms(RESET_TIMEOUT_MS);
        while self.r8(REG_STATUS) != 0 && !deadline.expired() {
            core::hint::spin_loop();
        }
        if self.r8(REG_STATUS) != 0 {
            crate::log::error!("virtio-net", "reset timeout; leaking the DMA arena");
            self.dma.leak();
            return;
        }
        IO_BASE.store(0, Ordering::Relaxed);
    }
}

/// Finds the first legacy virtio-net device.
pub fn discover() -> Option<VirtioNet> {
    for bus in 0..=255u8 {
        for slot in 0..32u8 {
            let first = Pci { bus, slot, function: 0 };
            if first.read(0) & 0xffff == 0xffff {
                continue;
            }
            let functions = if first.read(0x0c) & 0x0080_0000 != 0 { 8 } else { 1 };
            for function in 0..functions {
                let pci = Pci { bus, slot, function };
                let id = pci.read(0);
                if id != 0x1000_1af4 {
                    if id == 0x1041_1af4 {
                        crate::log::warn!(
                            "virtio-net",
                            "found a modern-only device at {bus:02x}:{slot:02x}.{function}; this driver implements the legacy transport, configure the harness with disable-modern=on"
                        );
                    }
                    continue;
                }
                match VirtioNet::init(pci) {
                    Ok(device) => return Some(device),
                    Err(error) => crate::log::error!("virtio-net", "cannot initialise {bus:02x}:{slot:02x}.{function}: {error}"),
                }
            }
        }
    }
    None
}

fn msix_capability(pci: Pci) -> Option<(u8, usize)> {
    if (pci.read(4) >> 16) & (1 << 4) == 0 {
        return None;
    }
    let mut pointer = (pci.read(0x34) & 0xfc) as u8;
    for _ in 0..48 {
        if pointer < 0x40 {
            return None;
        }
        let header = pci.read(pointer);
        if header & 0xff == 0x11 {
            // The table offset is read at `pointer + 4` and the table size at
            // `pointer + 8`-ish; reject a capability too close to the end of
            // the 256-byte configuration space instead of wrapping the u8 and
            // reading an unrelated register.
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

fn enable_msix(pci: Pci) -> bool {
    use crate::arch::apic;
    if !apic::is_enabled() {
        return false;
    }
    let Some((cap, entries)) = msix_capability(pci) else { return false };
    // Two vectors (receive and transmit) are programmed below. A device that
    // declares a smaller table would have the second entry written past the end
    // of its MSI-X table, so it is left on the INTx path instead.
    if entries < 2 {
        return false;
    }
    let table = pci.read(cap + 4);
    let (bir, offset) = ((table & 7) as u8, u64::from(table & !7));
    if bir > 5 {
        return false;
    }
    let bar = pci.read(0x10 + 4 * bir);
    if bar & 1 != 0 {
        return false;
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
    // SAFETY: `entry` maps the device's MSI-X table (at least two 16-byte
    // entries); each entry is masked while it is rewritten.
    unsafe {
        write_volatile(entry.add(3), 1);
        write_volatile(entry, 0xfee0_0000 | (apic::id() << 12));
        write_volatile(entry.add(1), 0);
        write_volatile(entry.add(2), u32::from(MSI_VECTOR));
        write_volatile(entry.add(3), 0);
        write_volatile(entry.add(4 + 3), 1);
        write_volatile(entry.add(4), 0xfee0_0000 | (apic::id() << 12));
        write_volatile(entry.add(4 + 1), 0);
        write_volatile(entry.add(4 + 2), u32::from(MSI_VECTOR));
        write_volatile(entry.add(4 + 3), 0);
    }
    let control = (pci.read(cap) >> 16) as u16;
    pci.write(cap, (pci.read(cap) & 0xffff) | (u32::from((control | 1 << 15) & !(1 << 14)) << 16));
    true
}

fn interrupt() {
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    // Packet arrival timing feeds the entropy accumulator (lock-free: this is
    // interrupt context and must not touch the generator's lock).
    crate::random::stir(crate::time::tsc_now());
    RX_PENDING.store(true, Ordering::Release);
    let io = IO_BASE.load(Ordering::Relaxed);
    if io != 0 {
        // SAFETY: `io` was validated as the device's I/O BAR; reading ISR
        // acknowledges the interrupt.
        unsafe { Port::<u8>::new(io + REG_ISR).read() };
    }
}

/// Installs the receive interrupt. Call after the PIC and local APIC are ready.
pub fn enable_interrupt(device: &mut VirtioNet) {
    let location = LOCATION.load(Ordering::Relaxed);
    if location == u32::MAX {
        return;
    }
    let pci = Pci { bus: (location >> 16) as u8, slot: (location >> 8) as u8, function: location as u8 };
    if enable_msix(pci) {
        device.msix = true;
        device.bind_msix_vector();
        if device.msix {
            IRQ_MODE.store(MODE_MSIX, Ordering::Relaxed);
            crate::log::info!("virtio-net", "receive interrupt: MSI-X vector {MSI_VECTOR:#x} to local APIC {}", crate::arch::apic::id());
            return;
        }
    }
    let line = IRQ_LINE.load(Ordering::Relaxed);
    if line < 16 {
        register_irq(line as u8, interrupt);
        IRQ_MODE.store(MODE_INTX, Ordering::Relaxed);
        crate::log::info!("virtio-net", "receive interrupt: INTx on IRQ {line}");
    } else {
        crate::log::warn!("virtio-net", "no interrupt line; frames are collected by polling");
    }
}

/// Handler called from the IDT dispatcher for [`MSI_VECTOR`].
pub fn msi_interrupt() {
    interrupt();
}
