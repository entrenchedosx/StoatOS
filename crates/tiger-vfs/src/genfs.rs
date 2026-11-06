//! Read-only filesystem whose files are produced on demand.
//!
//! The kernel mounts one of these as `/sys` so that live system information
//! (memory statistics, uptime, CPU, display mode) can be read with the same
//! `cat`/Files/Notes tooling as ordinary files.

use alloc::string::String;
use alloc::vec::Vec;

use crate::error::{Result, VfsError};
use crate::fs::{DirEntry, FileSystem, Metadata, NodeKind};

/// Produces the current contents of one generated file.
pub type Generator = fn() -> String;

/// A flat, read-only directory of generated files.
pub struct GeneratedFs {
    name: &'static str,
    files: Vec<(&'static str, Generator)>,
}

impl GeneratedFs {
    /// Creates an empty filesystem called `name`.
    pub fn new(name: &'static str) -> Self {
        Self { name, files: Vec::new() }
    }

    /// Adds a file; entries are listed in name order regardless of insert order.
    pub fn with_file(mut self, name: &'static str, generator: Generator) -> Self {
        self.files.push((name, generator));
        self.files.sort_by_key(|(n, _)| *n);
        self
    }

    fn find(&self, path: &str) -> Result<Option<Generator>> {
        if path == "/" {
            return Ok(None);
        }
        let name = path.strip_prefix('/').ok_or(VfsError::InvalidPath)?;
        if name.contains('/') {
            // Anything below a generated file is "inside a file".
            let first = name.split('/').next().unwrap_or("");
            return if self.files.iter().any(|(n, _)| *n == first) {
                Err(VfsError::NotADirectory)
            } else {
                Err(VfsError::NotFound)
            };
        }
        self.files
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, g)| Some(*g))
            .ok_or(VfsError::NotFound)
    }
}

impl FileSystem for GeneratedFs {
    fn name(&self) -> &str {
        self.name
    }

    fn metadata(&self, path: &str) -> Result<Metadata> {
        Ok(match self.find(path)? {
            None => Metadata { kind: NodeKind::Directory, size: 0, read_only: true },
            Some(generate) => Metadata { kind: NodeKind::File, size: generate().len() as u64, read_only: true },
        })
    }

    fn read_dir(&self, path: &str) -> Result<Vec<DirEntry>> {
        match self.find(path)? {
            None => Ok(self
                .files
                .iter()
                .map(|(name, generate)| DirEntry {
                    name: String::from(*name),
                    kind: NodeKind::File,
                    size: generate().len() as u64,
                })
                .collect()),
            Some(_) => Err(VfsError::NotADirectory),
        }
    }

    fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        match self.find(path)? {
            None => Err(VfsError::IsADirectory),
            Some(generate) => Ok(generate().into_bytes()),
        }
    }

    fn write_file(&mut self, _path: &str, _data: &[u8]) -> Result<()> {
        Err(VfsError::ReadOnly)
    }

    fn create_dir(&mut self, _path: &str) -> Result<()> {
        Err(VfsError::ReadOnly)
    }

    fn remove(&mut self, _path: &str) -> Result<()> {
        Err(VfsError::ReadOnly)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    fn sample() -> GeneratedFs {
        GeneratedFs::new("sysfs")
            .with_file("version", || "TigerOS 1\n".to_string())
            .with_file("answer", || "42\n".to_string())
    }

    #[test]
    fn lists_files_sorted_with_sizes() {
        let fs = sample();
        let entries = fs.read_dir("/").unwrap();
        assert_eq!(entries[0].name, "answer");
        assert_eq!(entries[0].size, 3);
        assert_eq!(entries[1].name, "version");
    }

    #[test]
    fn reads_generated_content() {
        let fs = sample();
        assert_eq!(fs.read_file("/answer").unwrap(), b"42\n");
        assert_eq!(fs.read_file("/"), Err(VfsError::IsADirectory));
        assert_eq!(fs.read_file("/nope"), Err(VfsError::NotFound));
        assert_eq!(fs.read_file("/answer/x"), Err(VfsError::NotADirectory));
    }

    #[test]
    fn is_read_only() {
        let mut fs = sample();
        assert_eq!(fs.write_file("/answer", b"1"), Err(VfsError::ReadOnly));
        assert_eq!(fs.create_dir("/d"), Err(VfsError::ReadOnly));
        assert_eq!(fs.remove("/answer"), Err(VfsError::ReadOnly));
        assert!(fs.metadata("/answer").unwrap().read_only);
    }
}
