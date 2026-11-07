//! In-memory read/write filesystem.

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::error::{Result, VfsError};
use crate::fs::{DirEntry, FileSystem, Metadata, NodeKind, SpaceInfo};
use crate::path;

/// Default capacity for file contents.
pub const DEFAULT_CAPACITY: usize = 32 * 1024 * 1024;

#[derive(Clone)]
enum Node {
    File(Vec<u8>),
    Dir(BTreeMap<String, Node>),
}

impl Node {
    fn size(&self) -> u64 {
        match self {
            Node::File(data) => data.len() as u64,
            Node::Dir(_) => 0,
        }
    }

    fn kind(&self) -> NodeKind {
        match self {
            Node::File(_) => NodeKind::File,
            Node::Dir(_) => NodeKind::Directory,
        }
    }
}

/// A RAM-backed filesystem. Contents are lost when it is dropped; nothing is
/// ever written to disk.
#[derive(Clone)]
pub struct RamFs {
    root: Node,
    used: usize,
    capacity: usize,
}

impl RamFs {
    /// Creates an empty filesystem with the default capacity.
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY)
    }

    /// Creates an empty filesystem that holds at most `capacity` bytes of file data.
    pub fn with_capacity(capacity: usize) -> Self {
        Self { root: Node::Dir(BTreeMap::new()), used: 0, capacity }
    }

    /// Bytes of file data currently stored.
    pub fn used_bytes(&self) -> usize {
        self.used
    }

    /// Maximum bytes of file data.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    fn lookup(&self, path: &str) -> Result<&Node> {
        let mut node = &self.root;
        for component in path::components(path) {
            match node {
                Node::Dir(children) => node = children.get(component).ok_or(VfsError::NotFound)?,
                Node::File(_) => return Err(VfsError::NotADirectory),
            }
        }
        Ok(node)
    }

    fn dir_mut(&mut self, path: &str) -> Result<&mut BTreeMap<String, Node>> {
        let mut node = &mut self.root;
        for component in path::components(path) {
            match node {
                Node::Dir(children) => node = children.get_mut(component).ok_or(VfsError::NotFound)?,
                Node::File(_) => return Err(VfsError::NotADirectory),
            }
        }
        match node {
            Node::Dir(children) => Ok(children),
            Node::File(_) => Err(VfsError::NotADirectory),
        }
    }
}

impl Default for RamFs {
    fn default() -> Self {
        Self::new()
    }
}

impl FileSystem for RamFs {
    fn name(&self) -> &str {
        "ramfs"
    }

    fn metadata(&self, path: &str) -> Result<Metadata> {
        let node = self.lookup(path)?;
        Ok(Metadata { kind: node.kind(), size: node.size(), read_only: false })
    }

    fn read_dir(&self, path: &str) -> Result<Vec<DirEntry>> {
        match self.lookup(path)? {
            Node::Dir(children) => {
                Ok(children.iter().map(|(name, node)| DirEntry { name: name.clone(), kind: node.kind(), size: node.size() }).collect())
            }
            Node::File(_) => Err(VfsError::NotADirectory),
        }
    }

    fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        match self.lookup(path)? {
            Node::File(data) => Ok(data.clone()),
            Node::Dir(_) => Err(VfsError::IsADirectory),
        }
    }

    fn write_file(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let (parent, name) = path::split_parent(path).ok_or(VfsError::IsADirectory)?;
        let old_len = match self.lookup(path) {
            Ok(Node::File(existing)) => existing.len(),
            Ok(Node::Dir(_)) => return Err(VfsError::IsADirectory),
            Err(VfsError::NotFound) => 0,
            Err(e) => return Err(e),
        };
        let new_used = self.used - old_len + data.len();
        if new_used > self.capacity {
            return Err(VfsError::NoSpace);
        }
        self.dir_mut(parent)?.insert(name.to_string(), Node::File(data.to_vec()));
        self.used = new_used;
        Ok(())
    }

    fn create_dir(&mut self, path: &str) -> Result<()> {
        let (parent, name) = path::split_parent(path).ok_or(VfsError::AlreadyExists)?;
        let dir = self.dir_mut(parent)?;
        if dir.contains_key(name) {
            return Err(VfsError::AlreadyExists);
        }
        dir.insert(name.to_string(), Node::Dir(BTreeMap::new()));
        Ok(())
    }

    fn remove(&mut self, path: &str) -> Result<()> {
        let (parent, name) = path::split_parent(path).ok_or(VfsError::Busy)?;
        let dir = self.dir_mut(parent)?;
        match dir.get(name) {
            None => Err(VfsError::NotFound),
            Some(Node::Dir(children)) if !children.is_empty() => Err(VfsError::DirectoryNotEmpty),
            Some(node) => {
                let freed = node.size() as usize;
                dir.remove(name);
                self.used -= freed;
                Ok(())
            }
        }
    }

    fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        if old == "/" || new == "/" {
            return Err(VfsError::Busy);
        }
        self.lookup(old)?;
        if old == new {
            return Ok(());
        }
        if new.starts_with(old) && new.as_bytes().get(old.len()) == Some(&b'/') {
            return Err(VfsError::InvalidPath);
        }
        match self.lookup(new) {
            Ok(Node::Dir(_)) => return Err(VfsError::AlreadyExists),
            Ok(Node::File(_)) if matches!(self.lookup(old)?, Node::Dir(_)) => return Err(VfsError::IsADirectory),
            Ok(_) | Err(VfsError::NotFound) => {}
            Err(e) => return Err(e),
        }
        let (old_parent, old_name) = path::split_parent(old).ok_or(VfsError::InvalidPath)?;
        let (new_parent, new_name) = path::split_parent(new).ok_or(VfsError::InvalidPath)?;
        self.dir_mut(new_parent)?;
        let node = self.dir_mut(old_parent)?.remove(old_name).ok_or(VfsError::NotFound)?;
        let replaced = self.dir_mut(new_parent)?.insert(new_name.to_string(), node);
        if let Some(Node::File(contents)) = replaced {
            self.used -= contents.len();
        }
        Ok(())
    }

    fn space(&self) -> Result<SpaceInfo> {
        Ok(SpaceInfo { total_bytes: self.capacity as u64, used_bytes: self.used as u64, persistent: false })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_write_read_roundtrip() {
        let mut fs = RamFs::new();
        fs.create_dir("/docs").unwrap();
        fs.write_file("/docs/a.txt", b"hello").unwrap();
        assert_eq!(fs.read_file("/docs/a.txt").unwrap(), b"hello");
        let meta = fs.metadata("/docs/a.txt").unwrap();
        assert_eq!((meta.kind, meta.size), (NodeKind::File, 5));
        assert_eq!(fs.metadata("/docs").unwrap().kind, NodeKind::Directory);
        assert_eq!(fs.used_bytes(), 5);
    }

    #[test]
    fn overwrite_adjusts_accounting() {
        let mut fs = RamFs::with_capacity(10);
        fs.write_file("/f", b"12345678").unwrap();
        fs.write_file("/f", b"123").unwrap();
        assert_eq!(fs.used_bytes(), 3);
        assert_eq!(fs.write_file("/g", b"12345678"), Err(VfsError::NoSpace));
        assert_eq!(fs.used_bytes(), 3);
        assert_eq!(fs.write_file("/f", b"12345678901"), Err(VfsError::NoSpace));
        assert_eq!(fs.read_file("/f").unwrap(), b"123");
    }

    #[test]
    fn errors_for_missing_and_wrong_kinds() {
        let mut fs = RamFs::new();
        fs.write_file("/f", b"x").unwrap();
        assert_eq!(fs.read_file("/missing"), Err(VfsError::NotFound));
        assert_eq!(fs.write_file("/nodir/f", b"x"), Err(VfsError::NotFound));
        assert_eq!(fs.write_file("/f/inner", b"x"), Err(VfsError::NotADirectory));
        assert_eq!(fs.read_file("/"), Err(VfsError::IsADirectory));
        assert_eq!(fs.create_dir("/f"), Err(VfsError::AlreadyExists));
        assert_eq!(fs.read_dir("/f"), Err(VfsError::NotADirectory));
        fs.create_dir("/d").unwrap();
        assert_eq!(fs.write_file("/d", b"x"), Err(VfsError::IsADirectory));
    }

    #[test]
    fn remove_rules() {
        let mut fs = RamFs::new();
        fs.create_dir("/d").unwrap();
        fs.write_file("/d/f", b"abc").unwrap();
        assert_eq!(fs.remove("/d"), Err(VfsError::DirectoryNotEmpty));
        fs.remove("/d/f").unwrap();
        assert_eq!(fs.used_bytes(), 0);
        fs.remove("/d").unwrap();
        assert_eq!(fs.remove("/d"), Err(VfsError::NotFound));
        assert_eq!(fs.remove("/"), Err(VfsError::Busy));
    }

    #[test]
    fn listing_is_sorted_and_typed() {
        let mut fs = RamFs::new();
        fs.write_file("/b", b"22").unwrap();
        fs.create_dir("/a").unwrap();
        fs.write_file("/c", b"").unwrap();
        let names: Vec<_> = fs.read_dir("/").unwrap().into_iter().map(|e| (e.name, e.kind, e.size)).collect();
        assert_eq!(
            names,
            [("a".to_string(), NodeKind::Directory, 0), ("b".to_string(), NodeKind::File, 2), ("c".to_string(), NodeKind::File, 0)]
        );
    }

    #[test]
    fn randomized_operations_preserve_data_and_accounting() {
        let mut fs = RamFs::with_capacity(4 * 1024 * 1024);
        for dir in ["/a", "/a/b", "/c"] {
            fs.create_dir(dir).unwrap();
        }
        let mut model: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut seed = 0x9E37_79B9u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let paths = ["/a/x", "/a/y", "/a/b/z", "/c/w", "/top"];
        let mut renamed = 0usize;
        for _ in 0..400 {
            // Snapshot the keys so operations that mutate the model cannot
            // invalidate the choice made for this iteration.
            let existing: Vec<String> = model.keys().cloned().collect();
            match next() % 6 {
                0 | 1 => {
                    let path = paths[(next() % paths.len() as u32) as usize];
                    let length = (next() % 300) as usize;
                    let mut data = Vec::with_capacity(length);
                    for i in 0..length {
                        data.push((i as u32 * 31 + next() % 251) as u8);
                    }
                    fs.write_file(path, &data).unwrap();
                    model.insert(path.to_string(), data);
                }
                2 => {
                    let path = paths[(next() % paths.len() as u32) as usize];
                    let length = (next() % 90) as usize;
                    let extra: Vec<u8> = (0..length).map(|i| ((i as u32) ^ (next() % 255)) as u8).collect();
                    fs.append_file(path, &extra).unwrap();
                    model.entry(path.to_string()).or_default().extend_from_slice(&extra);
                }
                3 => {
                    let path = if existing.is_empty() { String::new() } else { existing[(next() as usize) % existing.len()].clone() };
                    if !path.is_empty() {
                        fs.remove(&path).unwrap();
                        model.remove(&path).unwrap();
                    }
                }
                4 => {
                    let path = if existing.is_empty() { String::new() } else { existing[(next() as usize) % existing.len()].clone() };
                    if !path.is_empty() {
                        let new = format!("/a/renamed{renamed}");
                        renamed += 1;
                        fs.rename(&path, &new).unwrap();
                        let data = model.remove(&path).unwrap();
                        model.insert(new, data);
                    }
                }
                _ => {
                    let path = if existing.is_empty() { String::new() } else { existing[(next() as usize) % existing.len()].clone() };
                    if !path.is_empty() {
                        let size = (next() % 400) as u64;
                        fs.truncate(&path, size).unwrap();
                        model.get_mut(&path).unwrap().resize(size as usize, 0);
                    }
                }
            }
            assert_eq!(fs.used_bytes(), model.values().map(Vec::len).sum::<usize>(), "used-byte accounting drifted");
            for (path, expected) in &model {
                assert_eq!(&fs.read_file(path).unwrap(), expected, "contents of {path}");
            }
            let mut expected: Vec<String> =
                model.keys().filter_map(|p| p.strip_prefix("/a/")).filter(|rest| !rest.contains('/')).map(String::from).collect();
            expected.push(String::from("b"));
            expected.sort();
            let listing: Vec<String> = fs.read_dir("/a").unwrap().into_iter().map(|entry| entry.name).collect();
            assert_eq!(listing, expected, "directory listing matches the model");
        }
    }

    #[test]
    fn append_creates_and_extends() {
        let mut fs = RamFs::new();
        fs.append_file("/log", b"one\n").unwrap();
        fs.append_file("/log", b"two\n").unwrap();
        assert_eq!(fs.read_file("/log").unwrap(), b"one\ntwo\n");
        assert_eq!(fs.used_bytes(), 8);
    }
}
