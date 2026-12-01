//! Installation-target discovery and the installer's gated write path.
//!
//! Inspection is always read-only: it reads the target's MBR/GPT and reports
//! what it found. The `installer-target` build, used only by the live medium,
//! adds exact-sector write/read-back helpers for the trusted kernel-hosted
//! installer. No Ring 3 program receives this capability, and product and
//! installed kernels compile the write helpers out entirely.

use alloc::format;
use alloc::string::String;
use alloc::vec;

use stoat_util::disk::{parse_gpt_with_sectors, parse_mbr};
use stoat_vfs::snapshot::BlockDevice;
#[cfg(feature = "installer-target")]
use stoat_vfs::{Result, VfsError};

use crate::sync::Once;

static PLAN: Once<String> = Once::new();

const READ_SECTORS: usize = 34;

/// Reads the first sectors and records a non-destructive plan. Returns a short
/// log line; the complete plan is available through `/sys/install`.
pub fn probe(device: &mut dyn BlockDevice, name: &str) -> String {
    let (plan, summary) = inspect_device(device, name);
    // `Once` makes this tolerant of a second call while keeping the first
    // boot's plan stable for `/sys/install`.
    let _ = PLAN.set(plan);
    crate::log::info!("installer", "{}", summary);
    summary
}

/// Inspects any read-only block device through the common interface. Unlike
/// [`probe`], this does not replace the boot target plan; it is used to report
/// partitions on additional SATA/NVMe devices.
pub fn inspect_read_only(device: &mut dyn BlockDevice, name: &str) -> String {
    let (plan, summary) = inspect_device(device, name);
    crate::log::info!("installer", "{name}: {summary}");
    crate::log::info!("installer", "{name} plan:\n{plan}");
    summary
}

fn inspect_device(device: &mut dyn BlockDevice, name: &str) -> (String, String) {
    let sectors = device.sector_count();
    let mut data = vec![0u8; READ_SECTORS * 512];
    let mut plan =
        format!("device={name}\nsectors={sectors}\nbytes={}\nread_only=true\ndestructive_install=disabled\n", sectors.saturating_mul(512));
    let summary;
    if sectors < 2 {
        plan.push_str("partition_table=unreadable\nplan=no target: the device has too few sectors\n");
        summary = String::from("partition_table=unreadable reason=target-too-small destructive=disabled");
    } else if let Err(error) = device.read_sectors(0, &mut data) {
        plan.push_str(&format!("partition_table=unreadable\nread_error={error}\nplan=no target: sectors 0-33 could not be read\n"));
        summary = format!("partition_table=unreadable error={error} destructive=disabled");
    } else {
        let mbr = parse_mbr(&data);
        match parse_gpt_with_sectors(&data, sectors) {
            Some(gpt) => {
                let esp = gpt.partitions.iter().filter(|partition| partition.is_esp()).count();
                plan.push_str(&format!(
                    "partition_table=gpt\ndisk_guid={}\nheader_lba={}\nalternate_lba={}\npartitions={}\nesp_partitions={esp}\n",
                    guid_text(&gpt.disk_guid),
                    gpt.header_lba,
                    gpt.alternate_lba,
                    gpt.partitions.len()
                ));
                for (index, partition) in gpt.partitions.iter().enumerate() {
                    plan.push_str(&format!(
                        "partition index={index} name={} type={} first_lba={} last_lba={} sectors={} esp={}\n",
                        if partition.name.is_empty() { "-" } else { &partition.name },
                        guid_text(&partition.type_guid),
                        partition.first_lba,
                        partition.last_lba,
                        partition.sectors(),
                        partition.is_esp()
                    ));
                }
                plan.push_str("plan=safe-to-inspect: GPT is valid; this is the boot's persistent-home device, so destructive installation is refused\n");
                summary = format!(
                    "partition_table=gpt partitions={} esp_partitions={esp} destructive=disabled read_only=true",
                    gpt.partitions.len()
                );
            }
            None => match mbr {
                Some(partitions) => {
                    plan.push_str(&format!("partition_table=mbr\npartitions={}\n", partitions.len()));
                    for (index, partition) in partitions.iter().enumerate() {
                        plan.push_str(&format!(
                            "partition index={index} kind={:#04x} bootable={} start_lba={} sectors={}\n",
                            partition.kind, partition.bootable, partition.start_lba, partition.sectors
                        ));
                    }
                    plan.push_str("plan=safe-to-inspect: legacy MBR; destructive installation is refused\n");
                    summary = format!("partition_table=mbr partitions={} destructive=disabled read_only=true", partitions.len());
                }
                None => {
                    plan.push_str("partition_table=none\nplan=no valid MBR/GPT; destructive installation is refused\n");
                    summary = String::from("partition_table=none destructive=disabled read_only=true");
                }
            },
        }
    }
    (plan, summary)
}

#[cfg(feature = "installer-target")]
/// The one SATA unit the hardware exposes to the installer. `writable` is a
/// compile-time property of the boot medium: only the installer live image
/// enables the AHCI write path. `blank` is measured from the 34-sector primary
/// and backup GPT windows, so an existing partition table is never overwritten.
#[cfg(feature = "installer-target")]
pub struct TargetInfo {
    pub sectors: u64,
    pub blank: bool,
    pub writable: bool,
}

#[cfg(feature = "installer-target")]
pub fn target_info() -> Result<TargetInfo> {
    crate::drivers::ahci::with_drive(|disk| {
        let sectors = disk.sector_count();
        let window = 34 * 512;
        if sectors < 68 {
            return Err(VfsError::NoSpace);
        }
        let mut first = vec![0u8; window];
        let mut last = vec![0u8; window];
        disk.read_sectors(0, &mut first)?;
        disk.read_sectors(sectors - 34, &mut last)?;
        Ok(TargetInfo {
            sectors,
            blank: first.iter().chain(last.iter()).all(|&byte| byte == 0),
            writable: cfg!(feature = "installer-target"),
        })
    })
    .ok_or(VfsError::Unsupported)?
}

#[cfg(feature = "installer-target")]
pub fn read_target(sector: u64, data: &mut [u8]) -> Result<()> {
    crate::drivers::ahci::with_drive(|disk| disk.read_sectors(sector, data)).ok_or(VfsError::Unsupported)?
}

#[cfg(feature = "installer-target")]
pub fn write_target(sector: u64, data: &[u8]) -> Result<()> {
    crate::drivers::ahci::with_drive(|disk| disk.write_sectors(sector, data)).ok_or(VfsError::Unsupported)?
}

#[cfg(feature = "installer-target")]
pub fn flush_target() -> Result<()> {
    crate::drivers::ahci::with_drive(|disk| disk.flush()).ok_or(VfsError::Unsupported)?
}

pub fn report_text() -> String {
    let mut text = crate::drivers::block::report_text();
    text.push_str("installer:\n");
    text.push_str(&PLAN.get().cloned().unwrap_or_else(|| String::from("not probed (no target disk)\n")));
    text
}

fn guid_text(guid: &[u8; 16]) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        u32::from_le_bytes([guid[0], guid[1], guid[2], guid[3]]),
        u16::from_le_bytes([guid[4], guid[5]]),
        u16::from_le_bytes([guid[6], guid[7]]),
        guid[8],
        guid[9],
        guid[10],
        guid[11],
        guid[12],
        guid[13],
        guid[14],
        guid[15]
    )
}
