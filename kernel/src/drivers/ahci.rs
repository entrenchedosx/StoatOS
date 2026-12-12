//! Bounded AHCI/SATA driver.
//!
//! This is a real command-issuing driver, not a capability probe: it resets the
//! HBA, starts one implemented SATA port, issues ATA IDENTIFY, builds a command
//! list/FIS/command table/PRDT in owned DMA memory, and issues READ DMA EXT.
//! The opt-in `installer-target` build also issues WRITE DMA EXT to a target
//! that the installer has proved blank; every other build rejects writes.
//!
//! The first implementation polls the port's command-issue bit with a bounded
//! wall-clock deadline. Interrupt delivery is intentionally not claimed: the
//! existing virtio-blk MSI-X/INTx path remains the interrupt-driven storage
//! implementation. Polling is reported as such in `/sys/block` and the desktop.
//!
//! Safety boundaries:
//! * only SATA (signature 0x101) ports are accepted; ATAPI/SEMB/port multipliers
//!   are not guessed at;
//! * only reads are issued, and writes/flush return Unsupported;
//! * all DMA is contiguous, page-aligned, below 4 GiB and owned by the driver;
//! * a timed-out command stops the port before the DMA arena is released. If
//!   the port cannot be stopped, the arena is deliberately leaked rather than
//!   reused while the device could still write into it.

use alloc::format;
use alloc::string::String;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU64, Ordering};

use stoat_vfs::snapshot::{BlockDevice, SECTOR_SIZE};
use stoat_vfs::{Result, VfsError};
use x86_64::instructions::port::Port;

use crate::drivers::block::{self, DeviceInfo};
use crate::drivers::dma::DmaBuffer;
use crate::pci::{self, Bar, Claim as PciClaim};
use crate::sync::SpinLock;

const ABAR_BYTES: u64 = 0x2000;
const HBA_CAP: u64 = 0x00;
const HBA_GHC: u64 = 0x04;
const HBA_PI: u64 = 0x0c;
const HBA_VS: u64 = 0x10;

const GHC_HR: u32 = 1 << 0;
const GHC_AE: u32 = 1 << 31;

const PORT_BASE: u64 = 0x100;
const PORT_STRIDE: u64 = 0x80;
const PORT_CLB: u64 = 0x00;
const PORT_CLBU: u64 = 0x04;
const PORT_FB: u64 = 0x08;
const PORT_FBU: u64 = 0x0c;
const PORT_IS: u64 = 0x10;
const PORT_CMD: u64 = 0x18;
const PORT_TFD: u64 = 0x20;
const PORT_SIG: u64 = 0x24;
const PORT_SSTS: u64 = 0x28;
const PORT_SCTL: u64 = 0x2c;
const PORT_SERR: u64 = 0x30;
const PORT_CI: u64 = 0x38;

const CMD_ST: u32 = 1 << 0;
const CMD_SUD: u32 = 1 << 1;
const CMD_POD: u32 = 1 << 2;
const CMD_FRE: u32 = 1 << 4;
const CMD_CR: u32 = 1 << 15;
const CMD_FR: u32 = 1 << 14;

const TFD_ERR: u32 = 1 << 0;
const TFD_DRQ: u32 = 1 << 3;
const TFD_BSY: u32 = 1 << 7;

const IS_TFES: u32 = 1 << 30;
const IS_HBF: u32 = 1 << 29;
const IS_IFS: u32 = 1 << 27;

const SIG_ATA: u32 = 0x0000_0101;

const ATA_READ_DMA_EXT: u8 = 0x25;
#[cfg(feature = "installer-target")]
const ATA_WRITE_DMA_EXT: u8 = 0x35;
#[cfg(feature = "installer-target")]
const ATA_FLUSH_CACHE_EXT: u8 = 0xea;

// DMA layout inside one owned 3-page arena.
const DMA_CMD_LIST: usize = 0x000;
const DMA_FIS: usize = 0x400;
const DMA_TABLE: usize = 0x500;
const DMA_DATA: usize = 0x800;
const DMA_PAGES: usize = 3;
const MAX_CHUNK_SECTORS: usize = 8; // 4 KiB data buffer

const PORT_TIMEOUT_MS: u64 = 2_000;
const RESET_TIMEOUT_MS: u64 = 1_000;

static TIMEOUTS: AtomicU64 = AtomicU64::new(0);
static RECOVERIES: AtomicU64 = AtomicU64::new(0);
static COMMANDS: AtomicU64 = AtomicU64::new(0);

/// Polling-only driver instance kept for diagnostics and future mounting.
static DRIVE: SpinLock<Option<AhciDisk>> = SpinLock::new("ahci-drive", None);

/// Runs `f` on the probed SATA unit. Only the trusted installer app uses this;
/// ordinary processes have no block-device capability.
#[cfg(feature = "installer-target")]
pub(crate) fn with_drive<R>(f: impl FnOnce(&mut AhciDisk) -> R) -> Option<R> {
    let mut guard = DRIVE.lock();
    guard.as_mut().map(f)
}

fn cfg_read32(bus: u8, slot: u8, function: u8, offset: u8) -> u32 {
    let address = 0x8000_0000 | (u32::from(bus) << 16) | (u32::from(slot) << 11) | (u32::from(function) << 8) | u32::from(offset & !3);
    // SAFETY: CF8/CFC are the architectural PCI configuration mechanism. The
    // device has already been discovered and claimed by this driver.
    unsafe {
        Port::<u32>::new(0xcf8).write(address);
        Port::<u32>::new(0xcfc).read()
    }
}

fn cfg_write32(bus: u8, slot: u8, function: u8, offset: u8, value: u32) {
    let address = 0x8000_0000 | (u32::from(bus) << 16) | (u32::from(slot) << 11) | (u32::from(function) << 8) | u32::from(offset & !3);
    // SAFETY: as above; only the command register is changed, and ownership
    // was checked before this helper is called.
    unsafe {
        Port::<u32>::new(0xcf8).write(address);
        Port::<u32>::new(0xcfc).write(value);
    }
}

#[derive(Clone, Copy)]
struct PortRegisters {
    base: u64,
    index: u8,
}

impl PortRegisters {
    fn offset(&self) -> u64 {
        PORT_BASE + u64::from(self.index) * PORT_STRIDE
    }

    fn read(&self, register: u64) -> u32 {
        // SAFETY: the ABAR mapping covers every implemented port register and
        // 32-bit accesses are the architectural AHCI width.
        unsafe { read_volatile((self.base + self.offset() + register) as *const u32) }
    }

    fn write(&self, register: u64, value: u32) {
        // SAFETY: as above; callers use only documented AHCI registers.
        unsafe { write_volatile((self.base + self.offset() + register) as *mut u32, value) }
    }
}

/// One initialized SATA logical unit. It owns the PCI function, BAR and DMA
/// arena, so dropping it releases all three (unless a failed port stop requires
/// leaking the arena).
pub struct AhciDisk {
    port: PortRegisters,
    dma: DmaBuffer,
    sectors: u64,
    logical_sector: u32,
    physical_sector: u32,
    dead: bool,
    /// Only the installer live image opts in; the installed and product kernels
    /// keep the SATA path read-only.
    #[cfg(feature = "installer-target")]
    writable: bool,
    _device_claim: PciClaim,
    _bar_claim: PciClaim,
}

impl AhciDisk {
    fn wait_port_idle(&mut self, deadline_ms: u64) -> bool {
        let mut deadline = crate::time::Deadline::after_ms(deadline_ms);
        while self.port.read(PORT_CMD) & (CMD_CR | CMD_FR) != 0 {
            if deadline.expired() {
                return false;
            }
            core::hint::spin_loop();
        }
        true
    }

    fn stop(&mut self) -> bool {
        let mut cmd = self.port.read(PORT_CMD);
        cmd &= !(CMD_ST | CMD_FRE);
        self.port.write(PORT_CMD, cmd);
        self.wait_port_idle(RESET_TIMEOUT_MS)
    }

    fn wait_link(&mut self, deadline_ms: u64) -> bool {
        let mut deadline = crate::time::Deadline::after_ms(deadline_ms);
        loop {
            let ssts = self.port.read(PORT_SSTS);
            if ssts & 0xf == 3 && (ssts >> 8) & 0xf == 1 {
                return true;
            }
            if deadline.expired() {
                return false;
            }
            core::hint::spin_loop();
        }
    }

    fn start(&mut self) -> Result<()> {
        if !self.stop() {
            return Err(VfsError::Io);
        }
        let clb = self.dma.physical().as_u64() + DMA_CMD_LIST as u64;
        let fb = self.dma.physical().as_u64() + DMA_FIS as u64;
        self.port.write(PORT_CLB, clb as u32);
        self.port.write(PORT_CLBU, (clb >> 32) as u32);
        self.port.write(PORT_FB, fb as u32);
        self.port.write(PORT_FBU, (fb >> 32) as u32);
        self.port.write(PORT_IS, u32::MAX);
        self.port.write(PORT_SERR, u32::MAX);
        let cmd = self.port.read(PORT_CMD) | CMD_FRE | CMD_SUD | CMD_POD;
        self.port.write(PORT_CMD, cmd | CMD_ST);
        let mut deadline = crate::time::Deadline::after_ms(RESET_TIMEOUT_MS);
        while self.port.read(PORT_CMD) & (CMD_CR | CMD_FR) != (CMD_CR | CMD_FR) {
            if deadline.expired() {
                self.stop();
                return Err(VfsError::Io);
            }
            core::hint::spin_loop();
        }
        if !self.wait_link(RESET_TIMEOUT_MS) {
            self.stop();
            return Err(VfsError::Io);
        }
        Ok(())
    }

    fn clear_arena(&self) {
        // SAFETY: the arena is owned by this driver and no command is in flight.
        unsafe { core::ptr::write_bytes(self.dma.ptr(0), 0, DMA_PAGES * 4096) }
    }

    fn write_table(&self, command: u8, lba: u64, count: u16, bytes: usize, has_data: bool) {
        let table = self.dma.ptr(DMA_TABLE);
        // SAFETY: the 256-byte command table lies inside the owned arena and
        // is cleared before each command.
        unsafe { core::ptr::write_bytes(table, 0, 256) };
        // H2D register FIS, 20 bytes; CFL is five dwords.
        // SAFETY: every offset below is within the 64-byte CFIS area.
        unsafe {
            write_volatile(table.add(0), 0x27);
            write_volatile(table.add(1), 0x80);
            write_volatile(table.add(2), command);
            write_volatile(table.add(3), 0);
            write_volatile(table.add(4), lba as u8);
            write_volatile(table.add(5), (lba >> 8) as u8);
            write_volatile(table.add(6), (lba >> 16) as u8);
            write_volatile(table.add(7), 0x40); // LBA mode
            write_volatile(table.add(8), (lba >> 24) as u8);
            write_volatile(table.add(9), (lba >> 32) as u8);
            write_volatile(table.add(10), (lba >> 40) as u8);
            write_volatile(table.add(11), 0);
            write_volatile(table.add(12), count as u8);
            write_volatile(table.add(13), (count >> 8) as u8);
        }
        if has_data {
            let data_address = self.dma.physical().as_u64() + DMA_DATA as u64;
            let prdt = DMA_TABLE + 0x80;
            // SAFETY: one PRDT entry is reserved in the 256-byte table; the data
            // buffer is inside the same owned allocation.
            unsafe {
                write_volatile(self.dma.ptr(prdt).cast::<u32>(), data_address as u32);
                write_volatile(self.dma.ptr(prdt + 4).cast::<u32>(), (data_address >> 32) as u32);
                write_volatile(self.dma.ptr(prdt + 8).cast::<u32>(), 0);
                write_volatile(self.dma.ptr(prdt + 12).cast::<u32>(), (bytes.saturating_sub(1) as u32) | (1 << 31));
            }
        }
        let header = self.dma.ptr(DMA_CMD_LIST);
        // SAFETY: command slot zero is allocated to this synchronous driver and
        // is idle before each command.
        unsafe {
            write_volatile(header.cast::<u32>(), 5 | (1 << 16));
            write_volatile(header.add(4).cast::<u32>(), 0);
            let table_address = self.dma.physical().as_u64() + DMA_TABLE as u64;
            write_volatile(header.add(8).cast::<u32>(), table_address as u32);
            write_volatile(header.add(12).cast::<u32>(), (table_address >> 32) as u32);
            for offset in (16..32).step_by(4) {
                write_volatile(header.add(offset).cast::<u32>(), 0);
            }
        }
        // The command table and PRDT must be visible before the issue bit.
        core::sync::atomic::fence(Ordering::SeqCst);
    }

    fn recover_port(&mut self) -> bool {
        TIMEOUTS.fetch_add(1, Ordering::Relaxed);
        // Clear the start/first bits and wait for the port to stop before
        // resetting the command engine and reusing the arena.
        let stopped = self.stop();
        if !stopped {
            self.dead = true;
            crate::log::error!("ahci", "port did not stop after a command timeout; storage device disabled");
            return false;
        }
        // A COMRESET forces the SATA link through a clean state. DET=1 requests
        // the reset; writing zero releases it and the link must return to 3.
        self.port.write(PORT_SCTL, 0x301);
        let mut deadline = crate::time::Deadline::after_ms(10);
        while !deadline.expired() {
            core::hint::spin_loop();
        }
        self.port.write(PORT_SCTL, 0);
        if !self.wait_link(RESET_TIMEOUT_MS) {
            self.dead = true;
            crate::log::error!("ahci", "SATA link did not recover after COMRESET");
            return false;
        }
        if self.start().is_err() {
            self.dead = true;
            crate::log::error!("ahci", "port did not restart after timeout recovery");
            return false;
        }
        RECOVERIES.fetch_add(1, Ordering::Relaxed);
        crate::log::warn!("ahci", "command timed out; port reset and command engine restarted");
        true
    }

    fn command(&mut self, command: u8, lba: u64, count: u16, bytes: usize, payload: Option<&[u8]>) -> Result<()> {
        if self.dead {
            return Err(VfsError::Io);
        }
        let has_data = bytes != 0;
        if count == 0 && has_data {
            return Err(VfsError::Io);
        }
        if has_data && (bytes > 4096 || payload.is_some_and(|data| data.len() != bytes)) {
            return Err(VfsError::Io);
        }
        if !has_data && payload.is_some() {
            return Err(VfsError::Io);
        }
        if !has_data && count != 0 {
            return Err(VfsError::Io);
        }
        // Do not issue a command while the device is busy or has stale error
        // status. An error here is recoverable with a port reset.
        let mut ready = crate::time::Deadline::after_ms(PORT_TIMEOUT_MS);
        loop {
            let tfd = self.port.read(PORT_TFD);
            if tfd & (TFD_BSY | TFD_DRQ) == 0 {
                break;
            }
            if ready.expired() {
                if !self.recover_port() {
                    return Err(VfsError::Io);
                }
                return Err(VfsError::Io);
            }
            core::hint::spin_loop();
        }
        self.port.write(PORT_IS, u32::MAX);
        self.port.write(PORT_SERR, u32::MAX);
        self.clear_arena();
        if let Some(data) = payload {
            // SAFETY: the arena is owned by this driver, no command is in
            // flight, and the destination is the 4 KiB data window. The
            // caller's length was checked above.
            unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), self.dma.ptr(DMA_DATA), data.len()) };
        }
        self.write_table(command, lba, count, bytes, has_data);
        self.port.write(PORT_CI, 1);
        COMMANDS.fetch_add(1, Ordering::Relaxed);

        let mut deadline = crate::time::Deadline::after_ms(PORT_TIMEOUT_MS);
        loop {
            if self.port.read(PORT_CI) & 1 == 0 {
                break;
            }
            if deadline.expired() {
                crate::log::error!("ahci", "command {command:#04x} timed out lba={lba} count={count}; attempting bounded port reset");
                if !self.recover_port() {
                    return Err(VfsError::Io);
                }
                return Err(VfsError::Io);
            }
            core::hint::spin_loop();
        }
        let interrupt_status = self.port.read(PORT_IS);
        let tfd = self.port.read(PORT_TFD);
        if tfd & TFD_ERR != 0 || interrupt_status & (IS_TFES | IS_HBF | IS_IFS) != 0 {
            crate::log::error!("ahci", "command failed lba={lba} count={count} tfd={tfd:#x} is={interrupt_status:#x}");
            self.port.write(PORT_IS, u32::MAX);
            return Err(VfsError::Io);
        }
        Ok(())
    }

    fn identify(&mut self) -> Result<(u64, u32, u32)> {
        let mut sector = [0u8; SECTOR_SIZE];
        self.command(0xec, 0, 1, SECTOR_SIZE, None)?;
        // SAFETY: the device completed a read into our owned data area.
        unsafe { core::ptr::copy_nonoverlapping(self.dma.ptr(DMA_DATA), sector.as_mut_ptr(), SECTOR_SIZE) };
        let word = |index: usize| u16::from_le_bytes([sector[index * 2], sector[index * 2 + 1]]);
        let mut capacity = u64::from(word(60)) | u64::from(word(61)) << 16;
        let extended = u64::from(word(100)) | u64::from(word(101)) << 16 | u64::from(word(102)) << 32 | u64::from(word(103)) << 48;
        if extended != 0 {
            capacity = extended;
        }
        if capacity == 0 {
            return Err(VfsError::Io);
        }
        let sector_info = word(106);
        // Bit 12 means the logical sector is larger than 256 words. This driver
        // only implements 512-byte logical sectors, so do not guess at 4Kn.
        if sector_info & 0x1000 != 0 {
            return Err(VfsError::Unsupported);
        }
        // Bits 3:0 are meaningful only when word 106 is valid (bit 14 set,
        // bit 15 clear) and the device reports multiple logical sectors per
        // physical sector (bit 13). Otherwise assume the 512-byte default.
        let physical = if sector_info & 0xC000 == 0x4000 && sector_info & 0x2000 != 0 {
            512u32.checked_shl(u32::from(sector_info & 0xf)).unwrap_or(0)
        } else {
            512
        };
        Ok((capacity, 512, physical))
    }

    fn read_sector_inner(&mut self, sector: u64, data: &mut [u8]) -> Result<()> {
        let count = data.len() / SECTOR_SIZE;
        if count == 0 || count > MAX_CHUNK_SECTORS {
            return Err(VfsError::Io);
        }
        self.command(ATA_READ_DMA_EXT, sector, count as u16, data.len(), None)?;
        // SAFETY: the command completed without error; the PRDT copied exactly
        // data.len() bytes into the owned data area.
        unsafe { core::ptr::copy_nonoverlapping(self.dma.ptr(DMA_DATA), data.as_mut_ptr(), data.len()) };
        Ok(())
    }

    #[cfg(feature = "installer-target")]
    fn write_sector_inner(&mut self, sector: u64, data: &[u8]) -> Result<()> {
        if !self.writable {
            return Err(VfsError::Unsupported);
        }
        let count = data.len() / SECTOR_SIZE;
        if count == 0 || count > MAX_CHUNK_SECTORS {
            return Err(VfsError::Io);
        }
        self.command(ATA_WRITE_DMA_EXT, sector, count as u16, data.len(), Some(data))
    }
}

impl BlockDevice for AhciDisk {
    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn read_sector(&mut self, sector: u64, data: &mut [u8; SECTOR_SIZE]) -> Result<()> {
        self.read_sectors(sector, data)
    }

    #[cfg(feature = "installer-target")]
    fn write_sector(&mut self, sector: u64, data: &[u8; SECTOR_SIZE]) -> Result<()> {
        self.write_sectors(sector, data)
    }

    #[cfg(not(feature = "installer-target"))]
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

    #[cfg(feature = "installer-target")]
    fn write_sectors(&mut self, sector: u64, data: &[u8]) -> Result<()> {
        if !self.writable {
            return Err(VfsError::Unsupported);
        }
        if !data.len().is_multiple_of(SECTOR_SIZE)
            || sector.checked_add((data.len() / SECTOR_SIZE) as u64).is_none_or(|end| end > self.sectors)
        {
            return Err(VfsError::Io);
        }
        for (index, chunk) in data.chunks(MAX_CHUNK_SECTORS * SECTOR_SIZE).enumerate() {
            self.write_sector_inner(sector + (index * MAX_CHUNK_SECTORS) as u64, chunk)?;
        }
        Ok(())
    }

    #[cfg(not(feature = "installer-target"))]
    fn write_sectors(&mut self, _sector: u64, _data: &[u8]) -> Result<()> {
        Err(VfsError::Unsupported)
    }

    #[cfg(feature = "installer-target")]
    fn flush(&mut self) -> Result<()> {
        if !self.writable {
            return Err(VfsError::Unsupported);
        }
        self.command(ATA_FLUSH_CACHE_EXT, 0, 0, 0, None)
    }

    #[cfg(not(feature = "installer-target"))]
    fn flush(&mut self) -> Result<()> {
        Err(VfsError::Unsupported)
    }
}

impl Drop for AhciDisk {
    fn drop(&mut self) {
        let stopped = self.stop();
        if !stopped {
            // The device may still own the arena. Freeing it would let a later
            // allocation become a DMA target, so keep it allocated forever.
            self.dma.leak();
            crate::log::error!("ahci", "port did not stop during shutdown; DMA arena leaked to preserve safety");
        }
    }
}

fn hba_read(base: u64, register: u64) -> u32 {
    // SAFETY: the HBA mapping covers the generic register window.
    unsafe { read_volatile((base + register) as *const u32) }
}

fn hba_write(base: u64, register: u64, value: u32) {
    // SAFETY: as above; callers use documented HBA registers.
    unsafe { write_volatile((base + register) as *mut u32, value) }
}

fn reset_hba(base: u64) -> Result<u32> {
    let cap = hba_read(base, HBA_CAP);
    hba_write(base, HBA_GHC, GHC_AE);
    let mut deadline = crate::time::Deadline::after_ms(RESET_TIMEOUT_MS);
    while hba_read(base, HBA_GHC) & GHC_AE == 0 {
        if deadline.expired() {
            return Err(VfsError::Io);
        }
        core::hint::spin_loop();
    }
    hba_write(base, HBA_GHC, GHC_AE | GHC_HR);
    let mut deadline = crate::time::Deadline::after_ms(RESET_TIMEOUT_MS);
    while hba_read(base, HBA_GHC) & GHC_HR != 0 {
        if deadline.expired() {
            return Err(VfsError::Io);
        }
        core::hint::spin_loop();
    }
    hba_write(base, HBA_GHC, GHC_AE);
    if hba_read(base, HBA_GHC) & GHC_AE == 0 {
        return Err(VfsError::Io);
    }
    // The implemented-port map is valid after the reset.
    Ok(cap)
}

fn probe_port(base: u64, index: u8, device_claim: PciClaim, bar_claim: PciClaim) -> Option<AhciDisk> {
    let port = PortRegisters { base, index };
    let ssts = port.read(PORT_SSTS);
    if ssts & 0xf != 3 || (ssts >> 8) & 0xf != 1 {
        crate::log::debug!("ahci", "port {index}: no active SATA link (SSTS={ssts:#x})");
        return None;
    }
    let signature_before = port.read(PORT_SIG);
    let dma = DmaBuffer::allocate_legacy(DMA_PAGES, 1)?;
    let mut disk = AhciDisk {
        port,
        dma,
        sectors: 0,
        logical_sector: 512,
        physical_sector: 512,
        dead: false,
        #[cfg(feature = "installer-target")]
        writable: true,
        _device_claim: device_claim,
        _bar_claim: bar_claim,
    };
    if disk.start().is_err() {
        crate::log::warn!("ahci", "port {index}: command engine did not start");
        return None;
    }
    let signature = port.read(PORT_SIG);
    if signature != SIG_ATA {
        crate::log::warn!(
            "ahci",
            "port {index}: unsupported device signature {signature:#x} (before start {signature_before:#x}); only SATA disks are accepted"
        );
        disk.stop();
        return None;
    }
    match disk.identify() {
        Ok((sectors, logical, physical)) => {
            if logical != 512 {
                crate::log::warn!("ahci", "port {index}: unsupported logical sector size {logical}; read-only driver requires 512");
                return None;
            }
            disk.sectors = sectors;
            disk.logical_sector = logical;
            disk.physical_sector = physical;
            let writable = cfg!(feature = "installer-target");
            crate::log::info!(
                "ahci",
                "port {index}: SATA disk identified, {sectors} sectors, logical={logical} physical={physical}, read_only={}, writable={writable}, completion=polling",
                !writable
            );
            crate::installer::inspect_read_only(&mut disk, "sata0");
            Some(disk)
        }
        Err(error) => {
            crate::log::warn!("ahci", "port {index}: ATA IDENTIFY failed: {error}");
            disk.stop();
            None
        }
    }
}

fn probe_controller(device: &pci::Device) -> Option<AhciDisk> {
    let address = device.address;
    let Some(Bar::Memory { base, .. }) = pci::bar(address, 5) else {
        crate::log::warn!("ahci", "{} has no memory BAR5", address.location());
        return None;
    };
    if base == 0 {
        return None;
    }
    let device_claim = match pci::claim_device(address, "ahci") {
        Ok(claim) => claim,
        Err(error) => {
            crate::log::warn!("ahci", "cannot claim {}: {error}", address.location());
            return None;
        }
    };
    let bar_claim = match pci::claim_bar(address, 5, "ahci") {
        Ok(claim) => claim,
        Err(error) => {
            crate::log::warn!("ahci", "cannot claim {} BAR5: {error}", address.location());
            return None;
        }
    };
    let mapped = match crate::memory::paging::map_mmio(base, ABAR_BYTES) {
        Ok(mapped) => mapped.as_u64(),
        Err(error) => {
            crate::log::warn!("ahci", "cannot map {} BAR5 at {base:#x}: {error:?}", address.location());
            return None;
        }
    };
    // Enable memory decoding and bus mastering; clear the INTx-disable bit
    // because polling does not use interrupts but firmware may have set it.
    let command = cfg_read32(address.bus, address.device, address.function, 0x04);
    cfg_write32(address.bus, address.device, address.function, 0x04, ((command & 0xffff) | 0x6) & !(1 << 10));
    let cap = match reset_hba(mapped) {
        Ok(cap) => cap,
        Err(error) => {
            crate::log::error!("ahci", "HBA reset failed on {}: {error}", address.location());
            return None;
        }
    };
    let version = hba_read(mapped, HBA_VS);
    let implemented = hba_read(mapped, HBA_PI);
    crate::log::info!(
        "ahci",
        "controller {} BAR5={base:#x} version={version:#x} cap={cap:#x} ports={implemented:#x}; initialized (polling)",
        address.location()
    );
    let count = ((cap & 0x1f) + 1).min(32);
    // One logical unit is enough for this driver stage. Select the first
    // implemented port with an active SATA link and move the exclusive claims
    // into that port; there is no second claim (and no duplicate ownership).
    for index in 0..count {
        if implemented & (1 << index) == 0 {
            continue;
        }
        let port = PortRegisters { base: mapped, index: index as u8 };
        let ssts = port.read(PORT_SSTS);
        crate::log::info!(
            "ahci",
            "port {index}: SSTS={ssts:#x} SIG={:#x} CMD={:#x} TFD={:#x}",
            port.read(PORT_SIG),
            port.read(PORT_CMD),
            port.read(PORT_TFD)
        );
    }
    let candidate = (0..count).find(|index| {
        implemented & (1 << index) != 0 && {
            let port = PortRegisters { base: mapped, index: *index as u8 };
            let ssts = port.read(PORT_SSTS);
            ssts & 0xf == 3 && (ssts >> 8) & 0xf == 1
        }
    });
    let Some(index) = candidate else {
        crate::log::info!("ahci", "controller {} has no active SATA link", address.location());
        return None;
    };
    probe_port(mapped, index as u8, device_claim, bar_claim)
}

/// Finds the first usable AHCI SATA disk through PCI enumeration. It never
/// assumes a particular bus/slot/function; the hardware test disk is found the
/// same way as a physical controller.
pub fn init() {
    if DRIVE.lock().is_some() {
        return;
    }
    let Some(devices) = pci::devices() else { return };
    for device in devices {
        if device.class != 0x01 || device.subclass != 0x06 || device.prog_if != 0x01 {
            continue;
        }
        #[allow(unused_mut)]
        if let Some(mut disk) = probe_controller(device) {
            let address = device.address.location();
            let writable = cfg!(feature = "installer-target");
            block::register(DeviceInfo {
                name: String::from("sata0"),
                controller: String::from("ahci"),
                driver: String::from("stoat-ahci"),
                address: address.clone(),
                sectors: disk.sectors,
                logical_sector: disk.logical_sector,
                physical_sector: disk.physical_sector,
                read_only: !writable,
                flushes: writable,
                state: String::from("ready-polling"),
            });
            #[cfg(feature = "ahci-test")]
            run_read_test(&mut disk);
            crate::sysinfo::record_selftest(
                "ahci",
                &format!(
                    "port={} sectors={} logical={} physical={} read_only={} writable={} polling=true",
                    disk.port.index, disk.sectors, disk.logical_sector, disk.physical_sector, !writable, writable
                ),
            );
            crate::log::info!(
                "ahci",
                "SATA device ready at {} port {} writable={}; commands={} timeouts={} recoveries={}",
                address,
                disk.port.index,
                writable,
                COMMANDS.load(Ordering::Relaxed),
                TIMEOUTS.load(Ordering::Relaxed),
                RECOVERIES.load(Ordering::Relaxed)
            );
            *DRIVE.lock() = Some(disk);
            return;
        }
    }
}

/// Guest-verified test path for the fixed QEMU SATA fixture. It deliberately
/// stays behind a test feature: production boots do not dump user sector data.
#[cfg(feature = "ahci-test")]
fn run_read_test(disk: &mut AhciDisk) {
    let mut sector = [0u8; SECTOR_SIZE];
    let head = block::inspect_head(disk).ok();
    let sector0 = disk.read_sector(0, &mut sector).is_ok() && sector.starts_with(b"STOATAHCI-TEST0");
    let mut second = [0u8; SECTOR_SIZE];
    let sector1 = disk.read_sector(34, &mut second).is_ok() && second.starts_with(b"STOATAHCI-TEST1");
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
        "ahci",
        "test head={:02x?} sector0={sector0} sector1={sector1} repeat_reads=3 repeat_ok={repeats_ok} invalid_lba_rejected={invalid_lba} unaligned_rejected={unaligned_rejected}",
        head.unwrap_or([0; 8])
    );
}

/// Diagnostics for `/sys/storage`.
pub fn stats_text() -> String {
    alloc::format!(
        "ahci_commands={}\nahci_timeouts={}\nahci_recoveries={}\nahci_completion=polling\nahci_read_only={}\n",
        COMMANDS.load(Ordering::Relaxed),
        TIMEOUTS.load(Ordering::Relaxed),
        RECOVERIES.load(Ordering::Relaxed),
        !cfg!(feature = "installer-target")
    )
}
