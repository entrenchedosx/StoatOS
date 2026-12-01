//! Bounded cleanup for generated QEMU validation artifacts.
//!
//! Only direct, recognized run directories under `build/validation` are
//! considered. Each configuration keeps its newest successful run and its
//! newest failed (or interrupted) run. A global budget then compacts the oldest
//! remaining disposable artifacts, so adding new configurations cannot make the
//! directory grow without bound. Evidence (`results.txt`, serial logs and PNG
//! screenshots) is never removed. A run is never touched when it contains a
//! `.prune-pin` marker.
//!
//! `cargo xtask prune` is a dry run; `--apply` performs the displayed plan.
//! `--build-caches` additionally removes Cargo incremental caches, which are
//! regenerable but make the next build slower.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::util::{self, Result, err};

const KEEP_SUCCESSFUL: usize = 1;
const KEEP_FAILED: usize = 1;
const DEFAULT_RETAIN_BYTES: u64 = 4 * 1024 * 1024 * 1024;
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
    evidence: bool,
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
    ["debug-", "release-", "stoatmc-"].iter().any(|prefix| name.starts_with(prefix))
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

fn scan(root: &Path, verbose: bool) -> Result<Vec<Run>> {
    let mut runs = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !entry.file_type()?.is_dir() {
            continue;
        }
        if !recognized_name(&name) {
            if verbose {
                println!("  REVIEW unrecognized directory (not touched): {}", entry.path().display());
            }
            continue;
        }
        let path = entry.path();
        let canonical = match fs::canonicalize(&path) {
            Ok(canonical) => canonical,
            Err(error) => {
                if verbose {
                    println!("  REVIEW cannot resolve {}: {error}", path.display());
                }
                continue;
            }
        };
        if !canonical.starts_with(root) || canonical == root {
            if verbose {
                println!("  REVIEW linked directory outside validation (not touched): {}", path.display());
            }
            continue;
        }
        let has_results = path.join("results.txt").is_file();
        let has_serial = path.join("serial.log").is_file() || path.join("reboot-serial.log").is_file();
        let evidence = has_results || has_serial;
        let results = fs::read_to_string(path.join("results.txt")).unwrap_or_default();
        let success = evidence && successful_results(&results);
        let pinned = path.join(PIN_FILE).is_file();
        let mtime = evidence_mtime(&path);
        let artifacts = scan_artifacts(&path)?;
        // A recognized directory with no evidence is an interrupted run. Its
        // writable disk is still generated test data and can be reclaimed; the
        // newest one per configuration is retained below for inspection.
        if !evidence && artifacts.is_empty() {
            if verbose {
                println!("  REVIEW no evidence or disposable artifacts (not touched): {}", path.display());
            }
            continue;
        }
        runs.push(Run { group: group_key(&name), name, success, evidence, pinned, retained: pinned, mtime, artifacts });
    }
    Ok(runs)
}

/// Marks the newest successful and newest failed/interrupted run in each
/// configuration. Pinned runs are already retained and do not consume a slot.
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

fn retained_budget_bytes() -> u64 {
    std::env::var("STOATOS_RETAIN_GIB")
        .ok()
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|value| (0.25..=64.0).contains(value))
        .map_or(DEFAULT_RETAIN_BYTES, |value| (value * 1024.0 * 1024.0 * 1024.0) as u64)
}

/// Compacts the oldest retained runs until the disposable-artifact total fits
/// the budget. Logs, results and PNG captures are never removed by this step.
fn enforce_budget(runs: &mut [Run], budget: u64, verbose: bool) {
    let mut order: Vec<usize> = runs.iter().enumerate().filter(|(_, run)| run.retained && !run.pinned).map(|(index, _)| index).collect();
    order.sort_by(|&left, &right| runs[right].mtime.cmp(&runs[left].mtime));
    let mut kept = 0u64;
    for index in order {
        let bytes = runs[index].artifact_bytes();
        if kept.saturating_add(bytes) > budget {
            runs[index].retained = false;
            if verbose {
                println!("  BUDGET {} (outside the {:.1} GiB retention budget)", runs[index].name, gib(budget));
            }
        } else {
            kept = kept.saturating_add(bytes);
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

fn rustc_running() -> Result<bool> {
    #[cfg(windows)]
    {
        let output = Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq rustc.exe", "/NH", "/FO", "CSV"])
            .output()
            .map_err(|error| format!("cannot check for a running rustc: {error}"))?;
        if !output.status.success() {
            return err("cannot verify that no rustc process is running; refusing to prune build caches");
        }
        Ok(String::from_utf8_lossy(&output.stdout).to_ascii_lowercase().contains("rustc.exe"))
    }
    #[cfg(unix)]
    {
        let output =
            Command::new("pgrep").args(["-x", "rustc"]).output().map_err(|error| format!("cannot check for a running rustc: {error}"))?;
        Ok(output.status.success())
    }
}

/// Total size of `path`, never following links that resolve outside `root`.
fn tree_bytes(path: &Path, root: &Path) -> Result<u64> {
    let mut bytes = 0u64;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let metadata = fs::symlink_metadata(entry.path())?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            let resolved = match fs::canonicalize(entry.path()) {
                Ok(resolved) => resolved,
                Err(_) => continue,
            };
            if !resolved.starts_with(root) || resolved == root {
                continue;
            }
            bytes = bytes.saturating_add(tree_bytes(&resolved, root)?);
        } else if metadata.is_file() {
            bytes = bytes.saturating_add(metadata.len());
        }
    }
    Ok(bytes)
}

fn compact(apply: bool, verbose: bool) -> Result<()> {
    let build = util::build_dir();
    let validation = build.join("validation");
    if !validation.exists() {
        if verbose {
            println!("No generated validation directory exists; nothing to prune.");
        }
        return Ok(());
    }
    let repo = util::repo_root().canonicalize()?;
    let root = validation.canonicalize()?;
    if !root.starts_with(&repo) || root == repo {
        return err("refusing to prune a validation directory outside this repository");
    }

    let total_bytes = tree_bytes(&root, &root)?;
    let mut runs = scan(&root, verbose)?;
    if runs.is_empty() {
        if verbose {
            println!("No generated validation runs found; nothing to prune.");
        }
        return Ok(());
    }
    mark_retained(&mut runs);
    enforce_budget(&mut runs, retained_budget_bytes(), verbose);

    let mut to_remove = Vec::new();
    let mut removed_bytes = 0u64;
    let mut retained = 0usize;
    let mut pinned = 0usize;
    if verbose {
        println!("StoatOS validation cleanup plan");
        println!("  root: {}", root.display());
    }
    for run in &runs {
        if run.pinned {
            pinned += 1;
            if verbose {
                println!("  PIN  {} (left completely untouched)", run.name);
            }
        } else if run.retained && !run.artifacts.is_empty() {
            retained += 1;
            if verbose {
                println!("  KEEP {} ({} disposable file(s) retained for debugging)", run.name, run.artifacts.len());
            }
        } else if !run.artifacts.is_empty() {
            if verbose {
                println!(
                    "  {} {} ({} file(s), {:.2} MiB)",
                    if run.evidence { "COMPACT" } else { "INTERRUPTED" },
                    run.name,
                    run.artifacts.len(),
                    run.artifact_bytes() as f64 / (1024.0 * 1024.0)
                );
                for artifact in &run.artifacts {
                    println!("    {}", artifact.path.display());
                }
            }
            for artifact in &run.artifacts {
                removed_bytes += artifact.bytes;
                to_remove.push(artifact);
            }
        }
    }

    let retained_bytes: u64 = runs.iter().filter(|run| run.retained || run.pinned).map(Run::artifact_bytes).sum();
    println!(
        "Validation artifacts: {} run(s) ({} retained, {} pinned), {:.2} GiB total; retain {:.2} GiB, remove {} file(s) ({:.2} GiB){}.",
        runs.len(),
        retained,
        pinned,
        gib(total_bytes),
        gib(retained_bytes),
        to_remove.len(),
        gib(removed_bytes),
        if apply { "" } else { " [dry run]" }
    );
    if !apply {
        if verbose {
            println!("Dry run only; no files were removed. Re-run with `cargo xtask prune --apply`.");
        }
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
    let after = tree_bytes(&root, &root).unwrap_or_else(|_| total_bytes.saturating_sub(actual_bytes));
    println!("Removed {:.2} GiB; the validation directory is now {:.2} GiB.", gib(actual_bytes), gib(after));
    if !failures.is_empty() {
        for failure in &failures {
            println!("  ERROR {failure}");
        }
        return err(format!("{} validation artifact deletion(s) failed", failures.len()));
    }
    Ok(())
}

fn build_cache_dirs() -> Vec<PathBuf> {
    let repo = util::repo_root();
    [
        "target/debug/incremental",
        "target/release/incremental",
        "target/x86_64-unknown-none/debug/incremental",
        "target/x86_64-unknown-none/release/incremental",
        "target/userspace/x86_64-unknown-none/debug/incremental",
        "target/userspace/x86_64-unknown-none/release/incremental",
    ]
    .into_iter()
    .map(|path| repo.join(path))
    .collect()
}

fn compact_build_caches(apply: bool) -> Result<()> {
    if rustc_running()? {
        return err("a rustc process is running; refusing to remove Cargo incremental caches");
    }
    let repo = util::repo_root().canonicalize()?;
    let mut targets = Vec::new();
    let mut total = 0u64;
    for candidate in build_cache_dirs() {
        if !candidate.exists() {
            continue;
        }
        let resolved = candidate.canonicalize()?;
        if !resolved.starts_with(&repo) || resolved == repo {
            println!("  REVIEW refusing cache directory outside the repository: {}", candidate.display());
            continue;
        }
        let bytes = tree_bytes(&resolved, &resolved)?;
        if bytes != 0 {
            total = total.saturating_add(bytes);
            targets.push((candidate, bytes));
        }
    }
    println!("Cargo incremental caches: {} directory(ies), {:.2} GiB{}.", targets.len(), gib(total), if apply { "" } else { " [dry run]" });
    for (path, bytes) in &targets {
        println!("  {:.2} MiB  {}", *bytes as f64 / (1024.0 * 1024.0), path.display());
    }
    if !apply {
        println!("Dry run only; no caches were removed. Re-run with `cargo xtask prune --apply --build-caches`.");
        return Ok(());
    }
    let mut removed = 0u64;
    let mut failures = 0usize;
    for (path, bytes) in &targets {
        match fs::remove_dir_all(path) {
            Ok(()) => removed += bytes,
            Err(error) => {
                failures += 1;
                println!("  ERROR {}: {error}", path.display());
            }
        }
    }
    println!("Removed {:.2} GiB of Cargo incremental caches.", gib(removed));
    if failures != 0 {
        return err(format!("{failures} incremental cache deletion(s) failed"));
    }
    Ok(())
}

/// Runs a bounded cleanup while the caller already holds the validation lock.
/// A cleanup failure never fails the test that just completed.
pub fn compact_after_test() {
    if std::env::var_os("STOATOS_KEEP_TEST_ARTIFACTS").is_some_and(|value| value == "1") {
        return;
    }
    match qemu_running() {
        Ok(false) => {
            if let Err(error) = compact(true, false) {
                println!("warning: automatic validation cleanup skipped: {error}");
            }
        }
        Ok(true) => println!("warning: automatic validation cleanup skipped: a QEMU process is running"),
        Err(error) => println!("warning: automatic validation cleanup skipped: {error}"),
    }
}

pub fn run(apply: bool, build_caches: bool) -> Result<()> {
    if qemu_running()? {
        return err("a QEMU process is running; refusing to prune validation artifacts");
    }
    // The harness holds this same lock for the complete first and second boot.
    // Pruning must run when space is low, so it skips the validation space guard.
    let _lock = util::ValidationLock::acquire_prune()?;
    compact(apply, true)?;
    if build_caches {
        compact_build_caches(apply)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(seconds: u64) -> SystemTime {
        UNIX_EPOCH + std::time::Duration::from_secs(seconds)
    }

    fn run(name: &str, group: &str, success: bool, seconds: u64) -> Run {
        Run {
            name: name.into(),
            group: group.into(),
            success,
            evidence: true,
            pinned: false,
            retained: false,
            mtime: time(seconds),
            artifacts: Vec::new(),
        }
    }

    fn run_with_bytes(name: &str, group: &str, success: bool, seconds: u64, bytes: u64) -> Run {
        let mut run = run(name, group, success, seconds);
        run.artifacts.push(Artifact { path: PathBuf::from(name), bytes });
        run
    }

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
        assert!(successful_results("StoatOS QEMU integration: 91 checks, 0 failed\n"));
        assert!(!successful_results("StoatOS QEMU integration: 91 checks, 1 failed\n"));
        assert!(!successful_results("StoatOS QEMU integration: 100 checks, 1 failed\n"));
        assert!(!successful_results("StoatMC initial boot FAILED before window\n"));
    }

    #[test]
    fn newest_success_and_failure_are_retained_per_configuration() {
        let mut runs = vec![
            run("old-success", "same", true, 1),
            run("new-success", "same", true, 5),
            run("middle-success", "same", true, 3),
            run("old-failure", "same", false, 2),
            run("new-failure", "same", false, 4),
        ];
        mark_retained(&mut runs);
        let retained: Vec<&str> = runs.iter().filter(|run| run.retained).map(|run| run.name.as_str()).collect();
        assert_eq!(retained, ["new-success", "new-failure"]);
    }

    #[test]
    fn retention_budget_compacts_the_oldest_retained_groups() {
        let mut runs = vec![
            run_with_bytes("newest", "a", true, 30, 100),
            run_with_bytes("middle", "b", true, 20, 100),
            run_with_bytes("oldest", "c", true, 10, 100),
        ];
        mark_retained(&mut runs);
        enforce_budget(&mut runs, 250, false);
        assert!(runs[0].retained);
        assert!(runs[1].retained);
        assert!(!runs[2].retained, "the oldest group falls outside the retention budget");
    }

    #[test]
    fn pinned_runs_are_never_compacted_by_the_budget() {
        let mut pinned = run_with_bytes("pinned", "a", true, 10, 500);
        pinned.pinned = true;
        pinned.retained = true;
        let mut runs = vec![pinned, run_with_bytes("newer", "b", true, 20, 500)];
        mark_retained(&mut runs);
        enforce_budget(&mut runs, 0, false);
        assert!(runs[0].retained);
        assert!(!runs[1].retained);
    }
}
