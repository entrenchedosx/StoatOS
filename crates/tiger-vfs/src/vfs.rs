//! The mount table: combines several [`FileSystem`]s into one namespace.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::error::{Result, VfsError};
use crate::fs::{DirEntry, FileSystem, Metadata, NodeKind, SpaceInfo};
use crate::path;

struct Mount {
    point: String,
    fs: Box<dyn FileSystem>,
}

/// A namespace built from mounted filesystems.
///
/// Every path handed to the methods below must be absolute and normalised
/// (see [`path::normalize`]).
#[derive(Default)]
pub struct Vfs {
    mounts: Vec<Mount>,
}

impl Vfs {
    /// Creates an empty namespace. Mount a root filesystem at `/` first.
    pub fn new() -> Self {
        Self::default()
    }

    /// Mounts `fs` at `point`.
    ///
    /// The first mount must be the root (`/`). Later mount points must lie
    /// inside an existing directory; the mount-point directory is created in
    /// the filesystem below if it does not exist yet.
    pub fn mount(&mut self, point: &str, fs: Box<dyn FileSystem>) -> Result<()> {
        let point = path::normalize("/", point)?;
        if self.mounts.iter().any(|m| m.point == point) {
            return Err(VfsError::AlreadyExists);
        }
        if self.mounts.is_empty() {
            if point != "/" {
                return Err(VfsError::InvalidPath);
            }
        } else {
            if point == "/" {
                return Err(VfsError::AlreadyExists);
            }
            match self.metadata(&point) {
                Ok(m) if m.kind == NodeKind::Directory => {}
                Ok(_) => return Err(VfsError::NotADirectory),
                Err(VfsError::NotFound) => self.create_dir(&point)?,
                Err(e) => return Err(e),
            }
        }
        self.mounts.push(Mount { point, fs });
        Ok(())
    }

    /// Lists `(mount point, filesystem name)` pairs.
    pub fn mounts(&self) -> impl Iterator<Item = (&str, &str)> {
        self.mounts.iter().map(|m| (m.point.as_str(), m.fs.name()))
    }

    /// Finds the mount owning `path` and the path relative to that filesystem.
    fn find_mount(&self, path: &str) -> Result<(usize, String)> {
        let mut best: Option<(usize, usize)> = None; // (index, mount point length)
        for (i, m) in self.mounts.iter().enumerate() {
            let owns = m.point == "/" || path == m.point || (path.starts_with(m.point.as_str()) && path.as_bytes()[m.point.len()] == b'/');
            if owns && best.is_none_or(|(_, len)| m.point.len() >= len) {
                best = Some((i, m.point.len()));
            }
        }
        let (index, len) = best.ok_or(VfsError::NotFound)?;
        let inner = if self.mounts[index].point == "/" {
            path.to_string()
        } else if path.len() == len {
            "/".to_string()
        } else {
            path[len..].to_string()
        };
        Ok((index, inner))
    }

    fn is_mount_point(&self, path: &str) -> bool {
        path != "/" && self.mounts.iter().any(|m| m.point == path)
    }

    pub fn metadata(&self, path: &str) -> Result<Metadata> {
        let (i, inner) = self.find_mount(path)?;
        self.mounts[i].fs.metadata(&inner)
    }

    /// Whether `path` exists.
    pub fn exists(&self, path: &str) -> bool {
        self.metadata(path).is_ok()
    }

    /// Whether `path` is an existing directory.
    pub fn is_dir(&self, path: &str) -> bool {
        self.metadata(path).is_ok_and(|m| m.kind == NodeKind::Directory)
    }

    /// Lists a directory, including mount points directly beneath it.
    pub fn read_dir(&self, path: &str) -> Result<Vec<DirEntry>> {
        let (i, inner) = self.find_mount(path)?;
        let mut entries = self.mounts[i].fs.read_dir(&inner)?;
        for m in &self.mounts {
            if let Some((parent, name)) = path::split_parent(&m.point)
                && parent == path
                && !entries.iter().any(|e| e.name == name)
            {
                entries.push(DirEntry { name: name.to_string(), kind: NodeKind::Directory, size: 0 });
            }
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    pub fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        let (i, inner) = self.find_mount(path)?;
        self.mounts[i].fs.read_file(&inner)
    }

    pub fn read_at(&self, path: &str, output: &mut [u8], offset: u64) -> Result<usize> {
        let (i, inner) = self.find_mount(path)?;
        self.mounts[i].fs.read_at(&inner, output, offset)
    }

    pub fn write_at(&mut self, path: &str, data: &[u8], offset: u64) -> Result<usize> {
        if self.is_mount_point(path) {
            return Err(VfsError::IsADirectory);
        }
        let (i, inner) = self.find_mount(path)?;
        self.mounts[i].fs.write_at(&inner, data, offset)
    }

    pub fn truncate(&mut self, path: &str, size: u64) -> Result<()> {
        if self.is_mount_point(path) {
            return Err(VfsError::IsADirectory);
        }
        let (i, inner) = self.find_mount(path)?;
        self.mounts[i].fs.truncate(&inner, size)
    }

    /// Renames within a mount. Cross-mount moves require an explicit copy.
    pub fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        if self.is_mount_point(old) || self.is_mount_point(new) {
            return Err(VfsError::Busy);
        }
        let (i, old) = self.find_mount(old)?;
        let (j, new) = self.find_mount(new)?;
        if i != j {
            return Err(VfsError::Unsupported);
        }
        self.mounts[i].fs.rename(&old, &new)
    }

    pub fn sync(&mut self) -> Result<()> {
        for mount in &mut self.mounts {
            mount.fs.sync()?;
        }
        Ok(())
    }

    pub fn space(&self, path: &str) -> Result<SpaceInfo> {
        let (i, _) = self.find_mount(path)?;
        self.mounts[i].fs.space()
    }

    /// Reads a file as UTF-8 text, replacing invalid sequences.
    pub fn read_to_string(&self, path: &str) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.read_file(path)?).into_owned())
    }

    pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<()> {
        if self.is_mount_point(path) {
            return Err(VfsError::IsADirectory);
        }
        let (i, inner) = self.find_mount(path)?;
        self.mounts[i].fs.write_file(&inner, data)
    }

    pub fn append_file(&mut self, path: &str, data: &[u8]) -> Result<()> {
        if self.is_mount_point(path) {
            return Err(VfsError::IsADirectory);
        }
        let (i, inner) = self.find_mount(path)?;
        self.mounts[i].fs.append_file(&inner, data)
    }

    pub fn create_dir(&mut self, path: &str) -> Result<()> {
        if self.is_mount_point(path) {
            return Err(VfsError::AlreadyExists);
        }
        let (i, inner) = self.find_mount(path)?;
        self.mounts[i].fs.create_dir(&inner)
    }

    /// Creates `path` and missing parents.
    pub fn create_dir_all(&mut self, path: &str) -> Result<()> {
        let mut current = String::new();
        for component in path::components(path) {
            current.push('/');
            current.push_str(component);
            match self.create_dir(&current) {
                Ok(()) | Err(VfsError::AlreadyExists) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Removes a file or empty directory.
    pub fn remove(&mut self, path: &str) -> Result<()> {
        if self.is_mount_point(path) {
            return Err(VfsError::Busy);
        }
        let (i, inner) = self.find_mount(path)?;
        self.mounts[i].fs.remove(&inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::genfs::GeneratedFs;
    use crate::ramfs::RamFs;

    fn setup() -> Vfs {
        let mut vfs = Vfs::new();
        vfs.mount("/", Box::new(RamFs::new())).unwrap();
        vfs.create_dir("/home").unwrap();
        vfs.write_file("/home/note.txt", b"note").unwrap();
        vfs.mount("/sys", Box::new(GeneratedFs::new("sysfs").with_file("answer", || "42\n".to_string()))).unwrap();
        vfs
    }

    #[test]
    fn routes_to_the_owning_filesystem() {
        let vfs = setup();
        assert_eq!(vfs.read_file("/home/note.txt").unwrap(), b"note");
        assert_eq!(vfs.read_file("/sys/answer").unwrap(), b"42\n");
        assert_eq!(vfs.metadata("/sys").unwrap().kind, NodeKind::Directory);
        let mounts: Vec<_> = vfs.mounts().collect();
        assert_eq!(mounts, [("/", "ramfs"), ("/sys", "sysfs")]);
    }

    #[test]
    fn mount_point_appears_in_parent_listing() {
        let vfs = setup();
        let names: Vec<_> = vfs.read_dir("/").unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["home", "sys"]);
    }

    #[test]
    fn writes_to_readonly_mount_fail() {
        let mut vfs = setup();
        assert_eq!(vfs.write_file("/sys/x", b"1"), Err(VfsError::ReadOnly));
        assert_eq!(vfs.remove("/sys"), Err(VfsError::Busy));
        assert_eq!(vfs.write_file("/sys", b"1"), Err(VfsError::IsADirectory));
    }

    #[test]
    fn prefix_match_respects_component_boundaries() {
        let mut vfs = setup();
        // "/system" must not be routed to the "/sys" mount.
        vfs.create_dir("/system").unwrap();
        vfs.write_file("/system/f", b"x").unwrap();
        assert_eq!(vfs.read_file("/system/f").unwrap(), b"x");
    }

    #[test]
    fn mount_validation() {
        let mut vfs = Vfs::new();
        assert_eq!(vfs.mount("/sys", Box::new(RamFs::new())), Err(VfsError::InvalidPath));
        vfs.mount("/", Box::new(RamFs::new())).unwrap();
        assert_eq!(vfs.mount("/", Box::new(RamFs::new())), Err(VfsError::AlreadyExists));
        vfs.write_file("/file", b"x").unwrap();
        assert_eq!(vfs.mount("/file", Box::new(RamFs::new())), Err(VfsError::NotADirectory));
    }

    #[test]
    fn create_dir_all_builds_chain() {
        let mut vfs = setup();
        vfs.create_dir_all("/a/b/c").unwrap();
        assert!(vfs.is_dir("/a/b/c"));
        vfs.create_dir_all("/a/b/c").unwrap();
        assert!(!vfs.exists("/a/b/c/d"));
    }

    #[test]
    fn partial_io_truncate_atomic_replace_and_capacity_route_to_mount() {
        let mut vfs = setup();
        vfs.write_at("/home/note.txt", b"hello", 6).unwrap();
        let mut output = [0; 8];
        assert_eq!(vfs.read_at("/home/note.txt", &mut output, 3).unwrap(), 8);
        assert_eq!(&output, b"e\0\0hello");
        vfs.truncate("/home/note.txt", 7).unwrap();
        assert_eq!(vfs.read_file("/home/note.txt").unwrap(), b"note\0\0h");
        vfs.write_file("/home/staged", b"replacement").unwrap();
        vfs.rename("/home/staged", "/home/note.txt").unwrap();
        assert_eq!(vfs.read_file("/home/note.txt").unwrap(), b"replacement");
        assert_eq!(vfs.space("/home").unwrap().used_bytes, 11);
        assert!(!vfs.space("/home").unwrap().persistent);
        assert_eq!(vfs.rename("/home/note.txt", "/sys/answer"), Err(VfsError::Unsupported));
        assert_eq!(vfs.rename("/sys", "/home/new"), Err(VfsError::Busy));
        assert_eq!(vfs.write_at("/sys/answer", b"x", 0), Err(VfsError::ReadOnly));
        vfs.sync().unwrap();
    }
}
