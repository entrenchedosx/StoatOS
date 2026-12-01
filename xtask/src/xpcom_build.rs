//! Shared build helpers for the genuine Mozilla XPCOM gates
//! (`xpcom-string` and `xpcom-core`).
//!
//! Both gates compile the same `xpcom/string` closure and Rust `nsstring`
//! bridge from the pinned Gecko tree, so the source lists and the header
//! generation live here instead of drifting between commands. Nothing in this
//! module substitutes for Mozilla code: it only drives Mozilla's own sources,
//! XPIDL emitter and Rust crates.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::mozilla_native::{MOZILLA_REVISION, run_logged};
use crate::rust_native;
use crate::util::{self, Result, err};

/// `UNIFIED_SOURCES` of `xpcom/string/moz.build`; `RustStringAPI.cpp` is the
/// C++ half of the Rust bridge and is referenced by the linked crate.
pub(crate) const XPCOM_STRING_SOURCES: &[&str] = &[
    "nsASCIIMask.cpp",
    "nsReadableUtils.cpp",
    "nsTDependentString.cpp",
    "nsTDependentSubstring.cpp",
    "nsTextFormatter.cpp",
    "nsTLiteralString.cpp",
    "nsTPromiseFlatString.cpp",
    "nsTString.cpp",
    "nsTStringComparator.cpp",
    "nsTStringRepr.cpp",
    "nsTSubstring.cpp",
    "nsTSubstringTuple.cpp",
    "RustStringAPI.cpp",
];

/// The mfbt unit the string layer references. The rest of mfbt's
/// `UNIFIED_SOURCES` (SHA-1, JSON, random, ...) is unrelated to this slice and
/// compiling it would only add dead objects.
pub(crate) const MFBT_SOURCES: &[&str] = &["Assertions.cpp"];

/// The double-conversion units `mozilla::Printf` uses for floating-point
/// formatting. The string-to-double parsers are not referenced.
pub(crate) const DOUBLE_CONVERSION_SOURCES: &[&str] = &[
    "bignum-dtoa.cc",
    "bignum.cc",
    "cached-powers.cc",
    "double-to-string.cc",
    "fast-dtoa.cc",
    "fixed-dtoa.cc",
];

/// `memory/mozalloc/moz.build` (`MOZ_MEMORY` is off: no jemalloc, matching the
/// SpiderMonkey configure used for this tree).
pub(crate) const MOZALLOC_SOURCES: &[&str] = &["mozalloc.cpp", "mozalloc_abort.cpp", "mozalloc_oom.cpp"];

/// The one mozglue unit the slice references: `mozilla::Printf`'s
/// `PrintfTarget` implementation, which `mozilla/Sprintf.h` is built on.
pub(crate) const MOZGLUE_SOURCES: &[&str] = &["Printf.cpp"];

/// `EXPORTS.mozilla` of `xpcom/threads/moz.build`. Gecko's build exports these
/// into `dist/include/mozilla`; the XPCOM base units include several of them
/// through `nsThreadUtils.h` and `EventQueue.h`.
pub(crate) const THREADS_MOZILLA_EXPORTS: &[&str] = &[
    "AbstractThread.h",
    "BlockingResourceBase.h",
    "CondVar.h",
    "CPUUsageWatcher.h",
    "DataMutex.h",
    "DeadlockDetector.h",
    "DelayedRunnable.h",
    "EventQueue.h",
    "EventTargetAndLockCapability.h",
    "EventTargetCapability.h",
    "IdlePeriodState.h",
    "IdleTaskRunner.h",
    "InputTaskManager.h",
    "LazyIdleThread.h",
    "MainThreadIdlePeriod.h",
    "Monitor.h",
    "MozPromise.h",
    "Mutex.h",
    "Queue.h",
    "RecursiveMutex.h",
    "ReentrantMonitor.h",
    "RWLock.h",
    "SchedulerGroup.h",
    "SharedThreadPool.h",
    "SpinEventLoopUntil.h",
    "StateMirroring.h",
    "StateWatching.h",
    "StaticString.h",
    "SynchronizedEventQueue.h",
    "SyncRunnable.h",
    "TaskController.h",
    "TaskDispatcher.h",
    "TaskQueue.h",
    "ThreadBound.h",
    "ThreadEventQueue.h",
    "ThrottledEventQueue.h",
    "VsyncTaskManager.h",
];

/// Every directory whose files can be compiled, imported, or read as IDL by
/// the XPCOM slices. Pathspecs and the filesystem walk use this exact list.
const INTEGRITY_ROOTS: &[&str] = &[
    "xpcom",
    "mfbt",
    "mozglue/misc",
    "memory/mozalloc",
    "gfx/src",
    "third_party/rust/bitflags",
    "third_party/rust/encoding_rs",
    "third_party/rust/cfg-if",
];

/// Read a pinned blob with Git plumbing. `cat-file blob` has no textconv, pager
/// or external-diff path, unlike porcelain commands that may honor checkout
/// configuration. The gecko-dev checkout is sparse; a few headers that these
/// slices include live outside the checked-out directories.
pub(crate) fn pinned_blob(gecko: &Path, path: &str) -> Result<Vec<u8>> {
    let output = util::git_command()
        .args(["--no-replace-objects", "--no-pager", "-C", &gecko.to_string_lossy()])
        .args(["cat-file", "blob", &format!("{MOZILLA_REVISION}:{path}")])
        .output()
        .map_err(|e| format!("cannot run git cat-file for {path}: {e}"))?;
    if !output.status.success() {
        return err(format!("{} is missing from the checkout and from the pinned revision", path));
    }
    Ok(output.stdout)
}

/// Mozilla's build scripts need `ply`, which the gecko-dev build virtualenv
/// provides. There is no vendored copy in this repository.
pub(crate) fn moz_python() -> Result<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).ok_or("cannot locate the home directory")?;
    let srcdirs = PathBuf::from(home).join(".mozbuild").join("srcdirs");
    if let Ok(entries) = std::fs::read_dir(&srcdirs) {
        let mut entries: Vec<_> = entries.flatten().collect();
        // read_dir order is filesystem-dependent; choose deterministically so
        // the gate does not silently switch virtualenvs between runs.
        entries.sort_by_key(|entry| entry.path());
        for entry in entries {
            for candidate in ["Scripts/python.exe", "bin/python3", "bin/python"] {
                let path = entry.path().join("_virtualenvs").join("build").join(candidate);
                if path.is_file() {
                    return Ok(path);
                }
            }
        }
    }
    err(format!(
        "cannot find Mozilla's build virtualenv under {}; run `cargo xtask firefox-target` (or the documented configure) first",
        srcdirs.display()
    ))
}

/// Recreate a gate-owned directory, failing rather than silently retaining
/// stale files when it cannot be removed.
pub(crate) fn reset_dir(path: &Path, label: &str) -> Result<()> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return err(format!("cannot clear {label} {}: {error}", path.display()));
        }
    }
    std::fs::create_dir_all(path)?;
    Ok(())
}

pub(crate) struct Compiler {
    pub cxx: PathBuf,
    pub includes: Vec<PathBuf>,
    pub stage: PathBuf,
}

impl Compiler {
    /// Compile Mozilla code, whose own build config owns diagnostics.
    pub(crate) fn compile_with(
        &self,
        source: &Path,
        object: &Path,
        defines: &[&str],
        extra_flags: &[&str],
        log_name: &str,
    ) -> Result<()> {
        self.compile_impl(source, object, defines, extra_flags, log_name, true)
    }

    /// Compile StoatOS test/platform code with warnings enabled. Mozilla
    /// headers are treated as system headers so only our code is held to
    /// `-Werror`.
    pub(crate) fn compile_checked(
        &self,
        source: &Path,
        object: &Path,
        defines: &[&str],
        extra_flags: &[&str],
        log_name: &str,
    ) -> Result<()> {
        self.compile_impl(source, object, defines, extra_flags, log_name, false)
    }

    fn compile_impl(
        &self,
        source: &Path,
        object: &Path,
        defines: &[&str],
        extra_flags: &[&str],
        log_name: &str,
        suppress_warnings: bool,
    ) -> Result<()> {
        let mut command = Command::new(&self.cxx);
        command.args(["-std=gnu++20", "-O1", "-fPIC"]).args(["-fno-exceptions", "-fno-rtti"]);
        if suppress_warnings {
            command.arg("-w");
        } else {
            // The StoatOS compiler wrapper adds link-time flags (`-L`,
            // `-stdlib=libc++`) that clang reports as unused for `-c`; that
            // is a wrapper detail, not a defect in the code under test.
            command.args([
                "-Wall",
                "-Wextra",
                "-Werror",
                "-Wno-unused-parameter",
                "-Wno-unused-command-line-argument",
            ]);
        }
        command.args(extra_flags);
        for define in defines {
            command.arg(format!("-D{define}"));
        }
        for include in &self.includes {
            command.arg(if suppress_warnings { "-I" } else { "-isystem" }).arg(include);
        }
        command.arg("-c").arg(source).arg("-o").arg(object);
        let log = self.stage.join("logs").join(format!("{log_name}.log"));
        run_logged(command, &log, &format!("compile {}", source.display()))
    }
}

/// Paths changed by the tracked Mozilla patches. Everything else in the
/// host-executed or compiled slice must match the pinned revision.
fn allowed_patch_paths(root: &Path) -> Result<BTreeSet<String>> {
    let mut allowed = BTreeSet::new();
    let patches = root.join("toolchain/mozilla");
    for entry in std::fs::read_dir(&patches)? {
        let path = entry?.path();
        if path.extension().is_none_or(|extension| extension != "patch") {
            continue;
        }
        let text = std::fs::read_to_string(&path)?;
        for line in text.lines() {
            let Some(rest) = line.strip_prefix("diff --git a/") else { continue };
            let Some((from, _)) = rest.split_once(" b/") else { continue };
            allowed.insert(from.to_string());
        }
    }
    if allowed.is_empty() {
        return err("no Mozilla patch paths found; cannot verify the pinned checkout");
    }
    Ok(allowed)
}

#[derive(Debug)]
struct TreeEntry {
    oid: String,
}

/// Delete generated Python bytecode caches under every compiled root. They are
/// ignored artifacts, so a later filesystem walk must not have to trust Git's
/// ignore rules to notice them.
pub(crate) fn clear_python_caches(gecko: &Path) -> Result<()> {
    for root in INTEGRITY_ROOTS.iter().copied() {
        clear_cache_dirs(&gecko.join(root))?;
    }
    Ok(())
}

fn clear_cache_dirs(dir: &Path) -> Result<()> {
    let root = std::fs::symlink_metadata(dir)
        .map_err(|e| format!("compiled source root is unavailable {}: {e}", dir.display()))?;
    if is_redirect(&root) || !root.is_dir() {
        return err(format!("compiled source root is not a real directory: {}", dir.display()));
    }
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read compiled source root {}: {e}", dir.display()))?;
    let mut entries: Vec<_> = entries.collect::<std::io::Result<_>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(|| format!("non-UTF-8 path in {}", dir.display()))?;
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path)?;
        if is_redirect(&metadata) {
            return err(format!("generated Python cache is a redirect: {}", path.display()));
        }
        if metadata.is_dir() {
            if name == "__pycache__" {
                std::fs::remove_dir_all(&path)
                    .map_err(|e| format!("cannot remove generated Python cache {}: {e}", path.display()))?;
            } else {
                clear_cache_dirs(&path)?;
            }
        }
    }
    Ok(())
}

/// Verify the checkout by raw content, not by `git status`. Ignore rules,
/// skip-worktree, assume-unchanged, filters and a modified index can all hide
/// a changed or added source from status; a pinned-tree hash and a filesystem
/// walk cannot.
///
/// The checkout is intentionally patched for StoatOS, so only paths recorded
/// in `toolchain/mozilla/*.patch` may differ. Sparse-checkout files that are
/// absent are not compiled and are skipped.
pub(crate) fn verify_gecko_integrity(root: &Path, gecko: &Path) -> Result<()> {
    let allowed = allowed_patch_paths(root)?;
    let tree = tree_entries(gecko)?;
    if tree.is_empty() {
        return err("the pinned Mozilla tree exposes no files in the compiled slice");
    }
    let present = collect_present_files(gecko, &tree, &allowed)?;
    verify_hashes(gecko, &tree, &present)
}

fn tree_entries(gecko: &Path) -> Result<BTreeMap<String, TreeEntry>> {
    let mut command = util::git_command();
    command
        .args(["--no-replace-objects", "-C", &gecko.to_string_lossy()])
        .args(["ls-tree", "-r", "-z", MOZILLA_REVISION, "--"])
        .args(INTEGRITY_ROOTS.iter().copied());
    let output = command
        .output()
        .map_err(|e| format!("cannot read the pinned Mozilla tree: {e}"))?;
    if !output.status.success() {
        return err(format!(
            "cannot read the pinned Mozilla tree: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    parse_tree(&output.stdout)
}

fn parse_tree(output: &[u8]) -> Result<BTreeMap<String, TreeEntry>> {
    let mut tree = BTreeMap::new();
    for record in output.split(|byte| *byte == 0) {
        if record.is_empty() {
            continue;
        }
        let tab = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(|| format!("unparsable tree record: {:?}", String::from_utf8_lossy(record)))?;
        let path = std::str::from_utf8(&record[tab + 1..])
            .map_err(|_| "non-UTF-8 path in the pinned Mozilla tree".to_string())?;
        validate_integrity_path(path)?;
        let mut fields = record[..tab].split(|byte| *byte == b' ').filter(|field| !field.is_empty());
        let mode = fields
            .next()
            .ok_or_else(|| format!("tree record has no mode: {path}"))?;
        let kind = fields
            .next()
            .ok_or_else(|| format!("tree record has no type: {path}"))?;
        let oid = fields
            .next()
            .ok_or_else(|| format!("tree record has no object id: {path}"))?;
        if fields.next().is_some() {
            return err(format!("tree record has extra fields: {path}"));
        }
        let mode = std::str::from_utf8(mode)
            .ok()
            .and_then(|value| u32::from_str_radix(value, 8).ok())
            .ok_or_else(|| format!("unparsable tree mode for {path}"))?;
        // Only regular files are safe to hash and compile. Symlinks and
        // submodules can redirect reads outside the pinned tree.
        if mode & 0o170000 != 0o100000 {
            return err(format!("non-regular file in the compiled Mozilla slice: {path}"));
        }
        if kind != b"blob" {
            return err(format!("non-blob entry in the compiled Mozilla slice: {path}"));
        }
        let oid = std::str::from_utf8(oid)
            .map_err(|_| format!("non-UTF-8 object id for {path}"))?
            .to_string();
        if !matches!(oid.len(), 40 | 64) || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return err(format!("unexpected object id for {path}: {oid}"));
        }
        if tree.insert(path.to_string(), TreeEntry { oid }).is_some() {
            return err(format!("duplicate tree path in the compiled Mozilla slice: {path}"));
        }
    }
    Ok(tree)
}

/// Walk the compiled roots, rejecting files that are not in the pinned tree
/// and returning every present non-patched file whose bytes must be checked.
fn collect_present_files(
    gecko: &Path,
    tree: &BTreeMap<String, TreeEntry>,
    allowed: &BTreeSet<String>,
) -> Result<Vec<String>> {
    let mut files = Vec::new();
    for root in INTEGRITY_ROOTS.iter().copied() {
        walk_source_dir(gecko, root, tree, allowed, &mut files)?;
    }
    files.sort();
    files.dedup();
    Ok(files)
}

fn walk_source_dir(
    gecko: &Path,
    relative: &str,
    tree: &BTreeMap<String, TreeEntry>,
    allowed: &BTreeSet<String>,
    files: &mut Vec<String>,
) -> Result<()> {
    let dir = gecko.join(relative);
    let metadata = std::fs::symlink_metadata(&dir)
        .map_err(|e| format!("compiled source root is unavailable {}: {e}", dir.display()))?;
    if is_redirect(&metadata) || !metadata.is_dir() {
        return err(format!("compiled source root is not a real directory: {}", dir.display()));
    }
    let entries = std::fs::read_dir(&dir)
        .map_err(|e| format!("cannot read compiled source root {}: {e}", dir.display()))?;
    let mut entries: Vec<_> = entries.collect::<std::io::Result<_>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(|| format!("non-UTF-8 path in {}", dir.display()))?;
        if name.contains('\n') || name.contains('\r') {
            return err(format!("unusable file name in the compiled Mozilla slice: {name:?}"));
        }
        let relative_child = format!("{relative}/{name}");
        validate_integrity_path(&relative_child)?;
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path)?;
        if is_redirect(&metadata) {
            // A patch may replace a tracked file, but it must never turn one
            // into a redirect. Following an allowed redirect would read bytes
            // outside the verified checkout.
            return err(format!(
                "redirect in the compiled Mozilla slice: {relative_child}"
            ));
        }
        if metadata.is_dir() {
            if tree.contains_key(&relative_child) && !allowed.contains(&relative_child) {
                return err(format!(
                    "tracked source file was replaced by a directory: {relative_child}"
                ));
            }
            walk_source_dir(gecko, &relative_child, tree, allowed, files)?;
        } else if metadata.is_file() {
            if !tree.contains_key(&relative_child) {
                if !allowed.contains(&relative_child) {
                    return err(format!(
                        "untracked file in the compiled Mozilla slice: {relative_child}"
                    ));
                }
            } else if !allowed.contains(&relative_child) {
                files.push(relative_child);
            }
        } else {
            return err(format!("special file in the compiled Mozilla slice: {relative_child}"));
        }
    }
    Ok(())
}

/// Reject paths that could escape the checkout or be reinterpreted by
/// `git hash-object --stdin-paths` (which C-unquotes a line beginning `"`).
/// Windows junctions are reparse points but `FileType::is_symlink` does not
/// necessarily report them. Reject every reparse-point directory before the
/// walk can leave the checkout.
fn is_redirect(metadata: &std::fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

fn validate_integrity_path(path: &str) -> Result<()> {
    if path.is_empty()
        || path.contains('\n')
        || path.contains('\r')
        || path.contains('\\')
        || path.starts_with('"')
        || path.split('/').any(|part| part.is_empty() || part == "." || part == "..")
    {
        return err(format!("unusable path in the pinned Mozilla tree: {path:?}"));
    }
    Ok(())
}

fn verify_hashes(gecko: &Path, tree: &BTreeMap<String, TreeEntry>, paths: &[String]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut command = util::git_command();
    command
        .args(["--no-replace-objects", "-C", &gecko.to_string_lossy()])
        .args(["hash-object", "--no-filters", "--stdin-paths"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|e| format!("cannot hash the pinned Mozilla files: {e}"))?;
    let write_result = {
        let mut stdin = child.stdin.take().ok_or("git hash-object stdin was not available")?;
        let result = paths.iter().try_for_each(|path| writeln!(stdin, "{path}"));
        drop(stdin);
        result
    };
    let output = child
        .wait_with_output()
        .map_err(|e| format!("cannot finish hashing the pinned Mozilla files: {e}"))?;
    write_result.map_err(|e| format!("cannot write paths to git hash-object: {e}"))?;
    if !output.status.success() {
        return err(format!(
            "cannot hash the pinned Mozilla files: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let hashes: Vec<&str> = std::str::from_utf8(&output.stdout)
        .map_err(|_| "git hash-object produced non-UTF-8 output")?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if hashes.len() != paths.len() {
        return err(format!(
            "git hash-object returned {} hashes for {} files",
            hashes.len(),
            paths.len()
        ));
    }
    for (path, hash) in paths.iter().zip(hashes) {
        let expected = tree
            .get(path)
            .ok_or_else(|| format!("hashed a file that is not in the pinned tree: {path}"))?;
        if hash != expected.oid {
            return err(format!(
                "pinned Mozilla checkout differs from {MOZILLA_REVISION} at {path}; only toolchain/mozilla/*.patch changes are allowed"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree_record(mode: &str, kind: &str, path: &str) -> Vec<u8> {
        format!("{mode} {kind} 0000000000000000000000000000000000000000\t{path}\0").into_bytes()
    }

    #[test]
    fn tree_parser_accepts_regular_blobs_and_rejects_redirections() {
        let parsed = parse_tree(&tree_record("100644", "blob", "xpcom/base/nsCOMPtr.h")).unwrap();
        assert_eq!(parsed.len(), 1);
        assert!(parse_tree(&tree_record("120000", "blob", "xpcom/base/evil.h")).is_err());
        assert!(parse_tree(&tree_record("160000", "commit", "xpcom/base/submodule")).is_err());
        assert!(parse_tree(&tree_record("100644", "blob", "xpcom/base/a\nb.h")).is_err());
        assert!(parse_tree(&tree_record("100644", "blob", "xpcom/../escape.h")).is_err());
        assert!(parse_tree(&tree_record("100644", "blob", "\"quoted.h")).is_err());
    }

    #[test]
    fn integrity_paths_reject_escapes_and_control_characters() {
        for path in ["", "a\\b", "a\nb", "\"quoted", "xpcom/../escape.h", "xpcom//base.h", "xpcom/./base.h"] {
            assert!(validate_integrity_path(path).is_err(), "accepted {path:?}");
        }
        assert!(validate_integrity_path("xpcom/base/nsCOMPtr.h").is_ok());
    }

    #[test]
    fn regular_files_are_not_redirects() {
        let base = util::build_dir().join(format!("redirect-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("plain.h");
        std::fs::write(&file, b"plain").unwrap();
        let metadata = std::fs::symlink_metadata(&file).unwrap();
        assert!(!is_redirect(&metadata));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn tree_parser_rejects_duplicates_and_malformed_records() {
        let mut duplicate = tree_record("100644", "blob", "xpcom/base/a.h");
        duplicate.extend(tree_record("100644", "blob", "xpcom/base/a.h"));
        assert!(parse_tree(&duplicate).is_err());
        assert!(parse_tree(b"not a tree record\0").is_err());
        assert!(parse_tree(b"100644 blob nothex\ta.h\0").is_err());
    }

    #[test]
    fn filesystem_walk_rejects_an_extra_file_in_a_compiled_root() {
        let base = util::build_dir().join(format!("integrity-walk-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for root in INTEGRITY_ROOTS.iter().copied() {
            std::fs::create_dir_all(base.join(root)).unwrap();
        }
        std::fs::create_dir_all(base.join("xpcom/base")).unwrap();
        std::fs::write(base.join("xpcom/base/a.h"), b"expected").unwrap();
        let mut tree = BTreeMap::new();
        tree.insert(
            "xpcom/base/a.h".to_string(),
            TreeEntry { oid: "0000000000000000000000000000000000000000".to_string() },
        );
        let allowed = BTreeSet::new();
        assert_eq!(
            collect_present_files(&base, &tree, &allowed).unwrap(),
            vec!["xpcom/base/a.h".to_string()]
        );

        std::fs::write(base.join("xpcom/base/evil.idl"), b"untracked").unwrap();
        assert!(collect_present_files(&base, &tree, &allowed).is_err());
        std::fs::remove_file(base.join("xpcom/base/evil.idl")).unwrap();

        std::fs::write(base.join("xpcom/base/patch-added.h"), b"allowed").unwrap();
        let allowed = BTreeSet::from(["xpcom/base/patch-added.h".to_string()]);
        assert_eq!(
            collect_present_files(&base, &tree, &allowed).unwrap(),
            vec!["xpcom/base/a.h".to_string()]
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// Quote a path as a TOML basic string for Cargo manifests and `--config`.
fn toml_path(path: &Path) -> Result<String> {
    let text = path.to_str().ok_or_else(|| format!("path is not valid UTF-8: {}", path.display()))?;
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for ch in text.replace('\\', "/").chars() {
        match ch {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            ch => quoted.push(ch),
        }
    }
    quoted.push('"');
    Ok(quoted)
}

/// Generate `ErrorList.h` with Mozilla's `xpcom/base/ErrorList.py`.
pub(crate) fn generate_error_list(gecko: &Path, include: &Path, python: &Path, stage: &Path) -> Result<()> {
    std::fs::create_dir_all(include)?;
    let error_list = include.join("ErrorList.h");
    reset_dir(&stage.join("pycache"), "Python bytecode cache")?;
    // Run a trusted repo driver rather than `-c` with the checkout as cwd, so
    // a checkout-local `sitecustomize.py` is never on sys.path at startup.
    // `-I` excludes user site-packages and PYTHON* overrides; `-B` and the
    // pycache prefix keep Python from reading or writing bytecode caches in
    // the pinned checkout.
    let mut command = Command::new(python);
    command
        .args(["-I", "-B"])
        .arg("-X")
        .arg(format!("pycache_prefix={}", stage.join("pycache").display()))
        .arg(util::repo_root().join("toolchain/mozilla/error_list_driver.py"))
        .arg(gecko.join("xpcom/base"))
        .arg(&error_list);
    run_logged(command, &stage.join("logs/error-list.log"), "ErrorList.h generation")
}

/// Generate C++ headers for `idls` with Mozilla's own `print_header` emitter.
pub(crate) fn generate_idl_headers(
    gecko: &Path,
    include: &Path,
    python: &Path,
    stage: &Path,
    idls: &[PathBuf],
    search: &[PathBuf],
    log_name: &str,
) -> Result<()> {
    let root = util::repo_root();
    reset_dir(&stage.join("pycache"), "Python bytecode cache")?;
    let mut command = Command::new(python);
    command
        .args(["-I", "-B"])
        .arg("-X")
        .arg(format!("pycache_prefix={}", stage.join("pycache").display()))
        .arg(root.join("toolchain/mozilla/gen_xpidl_header.py"))
        .args(["--srcdir", &gecko.to_string_lossy()])
        .args(["--outdir", &include.to_string_lossy()]);
    for dir in search {
        command.arg("-I").arg(dir);
    }
    command.args(idls);
    run_logged(
        command,
        &stage.join(format!("logs/{log_name}.log")),
        "XPIDL header generation",
    )
}

/// Copy a source header to the include path Gecko's export step would use.
pub(crate) fn export_header(gecko: &Path, include: &Path, source: &str, destination: &str) -> Result<()> {
    let target = include.join(destination);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(gecko.join(source), &target)?;
    Ok(())
}

/// Export `EXPORTS.mozilla` of `xpcom/threads` into `include/mozilla`.
pub(crate) fn export_threads_headers(gecko: &Path, include: &Path) -> Result<()> {
    for name in THREADS_MOZILLA_EXPORTS {
        export_header(gecko, include, &format!("xpcom/threads/{name}"), &format!("mozilla/{name}"))?;
    }
    Ok(())
}

/// Compile `xpcom/string`, `nsTArray`, `nsCRTGlue` and the mfbt/mozalloc/
/// mozglue units that closure references.
pub(crate) fn compile_string_layer(
    compiler: &Compiler,
    gecko: &Path,
    objects: &Path,
    defines: &[&str],
    extra_flags: &[&str],
) -> Result<Vec<PathBuf>> {
    let mut built: Vec<PathBuf> = Vec::new();
    for name in XPCOM_STRING_SOURCES {
        let object = objects.join(format!("xpcom-{}", name.replace(".cpp", ".o")));
        compiler.compile_with(
            &gecko.join("xpcom/string").join(name),
            &object,
            defines,
            extra_flags,
            &format!("xpcom-{name}"),
        )?;
        built.push(object);
    }
    for (source, name) in [
        (gecko.join("xpcom/ds/nsTArray.cpp"), "ns-array"),
        (gecko.join("xpcom/base/nsCRTGlue.cpp"), "ns-crt-glue"),
    ] {
        let object = objects.join(format!("{name}.o"));
        compiler.compile_with(&source, &object, defines, extra_flags, name)?;
        built.push(object);
    }
    for name in MFBT_SOURCES {
        let object = objects.join(format!("mfbt-{}", name.replace(".cpp", ".o")));
        compiler.compile_with(
            &gecko.join("mfbt").join(name),
            &object,
            defines,
            extra_flags,
            &format!("mfbt-{name}"),
        )?;
        built.push(object);
    }
    let mut conversion_defines = defines.to_vec();
    conversion_defines.push("MOZ_DOUBLE_CONVERSION_IN_MFBT");
    for name in DOUBLE_CONVERSION_SOURCES {
        let object = objects.join(format!("dc-{}", name.replace(".cc", ".o")));
        compiler.compile_with(
            &gecko.join("mfbt/double-conversion/double-conversion").join(name),
            &object,
            &conversion_defines,
            extra_flags,
            &format!("dc-{name}"),
        )?;
        built.push(object);
    }
    for name in MOZALLOC_SOURCES {
        let object = objects.join(format!("mozalloc-{}", name.replace(".cpp", ".o")));
        compiler.compile_with(
            &gecko.join("memory/mozalloc").join(name),
            &object,
            defines,
            extra_flags,
            &format!("mozalloc-{name}"),
        )?;
        built.push(object);
    }
    for name in MOZGLUE_SOURCES {
        let object = objects.join(format!("mozglue-{}", name.replace(".cpp", ".o")));
        compiler.compile_with(
            &gecko.join("mozglue/misc").join(name),
            &object,
            defines,
            extra_flags,
            &format!("mozglue-{name}"),
        )?;
        built.push(object);
    }
    Ok(built)
}

/// Build the real `nsstring` crate as a static library for the native target,
/// with Cargo wrapping it in a `staticlib` (Mozilla builds it as an rlib).
pub(crate) fn build_rust_nsstring(
    gecko: &Path,
    stage: &Path,
    target: &Path,
    cxx: &Path,
    cc: &Path,
    ar: &Path,
) -> Result<PathBuf> {
    let (sysroot, libc_source, _) = rust_native::prepare_native_sources()?;
    // This is a host-executed wrapper. Rebuild it in a fresh directory every
    // run with the pinned rustc, rather than trusting an ambient `rustc` on
    // PATH or a previously cached executable.
    let wrapper_dir = stage.join("rust-wrapper");
    reset_dir(&wrapper_dir, "native Rust compiler wrapper")?;
    let wrapper = wrapper_dir.join(if cfg!(windows) { "rustc-sysroot.exe" } else { "rustc-sysroot" });
    let root = util::repo_root();
    let real_sysroot = rust_native::host_rustc()?;
    let real_rustc = real_sysroot.join("bin").join(if cfg!(windows) { "rustc.exe" } else { "rustc" });
    let mut command = Command::new(&real_rustc);
    command.args(["-O", "--edition=2021"]).arg(root.join("userland/rust/rustc-sysroot.rs")).arg("-o").arg(&wrapper);
    run_logged(command, &stage.join("logs/rust-wrapper.log"), "native Rust compiler wrapper")?;

    // This directory is host-executed build state. Recreate it so a stale
    // Cargo.lock or .cargo/config.toml cannot select a different compiler,
    // linker or dependency than the manifest written below.
    let project = stage.join("rust");
    reset_dir(&project, "native Rust project")?;
    std::fs::create_dir_all(project.join("src"))?;
    let manifest = format!(
        "[package]\nname = \"stoat-nsstring\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"staticlib\"]\n\n[dependencies]\nnsstring = {{ path = {} }}\n\n[patch.crates-io]\nbitflags = {{ path = {} }}\nencoding_rs = {{ path = {} }}\ncfg-if = {{ path = {} }}\n\n[workspace]\n",
        toml_path(&gecko.join("xpcom/rust/nsstring"))?,
        toml_path(&gecko.join("third_party/rust/bitflags"))?,
        toml_path(&gecko.join("third_party/rust/encoding_rs"))?,
        toml_path(&gecko.join("third_party/rust/cfg-if"))?
    );
    // Mozilla builds `nsstring` as an rlib. Cargo needs a staticlib target to
    // emit an archive for the C++ link; this wrapper is that target, and the
    // C++ `nsReadableUtils.h` entry points resolve against the real crate.
    std::fs::write(project.join("Cargo.toml"), manifest)?;
    std::fs::write(project.join("src/lib.rs"), "pub use nsstring::nsAString;\n")?;

    // Force a clean Rust build as well. Cargo's fingerprints are useful for
    // incremental work, but this gate must not reuse an artifact produced by a
    // different wrapper, target or environment.
    let target_dir = stage.join("rust-target");
    reset_dir(&target_dir, "native Rust target")?;
    let libc_arg = format!("patch.crates-io.libc.path={}", toml_path(&libc_source)?);
    let mut command = Command::new("cargo");
    command.current_dir(&project);
    // Ambient Cargo/Rust configuration can inject a compiler wrapper, linker,
    // runner, flags or a different toolchain. None of that belongs to this gate.
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        let remove = matches!(
            name.as_ref(),
            "RUSTC"
                | "RUSTC_WRAPPER"
                | "RUSTC_WORKSPACE_WRAPPER"
                | "RUSTFLAGS"
                | "RUSTDOCFLAGS"
                | "CARGO_ENCODED_RUSTFLAGS"
                | "CARGO_CONFIG"
                | "CARGO_TARGET_DIR"
                | "CFLAGS"
                | "CXXFLAGS"
                | "CPPFLAGS"
                | "CC"
                | "CXX"
                | "AR"
                | "RUSTUP_TOOLCHAIN"
        ) || name.starts_with("CARGO_TARGET_")
            || name.starts_with("CARGO_BUILD_")
            || name.starts_with("CARGO_PROFILE_")
            || name.starts_with("RUSTDOC");
        if remove {
            command.env_remove(&key);
        }
    }
    command
        .env("RUSTC", &wrapper)
        .env("STOAT_REAL_RUSTC", &real_rustc)
        .env("STOAT_SYSROOT", &sysroot)
        .env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_TARGET_DIR", &target_dir)
        .env("CC", cc)
        .env("CXX", cxx)
        .env("AR", ar);
    command
        .args(["build", "--release", "--offline"])
        .args(["-Z", "build-std=std,panic_abort", "-Z", "json-target-spec"])
        .args(["--target", &target.to_string_lossy()])
        .args(["--config", &libc_arg]);
    run_logged(command, &stage.join("logs/nsstring.log"), "native nsstring build")?;
    let archive = target_dir.join("x86_64-unknown-stoatos-native/release/libstoat_nsstring.a");
    if !archive.is_file() {
        return err(format!("the native nsstring build produced no {}", archive.display()));
    }
    Ok(archive)
}
