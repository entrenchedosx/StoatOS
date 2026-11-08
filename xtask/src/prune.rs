//! Bounded cleanup for generated QEMU validation artifacts.
//!
//! Only direct, recognized run directories under `build/validation` are
//! considered. Each configuration keeps its newest successful runs and newest
//! failed run intact, including their writable test disks. Older runs keep
//! their evidence (`results.txt`, serial logs and PNG screenshots) while their
//! disposable `data*.img` files and raw `.ppm` captures are removed. A run is
//! never touched when it contains a `.prune-pin` marker.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::util::{self, Result, err};

const KEEP_SUCCESSFUL: usize = 2;
const KEEP_FAILED: usize = 1;
const PIN_FILE: &str = ".prune-pin";

#[derive(Debug)]
struct Artifact {
    path: PathBuf,
    bytes: u64,
}

#[derive(Debug)]
struct Run {
    name: String,
    group: String,
    success: bool,
    pinned: bool,
    retained: bool,
    mtime: SystemTime,
    artifacts: Vec<Artifact>,
}

impl Run {
    fn artifact_bytes(&self) -> u64 {
        self.artifacts.iter().map(|artifact| artifact.bytes).sum()
    }
}

/// The generated run name without its numeric `-runN` suffix.
fn group_key(name: &str) -> String {
    if let Some((base, suffix)) = name.rsplit_once("-run")
        && !suffix.is_empty()
        && suffix.bytes().all(|byte| byte.is_ascii_digit())
    {
        return base.to_string();
    }
    name.to_string()
}

fn recognized_name(name: &str) -> bool {
    ["debug-", "release-", "tigermc-"].iter().any(|prefix| name.starts_with(prefix))
}

/// Only the exact files created by the smoke harness are known to be
/// disposable. In particular, `database.img` is never matched.
fn disposable_data_image(name: &str) -> bool {
    name == "data.img" || (name.starts_with("data-") && name.ends_with(".img"))
}

fn successful_results(text: &str) -> bool {
    let first = text.lines().next().unwrap_or_default();
    let Some((_, tail)) = first.rsplit_once(',') else {
        return false;
    };
    let Some(count) = tail.trim().strip_suffix(" failed") else {
        return false;
    };
    count.parse::<u64>() == Ok(0)
}

fn evidence_mtime(path: &Path) -> SystemTime {
    ["results.txt", "serial.log", "reboot-serial.log"]
        .iter()
        .filter_map(|name| fs::metadata(path.join(name)).and_then(|meta| meta.modified()).ok())
        .max()
        .or_else(|| fs::metadata(path).and_then(|meta| meta.modified()).ok())
        .unwrap_or(UNIX_EPOCH)
}

/// Records a file only after proving its canonical path is inside `run`.
/// Symlinks or junctions resolving elsewhere are left alone and reported.
fn push_artifact(run: &Path, path: PathBuf, artifacts: &mut Vec<Artifact>) -> Result<()> {
    let resolved = match fs::canonicalize(&path) {
        Ok(resolved) => resolved,
        Err(error) => {
            println!("  REVIEW cannot resolve {}: {error}", path.display());
            return Ok(());
        }
    };
    if !resolved.starts_with(run) {
        println!("  REVIEW refusing linked artifact outside the run: {}", path.display());
        return Ok(());
    }
    let metadata = fs::symlink_metadata(&path)?;
    if metadata.file_type().is_symlink() {
        println!("  REVIEW refusing symlink artifact: {}", path.display());
        return Ok(());
    }
    if metadata.is_file() {
        artifacts.push(Artifact { path, bytes: metadata.len() });
    }
    Ok(())
}

fn scan_artifacts(run: &Path) -> Result<Vec<Artifact>> {
    let mut artifacts = Vec::new();
    for entry in fs::read_dir(run)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if disposable_data_image(&name) {
            push_artifact(run, entry.path(), &mut artifacts)?;
        }
    }
    let shots = run.join("screenshots");
    if shots.exists() {
        let metadata = fs::symlink_metadata(&shots)?;
        if metadata.is_dir() && !metadata.file_type().is_symlink() {
            for entry in fs::read_dir(&shots)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.to_ascii_lowercase().ends_with(".ppm") {
                    push_artifact(run, entry.path(), &mut artifacts)?;
                }
            }
        } else {
            println!("  REVIEW refusing linked screenshots directory: {}", shots.display());
        }
    }
    Ok(artifacts)
}

fn scan(root: &Path) -> Result<Vec<Run>> {
    let mut runs = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !entry.file_type()?.is_dir() {
            continue;
        }
        if !recognized_name(&name) {
            println!("  REVIEW unrecognized directory (not touched): {}", entry.path().display());
            continue;
        }
        let path = entry.path();
        let canonical = match fs::canonicalize(&path) {
            Ok(canonical) => canonical,
            Err(error) => {
                println!("  REVIEW cannot resolve {}: {error}", path.display());
                continue;
            }
        };
        if !canonical.starts_with(root) || canonical == root {
            println!("  REVIEW linked directory outside validation (not touched): {}", path.display());
            continue;
        }
        let has_results = path.join("results.txt").is_file();
        let has_serial = path.join("serial.log").is_file() || path.join("reboot-serial.log").is_file();
        if !has_results && !has_serial {
            println!("  REVIEW no recognized evidence (not touched): {}", path.display());
            continue;
        }
        let results = fs::read_to_string(path.join("results.txt")).unwrap_or_default();
        let success = successful_results(&results);
        let pinned = path.join(PIN_FILE).is_file();
        let mtime = evidence_mtime(&path);
        let artifacts = scan_artifacts(&path)?;
        runs.push(Run { group: group_key(&name), name, success, pinned, retained: pinned, mtime, artifacts });
    }
    Ok(runs)
}

/// Marks the newest two successful and newest failed run in each configuration.
/// Pinned runs are already retained and do not consume a slot.
fn mark_retained(runs: &mut [Run]) {
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, run) in runs.iter().enumerate() {
        groups.entry(run.group.clone()).or_default().push(index);
    }
    for indices in groups.values_mut() {
        indices.sort_by(|&left, &right| runs[right].mtime.cmp(&runs[left].mtime));
        let (mut successes, mut failures) = (0usize, 0usize);
        for &index in indices.iter() {
            if runs[index].retained {
                continue;
            }
            if runs[index].success {
                if successes < KEEP_SUCCESSFUL {
                    runs[index].retained = true;
                    successes += 1;
                }
            } else if failures < KEEP_FAILED {
                runs[index].retained = true;
                failures += 1;
            }
        }
    }
}

fn gib(bytes: u64) -> f64 {
    bytes as f64 / 1_073_741_824.0
}

fn qemu_running() -> Result<bool> {
    #[cfg(windows)]
    {
        let output = Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq qemu-system-x86_64.exe", "/NH", "/FO", "CSV"])
            .output()
            .map_err(|error| format!("cannot check for a running QEMU: {error}"))?;
        if !output.status.success() {
            return err("cannot verify that no QEMU process is running; refusing to prune");
        }
        Ok(String::from_utf8_lossy(&output.stdout).to_ascii_lowercase().contains("qemu-system-x86_64"))
    }
    #[cfg(unix)]
    {
        let output = Command::new("pgrep")
            .args(["-x", "qemu-system-x86_64"])
            .output()
            .map_err(|error| format!("cannot check for a running QEMU: {error}"))?;
        Ok(output.status.success())
    }
}

pub fn run(apply: bool) -> Result<()> {
    if qemu_running()? {
        return err("a QEMU process is running; refusing to prune validation artifacts");
    }
    // The harness holds this same lock for the complete first and second boot.
    let _lock = util::ValidationLock::acquire()?;

    let build = util::build_dir();
    let validation = build.join("validation");
    if !validation.exists() {
        println!("No generated validation directory exists; nothing to prune.");
        return Ok(());
    }
    let repo = util::repo_root().canonicalize()?;
    let root = validation.canonicalize()?;
    if !root.starts_with(&repo) || root == repo {
        return err("refusing to prune a validation directory outside this repository");
    }

    println!("TigerOS validation cleanup plan");
    println!("  root: {}", root.display());
    let mut runs = scan(&root)?;
    mark_retained(&mut runs);
    let mut to_remove = Vec::new();
    let mut removed_bytes = 0u64;
    let mut retained = 0usize;
    let mut pinned = 0usize;
    for run in &runs {
        if run.pinned {
            pinned += 1;
            println!("  PIN  {} (left completely untouched)", run.name);
        } else if run.retained {
            retained += 1;
            println!("  KEEP {} ({} disposable file(s) retained for debugging)", run.name, run.artifacts.len());
        } else if !run.artifacts.is_empty() {
            println!(
                "  COMPACT {} ({} file(s), {:.2} MiB)",
                run.name,
                run.artifacts.len(),
                run.artifact_bytes() as f64 / (1024.0 * 1024.0)
            );
            for artifact in &run.artifacts {
                println!("    {}", artifact.path.display());
                to_remove.push(artifact);
                removed_bytes += artifact.bytes;
            }
        }
    }

    println!("  {} run(s): {retained} retained, {pinned} pinned, {} compacted", runs.len(), runs.len().saturating_sub(retained + pinned));
    println!("  planned deletion: {} file(s), {:.3} GiB", to_remove.len(), gib(removed_bytes));
    if !apply {
        println!("Dry run only; no files were removed. Re-run with `cargo xtask prune --apply`.");
        return Ok(());
    }

    let mut actual_bytes = 0u64;
    let mut failures = Vec::new();
    for artifact in to_remove {
        match fs::remove_file(&artifact.path) {
            Ok(()) => actual_bytes += artifact.bytes,
            Err(error) => failures.push(format!("{}: {error}", artifact.path.display())),
        }
    }
    println!("Removed {:.3} GiB of generated validation artifacts.", gib(actual_bytes));
    if !failures.is_empty() {
        for failure in &failures {
            println!("  ERROR {failure}");
        }
        return err(format!("{} validation artifact deletion(s) failed", failures.len()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_suffixes_group_by_configuration() {
        assert_eq!(group_key("debug-auto-128m-desktop02-disk128m-run12"), "debug-auto-128m-desktop02-disk128m");
        assert_eq!(group_key("debug-auto-128m-desktop02-disk128m"), "debug-auto-128m-desktop02-disk128m");
        assert_eq!(group_key("debug-auto-128m-desktop02-disk128m-runaway"), "debug-auto-128m-desktop02-disk128m-runaway");
    }

    #[test]
    fn only_exact_harness_data_images_are_disposable() {
        assert!(disposable_data_image("data.img"));
        assert!(disposable_data_image("data-2.img"));
        assert!(!disposable_data_image("database.img"));
        assert!(!disposable_data_image("data.img.bak"));
        assert!(!disposable_data_image("mydata-2.img"));
    }

    #[test]
    fn success_requires_an_exact_zero_failed_count() {
        assert!(successful_results("TigerOS QEMU integration: 91 checks, 0 failed\n"));
        assert!(!successful_results("TigerOS QEMU integration: 91 checks, 1 failed\n"));
        assert!(!successful_results("TigerOS QEMU integration: 100 checks, 1 failed\n"));
        assert!(!successful_results("TigerMC initial boot FAILED before window\n"));
    }

    #[test]
    fn newest_two_successes_and_newest_failure_are_retained() {
        let time = |seconds| UNIX_EPOCH + std::time::Duration::from_secs(seconds);
        let run = |name: &str, success, seconds| Run {
            name: name.into(),
            group: "same".into(),
            success,
            pinned: false,
            retained: false,
            mtime: time(seconds),
            artifacts: Vec::new(),
        };
        let mut runs = vec![
            run("old-success", true, 1),
            run("new-success", true, 5),
            run("middle-success", true, 3),
            run("old-failure", false, 2),
            run("new-failure", false, 4),
        ];
        mark_retained(&mut runs);
        let retained: Vec<&str> = runs.iter().filter(|run| run.retained).map(|run| run.name.as_str()).collect();
        assert_eq!(retained, ["new-success", "middle-success", "new-failure"]);
    }
}
