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
//! Downloads are discovered in the Downloads folder and the package cache. History lines are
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
/// A signed repository on the persistent volume. Every writable volume a
/// current build creates carries this next to the desktop packages, so the
/// catalogue and its archives survive a reboot and do not consume boot-image
/// space. It is ordinary writable storage, not part of the kernel contract.
pub const REPOSITORY_DIR: &str = "/home/.stoatos/repository";
pub const REPOSITORY_INDEX: &str = "/home/.stoatos/repository/index";
pub const REPOSITORY_PACKAGES: &str = "/home/.stoatos/repository/packages";
/// The writable cache: the updated index, downloaded packages and history.
pub const CACHE_DIR: &str = "/home/stoat/.cache/stoatpkg";
pub const CACHE_INDEX: &str = "/home/stoat/.cache/stoatpkg/index";
const CACHE_INDEX_VERSIONS: &str = "/home/stoat/.cache/stoatpkg/catalogues";
pub const CACHE_PACKAGES: &str = "/home/stoat/.cache/stoatpkg/packages";
pub const HISTORY: &str = "/home/stoat/.cache/stoatpkg/history";
/// Packages staged in the boot image by `cargo xtask run --package`.
pub const STAGED: &str = "/usr/share/packages";
pub const DOWNLOADS: &str = "/home/stoat/Downloads";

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
    /// Complete archive checksum. For catalogue rows this comes from the signed index.
    pub archive_sha256: [u8; 32],
    pub repository_file: Option<String>,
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
    let mut candidates =
        alloc::vec![(String::from(CACHE_INDEX), None), (String::from(REPOSITORY_INDEX), None), (String::from(IMAGE_INDEX), None),];
    let mut generations: Vec<u64> = fs::with(|v| v.read_dir(CACHE_INDEX_VERSIONS))
        .unwrap_or_default()
        .iter()
        .filter(|entry| entry.kind == NodeKind::File)
        .filter_map(|entry| entry.name.parse().ok())
        .collect();
    generations.sort_unstable_by(|left, right| right.cmp(left));
    candidates.extend(generations.into_iter().map(|generation| (format!("{CACHE_INDEX_VERSIONS}/{generation}"), Some(generation))));
    for (path, generation) in candidates {
        if let (Some(current), Some(number)) = (&best, generation)
            && number <= current.generated
        {
            break;
        }
        let text = match fs::with(|v| {
            if v.metadata(&path)?.size > repository::MAX_INDEX_BYTES as u64 {
                return Err(stoat_vfs::VfsError::NoSpace);
            }
            v.read_file(&path)
        }) {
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
            Ok(index) if generation.is_none_or(|number| number == index.generated) => {
                if best.as_ref().is_none_or(|current| index.generated > current.generated) {
                    best = Some(index);
                }
            }
            Ok(_) => problems.push(format!("{path}: signed generation does not match its filename")),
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

/// Imports a newer signed catalogue from a file the user has downloaded.
pub fn update_index(path: &str) -> Result<Index, String> {
    let bytes = fs::with(|v| {
        if v.metadata(path)?.size > repository::MAX_INDEX_BYTES as u64 {
            return Err(stoat_vfs::VfsError::NoSpace);
        }
        v.read_file(path)
    })
    .map_err(|error| format!("{path}: {error}"))?;
    let text = core::str::from_utf8(&bytes).map_err(|_| String::from("catalogue must be UTF-8"))?;
    let trust = fs::trusted_publishers();
    let incoming = repository::parse(text, &trust).map_err(|error| error.to_string())?;
    if index().is_ok_and(|current| incoming.generated <= current.generated) {
        return Err(String::from("the signed catalogue must be newer than the active one"));
    }
    // Distinct generations have distinct paths. A concurrent import of a
    // lower generation cannot replace the highest verified catalogue.
    let target = format!("{CACHE_INDEX_VERSIONS}/{}", incoming.generated);
    fs::with(|v| {
        v.create_dir_all(CACHE_INDEX_VERSIONS)?;
        v.write_file(&target, &bytes)
    })
    .map_err(|error| error.to_string())?;
    crate::log::info!("pkg", "catalogue imported generation {}", incoming.generated);
    Ok(incoming)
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
        archive_sha256: stoat_pkg::sha256(&bytes),
        repository_file: None,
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
    packages.extend(scan_dir(REPOSITORY_PACKAGES, false));
    packages.extend(scan_dir(STAGED, false));
    packages.extend(scan_dir(DOWNLOADS, false));
    packages
}

/// A local file for `entry`: the downloaded copy first, then a staged one whose
/// manifest says the same id and version. `None` means the package is listed
/// but its bytes are not on this system.
fn local_for(entry: &IndexEntry, local: &[Available]) -> Option<(String, bool)> {
    if let Some(found) = local.iter().find(|item| {
        item.id == entry.id && item.version == entry.version && item.download == entry.download && item.archive_sha256 == entry.sha256
    }) {
        return found.path.clone().map(|path| (path, found.cached));
    }
    None
}

/// Signed catalogue versions and local packages with no corresponding entry.
/// Local packages remain usable when the catalogue cannot be read.
pub fn available() -> (Vec<Available>, Option<String>) {
    let local = local_packages();
    let mut merged: Vec<Available> = Vec::new();
    let mut index_error = None;
    match index() {
        Ok(index) => {
            for entry in &index.entries {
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
                    archive_sha256: entry.sha256,
                    repository_file: Some(entry.file.clone()),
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

/// Removes cached archives. Signed catalogue generations are retained so this
/// operation cannot make an older catalogue eligible for import again.
pub fn clean_cache() -> Result<u64, String> {
    let mut freed = 0u64;
    let mut failed = Vec::new();
    for entry in fs::with(|v| v.read_dir(CACHE_PACKAGES)).unwrap_or_default() {
        if entry.kind != NodeKind::File || !stoat_util::assoc::is_package_name(&entry.name) {
            continue;
        }
        let path = format!("{CACHE_PACKAGES}/{}", entry.name);
        let size = fs::with(|v| v.metadata(&path)).map(|meta| meta.size).unwrap_or(0);
        match fs::with(|v| v.remove(&path)) {
            Ok(()) => freed += size,
            Err(error) => failed.push(format!("{path}: {error}")),
        }
    }
    if failed.is_empty() { Ok(freed) } else { Err(failed.join("; ")) }
}
