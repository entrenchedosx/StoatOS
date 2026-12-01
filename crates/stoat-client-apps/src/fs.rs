//! Synchronous filesystem facade. Each syscall validates its own user buffers.
use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use stoat_rt::protocol::{DirRecord, FileInfo};
use stoat_vfs::{DirEntry, Metadata, NodeKind, Result, SpaceInfo, VfsError};

const CHUNK: usize = 64 * 1024;
/// Whole-file shell commands are bounded; use read_at for larger streaming I/O.
const MAX_FILE: usize = 24 * 1024 * 1024;

pub struct UserFs;
pub fn with<R>(f: impl FnOnce(&mut UserFs) -> R) -> R {
    f(&mut UserFs)
}

/// The publishers whose signatures the package installer accepts, read from the
/// read-only trust file. An absent, unreadable or malformed file trusts nobody,
/// so installation is refused rather than silently unverified. The kernel has
/// the same function over its own VFS.
pub fn trusted_publishers() -> stoat_pkg::TrustedPublishers {
    let parsed = with(|fs| fs.read_file(stoat_pkg::TRUST_FILE))
        .map_err(|error| format!("{error}"))
        .and_then(|bytes| String::from_utf8(bytes).map_err(|_| String::from("not UTF-8")))
        .and_then(|text| stoat_pkg::TrustedPublishers::parse(&text));
    match parsed {
        Ok(trust) => trust,
        Err(error) => {
            crate::log::info!("pkg", "no trusted publishers ({}: {error}); package installation is disabled", stoat_pkg::TRUST_FILE);
            stoat_pkg::TrustedPublishers::new()
        }
    }
}
fn error(error: stoat_rt::Error) -> VfsError {
    match error.0 {
        -2 => VfsError::NotFound,
        -20 => VfsError::NotADirectory,
        -21 => VfsError::IsADirectory,
        -17 => VfsError::AlreadyExists,
        -22 | -14 | -36 => VfsError::InvalidPath,
        -39 => VfsError::DirectoryNotEmpty,
        -30 | -13 => VfsError::ReadOnly,
        -28 | -12 | -75 => VfsError::NoSpace,
        -95 | -38 => VfsError::Unsupported,
        -16 => VfsError::Busy,
        _ => VfsError::Io,
    }
}
fn stat(path: &str) -> Result<FileInfo> {
    let info = stoat_rt::stat(path).map_err(error)?;
    if info.kind > 1 {
        return Err(VfsError::Io);
    }
    Ok(info)
}
fn node_kind(value: u32) -> NodeKind {
    if value == 1 { NodeKind::Directory } else { NodeKind::File }
}

/// Sibling staging path for an atomic large save. The final component is
/// shortened on a character boundary so `name + suffix` stays inside the
/// filesystem's 255-byte component limit; otherwise saving a long-named large
/// file would fail before the atomic rename could protect the original.
fn decode_dir_record(record: &DirRecord) -> Result<DirEntry> {
    if record.kind > 1 || record.name_len as usize > record.name.len() {
        return Err(VfsError::Io);
    }
    let name = core::str::from_utf8(&record.name[..record.name_len as usize]).map_err(|_| VfsError::Io)?;
    stoat_vfs::path::validate_name(name).map_err(|_| VfsError::Io)?;
    Ok(DirEntry { name: name.to_string(), kind: node_kind(record.kind), size: record.size })
}

/// Collects a directory through the paged READ_AT interface. Each page re-lists
/// the directory in the kernel, so entries added or removed during iteration can
/// shift later pages; this is a best-effort walk, not a stable snapshot.
fn read_dir_pages(mut fetch: impl FnMut(u64, &mut [DirRecord]) -> Result<usize>) -> Result<Vec<DirEntry>> {
    let capacity = CHUNK / core::mem::size_of::<DirRecord>();
    let mut records = alloc::vec![DirRecord::default(); capacity];
    let mut entries = Vec::new();
    let mut offset = 0u64;
    loop {
        let count = fetch(offset, &mut records)?;
        if count > records.len() {
            return Err(VfsError::Io);
        }
        if count == 0 {
            break;
        }
        for record in &records[..count] {
            entries.push(decode_dir_record(record)?);
        }
        offset += (count * core::mem::size_of::<DirRecord>()) as u64;
        // The kernel returns full records and a short page only at end-of-dir.
        if count < records.len() {
            break;
        }
    }
    Ok(entries)
}

fn merge_append(existing: &[u8], data: &[u8], limit: usize) -> Result<Vec<u8>> {
    let total = existing.len().checked_add(data.len()).ok_or(VfsError::NoSpace)?;
    if total > limit {
        return Err(VfsError::NoSpace);
    }
    let mut combined = Vec::with_capacity(total);
    combined.extend_from_slice(existing);
    combined.extend_from_slice(data);
    Ok(combined)
}

fn staging_path(path: &str, pid: usize) -> String {
    let suffix = format!(".stoat-save-{pid}");
    let Some((parent, name)) = stoat_vfs::path::split_parent(path) else {
        return format!("{path}{suffix}");
    };
    let keep = stoat_vfs::path::MAX_NAME.saturating_sub(suffix.len()).max(1);
    let mut end = name.len().min(keep);
    while end > 0 && !name.is_char_boundary(end) {
        end -= 1;
    }
    format!("{parent}/{}{suffix}", &name[..end])
}

impl UserFs {
    pub fn metadata(&self, path: &str) -> Result<Metadata> {
        stat(path).map(|m| Metadata { kind: node_kind(m.kind), size: m.size, read_only: m.read_only != 0 })
    }
    pub fn space(&self, path: &str) -> Result<SpaceInfo> {
        stat(path).map(|m| SpaceInfo { total_bytes: m.capacity, used_bytes: m.used, persistent: m.persistent != 0 })
    }
    pub fn exists(&self, path: &str) -> bool {
        self.metadata(path).is_ok()
    }
    pub fn is_dir(&self, path: &str) -> bool {
        self.metadata(path).is_ok_and(|m| m.kind == NodeKind::Directory)
    }
    pub fn read_dir(&self, path: &str) -> Result<Vec<DirEntry>> {
        read_dir_pages(|offset, records| stoat_rt::read_dir_page(path, offset, records).map_err(error))
    }
    pub fn read_at(&self, path: &str, output: &mut [u8], offset: u64) -> Result<usize> {
        if output.len() > CHUNK {
            return Err(VfsError::InvalidPath);
        }
        let count = stoat_rt::read_at(path, offset, output).map_err(error)?;
        if count > output.len() { Err(VfsError::Io) } else { Ok(count) }
    }
    pub fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        if path.starts_with("/sys/") {
            // Generated files are snapshots of changing kernel state. Capture
            // one complete result instead of separately statting and reading.
            let mut result = alloc::vec![0u8; CHUNK];
            let count = stoat_rt::read_file(path, &mut result).map_err(error)?;
            if count > result.len() {
                return Err(VfsError::Io);
            }
            result.truncate(count);
            return Ok(result);
        }
        let m = self.metadata(path)?;
        if m.kind == NodeKind::Directory {
            return Err(VfsError::IsADirectory);
        }
        if m.size > MAX_FILE as u64 {
            return Err(VfsError::NoSpace);
        }
        // READ_FILE accepts one whole-file read up to the large-file bound; a
        // 64 KiB chunk loop here costs one deferred kernel job per chunk and is
        // visibly slow for the 18 MB JavaScript shell.
        let mut result = alloc::vec![0; m.size as usize];
        let read = stoat_rt::read_file(path, &mut result).map_err(error)?;
        if read > result.len() {
            return Err(VfsError::Io);
        }
        result.truncate(read);
        Ok(result)
    }
    pub fn write_at(&mut self, path: &str, data: &[u8], offset: u64) -> Result<usize> {
        if data.len() > CHUNK {
            return Err(VfsError::InvalidPath);
        }
        let count = stoat_rt::write_at(path, offset, data).map_err(error)?;
        if count > data.len() { Err(VfsError::Io) } else { Ok(count) }
    }
    pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<()> {
        if data.len() > MAX_FILE {
            return Err(VfsError::NoSpace);
        }
        if data.len() <= CHUNK {
            let written = stoat_rt::write_file(path, data).map_err(error)?;
            if written != data.len() {
                return Err(VfsError::Io);
            }
        } else {
            // Large writes use a sibling staging file and atomic filesystem rename.
            // The original remains intact if an allocation or sector write fails.
            let temporary = staging_path(path, stoat_rt::pid());
            stoat_rt::write_file(&temporary, &[]).map_err(error)?;
            let staged = (|| {
                for (i, chunk) in data.chunks(CHUNK).enumerate() {
                    if self.write_at(&temporary, chunk, (i * CHUNK) as u64)? != chunk.len() {
                        return Err(VfsError::Io);
                    }
                }
                self.rename(&temporary, path)
            })();
            if staged.is_err() {
                let _ = self.remove(&temporary);
            }
            staged?;
        }
        self.sync()
    }
    /// Appends by rebuilding the file and replacing it through the staged write
    /// path. A failure while staging or renaming leaves the previous contents
    /// intact instead of truncating or half-extending them. The whole-file bound
    /// applies because the existing contents are read into memory first.
    ///
    /// This is not a cross-process atomic append: two processes appending to the
    /// same file concurrently can still lose one update (read-modify-write). The
    /// staged rename protects against partial content, not lost updates.
    pub fn append_file(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let existing = match self.read_file(path) {
            Ok(bytes) => bytes,
            Err(VfsError::NotFound) => Vec::new(),
            Err(e) => return Err(e),
        };
        let combined = merge_append(&existing, data, MAX_FILE)?;
        self.write_file(path, &combined)
    }
    pub fn create_dir(&mut self, path: &str) -> Result<()> {
        stoat_rt::mkdir(path).map_err(error)
    }
    pub fn create_dir_all(&mut self, path: &str) -> Result<()> {
        let mut current = String::new();
        for component in stoat_vfs::path::components(path) {
            current.push('/');
            current.push_str(component);
            // The kernel refuses to even "create" a protected root such as /home
            // (EACCES, before it looks whether it exists), so existing
            // directories are skipped instead of tried.
            if self.is_dir(&current) {
                continue;
            }
            match self.create_dir(&current) {
                Ok(()) => {}
                Err(VfsError::AlreadyExists) if self.is_dir(&current) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    pub fn remove(&mut self, path: &str) -> Result<()> {
        stoat_rt::remove(path).map_err(error)
    }
    pub fn remove_all(&mut self, path: &str) -> Result<()> {
        if self.is_dir(path) {
            for entry in self.read_dir(path)? {
                self.remove_all(&stoat_vfs::path::join(path, &entry.name))?;
            }
        }
        self.remove(path)
    }
    pub fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        stoat_rt::rename(old, new).map_err(error)
    }
    pub fn truncate(&mut self, path: &str, size: u64) -> Result<()> {
        stoat_rt::truncate(path, size).map_err(error)
    }
    pub fn sync(&mut self) -> Result<()> {
        stoat_rt::sync().map_err(error)
    }
    pub fn mounts(&self) -> alloc::vec::IntoIter<(String, String)> {
        let contents = self.read_file("/sys/mounts").unwrap_or_default();
        String::from_utf8_lossy(&contents)
            .lines()
            .filter_map(|line| line.split_once(" on "))
            .map(|(kind, path)| (path.to_string(), kind.to_string()))
            .collect::<Vec<_>>()
            .into_iter()
    }
}

pub fn storage_description() -> String {
    match with(|v| v.space("/home")) {
        Ok(space) => format!(
            "{} /home; {} used / {} capacity",
            if space.persistent { "Persistent" } else { "Volatile" },
            stoat_util::human::bytes(space.used_bytes),
            stoat_util::human::bytes(space.total_bytes)
        ),
        Err(e) => format!("Storage unavailable: {e}"),
    }
}

impl stoat_pkg::Storage for UserFs {
    fn metadata(&self, path: &str) -> Result<Metadata> {
        UserFs::metadata(self, path)
    }
    fn read_dir(&self, path: &str) -> Result<Vec<DirEntry>> {
        UserFs::read_dir(self, path)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        UserFs::read_file(self, path)
    }
    fn write_file(&mut self, path: &str, data: &[u8]) -> Result<()> {
        UserFs::write_file(self, path, data)
    }
    fn create_dir_all(&mut self, path: &str) -> Result<()> {
        UserFs::create_dir_all(self, path)
    }
    fn remove(&mut self, path: &str) -> Result<()> {
        UserFs::remove(self, path)
    }
    fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        UserFs::rename(self, old, new)
    }
    fn space(&self, path: &str) -> Result<SpaceInfo> {
        UserFs::space(self, path)
    }
    fn sync(&mut self) -> Result<()> {
        UserFs::sync(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dir_record(name: &str, kind: u32, size: u64) -> DirRecord {
        let mut record = DirRecord { kind, size, name_len: name.len() as u32, ..Default::default() };
        record.name[..name.len()].copy_from_slice(name.as_bytes());
        record
    }

    fn paged(entries: &[DirRecord], per_page: usize) -> impl FnMut(u64, &mut [DirRecord]) -> Result<usize> + '_ {
        move |offset, output| {
            let start = (offset as usize) / core::mem::size_of::<DirRecord>();
            if start >= entries.len() {
                return Ok(0);
            }
            let count = per_page.min(output.len()).min(entries.len() - start);
            output[..count].copy_from_slice(&entries[start..start + count]);
            Ok(count)
        }
    }

    #[test]
    fn pagination_covers_zero_one_and_boundary_counts() {
        for &count in &[0usize, 1, 240, 241, 500, 1000] {
            let records: Vec<DirRecord> = (0..count).map(|i| dir_record(&format!("f{i:04}"), 0, i as u64)).collect();
            let entries = read_dir_pages(paged(&records, 240)).unwrap();
            assert_eq!(entries.len(), count, "{count} entries");
            for (i, entry) in entries.iter().enumerate() {
                assert_eq!(entry.name, format!("f{i:04}"));
                assert_eq!(entry.size, i as u64);
                assert_eq!(entry.kind, NodeKind::File);
            }
        }
    }

    #[test]
    fn pagination_rejects_malformed_records_and_fetch_errors() {
        let mut record = dir_record("ok", 0, 0);
        assert_eq!(decode_dir_record(&record).unwrap().name, "ok");
        record.kind = 2;
        assert_eq!(decode_dir_record(&record), Err(VfsError::Io));
        record.kind = 0;
        record.name_len = 257;
        assert_eq!(decode_dir_record(&record), Err(VfsError::Io));
        record.name_len = 2;
        record.name[0] = 0xFF;
        assert_eq!(decode_dir_record(&record), Err(VfsError::Io));
        let failing = |_: u64, _: &mut [DirRecord]| Err::<usize, VfsError>(VfsError::Io);
        assert_eq!(read_dir_pages(failing).unwrap_err(), VfsError::Io);
        let overflowing = |_: u64, _: &mut [DirRecord]| Ok::<usize, VfsError>(9999);
        assert_eq!(read_dir_pages(overflowing).unwrap_err(), VfsError::Io);
    }

    #[test]
    fn append_merges_within_bound_and_refuses_oversize() {
        assert_eq!(merge_append(b"", b"abc", 10).unwrap().as_slice(), b"abc");
        assert_eq!(merge_append(b"one", b"two", 10).unwrap().as_slice(), b"onetwo");
        assert_eq!(merge_append(b"abc", b"", 3).unwrap().as_slice(), b"abc");
        assert_eq!(merge_append(b"", b"", 0).unwrap().as_slice(), b"");
        assert_eq!(merge_append(b"abc", b"de", 4), Err(VfsError::NoSpace));
        let original = [1u8, 2, 3];
        assert!(merge_append(&original, &[4, 5], 4).is_err());
        assert_eq!(original, [1, 2, 3], "a refused append leaves the source untouched");
    }

    #[test]
    fn staging_names_fit_the_component_limit() {
        let long = format!("/home/stoat/{}.txt", "é".repeat(200));
        let staged = staging_path(&long, 7);
        let name = staged.rsplit('/').next().unwrap();
        assert!(name.len() <= stoat_vfs::path::MAX_NAME, "staging name is {} bytes", name.len());
        assert!(staged.starts_with("/home/stoat/"));
        assert!(staged.ends_with(".stoat-save-7"));
        assert_eq!(staging_path("/home/a.txt", 3), "/home/a.txt.stoat-save-3");
        // A name shortened to a single multi-byte character still truncates on
        // a character boundary and stays valid.
        assert_eq!(staging_path("/h/é", 1), "/h/é.stoat-save-1");
    }

    #[test]
    fn storage_errors_remain_distinct() {
        assert_eq!(error(stoat_rt::Error(-28)), VfsError::NoSpace);
        assert_eq!(error(stoat_rt::Error(-5)), VfsError::Io);
        assert_eq!(error(stoat_rt::Error(-30)), VfsError::ReadOnly);
    }
}
