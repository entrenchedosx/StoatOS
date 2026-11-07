//! Synchronous filesystem facade. Each syscall validates its own user buffers.
use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use tiger_rt::protocol::{DirRecord, FileInfo};
use tiger_vfs::{DirEntry, Metadata, NodeKind, Result, SpaceInfo, VfsError};

const CHUNK: usize = 64 * 1024;
/// Whole-file shell commands are bounded; use read_at for larger streaming I/O.
const MAX_FILE: usize = 16 * 1024 * 1024;

pub struct UserFs;
pub fn with<R>(f: impl FnOnce(&mut UserFs) -> R) -> R {
    f(&mut UserFs)
}
fn error(error: tiger_rt::Error) -> VfsError {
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
    let info = tiger_rt::stat(path).map_err(error)?;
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
fn staging_path(path: &str, pid: usize) -> String {
    let suffix = format!(".tiger-save-{pid}");
    let Some((parent, name)) = tiger_vfs::path::split_parent(path) else {
        return format!("{path}{suffix}");
    };
    let keep = tiger_vfs::path::MAX_NAME.saturating_sub(suffix.len()).max(1);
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
        let empty = DirRecord::default();
        // ABI v2 limits one listing to the 64 KiB transfer bound (240 records).
        let mut records = alloc::vec![empty; CHUNK / core::mem::size_of::<DirRecord>()];
        match tiger_rt::read_dir(path, &mut records) {
            Ok(count) if count <= records.len() => records[..count]
                .iter()
                .map(|record| {
                    if record.kind > 1 || record.name_len as usize > record.name.len() {
                        return Err(VfsError::Io);
                    }
                    let name = core::str::from_utf8(&record.name[..record.name_len as usize]).map_err(|_| VfsError::Io)?;
                    tiger_vfs::path::validate_name(name).map_err(|_| VfsError::Io)?;
                    Ok(DirEntry { name: name.to_string(), kind: node_kind(record.kind), size: record.size })
                })
                .collect(),
            Err(e) => Err(error(e)),
            _ => Err(VfsError::Io),
        }
    }
    pub fn read_at(&self, path: &str, output: &mut [u8], offset: u64) -> Result<usize> {
        if output.len() > CHUNK {
            return Err(VfsError::InvalidPath);
        }
        let count = tiger_rt::read_at(path, offset, output).map_err(error)?;
        if count > output.len() { Err(VfsError::Io) } else { Ok(count) }
    }
    pub fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        if path.starts_with("/sys/") {
            // Generated files are snapshots of changing kernel state. Capture
            // one complete result instead of separately statting and reading.
            let mut result = alloc::vec![0u8; CHUNK];
            let count = tiger_rt::read_file(path, &mut result).map_err(error)?;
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
        let mut result = alloc::vec![0; m.size as usize];
        let mut offset = 0;
        while offset < result.len() {
            let end = (offset + CHUNK).min(result.len());
            let read = self.read_at(path, &mut result[offset..end], offset as u64)?;
            if read == 0 {
                result.truncate(offset);
                break;
            }
            offset += read;
        }
        Ok(result)
    }
    pub fn write_at(&mut self, path: &str, data: &[u8], offset: u64) -> Result<usize> {
        if data.len() > CHUNK {
            return Err(VfsError::InvalidPath);
        }
        let count = tiger_rt::write_at(path, offset, data).map_err(error)?;
        if count > data.len() { Err(VfsError::Io) } else { Ok(count) }
    }
    pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<()> {
        if data.len() > MAX_FILE {
            return Err(VfsError::NoSpace);
        }
        if data.len() <= CHUNK {
            let written = tiger_rt::write_file(path, data).map_err(error)?;
            if written != data.len() {
                return Err(VfsError::Io);
            }
        } else {
            // Large writes use a sibling staging file and atomic filesystem rename.
            // The original remains intact if an allocation or sector write fails.
            let temporary = staging_path(path, tiger_rt::pid());
            tiger_rt::write_file(&temporary, &[]).map_err(error)?;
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
    /// Appends atomically by rebuilding the file and replacing it through the
    /// staged write path. A failure leaves the previous contents intact instead
    /// of truncating or half-extending them. The whole-file bound applies because
    /// the existing contents are read into memory first.
    pub fn append_file(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let existing = match self.read_file(path) {
            Ok(bytes) => bytes,
            Err(VfsError::NotFound) => Vec::new(),
            Err(e) => return Err(e),
        };
        let total = existing.len().checked_add(data.len()).ok_or(VfsError::NoSpace)?;
        if total > MAX_FILE {
            return Err(VfsError::NoSpace);
        }
        let mut combined = existing;
        combined.extend_from_slice(data);
        self.write_file(path, &combined)
    }
    pub fn create_dir(&mut self, path: &str) -> Result<()> {
        tiger_rt::mkdir(path).map_err(error)
    }
    pub fn create_dir_all(&mut self, path: &str) -> Result<()> {
        let mut current = String::new();
        for component in tiger_vfs::path::components(path) {
            current.push('/');
            current.push_str(component);
            match self.create_dir(&current) {
                Ok(()) => {}
                Err(VfsError::AlreadyExists) if self.is_dir(&current) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    pub fn remove(&mut self, path: &str) -> Result<()> {
        tiger_rt::remove(path).map_err(error)
    }
    pub fn remove_all(&mut self, path: &str) -> Result<()> {
        if self.is_dir(path) {
            for entry in self.read_dir(path)? {
                self.remove_all(&tiger_vfs::path::join(path, &entry.name))?;
            }
        }
        self.remove(path)
    }
    pub fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        tiger_rt::rename(old, new).map_err(error)
    }
    pub fn truncate(&mut self, path: &str, size: u64) -> Result<()> {
        tiger_rt::truncate(path, size).map_err(error)
    }
    pub fn sync(&mut self) -> Result<()> {
        tiger_rt::sync().map_err(error)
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
            tiger_util::human::bytes(space.used_bytes),
            tiger_util::human::bytes(space.total_bytes)
        ),
        Err(e) => format!("Storage unavailable: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staging_names_fit_the_component_limit() {
        let long = format!("/home/tiger/{}.txt", "é".repeat(200));
        let staged = staging_path(&long, 7);
        let name = staged.rsplit('/').next().unwrap();
        assert!(name.len() <= tiger_vfs::path::MAX_NAME, "staging name is {} bytes", name.len());
        assert!(staged.starts_with("/home/tiger/"));
        assert!(staged.ends_with(".tiger-save-7"));
        assert_eq!(staging_path("/home/a.txt", 3), "/home/a.txt.tiger-save-3");
        // A name shortened to a single multi-byte character still truncates on
        // a character boundary and stays valid.
        assert_eq!(staging_path("/h/é", 1), "/h/é.tiger-save-1");
    }

    #[test]
    fn storage_errors_remain_distinct() {
        assert_eq!(error(tiger_rt::Error(-28)), VfsError::NoSpace);
        assert_eq!(error(tiger_rt::Error(-5)), VfsError::Io);
        assert_eq!(error(tiger_rt::Error(-30)), VfsError::ReadOnly);
    }
}
