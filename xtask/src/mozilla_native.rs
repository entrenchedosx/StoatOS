//! `cargo xtask mozilla-native`: build the genuine Mozilla `jsrust` static
//! library with the Phase 3B native TigerOS Rust target, insert that archive
//! into the real SpiderMonkey link, and then execute the 26-check JavaScript
//! and WebAssembly suite in the guest.
//!
//! The stages are deliberately separate: a compiler result is not a link
//! result, and a linked executable is not a guest-verified engine. Any absent
//! native archive or overwritten compatibility archive fails the workflow.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cbuild;
use crate::jsshell;
use crate::rust_native;
use crate::util::{self, Result, err};

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
    pub data_mib: u32,
}

pub(crate) const MOZILLA_REVISION: &str = "5836a062726f715fda621338a17b51aff30d0a8c";
pub(crate) const NATIVE_TARGET: &str = "userland/rust/x86_64-unknown-tigeros-native.json";

fn evidence_dir() -> PathBuf {
    util::build_dir().join("mozilla-native")
}

fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().rev().take(50).collect();
    lines.into_iter().rev().collect::<Vec<_>>().join("\n")
}

pub(crate) fn run_logged(mut command: Command, log: &Path, label: &str) -> Result<()> {
    if let Some(parent) = log.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let output = command.output().map_err(|e| format!("cannot start {label}: {e}"))?;
    let mut text = output.stdout;
    text.extend_from_slice(&output.stderr);
    std::fs::write(log, &text)?;
    if !output.status.success() {
        return err(format!("{label} failed; the full log is {}:\n{}", log.display(), tail(&String::from_utf8_lossy(&text))));
    }
    Ok(())
}

pub(crate) fn revision(path: &Path) -> Result<String> {
    let output = util::git_command()
        .args(["--no-replace-objects", "-C", &path.to_string_lossy()])
        .args(["rev-parse", "HEAD"])
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !output.status.success() {
        return err(format!("cannot read the Mozilla revision at {}: {}", path.display(), String::from_utf8_lossy(&output.stderr)));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn sha256(path: &Path) -> Result<String> {
    if let Ok(output) = Command::new("sha256sum").arg(path).output()
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        if let Some(hash) = text.split_whitespace().next()
            && hash.len() == 64
        {
            return Ok(hash.to_string());
        }
    }
    let output = Command::new("certutil")
        .args(["-hashfile", &path.to_string_lossy(), "SHA256"])
        .output()
        .map_err(|e| format!("cannot hash {}: {e}", path.display()))?;
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        let candidate = line.trim().replace(' ', "");
        if candidate.len() == 64 && candidate.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(candidate);
        }
    }
    err(format!("cannot obtain a SHA-256 for {}", path.display()))
}

fn llvm_tool(name: &str) -> Result<PathBuf> {
    if let Ok(value) = std::env::var("TIGEROS_LLVM_STRIP") {
        let path = PathBuf::from(value);
        if path.is_file() {
            return Ok(path);
        }
        return err(format!("TIGEROS_LLVM_STRIP points at {}, which does not exist", path.display()));
    }
    let mut candidates = Vec::new();
    candidates.push(util::build_dir().join("llvm-build/bin").join(format!("{name}.exe")));
    candidates.push(util::build_dir().join("llvm-build/bin").join(name));
    candidates.push(PathBuf::from(format!("C:/Program Files/LLVM/bin/{name}.exe")));
    for path in candidates {
        if path.is_file() {
            return Ok(path);
        }
    }
    util::which(name).ok_or_else(|| format!("cannot find {name}; install LLVM or set TIGEROS_LLVM_STRIP").into())
}

/// The compatibility path used a sysroot archive named `libjsrust.a`; a
/// workflow that cannot distinguish the native archive must stop rather than
/// silently test the old shell.
fn verify_archive(path: &Path) -> Result<()> {
    let bytes = std::fs::read(path)?;
    if !bytes.starts_with(b"!<arch>\n") {
        return err(format!("{} is not an ar archive", path.display()));
    }
    let symbol = b"wasm_text_to_binary";
    if !bytes.windows(symbol.len()).any(|window| window == symbol) {
        return err(format!("{} does not contain the expected Mozilla wasm_text_to_binary symbol", path.display()));
    }
    println!("native jsrust archive: {} ({} bytes, wasm_text_to_binary present)", path.display(), bytes.len());
    Ok(())
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16> {
    bytes.get(offset..offset + 2).ok_or_else(|| "truncated ELF header".into()).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    bytes.get(offset..offset + 4).ok_or_else(|| "truncated ELF header".into()).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64> {
    let mut value = [0u8; 8];
    value.copy_from_slice(bytes.get(offset..offset + 8).ok_or("truncated ELF header")?);
    Ok(u64::from_le_bytes(value))
}

/// Verify the properties the TigerOS kernel loader depends on. This is not a
/// substitute for executing the ELF; it prevents a silently unloadable shell
/// from reaching the guest gate.
fn verify_elf(path: &Path) -> Result<()> {
    let bytes = std::fs::read(path)?;
    if bytes.len() < 64 || !bytes.starts_with(b"\x7fELF") {
        return err(format!("{} is not an ELF file", path.display()));
    }
    if bytes[4] != 2 || bytes[5] != 1 {
        return err(format!("{} is not a little-endian ELF64 file", path.display()));
    }
    if read_u16(&bytes, 16)? != 2 {
        return err(format!("{} is not an ELF executable", path.display()));
    }
    let phoff = read_u64(&bytes, 32)? as usize;
    let phentsize = read_u16(&bytes, 54)? as usize;
    let phnum = read_u16(&bytes, 56)? as usize;
    if phentsize < 56 || phnum == 0 || phoff >= bytes.len() {
        return err(format!("{} has no usable program headers", path.display()));
    }
    let mut first_load = None;
    let mut executable_load = false;
    for index in 0..phnum {
        let base = phoff + index * phentsize;
        if base + phentsize > bytes.len() {
            return err(format!("{} has a truncated program header table", path.display()));
        }
        if read_u32(&bytes, base)? != 1 {
            continue;
        }
        let flags = read_u32(&bytes, base + 4)?;
        let offset = read_u64(&bytes, base + 8)?;
        let vaddr = read_u64(&bytes, base + 16)?;
        let align = read_u64(&bytes, base + 48)?;
        if align != 0x1000 || offset % 0x1000 != 0 || vaddr % 0x1000 != 0 {
            return err(format!(
                "{} has an unaligned LOAD segment (offset={offset:#x}, vaddr={vaddr:#x}, align={align:#x})",
                path.display()
            ));
        }
        first_load.get_or_insert(vaddr);
        if flags & 1 != 0 {
            executable_load = true;
        }
    }
    if first_load != Some(0x400000) {
        return err(format!("{} is linked at {first_load:?}, not TigerOS base 0x400000", path.display()));
    }
    if !executable_load {
        return err(format!("{} has no executable LOAD segment", path.display()));
    }
    println!("ELF load map: ET_EXEC x86-64, base 0x400000, page-aligned LOAD segments");
    Ok(())
}

/// config.status is a Python script with the build virtualenv's interpreter in
/// its shebang. Running it with the object directory as cwd is important: the
/// generated backend used to be written into the repository root when invoked
/// from the wrong directory.
fn ensure_backend(objdir: &Path) -> Result<()> {
    let config_status = objdir.join("config.status");
    if !config_status.is_file() {
        return err(format!("{} is missing; configure the Mozilla tree before running mozilla-native", config_status.display()));
    }
    let header = std::fs::read_to_string(&config_status)?;
    let mut lines = header.lines();
    let shebang = lines.next().unwrap_or_default();
    let interpreter = shebang.strip_prefix("#!").map(str::trim).filter(|value| !value.is_empty()).unwrap_or("python");
    let mut command = Command::new(interpreter);
    command.current_dir(objdir).arg(&config_status).args(["--backend", "RecursiveMake"]);
    run_logged(command, &evidence_dir().join("backend.log"), "Mozilla backend generation")
}

fn prepare_wrapper(stage: &Path) -> Result<PathBuf> {
    let root = util::repo_root();
    // Host-executed code: rebuild it every run with the pinned rustc. A cached
    // wrapper behind a modified-time check is not a trustworthy compiler.
    let wrapper_dir = stage.join("rust-wrapper");
    match std::fs::remove_dir_all(&wrapper_dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return err(format!("cannot clear native Rust wrapper {}: {error}", wrapper_dir.display())),
    }
    std::fs::create_dir_all(&wrapper_dir)?;
    let wrapper = wrapper_dir.join(if cfg!(windows) { "rustc-sysroot.exe" } else { "rustc-sysroot" });
    let source = root.join("userland/rust/rustc-sysroot.rs");
    let real_sysroot = rust_native::host_rustc()?;
    let real_rustc = real_sysroot.join("bin").join(if cfg!(windows) { "rustc.exe" } else { "rustc" });
    let mut command = Command::new(&real_rustc);
    command.args(["-O", "--edition=2021"]).arg(&source).arg("-o").arg(&wrapper);
    run_logged(command, &evidence_dir().join("wrapper.log"), "native Rust compiler wrapper")?;
    Ok(wrapper)
}

fn build_jsrust(
    private_sysroot: &Path,
    libc_source: &Path,
    stage: &Path,
    toolchain: &cbuild::Toolchain,
    cc: &Path,
    cxx: &Path,
) -> Result<PathBuf> {
    let root = util::repo_root();
    let jsrust = root.join("build/ext/gecko-dev/js/src/rust");
    let workspace = std::fs::read_to_string(jsrust.join("Cargo.toml"))?;
    if !workspace.contains("[workspace]") {
        return err("js/src/rust/Cargo.toml has no controlled [workspace] block; apply the recorded Mozilla workspace patch");
    }
    let target = root.join(NATIVE_TARGET);
    if !target.is_file() {
        return err(format!("native Rust target is missing at {}", target.display()));
    }
    let pinned_lock = root.join("toolchain/mozilla/jsrust-Cargo.lock");
    let workspace_lock = jsrust.join("Cargo.lock");
    if !pinned_lock.is_file() {
        return err(format!("pinned jsrust lockfile is missing at {}", pinned_lock.display()));
    }
    let recorded_lock = std::fs::read(&pinned_lock)?;
    if workspace_lock.is_file() {
        if std::fs::read(&workspace_lock)? != recorded_lock {
            return err(format!(
                "{} differs from the recorded js/src/rust lockfile; regenerate and review toolchain/mozilla/jsrust-Cargo.lock",
                workspace_lock.display()
            ));
        }
    } else {
        std::fs::copy(&pinned_lock, &workspace_lock)?;
        println!("native jsrust: installed recorded Cargo.lock");
    }
    let wrapper = prepare_wrapper(stage)?;
    let real_sysroot = rust_native::host_rustc()?;
    let real_rustc = real_sysroot.join("bin").join(if cfg!(windows) { "rustc.exe" } else { "rustc" });
    let target_dir = root.join("build/ext/gecko-build/rust-native-target");
    std::fs::create_dir_all(&target_dir)?;
    let libc_arg = format!("patch.crates-io.libc.path=\"{}\"", libc_source.to_string_lossy().replace('\\', "/"));
    let mut command = Command::new("cargo");
    command
        .current_dir(&jsrust)
        .env("RUSTC", &wrapper)
        .env("TIGER_REAL_RUSTC", &real_rustc)
        .env("TIGER_SYSROOT", private_sysroot)
        .env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_TARGET_DIR", &target_dir)
        .env("CC", cc)
        .env("CXX", cxx)
        .env("AR", toolchain.ar())
        .args(["build", "--release", "--locked", "--offline"])
        .args(["-Z", "build-std=std,panic_abort", "-Z", "json-target-spec"])
        .args(["--target", &target.to_string_lossy()])
        .args(["--config", &libc_arg]);
    run_logged(command, &evidence_dir().join("jsrust-build.log"), "native jsrust build")?;
    let archive = target_dir.join("x86_64-unknown-tigeros-native/release/libjsrust.a");
    if !archive.is_file() {
        return err(format!("native jsrust build did not produce {}", archive.display()));
    }
    verify_archive(&archive)?;
    Ok(archive)
}

pub fn run(opts: &Options) -> Result<()> {
    let root = util::repo_root();
    let gecko = root.join("build/ext/gecko-dev");
    let objdir = root.join("build/ext/gecko-build");
    let evidence = evidence_dir();
    std::fs::create_dir_all(&evidence)?;

    println!("gate 1/4: verify pinned Mozilla source and native Rust toolchain");
    let actual_revision = revision(&gecko)?;
    if actual_revision != MOZILLA_REVISION {
        return err(format!("Mozilla is at {actual_revision}, expected pinned {MOZILLA_REVISION}"));
    }
    println!("Mozilla revision: {actual_revision}");
    let shell_moz = std::fs::read_to_string(gecko.join("js/src/shell/moz.build"))?;
    if !shell_moz.contains("--image-base=0x400000") || !shell_moz.contains("LINK_FLAGS[\"OS\"]") {
        return err(
            "js/src/shell/moz.build lacks the TigerOS LINK_FLAGS block; apply toolchain/mozilla/0002-spidermonkey-configure-and-ostream.patch",
        );
    }
    let stage = util::build_dir().join("phase3b");
    let (private_sysroot, libc_source, _) = rust_native::prepare_native_sources()?;
    println!("native Rust sysroot: {}", private_sysroot.display());
    let toolchain = cbuild::Toolchain::find()?;
    let libc = cbuild::build_libc(&toolchain)?;
    let (cc, cxx) = cbuild::fresh_compiler_wrappers(&stage, &toolchain)?;

    println!("gate 2/4: compile genuine native libjsrust.a");
    let archive = build_jsrust(&private_sysroot, &libc_source, &stage, &toolchain, &cc, &cxx)?;
    let native_hash = sha256(&archive)?;
    println!("native libjsrust.a SHA-256: {native_hash}");
    std::fs::write(evidence.join("libjsrust.sha256"), format!("{native_hash}  {}\n", archive.display()))?;
    let sysroot = util::build_dir().join("tigeros-sysroot");
    std::fs::create_dir_all(sysroot.join("usr/lib"))?;
    std::fs::copy(&archive, sysroot.join("usr/lib/libjsrust.a"))?;
    std::fs::copy(&archive, evidence.join("libjsrust.a"))?;
    std::fs::copy(&libc.archive, sysroot.join("usr/lib/libc.a"))?;
    println!("installed native archives in {}", sysroot.display());

    println!("gate 3/4: relink real SpiderMonkey with native jsrust");
    ensure_backend(&objdir)?;
    let backend = objdir.join("js/src/shell/backend.mk");
    let backend_text = std::fs::read_to_string(&backend)?;
    if !backend_text.contains("--image-base=0x400000") || !backend_text.contains("separate-loadable-segments") {
        return err(
            "the generated SpiderMonkey backend lacks the TigerOS link flags; check the applied Mozilla patch and backend generation log",
        );
    }
    let shell = objdir.join("dist/bin/js");
    let _ = std::fs::remove_file(&shell);
    let shell_dir = objdir.join("js/src/shell");
    let mut make = Command::new("make");
    make.current_dir(&shell_dir).args(["-j4", "V=1", "../../../dist/bin/js"]);
    run_logged(make, &evidence.join("link.log"), "SpiderMonkey relink")?;
    let link = std::fs::read_to_string(evidence.join("link.log"))?;
    if !link.contains("-ljsrust") || !link.contains("--image-base=0x400000") {
        return err("the successful link command does not select native jsrust and the TigerOS base");
    }
    verify_elf(&shell)?;
    let strip = llvm_tool("llvm-strip")?;
    let mut strip_command = Command::new(strip);
    strip_command.args(["--strip-all"]).arg(&shell);
    run_logged(strip_command, &evidence.join("strip.log"), "ELF strip")?;
    let shell_hash = sha256(&shell)?;
    println!("SpiderMonkey shell: {} ({} bytes)", shell.display(), std::fs::metadata(&shell)?.len());
    println!("SpiderMonkey shell SHA-256: {shell_hash}");
    std::fs::write(evidence.join("js.sha256"), format!("{shell_hash}  {}\n", shell.display()))?;

    println!("gate 4/4: boot TigerOS and execute the genuine JS/WebAssembly suite");
    jsshell::run(&jsshell::Options { release: opts.release, tcg: opts.tcg, memory_mib: opts.memory_mib, data_mib: opts.data_mib })?;
    println!("mozilla-native: COMPILE + LINK + GUEST-VERIFIED");
    println!("evidence: {}", evidence.display());
    Ok(())
}
