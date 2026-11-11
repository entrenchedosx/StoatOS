//! The TigerOS application package (`.tapp`) format and the transactional
//! installer behind it.
//!
//! A package is one file: a manifest, a table of files with their SHA-256
//! digests and sizes, the file contents, and a trailing digest over everything
//! before it. [`parse`] checks all of that (and that the executable is a
//! static x86-64 ELF the loader accepts) before anything touches a disk.
//!
//! **A digest is integrity, not trust.** It detects corruption and truncation;
//! it says nothing about who made the package. Packages are unsigned and the
//! publisher string is a claim, not a verified identity, and the UI says so.
//! Installed applications run with no special privileges, so a package
//! cannot request any: a manifest that lists a capability is refused.
//!
//! Installed applications live in `/home/tiger/Applications/<id>/`. The
//! directory itself is the registry: an application is installed exactly when
//! that directory holds a valid `manifest`, which is written last, inside a
//! staging directory that is then renamed into place. A power cut or a full
//! disk therefore leaves either the old application or nothing, never a
//! half-installed one registered as valid.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

pub mod icon;

use sha2::{Digest, Sha256};
use tiger_vfs::{NodeKind, VfsError};

/// Where installed applications live.
pub const APPLICATIONS: &str = "/home/tiger/Applications";
/// Per-application persistent data, kept across upgrades and uninstalls.
pub const APP_DATA: &str = "/home/tiger/AppData";
/// Scratch space for installs and removals; emptied by [`recover`].
pub const STAGING: &str = "/home/tiger/Applications/.staging";
/// The manifest's name inside an installed application's directory.
pub const MANIFEST_FILE: &str = "manifest";

pub const MAGIC: &[u8; 8] = b"TIGERAPP";
pub const FORMAT_VERSION: u16 = 1;
pub const MAX_PACKAGE_BYTES: usize = 24 * 1024 * 1024;
pub const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_FILES: usize = 128;
pub const MAX_MANIFEST_BYTES: usize = 4096;
const MAX_PATH_BYTES: usize = 200;
const MAX_DEPTH: usize = 8;

/// The capabilities an installed application can hold. There are none.
pub const GRANTABLE_CAPABILITIES: &[&str] = &[];

// ---------------------------------------------------------------- versions

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let mut parts = text.split('.');
        let mut next = || -> Option<u32> {
            let part = parts.next()?;
            if part.is_empty() || part.len() > 6 || !part.bytes().all(|b| b.is_ascii_digit()) || (part.len() > 1 && part.starts_with('0')) {
                return None;
            }
            part.parse().ok()
        };
        let version = Version { major: next()?, minor: next()?, patch: next()? };
        if parts.next().is_some() { None } else { Some(version) }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

// ------------------------------------------------------------------ errors

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PkgError {
    /// Not a package, or a format version this system does not know.
    NotAPackage,
    Truncated,
    TooLarge,
    /// The trailing digest does not match: the file is damaged or was altered.
    Corrupt,
    /// A file's contents do not match its recorded digest.
    FileCorrupt(String),
    Manifest(String),
    BadPath(String),
    /// The executable is not a static x86-64 ELF this system can run.
    BadExecutable(String),
    /// The package needs a newer system call interface than this system has.
    AbiTooNew {
        needed: (u32, u32),
        have: (u32, u32),
    },
    Capability(String),
    /// The optional `icon.tico` is not a valid icon. The package is refused so
    /// a damaged image can never reach the launcher.
    BadIcon(String),
}

impl fmt::Display for PkgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAPackage => f.write_str("this is not a TigerOS application package"),
            Self::Truncated => f.write_str("the package is incomplete (truncated)"),
            Self::TooLarge => f.write_str("the package is larger than this system accepts"),
            Self::Corrupt => f.write_str("the package is damaged: its checksum does not match"),
            Self::FileCorrupt(path) => write!(f, "the package is damaged: {path} does not match its checksum"),
            Self::Manifest(why) => write!(f, "invalid manifest: {why}"),
            Self::BadPath(path) => write!(f, "the package contains an unsafe file path: {path:?}"),
            Self::BadExecutable(why) => write!(f, "the application's executable cannot run on TigerOS: {why}"),
            Self::AbiTooNew { needed, have } => {
                write!(f, "the application needs system interface {}.{} but this system provides {}.{}", needed.0, needed.1, have.0, have.1)
            }
            Self::BadIcon(why) => write!(f, "the application icon is invalid: {why}"),
            Self::Capability(name) => {
                write!(f, "the application asks for the {name:?} privilege; installed applications cannot be granted any")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallError {
    Package(PkgError),
    AlreadyInstalled(Version),
    /// A newer version is installed and downgrading was not requested.
    NewerInstalled {
        installed: Version,
        package: Version,
    },
    NoSpace {
        needed: u64,
        available: u64,
    },
    Storage(VfsError),
    NotInstalled,
    BadId,
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Package(error) => error.fmt(f),
            Self::AlreadyInstalled(version) => write!(f, "version {version} is already installed"),
            Self::NewerInstalled { installed, package } => {
                write!(f, "a newer version ({installed}) is installed; this package is {package}")
            }
            Self::NoSpace { needed, available } => {
                write!(f, "not enough disk space: {} KiB needed, {} KiB free", needed.div_ceil(1024), available / 1024)
            }
            Self::Storage(error) => write!(f, "storage error: {error}"),
            Self::NotInstalled => f.write_str("that application is not installed"),
            Self::BadId => f.write_str("invalid application id"),
        }
    }
}

impl core::error::Error for PkgError {}
impl core::error::Error for InstallError {}

impl From<PkgError> for InstallError {
    fn from(error: PkgError) -> Self {
        Self::Package(error)
    }
}

impl From<VfsError> for InstallError {
    fn from(error: VfsError) -> Self {
        match error {
            VfsError::NoSpace => Self::NoSpace { needed: 0, available: 0 },
            other => Self::Storage(other),
        }
    }
}

// ---------------------------------------------------------------- manifest

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: Version,
    pub description: String,
    /// Free text the author typed. Not verified.
    pub publisher: String,
    /// Path of the executable inside the package.
    pub exec: String,
    /// The oldest system interface (major, minor) the application can run on.
    pub min_abi: (u32, u32),
    pub capabilities: Vec<String>,
}

pub fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    (3..=64).contains(&b.len())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-'))
        && b[0].is_ascii_alphanumeric()
        && b[b.len() - 1].is_ascii_alphanumeric()
        && !id.contains("..")
}

fn printable(text: &str) -> bool {
    !text.chars().any(|c| c.is_control())
}

/// Validates a path inside a package: relative, short, plain components.
pub fn valid_package_path(path: &str) -> bool {
    if path.is_empty() || path.len() > MAX_PATH_BYTES || path.starts_with('/') || path.ends_with('/') {
        return false;
    }
    let mut depth = 0;
    for part in path.split('/') {
        depth += 1;
        let ok = !part.is_empty()
            && part.len() <= 64
            && !part.starts_with('.')
            && part.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'));
        if !ok {
            return false;
        }
    }
    depth <= MAX_DEPTH
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest, PkgError> {
        let bad = |why: &str| PkgError::Manifest(why.to_string());
        if text.len() > MAX_MANIFEST_BYTES {
            return Err(bad("too long"));
        }
        let (mut id, mut name, mut version, mut description, mut publisher, mut exec, mut abi) =
            (None, None, None, String::new(), String::new(), None, None);
        let mut capabilities = Vec::new();
        let mut format_seen = false;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else { return Err(bad("each line must be key = value")) };
            let (key, value) = (key.trim(), value.trim());
            if !printable(value) {
                return Err(bad("control characters are not allowed"));
            }
            match key {
                "tapp-version" => {
                    if value != "1" {
                        return Err(bad("unsupported tapp-version"));
                    }
                    format_seen = true;
                }
                "id" => id = Some(value.to_string()),
                "name" => name = Some(value.to_string()),
                "version" => version = Some(Version::parse(value).ok_or_else(|| bad("version must look like 1.2.3"))?),
                "description" => description = value.to_string(),
                "publisher" => publisher = value.to_string(),
                "exec" => exec = Some(value.to_string()),
                "abi" => {
                    let (major, minor) = value.split_once('.').ok_or_else(|| bad("abi must look like 1.12"))?;
                    abi = Some((major.parse().map_err(|_| bad("abi major"))?, minor.parse().map_err(|_| bad("abi minor"))?));
                }
                "capabilities" => capabilities = value.split(',').map(str::trim).filter(|c| !c.is_empty()).map(String::from).collect(),
                _ => return Err(PkgError::Manifest(format!("unknown key {key:?}"))),
            }
        }
        if !format_seen {
            return Err(bad("tapp-version is missing"));
        }
        let id = id.ok_or_else(|| bad("id is missing"))?;
        let name = name.ok_or_else(|| bad("name is missing"))?;
        let exec = exec.ok_or_else(|| bad("exec is missing"))?;
        if !valid_id(&id) {
            return Err(bad("id must be 3-64 lowercase letters, digits, '.' or '-'"));
        }
        if name.is_empty() || name.chars().count() > 40 {
            return Err(bad("name must be 1-40 characters"));
        }
        if description.chars().count() > 200 || publisher.chars().count() > 60 {
            return Err(bad("description or publisher is too long"));
        }
        if !valid_package_path(&exec) {
            return Err(PkgError::BadPath(exec));
        }
        for capability in &capabilities {
            if !GRANTABLE_CAPABILITIES.contains(&capability.as_str()) {
                return Err(PkgError::Capability(capability.clone()));
            }
        }
        Ok(Manifest {
            id,
            name,
            version: version.ok_or_else(|| bad("version is missing"))?,
            description,
            publisher,
            exec,
            min_abi: abi.ok_or_else(|| bad("abi is missing"))?,
            capabilities,
        })
    }

    pub fn to_text(&self) -> String {
        let mut text = String::from("tapp-version = 1\n");
        text.push_str(&format!(
            "id = {}\nname = {}\nversion = {}\nexec = {}\nabi = {}.{}\n",
            self.id, self.name, self.version, self.exec, self.min_abi.0, self.min_abi.1
        ));
        if !self.description.is_empty() {
            text.push_str(&format!("description = {}\n", self.description));
        }
        if !self.publisher.is_empty() {
            text.push_str(&format!("publisher = {}\n", self.publisher));
        }
        if !self.capabilities.is_empty() {
            text.push_str(&format!("capabilities = {}\n", self.capabilities.join(", ")));
        }
        text
    }
}

// ----------------------------------------------------------------- package

#[derive(Clone, Debug)]
pub struct FileEntry<'a> {
    pub path: String,
    pub sha256: [u8; 32],
    pub data: &'a [u8],
}

#[derive(Clone, Debug)]
pub struct Package<'a> {
    pub manifest: Manifest,
    pub files: Vec<FileEntry<'a>>,
    /// The package's own digest (SHA-256 of everything before it), for display.
    pub digest: [u8; 32],
}

impl Package<'_> {
    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.data.len() as u64).sum()
    }
}

fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

pub fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], PkgError> {
        let end = self.at.checked_add(n).ok_or(PkgError::Truncated)?;
        let slice = self.data.get(self.at..end).ok_or(PkgError::Truncated)?;
        self.at = end;
        Ok(slice)
    }
    fn u16(&mut self) -> Result<u16, PkgError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().map_err(|_| PkgError::Truncated)?))
    }
    fn u32(&mut self) -> Result<u32, PkgError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().map_err(|_| PkgError::Truncated)?))
    }
}

/// Parses and fully validates a package. `abi` is this system's interface
/// version. Nothing is written anywhere.
pub fn parse(bytes: &[u8], abi: (u32, u32)) -> Result<Package<'_>, PkgError> {
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err(PkgError::TooLarge);
    }
    if bytes.len() < MAGIC.len() || &bytes[..MAGIC.len()] != MAGIC {
        return Err(PkgError::NotAPackage);
    }
    if bytes.len() < 20 + 32 {
        return Err(PkgError::Truncated);
    }
    let (body, tail) = bytes.split_at(bytes.len() - 32);
    let mut r = Reader { data: body, at: 8 };
    if r.u16()? != FORMAT_VERSION {
        return Err(PkgError::NotAPackage);
    }
    r.u16()?;
    let manifest_len = r.u32()? as usize;
    let file_count = r.u32()? as usize;
    if manifest_len > MAX_MANIFEST_BYTES || file_count > MAX_FILES {
        return Err(PkgError::TooLarge);
    }
    // Structure first, then the checksum: a truncated file is reported as such.
    let manifest_bytes = r.take(manifest_len)?;
    let mut table: Vec<(String, usize, [u8; 32])> = Vec::new();
    for _ in 0..file_count {
        let path_len = r.u16()? as usize;
        let path = core::str::from_utf8(r.take(path_len)?).map_err(|_| PkgError::BadPath(String::from("(not UTF-8)")))?.to_string();
        let size = r.u32()? as usize;
        let digest: [u8; 32] = r.take(32)?.try_into().map_err(|_| PkgError::Truncated)?;
        if size > MAX_FILE_BYTES {
            return Err(PkgError::TooLarge);
        }
        table.push((path, size, digest));
    }
    let mut files = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (path, size, digest) in table {
        let data = r.take(size)?;
        if !valid_package_path(&path) || path == MANIFEST_FILE {
            return Err(PkgError::BadPath(path));
        }
        let lower = path.to_ascii_lowercase();
        if seen.contains(&lower) {
            return Err(PkgError::BadPath(path));
        }
        seen.push(lower);
        files.push(FileEntry { path, sha256: digest, data });
    }
    if r.at != body.len() {
        return Err(PkgError::Corrupt);
    }
    if sha256(body) != tail {
        return Err(PkgError::Corrupt);
    }
    for file in &files {
        if sha256(file.data) != file.sha256 {
            return Err(PkgError::FileCorrupt(file.path.clone()));
        }
    }
    let manifest = Manifest::parse(core::str::from_utf8(manifest_bytes).map_err(|_| PkgError::Manifest(String::from("not UTF-8")))?)?;
    if manifest.min_abi > abi {
        return Err(PkgError::AbiTooNew { needed: manifest.min_abi, have: abi });
    }
    let exec = files
        .iter()
        .find(|f| f.path == manifest.exec)
        .ok_or_else(|| PkgError::Manifest(format!("exec {:?} is not in the package", manifest.exec)))?;
    match tiger_elf::parse(exec.data) {
        Ok(_) => {}
        Err(error) => return Err(PkgError::BadExecutable(format!("{error:?}"))),
    }
    // The icon is optional; if present it must be exactly the bounded format.
    if let Some(icon) = files.iter().find(|f| f.path == icon::ICON_FILE) {
        icon::Icon::parse(icon.data).map_err(|error| PkgError::BadIcon(icon::describe(&error)))?;
    }
    let mut digest = [0u8; 32];
    digest.copy_from_slice(tail);
    Ok(Package { manifest, files, digest })
}

/// Builds a package (used by `cargo xtask app-package`). Paths are validated
/// the same way [`parse`] validates them.
pub fn build(manifest: &Manifest, files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, PkgError> {
    let text = manifest.to_text();
    if text.len() > MAX_MANIFEST_BYTES || files.len() > MAX_FILES {
        return Err(PkgError::TooLarge);
    }
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(&(files.len() as u32).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
    for (path, data) in files {
        if !valid_package_path(path) || path == MANIFEST_FILE || data.len() > MAX_FILE_BYTES {
            return Err(PkgError::BadPath(path.clone()));
        }
        out.extend_from_slice(&(path.len() as u16).to_le_bytes());
        out.extend_from_slice(path.as_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&sha256(data));
    }
    for (_, data) in files {
        out.extend_from_slice(data);
    }
    let digest = sha256(&out);
    out.extend_from_slice(&digest);
    if out.len() > MAX_PACKAGE_BYTES {
        return Err(PkgError::TooLarge);
    }
    Ok(out)
}

// ----------------------------------------------------------------- storage

/// The filesystem operations the installer needs. Implemented for the kernel's
/// VFS and for a Ring 3 program's system-call filesystem.
pub trait Storage {
    fn metadata(&self, path: &str) -> Result<tiger_vfs::Metadata, VfsError>;
    fn read_dir(&self, path: &str) -> Result<Vec<tiger_vfs::DirEntry>, VfsError>;
    fn read_file(&self, path: &str) -> Result<Vec<u8>, VfsError>;
    fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), VfsError>;
    fn create_dir_all(&mut self, path: &str) -> Result<(), VfsError>;
    fn remove(&mut self, path: &str) -> Result<(), VfsError>;
    fn rename(&mut self, old: &str, new: &str) -> Result<(), VfsError>;
    fn space(&self, path: &str) -> Result<tiger_vfs::SpaceInfo, VfsError>;
    /// Makes completed writes durable before the install is committed.
    fn sync(&mut self) -> Result<(), VfsError>;
}

impl Storage for tiger_vfs::Vfs {
    fn metadata(&self, path: &str) -> Result<tiger_vfs::Metadata, VfsError> {
        tiger_vfs::Vfs::metadata(self, path)
    }
    fn read_dir(&self, path: &str) -> Result<Vec<tiger_vfs::DirEntry>, VfsError> {
        tiger_vfs::Vfs::read_dir(self, path)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>, VfsError> {
        tiger_vfs::Vfs::read_file(self, path)
    }
    fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), VfsError> {
        tiger_vfs::Vfs::write_file(self, path, data)
    }
    fn create_dir_all(&mut self, path: &str) -> Result<(), VfsError> {
        tiger_vfs::Vfs::create_dir_all(self, path)
    }
    fn remove(&mut self, path: &str) -> Result<(), VfsError> {
        tiger_vfs::Vfs::remove(self, path)
    }
    fn rename(&mut self, old: &str, new: &str) -> Result<(), VfsError> {
        tiger_vfs::Vfs::rename(self, old, new)
    }
    fn space(&self, path: &str) -> Result<tiger_vfs::SpaceInfo, VfsError> {
        tiger_vfs::Vfs::space(self, path)
    }
    fn sync(&mut self) -> Result<(), VfsError> {
        tiger_vfs::Vfs::sync(self)
    }
}

fn exists(st: &impl Storage, path: &str) -> bool {
    st.metadata(path).is_ok()
}

/// Removes a file or a whole directory tree. Missing paths are fine.
pub fn remove_tree(st: &mut impl Storage, path: &str) -> Result<(), VfsError> {
    match st.metadata(path) {
        Err(VfsError::NotFound) => return Ok(()),
        Err(error) => return Err(error),
        Ok(meta) => {
            if meta.kind == NodeKind::Directory {
                for entry in st.read_dir(path)? {
                    remove_tree(st, &format!("{path}/{}", entry.name))?;
                }
            }
        }
    }
    st.remove(path)
}

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("/", |(parent, _)| if parent.is_empty() { "/" } else { parent })
}

// ---------------------------------------------------------------- registry

#[derive(Clone, Debug)]
pub struct Installed {
    pub manifest: Manifest,
    pub dir: String,
}

impl Installed {
    pub fn exec_path(&self) -> String {
        format!("{}/{}", self.dir, self.manifest.exec)
    }
}

/// The application's icon, if it has a valid one. A missing, oversized or
/// malformed icon file gives `None` (the launcher shows a generic icon); the
/// file is validated again here because it lives on a writable disk.
pub fn load_icon(st: &impl Storage, id: &str) -> Option<icon::Icon> {
    if !valid_id(id) {
        return None;
    }
    let path = format!("{}/{}", app_dir(id), icon::ICON_FILE);
    let meta = st.metadata(&path).ok()?;
    if meta.kind != NodeKind::File || meta.size as usize > icon::MAX_BYTES {
        return None;
    }
    icon::Icon::parse(&st.read_file(&path).ok()?).ok()
}

pub fn app_dir(id: &str) -> String {
    format!("{APPLICATIONS}/{id}")
}

/// The installed applications, sorted by name, and the ids of directories that
/// are not valid installations (shown so they can be removed, never launched).
pub fn list(st: &impl Storage) -> (Vec<Installed>, Vec<String>) {
    let mut apps = Vec::new();
    let mut broken = Vec::new();
    let Ok(entries) = st.read_dir(APPLICATIONS) else { return (apps, broken) };
    for entry in entries {
        if entry.name.starts_with('.') || entry.kind != NodeKind::Directory {
            continue;
        }
        match load(st, &entry.name) {
            Some(app) => apps.push(app),
            None => broken.push(entry.name),
        }
    }
    apps.sort_by_key(|a| a.manifest.name.to_ascii_lowercase());
    (apps, broken)
}

/// One installed application, only if its directory is a complete installation.
pub fn load(st: &impl Storage, id: &str) -> Option<Installed> {
    if !valid_id(id) {
        return None;
    }
    load_dir(st, &app_dir(id), id)
}

fn load_dir(st: &impl Storage, dir: &str, id: &str) -> Option<Installed> {
    let dir = dir.to_string();
    let text = st.read_file(&format!("{dir}/{MANIFEST_FILE}")).ok()?;
    let manifest = Manifest::parse(core::str::from_utf8(&text).ok()?).ok()?;
    if manifest.id != id {
        return None;
    }
    let exec = st.metadata(&format!("{dir}/{}", manifest.exec)).ok()?;
    (exec.kind == NodeKind::File).then_some(Installed { manifest, dir })
}

/// Removes leftovers of interrupted installs and removals. Call at start-up.
pub fn recover(st: &mut impl Storage) -> usize {
    let Ok(entries) = st.read_dir(STAGING) else { return 0 };
    let mut cleaned = 0;
    for entry in entries {
        let path = format!("{STAGING}/{}", entry.name);
        // `<id>.<nonce>.old` is a previous version set aside during an upgrade.
        // If the upgrade died before the new version took its place, the
        // application would be gone: put the working version back.
        if let Some(id) = entry.name.strip_suffix(".old").and_then(|rest| rest.rsplit_once('.')).map(|(id, _)| id)
            && valid_id(id)
            && !exists(st, &app_dir(id))
            && load_dir(st, &path, id).is_some()
            && st.rename(&path, &app_dir(id)).is_ok()
        {
            cleaned += 1;
            continue;
        }
        if remove_tree(st, &path).is_ok() {
            cleaned += 1;
        }
    }
    cleaned
}

// ----------------------------------------------------------------- install

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Replace {
    /// Install only if nothing is installed or the package is newer.
    Newer,
    /// Replace whatever is installed, even with the same or an older version.
    Always,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallReport {
    pub id: String,
    pub version: Version,
    pub replaced: Option<Version>,
    pub bytes: u64,
}

/// Installs `package` as one transaction.
pub fn install(st: &mut impl Storage, package: &Package<'_>, replace: Replace, nonce: u64) -> Result<InstallReport, InstallError> {
    let manifest = &package.manifest;
    let existing = load(st, &manifest.id);
    if let Some(installed) = &existing {
        let have = installed.manifest.version;
        match replace {
            Replace::Newer if have == manifest.version => return Err(InstallError::AlreadyInstalled(have)),
            Replace::Newer if have > manifest.version => {
                return Err(InstallError::NewerInstalled { installed: have, package: manifest.version });
            }
            _ => {}
        }
    }
    // Check space up front: a package that cannot fit must not start writing.
    let needed = package.total_bytes() + 16 * 1024;
    if let Ok(space) = st.space(&format!("{APPLICATIONS}/.")) {
        let free = space.total_bytes.saturating_sub(space.used_bytes);
        if space.total_bytes != 0 && free < needed {
            return Err(InstallError::NoSpace { needed, available: free });
        }
    }
    st.create_dir_all(APPLICATIONS)?;
    st.create_dir_all(STAGING)?;
    let staging = format!("{STAGING}/{}.{nonce}", manifest.id);
    let old = format!("{STAGING}/{}.{nonce}.old", manifest.id);
    let result = stage_and_commit(st, package, &staging, &old, existing.is_some());
    // Whatever happened, no staging directory outlives the call.
    let _ = remove_tree(st, &staging);
    match result {
        Ok(()) => {
            let _ = remove_tree(st, &old);
            let _ = st.create_dir_all(&format!("{APP_DATA}/{}", manifest.id));
            Ok(InstallReport {
                id: manifest.id.clone(),
                version: manifest.version,
                replaced: existing.map(|e| e.manifest.version),
                bytes: package.total_bytes(),
            })
        }
        Err(error) => Err(match error {
            InstallError::Storage(VfsError::NoSpace) => InstallError::NoSpace { needed, available: 0 },
            other => other,
        }),
    }
}

fn stage_and_commit(st: &mut impl Storage, package: &Package<'_>, staging: &str, old: &str, replacing: bool) -> Result<(), InstallError> {
    remove_tree(st, staging)?;
    st.create_dir_all(staging)?;
    for file in &package.files {
        let target = format!("{staging}/{}", file.path);
        st.create_dir_all(parent_of(&target))?;
        st.write_file(&target, file.data)?;
    }
    // Read everything back: a write that "succeeded" onto a failing device is
    // caught here, before the new files can replace working ones.
    for file in &package.files {
        let back = st.read_file(&format!("{staging}/{}", file.path))?;
        if sha256(&back) != file.sha256 {
            return Err(InstallError::Storage(VfsError::Io));
        }
    }
    // The manifest goes last: it is what makes the directory an installation.
    st.write_file(&format!("{staging}/{MANIFEST_FILE}"), package.manifest.to_text().as_bytes())?;
    st.sync()?;
    let live = app_dir(&package.manifest.id);
    if replacing {
        st.rename(&live, old)?;
        if let Err(error) = st.rename(staging, &live) {
            // Put the working version back; the failed install changes nothing.
            let _ = st.rename(old, &live);
            return Err(error.into());
        }
    } else {
        if exists(st, &live) {
            // A directory without a valid manifest: a broken leftover, replaced.
            remove_tree(st, &live)?;
        }
        st.rename(staging, &live)?;
    }
    // The rename is the commit point. A failing flush after it must not report
    // an installed application as failed (the sweep in the tests found this).
    let _ = st.sync();
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UninstallReport {
    pub id: String,
    pub data_kept: bool,
}

/// Removes an installed application. Its data directory is kept unless `purge`.
pub fn uninstall(st: &mut impl Storage, id: &str, purge: bool, nonce: u64) -> Result<UninstallReport, InstallError> {
    if !valid_id(id) {
        return Err(InstallError::BadId);
    }
    let dir = app_dir(id);
    if !exists(st, &dir) {
        return Err(InstallError::NotInstalled);
    }
    st.create_dir_all(STAGING)?;
    // Renaming out of the registry is the instant the application stops being
    // installed; deleting the files afterwards can fail without consequence.
    let doomed = format!("{STAGING}/{id}.{nonce}.rm");
    st.rename(&dir, &doomed)?;
    let _ = remove_tree(st, &doomed);
    let data = format!("{APP_DATA}/{id}");
    let mut data_kept = exists(st, &data);
    if purge && data_kept {
        remove_tree(st, &data)?;
        data_kept = false;
    }
    let _ = st.sync();
    Ok(UninstallReport { id: id.to_string(), data_kept })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::boxed::Box;
    use tiger_vfs::Vfs;
    use tiger_vfs::ramfs::RamFs;

    /// A minimal valid static ET_EXEC x86-64 ELF with one loadable segment.
    fn tiny_elf() -> Vec<u8> {
        let mut e = alloc::vec![0u8; 64 + 56 + 16];
        e[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        e[16..18].copy_from_slice(&2u16.to_le_bytes());
        e[18..20].copy_from_slice(&62u16.to_le_bytes());
        e[20..24].copy_from_slice(&1u32.to_le_bytes());
        e[24..32].copy_from_slice(&0x400078u64.to_le_bytes()); // entry
        e[32..40].copy_from_slice(&64u64.to_le_bytes()); // phoff
        e[52..54].copy_from_slice(&64u16.to_le_bytes());
        e[54..56].copy_from_slice(&56u16.to_le_bytes());
        e[56..58].copy_from_slice(&1u16.to_le_bytes());
        let p = 64;
        let len = e.len() as u64;
        e[p..p + 4].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
        e[p + 4..p + 8].copy_from_slice(&5u32.to_le_bytes()); // R+X
        e[p + 8..p + 16].copy_from_slice(&0u64.to_le_bytes());
        e[p + 16..p + 24].copy_from_slice(&0x400000u64.to_le_bytes());
        e[p + 32..p + 40].copy_from_slice(&len.to_le_bytes());
        e[p + 40..p + 48].copy_from_slice(&len.to_le_bytes());
        e[p + 48..p + 56].copy_from_slice(&0x1000u64.to_le_bytes());
        e
    }

    fn manifest(id: &str, version: &str) -> Manifest {
        Manifest {
            id: id.to_string(),
            name: "Hello".to_string(),
            version: Version::parse(version).unwrap(),
            description: "d".to_string(),
            publisher: "someone".to_string(),
            exec: "bin/hello".to_string(),
            min_abi: (1, 12),
            capabilities: Vec::new(),
        }
    }

    fn package_bytes(id: &str, version: &str) -> Vec<u8> {
        build(&manifest(id, version), &[("bin/hello".to_string(), tiny_elf()), ("share/readme.txt".to_string(), b"hi".to_vec())]).unwrap()
    }

    fn vfs(capacity: usize) -> Vfs {
        let mut v = Vfs::new();
        v.mount("/", Box::new(RamFs::with_capacity(capacity))).unwrap();
        v
    }

    #[test]
    fn a_package_round_trips() {
        let bytes = package_bytes("com.test.hello", "1.2.3");
        let package = parse(&bytes, (1, 12)).expect("valid");
        assert_eq!(package.manifest.id, "com.test.hello");
        assert_eq!(package.manifest.version.to_string(), "1.2.3");
        assert_eq!(package.files.len(), 2);
        assert_eq!(hex(&package.digest).len(), 64);
        assert_eq!(parse(&bytes, (1, 12)).unwrap().manifest, manifest("com.test.hello", "1.2.3"));
    }

    #[test]
    fn damage_truncation_and_forgery_are_detected() {
        let bytes = package_bytes("com.test.hello", "1.0.0");
        assert_eq!(parse(b"not a package at all, really", (1, 12)).unwrap_err(), PkgError::NotAPackage);
        assert_eq!(parse(&bytes[..bytes.len() / 2], (1, 12)).unwrap_err(), PkgError::Truncated);
        assert!(matches!(parse(&bytes[..bytes.len() - 1], (1, 12)), Err(PkgError::Truncated | PkgError::Corrupt)));
        for at in [24, 60, bytes.len() - 40, bytes.len() - 1] {
            let mut damaged = bytes.clone();
            damaged[at] ^= 0x55;
            assert!(parse(&damaged, (1, 12)).is_err(), "a flipped byte at {at} must be refused");
        }
        // Content altered and the trailing digest recomputed: the per-file digest still catches it.
        let mut forged = bytes.clone();
        let data_at = forged.len() - 32 - 2;
        forged[data_at] ^= 1;
        let digest = sha256(&forged[..forged.len() - 32]);
        let n = forged.len();
        forged[n - 32..].copy_from_slice(&digest);
        assert!(matches!(parse(&forged, (1, 12)), Err(PkgError::FileCorrupt(_))));
    }

    #[test]
    fn unsafe_paths_and_manifests_are_refused() {
        for bad in ["../x", "/etc/passwd", "a//b", "a/../b", ".hidden", "a\\b", "", "manifest.txt/", "x/", "a b"] {
            assert!(!valid_package_path(bad), "{bad:?}");
        }
        assert!(valid_package_path("bin/hello"));
        assert!(valid_package_path("share/icons/a-b_c.1.png"));
        assert!(build(&manifest("com.test.hello", "1.0.0"), &[("../evil".into(), alloc::vec![1])]).is_err());
        assert!(build(&manifest("com.test.hello", "1.0.0"), &[("manifest".into(), alloc::vec![1])]).is_err());
        for id in ["", "ab", "Hello", "a..b", "-ab", "ab-", "a b c", "../etc"] {
            assert!(!valid_id(id), "{id:?}");
        }
        let text = "tapp-version = 1\nid = com.test.x\nname = X\nversion = 1.0.0\nexec = bin/x\nabi = 1.12\ncapabilities = settings\n";
        assert_eq!(Manifest::parse(text).unwrap_err(), PkgError::Capability("settings".into()));
        assert!(Manifest::parse("tapp-version = 1\nid = com.test.x\nsurprise = 1\n").is_err());
        assert!(Manifest::parse("id = com.test.x\n").is_err());
        let mut elf_less = manifest("com.test.hello", "1.0.0");
        elf_less.exec = "bin/hello".into();
        let not_elf = build(&elf_less, &[("bin/hello".into(), b"#!/bin/sh\necho hi\n".to_vec())]).unwrap();
        assert!(matches!(parse(&not_elf, (1, 12)), Err(PkgError::BadExecutable(_))), "a script is never an executable");
        let newer =
            build(&Manifest { min_abi: (1, 13), ..manifest("com.test.hello", "1.0.0") }, &[("bin/hello".into(), tiny_elf())]).unwrap();
        assert_eq!(parse(&newer, (1, 12)).unwrap_err(), PkgError::AbiTooNew { needed: (1, 13), have: (1, 12) });
    }

    #[test]
    fn install_list_upgrade_and_uninstall() {
        let mut fs = vfs(1 << 20);
        let bytes = package_bytes("com.test.hello", "1.0.0");
        let package = parse(&bytes, (1, 12)).unwrap();
        let report = install(&mut fs, &package, Replace::Newer, 1).unwrap();
        assert_eq!((report.version.to_string().as_str(), report.replaced), ("1.0.0", None));
        let (apps, broken) = list(&fs);
        assert_eq!((apps.len(), broken.len()), (1, 0));
        assert_eq!(apps[0].exec_path(), "/home/tiger/Applications/com.test.hello/bin/hello");
        assert_eq!(fs.read_file(&format!("{}/share/readme.txt", apps[0].dir)).unwrap(), b"hi");
        assert!(!exists(&fs, STAGING) || fs.read_dir(STAGING).unwrap().is_empty(), "no staging leftovers");
        // The same version again is refused; an older one too; a newer one replaces it.
        assert_eq!(
            install(&mut fs, &package, Replace::Newer, 2).unwrap_err(),
            InstallError::AlreadyInstalled(Version::parse("1.0.0").unwrap())
        );
        let older = package_bytes("com.test.hello", "0.9.0");
        assert!(matches!(install(&mut fs, &parse(&older, (1, 12)).unwrap(), Replace::Newer, 3), Err(InstallError::NewerInstalled { .. })));
        let newer = package_bytes("com.test.hello", "1.1.0");
        let report = install(&mut fs, &parse(&newer, (1, 12)).unwrap(), Replace::Newer, 4).unwrap();
        assert_eq!(report.replaced, Version::parse("1.0.0"));
        assert_eq!(load(&fs, "com.test.hello").unwrap().manifest.version.to_string(), "1.1.0");
        // Application data survives uninstall unless purged.
        fs.write_file(&format!("{APP_DATA}/com.test.hello/save.dat"), b"progress").unwrap();
        let gone = uninstall(&mut fs, "com.test.hello", false, 5).unwrap();
        assert!(gone.data_kept);
        assert!(load(&fs, "com.test.hello").is_none());
        assert_eq!(fs.read_file(&format!("{APP_DATA}/com.test.hello/save.dat")).unwrap(), b"progress");
        install(&mut fs, &package, Replace::Newer, 6).unwrap();
        assert!(!uninstall(&mut fs, "com.test.hello", true, 7).unwrap().data_kept);
        assert!(!exists(&fs, &format!("{APP_DATA}/com.test.hello")));
        assert_eq!(uninstall(&mut fs, "com.test.hello", false, 8).unwrap_err(), InstallError::NotInstalled);
        assert_eq!(uninstall(&mut fs, "../../etc", false, 9).unwrap_err(), InstallError::BadId);
    }

    /// A storage that starts failing after `budget` mutating operations.
    struct Flaky {
        inner: Vfs,
        budget: usize,
        error: VfsError,
    }

    impl Flaky {
        fn spend(&mut self) -> Result<(), VfsError> {
            if self.budget == 0 {
                return Err(self.error);
            }
            self.budget -= 1;
            Ok(())
        }
    }

    impl Storage for Flaky {
        fn metadata(&self, p: &str) -> Result<tiger_vfs::Metadata, VfsError> {
            self.inner.metadata(p)
        }
        fn read_dir(&self, p: &str) -> Result<Vec<tiger_vfs::DirEntry>, VfsError> {
            self.inner.read_dir(p)
        }
        fn read_file(&self, p: &str) -> Result<Vec<u8>, VfsError> {
            self.inner.read_file(p)
        }
        fn write_file(&mut self, p: &str, d: &[u8]) -> Result<(), VfsError> {
            self.spend()?;
            Storage::write_file(&mut self.inner, p, d)
        }
        fn create_dir_all(&mut self, p: &str) -> Result<(), VfsError> {
            self.spend()?;
            Storage::create_dir_all(&mut self.inner, p)
        }
        fn remove(&mut self, p: &str) -> Result<(), VfsError> {
            // Cleanup must keep working while the device is failing writes.
            Storage::remove(&mut self.inner, p)
        }
        fn rename(&mut self, a: &str, b: &str) -> Result<(), VfsError> {
            self.spend()?;
            Storage::rename(&mut self.inner, a, b)
        }
        fn space(&self, p: &str) -> Result<tiger_vfs::SpaceInfo, VfsError> {
            self.inner.space(p)
        }
        fn sync(&mut self) -> Result<(), VfsError> {
            self.spend()?;
            Storage::sync(&mut self.inner)
        }
    }

    #[test]
    fn a_full_disk_leaves_no_half_installed_application() {
        let bytes = package_bytes("com.test.hello", "1.0.0");
        let package = parse(&bytes, (1, 12)).unwrap();
        let mut succeeded = false;
        for capacity in (0..30_000).step_by(211) {
            let mut fs = vfs(capacity);
            let result = install(&mut fs, &package, Replace::Newer, 1);
            let (apps, _) = list(&fs);
            match result {
                Ok(_) => {
                    succeeded = true;
                    assert_eq!(apps.len(), 1);
                    assert_eq!(fs.read_file(&apps[0].exec_path()).unwrap(), tiny_elf());
                }
                Err(InstallError::NoSpace { .. }) => {
                    assert!(apps.is_empty(), "capacity {capacity}: a failed install registered an app");
                    assert_eq!(fs.read_dir(STAGING).map(|d| d.len()).unwrap_or(0), 0, "capacity {capacity}: staging not cleaned");
                }
                Err(other) => panic!("capacity {capacity}: unexpected error {other}"),
            }
        }
        assert!(succeeded, "some capacity must be enough");
    }

    #[test]
    fn a_failure_at_any_step_of_an_install_or_upgrade_is_rolled_back() {
        let first = package_bytes("com.test.hello", "1.0.0");
        let second = package_bytes("com.test.hello", "2.0.0");
        let (first, second) = (parse(&first, (1, 12)).unwrap(), parse(&second, (1, 12)).unwrap());
        for error in [VfsError::NoSpace, VfsError::Io] {
            // Fresh install, failing at every possible operation.
            for budget in 0..40 {
                let mut fs = Flaky { inner: vfs(1 << 20), budget, error };
                let result = install(&mut fs, &first, Replace::Newer, 1);
                let (apps, _) = list(&fs);
                if result.is_err() {
                    assert!(apps.is_empty(), "budget {budget}: failed install left an app registered");
                    assert_eq!(fs.inner.read_dir(STAGING).map(|d| d.len()).unwrap_or(0), 0, "budget {budget}: staging left behind");
                } else {
                    assert_eq!(apps.len(), 1);
                }
            }
            // Upgrade, failing at every possible operation: the old version must still run.
            let mut survived = 0;
            for budget in 0..40 {
                let mut inner = vfs(1 << 20);
                install(&mut inner, &first, Replace::Newer, 1).unwrap();
                let mut fs = Flaky { inner, budget, error };
                let result = install(&mut fs, &second, Replace::Newer, 2);
                // The next start-up runs recovery, which restores a version set aside by a dead upgrade.
                recover(&mut fs.inner);
                let app = load(&fs, "com.test.hello").expect("an application is always installed");
                match result {
                    Ok(_) => assert_eq!(app.manifest.version.to_string(), "2.0.0"),
                    Err(_) => {
                        survived += 1;
                        assert_eq!(app.manifest.version.to_string(), "1.0.0", "budget {budget}: the working version was lost");
                        assert_eq!(fs.inner.read_file(&app.exec_path()).unwrap(), tiny_elf());
                        assert_eq!(fs.inner.read_dir(STAGING).map(|d| d.len()).unwrap_or(0), 0, "budget {budget}: staging left behind");
                    }
                }
            }
            assert!(survived > 5, "the sweep must exercise real failures");
        }
    }

    fn package_with_icon(icon_bytes: Vec<u8>) -> Vec<u8> {
        build(&manifest("com.test.iconic", "1.0.0"), &[("bin/hello".to_string(), tiny_elf()), (icon::ICON_FILE.to_string(), icon_bytes)])
            .unwrap()
    }

    #[test]
    fn a_package_may_carry_a_valid_icon_and_old_packages_still_install() {
        let good = icon::Icon::gradient(32, [250, 190, 60], [200, 90, 20]).encode().unwrap();
        let bytes = package_with_icon(good.clone());
        let package = parse(&bytes, (1, 12)).expect("an icon is accepted");
        let mut fs = vfs(1 << 20);
        install(&mut fs, &package, Replace::Newer, 1).unwrap();
        assert!(load_icon(&fs, "com.test.iconic").is_some());
        // A package from before icons existed has none and installs unchanged.
        let old = package_bytes("com.test.plain", "1.0.0");
        install(&mut fs, &parse(&old, (1, 12)).unwrap(), Replace::Newer, 2).unwrap();
        assert!(load_icon(&fs, "com.test.plain").is_none());
    }

    #[test]
    fn a_corrupt_icon_refuses_the_package_before_anything_is_written() {
        let good = icon::Icon::gradient(32, [1, 2, 3], [4, 5, 6]).encode().unwrap();
        let mut truncated = good.clone();
        truncated.truncate(100);
        let mut bad_magic = good.clone();
        bad_magic[1] = b'Z';
        let mut huge = good.clone();
        huge[6] = 255;
        huge[7] = 255;
        for (name, bytes) in [("truncated", truncated), ("magic", bad_magic), ("huge dimensions", huge), ("empty", Vec::new())] {
            let package = package_with_icon(bytes);
            let error = parse(&package, (1, 12)).unwrap_err();
            assert!(matches!(error, PkgError::BadIcon(_)), "{name}: {error:?}");
            assert!(error.to_string().contains("icon"), "{name}: the message names the icon");
        }
    }

    #[test]
    fn a_damaged_installed_icon_falls_back_instead_of_failing() {
        let good = icon::Icon::gradient(32, [250, 190, 60], [200, 90, 20]).encode().unwrap();
        let mut fs = vfs(1 << 20);
        install(&mut fs, &parse(&package_with_icon(good.clone()), (1, 12)).unwrap(), Replace::Newer, 1).unwrap();
        let path = format!("{}/{}", app_dir("com.test.iconic"), icon::ICON_FILE);
        fs.write_file(&path, &good[..20]).unwrap();
        assert!(load_icon(&fs, "com.test.iconic").is_none(), "damaged on disk: generic icon");
        fs.write_file(&path, &vec![0u8; icon::MAX_BYTES + 100]).unwrap();
        assert!(load_icon(&fs, "com.test.iconic").is_none(), "oversized on disk: never read");
        assert!(load_icon(&fs, "../etc").is_none(), "an invalid id reads nothing");
        assert!(load(&fs, "com.test.iconic").is_some(), "the application itself is unaffected");
    }

    #[test]
    fn interrupted_leftovers_are_cleaned_and_broken_dirs_reported() {
        let mut fs = vfs(1 << 20);
        fs.create_dir_all(&format!("{STAGING}/x.1")).unwrap();
        fs.write_file(&format!("{STAGING}/x.1/file"), b"partial").unwrap();
        fs.create_dir_all(&format!("{APPLICATIONS}/broken.app")).unwrap();
        fs.write_file(&format!("{APPLICATIONS}/broken.app/bin"), b"no manifest").unwrap();
        assert_eq!(recover(&mut fs), 1);
        assert!(fs.read_dir(STAGING).unwrap().is_empty());
        let (apps, broken) = list(&fs);
        assert!(apps.is_empty());
        assert_eq!(broken, ["broken.app"]);
    }
}
