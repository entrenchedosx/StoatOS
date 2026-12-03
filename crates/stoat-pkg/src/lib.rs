//! The StoatOS application package (`.sapp`) format and the transactional
//! installer behind it.
//!
//! A package is one file: a manifest, a table of files with their SHA-256
//! digests and sizes, the file contents, and a trailing digest over everything
//! before it. [`parse`] checks all of that (and that the executable is a
//! static x86-64 ELF the loader accepts) before anything touches a disk.
//!
//! **A digest is integrity, not trust; the signature is what carries trust.**
//! Format 2 packages carry an ECDSA P-256 signature (SHA-256, deterministic
//! per RFC 6979) over a domain-separated digest of the package body (header,
//! manifest, file table and every file's bytes), so the signature covers the
//! identifier, version, executable, declared permissions, dependency list, paths
//! and contents. The system installs a
//! package only when a public key in `/etc/trusted-publishers` verifies it; the
//! private key never exists in the guest. Unsigned packages are refused for
//! installation (they can still be inspected). The `publisher` string is a
//! claim that only the signature makes meaningful.
//!
//! This is package authentication, not a verified boot chain: the kernel and
//! initramfs are trusted as delivered, there is no revocation or rollback
//! protection, and a trusted publisher can sign anything it likes.
//! Installed applications run with no special privileges, so a package
//! cannot request any: a manifest that lists a capability is refused.
//!
//! Installed applications live in `/home/stoat/Applications/<id>/`. The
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
pub mod repository;

use sha2::{Digest, Sha256};
use stoat_vfs::{NodeKind, VfsError};

/// Where installed applications live.
pub const APPLICATIONS: &str = "/home/stoat/Applications";
/// Per-application persistent data, kept across upgrades and uninstalls.
pub const APP_DATA: &str = "/home/stoat/AppData";
/// Scratch space for installs and removals; emptied by [`recover`].
pub const STAGING: &str = "/home/stoat/Applications/.staging";
/// The manifest's name inside an installed application's directory.
pub const MANIFEST_FILE: &str = "manifest";
/// Optional package file declaring the file extensions this application opens.
/// One extension per line; it is covered by the package signature like every
/// other file. Older systems simply ignore it.
pub const ASSOCIATIONS_FILE: &str = "share/associations";

pub const MAGIC: &[u8; 8] = b"STOATAPP";
const LEGACY_MAGIC: &[u8; 8] = b"TIGERAPP";

/// Checks the archive marker. Importers still call `parse` and verify the
/// publisher before acting on package contents.
pub fn has_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC) || bytes.starts_with(LEGACY_MAGIC)
}
/// Current format: format 1 plus the signature block and `depends`.
pub const FORMAT_VERSION: u16 = 2;
/// The unsigned format written before Phase 35. It still parses (for
/// inspection and for refusing it with an accurate reason) but never installs.
pub const LEGACY_FORMAT_VERSION: u16 = 1;
pub const MAX_PACKAGE_BYTES: usize = 24 * 1024 * 1024;
pub const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_FILES: usize = 128;
pub const MAX_MANIFEST_BYTES: usize = 4096;
pub const SIGNATURE_BYTES: usize = 64;
/// A SEC1 P-256 public key is 33 (compressed) or 65 (uncompressed) bytes; the
/// trust file accepts either encoding and `from_sec1_bytes` is the judge.
pub const PUBLISHER_KEY_MAX_BYTES: usize = 65;
pub const MAX_DEPENDENCIES: usize = 8;
/// The trusted-publisher list the kernel reads. An initramfs file, so only the
/// image builder can change it; Ring 3 cannot write it.
pub const TRUST_FILE: &str = "/etc/trusted-publishers";
const MAX_PATH_BYTES: usize = 200;
const MAX_DEPTH: usize = 8;
/// Domain separation: a signature over these bytes cannot be replayed as a
/// signature over any other StoatOS structure.
const SIGNING_DOMAIN: &[u8] = b"STOATOS-SAPP-SIGNATURE-V2\0";
const LEGACY_SIGNING_DOMAIN: &[u8] = b"TIGEROS-TAPP-SIGNATURE-V2\0";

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
    /// The package carries no publisher signature, so it cannot be installed.
    Unsigned,
    /// A signature is present but no trusted publisher key verifies it: either
    /// the key is not trusted or the package was altered after signing.
    Untrusted,
}

impl fmt::Display for PkgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAPackage => f.write_str("this is not a StoatOS application package"),
            Self::Truncated => f.write_str("the package is incomplete (truncated)"),
            Self::TooLarge => f.write_str("the package is larger than this system accepts"),
            Self::Corrupt => f.write_str("the package is damaged: its checksum does not match"),
            Self::FileCorrupt(path) => write!(f, "the package is damaged: {path} does not match its checksum"),
            Self::Manifest(why) => write!(f, "invalid manifest: {why}"),
            Self::BadPath(path) => write!(f, "the package contains an unsafe file path: {path:?}"),
            Self::BadExecutable(why) => write!(f, "the application's executable cannot run on StoatOS: {why}"),
            Self::AbiTooNew { needed, have } => {
                write!(f, "the application needs system interface {}.{} but this system provides {}.{}", needed.0, needed.1, have.0, have.1)
            }
            Self::BadIcon(why) => write!(f, "the application icon is invalid: {why}"),
            Self::Capability(name) => {
                write!(f, "the application asks for the {name:?} privilege; installed applications cannot be granted any")
            }
            Self::Unsigned => f.write_str(
                "the package is not signed by any trusted publisher; StoatOS installs only signed packages",
            ),
            Self::Untrusted => f.write_str(
                "no trusted publisher signed this package (the signature is not from a trusted key, or the package was altered after it was signed)",
            ),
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
    /// The package needs another application that is not installed.
    MissingDependency(String),
    /// Another installed application depends on this one, so removing it would
    /// break that application.
    RequiredBy(String),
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
            Self::MissingDependency(id) => {
                write!(f, "this application needs {id}, which is not installed; install {id} first")
            }
            Self::RequiredBy(id) => {
                write!(f, "{id} is installed and depends on this application; remove {id} first")
            }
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
    /// Other application ids that must be installed first. Signed with the rest
    /// of the manifest; resolved against the installed registry.
    pub depends: Vec<String>,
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

/// A declared file extension: lowercase ASCII letters/digits, short, and not a
/// package or executable extension the system must keep in control.
pub fn valid_association(extension: &str) -> bool {
    (1..=16).contains(&extension.len())
        && extension.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && !matches!(extension, "sapp" | "tapp" | "elf" | "exe")
}

/// Parses the optional `share/associations` declaration. Comments and blank
/// lines are allowed; an unknown or unsafe extension refuses the package, so a
/// bad declaration can never reach the file manager.
pub fn parse_associations(bytes: &[u8]) -> Result<Vec<String>, String> {
    let text = core::str::from_utf8(bytes).map_err(|_| String::from("associations must be UTF-8"))?;
    let mut extensions: Vec<String> = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let extension = line.trim().to_ascii_lowercase();
        if extension.is_empty() || extension.starts_with('#') {
            continue;
        }
        if !valid_association(&extension) {
            return Err(format!("line {}: {:?} is not a safe file extension", number + 1, extension));
        }
        if extensions.contains(&extension) {
            return Err(format!("line {}: {extension:?} is listed twice", number + 1));
        }
        if extensions.len() == 16 {
            return Err(String::from("more than 16 file associations"));
        }
        extensions.push(extension);
    }
    Ok(extensions)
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
        let mut depends = Vec::new();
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
                "sapp-version" | "tapp-version" => {
                    if value != "1" || format_seen {
                        return Err(bad("unsupported sapp-version"));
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
                "depends" => depends = value.split(',').map(str::trim).filter(|c| !c.is_empty()).map(String::from).collect(),
                _ => return Err(PkgError::Manifest(format!("unknown key {key:?}"))),
            }
        }
        if !format_seen {
            return Err(bad("sapp-version is missing"));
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
        if depends.len() > MAX_DEPENDENCIES {
            return Err(bad("too many dependencies"));
        }
        for dependency in &depends {
            if !valid_id(dependency) {
                return Err(bad("each dependency must be an application id"));
            }
            if *dependency == id {
                return Err(bad("an application cannot depend on itself"));
            }
            if depends.iter().filter(|other| *other == dependency).count() > 1 {
                return Err(bad("the same dependency is listed twice"));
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
            depends,
        })
    }

    pub fn to_text(&self) -> String {
        let mut text = String::from("sapp-version = 1\n");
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
        if !self.depends.is_empty() {
            text.push_str(&format!("depends = {}\n", self.depends.join(", ")));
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
    /// SHA-256 over the package body: header, manifest, file table and every
    /// file's bytes. This is exactly what a publisher signature covers.
    pub body_digest: [u8; 32],
    /// ECDSA P-256 signature by a publisher, if the package carries one.
    pub signature: Option<[u8; SIGNATURE_BYTES]>,
    legacy: bool,
}

impl Package<'_> {
    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.data.len() as u64).sum()
    }

    pub fn is_signed(&self) -> bool {
        self.signature.is_some()
    }

    /// The trusted publisher whose key validates this package, or why it cannot
    /// be installed: missing signature, or a signature no trusted key verifies.
    /// Verification of the trust list happens here, before any write.
    pub fn publisher<'a>(&self, trust: &'a TrustedPublishers) -> Result<&'a Publisher, PkgError> {
        use p256::ecdsa::signature::Verifier;
        let signature_bytes = self.signature.ok_or(PkgError::Unsigned)?;
        let Ok(signature) = p256::ecdsa::Signature::from_slice(&signature_bytes) else { return Err(PkgError::Untrusted) };
        let message = signing_message(&self.body_digest, self.legacy);
        for publisher in trust.publishers() {
            let Ok(key) = p256::ecdsa::VerifyingKey::from_sec1_bytes(&publisher.key) else { continue };
            if key.verify(&message, &signature).is_ok() {
                return Ok(publisher);
            }
        }
        Err(PkgError::Untrusted)
    }
}

/// Verifies a publisher signature over arbitrary signed metadata (the
/// repository index): a domain tag followed by the SHA-256 of `body`. The same
/// trusted keys that sign packages sign the catalogue, so one publisher model
/// covers both, and a signature made for one purpose cannot be replayed as the
/// other because the domain tags differ.
pub fn verify_message<'a>(trust: &'a TrustedPublishers, domain: &[u8], body: &[u8], signature: &[u8]) -> Result<&'a Publisher, PkgError> {
    use p256::ecdsa::signature::Verifier;
    if signature.len() != SIGNATURE_BYTES {
        return Err(PkgError::Untrusted);
    }
    let Ok(signature) = p256::ecdsa::Signature::from_slice(signature) else { return Err(PkgError::Untrusted) };
    let digest = sha256(body);
    let mut message = Vec::with_capacity(domain.len() + 32);
    message.extend_from_slice(domain);
    message.extend_from_slice(&digest);
    for publisher in trust.publishers() {
        let Ok(key) = p256::ecdsa::VerifyingKey::from_sec1_bytes(&publisher.key) else { continue };
        if key.verify(&message, &signature).is_ok() {
            return Ok(publisher);
        }
    }
    Err(PkgError::Untrusted)
}

/// The bytes a publisher signs: a domain tag and the package body digest.
fn signing_message(body_digest: &[u8; 32], legacy: bool) -> Vec<u8> {
    let domain = if legacy { LEGACY_SIGNING_DOMAIN } else { SIGNING_DOMAIN };
    let mut message = Vec::with_capacity(domain.len() + 32);
    message.extend_from_slice(domain);
    message.extend_from_slice(body_digest);
    message
}

/// Checksums a complete archive for comparison with a signed catalogue entry.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

pub fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Decodes an even-length hexadecimal string into bytes.
fn unhex_vec(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if text.is_empty() || !text.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    for index in (0..text.len()).step_by(2) {
        out.push((hex_value(text.as_bytes()[index])? << 4) | hex_value(text.as_bytes()[index + 1])?);
    }
    Some(out)
}

/// Decodes exactly `N` bytes written as `2N` hexadecimal characters.
fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.trim();
    if text.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for (index, slot) in out.iter_mut().enumerate() {
        let high = hex_value(text.as_bytes()[index * 2])?;
        let low = hex_value(text.as_bytes()[index * 2 + 1])?;
        *slot = (high << 4) | low;
    }
    Some(out)
}

// -------------------------------------------------------------------- trust

/// A public key the system accepts packages from, and the name shown for it.
/// The key is a compressed SEC1 P-256 point (33 bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Publisher {
    pub key: Vec<u8>,
    pub name: String,
}

/// The trusted-publisher list (`/etc/trusted-publishers`). An empty list trusts
/// nobody: with no key installed, every package is refused for installation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrustedPublishers {
    publishers: Vec<Publisher>,
}

impl TrustedPublishers {
    pub fn new() -> TrustedPublishers {
        TrustedPublishers { publishers: Vec::new() }
    }

    pub fn add(&mut self, key: Vec<u8>, name: &str) {
        self.publishers.push(Publisher { key, name: name.to_string() });
    }

    pub fn publishers(&self) -> &[Publisher] {
        &self.publishers
    }

    pub fn is_empty(&self) -> bool {
        self.publishers.is_empty()
    }

    pub fn len(&self) -> usize {
        self.publishers.len()
    }

    /// Parses the trust file. One publisher per line:
    ///
    /// ```text
    /// ecdsa-p256 <66 hex characters> <display name>
    /// ```
    /// The key is a compressed SEC1 point. `#` starts a comment. A malformed
    /// line is an error, not skipped: a trust file whose meaning is unclear must
    /// trust nobody (the caller then installs nothing rather than quietly
    /// accepting a weaker list).
    pub fn parse(text: &str) -> Result<TrustedPublishers, String> {
        let mut trust = TrustedPublishers::new();
        for (number, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let number = number + 1;
            let mut words = line.split_whitespace();
            let algorithm = words.next().unwrap_or_default();
            if algorithm != "ecdsa-p256" {
                return Err(format!("line {number}: the only supported algorithm is ecdsa-p256"));
            }
            let Some(key) = words.next().and_then(unhex_vec) else {
                return Err(format!("line {number}: expected a hexadecimal SEC1 P-256 public key"));
            };
            if key.len() > PUBLISHER_KEY_MAX_BYTES || p256::ecdsa::VerifyingKey::from_sec1_bytes(&key).is_err() {
                return Err(format!("line {number}: this is not a valid SEC1 P-256 public key"));
            }
            let name = words.collect::<Vec<_>>().join(" ");
            if name.is_empty() || name.chars().count() > 60 || !printable(&name) {
                return Err(format!("line {number}: a publisher needs a name of 1-60 printable characters"));
            }
            if trust.publishers.iter().any(|publisher| publisher.key == key) {
                return Err(format!("line {number}: this key is listed twice"));
            }
            trust.publishers.push(Publisher { key, name });
        }
        Ok(trust)
    }
}

// ------------------------------------------------------------------ signing

/// Building signed packages. Called on the host (the private key must never be
/// inside the guest); the kernel compiles only verification.
pub mod signing {
    use super::{FORMAT_VERSION, PkgError, SIGNATURE_BYTES, structure};
    use alloc::string::String;
    use alloc::vec::Vec;

    /// A P-256 private key: a 32-byte big-endian scalar below the curve order.
    pub struct SigningKey {
        inner: p256::ecdsa::SigningKey,
    }

    impl SigningKey {
        pub fn from_seed(seed: &[u8; 32]) -> Result<SigningKey, String> {
            Ok(SigningKey {
                inner: p256::ecdsa::SigningKey::from_slice(seed)
                    .map_err(|_| String::from("this 32-byte value is not a valid P-256 private key"))?,
            })
        }

        /// Reads a key from 64 hexadecimal characters (a 32-byte P-256 scalar).
        pub fn from_hex(text: &str) -> Result<SigningKey, String> {
            let seed = super::unhex::<32>(text)
                .ok_or_else(|| String::from("the signing key must be 64 hexadecimal characters (a 32-byte P-256 private key)"))?;
            SigningKey::from_seed(&seed)
        }

        /// The SEC1 public key the trust file records.
        pub fn public_key(&self) -> alloc::vec::Vec<u8> {
            self.inner.verifying_key().to_sec1_bytes().into_vec()
        }

        pub fn public_hex(&self) -> String {
            super::hex(&self.public_key())
        }

        pub fn sign_message(&self, message: &[u8]) -> [u8; SIGNATURE_BYTES] {
            use p256::ecdsa::signature::Signer;
            let signature: p256::ecdsa::Signature = self.inner.sign(message);
            signature.to_bytes().into()
        }

        /// Signs signed metadata such as the repository index: a domain tag
        /// followed by the SHA-256 of the body.
        pub fn sign_metadata(&self, domain: &[u8], body: &[u8]) -> [u8; SIGNATURE_BYTES] {
            let digest = super::sha256(body);
            let mut message = alloc::vec::Vec::with_capacity(domain.len() + 32);
            message.extend_from_slice(domain);
            message.extend_from_slice(&digest);
            self.sign_message(&message)
        }
    }

    /// Replaces a package's signature with `key`'s: the way a package signed
    /// by one publisher (for example a validation build) is re-issued by
    /// another. The files and manifest are untouched, so the body digest, and
    /// with it what the new signature covers, is the same as before.
    pub fn resign_package(bytes: &[u8], key: &SigningKey) -> Result<Vec<u8>, PkgError> {
        let parsed = structure(bytes)?;
        if parsed.format != FORMAT_VERSION {
            return Err(PkgError::NotAPackage);
        }
        // Signed format 2 is body, a one flag byte, the signature, then the digest.
        let tail = if parsed.signature.is_some() { 33 + SIGNATURE_BYTES } else { 33 };
        if bytes.len() < tail {
            return Err(PkgError::Truncated);
        }
        sign_unsigned_body(&bytes[..bytes.len() - tail], key)
    }

    /// Adds a publisher signature to an unsigned format-2 package and returns
    /// the signed bytes. Nothing else about the package changes.
    pub fn sign_package(bytes: &[u8], key: &SigningKey) -> Result<Vec<u8>, PkgError> {
        let parsed = structure(bytes)?;
        if parsed.format != FORMAT_VERSION {
            return Err(PkgError::NotAPackage);
        }
        if parsed.signature.is_some() {
            return Err(PkgError::Corrupt);
        }
        // Unsigned format 2 is body, a zero flag byte, then the digest.
        if bytes.len() < 33 {
            return Err(PkgError::Truncated);
        }
        sign_unsigned_body(&bytes[..bytes.len() - 33], key)
    }

    fn sign_unsigned_body(body: &[u8], key: &SigningKey) -> Result<Vec<u8>, PkgError> {
        let message = super::signing_message(&super::sha256(body), body.starts_with(super::LEGACY_MAGIC));
        let signature = key.sign_message(&message);
        let mut out = Vec::with_capacity(body.len() + 1 + SIGNATURE_BYTES + 32);
        out.extend_from_slice(body);
        out.push(1);
        out.extend_from_slice(&signature);
        let digest = super::sha256(&out);
        out.extend_from_slice(&digest);
        Ok(out)
    }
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

/// The structural part of a package: everything a signature covers, plus the
/// signature itself. No manifest or executable checks (those need an ABI).
struct Structure<'a> {
    manifest_bytes: &'a [u8],
    files: Vec<FileEntry<'a>>,
    format: u16,
    legacy: bool,
    body_digest: [u8; 32],
    signature: Option<[u8; SIGNATURE_BYTES]>,
}

/// Walks the package layout and verifies the trailing checksum. Stops before
/// the format-specific signature block so signing and parsing share one parser.
fn structure(bytes: &[u8]) -> Result<Structure<'_>, PkgError> {
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err(PkgError::TooLarge);
    }
    let legacy = bytes.starts_with(LEGACY_MAGIC);
    if !legacy && !bytes.starts_with(MAGIC) {
        return Err(PkgError::NotAPackage);
    }
    if bytes.len() < 20 + 32 {
        return Err(PkgError::Truncated);
    }
    let (signed, tail) = bytes.split_at(bytes.len() - 32);
    let mut r = Reader { data: signed, at: 8 };
    let format = r.u16()?;
    if format != FORMAT_VERSION && format != LEGACY_FORMAT_VERSION {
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
    let body_end = r.at;
    let signature = if format == LEGACY_FORMAT_VERSION {
        if signed.len() != body_end {
            return Err(PkgError::Corrupt);
        }
        None
    } else {
        let flag = *signed.get(body_end).ok_or(PkgError::Truncated)?;
        match (flag, signed.len() - body_end - 1) {
            (0, 0) => None,
            (1, SIGNATURE_BYTES) => {
                let mut signature = [0u8; SIGNATURE_BYTES];
                signature.copy_from_slice(&signed[body_end + 1..]);
                Some(signature)
            }
            _ => return Err(PkgError::Corrupt),
        }
    };
    if sha256(signed) != tail {
        return Err(PkgError::Corrupt);
    }
    Ok(Structure { manifest_bytes, files, format, legacy, body_digest: sha256(&signed[..body_end]), signature })
}

/// Parses and fully validates a package. `abi` is this system's interface
/// version. Nothing is written anywhere, and no trust decision is made here:
/// see [`Package::publisher`].
pub fn parse(bytes: &[u8], abi: (u32, u32)) -> Result<Package<'_>, PkgError> {
    let Structure { manifest_bytes, files, format: _, legacy, body_digest, signature } = structure(bytes)?;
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
    match stoat_elf::parse(exec.data) {
        Ok(_) => {}
        Err(error) => return Err(PkgError::BadExecutable(format!("{error:?}"))),
    }
    // The icon is optional; if present it must be exactly the bounded format.
    if let Some(icon) = files.iter().find(|f| f.path == icon::ICON_FILE) {
        icon::Icon::parse(icon.data).map_err(|error| PkgError::BadIcon(icon::describe(&error)))?;
    }
    if let Some(associations) = files.iter().find(|file| file.path == ASSOCIATIONS_FILE) {
        parse_associations(associations.data).map_err(PkgError::Manifest)?;
    }
    let mut digest = [0u8; 32];
    digest.copy_from_slice(&bytes[bytes.len() - 32..]);
    Ok(Package { manifest, files, digest, body_digest, signature, legacy })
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
    let mut seen: Vec<String> = Vec::new();
    for (path, data) in files {
        if !valid_package_path(path) || path == MANIFEST_FILE || data.len() > MAX_FILE_BYTES {
            return Err(PkgError::BadPath(path.clone()));
        }
        let lower = path.to_ascii_lowercase();
        if seen.contains(&lower) {
            return Err(PkgError::BadPath(path.clone()));
        }
        seen.push(lower);
        out.extend_from_slice(&(path.len() as u16).to_le_bytes());
        out.extend_from_slice(path.as_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&sha256(data));
    }
    for (_, data) in files {
        out.extend_from_slice(data);
    }
    // Format 2: no signature yet. `signing::sign_package` fills this in.
    out.push(0);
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
    fn metadata(&self, path: &str) -> Result<stoat_vfs::Metadata, VfsError>;
    fn read_dir(&self, path: &str) -> Result<Vec<stoat_vfs::DirEntry>, VfsError>;
    fn read_file(&self, path: &str) -> Result<Vec<u8>, VfsError>;
    fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), VfsError>;
    fn create_dir_all(&mut self, path: &str) -> Result<(), VfsError>;
    fn remove(&mut self, path: &str) -> Result<(), VfsError>;
    fn rename(&mut self, old: &str, new: &str) -> Result<(), VfsError>;
    fn space(&self, path: &str) -> Result<stoat_vfs::SpaceInfo, VfsError>;
    /// Makes completed writes durable before the install is committed.
    fn sync(&mut self) -> Result<(), VfsError>;
}

impl Storage for stoat_vfs::Vfs {
    fn metadata(&self, path: &str) -> Result<stoat_vfs::Metadata, VfsError> {
        stoat_vfs::Vfs::metadata(self, path)
    }
    fn read_dir(&self, path: &str) -> Result<Vec<stoat_vfs::DirEntry>, VfsError> {
        stoat_vfs::Vfs::read_dir(self, path)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>, VfsError> {
        stoat_vfs::Vfs::read_file(self, path)
    }
    fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), VfsError> {
        stoat_vfs::Vfs::write_file(self, path, data)
    }
    fn create_dir_all(&mut self, path: &str) -> Result<(), VfsError> {
        stoat_vfs::Vfs::create_dir_all(self, path)
    }
    fn remove(&mut self, path: &str) -> Result<(), VfsError> {
        stoat_vfs::Vfs::remove(self, path)
    }
    fn rename(&mut self, old: &str, new: &str) -> Result<(), VfsError> {
        stoat_vfs::Vfs::rename(self, old, new)
    }
    fn space(&self, path: &str) -> Result<stoat_vfs::SpaceInfo, VfsError> {
        stoat_vfs::Vfs::space(self, path)
    }
    fn sync(&mut self) -> Result<(), VfsError> {
        stoat_vfs::Vfs::sync(self)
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

/// The extensions an installed application declares. A missing, unreadable or
/// malformed declaration means none: file handling must never fail open.
pub fn associations(st: &impl Storage, id: &str) -> Vec<String> {
    let Some(app) = load(st, id) else { return Vec::new() };
    let Ok(bytes) = st.read_file(&format!("{}/{ASSOCIATIONS_FILE}", app.dir)) else { return Vec::new() };
    parse_associations(&bytes).unwrap_or_default()
}

/// The installed application that declared `extension`, if any. Installed
/// applications are sorted by name, so the choice is deterministic.
pub fn associated_app(st: &impl Storage, extension: &str) -> Option<String> {
    let extension = extension.to_ascii_lowercase();
    if !valid_association(&extension) {
        return None;
    }
    list(st)
        .0
        .into_iter()
        .find(|app| associations(st, &app.manifest.id).iter().any(|declared| *declared == extension))
        .map(|app| app.manifest.id)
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
    /// The trusted publisher whose signature was verified, by display name.
    pub publisher: String,
}

/// Installs `package` as one transaction.
///
/// The publisher signature is checked against `trust` before anything else and
/// dependencies are resolved before any write: an untrusted, unsigned or
/// dependency-incomplete package changes nothing.
pub fn install(
    st: &mut impl Storage,
    package: &Package<'_>,
    replace: Replace,
    nonce: u64,
    trust: &TrustedPublishers,
) -> Result<InstallReport, InstallError> {
    let manifest = &package.manifest;
    let publisher = package.publisher(trust)?.name.clone();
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
    for dependency in &manifest.depends {
        if load(st, dependency).is_none() {
            return Err(InstallError::MissingDependency(dependency.clone()));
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
                publisher,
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
    // Removing a dependency of an installed application would leave that
    // application unable to start; refuse and name what is in the way.
    let (apps, _) = list(st);
    if let Some(dependent) = apps.iter().find(|app| app.manifest.id != id && app.manifest.depends.iter().any(|dep| dep == id)) {
        return Err(InstallError::RequiredBy(dependent.manifest.id.clone()));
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
    use stoat_vfs::Vfs;
    use stoat_vfs::ramfs::RamFs;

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
            depends: Vec::new(),
        }
    }

    fn package_bytes(id: &str, version: &str) -> Vec<u8> {
        build(&manifest(id, version), &[("bin/hello".to_string(), tiny_elf()), ("share/readme.txt".to_string(), b"hi".to_vec())]).unwrap()
    }

    const TEST_SEED: [u8; 32] = [0x35; 32];

    fn signing_key() -> super::signing::SigningKey {
        super::signing::SigningKey::from_seed(&TEST_SEED).expect("the test key is a valid P-256 scalar")
    }

    fn trust() -> TrustedPublishers {
        let mut trust = TrustedPublishers::new();
        trust.add(signing_key().public_key(), "StoatOS test publisher");
        trust
    }

    /// A package signed by the test publisher: what the installer accepts.
    fn signed_package(id: &str, version: &str) -> Vec<u8> {
        super::signing::sign_package(&package_bytes(id, version), &signing_key()).expect("signing")
    }

    /// Recomputes the trailing checksum after a test alters a package's bytes.
    fn redigest(bytes: &mut [u8]) {
        let len = bytes.len();
        let digest = sha256(&bytes[..len - 32]);
        bytes[len - 32..].copy_from_slice(&digest);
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
    fn old_signed_package_still_requires_a_trusted_publisher() {
        let mut legacy = package_bytes("com.test.hello", "1.2.3");
        legacy[..8].copy_from_slice(LEGACY_MAGIC);
        let manifest = legacy.windows(12).position(|bytes| bytes == b"sapp-version").unwrap();
        legacy[manifest] = b't';
        let body_len = legacy.len() - 33;
        legacy.truncate(body_len);
        let signature = signing_key().sign_metadata(LEGACY_SIGNING_DOMAIN, &legacy);
        legacy.push(1);
        legacy.extend_from_slice(&signature);
        legacy.extend_from_slice(&sha256(&legacy));

        let old = parse(&legacy, (1, 21)).unwrap();
        assert!(old.publisher(&trust()).is_ok());
        assert_eq!(old.publisher(&TrustedPublishers::new()).unwrap_err(), PkgError::Untrusted);
        legacy[..8].copy_from_slice(MAGIC);
        redigest(&mut legacy);
        let relabelled = parse(&legacy, (1, 21)).unwrap();
        assert_eq!(relabelled.publisher(&trust()).unwrap_err(), PkgError::Untrusted);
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
        let text = "sapp-version = 1\nid = com.test.x\nname = X\nversion = 1.0.0\nexec = bin/x\nabi = 1.12\ncapabilities = settings\n";
        assert_eq!(Manifest::parse(text).unwrap_err(), PkgError::Capability("settings".into()));
        assert!(Manifest::parse("sapp-version = 1\nid = com.test.x\nsurprise = 1\n").is_err());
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
        let bytes = signed_package("com.test.hello", "1.0.0");
        let package = parse(&bytes, (1, 12)).unwrap();
        let report = install(&mut fs, &package, Replace::Newer, 1, &trust()).unwrap();
        assert_eq!((report.version.to_string().as_str(), report.replaced), ("1.0.0", None));
        let (apps, broken) = list(&fs);
        assert_eq!((apps.len(), broken.len()), (1, 0));
        assert_eq!(apps[0].exec_path(), "/home/stoat/Applications/com.test.hello/bin/hello");
        assert_eq!(fs.read_file(&format!("{}/share/readme.txt", apps[0].dir)).unwrap(), b"hi");
        assert!(!exists(&fs, STAGING) || fs.read_dir(STAGING).unwrap().is_empty(), "no staging leftovers");
        // The same version again is refused; an older one too; a newer one replaces it.
        assert_eq!(
            install(&mut fs, &package, Replace::Newer, 2, &trust()).unwrap_err(),
            InstallError::AlreadyInstalled(Version::parse("1.0.0").unwrap())
        );
        let older = signed_package("com.test.hello", "0.9.0");
        assert!(matches!(
            install(&mut fs, &parse(&older, (1, 12)).unwrap(), Replace::Newer, 3, &trust()),
            Err(InstallError::NewerInstalled { .. })
        ));
        let newer = signed_package("com.test.hello", "1.1.0");
        let report = install(&mut fs, &parse(&newer, (1, 12)).unwrap(), Replace::Newer, 4, &trust()).unwrap();
        assert_eq!(report.replaced, Version::parse("1.0.0"));
        assert_eq!(load(&fs, "com.test.hello").unwrap().manifest.version.to_string(), "1.1.0");
        // Application data survives uninstall unless purged.
        fs.write_file(&format!("{APP_DATA}/com.test.hello/save.dat"), b"progress").unwrap();
        let gone = uninstall(&mut fs, "com.test.hello", false, 5).unwrap();
        assert!(gone.data_kept);
        assert!(load(&fs, "com.test.hello").is_none());
        assert_eq!(fs.read_file(&format!("{APP_DATA}/com.test.hello/save.dat")).unwrap(), b"progress");
        install(&mut fs, &package, Replace::Newer, 6, &trust()).unwrap();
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
        fn metadata(&self, p: &str) -> Result<stoat_vfs::Metadata, VfsError> {
            self.inner.metadata(p)
        }
        fn read_dir(&self, p: &str) -> Result<Vec<stoat_vfs::DirEntry>, VfsError> {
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
        fn space(&self, p: &str) -> Result<stoat_vfs::SpaceInfo, VfsError> {
            self.inner.space(p)
        }
        fn sync(&mut self) -> Result<(), VfsError> {
            self.spend()?;
            Storage::sync(&mut self.inner)
        }
    }

    #[test]
    fn a_full_disk_leaves_no_half_installed_application() {
        let bytes = signed_package("com.test.hello", "1.0.0");
        let package = parse(&bytes, (1, 12)).unwrap();
        let mut succeeded = false;
        for capacity in (0..30_000).step_by(211) {
            let mut fs = vfs(capacity);
            let result = install(&mut fs, &package, Replace::Newer, 1, &trust());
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
        let first = signed_package("com.test.hello", "1.0.0");
        let second = signed_package("com.test.hello", "2.0.0");
        let (first, second) = (parse(&first, (1, 12)).unwrap(), parse(&second, (1, 12)).unwrap());
        for error in [VfsError::NoSpace, VfsError::Io] {
            // Fresh install, failing at every possible operation.
            for budget in 0..40 {
                let mut fs = Flaky { inner: vfs(1 << 20), budget, error };
                let result = install(&mut fs, &first, Replace::Newer, 1, &trust());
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
                install(&mut inner, &first, Replace::Newer, 1, &trust()).unwrap();
                let mut fs = Flaky { inner, budget, error };
                let result = install(&mut fs, &second, Replace::Newer, 2, &trust());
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
        let bytes = super::signing::sign_package(&package_with_icon(good.clone()), &signing_key()).unwrap();
        let package = parse(&bytes, (1, 12)).expect("an icon is accepted");
        let mut fs = vfs(1 << 20);
        install(&mut fs, &package, Replace::Newer, 1, &trust()).unwrap();
        assert!(load_icon(&fs, "com.test.iconic").is_some());
        // A package from before icons existed has none and installs unchanged.
        let old = signed_package("com.test.plain", "1.0.0");
        install(&mut fs, &parse(&old, (1, 12)).unwrap(), Replace::Newer, 2, &trust()).unwrap();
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
    fn associations_are_parsed_signed_and_installed() {
        let files =
            alloc::vec![(String::from("bin/hello"), tiny_elf()), (String::from(ASSOCIATIONS_FILE), b"# extensions\nc\nh\n".to_vec()),];
        let bytes = super::signing::sign_package(&build(&manifest("com.test.assoc", "1.0.0"), &files).unwrap(), &signing_key()).unwrap();
        let package = parse(&bytes, (1, 12)).expect("a valid association declaration is accepted");
        let mut fs = vfs(1 << 20);
        install(&mut fs, &package, Replace::Newer, 1, &trust()).unwrap();
        assert_eq!(associations(&fs, "com.test.assoc"), alloc::vec![String::from("c"), String::from("h")]);
        assert_eq!(associated_app(&fs, "H").as_deref(), Some("com.test.assoc"));

        let bad = build(
            &manifest("com.test.assoc", "1.0.0"),
            &[(String::from("bin/hello"), tiny_elf()), (String::from(ASSOCIATIONS_FILE), b"c\n../escape\n".to_vec())],
        )
        .unwrap();
        assert!(matches!(parse(&bad, (1, 12)), Err(PkgError::Manifest(_))));
    }

    #[test]
    fn a_damaged_installed_icon_falls_back_instead_of_failing() {
        let good = icon::Icon::gradient(32, [250, 190, 60], [200, 90, 20]).encode().unwrap();
        let signed = super::signing::sign_package(&package_with_icon(good.clone()), &signing_key()).unwrap();
        let mut fs = vfs(1 << 20);
        install(&mut fs, &parse(&signed, (1, 12)).unwrap(), Replace::Newer, 1, &trust()).unwrap();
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

    #[test]
    fn mutated_packages_never_panic() {
        let good = package_bytes("com.test.hello", "1.2.3");
        let mut state = 0x3141_5926u32;
        for round in 0..1_500usize {
            let mut sample = good.clone();
            for _ in 0..1 + round % 8 {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = (state as usize) % sample.len();
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                sample[at] = (state >> 24) as u8;
            }
            if round % 4 == 0 && !sample.is_empty() {
                sample.truncate((state as usize) % sample.len());
            }
            let _ = parse(&sample, (1, 12));
        }
    }

    #[test]
    fn a_signed_package_can_be_reissued_by_another_publisher() {
        let signed = signed_package("com.test.hello", "1.0.0");
        let other = super::signing::SigningKey::from_seed(&[9u8; 32]).expect("valid scalar");
        let reissued = super::signing::resign_package(&signed, &other).expect("resign");
        let mut other_trust = TrustedPublishers::new();
        other_trust.add(other.public_key(), "Someone Else");
        let package = parse(&reissued, (1, 12)).expect("still a valid package");
        assert_eq!(package.publisher(&other_trust).unwrap().name, "Someone Else");
        assert_eq!(package.publisher(&trust()).unwrap_err(), PkgError::Untrusted, "the old publisher no longer matches");
        // Nothing but the signature changed.
        assert_eq!(package.manifest.id, "com.test.hello");
        assert_eq!(reissued.len(), signed.len());
        // An unsigned package can be signed the same way.
        let fresh = super::signing::resign_package(&package_bytes("com.test.hello", "1.0.0"), &other).expect("sign");
        assert_eq!(fresh, reissued);
    }

    #[test]
    fn only_a_trusted_publisher_signature_installs() {
        let key = signing_key();
        let trust = trust();
        let signed = signed_package("com.test.hello", "1.0.0");
        let package = parse(&signed, (1, 12)).unwrap();
        assert!(package.is_signed());
        assert_eq!(package.publisher(&trust).unwrap().name, "StoatOS test publisher");
        // Another publisher's key does not make it trusted.
        let other = super::signing::SigningKey::from_seed(&[9u8; 32]).expect("valid scalar");
        let mut other_trust = TrustedPublishers::new();
        other_trust.add(other.public_key(), "Someone Else");
        assert_eq!(package.publisher(&other_trust).unwrap_err(), PkgError::Untrusted);
        assert_eq!(package.publisher(&TrustedPublishers::new()).unwrap_err(), PkgError::Untrusted);
        // An unsigned package can be inspected but never installed.
        let unsigned = package_bytes("com.test.hello", "1.0.0");
        let package = parse(&unsigned, (1, 12)).unwrap();
        assert!(!package.is_signed());
        assert_eq!(package.publisher(&trust).unwrap_err(), PkgError::Unsigned);
        let mut fs = vfs(1 << 20);
        assert_eq!(install(&mut fs, &package, Replace::Newer, 1, &trust).unwrap_err(), InstallError::Package(PkgError::Unsigned));
        assert!(list(&fs).0.is_empty());
        // A package signed by a key nobody trusts does not install either.
        let foreign = super::signing::sign_package(&package_bytes("com.test.hello", "1.0.0"), &other).unwrap();
        let package = parse(&foreign, (1, 12)).unwrap();
        assert_eq!(install(&mut fs, &package, Replace::Newer, 2, &trust).unwrap_err(), InstallError::Package(PkgError::Untrusted));
        assert!(list(&fs).0.is_empty());
        // The genuine signed package installs and reports who signed it.
        let valid = signed_package("com.test.hello", "1.0.0");
        let package = parse(&valid, (1, 12)).unwrap();
        let report = install(&mut fs, &package, Replace::Newer, 3, &trust).unwrap();
        assert_eq!(report.publisher, "StoatOS test publisher");
        assert!(matches!(key.public_hex().len(), 66 | 130), "a SEC1 P-256 key is 33 or 65 bytes");
    }

    #[test]
    fn a_tampered_signed_package_never_replaces_a_valid_one() {
        let trust = trust();
        let mut fs = vfs(1 << 20);
        let good = signed_package("com.test.hello", "1.0.0");
        install(&mut fs, &parse(&good, (1, 12)).unwrap(), Replace::Newer, 1, &trust).unwrap();
        let before = fs.read_file(&format!("{APPLICATIONS}/com.test.hello/bin/hello")).unwrap();
        // An attacker who rewrites the manifest and recomputes the checksum still
        // cannot produce a signature: the upgrade is refused, nothing changes.
        let at = good.windows(7).position(|window| window == b"someone").expect("the publisher claim is in the manifest");
        let mut forged = good.clone();
        forged[at..at + 7].copy_from_slice(b"trusted");
        redigest(&mut forged);
        let package = parse(&forged, (1, 12)).expect("structurally valid");
        assert_eq!(package.manifest.publisher, "trusted", "the altered claim is what parse sees");
        assert_eq!(package.publisher(&trust).unwrap_err(), PkgError::Untrusted);
        assert_eq!(install(&mut fs, &package, Replace::Always, 2, &trust).unwrap_err(), InstallError::Package(PkgError::Untrusted));
        // Changing a file's bytes is caught by the per-file digest even after the
        // package checksum is recomputed.
        let mut content = good.clone();
        let data_at = good.len() - 33 - 64 - 2;
        content[data_at] ^= 1;
        redigest(&mut content);
        assert!(matches!(parse(&content, (1, 12)), Err(PkgError::FileCorrupt(_))));
        let app = load(&fs, "com.test.hello").expect("the valid version survives");
        assert_eq!(app.manifest.publisher, "someone");
        assert_eq!(fs.read_file(&app.exec_path()).unwrap(), before);
    }

    #[test]
    fn the_trust_file_is_strict() {
        let key = signing_key().public_hex();
        let trust = TrustedPublishers::parse(&format!("# publishers\necdsa-p256 {key} StoatOS Test\n")).unwrap();
        assert_eq!(trust.len(), 1);
        assert_eq!(trust.publishers()[0].name, "StoatOS Test");
        assert!(TrustedPublishers::parse("").unwrap().is_empty());
        let bad = [
            String::from("ecdsa-p256"),
            String::from("rsa 0000 name"),
            String::from("ed25519 0000 name"),
            String::from("ecdsa-p256 zz name"),
            format!("ecdsa-p256 {key}"),
            format!("ecdsa-p256 {key} one\necdsa-p256 {key} two"),
            format!("ecdsa-p256 {} name", "02".repeat(PUBLISHER_KEY_MAX_BYTES)),
        ];
        for text in bad {
            assert!(TrustedPublishers::parse(&text).is_err(), "{text:?} must not parse");
        }
    }

    #[test]
    fn dependencies_are_resolved_against_the_installed_registry() {
        let trust = trust();
        let mut fs = vfs(1 << 16);
        let base = super::signing::sign_package(
            &build(&manifest("com.test.base", "1.0.0"), &[("bin/hello".to_string(), tiny_elf())]).unwrap(),
            &signing_key(),
        )
        .unwrap();
        let mut app_manifest = manifest("com.test.app", "1.0.0");
        app_manifest.depends = vec!["com.test.base".to_string()];
        let app =
            super::signing::sign_package(&build(&app_manifest, &[("bin/hello".to_string(), tiny_elf())]).unwrap(), &signing_key()).unwrap();
        assert_eq!(
            install(&mut fs, &parse(&app, (1, 12)).unwrap(), Replace::Newer, 1, &trust).unwrap_err(),
            InstallError::MissingDependency("com.test.base".to_string())
        );
        assert!(list(&fs).0.is_empty());
        install(&mut fs, &parse(&base, (1, 12)).unwrap(), Replace::Newer, 2, &trust).unwrap();
        install(&mut fs, &parse(&app, (1, 12)).unwrap(), Replace::Newer, 3, &trust).unwrap();
        assert_eq!(uninstall(&mut fs, "com.test.base", false, 4).unwrap_err(), InstallError::RequiredBy("com.test.app".to_string()));
        uninstall(&mut fs, "com.test.app", false, 5).unwrap();
        uninstall(&mut fs, "com.test.base", false, 6).unwrap();
        assert!(list(&fs).0.is_empty());
        let self_dependent =
            "sapp-version = 1\nid = com.test.app\nname = X\nversion = 1.0.0\nexec = bin/x\nabi = 1.12\ndepends = com.test.app\n";
        assert!(Manifest::parse(self_dependent).is_err());
        let too_many = format!(
            "sapp-version = 1\nid = com.test.app\nname = X\nversion = 1.0.0\nexec = bin/x\nabi = 1.12\ndepends = {}\n",
            (0..9).map(|i| format!("com.test.d{i}")).collect::<Vec<_>>().join(", ")
        );
        assert!(Manifest::parse(&too_many).is_err());
    }

    #[test]
    fn an_application_cannot_replace_another_applications_files() {
        let trust = trust();
        let mut fs = vfs(1 << 20);
        install(&mut fs, &parse(&signed_package("com.test.hello", "1.0.0"), (1, 12)).unwrap(), Replace::Newer, 1, &trust).unwrap();
        let before = fs.read_file(&format!("{APPLICATIONS}/com.test.hello/bin/hello")).unwrap();
        // A package that names another application's files is refused by path validation.
        let mut evil = manifest("com.test.evil", "1.0.0");
        evil.exec = "../com.test.hello/bin/hello".to_string();
        assert!(build(&evil, &[("../com.test.hello/bin/hello".to_string(), tiny_elf())]).is_err());
        // Installing a different application does not touch the first one's files.
        let mut other = manifest("com.test.other", "1.0.0");
        other.name = "Other".to_string();
        let bytes =
            super::signing::sign_package(&build(&other, &[("bin/hello".to_string(), tiny_elf())]).unwrap(), &signing_key()).unwrap();
        install(&mut fs, &parse(&bytes, (1, 12)).unwrap(), Replace::Newer, 2, &trust).unwrap();
        assert_eq!(fs.read_file(&format!("{APPLICATIONS}/com.test.hello/bin/hello")).unwrap(), before);
        assert_eq!(list(&fs).0.len(), 2);
    }

    #[test]
    fn duplicate_file_entries_are_refused() {
        let mut bytes = build(
            &manifest("com.test.hello", "1.0.0"),
            &[("bin/hello".to_string(), tiny_elf()), ("bin/world".to_string(), b"hi".to_vec())],
        )
        .unwrap();
        let at = bytes.windows(9).position(|window| window == b"bin/world").expect("the path is in the table");
        bytes[at..at + 9].copy_from_slice(b"bin/hello");
        redigest(&mut bytes);
        assert!(matches!(parse(&bytes, (1, 12)), Err(PkgError::BadPath(_))), "a duplicate entry is refused");
        // And the builder refuses to create one.
        let duplicate =
            build(&manifest("com.test.hello", "1.0.0"), &[("bin/hello".to_string(), tiny_elf()), ("bin/hello".to_string(), tiny_elf())]);
        assert!(duplicate.is_err());
    }
}
