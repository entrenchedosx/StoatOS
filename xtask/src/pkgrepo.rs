//! The public package repository (github.com/entrenchedosx/StoatPackages) and the commands that use it.
//!
//! * `cargo xtask get --list` shows what the repository offers.
//! * `cargo xtask get <name>...` downloads packages into `build/stoat-packages/`, checks each one's
//!   SHA-256 against the repository's `packages.txt`, and checks the package itself the way the
//!   installer will: structure, checksums, and a signature from a publisher in `assets/trusted-publishers`.
//! * `cargo xtask run --package <name|file>...` starts StoatOS with those packages ready to install.
//! * `cargo xtask app-sign --path in.sapp --key publisher.key [--out out.sapp]` signs a package with
//!   a publisher key (used by whoever maintains the repository).
//!
//! StoatOS itself cannot download over HTTPS yet, so the download happens here on the host and the
//! package reaches the guest as `/usr/share/packages/<file>`, where the Apps window lists it.

use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};
use stoat_pkg::TrustedPublishers;

use crate::util::{self, Result, err};

/// Where the packages live. The index is `packages.txt` at the root.
pub const REPOSITORY: &str = "https://github.com/entrenchedosx/StoatPackages";
/// Where files are fetched from: the repository, or `STOAT_PACKAGES_URL` (a fork, a mirror, or a local
/// checkout as `file:///...`).
fn raw() -> String {
    std::env::var("STOAT_PACKAGES_URL")
        .map(|url| url.trim_end_matches('/').to_string())
        .unwrap_or_else(|_| stoat_pkg::repository::WEB_ROOT.to_string())
}
/// The publisher keys StoatOS trusts by default. Public keys only.
pub const TRUST_FILE: &str = "assets/trusted-publishers";

const ABI: (u32, u32) = (stoat_protocol::abi::ABI_MAJOR, stoat_protocol::abi::ABI_MINOR);

/// One line of `packages.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub version: String,
    pub file: String,
    pub sha256: String,
    pub bytes: u64,
    pub name: String,
    pub description: String,
}

/// Parses `packages.txt`: tab-separated `id version file sha256 bytes name description`; `#` starts a comment.
pub fn parse_index(text: &str) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim_end();
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() != 7 {
            return err(format!("packages.txt line {}: expected 7 tab-separated fields, found {}", number + 1, fields.len()));
        }
        let bytes = fields[4].parse().map_err(|_| format!("packages.txt line {}: the size is not a number", number + 1))?;
        if fields[2].contains('/')
            || fields[2].contains('\\')
            || !stoat_util::assoc::is_package_name(fields[2])
            || fields[2].starts_with('.')
        {
            return err(format!("packages.txt line {}: {:?} is not a plain .sapp file name", number + 1, fields[2]));
        }
        if fields[3].len() != 64 || !fields[3].bytes().all(|b| b.is_ascii_hexdigit()) {
            return err(format!("packages.txt line {}: the checksum is not 64 hexadecimal characters", number + 1));
        }
        entries.push(Entry {
            id: fields[0].to_string(),
            version: fields[1].to_string(),
            file: fields[2].to_string(),
            sha256: fields[3].to_ascii_lowercase(),
            bytes,
            name: fields[5].to_string(),
            description: fields[6].to_string(),
        });
    }
    Ok(entries)
}

fn sha256_hex(bytes: &[u8]) -> String {
    stoat_pkg::hex(&Sha256::digest(bytes))
}

pub fn cache_dir() -> PathBuf {
    util::build_dir().join("stoat-packages")
}

/// Downloads `url` to `out` with curl (which Windows 10+, macOS and Linux all ship).
fn download(url: &str, out: &Path) -> Result<()> {
    let curl = util::which("curl").ok_or("`curl` was not found. Install it, or download the file from the repository page by hand")?;
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let status = Command::new(curl)
        .args(["--fail", "--silent", "--show-error", "--location", "--retry", "2", "--connect-timeout", "20", "--output"])
        .arg(out)
        .arg(url)
        .status()?;
    if !status.success() {
        return err(format!("couldn't download {url} (curl {status}). Check your internet connection"));
    }
    Ok(())
}

fn index() -> Result<Vec<Entry>> {
    let path = cache_dir().join("packages.txt");
    download(&format!("{}/packages.txt", raw()), &path)?;
    parse_index(&std::fs::read_to_string(&path)?)
}

fn trusted() -> Result<TrustedPublishers> {
    let path = util::repo_root().join(TRUST_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
    Ok(TrustedPublishers::parse(&text)?)
}

/// Checks `bytes` against the index entry and the trusted publishers, as the installer will.
pub fn verify(entry: &Entry, bytes: &[u8], trust: &TrustedPublishers) -> Result<String> {
    if sha256_hex(bytes) != entry.sha256 {
        return err(format!(
            "{}: the download doesn't match the checksum in packages.txt. Try again; if it keeps failing, don't use it",
            entry.file
        ));
    }
    let package = stoat_pkg::parse(bytes, ABI).map_err(|e| format!("{}: not a valid package ({e})", entry.file))?;
    if package.manifest.id != entry.id || package.manifest.version.to_string() != entry.version {
        return err(format!(
            "{}: the package says it is {} {} but packages.txt says {} {}",
            entry.file, package.manifest.id, package.manifest.version, entry.id, entry.version
        ));
    }
    let publisher = package.publisher(trust).map_err(|e| format!("{}: StoatOS wouldn't install this ({e})", entry.file))?;
    Ok(publisher.name.clone())
}

/// Downloads (or finds in the cache) the package called `name`, verified. Returns its path.
pub fn fetch(name: &str, entries: &[Entry], trust: &TrustedPublishers) -> Result<PathBuf> {
    let entry = entries.iter().find(|e| e.id == name).ok_or_else(|| {
        let known: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        format!("there is no package called {name:?}. Available: {}", known.join(", "))
    })?;
    let path = cache_dir().join(&entry.file);
    let cached_ok = std::fs::read(&path).is_ok_and(|bytes| verify(entry, &bytes, trust).is_ok());
    if !cached_ok {
        println!("downloading {} {} ({} KiB)...", entry.name, entry.version, entry.bytes.div_ceil(1024));
        download(&format!("{}/packages/{}", raw(), entry.file), &path)?;
    }
    let bytes = std::fs::read(&path)?;
    let signer = verify(entry, &bytes, trust).inspect_err(|_| {
        let _ = std::fs::remove_file(&path);
    })?;
    println!("  {} {}  ok (signed by {signer})", entry.name, entry.version);
    Ok(path)
}

/// `cargo xtask get [--list] [name...]`
pub fn get(opts: &crate::Options) -> Result<()> {
    let entries = index()?;
    if opts.positional.is_empty() {
        println!("Packages in {REPOSITORY}:\n");
        for e in &entries {
            println!("  {:<10} {:<8} {:>6} KiB  {}", e.id, e.version, e.bytes.div_ceil(1024), e.description);
        }
        println!("\nGet one:      cargo xtask get <name>");
        println!("Try it:       cargo xtask run --package <name>");
        return Ok(());
    }
    let trust = trusted()?;
    let mut names = Vec::new();
    for name in &opts.positional {
        let path = fetch(name, &entries, &trust)?;
        names.push((name.clone(), path));
    }
    println!("\nSaved in {}\n", cache_dir().display());
    println!("To install in StoatOS:");
    println!("  1. cargo xtask run --package {}", names.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(" --package "));
    println!("  2. In StoatOS, open Apps. The package is listed under \"Ready to install\". Click Install.");
    Ok(())
}

/// Turns `--package` arguments into image resources: a file path, or a package name from the repository.
pub fn resources_for(packages: &[String]) -> Result<Vec<(String, Vec<u8>)>> {
    let mut resources = Vec::new();
    let mut entries = None;
    let mut trust = None;
    for item in packages {
        let path = PathBuf::from(item);
        let path = if path.is_file() {
            path
        } else {
            if entries.is_none() {
                entries = Some(index()?);
                trust = Some(trusted()?);
            }
            fetch(item, entries.as_deref().unwrap_or_default(), trust.as_ref().ok_or("no trusted publishers")?)?
        };
        let name = path.file_name().ok_or("bad package path")?.to_string_lossy().into_owned();
        resources.push((format!("/usr/share/packages/{name}"), std::fs::read(&path)?));
    }
    Ok(resources)
}

/// `cargo xtask app-sign --path in.sapp --key publisher.key [--out out.sapp]`
pub fn app_sign(opts: &crate::Options) -> Result<()> {
    let input = opts.native_path.as_deref().ok_or("app-sign needs --path <package.sapp>")?;
    let key_path = opts.package_key.as_deref().ok_or("app-sign needs --key <publisher.key>")?;
    let key = crate::trust::load_key(key_path)?;
    let signed =
        stoat_pkg::signing::resign_package(&std::fs::read(input)?, &key).map_err(|e| format!("couldn't sign {}: {e}", input.display()))?;
    let out = opts.native_out.clone().unwrap_or_else(|| input.to_path_buf());
    std::fs::write(&out, &signed)?;
    println!("signed {} ({} KiB) with the key whose public half is {}", out.display(), signed.len().div_ceil(1024), key.public_hex());
    Ok(())
}

/// The category and licence a published package declares. Kept here, next to
/// the publisher, so a wrong label is a one-line fix and not a rebuild of the
/// application.
fn metadata_for(id: &str) -> (&'static str, &'static str) {
    match id {
        "stoatdev" => ("Development", "MIT + LGPL-2.1"),
        "stoatcode" => ("Development", "MIT"),
        "ent" | "yara" => ("System Tools", "MIT"),
        "ssdeep" => ("Malware Analysis", "GPL-2.0"),
        "xorsearch" => ("Malware Analysis", "Public Domain"),
        "foremost" | "pngcheck" => ("Forensics", "MIT"),
        "jhead" => ("Forensics", "Public Domain"),
        "xxhsum" => ("Integrity", "BSD-2-Clause"),
        "rhash" => ("Integrity", "0BSD"),
        "dump-pe" => ("Malware Analysis", "MIT"),
        "cstool" => ("Malware Analysis", "BSD-3-Clause"),
        "passwdqc" => ("Credential Auditing", "0BSD"),
        "stoat-pcap" => ("Network Analysis", "MIT"),
        "stoat-hash" => ("Integrity", "MIT"),
        "stoat-fuzz" => ("Fuzzing", "MIT"),
        "brssl" => ("Certificate Tools", "MIT"),
        "argon2" => ("Cryptography", "CC0-1.0 / Apache-2.0"),
        "stoatwin" => ("System Tools", "MIT"),
        _ => ("Utilities", "MIT"),
    }
}

/// `cargo xtask pkg-index [--path <dir>] [--key <publisher.key>] [--out <file>]`
///
/// Generates the signed index a repository publishes next to its `packages/`
/// directory. Every `.sapp` is parsed and validated with the installer's own
/// checks, so a package this system would refuse can never be listed. Without
/// `--key` the validation publisher signs the result: useful for fixtures,
/// trusted only by images built for testing.
///
/// The index is written as an untrusted file first and then read back through
/// [`stoat_pkg::repository::parse`] with the signing key as the sole trusted
/// publisher, so what ships has already passed the check the guest performs.
pub fn package_index(opts: &crate::Options) -> Result<()> {
    use std::time::{SystemTime, UNIX_EPOCH};

    let dir = opts.native_path.clone().unwrap_or_else(|| util::build_dir().join("stoatdev"));
    if !dir.is_dir() {
        return err(format!("{} is not a directory of .sapp files (build them first: cargo xtask stoatdev)", dir.display()));
    }
    let (key, signer) = match &opts.package_key {
        Some(path) => (crate::trust::load_key(path)?, String::from("the publisher key supplied")),
        None => (crate::trust::test_key(), String::from("the validation publisher (test images only)")),
    };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)?
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "sapp"))
        .collect();
    paths.sort();
    if paths.is_empty() {
        return err(format!("{} holds no .sapp packages", dir.display()));
    }
    let mut signer_trust = TrustedPublishers::new();
    signer_trust.add(key.public_key(), "the signing key");
    let mut entries: Vec<stoat_pkg::repository::IndexEntry> = Vec::new();
    let mut skipped = 0usize;
    for path in paths {
        let file = path.file_name().ok_or("bad package path")?.to_string_lossy().into_owned();
        let bytes = std::fs::read(&path)?;
        // A file that the installer would refuse is reported and left out; it
        // is never listed as installable just because it sits in the directory.
        let package = match stoat_pkg::parse(&bytes, ABI) {
            Ok(package) => package,
            Err(error) => {
                println!("warning: skipped {file}: {error}");
                skipped += 1;
                continue;
            }
        };
        if let Err(error) = package.publisher(&signer_trust) {
            println!("warning: skipped {file}: the signing key does not verify this package ({error})");
            skipped += 1;
            continue;
        }
        let manifest = &package.manifest;
        let (category, license) = metadata_for(&manifest.id);
        entries.push(stoat_pkg::repository::IndexEntry {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            version: manifest.version,
            description: manifest.description.clone(),
            category: String::from(category),
            license: String::from(license),
            abi: manifest.min_abi,
            arch: String::from(stoat_pkg::repository::ARCH),
            download: bytes.len() as u64,
            installed: package.total_bytes(),
            sha256: Sha256::digest(&bytes).into(),
            file,
            depends: manifest.depends.clone(),
            notes: String::new(),
        });
    }
    // One entry per id and version. A legacy file with the same contents under
    // another name must not make the index unreadable; the canonical
    // `<id>-<version>.sapp` wins and the other is reported.
    entries.sort_by(|a, b| a.id.cmp(&b.id).then(a.version.cmp(&b.version)));
    let mut unique: Vec<stoat_pkg::repository::IndexEntry> = Vec::new();
    for entry in entries {
        if let Some(existing) = unique.iter().position(|other| other.id == entry.id && other.version == entry.version) {
            let canonical = format!("{}-{}.sapp", entry.id, entry.version);
            if entry.file == canonical && unique[existing].file != canonical {
                println!("warning: {} {} is listed once; {} is the superseded copy", entry.id, entry.version, unique[existing].file);
                unique[existing] = entry;
            } else {
                println!("warning: {} {} is listed once; {} is the superseded copy", entry.id, entry.version, entry.file);
            }
            skipped += 1;
            continue;
        }
        unique.push(entry);
    }
    let entries = unique;
    if entries.is_empty() {
        return err(format!("{} holds no package this publisher signs and this system accepts", dir.display()));
    }
    let generated = SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs()).unwrap_or(0);
    let body = stoat_pkg::repository::body_text(generated, &entries);
    let text = stoat_pkg::repository::sign_body(&body, &key);
    let mut trust = TrustedPublishers::new();
    trust.add(key.public_key(), "index check");
    let verified = stoat_pkg::repository::parse(&text, &trust).map_err(|error| format!("the generated index does not verify: {error}"))?;
    if skipped > 0 {
        println!("{skipped} file(s) were not listed; see the warnings above");
    }
    let out = opts.native_out.clone().unwrap_or_else(|| cache_dir().join("index"));
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&out, &text)?;
    println!("package index: {} entries, signed by {signer}", verified.entries.len());
    for entry in &verified.entries {
        println!("  {:<10} {:<8} {:<8} {:>7}  {}", entry.id, entry.version, entry.category, entry.download.div_ceil(1024), entry.name);
    }
    println!("index: {}", out.display());
    println!("Publish it beside `packages/` in the repository; guests read it after `pkg update`.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "ae47900f097baa7fbcccb55cf2eadf0196e41a1959190e41d2710bfec1418be2";

    #[test]
    fn the_index_is_read_and_checked() {
        let text = format!("# comment\n\nent\t1.0.0\tent-1.0.0.sapp\t{SHA}\t60000\tENT\tMeasures randomness\n");
        let entries = parse_index(&text).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "ent");
        assert_eq!(entries[0].bytes, 60000);
        assert_eq!(entries[0].description, "Measures randomness");
        assert!(parse_index("ent\t1.0.0\tent.sapp\tshort\t1\tENT\td").is_err());
        assert!(parse_index(&format!("ent\t1.0.0\t../ent.sapp\t{SHA}\t1\tENT\td")).is_err(), "no path tricks in file names");
        assert!(parse_index(&format!("ent\t1.0.0\tent.zip\t{SHA}\t1\tENT\td")).is_err());
        assert!(parse_index("only\tthree\tfields").is_err());
    }

    #[test]
    fn a_download_that_does_not_match_its_checksum_is_refused() {
        let entry = Entry {
            id: "ent".into(),
            version: "1.0.0".into(),
            file: "ent-1.0.0.sapp".into(),
            sha256: SHA.into(),
            bytes: 3,
            name: "ENT".into(),
            description: String::new(),
        };
        let error = verify(&entry, b"abc", &TrustedPublishers::new()).unwrap_err().to_string();
        assert!(error.contains("checksum"), "{error}");
    }
}
