//! Bounded read-only NVMe driver.
//!
//! The driver performs the real controller enable sequence, owns an admin
//! submission/completion queue and an I/O submission/completion queue, creates
//! the I/O queues through admin commands, identifies controller and namespace,
//! and issues READ commands with a PRP1 data buffer.
//!
//! Completion is polled with a controller-timeout-derived deadline. Interrupts,
//! multiple namespaces, scatter/gather PRP lists, writes, flush, format and
//! firmware operations are not implemented or claimed. Queue memory is
//! contiguous, page-aligned and below 4 GiB, matching the existing legacy DMA
//! ownership model.

use alloc::format;
use alloc::string::String;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU64, Ordering};

use tiger_vfs::snapshot::{BlockDevice, SECTOR_SIZE};
use tiger_vfs::{Result, VfsError};
use x86_64::instructions::port::Port;

use crate::drivers::block::{self, DeviceInfo};
use crate::drivers::bounds;
use crate::drivers::dma::DmaBuffer;
use crate::pci::{self, Bar, Claim as PciClaim};
use crate::sync::SpinLock;

const BAR_BYTES: u64 = 0x4000;
const REG_CAP: u64 = 0x00;
const REG_VS: u64 = 0x08;
const REG_CC: u64 = 0x14;
const REG_CSTS: u64 = 0x1c;
const REG_AQA: u64 = 0x24;
const REG_ASQ: u64 = 0x28;
const REG_ACQ: u64 = 0x30;
const DOORBELL_BASE: u64 = 0x1000;

const CC_EN: u32 = 1;
const CC_IOSQES: u32 = 6 << 16; // 64-byte submission entries
const CC_IOCQES: u32 = 4 << 20; // 16-byte completion entries
const CSTS_RDY: u32 = 1;
const CSTS_CFS: u32 = 1 << 1;

const ADMIN_QID: u16 = 0;
const IO_QID: u16 = 1;
const QSIZE: u16 = 4;
const MAX_CHUNK_SECTORS: usize = 8;

const DMA_ADMIN_SQ: usize = 0x0000;
const DMA_ADMIN_CQ: usize = 0x1000;
const DMA_IO_SQ: usize = 0x2000;
const DMA_IO_CQ: usize = 0x3000;
const DMA_IDENTIFY: usize = 0x4000;
const DMA_DATA: usize = 0x5000;
const DMA_PAGES: usize = 8;

const ADMIN_IDENTIFY: u8 = 0x06;
const ADMIN_CREATE_IO_CQ: u8 = 0x05;
const ADMIN_CREATE_IO_SQ: u8 = 0x01;
const IO_READ: u8 = 0x02;

static COMMANDS: AtomicU64 = AtomicU64::new(0);
static TIMEOUTS: AtomicU64 = AtomicU64::new(0);
static DRIVE: SpinLock<Option<NvmeDisk>> = SpinLock::new("nvme-drive", None);

fn cfg_read32(bus: u8, slot: u8, function: u8, offset: u8) -> u32 {
    let address = 0x8000_0000 | (u32::from(bus) << 16) | (u32::from(slot) << 11) | (u32::from(function) << 8) | u32::from(offset & !3);
    // SAFETY: CF8/CFC are the architectural PCI configuration mechanism; the
    // device has already been discovered and is exclusively claimed.
    unsafe {
        Port::<u32>::new(0xcf8).write(address);
        Port::<u32>::new(0xcfc).read()
    }
}

fn cfg_write32(bus: u8, slot: u8, function: u8, offset: u8, value: u32) {
    let address = 0x8000_0000 | (u32::from(bus) << 16) | (u32::from(slot) << 11) | (u32::from(function) << 8) | u32::from(offset & !3);
    // SAFETY: as above; only the command register is changed.
    unsafe {
        Port::<u32>::new(0xcf8).write(address);
        Port::<u32>::new(0xcfc).write(value);
    }
}

#[derive(Clone, Copy)]
struct Queue {
    qid: u16,
    sq: usize,
    cq: usize,
    sq_tail: u16,
    cq_head: u16,
    phase: bool,
}

pub struct NvmeDisk {
    base: u64,
    dstrd: u8,
    timeout_ms: u64,
    dma: DmaBuffer,
    admin: Queue,
    io: Queue,
    nsid: u32,
    sectors: u64,
    logical_sector: u32,
    dead: bool,
    _device_claim: PciClaim,
    _bar_claim: PciClaim,
}

impl NvmeDisk {
    fn read32(&self, offset: u64) -> u32 {
        // SAFETY: BAR0 is mapped for the controller register window and reads
        // are 32-bit architectural accesses.
        unsafe { read_volatile((self.base + offset) as *const u32) }
    }

    fn read64(&self, offset: u64) -> u64 {
        u64::from(self.read32(offset)) | u64::from(self.read32(offset + 4)) << 32
    }

    fn write32(&self, offset: u64, value: u32) {
        // SAFETY: as above; callers use documented NVMe registers.
        unsafe { write_volatile((self.base + offset) as *mut u32, value) }
    }

    fn write64(&self, offset: u64, value: u64) {
        self.write32(offset, value as u32);
        self.write32(offset + 4, (value >> 32) as u32);
    }

    fn wait_csts(&self, ready: bool, timeout_ms: u64) -> bool {
        let mut deadline = crate::time::Deadline::after_ms(timeout_ms);
        loop {
            let csts = self.read32(REG_CSTS);
            if csts & CSTS_CFS != 0 {
                return false;
            }
            if (csts & CSTS_RDY != 0) == ready {
                return true;
            }
            if deadline.expired() {
                return false;
            }
            core::hint::spin_loop();
        }
    }

    fn reset_controller(&mut self) -> Result<()> {
        let cc = self.read32(REG_CC);
        self.write32(REG_CC, cc & !CC_EN);
        if !self.wait_csts(false, self.timeout_ms) {
            return Err(VfsError::Io);
        }
        // Zero all queue/completion memory before the controller is re-enabled.
        // SAFETY: the arena is owned by this driver and no command is in flight.
        unsafe { core::ptr::write_bytes(self.dma.ptr(0), 0, DMA_PAGES * 4096) };
        let aqa = u32::from(QSIZE - 1) | (u32::from(QSIZE - 1) << 16);
        self.write32(REG_AQA, aqa);
        let asq = self.dma.physical().as_u64() + DMA_ADMIN_SQ as u64;
        let acq = self.dma.physical().as_u64() + DMA_ADMIN_CQ as u64;
        self.write64(REG_ASQ, asq);
        self.write64(REG_ACQ, acq);
        // CSS=0 (NVM), MPS=0 (4 KiB), AMS=0, IOSQES=6, IOCQES=4.
        self.write32(REG_CC, CC_IOSQES | CC_IOCQES | CC_EN);
        if !self.wait_csts(true, self.timeout_ms) {
            return Err(VfsError::Io);
        }
        crate::log::info!(
            "nvme",
            "queues enabled: aqa={:#x} asq={asq:#x} acq={acq:#x} cc={:#x} csts={:#x}",
            self.read32(REG_AQA),
            self.read32(REG_CC),
            self.read32(REG_CSTS)
        );
        self.admin = Queue { qid: ADMIN_QID, sq: DMA_ADMIN_SQ, cq: DMA_ADMIN_CQ, sq_tail: 0, cq_head: 0, phase: true };
        self.io = Queue { qid: IO_QID, sq: DMA_IO_SQ, cq: DMA_IO_CQ, sq_tail: 0, cq_head: 0, phase: true };
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn submit(
        &mut self,
        qid: u16,
        opcode: u8,
        nsid: u32,
        prp1: u64,
        cdw10: u32,
        cdw11: u32,
        cdw12: u32,
        cdw13: u32,
        copy_to: Option<&mut [u8]>,
    ) -> Result<()> {
        if self.dead {
            return Err(VfsError::Io);
        }
        let base = self.base;
        let dstrd = self.dstrd;
        let dma = self.dma.ptr(0);
        let q = if qid == ADMIN_QID {
            &mut self.admin
        } else if qid == IO_QID {
            &mut self.io
        } else {
            return Err(VfsError::Io);
        };
        if q.qid != qid {
            return Err(VfsError::Io);
        }
        let tail_offset = bounds::nvme_doorbell_offset(qid, false, dstrd, DOORBELL_BASE, BAR_BYTES).ok_or(VfsError::Io)?;
        let head_offset = bounds::nvme_doorbell_offset(qid, true, dstrd, DOORBELL_BASE, BAR_BYTES).ok_or(VfsError::Io)?;
        let sq_offset = q.sq + (q.sq_tail as usize % QSIZE as usize) * 64;
        let cq_offset = q.cq + (q.cq_head as usize % QSIZE as usize) * 16;
        // SAFETY: one submission entry and one completion entry are reserved in
        // the owned arena; the queue is synchronous, so no entry is in use.
        unsafe {
            core::ptr::write_bytes(dma.add(sq_offset), 0, 64);
            write_volatile(dma.add(sq_offset).cast::<u32>(), u32::from(opcode) | (u32::from(qid) << 16));
            write_volatile(dma.add(sq_offset + 4).cast::<u32>(), nsid);
            write_volatile(dma.add(sq_offset + 24).cast::<u32>(), prp1 as u32);
            write_volatile(dma.add(sq_offset + 28).cast::<u32>(), (prp1 >> 32) as u32);
            write_volatile(dma.add(sq_offset + 40).cast::<u32>(), cdw10);
            write_volatile(dma.add(sq_offset + 44).cast::<u32>(), cdw11);
            write_volatile(dma.add(sq_offset + 48).cast::<u32>(), cdw12);
            write_volatile(dma.add(sq_offset + 52).cast::<u32>(), cdw13);
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        q.sq_tail = (q.sq_tail + 1) % QSIZE;
        // SAFETY: `tail_offset` was checked against the mapped BAR immediately
        // above; qid is restricted to the two queues this driver owns.
        unsafe { write_volatile((base + tail_offset) as *mut u32, u32::from(q.sq_tail)) };
        COMMANDS.fetch_add(1, Ordering::Relaxed);

        let mut deadline = crate::time::Deadline::after_ms(self.timeout_ms);
        let completion = loop {
            // SAFETY: the completion slot is inside the owned arena and was
            // allocated for this queue.
            let status = unsafe { read_volatile(dma.add(cq_offset + 12).cast::<u32>()) };
            // DW3 = CID[15:0], status/phase[31:16]. Phase is bit 16.
            if ((status >> 16) & 1 != 0) == q.phase {
                break status;
            }
            if deadline.expired() {
                TIMEOUTS.fetch_add(1, Ordering::Relaxed);
                self.dead = true;
                // SAFETY: the completion slot is inside the owned queue arena.
                let cq = unsafe {
                    (
                        read_volatile(dma.add(cq_offset).cast::<u32>()),
                        read_volatile(dma.add(cq_offset + 4).cast::<u32>()),
                        read_volatile(dma.add(cq_offset + 8).cast::<u32>()),
                        read_volatile(dma.add(cq_offset + 12).cast::<u32>()),
                    )
                };
                crate::log::error!(
                    "nvme",
                    "command timed out qid={qid} opcode={opcode:#x} sq_offset={sq_offset:#x} cq_offset={cq_offset:#x} cq={cq:08x?}; controller marked dead, DMA retained until shutdown"
                );
                return Err(VfsError::Io);
            }
            core::hint::spin_loop();
        };
        // Consume the completion regardless of command status. Completion
        // entries are phase-tagged; after a full ring the expected phase flips.
        q.cq_head = (q.cq_head + 1) % QSIZE;
        if q.cq_head == 0 {
            q.phase = !q.phase;
        }
        // SAFETY: `head_offset` was checked against the mapped BAR before the
        // command was written.
        unsafe { write_volatile((base + head_offset) as *mut u32, u32::from(q.cq_head)) };
        let status_code = (completion >> 17) & 0x7fff;
        if status_code != 0 {
            crate::log::error!("nvme", "command failed qid={qid} opcode={opcode:#x} status={status_code:#x}");
            return Err(VfsError::Io);
        }
        if let Some(output) = copy_to {
            // SAFETY: the controller completed a read into the PRP1 arena.
            unsafe { core::ptr::copy_nonoverlapping(dma.add(DMA_DATA), output.as_mut_ptr(), output.len()) };
        }
        Ok(())
    }

    fn create_io_queues(&mut self) -> Result<()> {
        let cq = self.dma.physical().as_u64() + DMA_IO_CQ as u64;
        let sq = self.dma.physical().as_u64() + DMA_IO_SQ as u64;
        let size = u32::from(QSIZE - 1);
        // Completion queue: qid=1, size=3, physically contiguous, no interrupts.
        self.submit(ADMIN_QID, ADMIN_CREATE_IO_CQ, 0, cq, u32::from(IO_QID) | (size << 16), 1, 0, 0, None)?;
        // Submission queue: qid=1, size=3, CQID=1, physically contiguous.
        self.submit(ADMIN_QID, ADMIN_CREATE_IO_SQ, 0, sq, u32::from(IO_QID) | (size << 16), 1 | (u32::from(IO_QID) << 16), 0, 0, None)?;
        Ok(())
    }

    fn identify(&mut self) -> Result<(u32, u64, u32)> {
        let buffer = self.dma.physical().as_u64() + DMA_IDENTIFY as u64;
        // Identify Controller: CNS=1, NSID=0.
        self.submit(ADMIN_QID, ADMIN_IDENTIFY, 0, buffer, 1, 0, 0, 0, None)?;
        let mut controller = [0u8; 4096];
        // SAFETY: the identify command completed into the owned arena.
        unsafe { core::ptr::copy_nonoverlapping(self.dma.ptr(DMA_IDENTIFY), controller.as_mut_ptr(), 4096) };
        let namespaces = u32::from_le_bytes([controller[516], controller[517], controller[518], controller[519]]);
        if namespaces == 0 {
            return Err(VfsError::Io);
        }
        // Identify Namespace 1: CNS=0.
        self.submit(ADMIN_QID, ADMIN_IDENTIFY, 1, buffer, 0, 0, 0, 0, None)?;
        let mut namespace = [0u8; 4096];
        // SAFETY: as above.
        unsafe { core::ptr::copy_nonoverlapping(self.dma.ptr(DMA_IDENTIFY), namespace.as_mut_ptr(), 4096) };
        let capacity = u64::from_le_bytes(namespace[0..8].try_into().map_err(|_| VfsError::Io)?);
        let format_index = (namespace[26] & 0x0f) as usize;
        let format = 128 + format_index * 4;
        if format + 4 > namespace.len() {
            return Err(VfsError::Io);
        }
        let shift = namespace[format + 2];
        let logical = 1u32.checked_shl(u32::from(shift)).ok_or(VfsError::Io)?;
        if capacity == 0 || logical != SECTOR_SIZE as u32 {
            return Err(VfsError::Unsupported);
        }
        Ok((1, capacity, logical))
    }

    fn initialize(&mut self) -> Result<()> {
        let cap = self.read64(REG_CAP);
        let mqes = (cap & 0xffff) as u16;
        // A hostile or broken controller can report 0xffff entries; adding one
        // in u16 would overflow (a debug-build panic) before the queue check.
        if u32::from(mqes) + 1 < u32::from(QSIZE) || cap & (1 << 37) == 0 {
            return Err(VfsError::Unsupported);
        }
        let dstrd = ((cap >> 32) & 0xf) as u8;
        if !bounds::nvme_doorbell_layout_ok(dstrd, DOORBELL_BASE, BAR_BYTES) {
            crate::log::error!("nvme", "controller CAP.DSTRD={dstrd} places a doorbell outside BAR0; rejecting controller");
            return Err(VfsError::Unsupported);
        }
        self.dstrd = dstrd;
        let timeout_units = (cap >> 24) & 0xff;
        self.timeout_ms = if timeout_units == 0 { 5_000 } else { (timeout_units * 500).max(2_000) };
        self.reset_controller()?;
        self.create_io_queues()?;
        let (nsid, sectors, logical) = self.identify()?;
        self.nsid = nsid;
        self.sectors = sectors;
        self.logical_sector = logical;
        Ok(())
    }

    fn read_sector_inner(&mut self, sector: u64, data: &mut [u8]) -> Result<()> {
        let count = data.len() / SECTOR_SIZE;
        if count == 0 || count > MAX_CHUNK_SECTORS {
            return Err(VfsError::Io);
        }
        let prp = self.dma.physical().as_u64() + DMA_DATA as u64;
        self.submit(IO_QID, IO_READ, self.nsid, prp, sector as u32, (sector >> 32) as u32, (count as u32).saturating_sub(1), 0, Some(data))
    }
}

impl BlockDevice for NvmeDisk {
    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn read_sector(&mut self, sector: u64, data: &mut [u8; SECTOR_SIZE]) -> Result<()> {
        self.read_sectors(sector, data)
    }

    fn write_sector(&mut self, _sector: u64, _data: &[u8; SECTOR_SIZE]) -> Result<()> {
        Err(VfsError::Unsupported)
    }

    fn read_sectors(&mut self, sector: u64, data: &mut [u8]) -> Result<()> {
        block::validate_read(self, sector, data.len())?;
        for (index, chunk) in data.chunks_mut(MAX_CHUNK_SECTORS * SECTOR_SIZE).enumerate() {
            self.read_sector_inner(sector + (index * MAX_CHUNK_SECTORS) as u64, chunk)?;
        }
        Ok(())
    }

    fn write_sectors(&mut self, _sector: u64, _data: &[u8]) -> Result<()> {
        Err(VfsError::Unsupported)
    }

    fn flush(&mut self) -> Result<()> {
        Err(VfsError::Unsupported)
    }
}

impl Drop for NvmeDisk {
    fn drop(&mut self) {
        // Disabling the controller stops all queue DMA before the arena is
        // released. If it cannot be disabled, keep the arena forever.
        self.write32(REG_CC, 0);
        if !self.wait_csts(false, self.timeout_ms) {
            self.dma.leak();
            crate::log::error!("nvme", "controller did not disable during shutdown; DMA arena leaked");
        }
    }
}

fn probe_controller(device: &pci::Device) -> Option<NvmeDisk> {
    let address = device.address;
    let Some(Bar::Memory { base, .. }) = pci::bar(address, 0) else {
        crate::log::warn!("nvme", "{} has no memory BAR0", address.location());
        return None;
    };
    if base == 0 {
        return None;
    }
    let device_claim = match pci::claim_device(address, "nvme") {
        Ok(claim) => claim,
        Err(error) => {
            crate::log::warn!("nvme", "cannot claim {}: {error}", address.location());
            return None;
        }
    };
    let bar_claim = match pci::claim_bar(address, 0, "nvme") {
        Ok(claim) => claim,
        Err(error) => {
            crate::log::warn!("nvme", "cannot claim {} BAR0: {error}", address.location());
            return None;
        }
    };
    let mapped = match crate::memory::paging::map_mmio(base, BAR_BYTES) {
        Ok(mapped) => mapped.as_u64(),
        Err(error) => {
            crate::log::warn!("nvme", "cannot map {} BAR0 at {base:#x}: {error:?}", address.location());
            return None;
        }
    };
    let command = cfg_read32(address.bus, address.device, address.function, 0x04);
    cfg_write32(address.bus, address.device, address.function, 0x04, ((command & 0xffff) | 0x6) & !(1 << 10));
    let dma = DmaBuffer::allocate_legacy(DMA_PAGES, 1)?;
    let mut disk = NvmeDisk {
        base: mapped,
        dstrd: 0,
        timeout_ms: 5_000,
        dma,
        admin: Queue { qid: ADMIN_QID, sq: DMA_ADMIN_SQ, cq: DMA_ADMIN_CQ, sq_tail: 0, cq_head: 0, phase: true },
        io: Queue { qid: IO_QID, sq: DMA_IO_SQ, cq: DMA_IO_CQ, sq_tail: 0, cq_head: 0, phase: true },
        nsid: 0,
        sectors: 0,
        logical_sector: 512,
        dead: false,
        _device_claim: device_claim,
        _bar_claim: bar_claim,
    };
    let cap = disk.read64(REG_CAP);
    let version = disk.read32(REG_VS);
    crate::log::info!(
        "nvme",
        "controller {} BAR0={base:#x} cap={cap:#x} version={version:#x}; initializing admin/I-O queues",
        address.location()
    );
    match disk.initialize() {
        Ok(()) => {
            crate::log::info!(
                "nvme",
                "namespace {} ready: {} sectors, logical={} read_only=true completion=polling",
                disk.nsid,
                disk.sectors,
                disk.logical_sector
            );
            crate::installer::inspect_read_only(&mut disk, "nvme0n1");
            Some(disk)
        }
        Err(error) => {
            crate::log::warn!("nvme", "{} initialization failed: {error}", address.location());
            None
        }
    }
}

/// Finds the first NVMe function through PCI enumeration and brings up one
/// namespace. No bus/slot/function is assumed.
pub fn init() {
    if DRIVE.lock().is_some() {
        return;
    }
    let Some(devices) = pci::devices() else { return };
    for device in devices {
        if device.class != 0x01 || device.subclass != 0x08 {
            continue;
        }
        #[allow(unused_mut)]
        if let Some(mut disk) = probe_controller(device) {
            let address = device.address.location();
            block::register(DeviceInfo {
                name: String::from("nvme0n1"),
                controller: String::from("nvme"),
                driver: String::from("tiger-nvme"),
                address: address.clone(),
                sectors: disk.sectors,
                logical_sector: disk.logical_sector,
                // Identify Namespace reports the LBA format size, not a separate
                // physical-sector size; leave it unknown instead of guessing.
                physical_sector: 0,
                read_only: true,
                flushes: false,
                state: String::from("ready-polling"),
            });
            #[cfg(feature = "nvme-test")]
            run_read_test(&mut disk);
            crate::sysinfo::record_selftest(
                "nvme",
                &format!("namespace={} sectors={} logical={} read_only=true polling=true", disk.nsid, disk.sectors, disk.logical_sector),
            );
            crate::log::info!(
                "nvme",
                "read-only namespace ready at {}; commands={} timeouts={}",
                address,
                COMMANDS.load(Ordering::Relaxed),
                TIMEOUTS.load(Ordering::Relaxed)
            );
            *DRIVE.lock() = Some(disk);
            return;
        }
    }
}

#[cfg(feature = "nvme-test")]
fn run_read_test(disk: &mut NvmeDisk) {
    let mut sector = [0u8; SECTOR_SIZE];
    let head = block::inspect_head(disk).ok();
    let sector0 = disk.read_sector(0, &mut sector).is_ok() && sector.starts_with(b"TIGERNVME-TEST0");
    let mut second = [0u8; SECTOR_SIZE];
    let sector1 = disk.read_sector(34, &mut second).is_ok() && second.starts_with(b"TIGERNVME-TEST1");
    let mut repeats_ok = true;
    for _ in 0..3 {
        let mut again = [0u8; SECTOR_SIZE];
        repeats_ok &= disk.read_sector(0, &mut again).is_ok() && again == sector;
    }
    let mut beyond = [0u8; SECTOR_SIZE];
    let invalid_lba = disk.read_sector(disk.sectors + 1, &mut beyond).is_err();
    let mut unaligned = [0u8; SECTOR_SIZE + 1];
    let unaligned_rejected = disk.read_sectors(0, &mut unaligned).is_err();
    crate::log::info!(
        "nvme",
        "test head={:02x?} sector0={sector0} sector1={sector1} repeat_reads=3 repeat_ok={repeats_ok} invalid_lba_rejected={invalid_lba} unaligned_rejected={unaligned_rejected}",
        head.unwrap_or([0; 8])
    );
}

/// Diagnostics for `/sys/storage`.
pub fn stats_text() -> String {
    format!(
        "nvme_commands={}\nnvme_timeouts={}\nnvme_completion=polling\nnvme_read_only=true\n",
        COMMANDS.load(Ordering::Relaxed),
        TIMEOUTS.load(Ordering::Relaxed)
    )
}
