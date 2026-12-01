//! Stoat Snapshot FS v1: two bounded, checksummed ustar snapshots on a block device.
//!
//! This intentionally small format reuses the tested RAM filesystem and ustar
//! parser. Mutations commit synchronously before reporting success. Alternating
//! banks and ordered flushes recover from some interrupted writes, but this is
//! NOT a promise of crash consistency or power-loss durability on every device.

use alloc::format;
use alloc::vec::Vec;

use crate::fs::{DirEntry, FileSystem, Metadata, NodeKind, SpaceInfo};
use crate::ramfs::RamFs;
use crate::{Result, VfsError, tar};

pub const SECTOR_SIZE: usize = 512;
const MAGIC: &[u8; 8] = b"STOSNAP1";
const LEGACY_MAGIC: &[u8; 8] = b"TGRSNAP1";

pub(crate) fn has_magic(header: &[u8]) -> bool {
    header.starts_with(MAGIC) || header.starts_with(LEGACY_MAGIC)
}
const MAX_ARCHIVE: usize = 4 * 1024 * 1024;

/// Synchronous 512-byte block device. Implementations must bound requests and
/// retain DMA memory until the device can no longer access it.
pub trait BlockDevice: Send {
    fn sector_count(&self) -> u64;
    fn read_sector(&mut self, sector: u64, data: &mut [u8; SECTOR_SIZE]) -> Result<()>;
    fn write_sector(&mut self, sector: u64, data: &[u8; SECTOR_SIZE]) -> Result<()>;
    /// Sector-aligned transfers. Default implementations retain compatibility
    /// with simple test devices; transports can batch bounded DMA requests.
    fn read_sectors(&mut self, sector: u64, data: &mut [u8]) -> Result<()> {
        if !data.len().is_multiple_of(SECTOR_SIZE)
            || sector.checked_add((data.len() / SECTOR_SIZE) as u64).is_none_or(|end| end > self.sector_count())
        {
            return Err(VfsError::Io);
        }
        for (i, part) in data.as_chunks_mut::<SECTOR_SIZE>().0.iter_mut().enumerate() {
            self.read_sector(sector + i as u64, part)?;
        }
        Ok(())
    }
    fn write_sectors(&mut self, sector: u64, data: &[u8]) -> Result<()> {
        if !data.len().is_multiple_of(SECTOR_SIZE)
            || sector.checked_add((data.len() / SECTOR_SIZE) as u64).is_none_or(|end| end > self.sector_count())
        {
            return Err(VfsError::Io);
        }
        for (i, part) in data.as_chunks::<SECTOR_SIZE>().0.iter().enumerate() {
            self.write_sector(sector + i as u64, part)?;
        }
        Ok(())
    }
    /// Returns Unsupported if stable-storage flushing cannot be requested.
    fn flush(&mut self) -> Result<()>;
}

pub struct SnapshotFs<D: BlockDevice> {
    device: D,
    tree: RamFs,
    bank_sectors: u64,
    generation: u64,
    active: usize,
    poisoned: bool,
}

/// Bytes available for one snapshot bank. Device capacities are firmware or
/// partition data, so the arithmetic must not assume they fit comfortably in
/// a `u64`; a wrapped capacity would turn a malformed device into an
/// out-of-bounds-sized format decision.
fn bank_capacity(bank_sectors: u64) -> Option<u64> {
    bank_sectors.checked_sub(1)?.checked_mul(SECTOR_SIZE as u64)
}

impl<D: BlockDevice> SnapshotFs<D> {
    /// Mount existing snapshots. Initialise only an entirely zeroed pair of
    /// headers; an unknown or corrupt volume is never silently reformatted.
    pub fn mount(mut device: D, seed: RamFs) -> Result<Self> {
        let bank_sectors = device.sector_count() / 2;
        if bank_sectors < 16 {
            return Err(VfsError::NoSpace);
        }
        let mut headers = [[0; SECTOR_SIZE]; 2];
        device.read_sector(0, &mut headers[0])?;
        device.read_sector(bank_sectors, &mut headers[1])?;
        let blank = headers.iter().all(|h| h.iter().all(|&b| b == 0));
        let mut best: Option<(u64, usize, RamFs)> = None;
        for (bank, h) in headers.iter().enumerate() {
            let Some((generation, length, checksum)) = decode_header(h, bank_sectors) else { continue };
            // A corrupt header must not reach the infallible allocator: on a
            // low-memory boot that would abort the kernel instead of skipping
            // the bank.
            let mut bytes = Vec::new();
            let padded = length.div_ceil(SECTOR_SIZE).checked_mul(SECTOR_SIZE).ok_or(VfsError::NoSpace)?;
            bytes.try_reserve_exact(padded).map_err(|_| VfsError::NoSpace)?;
            bytes.resize(padded, 0);
            let mut failed = false;
            for (i, sector) in bytes.as_chunks_mut::<SECTOR_SIZE>().0.iter_mut().enumerate() {
                if device.read_sector(bank as u64 * bank_sectors + 1 + i as u64, sector).is_err() {
                    failed = true;
                    break;
                }
            }
            if failed || crc32(&bytes[..length]) != checksum {
                continue;
            }
            let mut tree = RamFs::with_capacity(MAX_ARCHIVE);
            if tar::unpack(&bytes[..length], &mut tree).is_err() {
                continue;
            }
            if best.as_ref().is_none_or(|(previous, _, _)| generation > *previous) {
                best = Some((generation, bank, tree));
            }
        }
        if let Some((generation, active, tree)) = best {
            return Ok(Self { device, tree, bank_sectors, generation, active, poisoned: false });
        }
        if !blank {
            return Err(VfsError::Io);
        }
        let mut fs = Self { device, tree: seed, bank_sectors, generation: 0, active: 1, poisoned: false };
        fs.commit()?;
        Ok(fs)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn commit(&mut self) -> Result<()> {
        if self.poisoned {
            return Err(VfsError::Io);
        }
        // The limit is enforced while the tree is walked: a tree larger than
        // the bank fails with ENOSPC instead of first materialising an archive
        // many times the volume's size in kernel memory.
        let mut archive = tar::Builder::with_limit(MAX_ARCHIVE);
        archive_tree(&self.tree, "/", &mut archive)?;
        let bytes = archive.finish().map_err(archive_error)?;
        let capacity = bank_capacity(self.bank_sectors).ok_or(VfsError::NoSpace)?;
        if bytes.len() > MAX_ARCHIVE || bytes.len() as u64 > capacity {
            return Err(VfsError::NoSpace);
        }
        let generation = self.generation.checked_add(1).ok_or(VfsError::NoSpace)?;
        let bank = 1 - self.active;
        let result = (|| {
            for (i, sector) in bytes.as_chunks::<SECTOR_SIZE>().0.iter().enumerate() {
                self.device.write_sector(bank as u64 * self.bank_sectors + 1 + i as u64, sector)?;
            }
            self.device.flush()?;
            let mut header = [0; SECTOR_SIZE];
            header[..8].copy_from_slice(MAGIC);
            header[8..12].copy_from_slice(&1u32.to_le_bytes());
            header[16..24].copy_from_slice(&generation.to_le_bytes());
            header[24..32].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
            header[32..36].copy_from_slice(&crc32(&bytes).to_le_bytes());
            let checksum = crc32(&header[..36]);
            header[36..40].copy_from_slice(&checksum.to_le_bytes());
            self.device.write_sector(bank as u64 * self.bank_sectors, &header)?;
            self.device.flush()
        })();
        if let Err(error) = result {
            // A completion/flush error can leave an indeterminate newest bank.
            // Refuse further mutations until remount instead of overwriting it.
            self.poisoned = true;
            return Err(error);
        }
        self.generation = generation;
        self.active = bank;
        Ok(())
    }

    fn mutate(&mut self, f: impl FnOnce(&mut RamFs) -> Result<()>) -> Result<()> {
        if self.poisoned {
            return Err(VfsError::Io);
        }
        let previous = self.tree.clone();
        f(&mut self.tree)?;
        if let Err(error) = self.commit() {
            self.tree = previous;
            return Err(error);
        }
        Ok(())
    }
}

/// Maps an archive-builder failure onto the filesystem error the caller sees:
/// a size or memory limit is `NoSpace`, a name problem is `InvalidPath`.
fn archive_error(error: tar::TarError) -> VfsError {
    match error {
        tar::TarError::TooLarge | tar::TarError::OutOfMemory => VfsError::NoSpace,
        _ => VfsError::InvalidPath,
    }
}

fn archive_tree(fs: &RamFs, path: &str, archive: &mut tar::Builder) -> Result<()> {
    for entry in fs.read_dir(path)? {
        let child = if path == "/" { format!("/{}", entry.name) } else { format!("{path}/{}", entry.name) };
        match entry.kind {
            NodeKind::Directory => {
                archive.add_dir(&child, 0o755).map_err(archive_error)?;
                archive_tree(fs, &child, archive)?;
            }
            NodeKind::File => archive.add_file(&child, 0o644, &fs.read_file(&child)?).map_err(archive_error)?,
        }
    }
    Ok(())
}

fn decode_header(h: &[u8; SECTOR_SIZE], bank_sectors: u64) -> Option<(u64, usize, u32)> {
    if !has_magic(h)
        || u32::from_le_bytes(h[8..12].try_into().ok()?) != 1
        || crc32(&h[..36]) != u32::from_le_bytes(h[36..40].try_into().ok()?)
    {
        return None;
    }
    let generation = u64::from_le_bytes(h[16..24].try_into().ok()?);
    let length = u64::from_le_bytes(h[24..32].try_into().ok()?);
    if generation == 0 || length < 1024 || length > MAX_ARCHIVE as u64 || length > bank_capacity(bank_sectors)? {
        return None;
    }
    Some((generation, length as usize, u32::from_le_bytes(h[32..36].try_into().ok()?)))
}

/// IEEE CRC-32, used for headers and complete archive payloads.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320u32 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

impl<D: BlockDevice> FileSystem for SnapshotFs<D> {
    fn name(&self) -> &str {
        "stoat-snapshot-v1"
    }
    fn metadata(&self, path: &str) -> Result<Metadata> {
        self.tree.metadata(path)
    }
    fn read_dir(&self, path: &str) -> Result<Vec<DirEntry>> {
        self.tree.read_dir(path)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        self.tree.read_file(path)
    }
    fn write_file(&mut self, path: &str, data: &[u8]) -> Result<()> {
        self.mutate(|tree| tree.write_file(path, data))
    }
    fn create_dir(&mut self, path: &str) -> Result<()> {
        self.mutate(|tree| tree.create_dir(path))
    }
    fn remove(&mut self, path: &str) -> Result<()> {
        self.mutate(|tree| tree.remove(path))
    }
    fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        self.mutate(|tree| tree.rename(old, new))
    }
    fn sync(&mut self) -> Result<()> {
        if self.poisoned {
            return Err(VfsError::Io);
        }
        self.device.flush()
    }
    fn space(&self) -> Result<SpaceInfo> {
        Ok(SpaceInfo {
            total_bytes: (MAX_ARCHIVE as u64).min(bank_capacity(self.bank_sectors).ok_or(VfsError::NoSpace)?),
            used_bytes: self.tree.used_bytes() as u64,
            persistent: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct Disk {
        bytes: Arc<Mutex<Vec<[u8; 512]>>>,
        fail_after: Option<usize>,
        writes: usize,
        flush_error: bool,
    }
    impl Disk {
        fn new() -> Self {
            Self { bytes: Arc::new(Mutex::new(vec![[0; 512]; 256])), fail_after: None, writes: 0, flush_error: false }
        }
    }
    struct HugeDisk;
    impl BlockDevice for HugeDisk {
        fn sector_count(&self) -> u64 {
            u64::MAX
        }
        fn read_sector(&mut self, _s: u64, b: &mut [u8; 512]) -> Result<()> {
            *b = [0; 512];
            Ok(())
        }
        fn write_sector(&mut self, _s: u64, _b: &[u8; 512]) -> Result<()> {
            Ok(())
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }

    impl BlockDevice for Disk {
        fn sector_count(&self) -> u64 {
            self.bytes.lock().unwrap().len() as u64
        }
        fn read_sector(&mut self, s: u64, b: &mut [u8; 512]) -> Result<()> {
            *b = *self.bytes.lock().unwrap().get(s as usize).ok_or(VfsError::Io)?;
            Ok(())
        }
        fn write_sector(&mut self, s: u64, b: &[u8; 512]) -> Result<()> {
            if self.fail_after.is_some_and(|n| self.writes >= n) {
                return Err(VfsError::Io);
            }
            self.writes += 1;
            *self.bytes.lock().unwrap().get_mut(s as usize).ok_or(VfsError::Io)? = *b;
            Ok(())
        }
        fn flush(&mut self) -> Result<()> {
            if self.flush_error { Err(VfsError::Io) } else { Ok(()) }
        }
    }

    #[test]
    fn files_and_deletion_survive_remount() {
        let disk = Disk::new();
        let mut fs = SnapshotFs::mount(disk.clone(), RamFs::new()).unwrap();
        fs.create_dir("/docs").unwrap();
        fs.write_file("/docs/note", b"first").unwrap();
        fs.append_file("/docs/note", b" second").unwrap();
        fs.write_file("/gone", b"delete me").unwrap();
        fs.remove("/gone").unwrap();
        drop(fs);
        let fs = SnapshotFs::mount(disk, RamFs::new()).unwrap();
        assert_eq!(fs.read_file("/docs/note").unwrap(), b"first second");
        assert_eq!(fs.read_file("/gone"), Err(VfsError::NotFound));
    }

    #[test]
    fn corrupt_newest_falls_back_to_previous_and_unknown_volume_is_refused() {
        let disk = Disk::new();
        let mut fs = SnapshotFs::mount(disk.clone(), RamFs::new()).unwrap();
        fs.write_file("/note", b"old").unwrap();
        fs.write_file("/note", b"new").unwrap();
        let active = fs.active;
        drop(fs);
        disk.bytes.lock().unwrap()[active * 128 + 1][0] ^= 1;
        let fs = SnapshotFs::mount(disk, RamFs::new()).unwrap();
        assert_eq!(fs.read_file("/note").unwrap(), b"old");
        let unknown = Disk::new();
        unknown.bytes.lock().unwrap()[0][0] = 42;
        assert!(matches!(SnapshotFs::mount(unknown, RamFs::new()), Err(VfsError::Io)));
    }

    #[test]
    fn failed_write_rolls_back_memory_and_preserves_previous_bank() {
        let disk = Disk::new();
        let mut fs = SnapshotFs::mount(disk.clone(), RamFs::new()).unwrap();
        fs.write_file("/note", b"stable").unwrap();
        fs.device.fail_after = Some(fs.device.writes + 1);
        assert_eq!(fs.write_file("/note", &[1; 2048]), Err(VfsError::Io));
        assert_eq!(fs.read_file("/note").unwrap(), b"stable");
        assert_eq!(fs.write_file("/later", b"x"), Err(VfsError::Io));
        let fs = SnapshotFs::mount(disk, RamFs::new()).unwrap();
        assert_eq!(fs.read_file("/note").unwrap(), b"stable");
    }

    #[test]
    fn full_volume_rejects_without_losing_existing_file() {
        let mut fs = SnapshotFs::mount(Disk::new(), RamFs::new()).unwrap();
        fs.write_file("/note", b"stable").unwrap();
        assert_eq!(fs.write_file("/big", &[1; 65536]), Err(VfsError::NoSpace));
        assert_eq!(fs.read_file("/note").unwrap(), b"stable");
        fs.write_file("/small", b"still writable").unwrap();
        assert_eq!(crc32(b"123456789"), 0xcbf43926);
    }

    #[test]
    fn flush_failure_is_not_reported_as_a_successful_save() {
        let disk = Disk::new();
        let mut fs = SnapshotFs::mount(disk.clone(), RamFs::new()).unwrap();
        fs.write_file("/note", b"flushed").unwrap();
        fs.device.flush_error = true;
        assert_eq!(fs.write_file("/note", b"not flushed"), Err(VfsError::Io));
        assert_eq!(fs.read_file("/note").unwrap(), b"flushed");
        drop(fs);
        let fs = SnapshotFs::mount(disk, RamFs::new()).unwrap();
        assert_eq!(fs.read_file("/note").unwrap(), b"flushed");
    }

    #[test]
    fn huge_device_capacity_is_refused_without_overflowing() {
        // A device that claims more sectors than a u64 byte count can express
        // must not wrap the bank-capacity multiplication into a tiny value.
        assert!(matches!(SnapshotFs::mount(HugeDisk, RamFs::new()), Err(VfsError::NoSpace)));
    }

    #[test]
    fn malformed_lengths_are_rejected_before_allocating_or_reading_payload() {
        let disk = Disk::new();
        let mut h = [0; SECTOR_SIZE];
        h[..8].copy_from_slice(MAGIC);
        h[8..12].copy_from_slice(&1u32.to_le_bytes());
        h[16..24].copy_from_slice(&1u64.to_le_bytes());
        h[24..32].copy_from_slice(&u64::MAX.to_le_bytes());
        let checksum = crc32(&h[..36]);
        h[36..40].copy_from_slice(&checksum.to_le_bytes());
        disk.bytes.lock().unwrap()[0] = h;
        assert!(matches!(SnapshotFs::mount(disk, RamFs::new()), Err(VfsError::Io)));
    }

    #[test]
    fn corrupted_images_never_panic_on_mount() {
        let disk = Disk::new();
        let mut fs = SnapshotFs::mount(disk.clone(), RamFs::new()).unwrap();
        fs.create_dir("/docs").unwrap();
        fs.write_file("/docs/note", b"content").unwrap();
        drop(fs);
        let original = disk.bytes.lock().unwrap().clone();
        let mut state = 0x51ed_270bu32;
        for round in 0..400usize {
            let mut image = original.clone();
            for _ in 0..1 + round % 6 {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let sector = (state as usize) % image.len();
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                image[sector][(state as usize) % SECTOR_SIZE] = (state >> 16) as u8;
            }
            let damaged = Disk { bytes: Arc::new(Mutex::new(image)), fail_after: None, writes: 0, flush_error: false };
            // Either a valid older generation mounts or the volume is refused;
            // neither may panic or allocate an unbounded archive.
            let _ = SnapshotFs::mount(damaged, RamFs::new());
        }
    }
}
