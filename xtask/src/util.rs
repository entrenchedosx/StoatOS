//! Shared helpers: repository paths, process execution, hashing.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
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

/// A Git command with ambient repository and configuration redirection
/// removed. `GIT_DIR`, `GIT_WORK_TREE`, alternate object stores, a custom
/// index, config injection and trace destinations must not be able to make a
/// check inspect a different repository than the one named by `-C`.
pub fn git_command() -> Command {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        let remove = matches!(
            name.as_ref(),
            "GIT_DIR"
                | "GIT_WORK_TREE"
                | "GIT_INDEX_FILE"
                | "GIT_OBJECT_DIRECTORY"
                | "GIT_ALTERNATE_OBJECT_DIRECTORIES"
                | "GIT_COMMON_DIR"
                | "GIT_NAMESPACE"
                | "GIT_PREFIX"
                | "GIT_QUARANTINE_PATH"
                | "GIT_CONFIG"
                | "GIT_CONFIG_GLOBAL"
                | "GIT_CONFIG_SYSTEM"
                | "GIT_CONFIG_COUNT"
                | "GIT_CONFIG_PARAMETERS"
                | "GIT_CONFIG_NOSYSTEM"
                | "GIT_CEILING_DIRECTORIES"
                | "GIT_DISCOVERY_ACROSS_FILESYSTEM"
                | "GIT_REPLACE_REF_BASE"
                | "GIT_NO_REPLACE_OBJECTS"
                | "GIT_GRAFT_FILE"
                | "GIT_SHALLOW_FILE"
                | "GIT_ATTR_NOSYSTEM"
                | "GIT_EXTERNAL_DIFF"
                | "GIT_DIFF_OPTS"
                | "GIT_PAGER"
                | "GIT_EXEC_PATH"
                | "GIT_TEMPLATE_DIR"
                | "GIT_SSH"
                | "GIT_SSH_COMMAND"
                | "GIT_SSH_VARIANT"
                | "GIT_ASKPASS"
                | "GIT_PROXY_COMMAND"
                | "GIT_EDITOR"
                | "GIT_SEQUENCE_EDITOR"
                | "GIT_MERGE_AUTOEDIT"
                | "PAGER"
        ) || name.starts_with("GIT_CONFIG_KEY_")
            || name.starts_with("GIT_CONFIG_VALUE_")
            || name.starts_with("GIT_TRACE");
        if remove {
            command.env_remove(&key);
        }
    }
    // Ignore machine/user Git configuration and attributes, and never run a
    // lazy fetch or optional index lock during verification.
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .env("GIT_CONFIG_SYSTEM", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1");
    command
}

/// Remove a file if it exists, failing on any error other than absence. This
/// removes symlinks themselves and never follows them.
pub fn reset_file(path: &Path, label: &str) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => err(format!("cannot clear {label} {}: {error}", path.display())),
    }
}

/// A process-wide validation lock shared by QEMU scenarios and pruning.
///
/// The file is deliberately fail-closed: a stale lock after a host crash must
/// be inspected by a person instead of being silently removed while a QEMU
/// process might still be writing a disk image.
pub struct ValidationLock {
    path: PathBuf,
    token: String,
}

/// Free bytes on the volume holding `path`, or `None` if it cannot be determined.
pub fn free_disk_bytes(path: &Path) -> Option<u64> {
    let text = if cfg!(windows) {
        let drive: String = path.to_string_lossy().trim_start_matches(r"\?\").chars().take(1).collect();
        let script = format!("[System.IO.DriveInfo]::new('{drive}').AvailableFreeSpace");
        let out = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).output().ok()?;
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    } else {
        let out = Command::new("df").args(["-Pk"]).arg(path).output().ok()?;
        let line = String::from_utf8_lossy(&out.stdout).lines().nth(1)?.to_string();
        let kib: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
        return Some(kib * 1024);
    };
    text.parse().ok()
}

/// Least free space a QEMU validation run may start with (GiB); `STOATOS_MIN_FREE_GIB` overrides it.
const MIN_FREE_GIB: f64 = 1.5;

/// Refuses to start a guest run on a nearly full disk, where it would fail half way with a
/// confusing "not enough space" error and could damage the evidence it was producing.
pub fn require_free_space() -> Result<()> {
    let need_gib = std::env::var("STOATOS_MIN_FREE_GIB").ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(MIN_FREE_GIB);
    let Some(free) = free_disk_bytes(&build_dir()) else { return Ok(()) };
    let free_gib = free as f64 / (1024.0 * 1024.0 * 1024.0);
    if free_gib < need_gib {
        return err(format!(
            "only {free_gib:.2} GiB free where the build directory lives; a validation run needs {need_gib:.1} GiB. Run `cargo xtask prune` (dry run) and review its plan, or free space another way"
        ));
    }
    Ok(())
}

/// Removes the raw guest disk images directly inside `dir` after a passing run. Logs, results and
/// screenshots stay: they are the evidence; the images are regenerable and large.
pub fn remove_disposable_images(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "img") && path.is_file() {
                let _ = fs::remove_file(path);
            }
        }
    }
}

impl ValidationLock {
    /// Acquires the lock for a validation run, which needs room to write.
    pub fn acquire() -> Result<Self> {
        Self::acquire_inner(true)
    }

    /// Acquires the lock for pruning. Pruning is the documented way to reclaim
    /// space, so the free-space guard that protects validation runs must not
    /// refuse it: at 1.48 GiB free, `prune` was itself blocked by the 1.5 GiB
    /// requirement it exists to fix.
    pub fn acquire_prune() -> Result<Self> {
        Self::acquire_inner(false)
    }

    fn acquire_inner(require_space: bool) -> Result<Self> {
        let build = build_dir();
        fs::create_dir_all(&build)?;
        if require_space {
            require_free_space()?;
        }
        let path = build.join(".validation-running");
        let token = format!(
            "{}:{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default()
        );
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return err(format!(
                    "another validation or prune process holds {}; remove it only after confirming no QEMU or cargo process is running",
                    path.display()
                ));
            }
            Err(error) => return err(format!("cannot create validation lock {}: {error}", path.display())),
        };
        if let Err(error) = writeln!(file, "{token}") {
            drop(file);
            let _ = fs::remove_file(&path);
            return err(format!("cannot initialize validation lock {}: {error}", path.display()));
        }
        Ok(Self { path, token })
    }
}

impl Drop for ValidationLock {
    fn drop(&mut self) {
        // Remove only the lock this process wrote. If someone removed and
        // recreated the path while this process was running, deleting the new
        // lock would let two validations run concurrently.
        if fs::read_to_string(&self.path).ok().as_deref().map(str::trim_end) == Some(self.token.as_str()) {
            let _ = fs::remove_file(&self.path);
        }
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
