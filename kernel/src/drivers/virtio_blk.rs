//! Legacy virtio 0.9 PCI block transport (QEMU transitional virtio-blk).
//!
//! A single synchronous request uses a private physically contiguous DMA arena.
//! Polling is bounded; timeout poisons the device and retains DMA allocations.
//! Only the disk whose GET_ID equals TIGERDATA is returned to the filesystem.

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU64, Ordering, fence};

use tiger_vfs::snapshot::{BlockDevice, SECTOR_SIZE};
use tiger_vfs::{Result, VfsError};
use x86_64::PhysAddr;
use x86_64::instructions::port::Port;
use x86_64::structures::paging::PhysFrame;

use crate::memory::{frames, phys_to_virt};

const DMA_PAGES: usize = 5;
/// Hang bound for one request, not an expected latency: a host flush of a large
/// image can take hundreds of milliseconds, and the wait runs with interrupts
/// masked, so the bound is wall-clock time rather than an iteration count.
const REQUEST_TIMEOUT_MS: u64 = 10_000;
const RESET_TIMEOUT_MS: u64 = 1_000;

static REQUESTS: AtomicU64 = AtomicU64::new(0);
static TOTAL_MICROS: AtomicU64 = AtomicU64::new(0);
static SLOWEST_MICROS: AtomicU64 = AtomicU64::new(0);

/// Request counters for `/sys/storage` (all zero when the TSC is uncalibrated
/// apart from the request count).
pub fn io_stats_text() -> alloc::string::String {
    let requests = REQUESTS.load(Ordering::Relaxed);
    let total = TOTAL_MICROS.load(Ordering::Relaxed);
    alloc::format!(
        "io_requests={requests}\nio_total_us={total}\nio_mean_us={}\nio_slowest_us={}\n",
        total.checked_div(requests).unwrap_or(0),
        SLOWEST_MICROS.load(Ordering::Relaxed)
    )
}
const F_RO: u32 = 1 << 5;
const F_FLUSH: u32 = 1 << 9;
const MAX_TRANSFER: usize = 4096;
const DATA_OFFSET: usize = 512;
const STATUS_OFFSET: usize = DATA_OFFSET + MAX_TRANSFER;

#[derive(Clone, Copy)]
struct Pci {
    bus: u8,
    slot: u8,
    function: u8,
}

impl Pci {
    fn read(self, register: u8) -> u32 {
        let address =
            0x8000_0000 | (self.bus as u32) << 16 | (self.slot as u32) << 11 | (self.function as u32) << 8 | (register as u32 & !3);
        // SAFETY: CF8/CFC are the standard PCI configuration mechanism. All
        // calls run on the single boot CPU with interrupts masked by the VFS.
        unsafe {
            Port::<u32>::new(0xcf8).write(address);
            Port::<u32>::new(0xcfc).read()
        }
    }
    fn write(self, register: u8, value: u32) {
        let address =
            0x8000_0000 | (self.bus as u32) << 16 | (self.slot as u32) << 11 | (self.function as u32) << 8 | (register as u32 & !3);
        // SAFETY: same PCI configuration protocol as read().
        unsafe {
            Port::<u32>::new(0xcf8).write(address);
            Port::<u32>::new(0xcfc).write(value);
        }
    }
}

pub struct VirtioBlk {
    io: u16,
    dma: PhysFrame,
    queue_size: usize,
    used_offset: usize,
    scratch_offset: usize,
    available: u16,
    used: u16,
    sectors: u64,
    poisoned: bool,
}

impl VirtioBlk {
    fn r8(&self, offset: u16) -> u8 {
        // SAFETY: io is a validated PCI I/O BAR and these offsets are legacy virtio registers.
        unsafe { Port::<u8>::new(self.io + offset).read() }
    }
    fn r16(&self, offset: u16) -> u16 {
        // SAFETY: as for r8; register width matches the legacy specification.
        unsafe { Port::<u16>::new(self.io + offset).read() }
    }
    fn r32(&self, offset: u16) -> u32 {
        // SAFETY: as for r8; register width matches the legacy specification.
        unsafe { Port::<u32>::new(self.io + offset).read() }
    }
    fn w8(&self, offset: u16, value: u8) {
        // SAFETY: as for r8; caller supplies a valid status transition.
        unsafe {
            Port::<u8>::new(self.io + offset).write(value);
        }
    }
    fn w16(&self, offset: u16, value: u16) {
        // SAFETY: as for r8; queue selection/notification has 16-bit width.
        unsafe {
            Port::<u16>::new(self.io + offset).write(value);
        }
    }
    fn w32(&self, offset: u16, value: u32) {
        // SAFETY: as for r8; guest features and queue PFN are 32-bit registers.
        unsafe {
            Port::<u32>::new(self.io + offset).write(value);
        }
    }
    fn ptr(&self, offset: usize) -> *mut u8 {
        assert!(offset < DMA_PAGES * 4096);
        phys_to_virt(self.dma.start_address() + offset as u64).as_mut_ptr()
    }

    fn init(pci: Pci) -> Result<Self> {
        let bar = pci.read(0x10);
        if bar & 1 == 0 || bar & !3 > 0xffc0 {
            return Err(VfsError::Unsupported);
        }
        let io = (bar & !3) as u16;
        // Enable I/O-space decoding and DMA bus mastering, preserving command
        // bits but writing zero to the status register's write-one-to-clear half.
        pci.write(4, (pci.read(4) & 0xffff) | 5);
        let dma = frames::alloc_contiguous(DMA_PAGES, 1).ok_or(VfsError::NoSpace)?;
        // SAFETY: the newly allocated contiguous frames are exclusively owned.
        unsafe {
            core::ptr::write_bytes(phys_to_virt(dma.start_address()).as_mut_ptr::<u8>(), 0, DMA_PAGES * 4096);
        }
        let mut d = Self { io, dma, queue_size: 0, used_offset: 0, scratch_offset: 0, available: 0, used: 0, sectors: 0, poisoned: false };
        d.w8(18, 0);
        if d.r8(18) != 0 {
            return Err(VfsError::Io);
        }
        d.w8(18, 1); // ACKNOWLEDGE
        d.w8(18, 3); // DRIVER
        let features = d.r32(0);
        if features & F_RO != 0 || features & F_FLUSH == 0 {
            return Err(VfsError::Unsupported);
        }
        d.w32(4, F_FLUSH);
        d.w16(14, 0);
        let size = d.r16(12) as usize;
        if !(3..=256).contains(&size) || !size.is_power_of_two() || d.r32(8) != 0 {
            return Err(VfsError::Unsupported);
        }
        d.queue_size = size;
        d.used_offset = (16 * size + 6 + 2 * size).div_ceil(4096) * 4096;
        d.scratch_offset = (d.used_offset + 6 + 8 * size).div_ceil(4096) * 4096;
        if d.scratch_offset + STATUS_OFFSET + 1 > DMA_PAGES * 4096 || dma.start_address().as_u64() >> 12 > u32::MAX as u64 {
            return Err(VfsError::Unsupported);
        }
        // VRING_AVAIL_F_NO_INTERRUPT: requests are polled synchronously and
        // require no IRQ handler (important while booting before PIC setup).
        // SAFETY: available.flags is an aligned u16 inside our private arena.
        unsafe {
            write_volatile(d.ptr(size * 16).cast::<u16>(), 1);
        }
        d.w32(8, (dma.start_address().as_u64() >> 12) as u32);
        // Capacity is a little-endian 64-bit device-specific field. No config
        // MSI-X vector is enabled, so legacy device config starts at offset 20.
        d.sectors = d.r32(20) as u64 | (d.r32(24) as u64) << 32;
        d.w8(18, 7); // DRIVER_OK (legacy transport has no FEATURES_OK)
        if d.sectors == 0 {
            return Err(VfsError::Io);
        }
        Ok(d)
    }

    fn descriptor(&self, index: usize, address: u64, len: u32, flags: u16, next: u16) {
        let offset = index * 16;
        // SAFETY: three descriptors lie in our exclusive queue arena; the
        // driver modifies them only after the preceding request completed.
        unsafe {
            write_volatile(self.ptr(offset).cast::<u64>(), address);
            write_volatile(self.ptr(offset + 8).cast::<u32>(), len);
            write_volatile(self.ptr(offset + 12).cast::<u16>(), flags);
            write_volatile(self.ptr(offset + 14).cast::<u16>(), next);
        }
    }

    fn request(&mut self, kind: u32, sector: u64, write_data: Option<&[u8]>, read_len: usize) -> Result<()> {
        if self.poisoned {
            return Err(VfsError::Io);
        }
        let base = self.dma.start_address().as_u64() + self.scratch_offset as u64;
        let has_data = kind != 4;
        let length = match kind {
            0 => read_len,
            1 => write_data.map_or(0, <[u8]>::len),
            4 => 0,
            8 => 20,
            _ => return Err(VfsError::Unsupported),
        };
        if length > MAX_TRANSFER
            || (kind == 8 && read_len != 20)
            || ((kind == 0 || kind == 1)
                && (length == 0
                    || !length.is_multiple_of(SECTOR_SIZE)
                    || sector.checked_add((length / SECTOR_SIZE) as u64).is_none_or(|end| end > self.sectors)))
        {
            return Err(VfsError::Io);
        }
        // SAFETY: scratch area lies outside descriptor/avail/used rings and is
        // exclusively ours while there is no outstanding request.
        unsafe {
            write_volatile(self.ptr(self.scratch_offset).cast::<u32>(), kind);
            write_volatile(self.ptr(self.scratch_offset + 4).cast::<u32>(), 0);
            write_volatile(self.ptr(self.scratch_offset + 8).cast::<u64>(), sector);
            write_volatile(self.ptr(self.scratch_offset + STATUS_OFFSET), 0xff);
            if let Some(bytes) = write_data {
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), self.ptr(self.scratch_offset + DATA_OFFSET), length);
            }
        }
        self.descriptor(0, base, 16, 1, if has_data { 1 } else { 2 });
        if has_data {
            self.descriptor(1, base + DATA_OFFSET as u64, length as u32, 1 | if kind == 1 { 0 } else { 2 }, 2);
        }
        self.descriptor(2, base + STATUS_OFFSET as u64, 1, 2, 0);
        let avail_offset = self.queue_size * 16;
        // SAFETY: available-ring slot/idx are aligned u16 values in our DMA arena.
        unsafe {
            write_volatile(self.ptr(avail_offset + 4 + (self.available as usize % self.queue_size) * 2).cast::<u16>(), 0);
        }
        fence(Ordering::SeqCst);
        self.available = self.available.wrapping_add(1);
        // SAFETY: release publication makes all descriptors visible first.
        unsafe {
            write_volatile(self.ptr(avail_offset + 2).cast::<u16>(), self.available);
        }
        fence(Ordering::SeqCst);
        let started = crate::time::tsc_now();
        self.w16(16, 0);
        let mut completed = false;
        let mut deadline = crate::time::Deadline::after_ms(REQUEST_TIMEOUT_MS);
        while !deadline.expired() {
            // SAFETY: device owns used.idx, which is aligned and volatile.
            let used = unsafe { read_volatile(self.ptr(self.used_offset + 2).cast::<u16>()) };
            if used != self.used {
                if used != self.used.wrapping_add(1) {
                    self.poisoned = true;
                    return Err(VfsError::Io);
                }
                completed = true;
                break;
            }
            core::hint::spin_loop();
        }
        let micros = crate::time::tsc_micros_since(started);
        REQUESTS.fetch_add(1, Ordering::Relaxed);
        TOTAL_MICROS.fetch_add(micros, Ordering::Relaxed);
        SLOWEST_MICROS.fetch_max(micros, Ordering::Relaxed);
        if !completed {
            self.poisoned = true;
            self.w8(18, self.r8(18) | 128);
            crate::log::error!(
                "virtio-blk",
                "no completion after {REQUEST_TIMEOUT_MS} ms (kind {kind}, sector {sector}); device poisoned, DMA arena retained"
            );
            return Err(VfsError::Io);
        }
        fence(Ordering::SeqCst);
        let used_slot = self.used_offset + 4 + (self.used as usize % self.queue_size) * 8;
        // SAFETY: completion publication means the used element and status
        // byte were written by the device before idx was advanced.
        let (id, status) =
            unsafe { (read_volatile(self.ptr(used_slot).cast::<u32>()), read_volatile(self.ptr(self.scratch_offset + STATUS_OFFSET))) };
        self.used = self.used.wrapping_add(1);
        let _ = self.r8(19); // acknowledge level IRQ without registering a handler
        if id != 0 {
            self.poisoned = true;
            return Err(VfsError::Io);
        }
        match status {
            0 => Ok(()),
            2 => Err(VfsError::Unsupported),
            _ => Err(VfsError::Io),
        }
    }

    fn identifier(&mut self) -> Result<[u8; 20]> {
        self.request(8, 0, None, 20)?;
        let mut out = [0; 20];
        // SAFETY: successful request completion relinquished the data buffer.
        unsafe {
            core::ptr::copy_nonoverlapping(self.ptr(self.scratch_offset + DATA_OFFSET), out.as_mut_ptr(), 20);
        }
        Ok(out)
    }
}

impl Drop for VirtioBlk {
    fn drop(&mut self) {
        self.w8(18, 0);
        // A reset acknowledgement ends device ownership. If it never arrives,
        // deliberately leak the arena rather than allowing DMA use-after-free.
        let mut deadline = crate::time::Deadline::after_ms(RESET_TIMEOUT_MS);
        while !deadline.expired() {
            if self.r8(18) == 0 {
                for page in 0..DMA_PAGES {
                    let frame = PhysFrame::containing_address(PhysAddr::new(self.dma.start_address().as_u64() + page as u64 * 4096));
                    // SAFETY: acknowledged reset means no device can use these
                    // private frames; the driver has no remaining requests.
                    unsafe {
                        frames::free(frame);
                    }
                }
                return;
            }
            core::hint::spin_loop();
        }
        crate::log::error!("virtio-blk", "reset timeout; leaking DMA arena safely");
    }
}

impl BlockDevice for VirtioBlk {
    fn sector_count(&self) -> u64 {
        self.sectors
    }
    fn read_sector(&mut self, sector: u64, data: &mut [u8; 512]) -> Result<()> {
        if sector >= self.sectors {
            return Err(VfsError::Io);
        }
        self.request(0, sector, None, 512)?;
        // SAFETY: request completion returned DMA ownership to the driver.
        unsafe {
            core::ptr::copy_nonoverlapping(self.ptr(self.scratch_offset + DATA_OFFSET), data.as_mut_ptr(), 512);
        }
        Ok(())
    }
    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> Result<()> {
        if sector >= self.sectors {
            return Err(VfsError::Io);
        }
        self.request(1, sector, Some(data), 0)
    }
    fn read_sectors(&mut self, sector: u64, data: &mut [u8]) -> Result<()> {
        if !data.len().is_multiple_of(SECTOR_SIZE)
            || sector.checked_add((data.len() / SECTOR_SIZE) as u64).is_none_or(|end| end > self.sectors)
        {
            return Err(VfsError::Io);
        }
        for (i, part) in data.chunks_mut(MAX_TRANSFER).enumerate() {
            self.request(0, sector + (i * MAX_TRANSFER / SECTOR_SIZE) as u64, None, part.len())?;
            // SAFETY: completed request relinquished the bounded DMA payload.
            unsafe {
                core::ptr::copy_nonoverlapping(self.ptr(self.scratch_offset + DATA_OFFSET), part.as_mut_ptr(), part.len());
            }
        }
        Ok(())
    }
    fn write_sectors(&mut self, sector: u64, data: &[u8]) -> Result<()> {
        if !data.len().is_multiple_of(SECTOR_SIZE)
            || sector.checked_add((data.len() / SECTOR_SIZE) as u64).is_none_or(|end| end > self.sectors)
        {
            return Err(VfsError::Io);
        }
        for (i, part) in data.chunks(MAX_TRANSFER).enumerate() {
            self.request(1, sector + (i * MAX_TRANSFER / SECTOR_SIZE) as u64, Some(part), 0)?;
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        self.request(4, 0, None, 0)
    }
}

/// Discover QEMU's dedicated data disk, identified independently of PCI order.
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
                match VirtioBlk::init(pci) {
                    Ok(mut disk) => match disk.identifier() {
                        Ok(id) if id.starts_with(b"TIGERDATA") && id[9..].iter().all(|&b| b == 0 || b == b' ') => {
                            crate::log::info!(
                                "virtio-blk",
                                "TIGERDATA at {bus:02x}:{slot:02x}.{function}, {} sectors; flush negotiated",
                                disk.sectors
                            );
                            return Some(disk);
                        }
                        Ok(_) => {}
                        Err(e) => crate::log::warn!("virtio-blk", "GET_ID failed at {bus:02x}:{slot:02x}.{function}: {e}"),
                    },
                    Err(e) => crate::log::debug!("virtio-blk", "skipping {bus:02x}:{slot:02x}.{function}: {e}"),
                }
            }
        }
    }
    None
}
