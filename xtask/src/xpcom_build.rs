//! Shared build helpers for the genuine Mozilla XPCOM gates
//! (`xpcom-string` and `xpcom-core`).
//!
//! Both gates compile the same `xpcom/string` closure and Rust `nsstring`
//! bridge from the pinned Gecko tree, so the source lists and the header
//! generation live here instead of drifting between commands. Nothing in this
//! module substitutes for Mozilla code: it only drives Mozilla's own sources,
//! XPIDL emitter and Rust crates.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::mozilla_native::run_logged;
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

/// `git show` of a pinned blob. The gecko-dev checkout is sparse; a few headers
/// that these slices include live outside the checked-out directories.
pub(crate) fn pinned_blob(gecko: &Path, path: &str) -> Result<Vec<u8>> {
    let output = Command::new("git")
        .args(["--no-replace-objects", "-C", &gecko.to_string_lossy(), "show", &format!("HEAD:{path}")])
        .output()
        .map_err(|e| format!("cannot run git show for {path}: {e}"))?;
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

pub(crate) fn llvm_tool(name: &str) -> Result<PathBuf> {
    let candidates = [
        util::build_dir().join("llvm-build/bin").join(format!("{name}.exe")),
        util::build_dir().join("llvm-build/bin").join(name),
        PathBuf::from(format!("C:/Program Files/LLVM/bin/{name}.exe")),
        PathBuf::from(format!("/usr/bin/{name}")),
    ];
    for path in candidates {
        if path.is_file() {
            return Ok(path);
        }
    }
    util::which(name).ok_or_else(|| format!("cannot find {name}; install LLVM").into())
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

    /// Compile TigerOS test/platform code with warnings enabled. Mozilla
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
            // The TigerOS compiler wrapper adds link-time flags (`-L`,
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

/// Verify that the checkout cannot inject host-executed Python, Rust build
/// scripts or unexpected C++ into this slice. The checkout is intentionally
/// patched for TigerOS, so only paths recorded in `toolchain/mozilla/*.patch`
/// are accepted.
pub(crate) fn verify_gecko_integrity(root: &Path, gecko: &Path) -> Result<()> {
    let allowed = allowed_patch_paths(root)?;
    let output = Command::new("git")
        .args(["--no-replace-objects", "-C", &gecko.to_string_lossy()])
        .args(["-c", "core.fsmonitor=false", "status", "--porcelain=v1", "-z", "--"])
        .args([
            "*.py",
            "*.idl",
            // Every header, source, IDL and Rust crate in the XPCOM slice,
            // not only the .cpp files named in the build lists.
            "xpcom",
            "mfbt",
            "mozglue/misc",
            "memory/mozalloc",
            "gfx/src",
            "third_party/rust/bitflags",
            "third_party/rust/encoding_rs",
        ])
        .output()
        .map_err(|e| format!("cannot inspect the Mozilla checkout: {e}"))?;
    if !output.status.success() {
        return err(format!(
            "cannot inspect the Mozilla checkout: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    check_status_records(&String::from_utf8_lossy(&output.stdout), &allowed)
}

/// Reject every dirty path that is not recorded in a tracked patch.
fn check_status_records(output: &str, allowed: &BTreeSet<String>) -> Result<()> {
    for record in output.split('\0') {
        if record.is_empty() {
            continue;
        }
        let bytes = record.as_bytes();
        if bytes.len() < 4 || bytes[2] != b' ' {
            return err(format!("unparsable git status record in the Mozilla checkout: {record:?}"));
        }
        let status = &record[..2];
        if status.starts_with('R') || status.starts_with('C') {
            return err(format!("unexpected rename in the pinned Mozilla checkout: {record:?}"));
        }
        let path = &record[3..];
        if !allowed.contains(path) {
            return err(format!(
                "pinned Mozilla checkout has an unrecorded change to {path} ({status}); only toolchain/mozilla/*.patch changes are allowed"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integrity_rejects_headers_idls_and_renames() {
        let none = BTreeSet::new();
        assert!(check_status_records(" M xpcom/base/nsCOMPtr.h\0", &none).is_err());
        assert!(check_status_records("?? xpcom/threads/evil.idl\0", &none).is_err());
        assert!(check_status_records("R  xpcom/base/a.h\0xpcom/base/b.h\0", &none).is_err());
        let allowed = BTreeSet::from(["mfbt/DbgMacro.h".to_string()]);
        assert!(check_status_records(" M mfbt/DbgMacro.h\0", &allowed).is_ok());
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
pub(crate) fn build_rust_nsstring(gecko: &Path, stage: &Path, target: &Path, cxx: &Path, cc: &Path) -> Result<PathBuf> {
    let (sysroot, libc_source, _) = rust_native::prepare_native_sources()?;
    let wrapper = stage.join(if cfg!(windows) { "rustc-sysroot.exe" } else { "rustc-sysroot" });
    if !wrapper.is_file() {
        let root = util::repo_root();
        let mut command = Command::new("rustc");
        command.args(["-O", "--edition=2021"]).arg(root.join("userland/rust/rustc-sysroot.rs")).arg("-o").arg(&wrapper);
        run_logged(command, &stage.join("logs/rust-wrapper.log"), "native Rust compiler wrapper")?;
    }
    let real_sysroot = rust_native::host_rustc()?;
    let real_rustc = real_sysroot.join("bin").join(if cfg!(windows) { "rustc.exe" } else { "rustc" });

    let project = stage.join("rust");
    std::fs::create_dir_all(project.join("src"))?;
    let manifest = format!(
        "[package]\nname = \"tiger-nsstring\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"staticlib\"]\n\n[dependencies]\nnsstring = {{ path = {} }}\n\n[patch.crates-io]\nbitflags = {{ path = {} }}\nencoding_rs = {{ path = {} }}\n\n[workspace]\n",
        toml_path(&gecko.join("xpcom/rust/nsstring"))?,
        toml_path(&gecko.join("third_party/rust/bitflags"))?,
        toml_path(&gecko.join("third_party/rust/encoding_rs"))?
    );
    // Mozilla builds `nsstring` as an rlib. Cargo needs a staticlib target to
    // emit an archive for the C++ link; this wrapper is that target, and the
    // C++ `nsReadableUtils.h` entry points resolve against the real crate.
    std::fs::write(project.join("Cargo.toml"), manifest)?;
    std::fs::write(project.join("src/lib.rs"), "pub use nsstring::nsAString;\n")?;

    let target_dir = stage.join("rust-target");
    let libc_arg = format!("patch.crates-io.libc.path={}", toml_path(&libc_source)?);
    let mut command = Command::new("cargo");
    command
        .current_dir(&project)
        .env("RUSTC", &wrapper)
        .env("TIGER_REAL_RUSTC", &real_rustc)
        .env("TIGER_SYSROOT", &sysroot)
        .env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_TARGET_DIR", &target_dir)
        .env("CC", cc)
        .env("CXX", cxx)
        .env("AR", llvm_tool("llvm-ar")?);
    command
        .args(["build", "--release", "--offline"])
        .args(["-Z", "build-std=std,panic_abort", "-Z", "json-target-spec"])
        .args(["--target", &target.to_string_lossy()])
        .args(["--config", &libc_arg]);
    run_logged(command, &stage.join("logs/nsstring.log"), "native nsstring build")?;
    let archive = target_dir.join("x86_64-unknown-tigeros-native/release/libtiger_nsstring.a");
    if !archive.is_file() {
        return err(format!("the native nsstring build produced no {}", archive.display()));
    }
    Ok(archive)
}
