//! The filesystem trait and the types it exchanges.

use alloc::string::String;
use alloc::vec::Vec;

use crate::error::{Result, VfsError};

/// What a path refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    File,
    Directory,
}

/// Information about a file or directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metadata {
    pub kind: NodeKind,
    /// Size in bytes (0 for directories).
    pub size: u64,
    pub read_only: bool,
}

/// One entry of a directory listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub kind: NodeKind,
    pub size: u64,
}

/// Capacity of the owning mount; RAM mounts explicitly report volatile storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpaceInfo {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub persistent: bool,
}

/// Creates `path` and any missing parent directories (like `mkdir -p`).
pub fn create_dir_all(fs: &mut dyn FileSystem, path: &str) -> Result<()> {
    let mut current = String::new();
    for component in crate::path::components(path) {
        current.push('/');
        current.push_str(component);
        // A writable mount can still protect its root (`mkdir /home` is
        // EACCES even when it already exists), so skip directories that are
        // already there instead of treating that refusal as a read-only tree.
        if fs.metadata(&current).is_ok_and(|meta| meta.kind == NodeKind::Directory) {
            continue;
        }
        match fs.create_dir(&current) {
            Ok(()) => {}
            Err(VfsError::AlreadyExists) => {
                if fs.metadata(&current)?.kind != NodeKind::Directory {
                    return Err(VfsError::NotADirectory);
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// A mountable filesystem.
///
/// All paths are absolute **within this filesystem** (the mount table strips
/// the mount prefix) and already normalised: they start with `/`, have no
/// empty, `.` or `..` components and no trailing slash except for the root.
pub trait FileSystem: Send {
    /// Short name of the filesystem type (`"ramfs"`, `"sysfs"`, ...).
    fn name(&self) -> &str;

    /// Looks up a path.
    fn metadata(&self, path: &str) -> Result<Metadata>;

    /// Lists a directory, sorted by name.
    fn read_dir(&self, path: &str) -> Result<Vec<DirEntry>>;

    /// Reads a whole file.
    fn read_file(&self, path: &str) -> Result<Vec<u8>>;

    /// Creates or truncates a file. The parent directory must exist.
    fn write_file(&mut self, path: &str, data: &[u8]) -> Result<()>;

    /// Creates a directory. The parent directory must exist.
    fn create_dir(&mut self, path: &str) -> Result<()>;

    /// Removes a file or an empty directory.
    fn remove(&mut self, path: &str) -> Result<()>;

    /// Reads at an offset. Returns zero at EOF. Disk filesystems override this
    /// fallback so a small read does not allocate a whole file.
    fn read_at(&self, path: &str, output: &mut [u8], offset: u64) -> Result<usize> {
        let contents = self.read_file(path)?;
        let start = usize::try_from(offset).unwrap_or(usize::MAX).min(contents.len());
        let count = output.len().min(contents.len() - start);
        output[..count].copy_from_slice(&contents[start..start + count]);
        Ok(count)
    }

    /// Writes at an offset, zero-filling a gap and creating a missing file.
    fn write_at(&mut self, path: &str, data: &[u8], offset: u64) -> Result<usize> {
        let mut contents = match self.read_file(path) {
            Ok(contents) => contents,
            Err(VfsError::NotFound) => Vec::new(),
            Err(e) => return Err(e),
        };
        let start = usize::try_from(offset).map_err(|_| VfsError::NoSpace)?;
        let end = start.checked_add(data.len()).ok_or(VfsError::NoSpace)?;
        // Bound the allocation before asking alloc to grow the temporary file.
        if end as u64 > self.space()?.total_bytes {
            return Err(VfsError::NoSpace);
        }
        contents.resize(contents.len().max(end), 0);
        contents[start..end].copy_from_slice(data);
        self.write_file(path, &contents)?;
        Ok(data.len())
    }

    fn truncate(&mut self, path: &str, size: u64) -> Result<()> {
        if size > self.space()?.total_bytes {
            return Err(VfsError::NoSpace);
        }
        let mut contents = self.read_file(path)?;
        let size = usize::try_from(size).map_err(|_| VfsError::NoSpace)?;
        contents.resize(size, 0);
        self.write_file(path, &contents)
    }

    /// Filesystems implement rename atomically, or explicitly decline it.
    fn rename(&mut self, _old: &str, _new: &str) -> Result<()> {
        Err(VfsError::Unsupported)
    }

    fn sync(&mut self) -> Result<()> {
        Ok(())
    }

    fn space(&self) -> Result<SpaceInfo> {
        Ok(SpaceInfo { total_bytes: crate::ramfs::DEFAULT_CAPACITY as u64, used_bytes: 0, persistent: false })
    }

    /// Appends to a file, creating it if necessary.
    fn append_file(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let mut contents = match self.read_file(path) {
            Ok(existing) => existing,
            Err(VfsError::NotFound) => Vec::new(),
            Err(e) => return Err(e),
        };
        contents.extend_from_slice(data);
        self.write_file(path, &contents)
    }
}
