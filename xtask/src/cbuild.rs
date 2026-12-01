//! Host-side C toolchain for StoatOS: compiles the C library and C programs
//! with clang, links them statically with lld against `userland/linker.ld`, and
//! checks every result against the kernel's loader rules before it is packaged.
//!
//! No part of the target's own runtime is borrowed from the host: the
//! compiler runs in freestanding mode with the host's system headers excluded
//! (`-nostdlibinc`), and the only headers and libraries are those under
//! `userland/libc`. The LLVM tools are found through `STOATOS_CLANG`,
//! `STOATOS_LLD` and `STOATOS_LLVM_AR`, then `PATH`, then the usual install
//! directories.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use crate::util::{self, Result, err};

/// Flags shared by every C and assembly compile. They select a freestanding
/// x86-64 target with the small code model, no red zone (the kernel's contract
/// for user code), SSE2 only (the context switch saves x87/MMX/XMM, not AVX),
/// and local-exec TLS, which the loader's static TLS block supports.
const COMMON_FLAGS: &[&str] = &[
    "--target=x86_64-unknown-none-elf",
    "-ffreestanding",
    // libm reports errors through floating-point exceptions, not errno. Without this,
    // `sqrt` lowers to a library call to itself for negative inputs (infinite recursion).
    "-fno-math-errno",
    "-nostdlibinc",
    // Every C translation unit gets a strong stack protector whose guard is
    // the libc global (there is no TLS slot reserved for it in the kernel's
    // static TLS image). __stack_chk_fail aborts only the offending process.
    "-fstack-protector-strong",
    "-mstack-protector-guard=global",
    "-fno-pic",
    "-fno-pie",
    "-mno-red-zone",
    "-mcmodel=small",
    "-ftls-model=local-exec",
    "-fno-asynchronous-unwind-tables",
    "-ffunction-sections",
    "-fdata-sections",
    "-O2",
    "-g0",
];

/// Warnings that are errors for code written for this repository. Ported
/// third-party sources are built without them and keep their own conventions.
const STRICT_FLAGS: &[&str] = &["-std=gnu11", "-Wall", "-Wextra", "-Werror"];

pub struct Toolchain {
    clang: PathBuf,
    lld: PathBuf,
    ar: PathBuf,
}

fn find_tool(variable: &str, names: &[&str]) -> Result<PathBuf> {
    if let Some(path) = std::env::var_os(variable) {
        let path = PathBuf::from(path);
        return if path.is_file() { Ok(path) } else { err(format!("{variable} points at {}, which does not exist", path.display())) };
    }
    for name in names {
        if let Some(path) = util::which(name) {
            return Ok(path);
        }
    }
    let directories = [r"C:\Program Files\LLVM\bin", "/usr/bin", "/usr/local/bin", "/opt/homebrew/opt/llvm/bin", "/usr/lib/llvm/bin"];
    for directory in directories {
        for name in names {
            for candidate in [name.to_string(), format!("{name}.exe")] {
                let path = Path::new(directory).join(candidate);
                if path.is_file() {
                    return Ok(path);
                }
            }
        }
    }
    err(format!("cannot find {} (set {variable} or install LLVM: clang, ld.lld and llvm-ar are required)", names[0]))
}

impl Toolchain {
    pub fn find() -> Result<Self> {
        Ok(Self {
            clang: find_tool("STOATOS_CLANG", &["clang"])?,
            lld: find_tool("STOATOS_LLD", &["ld.lld"])?,
            ar: find_tool("STOATOS_LLVM_AR", &["llvm-ar", "ar"])?,
        })
    }

    pub fn ar(&self) -> &Path {
        &self.ar
    }

    pub fn lld(&self) -> &Path {
        &self.lld
    }

    /// The C/C++ compiler selected for StoatOS builds. Callers that need a
    /// fresh driver wrapper must not guess a path from `build/`.
    pub fn clang(&self) -> &Path {
        &self.clang
    }

    pub fn describe(&self) -> String {
        let version = Command::new(&self.clang)
            .arg("--version")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|text| text.lines().next().map(str::to_string))
            .unwrap_or_else(|| "unknown version".into());
        format!("{version}; linker {}", self.lld.display())
    }
}

/// Recreate the host-side C and C++ driver wrappers used by gates that need the
/// StoatOS target but do not link through `cbuild`. The old build directory
/// contained wrappers that were never regenerated, so an interrupted build or a
/// stale artifact could silently choose a different compiler or sysroot.
///
/// The wrappers use only the selected clang, the repository's libc headers and
/// libc++ checkout. `-nostdinc` plus explicit include roots prevents a host
/// system-header directory from leaking into the build.
pub fn fresh_compiler_wrappers(stage: &Path, toolchain: &Toolchain) -> Result<(PathBuf, PathBuf)> {
    let dir = stage.join("compiler-wrappers");
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return err(format!("cannot clear compiler wrappers {}: {error}", dir.display())),
    }
    std::fs::create_dir_all(&dir)?;
    let resource = Command::new(toolchain.clang())
        .arg("-print-resource-dir")
        .output()
        .map_err(|e| format!("cannot ask clang for its resource directory: {e}"))?;
    if !resource.status.success() {
        return err(format!("clang --print-resource-dir failed: {}", String::from_utf8_lossy(&resource.stderr).trim()));
    }
    let resource = PathBuf::from(String::from_utf8_lossy(&resource.stdout).trim());
    let resource_include = resource.join("include");
    let libc_include = util::repo_root().join("userland/libc/include");
    let cxx_site = cxx_site_dir();
    let libcxx = libcxx_root();
    let libcxx_include = libcxx.join("libcxx/include");
    let libcxxabi_include = libcxx.join("libcxxabi/include");
    let libunwind_include = libcxx.join("libunwind/include");
    for (path, label) in [
        (&resource_include, "clang resource headers"),
        (&libc_include, "StoatOS libc headers"),
        (&cxx_site, "libc++ site headers"),
        (&libcxx_include, "libc++ headers"),
        (&libcxxabi_include, "libc++abi headers"),
        (&libunwind_include, "libunwind headers"),
    ] {
        if !path.is_dir() {
            return err(format!("{label} are missing at {}", path.display()));
        }
    }

    let cc = dir.join(if cfg!(windows) { "stoatos-cc.bat" } else { "stoatos-cc" });
    let cxx = dir.join(if cfg!(windows) { "stoatos-cxx.bat" } else { "stoatos-cxx" });
    let clang = toolchain.clang();
    let base = |extra_cxx: bool| -> Result<Vec<String>> {
        let mut args = vec![quote_driver_arg(clang)?, "--target=x86_64-unknown-stoatos".to_string(), "-nostdinc".to_string()];
        if extra_cxx {
            // libc++ ships forwarding C headers such as <stddef.h> that use
            // `#include_next`; they must come before the clang resource and
            // StoatOS libc headers that they forward to.
            args.extend([
                "-stdlib=libc++".to_string(),
                "-nostdinc++".to_string(),
                "-isystem".to_string(),
                quote_driver_arg(&cxx_site)?,
                "-isystem".to_string(),
                quote_driver_arg(&libcxx_include)?,
                "-isystem".to_string(),
                quote_driver_arg(&libcxxabi_include)?,
                "-isystem".to_string(),
                quote_driver_arg(&libunwind_include)?,
            ]);
        }
        args.extend([
            "-isystem".to_string(),
            quote_driver_arg(&resource_include)?,
            "-isystem".to_string(),
            quote_driver_arg(&libc_include)?,
        ]);
        Ok(args)
    };
    let cc_text = if cfg!(windows) {
        format!("@echo off\r\n{} %*\r\n", base(false)?.join(" "))
    } else {
        format!("#!/bin/sh\nexec {} \"$@\"\n", base(false)?.join(" "))
    };
    let cxx_text = if cfg!(windows) {
        format!("@echo off\r\n{} %*\r\n", base(true)?.join(" "))
    } else {
        format!("#!/bin/sh\nexec {} \"$@\"\n", base(true)?.join(" "))
    };
    util::reset_file(&cc, "C compiler wrapper")?;
    util::reset_file(&cxx, "C++ compiler wrapper")?;
    std::fs::write(&cc, cc_text)?;
    std::fs::write(&cxx, cxx_text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in [&cc, &cxx] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok((cc, cxx))
}

fn quote_driver_arg(path: &Path) -> Result<String> {
    let text = path.to_str().ok_or_else(|| format!("compiler path is not valid UTF-8: {}", path.display()))?;
    if text.contains('"') || text.contains('\n') || text.contains('\r') || (cfg!(windows) && text.contains('%')) {
        return err(format!("compiler path contains a wrapper delimiter: {}", path.display()));
    }
    if cfg!(windows) {
        Ok(format!("\"{text}\""))
    } else {
        // Single quotes are literal in POSIX sh; close, escape, and reopen for
        // an embedded quote so a checkout path cannot expand a variable.
        Ok(format!("'{}'", text.replace('\'', "'\\''")))
    }
}

pub fn output_dir() -> PathBuf {
    util::build_dir().join("c")
}

fn libc_dir() -> PathBuf {
    util::repo_root().join("userland/libc")
}

/// musl 1.2.5's double and float math library, vendored (docs/LIBM.md).
fn libm_dir() -> PathBuf {
    util::repo_root().join("userland/libm")
}

fn modified(path: &Path) -> SystemTime {
    std::fs::metadata(path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH)
}

/// Every file below `dir` with one of `extensions`.
fn files_with_extension(dir: &Path, extensions: &[&str]) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_with_extension(&path, extensions)?);
        } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| extensions.contains(&e)) {
            found.push(path);
        }
    }
    Ok(found)
}

/// The newest modification time among the library's sources and headers, so
/// that changing any header rebuilds everything that might include it.
fn newest_input(extra: &[PathBuf]) -> Result<SystemTime> {
    let mut newest = modified(&util::repo_root().join("userland/linker.ld"));
    // The compiler flags live in this file: changing them must rebuild everything.
    newest = newest.max(modified(&util::repo_root().join("xtask/src/cbuild.rs")));
    let libm = files_with_extension(&libm_dir(), &["h", "c"])?;
    for path in files_with_extension(&libc_dir(), &["h", "c", "S"])?.iter().chain(&libm).chain(extra) {
        newest = newest.max(modified(path));
    }
    Ok(newest)
}

pub struct Compile<'a> {
    pub source: &'a Path,
    pub object: &'a Path,
    pub include_dirs: &'a [PathBuf],
    pub defines: &'a [String],
    pub strict: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flavor {
    /// Absolute code at a fixed address (ordinary executables and the
    /// interpreter).
    Static,
    /// Position-independent code for a shared object: general-dynamic TLS
    /// (resolved by `__tls_get_addr` in the dynamic linker) and PIC.
    Shared,
    /// Position-independent code for a PIE executable: PIC, but local-exec TLS,
    /// because the kernel still owns the process's one static TLS block.
    Pie,
}

pub fn compile(toolchain: &Toolchain, job: &Compile<'_>) -> Result<()> {
    compile_with(toolchain, job, Flavor::Static)
}

/// Compiles one object with additional command-line flags. Ports use this for
/// build-time selections (`-fcommon`, a compat header) without editing the
/// upstream source.
pub fn compile_with_flags(toolchain: &Toolchain, job: &Compile<'_>, extra: &[String]) -> Result<()> {
    compile_flags(toolchain, job, Flavor::Static, true, extra)
}

/// Compiles one object for the in-OS SDK: absolute code in the classic section
/// layout (no `-ffunction-sections`/`-fdata-sections`), because the compiler
/// that consumes these objects inside StoatOS is not this repository's linker.
pub fn compile_guest(toolchain: &Toolchain, job: &Compile<'_>) -> Result<()> {
    compile_flags(toolchain, job, Flavor::Static, false, &[])
}

/// Compiles position-independent code for a shared object.
pub fn compile_shared(toolchain: &Toolchain, job: &Compile<'_>) -> Result<()> {
    compile_with(toolchain, job, Flavor::Shared)
}

/// Compiles position-independent code for a PIE executable.
pub fn compile_pie(toolchain: &Toolchain, job: &Compile<'_>) -> Result<()> {
    compile_with(toolchain, job, Flavor::Pie)
}

fn compile_with(toolchain: &Toolchain, job: &Compile<'_>, flavor: Flavor) -> Result<()> {
    compile_flags(toolchain, job, flavor, true, &[])
}

fn compile_flags(toolchain: &Toolchain, job: &Compile<'_>, flavor: Flavor, sections: bool, extra: &[String]) -> Result<()> {
    let keep = |flag: &&&str| sections || !matches!(**flag, "-ffunction-sections" | "-fdata-sections");
    if let Some(parent) = job.object.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut cmd = Command::new(&toolchain.clang);
    cmd.arg(format!("-ffile-prefix-map={}=/usr/src/stoatos", util::repo_root().display()));
    match flavor {
        Flavor::Shared => {
            cmd.args(COMMON_FLAGS.iter().filter(|f| !matches!(**f, "-fno-pic" | "-fno-pie" | "-ftls-model=local-exec")).filter(keep));
            cmd.args(["-fPIC", "-ftls-model=global-dynamic", "-fvisibility=default"]);
        }
        Flavor::Pie => {
            cmd.args(COMMON_FLAGS.iter().filter(|f| !matches!(**f, "-fno-pic" | "-fno-pie")).filter(keep));
            cmd.arg("-fPIE");
        }
        Flavor::Static => {
            cmd.args(COMMON_FLAGS.iter().filter(keep));
        }
    }
    let extension = job.source.extension().and_then(|e| e.to_str()).unwrap_or("");
    if job.defines.iter().any(|define| define == "__thread=") {
        // Shadowing the storage-class keyword is deliberate for the interpreter,
        // whose C library must not compete with the executable's static TLS
        // block for %fs. Clang's pedantic keyword-macro warning is expected.
        cmd.args(["-Wno-keyword-macro"]);
    }
    // HarfBuzz and other third-party sources use the conventional `.cc`
    // extension; the repository's own C++ files use `.cpp`.
    let cxx = extension == "cpp" || extension == "cc";
    if cxx {
        // The real libc++ headers, configured for StoatOS by `write_cxx_site`.
        // Exceptions and RTTI are part of the C++ ABI Firefox's own C++ code
        // needs, so they are on for both the runtime and user programs.
        cmd.args(["-std=c++20", "-fexceptions", "-frtti", "-funwind-tables", "-nostdinc++"]);
        if job.strict {
            cmd.args(["-Wall", "-Wextra", "-Werror"]);
        }
        cmd.arg("-isystem").arg(cxx_site_dir()).arg("-isystem").arg(libcxx_root().join("libcxx/include"));
        cmd.arg("-I").arg(libcxx_root().join("libunwind/include"));
        cmd.arg("-I").arg(libcxx_root().join("libunwind/src"));
        cmd.arg("-I").arg(libcxx_root().join("libcxxabi/include"));
        if job.source.starts_with(libcxx_root().join("libcxx")) {
            // Building libc++ itself.
            // libc++ is built against libc++abi in this archive: its exception
            // and new-handler implementations must defer to libc++abi rather
            // than define a second copy of std::terminate.
            cmd.args(["-D_LIBCPP_BUILDING_LIBRARY", "-DLIBCXX_BUILDING_LIBCXXABI", "-D_POSIX_TIMERS=200809L", "-Wno-#warnings"]);
            cmd.arg("-I").arg(libcxx_root().join("libcxx/src"));
        }
        if job.source.starts_with(libcxx_root().join("libcxxabi")) {
            // libc++ 22 hides the C++17-removed unexpected_handler behind
            // _LIBCPP_BUILDING_LIBRARY; libc++abi's exception header still
            // records it for ABI layout compatibility, exactly as upstream's
            // CMake build arranges.
            cmd.args(["-D_LIBCXXABI_BUILDING_LIBRARY", "-D_LIBCPP_BUILDING_LIBRARY", "-D_LIBUNWIND_USE_DLADDR=0", "-Wno-#warnings"]);
            cmd.arg("-I").arg(libcxx_root().join("libcxx/src"));
        }
        if job.source.starts_with(libcxx_root().join("libunwind")) {
            cmd.args(["-D_LIBUNWIND_USE_DLADDR=0", "-Wno-#warnings"]);
        }
    } else if extension == "S" {
        // Assembly (libunwind's register save/restore). Freestanding flags
        // apply, but there is no section-based dead-code splitting to worry
        // about and -fno-pic is already in COMMON_FLAGS.
    } else if extension == "c" && job.source.starts_with(libcxx_root().join("libunwind")) {
        // libunwind's C sources (UnwindLevel1.c in particular) must carry
        // unwind tables of their own: the first frame the unwinder steps over
        // is _Unwind_RaiseException, and without its FDE phase 1 stops at the
        // bottom of the stack before any user personality runs.
        cmd.args(["-funwind-tables"]);
    } else if job.strict {
        cmd.args(STRICT_FLAGS);
    }
    cmd.arg("-isystem").arg(libc_dir().join("include"));
    if job.source.starts_with(libm_dir()) {
        cmd.arg("-w"); // vendored musl: upstream's own warnings are not ours to fix
    }
    for dir in job.include_dirs {
        cmd.arg("-I").arg(dir);
    }
    for define in job.defines {
        cmd.arg(format!("-D{define}"));
    }
    cmd.args(extra);
    cmd.arg("-c").arg(job.source).arg("-o").arg(job.object);
    // Output is captured so that compiles running in parallel cannot interleave
    // their diagnostics; a failure carries the compiler's own text.
    let output = cmd.output().map_err(|e| format!("cannot start {}: {e}", toolchain.clang.display()))?;
    if !output.status.success() {
        return err(format!(
            "{} failed:
{}",
            job.source.display(),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    if !output.stderr.is_empty() {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
    }
    Ok(())
}

pub struct Libc {
    pub crt0: PathBuf,
    pub archive: PathBuf,
    /// The C++ runtime (upstream libc++ plus `userland/cxx`), when the pinned
    /// LLVM sources have been fetched (`cargo xtask fetch-libcxx`).
    pub cxx: Option<PathBuf>,
}

/// Builds `crt0.o` and `libc.a`, rebuilding only what is out of date.
pub fn build_libc(toolchain: &Toolchain) -> Result<Libc> {
    let out = output_dir();
    let objects = out.join("libc-obj");
    std::fs::create_dir_all(&objects)?;
    let archive = out.join("libc.a");
    let crt0 = out.join("crt0.o");
    let mut sources = files_with_extension(&libc_dir().join("src"), &["c", "S"])?;
    let libm_sources = files_with_extension(&libm_dir(), &["c"])?;
    sources.extend(libm_sources.iter().cloned());
    let newest = newest_input(&[])?;
    let stale = |object: &Path| modified(object) < newest;

    let mut object_paths = Vec::new();
    let mut jobs: Vec<(PathBuf, PathBuf)> = Vec::new();
    for source in &sources {
        let mut stem = source.file_name().and_then(|n| n.to_str()).ok_or("non-UTF-8 source name")?.to_string();
        if source.starts_with(libm_dir()) {
            stem = format!("libm-{stem}"); // keep musl's file names from colliding with libc's
        }
        if stem == "crt0.S" {
            if stale(&crt0) {
                jobs.push((source.clone(), crt0.clone()));
            }
            continue;
        }
        let object = objects.join(format!("{stem}.o"));
        if stale(&object) || !archive.is_file() {
            jobs.push((source.clone(), object.clone()));
        }
        object_paths.push(object);
    }
    let include_dirs = [libc_dir().join("src")];
    let libm_include = [libm_dir().join("compat"), libm_dir()];
    // musl's headers expect these from its internal libc.h; third-party code is
    // built without this repository's strict warnings.
    let libm_defines = vec!["hidden=__attribute__((__visibility__(\"hidden\")))".to_string()];
    let failures: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .iter()
            .map(|(source, object)| {
                let include_dirs = &include_dirs;
                let (libm_include, libm_defines) = (&libm_include, &libm_defines);
                scope.spawn(move || {
                    let job = if source.starts_with(libm_dir()) {
                        Compile { source, object, include_dirs: libm_include, defines: libm_defines, strict: false }
                    } else {
                        Compile { source, object, include_dirs, defines: &[], strict: true }
                    };
                    compile(toolchain, &job).map_err(|e| e.to_string())
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().expect("compile thread").err()).collect()
    });
    if !failures.is_empty() {
        return err(failures.join("\n"));
    }
    // Rebuild the archive even when no object changed. `ar rcs` replaces
    // members but never removes a member whose source was deleted; recreating
    // the archive from the current object list prevents a stale object from
    // surviving a source deletion.
    let _ = std::fs::remove_file(&archive);
    let mut cmd = Command::new(&toolchain.ar);
    cmd.arg("rcs").arg(&archive).args(&object_paths);
    util::run(&mut cmd)?;
    println!("libc: rebuilt {} object(s) into {}", jobs.len(), archive.display());
    let cxx = build_cxx_runtime(toolchain, newest)?;
    Ok(Libc { crt0, archive, cxx })
}

/// The C library archive installed into StoatOS for the in-OS compiler.
///
/// It is built from the same sources as `libc.a` (libc plus the vendored musl
/// math library) but with two SDK-specific choices:
///
/// * `__thread` is defined away. TinyCC 0.9.27 has no static-TLS relocation
///   support, so a thread-local `errno` would make every libc object
///   unlinkable. Single-threaded programs behave identically; the limitation
///   (process-global `errno`, no supported pthreads in compiler output) is
///   documented in `userland/ports/tcc/README.md`.
/// * objects use whole-file `.text`/`.data` sections, the classic layout a
///   small compiler and linker expects, instead of `-ffunction-sections`.
pub fn build_sdk_libc(toolchain: &Toolchain) -> Result<PathBuf> {
    let out = output_dir().join("sdk");
    let objects = out.join("libc-obj");
    std::fs::create_dir_all(&objects)?;
    let archive = out.join("libc.a");
    let mut sources = files_with_extension(&libc_dir().join("src"), &["c", "S"])?;
    sources.retain(|path| path.file_name().and_then(|name| name.to_str()) != Some("crt0.S"));
    sources.extend(files_with_extension(&libm_dir(), &["c"])?);
    let defines = vec!["__thread=".to_string()];
    let include_dirs = [libc_dir().join("src")];
    let libm_include = [libm_dir().join("compat"), libm_dir()];
    let libm_defines = vec![defines[0].clone(), "hidden=__attribute__((__visibility__(\"hidden\")))".to_string()];
    let mut object_paths = Vec::new();
    let mut jobs = Vec::new();
    for source in &sources {
        let mut stem = source.file_name().and_then(|name| name.to_str()).ok_or("non-UTF-8 source name")?.to_string();
        let from_libm = source.starts_with(libm_dir());
        if from_libm {
            stem = format!("libm-{stem}");
        }
        let object = objects.join(format!("{stem}.o"));
        object_paths.push(object.clone());
        jobs.push((source.clone(), object, from_libm));
    }
    let failures: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .iter()
            .map(|(source, object, from_libm)| {
                let (include_dirs, libm_include, libm_defines, defines) = (&include_dirs, &libm_include, &libm_defines, &defines);
                scope.spawn(move || {
                    let job = if *from_libm {
                        Compile { source, object, include_dirs: libm_include, defines: libm_defines, strict: false }
                    } else {
                        Compile { source, object, include_dirs, defines, strict: true }
                    };
                    compile_guest(toolchain, &job).map_err(|e| e.to_string())
                })
            })
            .collect();
        handles.into_iter().filter_map(|handle| handle.join().expect("compile thread").err()).collect()
    });
    if !failures.is_empty() {
        return err(failures.join("\n"));
    }
    let _ = std::fs::remove_file(&archive);
    let mut cmd = Command::new(&toolchain.ar);
    cmd.arg("rcs").arg(&archive).args(&object_paths);
    util::run(&mut cmd)?;
    Ok(archive)
}

/// The LLVM revision whose libc++ sources are used. It is the commit of the clang
/// this repository is built with (22.1.8), so headers and compiler agree.
pub const LLVM_TAG: &str = "llvmorg-22.1.8";
pub const LLVM_COMMIT: &str = "ca7933e47d3a3451d81e72ac174dcb5aa28b59d1";

pub fn libcxx_root() -> PathBuf {
    util::build_dir().join("ext/llvm-runtimes")
}

pub fn cxx_site_dir() -> PathBuf {
    output_dir().join("cxx-site")
}

/// Upstream libc++ sources compiled into `libcxx.a`. Localization uses the
/// C-locale bindings in `userland/libc/src/locale.c`; files and randomness
/// remain disabled.
const LIBCXX_SOURCES: &[&str] = &[
    "algorithm",
    "bind",
    "call_once",
    "chrono",
    "condition_variable",
    "condition_variable_destructor",
    "error_category",
    "future",
    "exception",
    "functional",
    "hash",
    "ios",
    "ios.instantiations",
    "iostream",
    "locale",
    "memory",
    "mutex",
    "mutex_destructor",
    "new",
    "new_handler",
    "new_helpers",
    "ostream",
    "stdexcept",
    "string",
    "system_error",
    "thread",
    "typeinfo",
    "vector",
    "verbose_abort",
];

/// libc++abi: the Itanium C++ ABI runtime (exception objects, personality,
/// guards, dynamic_cast). `cxa_guard.cpp`, `cxa_virtual.cpp` and the
/// `stdlib_*` files are deliberately absent: `userland/cxx/cxxrt.cpp` and
/// libc++ already provide those symbols, and including both copies would make
/// the archive ambiguous. `cxa_demangle` is not needed to run a program.
const LIBCXXABI_SOURCES: &[&str] = &[
    "abort_message",
    "cxa_aux_runtime",
    "cxa_default_handlers",
    "cxa_exception",
    "cxa_exception_storage",
    "cxa_handlers",
    "cxa_personality",
    "cxa_thread_atexit",
    "cxa_demangle",
    "cxa_vector",
    "fallback_malloc",
    "private_typeinfo",
    // The Itanium C++ class definitions libc++ defers to when built against
    // libc++abi: std::exception/bad_alloc, std::type_info, and the
    // std::logic_error/runtime_error destructors and what().
    "stdlib_exception",
    "stdlib_stdexcept",
    "stdlib_typeinfo",
];

/// LLVM libunwind's x86-64 DWARF unwinder, used by libc++abi's personality
/// routine. `Unwind-EHABI.cpp` and `Unwind-seh.cpp` are ARM/Windows only.
const LIBUNWIND_CXX_SOURCES: &[&str] = &["libunwind"];
const LIBUNWIND_C_SOURCES: &[&str] = &["UnwindLevel1", "UnwindLevel1-gcc-ext", "Unwind-sjlj", "Unwind-wasm"];
const LIBUNWIND_ASM_SOURCES: &[&str] = &["UnwindRegistersRestore", "UnwindRegistersSave"];

/// `cargo xtask fetch-libcxx`: sparse, shallow checkout of the pinned LLVM tag
/// (libc++, libc++abi and libunwind sources only, about 50 MiB).
pub fn fetch_libcxx() -> Result<()> {
    let root = libcxx_root();
    if root.join("libcxx/include/vector").is_file() {
        println!("libc++ sources already present: {}", root.display());
        return verify_libcxx_revision();
    }
    std::fs::create_dir_all(root.parent().ok_or("no parent")?)?;
    let mut clone = Command::new("git");
    clone.args([
        "clone",
        "--depth",
        "1",
        "--filter=blob:none",
        "--sparse",
        "--branch",
        LLVM_TAG,
        "https://github.com/llvm/llvm-project.git",
    ]);
    clone.arg(&root);
    util::run(&mut clone)?;
    let mut sparse = Command::new("git");
    sparse.current_dir(&root).args([
        "sparse-checkout",
        "set",
        "libcxx/include",
        "libcxx/src",
        "libcxx/vendor",
        "libcxxabi/include",
        "libcxxabi/src",
        "libunwind/include",
        "libunwind/src",
    ]);
    util::run(&mut sparse)?;
    verify_libcxx_revision()
}

fn verify_libcxx_revision() -> Result<()> {
    let output = Command::new("git").current_dir(libcxx_root()).args(["rev-parse", "HEAD"]).output()?;
    let head = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if head != LLVM_COMMIT {
        return err(format!("libc++ checkout is at {head}, expected {LLVM_COMMIT} ({LLVM_TAG})"));
    }
    Ok(())
}

/// Writes the `__config_site` and `__assertion_handler` headers that libc++ expects
/// its build system to generate. Features that need an OS facility StoatOS lacks
/// (locales, wide characters, a file-system API, random devices, time zones) are off.
fn write_cxx_site() -> Result<()> {
    let dir = cxx_site_dir();
    std::fs::create_dir_all(&dir)?;
    let site = "// Generated by cargo xtask (cbuild.rs): libc++ configuration for StoatOS.\n\
#ifndef _LIBCPP___CONFIG_SITE\n#define _LIBCPP___CONFIG_SITE\n\
#define _LIBCPP_ABI_VERSION 1\n#define _LIBCPP_ABI_NAMESPACE __1\n\
#define _LIBCPP_ABI_FORCE_ITANIUM 0\n#define _LIBCPP_ABI_FORCE_MICROSOFT 0\n\
#define _LIBCPP_HAS_THREADS 1\n#define _LIBCPP_HAS_MONOTONIC_CLOCK 1\n#define _LIBCPP_HAS_TERMINAL 0\n\
#define _LIBCPP_HAS_MUSL_LIBC 0\n#define _LIBCPP_HAS_THREAD_API_PTHREAD 1\n#define _LIBCPP_HAS_THREAD_API_EXTERNAL 0\n\
#define _LIBCPP_HAS_THREAD_API_WIN32 0\n#define _LIBCPP_HAS_THREAD_API_C11 0\n\
#define _LIBCPP_DISABLE_VISIBILITY_ANNOTATIONS\n#define _LIBCPP_HAS_VENDOR_AVAILABILITY_ANNOTATIONS 0\n\
#define _LIBCPP_HAS_FILESYSTEM 0\n#define _LIBCPP_HAS_RANDOM_DEVICE 0\n#define _LIBCPP_HAS_LOCALIZATION 1\n\
#define _LIBCPP_HAS_UNICODE 1\n#define _LIBCPP_HAS_WIDE_CHARACTERS 1\n#define _LIBCPP_PROVIDES_DEFAULT_RUNE_TABLE\n#define _LIBCPP_HAS_TIME_ZONE_DATABASE 0\n\
#define _LIBCPP_INSTRUMENTED_WITH_ASAN 0\n#define _LIBCPP_PSTL_BACKEND_SERIAL\n\
#define _LIBCPP_HARDENING_MODE_DEFAULT _LIBCPP_HARDENING_MODE_FAST\n\
#define _LIBCPP_ASSERTION_SEMANTIC_DEFAULT _LIBCPP_ASSERTION_SEMANTIC_ENFORCE\n\
#define _LIBCPP_LIBC_PICOLIBC 0\n#define _LIBCPP_LIBC_NEWLIB 0\n#endif\n";
    let write_if_changed = |path: PathBuf, text: &[u8]| -> Result<()> {
        if std::fs::read(&path).ok().as_deref() != Some(text) {
            std::fs::write(&path, text)?;
        }
        Ok(())
    };
    write_if_changed(dir.join("__config_site"), site.as_bytes())?;
    let handler = std::fs::read(libcxx_root().join("libcxx/vendor/llvm/default_assertion_handler.in"))?;
    write_if_changed(dir.join("__assertion_handler"), &handler)?;
    Ok(())
}

/// Builds the SQLite amalgamation and the `rt-sqlite` guest test against it.
/// The amalgamation is fetched into `build/ext/sqlite` (see docs/RUNTIME_PHASE2.md);
/// a missing source tree is an explicit error, never a silently skipped check.
pub fn build_sqlite(toolchain: &Toolchain, libc: &Libc) -> Result<(String, PathBuf)> {
    let source = util::repo_root().join("build/ext/sqlite/sqlite-amalgamation-3460100/sqlite3.c");
    if !source.is_file() {
        return err(format!("SQLite amalgamation missing at {}; fetch sqlite-amalgamation-3460100.zip", source.display()));
    }
    let obj_dir = output_dir().join("sqlite");
    std::fs::create_dir_all(&obj_dir)?;
    let sqlite_object = obj_dir.join("sqlite3.o");
    if !sqlite_object.is_file() {
        compile(
            toolchain,
            &Compile {
                source: &source,
                object: &sqlite_object,
                include_dirs: &[source.parent().unwrap().to_path_buf()],
                defines: &[
                    "SQLITE_OS_UNIX=1".to_string(),
                    "SQLITE_THREADSAFE=1".to_string(),
                    "SQLITE_OMIT_LOAD_EXTENSION=1".to_string(),
                    "SQLITE_OMIT_WAL=1".to_string(),
                    "SQLITE_DEFAULT_MEMSTATUS=0".to_string(),
                ],
                strict: false,
            },
        )?;
    }
    let program = util::repo_root().join("userland/programs/rt-sqlite.c");
    let object = obj_dir.join("rt-sqlite.o");
    compile(
        toolchain,
        &Compile {
            source: &program,
            object: &object,
            include_dirs: &[source.parent().unwrap().to_path_buf(), util::repo_root().join("userland/rt")],
            defines: &[],
            strict: true,
        },
    )?;
    let elf = link(toolchain, libc, &LinkSpec { name: "rt-sqlite", objects: &[object, sqlite_object], stack_kib: 512 })?;
    Ok(("c-rt-sqlite".to_string(), elf))
}

/// Builds the Rust `std` acceptance binary against StoatOS libc.
///
/// The target spec selects std's Linux PAL (`os = linux`); the Linux-ABI
/// compatibility layer (`userland/rust/linux_shim.c`) supplies the small set of
/// libc entry points and structures that PAL expects but StoatOS names or
/// layouts differently. The binary is linked with the StoatOS `crt0.o`, libc,
/// libc++ and the separately compiled C FFI object.
pub fn build_rust_std(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let root = util::repo_root();
    let rust_dir = root.join("userland/rust");
    let project = rust_dir.join("rt-rust");
    let object_dir = output_dir().join("rust");
    std::fs::create_dir_all(&object_dir)?;

    let shim = object_dir.join("linux_shim.o");
    compile(toolchain, &Compile { source: &rust_dir.join("linux_shim.c"), object: &shim, include_dirs: &[], defines: &[], strict: false })?;
    let ffi = object_dir.join("rustffi.o");
    compile(toolchain, &Compile { source: &rust_dir.join("rustffi.c"), object: &ffi, include_dirs: &[], defines: &[], strict: false })?;

    // Rust's Linux target description asks for -lgcc_s/-lpthread/-lm/-ldl/-lc;
    // those implementations all live in StoatOS libc, so the names only need
    // empty archives in the search path.
    let stubs = object_dir.join("stublibs");
    std::fs::create_dir_all(&stubs)?;
    for name in ["gcc_s", "util", "rt", "pthread", "m", "dl", "c"] {
        let archive = stubs.join(format!("lib{name}.a"));
        if !archive.is_file() {
            let mut cmd = Command::new(&toolchain.ar);
            cmd.arg("rcs").arg(&archive);
            util::run(&mut cmd)?;
        }
    }

    let target = rust_dir.join("x86_64-unknown-stoatos-std.json");
    // libc.a and the FFI objects are link inputs Cargo does not track. Remove
    // this package's old artifacts so a rebuilt libc (for example the ioctl and
    // pthread guard-size fixes) is actually linked into the test binary.
    let mut clean = Command::new("cargo");
    clean.current_dir(&project).args(["clean", "-p", "rt-rust"]);
    let _ = clean.status();
    // A stale hardlinked artifact can survive Cargo's package clean. Remove the
    // test binary and its dependency artifact explicitly so Cargo really relinks
    // against the freshly built StoatOS libc.
    for dir in [project.join("target/x86_64-unknown-stoatos-std/release"), project.join("target/x86_64-unknown-stoatos-std/release/deps")] {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name == "rt-rust" || name.starts_with("rt_rust-") {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }
    let cxx = libc.cxx.as_ref().ok_or("the C++ runtime (libcxx.a) is required by Rust std")?;
    let link_args = [libc.crt0.clone(), shim, cxx.clone(), libc.archive.clone(), ffi];
    let mut rustflags = format!("-L native={}", stubs.display());
    for arg in link_args {
        rustflags.push_str(&format!(" -C link-arg={}", arg.display()));
    }
    let mut cmd = Command::new("cargo");
    cmd.current_dir(&project)
        .env("RUSTC_BOOTSTRAP", "1")
        .env("RUSTFLAGS", rustflags)
        .args(["build", "--release", "-Z", "build-std=std,panic_abort", "-Zjson-target-spec", "--target"])
        .arg(&target);
    util::run(&mut cmd)?;

    let binary = project.join("target/x86_64-unknown-stoatos-std/release/rt-rust");
    let mut image = std::fs::read(&binary)?;
    // The StoatOS ELF contract requires the System V OS/ABI byte; rustc's Linux
    // target emits GNU/Linux (3).
    if image.get(7) != Some(&0) {
        image[7] = 0;
        std::fs::write(&binary, &image)?;
    }
    Ok(binary)
}

/// Builds `libcxx.a` when the pinned LLVM sources are present, else `None`.
fn build_cxx_runtime(toolchain: &Toolchain, libc_newest: SystemTime) -> Result<Option<PathBuf>> {
    if !libcxx_root().join("libcxx/src/vector.cpp").is_file() {
        return Ok(None);
    }
    write_cxx_site()?;
    let out = output_dir();
    let objects = out.join("cxx-obj");
    std::fs::create_dir_all(&objects)?;
    let archive = out.join("libcxx.a");
    let own = util::repo_root().join("userland/cxx");
    let mut sources: Vec<PathBuf> = LIBCXX_SOURCES.iter().map(|name| libcxx_root().join(format!("libcxx/src/{name}.cpp"))).collect();
    sources.extend(LIBCXXABI_SOURCES.iter().map(|name| libcxx_root().join(format!("libcxxabi/src/{name}.cpp"))));
    sources.extend(LIBUNWIND_CXX_SOURCES.iter().map(|name| libcxx_root().join(format!("libunwind/src/{name}.cpp"))));
    sources.extend(LIBUNWIND_C_SOURCES.iter().map(|name| libcxx_root().join(format!("libunwind/src/{name}.c"))));
    sources.extend(LIBUNWIND_ASM_SOURCES.iter().map(|name| libcxx_root().join(format!("libunwind/src/{name}.S"))));
    // cxxrt.cpp is part of libcxx.a; standalone_atexit.cpp belongs only to the
    // stock libc++.a archive, so it must not also land in the normal archive.
    sources.extend(
        files_with_extension(&own, &["cpp"])?
            .into_iter()
            .filter(|path| path.file_name().and_then(|name| name.to_str()) != Some("standalone_atexit.cpp")),
    );
    let newest = sources.iter().chain(files_with_extension(&own, &["cpp", "h"])?.iter()).fold(libc_newest, |acc, p| acc.max(modified(p)));
    let runtime_includes = vec![
        libcxx_root().join("libunwind/include"),
        libcxx_root().join("libunwind/src"),
        libcxx_root().join("libcxxabi/include"),
        libcxx_root().join("libcxx/src"),
    ];
    let mut object_paths = Vec::new();
    let mut jobs = Vec::new();
    for source in &sources {
        let stem = source.file_stem().and_then(|n| n.to_str()).ok_or("non-UTF-8 source name")?;
        let object = objects.join(format!("{stem}.o"));
        if modified(&object) < newest || !archive.is_file() {
            jobs.push((source.clone(), object.clone()));
        }
        object_paths.push(object);
    }
    let includes = &runtime_includes;
    let root = libcxx_root();
    let root = &root;
    let failures: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .iter()
            .map(|(source, object)| {
                scope.spawn(move || {
                    let strict = !source.starts_with(root);
                    compile(toolchain, &Compile { source, object, include_dirs: includes, defines: &[], strict }).map_err(|e| e.to_string())
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().expect("compile thread").err()).collect()
    });
    if !failures.is_empty() {
        return err(failures.join("\n"));
    }
    // As with libc, recreate both archives from their current member lists.
    let _ = std::fs::remove_file(&archive);
    let mut cmd = Command::new(&toolchain.ar);
    cmd.arg("rcs").arg(&archive).args(&object_paths);
    util::run(&mut cmd)?;
    println!("libcxx: rebuilt {} object(s) into {}", jobs.len(), archive.display());
    // A stock C++ archive without StoatOS's cxxrt.cpp compatibility shim. The
    // SpiderMonkey shell supplies its own __cxa_pure_virtual and mozalloc abort;
    // linking cxxrt.o as well would be a duplicate definition. libcxx.a keeps
    // cxxrt for the normal StoatOS C++ link rule. cxxrt normally supplies the
    // guard and atexit ABI, so the standalone archive compiles libc++abi's own
    // objects for those symbols.
    let standalone = out.join("libc++.a");
    let mut standalone_extra = Vec::new();
    for (name, source) in
        [("cxa_guard", libcxx_root().join("libcxxabi/src/cxa_guard.cpp")), ("standalone_atexit", own.join("standalone_atexit.cpp"))]
    {
        let object = objects.join(format!("{name}.o"));
        if modified(&object) < newest || !standalone.is_file() {
            compile(toolchain, &Compile { source: &source, object: &object, include_dirs: includes, defines: &[], strict: false })?;
        }
        standalone_extra.push(object);
    }
    let mut cxx_only: Vec<PathBuf> =
        object_paths.iter().filter(|path| path.file_stem().and_then(|stem| stem.to_str()) != Some("cxxrt")).cloned().collect();
    cxx_only.extend(standalone_extra);
    let _ = std::fs::remove_file(&standalone);
    let mut cmd = Command::new(&toolchain.ar);
    cmd.arg("rcs").arg(&standalone).args(&cxx_only);
    util::run(&mut cmd)?;
    println!("libc++: rebuilt stock archive without cxxrt into {}", standalone.display());
    Ok(Some(archive))
}

/// Compiles a C++ source that uses no C++ runtime at all (ICU's trie reader is
/// such a file: C-style code in a .cpp). Linking libc++ and the unwinder into a
/// text library for one trie accessor would add hundreds of kilobytes, so this
/// flavor keeps exceptions and RTTI off and does not put libc++ on the include
/// path.
pub fn compile_bare_cxx(toolchain: &Toolchain, job: &Compile<'_>) -> Result<()> {
    if let Some(parent) = job.object.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut cmd = Command::new(&toolchain.clang);
    cmd.arg(format!("-ffile-prefix-map={}=/usr/src/stoatos", util::repo_root().display()));
    cmd.args(COMMON_FLAGS);
    cmd.args(["-std=gnu++14", "-fno-exceptions", "-fno-rtti"]);
    cmd.arg("-isystem").arg(libc_dir().join("include"));
    for dir in job.include_dirs {
        cmd.arg("-I").arg(dir);
    }
    for define in job.defines {
        cmd.arg(format!("-D{define}"));
    }
    cmd.arg("-c").arg(job.source).arg("-o").arg(job.object);
    let output = cmd.output().map_err(|e| format!("cannot start {}: {e}", toolchain.clang.display()))?;
    if !output.status.success() {
        return err(format!("{} failed:\n{}", job.source.display(), String::from_utf8_lossy(&output.stderr)));
    }
    Ok(())
}

pub struct LinkSpec<'a> {
    pub name: &'a str,
    pub objects: &'a [PathBuf],
    pub stack_kib: u64,
}

/// Links a static ELF and verifies it, returning its path.
pub fn link(toolchain: &Toolchain, libc: &Libc, spec: &LinkSpec<'_>) -> Result<PathBuf> {
    link_inner(toolchain, libc, spec, true)
}

/// Links a static ELF with its `.symtab` intact. Only debugging acceptance
/// images use this: product executables stay stripped, while a target that a
/// guest debugger must name by function keeps the symbols TinyCC emits.
pub fn link_unstripped(toolchain: &Toolchain, libc: &Libc, spec: &LinkSpec<'_>) -> Result<PathBuf> {
    link_inner(toolchain, libc, spec, false)
}

fn link_inner(toolchain: &Toolchain, libc: &Libc, spec: &LinkSpec<'_>, strip: bool) -> Result<PathBuf> {
    let output = output_dir().join("bin").join(format!("{}.elf", spec.name));
    std::fs::create_dir_all(output.parent().expect("output directory"))?;
    let mut cmd = Command::new(&toolchain.lld);
    // lld's default layout puts the ELF header and program header table in
    // the first LOAD segment, which is what lets dl_iterate_phdr report the
    // executable's own PT_GNU_EH_FRAME to the C++ unwinder. A custom script
    // with the headers outside every segment silently broke exceptions.
    cmd.args(["--image-base=0x400000", "-e", "_start"])
        .args(["-z", "max-page-size=4096", "-z", "separate-code", "-z", "relro", "-z", "now", "--no-dynamic-linker", "--build-id=none"])
        .args(["--gc-sections", "-static", "--eh-frame-hdr"])
        // The default lld layout can leave a writable LOAD starting inside the
        // RELRO page (`.relro_padding` makes it non-page-aligned), which the
        // kernel correctly refuses. The static linker script keeps every LOAD
        // page aligned and gives `.data.rel.ro`/`.got` their own pages.
        .arg("-T")
        .arg(util::repo_root().join("userland/linker.ld"))
        .arg("-z")
        .arg(format!("stack-size={}", spec.stack_kib * 1024));
    if strip {
        cmd.arg("-s");
    }
    cmd.arg("-o").arg(&output).arg(&libc.crt0).args(spec.objects);
    if let Some(cxx) = &libc.cxx {
        cmd.arg(cxx);
    }
    cmd.arg(&libc.archive);
    util::run(&mut cmd)?;
    verify_executable(&output)?;
    Ok(output)
}

/// Checks an ELF against the kernel loader's contract (docs/ABI.md) so a bad
/// link fails here with a reason instead of at boot with "invalid ELF64".
pub fn verify_executable(path: &Path) -> Result<()> {
    verify_image(path, false, false)
}

/// Directory of the shared objects built for the guest's `/lib`.
pub fn lib_dir() -> PathBuf {
    output_dir().join("lib")
}

/// The stub that makes the linker emit a dynamic section for an executable
/// that has no real shared-library dependency (a `dlopen`-only program). Its
/// soname is one of the builtin names the in-process dynamic linker treats as
/// provided by the executable, so it is never loaded in the guest.
fn builtin_stub(toolchain: &Toolchain) -> Result<PathBuf> {
    let stub = lib_dir().join("libdl.so");
    if stub.is_file() {
        return Ok(stub);
    }
    std::fs::create_dir_all(lib_dir())?;
    let source = lib_dir().join("stub.c");
    std::fs::write(
        &source,
        "int __stoat_dl_stub;
",
    )?;
    let object = lib_dir().join("stub.o");
    compile_shared(toolchain, &Compile { source: &source, object: &object, include_dirs: &[], defines: &[], strict: false })?;
    let mut cmd = Command::new(&toolchain.lld);
    cmd.args(["-shared", "-z", "max-page-size=4096", "--hash-style=sysv", "--build-id=none", "-soname", "libdl.so", "-o"])
        .arg(&stub)
        .arg(&object);
    util::run(&mut cmd)?;
    Ok(stub)
}

/// Links `lib<name>.so` from position-independent objects. `needs` are other
/// shared objects it depends on (recorded as DT_NEEDED by soname).
pub fn link_shared(toolchain: &Toolchain, name: &str, objects: &[PathBuf], needs: &[PathBuf]) -> Result<PathBuf> {
    std::fs::create_dir_all(lib_dir())?;
    let output = lib_dir().join(name);
    let mut cmd = Command::new(&toolchain.lld);
    cmd.args(["-shared", "-z", "max-page-size=4096", "-z", "separate-code", "--hash-style=sysv", "--build-id=none"])
        .args(["-z", "now", "--eh-frame-hdr"])
        .arg("-soname")
        .arg(name)
        .arg("-o")
        .arg(&output)
        .args(objects)
        .args(needs);
    util::run(&mut cmd)?;
    verify_image(&output, true, false)?;
    Ok(output)
}

/// Links a dynamically linked executable: the whole C library is kept and
/// exported through `.dynsym` so shared objects resolve their libc references
/// against the executable. The kernel loads it as an ordinary ET_EXEC image;
/// the in-process dynamic linker (userland/libc/src/dlfcn.c) loads `libs`
/// before `main`.
pub fn link_dynamic(toolchain: &Toolchain, libc: &Libc, spec: &LinkSpec<'_>, libs: &[PathBuf]) -> Result<PathBuf> {
    let stub = builtin_stub(toolchain)?;
    let output = output_dir().join("bin").join(format!("{}.elf", spec.name));
    std::fs::create_dir_all(output.parent().expect("output directory"))?;
    let mut cmd = Command::new(&toolchain.lld);
    // Dynamic executables are bound by the in-process loader, which owns their
    // relocations and RELRO; the kernel does not protect their GOT. Static
    // programs use the page-aligned full-RELRO path below.
    cmd.args(["--image-base=0x400000", "-z", "max-page-size=4096", "-z", "separate-code", "-z", "norelro"])
        .args(["--no-dynamic-linker", "--build-id=none", "--export-dynamic", "--hash-style=sysv", "--allow-shlib-undefined"])
        .args(["-e", "_start", "-s", "--eh-frame-hdr"])
        .arg("-z")
        .arg(format!("stack-size={}", spec.stack_kib * 1024))
        .arg("-o")
        .arg(&output)
        .arg(&libc.crt0)
        .args(spec.objects)
        .arg(&stub)
        .args(libs);
    if let Some(cxx) = &libc.cxx {
        cmd.arg(cxx);
    }
    cmd.arg("--whole-archive").arg(&libc.archive).arg("--no-whole-archive");
    util::run(&mut cmd)?;
    verify_image(&output, true, false)?;
    Ok(output)
}

/// A second C library compiled with `-fPIE`: PIE executables and PT_INTERP
/// dynamic executables cannot use the absolute-code library.
pub struct PieLibc {
    pub crt0: PathBuf,
    pub archive: PathBuf,
}

pub fn build_pie_libc(toolchain: &Toolchain) -> Result<PieLibc> {
    let out = output_dir();
    let objects = out.join("pie-obj");
    std::fs::create_dir_all(&objects)?;
    let archive = out.join("libc-pie.a");
    let crt0 = out.join("crt0-pie.o");
    let mut sources = files_with_extension(&libc_dir().join("src"), &["c", "S"])?;
    sources.extend(files_with_extension(&libm_dir(), &["c"])?);
    let newest = newest_input(&[])?;
    let stale = |path: &Path| modified(path) < newest;
    let mut pending: Vec<(PathBuf, PathBuf, bool)> = Vec::new();
    let mut object_paths = Vec::new();
    for source in &sources {
        let mut stem = source.file_name().and_then(|n| n.to_str()).ok_or("non-UTF-8 source name")?.to_string();
        let from_libm = source.starts_with(libm_dir());
        if from_libm {
            stem = format!("libm-{stem}");
        }
        if stem == "crt0.S" {
            if stale(&crt0) {
                pending.push((source.clone(), crt0.clone(), false));
            }
            continue;
        }
        let object = objects.join(format!("{stem}.o"));
        if stale(&object) || !archive.is_file() {
            pending.push((source.clone(), object.clone(), from_libm));
        }
        object_paths.push(object);
    }
    let libm_include = [libm_dir().join("compat"), libm_dir()];
    let libm_defines = vec!["hidden=__attribute__((__visibility__(\"hidden\")))".to_string()];
    let include_dirs = [libc_dir().join("src")];
    let failures: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = pending
            .iter()
            .map(|(source, object, from_libm)| {
                let (include_dirs, libm_include, libm_defines) = (&include_dirs, &libm_include, &libm_defines);
                scope.spawn(move || {
                    let job = if *from_libm {
                        Compile { source, object, include_dirs: libm_include, defines: libm_defines, strict: false }
                    } else {
                        Compile { source, object, include_dirs, defines: &[], strict: true }
                    };
                    compile_pie(toolchain, &job).map_err(|e| e.to_string())
                })
            })
            .collect();
        handles.into_iter().filter_map(|handle| handle.join().expect("compile thread").err()).collect()
    });
    if !failures.is_empty() {
        return err(failures.join("\n"));
    }
    let _ = std::fs::remove_file(&archive);
    let mut cmd = Command::new(&toolchain.ar);
    cmd.arg("rcs").arg(&archive).args(&object_paths);
    util::run(&mut cmd)?;
    println!("libc-pie: rebuilt {} object(s) into {}", pending.len(), archive.display());
    Ok(PieLibc { crt0, archive })
}

/// Links a static PIE executable: ET_DYN, no interpreter, and only
/// `R_X86_64_RELATIVE` dynamic relocations (the kernel applies them).
pub fn link_pie(toolchain: &Toolchain, pie: &PieLibc, spec: &LinkSpec<'_>) -> Result<PathBuf> {
    let output = output_dir().join("bin").join(format!("{}.elf", spec.name));
    std::fs::create_dir_all(output.parent().expect("output directory"))?;
    let mut cmd = Command::new(&toolchain.lld);
    // PIE images are relocated by the kernel; their RELRO stays loader-owned
    // until a dynamic-aware linker script can keep every LOAD page aligned.
    cmd.args(["-pie", "-z", "max-page-size=4096", "-z", "separate-code", "-z", "norelro"])
        .args(["--no-dynamic-linker", "--build-id=none", "--hash-style=sysv", "-e", "_start", "-s", "--eh-frame-hdr"])
        .args(["--gc-sections", "-u", "__stoat_dl_init_main"])
        .arg("-z")
        .arg(format!("stack-size={}", spec.stack_kib * 1024))
        .arg("-o")
        .arg(&output)
        .arg(&pie.crt0)
        .args(spec.objects)
        .arg("--whole-archive")
        .arg(&pie.archive)
        .arg("--no-whole-archive");
    util::run(&mut cmd)?;
    verify_image(&output, true, false)?;
    Ok(output)
}

/// Links a static PIE that provides its own `_start` and uses no C library.
/// Nobody else can repair its relocations: only the kernel applies them, so a
/// kernel that reads the addend from the destination word fails visibly.
pub fn link_pie_freestanding(toolchain: &Toolchain, spec: &LinkSpec<'_>) -> Result<PathBuf> {
    let output = output_dir().join("bin").join(format!("{}.elf", spec.name));
    std::fs::create_dir_all(output.parent().expect("output directory"))?;
    let mut cmd = Command::new(&toolchain.lld);
    cmd.args(["-pie", "-z", "max-page-size=4096", "-z", "separate-code", "-z", "norelro"])
        .args(["--no-dynamic-linker", "--build-id=none", "--hash-style=sysv", "-e", "_start", "-s", "--eh-frame-hdr"])
        .args(["--gc-sections"])
        .arg("-z")
        .arg(format!("stack-size={}", spec.stack_kib * 1024))
        .arg("-o")
        .arg(&output)
        .args(spec.objects);
    util::run(&mut cmd)?;
    verify_image(&output, true, false)?;
    Ok(output)
}

/// Links an executable that the system interpreter starts: ET_DYN with
/// `PT_INTERP=/lib/ld-stoatos.so`, real `DT_NEEDED` libraries, and the whole C
/// library exported so those libraries resolve their libc references against
/// the executable.
pub fn link_interp_dynamic(toolchain: &Toolchain, pie: &PieLibc, spec: &LinkSpec<'_>, libs: &[PathBuf]) -> Result<PathBuf> {
    let output = output_dir().join("bin").join(format!("{}.elf", spec.name));
    std::fs::create_dir_all(output.parent().expect("output directory"))?;
    let mut cmd = Command::new(&toolchain.lld);
    cmd.args(["-pie", "--dynamic-linker=/lib/ld-stoatos.so", "-z", "max-page-size=4096"])
        .args(["-z", "separate-code", "-z", "norelro", "--build-id=none", "--export-dynamic", "--hash-style=sysv"])
        .args(["-e", "_start", "-s", "--eh-frame-hdr", "--allow-shlib-undefined", "--gc-sections"])
        .args(["-u", "__stoat_dl_init_main"])
        .arg("-z")
        .arg(format!("stack-size={}", spec.stack_kib * 1024))
        .arg("-o")
        .arg(&output)
        .arg(&pie.crt0)
        .args(spec.objects)
        .args(libs)
        .arg("--whole-archive")
        .arg(&pie.archive)
        .arg("--no-whole-archive");
    util::run(&mut cmd)?;
    verify_image(&output, true, true)?;
    Ok(output)
}

/// Builds `/lib/ld-stoatos.so`, the PT_INTERP interpreter.
///
/// It is a static ET_EXEC at 0x40000000 whose C library is compiled with
/// `-D__thread=`: the process has exactly one static TLS block (the kernel's,
/// from the executable's PT_TLS), and the interpreter must not compete for %fs.
/// It keeps the whole loader engine and is linked with `--gc-sections` so only
/// the parts it uses are in the image.
pub fn build_interpreter(toolchain: &Toolchain) -> Result<PathBuf> {
    let root = util::repo_root();
    let out = output_dir();
    let objects = out.join("interp-obj");
    std::fs::create_dir_all(&objects)?;
    let output = out.join("bin").join("ld-stoatos.so.elf");
    let mut sources = files_with_extension(&libc_dir().join("src"), &["c", "S"])?;
    sources.retain(|path| path.file_name().and_then(|name| name.to_str()) != Some("crt0.S"));
    sources.push(root.join("userland/interp/interp.c"));
    sources.push(root.join("userland/interp/ldstart.S"));
    let newest = sources.iter().fold(modified(&root.join("xtask/src/cbuild.rs")), |newest, path| newest.max(modified(path)));
    let mut pending = Vec::new();
    let mut object_paths = Vec::new();
    for source in &sources {
        let stem = source.file_stem().and_then(|name| name.to_str()).ok_or("non-UTF-8 interpreter source")?;
        let object = objects.join(format!("{stem}.o"));
        if modified(&object) < newest || !output.is_file() {
            pending.push((source.clone(), object.clone()));
        }
        object_paths.push(object);
    }
    let defines = ["__thread=".to_string()];
    let include_dirs = [libc_dir().join("src")];
    let failures: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = pending
            .iter()
            .map(|(source, object)| {
                let (include_dirs, defines) = (&include_dirs, &defines);
                scope.spawn(move || {
                    compile(toolchain, &Compile { source, object, include_dirs, defines, strict: true }).map_err(|e| e.to_string())
                })
            })
            .collect();
        handles.into_iter().filter_map(|handle| handle.join().expect("compile thread").err()).collect()
    });
    if !failures.is_empty() {
        return err(failures.join("\n"));
    }
    // Always relink from the current source-derived object list; otherwise a
    // deleted source's old object could remain in the interpreter image.
    let mut cmd = Command::new(&toolchain.lld);
    cmd.args(["--image-base=0x40000000", "-e", "_start", "-z", "max-page-size=4096"])
        .args(["-z", "separate-code", "-z", "norelro", "-z", "stack-size=131072", "--no-dynamic-linker"])
        .args(["--build-id=none", "-s", "--eh-frame-hdr", "--gc-sections"])
        .arg("-o")
        .arg(&output)
        .args(&object_paths);
    util::run(&mut cmd)?;
    verify_interpreter(&output)?;
    Ok(output)
}

fn verify_interpreter(path: &Path) -> Result<()> {
    let data = std::fs::read(path)?;
    let word = |at: usize, len: usize| -> Result<u64> {
        let bytes = data.get(at..at + len).ok_or_else(|| format!("{}: truncated ELF", path.display()))?;
        Ok(bytes.iter().rev().fold(0u64, |acc, b| (acc << 8) | u64::from(*b)))
    };
    if data.get(..7) != Some(b"\x7fELF\x02\x01\x01") {
        return err(format!("{}: not a little-endian ELF64", path.display()));
    }
    if word(16, 2)? != 2 || word(18, 2)? != 62 {
        return err(format!("{}: the interpreter must be an x86-64 ET_EXEC image", path.display()));
    }
    let (table, count) = (word(32, 8)? as usize, word(56, 2)? as usize);
    if count == 0 || count > 32 {
        return err(format!("{}: {count} program headers", path.display()));
    }
    let mut loads = 0;
    for index in 0..count {
        let header = table + index * 56;
        let (kind, flags) = (word(header, 4)?, word(header + 4, 4)?);
        let (offset, vaddr, memsz) = (word(header + 8, 8)?, word(header + 16, 8)?, word(header + 40, 8)?);
        match kind {
            3 => return err(format!("{}: the interpreter may not request another interpreter", path.display())),
            1 => {
                loads += 1;
                if vaddr % 4096 != 0 || offset % 4096 != 0 || vaddr % 4096 != offset % 4096 {
                    return err(format!("{}: LOAD segment {index} is not page aligned", path.display()));
                }
                if flags & 3 == 3 {
                    return err(format!("{}: LOAD segment {index} is writable and executable", path.display()));
                }
                if vaddr < 0x4000_0000 || vaddr.saturating_add(memsz) > 0x4800_0000 {
                    return err(format!("{}: LOAD segment {index} lies outside 0x40000000..0x48000000", path.display()));
                }
            }
            _ => {}
        }
    }
    if loads == 0 {
        return err(format!("{}: no LOAD segments", path.display()));
    }
    Ok(())
}

/// The interpreter, its libraries and the Phase 25 test scripts, as image
/// resources. Only the libraries a test needs are installed: `libmissing.so` is
/// deliberately absent so its absence is testable.
pub fn phase25_resources(build: &InterpBuild) -> Result<Vec<(String, Vec<u8>)>> {
    let mut resources = vec![("/lib/ld-stoatos.so".to_string(), std::fs::read(&build.interpreter)?)];
    let native = build.libs.iter().find(|(name, _)| name == "libnative.so").ok_or("libnative.so was not built")?;
    resources.push(("/lib/libnative.so".to_string(), std::fs::read(&native.1)?));
    for (path, contents) in PHASE25_SCRIPTS {
        resources.push(((*path).to_string(), contents.to_vec()));
    }
    Ok(resources)
}

/// Script fixtures for shebang execution. They are ordinary files: the kernel
/// decides what they are from their first two bytes, exactly as it does for a
/// real script.
pub const PHASE25_SCRIPTS: &[(&str, &[u8])] = &[
    (
        "/home/stoat/phase25/hello.tsh",
        b"#!/bin/c-tsh.elf\n# a real script, interpreted by the native tsh\necho hello from script\nexit 3\n",
    ),
    ("/home/stoat/phase25/trace.tsh", b"#!/bin/c-tsh.elf -x\necho traced\nexit 5\n"),
    ("/home/stoat/phase25/loop.tsh", b"#!/home/stoat/phase25/loop.tsh\nexit 0\n"),
    ("/home/stoat/phase25/missing.tsh", b"#!/bin/c-no-such-interpreter.elf\nexit 0\n"),
    ("/home/stoat/phase25/bad.tsh", b"#!\nexit 0\n"),
    ("/home/stoat/phase25/plain.txt", b"this file is not an executable image\n"),
];

/// Programs that need the interpreter, a PIE demo and a second C library: they
/// are built only for images that also install `ld-stoatos.so`.
pub struct InterpBuild {
    pub libs: Vec<(String, PathBuf)>,
    pub programs: Vec<(String, PathBuf)>,
    pub interpreter: PathBuf,
}

pub fn build_interp(toolchain: &Toolchain, libc: &Libc) -> Result<InterpBuild> {
    let root = util::repo_root();
    let dynamic = build_dynamic(toolchain, libc)?;
    let pie = build_pie_libc(toolchain)?;
    let interpreter = build_interpreter(toolchain)?;
    let mut programs = Vec::new();
    let source = root.join("userland/pie/piehello.c");
    let object = output_dir().join("pie-obj").join("piehello.o");
    compile_pie(toolchain, &Compile { source: &source, object: &object, include_dirs: &[], defines: &[], strict: true })?;
    programs.push((image_name("piehello"), link_pie(toolchain, &pie, &LinkSpec { name: "piehello", objects: &[object], stack_kib: 64 })?));
    let freestanding_source = root.join("userland/pie/piereloc.c");
    let freestanding_object = output_dir().join("pie-obj").join("piereloc.o");
    compile_pie(
        toolchain,
        &Compile { source: &freestanding_source, object: &freestanding_object, include_dirs: &[], defines: &[], strict: true },
    )?;
    programs.push((
        image_name("piereloc"),
        link_pie_freestanding(toolchain, &LinkSpec { name: "piereloc", objects: &[freestanding_object], stack_kib: 64 })?,
    ));
    for source in files_with_extension(&root.join("userland/interpprograms"), &["c"])? {
        let name = source.file_stem().and_then(|s| s.to_str()).ok_or("non-UTF-8 program name")?.to_string();
        let wanted = annotation(&std::fs::read_to_string(&source)?, "// stoat-link:");
        let mut lib_paths = Vec::new();
        for lib in &wanted {
            lib_paths.push(
                dynamic
                    .libs
                    .iter()
                    .find(|(n, _)| n == lib)
                    .map(|(_, p)| p.clone())
                    .ok_or_else(|| format!("{name}: unknown library {lib}"))?,
            );
        }
        let object = output_dir().join("interp-prog-obj").join(format!("{name}.o"));
        compile_pie(toolchain, &Compile { source: &source, object: &object, include_dirs: &[], defines: &[], strict: true })?;
        let elf = link_interp_dynamic(toolchain, &pie, &LinkSpec { name: &name, objects: &[object], stack_kib: 128 }, &lib_paths)?;
        programs.push((image_name(&name), elf));
    }
    Ok(InterpBuild { libs: dynamic.libs, programs, interpreter })
}

fn verify_image(path: &Path, dynamic: bool, allow_interp: bool) -> Result<()> {
    let data = std::fs::read(path)?;
    let word = |at: usize, len: usize| -> Result<u64> {
        let bytes = data.get(at..at + len).ok_or_else(|| format!("{}: truncated ELF", path.display()))?;
        Ok(bytes.iter().rev().fold(0u64, |acc, b| (acc << 8) | u64::from(*b)))
    };
    if data.get(..7) != Some(b"\x7fELF\x02\x01\x01") {
        return err(format!("{}: not a little-endian ELF64", path.display()));
    }
    let shared = dynamic && word(16, 2)? == 3;
    if (word(16, 2)? != 2 && !shared) || word(18, 2)? != 62 {
        return err(format!("{}: not an x86-64 ET_EXEC{}", path.display(), if dynamic { " or ET_DYN" } else { "" }));
    }
    let (table, count) = (word(32, 8)? as usize, word(56, 2)? as usize);
    if count == 0 || count > 32 {
        return err(format!("{}: {count} program headers (the loader accepts 1-32)", path.display()));
    }
    let mut loads = 0;
    for index in 0..count {
        let header = table + index * 56;
        let (kind, flags) = (word(header, 4)?, word(header + 4, 4)?);
        let (offset, vaddr, memsz) = (word(header + 8, 8)?, word(header + 16, 8)?, word(header + 40, 8)?);
        match kind {
            3 if !allow_interp => return err(format!("{}: PT_INTERP is not allowed for this image", path.display())),
            3 => {}
            2 if !dynamic => return err(format!("{}: PT_DYNAMIC in a static link", path.display())),
            1 if shared => {
                loads += 1;
                if flags & 3 == 3 {
                    return err(format!("{}: LOAD segment {index} is writable and executable", path.display()));
                }
            }
            1 => {
                loads += 1;
                if vaddr % 4096 != 0 || offset % 4096 != 0 {
                    return err(format!("{}: LOAD segment {index} is not page aligned", path.display()));
                }
                if flags & 3 == 3 {
                    return err(format!("{}: LOAD segment {index} is writable and executable", path.display()));
                }
                if vaddr < 0x40_0000 || vaddr + memsz > 0x4000_0000 {
                    return err(format!("{}: LOAD segment {index} lies outside 0x400000..0x40000000", path.display()));
                }
            }
            0x6474_e551 if flags & 1 != 0 => return err(format!("{}: executable stack requested", path.display())),
            _ => {}
        }
    }
    if loads == 0 {
        return err(format!("{}: no LOAD segments", path.display()));
    }
    Ok(())
}

/// A C program of this repository: `userland/programs/<name>.c`. A comment
/// line `// stoat-stack: <KiB>` raises the main stack above the 64 KiB default.
pub struct Program {
    pub name: String,
    pub source: PathBuf,
    pub stack_kib: u64,
}

pub fn programs() -> Result<Vec<Program>> {
    let dir = util::repo_root().join("userland/programs");
    let mut programs = Vec::new();
    for source in files_with_extension(&dir, &["c", "cpp"])? {
        let name = source.file_stem().and_then(|s| s.to_str()).ok_or("non-UTF-8 program name")?.to_string();
        let text = std::fs::read_to_string(&source)?;
        let stack_kib = text
            .lines()
            .find_map(|line| line.trim().strip_prefix("// stoat-stack:"))
            .map(|value| value.trim().parse::<u64>())
            .transpose()
            .map_err(|_| format!("{}: stoat-stack must be a number of KiB", source.display()))?
            .unwrap_or(64);
        programs.push(Program { name, source, stack_kib });
    }
    Ok(programs)
}

/// The names under which C programs appear in the image.
pub fn image_name(name: &str) -> String {
    format!("c-{name}")
}

/// The C programs every image carries so the Terminal can run C software out of
/// the box. The test programs ship only in the `ctest` image.
pub const DEMO_PROGRAMS: &[&str] = &[
    // `execrun` is the userspace half of the Terminal's `run` command: the
    // Terminal starts it, and it launches the requested program with fork +
    // execve + waitpid.
    "execrun", "hello", "greet", "printenv", "sleeper", "args", "cat", "wc", "upper", "gen", "count", "exitcode", "crash", "ping", "ip",
    "nslookup", "httpget", "nettest",
];

/// Programs shipped only in the image that has an audio device.
/// `tone` is packed by `cargo xtask audiotest`, not into every image: a program
/// that reports "no audio device" on every ordinary boot only costs initramfs
/// budget, which is tight at 128 MiB.
pub const AUDIO_PROGRAMS: &[&str] = &["tone"];

/// Builds the demo programs for the default image. A host without the LLVM
/// tools still builds an image, just without them.
pub fn demo_programs() -> Result<Vec<(String, PathBuf)>> {
    let toolchain = match Toolchain::find() {
        Ok(toolchain) => toolchain,
        Err(e) => {
            println!("note: C demo programs are not included ({e})");
            return Ok(Vec::new());
        }
    };
    let libc = build_libc(&toolchain)?;
    build_programs_where(&toolchain, &libc, |name| DEMO_PROGRAMS.contains(&name))
}

/// Builds every program of this repository and returns `(image name, ELF)`.
pub fn build_programs(toolchain: &Toolchain, libc: &Libc) -> Result<Vec<(String, PathBuf)>> {
    // js-runner is only for the dedicated large-payload SpiderMonkey test image
    // (xtask js). Keeping it out of the base and ctest images preserves the
    // 128 MiB initramfs budget.
    build_programs_where(toolchain, libc, |name| name != "js-runner")
}

/// Builds only the named programs. A scenario that needs a handful of test
/// programs should not pack every program into its boot image.
pub fn build_named(toolchain: &Toolchain, libc: &Libc, names: &[&str]) -> Result<Vec<(String, PathBuf)>> {
    build_programs_where(toolchain, libc, |name| names.contains(&name))
}

/// Builds the developer tools that ship inside StoatDev rather than the product
/// initramfs: `stoatdbg` and `stoatbuild`. They live in `userland/devtools` so
/// the ordinary `/bin` program scan and the 128 MiB boot budget never see them.
pub fn build_devtools(toolchain: &Toolchain, libc: &Libc) -> Result<Vec<(String, PathBuf)>> {
    let directory = util::repo_root().join("userland/devtools");
    let objects = output_dir().join("devtools");
    std::fs::create_dir_all(&objects)?;
    let mut built = Vec::new();
    for name in ["stoatdbg", "stoatbuild"] {
        let source = directory.join(format!("{name}.c"));
        let object = objects.join(format!("{name}.o"));
        compile(
            toolchain,
            &Compile {
                source: &source,
                object: &object,
                include_dirs: &[directory.clone(), util::repo_root().join("userland/programs")],
                defines: &[],
                strict: true,
            },
        )?;
        let elf = link(toolchain, libc, &LinkSpec { name, objects: &[object], stack_kib: 256 })?;
        built.push((name.to_string(), elf));
    }
    Ok(built)
}

fn build_programs_where(toolchain: &Toolchain, libc: &Libc, wanted: impl Fn(&str) -> bool) -> Result<Vec<(String, PathBuf)>> {
    let obj_dir = output_dir().join("obj");
    let mut built = Vec::new();
    // The ports that need third-party headers are compiled by their own port
    // build (SQLite's amalgamation, libpng's Firefox tree, FreeType/HarfBuzz),
    // never here. `stoat_text_test` belongs to the typography gate, which adds
    // the text port's own include path.
    for program in programs()?
        .into_iter()
        .filter(|p| wanted(&p.name) && !matches!(p.name.as_str(), "rt-sqlite" | "rt-png" | "fontdemo" | "stoat_text" | "stoat_text_test"))
    {
        let object = obj_dir.join(format!("{}.o", program.name));
        let include_dirs = [util::repo_root().join("userland/programs"), util::repo_root().join("userland/rt")];
        if modified(&object) < newest_input(std::slice::from_ref(&program.source))? {
            compile(
                toolchain,
                &Compile { source: &program.source, object: &object, include_dirs: &include_dirs, defines: &[], strict: true },
            )?;
        }
        let elf = link(toolchain, libc, &LinkSpec { name: &program.name, objects: &[object], stack_kib: program.stack_kib })?;
        built.push((image_name(&program.name), elf));
    }
    Ok(built)
}

/// `cargo xtask cbuild`: builds the library and every program and reports sizes.
pub fn run() -> Result<()> {
    let toolchain = Toolchain::find()?;
    println!("C toolchain: {}", toolchain.describe());
    let libc = build_libc(&toolchain)?;
    println!("libc: {} ({} KiB)", libc.archive.display(), std::fs::metadata(&libc.archive)?.len() / 1024);
    for (name, elf) in build_programs(&toolchain, &libc)? {
        println!("{name}: {} ({} bytes)", elf.display(), std::fs::metadata(&elf)?.len());
    }
    let dynamic = build_dynamic(&toolchain, &libc)?;
    for (name, path) in dynamic.libs.iter().chain(&dynamic.programs) {
        println!("{name}: {} ({} bytes)", path.display(), std::fs::metadata(path)?.len());
    }
    Ok(())
}

/// Shared objects and dynamically linked programs of this repository:
/// `userland/dynlibs/<name>.c` becomes `lib<name>.so` (an optional comment
/// `// stoat-needs: libother.so` names a dependency), and
/// `userland/dynprograms/<name>.c` becomes the dynamic executable `c-<name>`
/// (`// stoat-link: libdemo.so ...` lists the libraries it is linked against).
pub struct DynamicBuild {
    /// `(soname, path)`; the guest finds them in `/lib`.
    pub libs: Vec<(String, PathBuf)>,
    /// `(image name, ELF)`.
    pub programs: Vec<(String, PathBuf)>,
}

fn annotation(text: &str, key: &str) -> Vec<String> {
    text.lines()
        .find_map(|line| line.trim().strip_prefix(key))
        .map(|rest| rest.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default()
}

pub fn build_dynamic(toolchain: &Toolchain, libc: &Libc) -> Result<DynamicBuild> {
    let root = util::repo_root();
    let rt_include = root.join("userland/rt");
    let obj_dir = output_dir().join("dyn-obj");
    let mut sources = files_with_extension(&root.join("userland/dynlibs"), &["c", "cpp"])?;
    sources.sort();
    let mut libs: Vec<(String, PathBuf)> = Vec::new();
    let mut pending: Vec<(String, PathBuf, Vec<String>)> = Vec::new();
    for source in sources {
        let stem = source.file_stem().and_then(|s| s.to_str()).ok_or("non-UTF-8 library name")?.to_string();
        let needs = annotation(&std::fs::read_to_string(&source)?, "// stoat-needs:");
        pending.push((format!("lib{stem}.so"), source, needs));
    }
    while !pending.is_empty() {
        let before = pending.len();
        let mut remaining = Vec::new();
        for (soname, source, needs) in pending {
            if !needs.iter().all(|n| libs.iter().any(|(built, _)| built == n)) {
                remaining.push((soname, source, needs));
                continue;
            }
            let object = obj_dir.join(format!("{soname}.o"));
            compile_shared(
                toolchain,
                &Compile {
                    source: &source,
                    object: &object,
                    include_dirs: &[libc_dir().join("src"), rt_include.clone()],
                    defines: &[],
                    strict: true,
                },
            )?;
            let need_paths: Vec<PathBuf> =
                needs.iter().filter_map(|n| libs.iter().find(|(built, _)| built == n).map(|(_, p)| p.clone())).collect();
            let path = link_shared(toolchain, &soname, &[object], &need_paths)?;
            libs.push((soname, path));
        }
        if remaining.len() == before {
            return err(format!(
                "shared objects with unsatisfiable or cyclic dependencies: {:?}",
                remaining.iter().map(|r| &r.0).collect::<Vec<_>>()
            ));
        }
        pending = remaining;
    }

    let mut programs = Vec::new();
    for source in files_with_extension(&root.join("userland/dynprograms"), &["c", "cpp"])? {
        let name = source.file_stem().and_then(|s| s.to_str()).ok_or("non-UTF-8 program name")?.to_string();
        let text = std::fs::read_to_string(&source)?;
        let wanted = annotation(&text, "// stoat-link:");
        let mut lib_paths = Vec::new();
        for lib in &wanted {
            lib_paths
                .push(libs.iter().find(|(n, _)| n == lib).map(|(_, p)| p.clone()).ok_or_else(|| format!("{name}: unknown library {lib}"))?);
        }
        let object = obj_dir.join(format!("{name}.o"));
        compile(
            toolchain,
            &Compile { source: &source, object: &object, include_dirs: std::slice::from_ref(&rt_include), defines: &[], strict: true },
        )?;
        let elf = link_dynamic(toolchain, libc, &LinkSpec { name: &name, objects: &[object], stack_kib: 128 }, &lib_paths)?;
        programs.push((image_name(&name), elf));
    }
    Ok(DynamicBuild { libs, programs })
}
