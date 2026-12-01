//! Package discovery for the Terminal and the Apps window.
//!
//! Two catalogues are merged into one list of installable software:
//!
//! * the signed repository index (`/home/stoat/.cache/stoatpkg/index` after an
//!   update, otherwise the snapshot the image carries at
//!   `/usr/share/stoatpkg/index`), and
//! * the signed `.sapp` files staged in this boot image under
//!   `/usr/share/packages` (the `--package` flow and the Security edition).
//!
//! An index is only believed when a trusted publisher signed it, and a staged
//! package is only offered with the metadata its own signed manifest carries.
//! Nothing here invents a package: an entry without a file this system can read
//! is shown as not downloaded rather than as installable.
//!
//! Downloads land in `/home/stoat/.cache/stoatpkg/packages`; history lines are
//! appended to `/home/stoat/.cache/stoatpkg/history`, which is what `pkg
//! history` reads.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use stoat_pkg::repository::{self, Index, IndexEntry};
use stoat_pkg::{Version, list};
use stoat_vfs::NodeKind;

use crate::fs;

/// The repository index the image carries (read-only, an initramfs file).
pub const IMAGE_INDEX: &str = "/usr/share/stoatpkg/index";
/// The writable cache: the updated index, downloaded packages and history.
pub const CACHE_DIR: &str = "/home/stoat/.cache/stoatpkg";
pub const CACHE_INDEX: &str = "/home/stoat/.cache/stoatpkg/index";
pub const CACHE_PACKAGES: &str = "/home/stoat/.cache/stoatpkg/packages";
pub const HISTORY: &str = "/home/stoat/.cache/stoatpkg/history";
/// Packages staged in the boot image by `cargo xtask run --package`.
pub const STAGED: &str = "/usr/share/packages";

/// One installable package as this system currently sees it.
#[derive(Clone, Debug)]
pub struct Available {
    pub id: String,
    pub name: String,
    pub version: Version,
    pub description: String,
    pub category: String,
    pub download: u64,
    pub depends: Vec<String>,
    /// The `.sapp` on this disk, when the package has been downloaded or staged.
    pub path: Option<String>,
    /// Whether the file came from the writable cache rather than the image.
    pub cached: bool,
    /// Whether this came from the signed index (so updates can be discovered).
    pub listed: bool,
}

impl Available {
    pub fn ready(&self) -> bool {
        self.path.is_some()
    }

    fn key(&self) -> (String, Version) {
        (self.id.clone(), self.version)
    }
}

/// Reads and verifies a repository index, preferring the updated cache and
/// falling back to the image's snapshot. The error names both attempts so a
/// damaged index is never mistaken for an empty repository.
pub fn index() -> Result<Index, String> {
    let trust = fs::trusted_publishers();
    let mut problems = Vec::new();
    let mut best: Option<Index> = None;
    for path in [CACHE_INDEX, IMAGE_INDEX] {
        let text = match fs::with(|v| v.read_file(path)) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(_) => {
                    problems.push(format!("{path}: not UTF-8"));
                    continue;
                }
            },
            Err(_) => continue,
        };
        match repository::parse(&text, &trust) {
            // The newer catalogue wins, so an old cache left from an earlier
            // boot cannot hide an updated index carried by a new image, and a
            // replayed older index cannot displace a newer one.
            Ok(index) => {
                if best.as_ref().is_none_or(|current| index.generated > current.generated) {
                    best = Some(index);
                }
            }
            Err(error) => problems.push(format!("{path}: {error}")),
        }
    }
    if let Some(index) = best {
        return Ok(index);
    }
    if problems.is_empty() {
        Err(String::from("there is no package index on this system (the image carries none and none has been downloaded)"))
    } else {
        Err(problems.join("; "))
    }
}

/// The id and version of every complete installed application.
pub fn installed() -> Vec<(String, Version)> {
    let (apps, _) = fs::with(|v| list(v));
    apps.into_iter().map(|app| (app.manifest.id, app.manifest.version)).collect()
}

pub fn installed_version(id: &str) -> Option<Version> {
    installed().into_iter().find(|(other, _)| other == id).map(|(_, version)| version)
}

/// Reads a staged or cached package's manifest. The bytes are parsed with the
/// same validator the installer uses, so a file that would be refused is never
/// advertised as installable.
fn describe_file(path: &str, cached: bool) -> Option<Available> {
    let meta = fs::with(|v| v.metadata(path)).ok()?;
    if meta.kind != NodeKind::File || meta.size == 0 || meta.size > stoat_pkg::MAX_PACKAGE_BYTES as u64 {
        return None;
    }
    let bytes = fs::with(|v| v.read_file(path)).ok()?;
    let package = stoat_pkg::parse(&bytes, (stoat_protocol::abi::ABI_MAJOR, stoat_protocol::abi::ABI_MINOR)).ok()?;
    let m = &package.manifest;
    Some(Available {
        id: m.id.clone(),
        name: m.name.clone(),
        version: m.version,
        description: m.description.clone(),
        category: String::from("Application"),
        download: meta.size,
        depends: m.depends.clone(),
        path: Some(path.to_string()),
        cached,
        listed: false,
    })
}

/// Every `.sapp` in one directory, sorted by file name.
fn scan_dir(dir: &str, cached: bool) -> Vec<Available> {
    let Ok(entries) = fs::with(|v| v.read_dir(dir)) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .into_iter()
        .filter(|entry| entry.kind == NodeKind::File && stoat_util::assoc::is_package_name(&entry.name) && !entry.name.starts_with('.'))
        .map(|entry| entry.name)
        .collect();
    names.sort();
    names.into_iter().filter_map(|name| describe_file(&format!("{dir}/{name}"), cached)).collect()
}

/// Staged packages and downloaded packages, in that order (a cached download is
/// the same file the index names, so it is preferred when both exist).
pub fn local_packages() -> Vec<Available> {
    let mut packages = scan_dir(CACHE_PACKAGES, true);
    packages.extend(scan_dir(STAGED, false));
    packages
}

/// A local file for `entry`: the downloaded copy first, then a staged one whose
/// manifest says the same id and version. `None` means the package is listed
/// but its bytes are not on this system.
fn local_for(entry: &IndexEntry, local: &[Available]) -> Option<(String, bool)> {
    if let Some(found) = local.iter().find(|item| item.id == entry.id && item.version == entry.version) {
        return found.path.clone().map(|path| (path, found.cached));
    }
    // A file named exactly as the index says is trusted only if its manifest
    // matches; `describe_file` already refused anything malformed.
    None
}

/// The merged catalogue: index entries (newest version per package) plus any
/// staged package the index does not list. `Err` carries why the index could
/// not be used; the staged packages are still returned in that case.
pub fn available() -> (Vec<Available>, Option<String>) {
    let local = local_packages();
    let mut merged: Vec<Available> = Vec::new();
    let mut index_error = None;
    match index() {
        Ok(index) => {
            for id in index.entries.iter().map(|entry| entry.id.clone()).collect::<Vec<_>>() {
                let Some(entry) = index.best(&id) else { continue };
                let file = local_for(entry, &local);
                merged.push(Available {
                    id: entry.id.clone(),
                    name: entry.name.clone(),
                    version: entry.version,
                    description: entry.description.clone(),
                    category: entry.category.clone(),
                    download: entry.download,
                    depends: entry.depends.clone(),
                    path: file.as_ref().map(|(path, _)| path.clone()),
                    cached: file.as_ref().is_some_and(|(_, cached)| *cached),
                    listed: true,
                });
            }
        }
        Err(error) => index_error = Some(error),
    }
    for package in local {
        let key = package.key();
        if merged.iter().any(|item| item.key() == key) {
            continue;
        }
        merged.push(package);
    }
    merged.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    (merged, index_error)
}

/// Every package whose id, name, description or category contains `query`.
pub fn search(query: &str) -> Vec<Available> {
    let needle = query.to_ascii_lowercase();
    let (catalogue, _) = available();
    let mut found: Vec<Available> = Vec::new();
    for item in catalogue {
        let haystack = format!("{} {} {} {}", item.id, item.name, item.description, item.category).to_ascii_lowercase();
        if !haystack.contains(&needle) {
            continue;
        }
        match found.iter_mut().find(|other| other.id == item.id) {
            Some(best) if best.version < item.version => *best = item,
            Some(_) => {}
            None => found.push(item),
        }
    }
    found.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    found
}

/// Records one completed package operation. Best effort: a full disk must not
/// turn a successful install into a reported failure.
pub fn record(operation: &str, id: &str, version: &Version, extra: &str) {
    let line = format!("{} {operation} {id} {version} {extra}\n", crate::time::uptime_ms());
    let _ = fs::with(|v| {
        v.create_dir_all(CACHE_DIR)?;
        v.append_file(HISTORY, line.as_bytes())
    });
}

/// `pkg history`: the most recent operations, newest first.
pub fn history(limit: usize) -> Vec<String> {
    let Ok(bytes) = fs::with(|v| v.read_file(HISTORY)) else { return Vec::new() };
    let Ok(text) = String::from_utf8(bytes) else { return Vec::new() };
    let mut lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    lines.reverse();
    lines
        .into_iter()
        .take(limit)
        .map(|line| {
            // `uptime-ms operation id version extra`
            let mut parts = line.splitn(5, ' ');
            let time = parts.next().unwrap_or("?");
            let operation = parts.next().unwrap_or("?");
            let id = parts.next().unwrap_or("?");
            let version = parts.next().unwrap_or("?");
            let extra = parts.next().unwrap_or("");
            let seconds: u64 = time.parse().unwrap_or(0) / 1000;
            if extra.is_empty() {
                format!("{seconds:>6} s  {operation:<9} {id} {version}")
            } else {
                format!("{seconds:>6} s  {operation:<9} {id} {version} ({extra})")
            }
        })
        .collect()
}

/// Removes the downloaded package cache and the updated index. Staged packages
/// are initramfs files and cannot be removed, so they are left alone.
pub fn clean_cache() -> Result<u64, String> {
    let mut freed = 0u64;
    let mut failed = Vec::new();
    for dir in [CACHE_PACKAGES, CACHE_INDEX] {
        // CACHE_INDEX is one file; CACHE_PACKAGES is a directory whose entries
        // are removed one by one (a directory remove would fail or, worse, only
        // succeed when it happened to be empty).
        let paths: Vec<String> = match fs::with(|v| v.metadata(dir)) {
            Ok(meta) if meta.kind == NodeKind::File => alloc::vec![String::from(dir)],
            _ => fs::with(|v| v.read_dir(dir))
                .map(|entries| entries.into_iter().map(|entry| format!("{dir}/{}", entry.name)).collect())
                .unwrap_or_default(),
        };
        for path in paths {
            let size = fs::with(|v| v.metadata(&path)).map(|meta| meta.size).unwrap_or(0);
            match fs::with(|v| v.remove(&path)) {
                Ok(()) => freed += size,
                Err(error) => failed.push(format!("{path}: {error}")),
            }
        }
    }
    if failed.is_empty() { Ok(freed) } else { Err(failed.join("; ")) }
}
