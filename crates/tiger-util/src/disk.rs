//! Read-only MBR/GPT parsing for installation-target discovery.
//!
//! This module never writes. It validates the structures it is given and
//! returns only complete, checksummed records; malformed or truncated tables
//! are rejected rather than partially interpreted. The kernel supplies sector
//! bytes read from a block device.

use alloc::string::String;
use alloc::vec::Vec;

pub const SECTOR_SIZE: usize = 512;
pub const GPT_HEADER_LEN: usize = 92;

/// EFI System Partition type GUID, stored in GPT mixed-endian byte order.
pub const ESP_TYPE_GUID: [u8; 16] = [0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MbrPartition {
    pub bootable: bool,
    pub kind: u8,
    pub start_lba: u32,
    pub sectors: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GptPartition {
    pub type_guid: [u8; 16],
    pub unique_guid: [u8; 16],
    pub first_lba: u64,
    pub last_lba: u64,
    pub attributes: u64,
    pub name: String,
}

impl GptPartition {
    pub fn is_esp(&self) -> bool {
        self.type_guid == ESP_TYPE_GUID
    }

    pub fn sectors(&self) -> u64 {
        self.last_lba.saturating_sub(self.first_lba).saturating_add(1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gpt {
    pub disk_guid: [u8; 16],
    pub header_lba: u64,
    pub alternate_lba: u64,
    pub first_usable_lba: u64,
    pub last_usable_lba: u64,
    pub partitions: Vec<GptPartition>,
}

/// CRC-32 (IEEE 802.3), used by GPT headers and entry arrays.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(offset..offset + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(offset..offset + 4)?.try_into().ok()?))
}

fn u64_at(data: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(data.get(offset..offset + 8)?.try_into().ok()?))
}

/// Parses the four legacy MBR slots. A missing boot signature is not an MBR.
pub fn parse_mbr(disk: &[u8]) -> Option<Vec<MbrPartition>> {
    if disk.len() < SECTOR_SIZE || disk[510] != 0x55 || disk[511] != 0xaa {
        return None;
    }
    let mut partitions = Vec::new();
    for index in 0..4 {
        let base = 446 + index * 16;
        let kind = disk[base + 4];
        if kind == 0 {
            continue;
        }
        partitions.push(MbrPartition {
            bootable: disk[base] == 0x80,
            kind,
            start_lba: u32_at(disk, base + 8)?,
            sectors: u32_at(disk, base + 12)?,
        });
    }
    Some(partitions)
}

/// Parses a primary GPT from a disk-sized byte slice beginning at LBA 0.
pub fn parse_gpt(disk: &[u8]) -> Option<Gpt> {
    parse_gpt_with_sectors(disk, (disk.len() / SECTOR_SIZE) as u64)
}

/// Parses a GPT prefix when the caller knows the device's total sector count
/// but has only read the primary header and entry array. Only the bytes present
/// in `disk` are accessed; `disk_sectors` bounds the on-disk metadata.
pub fn parse_gpt_with_sectors(disk: &[u8], disk_sectors: u64) -> Option<Gpt> {
    if disk.len() < 2 * SECTOR_SIZE || disk_sectors < 2 {
        return None;
    }
    let header = disk.get(SECTOR_SIZE..SECTOR_SIZE + GPT_HEADER_LEN)?;
    if &header[0..8] != b"EFI PART" {
        return None;
    }
    let revision = u32_at(header, 8)?;
    if revision >> 16 != 1 {
        return None;
    }
    let header_size = u32_at(header, 12)? as usize;
    if !(GPT_HEADER_LEN..=SECTOR_SIZE).contains(&header_size) {
        return None;
    }
    if disk.len() < SECTOR_SIZE + header_size {
        return None;
    }
    let stored_crc = u32_at(header, 16)?;
    let mut checked = [0u8; SECTOR_SIZE];
    checked[..header_size].copy_from_slice(disk.get(SECTOR_SIZE..SECTOR_SIZE + header_size)?);
    checked[16..20].fill(0);
    if crc32(&checked[..header_size]) != stored_crc {
        return None;
    }
    let header_lba = u64_at(header, 24)?;
    let alternate_lba = u64_at(header, 32)?;
    let first_usable_lba = u64_at(header, 40)?;
    let last_usable_lba = u64_at(header, 48)?;
    if last_usable_lba >= disk_sectors || alternate_lba >= disk_sectors {
        return None;
    }
    let entries_lba = u64_at(header, 72)?;
    let count = u32_at(header, 80)? as usize;
    let entry_size = u32_at(header, 84)? as usize;
    let entries_crc = u32_at(header, 88)?;
    if header_lba != 1 || first_usable_lba > last_usable_lba || count == 0 || count > 128 {
        return None;
    }
    if entry_size < 128 || !entry_size.is_power_of_two() || entry_size > 4096 {
        return None;
    }
    let byte_len = count.checked_mul(entry_size)?;
    let entries_start = usize::try_from(entries_lba).ok()?.checked_mul(SECTOR_SIZE)?;
    let entries_end = entries_start.checked_add(byte_len)?;
    let entries = disk.get(entries_start..entries_end)?;
    if crc32(entries) != entries_crc {
        return None;
    }
    let mut partitions = Vec::new();
    for index in 0..count {
        let entry = entries.get(index * entry_size..index * entry_size + 128)?;
        let mut type_guid = [0u8; 16];
        type_guid.copy_from_slice(&entry[0..16]);
        if type_guid == [0; 16] {
            continue;
        }
        let mut unique_guid = [0u8; 16];
        unique_guid.copy_from_slice(&entry[16..32]);
        let first_lba = u64_at(entry, 32)?;
        let last_lba = u64_at(entry, 40)?;
        if first_lba > last_lba || first_lba < first_usable_lba || last_lba > last_usable_lba {
            return None;
        }
        let attributes = u64_at(entry, 48)?;
        let mut name = Vec::new();
        for unit in 0..36 {
            let value = u16_at(entry, 56 + unit * 2)?;
            if value == 0 {
                break;
            }
            name.push(value);
        }
        partitions.push(GptPartition { type_guid, unique_guid, first_lba, last_lba, attributes, name: String::from_utf16_lossy(&name) });
    }
    let mut disk_guid = [0u8; 16];
    disk_guid.copy_from_slice(header.get(56..72)?);
    Some(Gpt { disk_guid, header_lba, alternate_lba, first_usable_lba, last_usable_lba, partitions })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn put_u32(data: &mut [u8], offset: usize, value: u32) {
        data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u64(data: &mut [u8], offset: usize, value: u64) {
        data[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn gpt_disk() -> Vec<u8> {
        let mut disk = vec![0u8; 4096 * SECTOR_SIZE];
        disk[510] = 0x55;
        disk[511] = 0xaa;
        disk[446 + 4] = 0xee;
        put_u32(&mut disk, 446 + 8, 1);
        put_u32(&mut disk, 446 + 12, 4095);
        let mut entries = vec![0u8; 128 * 128];
        entries[0..16].copy_from_slice(&ESP_TYPE_GUID);
        entries[16..32].copy_from_slice(&[0x11; 16]);
        put_u64(&mut entries, 32, 2048);
        put_u64(&mut entries, 40, 4095);
        for (i, unit) in "TigerOS System".encode_utf16().enumerate() {
            entries[56 + i * 2..58 + i * 2].copy_from_slice(&unit.to_le_bytes());
        }
        let entries_crc = crc32(&entries);
        disk[2 * SECTOR_SIZE..2 * SECTOR_SIZE + entries.len()].copy_from_slice(&entries);
        let h = &mut disk[SECTOR_SIZE..SECTOR_SIZE + GPT_HEADER_LEN];
        h[0..8].copy_from_slice(b"EFI PART");
        put_u32(h, 8, 0x0001_0000);
        put_u32(h, 12, GPT_HEADER_LEN as u32);
        put_u64(h, 24, 1);
        put_u64(h, 32, 4095);
        put_u64(h, 40, 34);
        put_u64(h, 48, 4095);
        h[56..72].copy_from_slice(&[0x22; 16]);
        put_u64(h, 72, 2);
        put_u32(h, 80, 128);
        put_u32(h, 84, 128);
        put_u32(h, 88, entries_crc);
        let crc = crc32(&disk[SECTOR_SIZE..SECTOR_SIZE + GPT_HEADER_LEN]);
        put_u32(&mut disk, SECTOR_SIZE + 16, crc);
        disk
    }

    #[test]
    fn valid_gpt_and_esp() {
        let disk = gpt_disk();
        let gpt = parse_gpt(&disk).expect("valid GPT");
        assert_eq!(gpt.disk_guid, [0x22; 16]);
        assert_eq!(gpt.partitions.len(), 1);
        assert!(gpt.partitions[0].is_esp());
        assert_eq!(gpt.partitions[0].name, "TigerOS System");
        assert_eq!(gpt.partitions[0].sectors(), 2048);
        let prefix = parse_gpt_with_sectors(&disk[..34 * SECTOR_SIZE], 4096).expect("prefix parse");
        assert_eq!(prefix.partitions.len(), 1);
    }

    #[test]
    fn malformed_gpt_is_rejected() {
        let valid = gpt_disk();
        assert!(parse_gpt(&valid[..1024]).is_none());
        let mut bad = valid.clone();
        bad[SECTOR_SIZE + GPT_HEADER_LEN - 1] ^= 1;
        assert!(parse_gpt(&bad).is_none());
        let mut bad = valid.clone();
        bad[2 * SECTOR_SIZE + 40] ^= 1;
        assert!(parse_gpt(&bad).is_none());
        let mut bad = valid;
        put_u32(&mut bad, SECTOR_SIZE + 80, 129);
        assert!(parse_gpt(&bad).is_none());
    }

    #[test]
    fn mbr_slots_are_bounded() {
        let mut disk = vec![0u8; SECTOR_SIZE];
        disk[510] = 0x55;
        disk[511] = 0xaa;
        disk[446] = 0x80;
        disk[446 + 4] = 0x0c;
        put_u32(&mut disk, 446 + 8, 2048);
        put_u32(&mut disk, 446 + 12, 4096);
        let partitions = parse_mbr(&disk).expect("valid MBR");
        assert_eq!(partitions.len(), 1);
        assert!(partitions[0].bootable);
        assert_eq!((partitions[0].start_lba, partitions[0].sectors), (2048, 4096));
        disk[511] = 0;
        assert!(parse_mbr(&disk).is_none());
    }
}
