//! Common block-device registry and bounded read-only inspection.
//!
//! `tiger_vfs::snapshot::BlockDevice` is the transport trait used by the
//! filesystem and installer. This module adds the kernel-side inventory that
//! distinguishes a controller from the logical unit presented by it, and the
//! range checks shared by every driver probe. It is deliberately metadata-only:
//! it grants no new userspace or arbitrary DMA capability.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use tiger_vfs::Result;
use tiger_vfs::snapshot::{BlockDevice, SECTOR_SIZE};

use crate::sync::SpinLock;

/// One logical block device, independent of the controller that owns it.
#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub name: String,
    pub controller: String,
    pub driver: String,
    pub address: String,
    pub sectors: u64,
    pub logical_sector: u32,
    /// 0 when the transport does not report a separate physical sector size.
    pub physical_sector: u32,
    pub read_only: bool,
    pub flushes: bool,
    pub state: String,
}

static REGISTRY: SpinLock<Vec<DeviceInfo>> = SpinLock::new("block-registry", Vec::new());

/// Records a logical unit. Registration is idempotent for the same address and
/// name, because a failed driver re-probe must not create duplicate entries.
pub fn register(info: DeviceInfo) {
    let mut devices = REGISTRY.lock();
    if devices.iter().any(|existing| existing.name == info.name && existing.address == info.address) {
        return;
    }
    devices.push(info);
}

/// Validates a sector-aligned read against the device's capacity. This is the
/// single check used by every driver probe, so a request cannot wrap around or
/// address past the end of one transport but not another.
pub fn validate_read(device: &dyn BlockDevice, sector: u64, len: usize) -> Result<()> {
    if len == 0 || !len.is_multiple_of(SECTOR_SIZE) {
        return Err(tiger_vfs::VfsError::Io);
    }
    let count = (len / SECTOR_SIZE) as u64;
    let end = sector.checked_add(count).ok_or(tiger_vfs::VfsError::Io)?;
    if end > device.sector_count() {
        return Err(tiger_vfs::VfsError::Io);
    }
    Ok(())
}

/// Reads the first sector through the common interface and returns its first
/// eight bytes. Drivers call this with the same code path, making a successful
/// result evidence of a real storage read rather than register discovery.
pub fn inspect_head(device: &mut dyn BlockDevice) -> Result<[u8; 8]> {
    validate_read(device, 0, SECTOR_SIZE)?;
    let mut sector = [0u8; SECTOR_SIZE];
    device.read_sector(0, &mut sector)?;
    let mut head = [0u8; 8];
    head.copy_from_slice(&sector[..8]);
    Ok(head)
}

/// Human-readable inventory for `/sys/block`, `/sys/storage` and the System panel.
pub fn report_text() -> String {
    let devices = REGISTRY.lock();
    let mut out = String::from("block-devices:\n");
    if devices.is_empty() {
        out.push_str("none registered\n");
        return out;
    }
    for device in devices.iter() {
        out.push_str(&format!(
            "name={} controller={} driver={} address={} sectors={} logical_sector={} physical_sector={} read_only={} flush={} state={}\n",
            device.name,
            device.controller,
            device.driver,
            device.address,
            device.sectors,
            device.logical_sector,
            device.physical_sector,
            device.read_only,
            device.flushes,
            device.state
        ));
    }
    out
}

/// Short summary for the desktop System panel.
pub fn summary() -> String {
    let devices = REGISTRY.lock();
    let count = devices.len();
    let read_only = devices.iter().filter(|device| device.read_only).count();
    let writable = count.saturating_sub(read_only);
    let capacity: u64 = devices.iter().map(|device| device.sectors.saturating_mul(u64::from(device.logical_sector))).sum();
    if count == 0 {
        return String::from("no block devices registered");
    }
    format!("{count} block device(s), {writable} writable, {read_only} read-only, {} bytes total", capacity)
}
