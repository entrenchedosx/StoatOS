//! Shared helpers: repository paths, process execution, hashing.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Builds an error from a message.
pub fn err<T>(message: impl Into<String>) -> Result<T> {
    Err(message.into().into())
}

/// The repository root (parent of the `xtask` crate directory).
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask lives inside the workspace").to_path_buf()
}

/// Directory for all generated artefacts that are not cargo's `target/`.
pub fn build_dir() -> PathBuf {
    repo_root().join("build")
}

/// The cargo executable that invoked us (or `cargo` from `PATH`).
pub fn cargo() -> std::ffi::OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into())
}

/// A process-wide validation lock shared by QEMU scenarios and pruning.
///
/// The file is deliberately fail-closed: a stale lock after a host crash must
/// be inspected by a person instead of being silently removed while a QEMU
/// process might still be writing a disk image.
pub struct ValidationLock {
    path: PathBuf,
}

impl ValidationLock {
    pub fn acquire() -> Result<Self> {
        let build = build_dir();
        fs::create_dir_all(&build)?;
        let path = build.join(".validation-running");
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => Ok(Self { path }),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => err(format!(
                "another validation or prune process holds {}; remove it only after confirming no QEMU or cargo process is running",
                path.display()
            )),
            Err(error) => err(format!("cannot create validation lock {}: {error}", path.display())),
        }
    }
}

impl Drop for ValidationLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Runs a command to completion with inherited output, failing on non-zero exit.
pub fn run(cmd: &mut Command) -> Result<()> {
    let shown = format!("{cmd:?}");
    let status = cmd.status().map_err(|e| format!("failed to start {shown}: {e}"))?;
    if !status.success() {
        return err(format!("command failed ({status}): {shown}"));
    }
    Ok(())
}

/// Lower-case hex SHA-256 of a byte slice.
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Searches `PATH` for an executable called `name` (also trying `.exe` on Windows).
pub fn which(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        for candidate in [name.to_string(), format!("{name}.exe")] {
            let full = dir.join(&candidate);
            if full.is_file() {
                return Some(full);
            }
        }
    }
    None
}
