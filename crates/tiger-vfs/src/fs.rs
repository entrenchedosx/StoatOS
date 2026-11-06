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

/// Creates `path` and any missing parent directories (like `mkdir -p`).
pub fn create_dir_all(fs: &mut dyn FileSystem, path: &str) -> Result<()> {
    let mut current = String::new();
    for component in crate::path::components(path) {
        current.push('/');
        current.push_str(component);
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
