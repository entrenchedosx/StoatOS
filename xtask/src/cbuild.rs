//! Host-side C toolchain for TigerOS: compiles the C library and C programs
//! with clang, links them statically with lld against `userland/linker.ld`, and
//! checks every result against the kernel's loader rules before it is packaged.
//!
//! No part of the target's own runtime is borrowed from the host: the
//! compiler runs in freestanding mode with the host's system headers excluded
//! (`-nostdlibinc`), and the only headers and libraries are those under
//! `userland/libc`. The LLVM tools are found through `TIGEROS_CLANG`,
//! `TIGEROS_LLD` and `TIGEROS_LLVM_AR`, then `PATH`, then the usual install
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
    "-nostdlibinc",
    "-fno-stack-protector",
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
            clang: find_tool("TIGEROS_CLANG", &["clang"])?,
            lld: find_tool("TIGEROS_LLD", &["ld.lld"])?,
            ar: find_tool("TIGEROS_LLVM_AR", &["llvm-ar", "ar"])?,
        })
    }

    pub fn ar(&self) -> &Path {
        &self.ar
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

pub fn output_dir() -> PathBuf {
    util::build_dir().join("c")
}

fn libc_dir() -> PathBuf {
    util::repo_root().join("userland/libc")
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
    for path in files_with_extension(&libc_dir(), &["h", "c", "S"])?.iter().chain(extra) {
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

pub fn compile(toolchain: &Toolchain, job: &Compile<'_>) -> Result<()> {
    if let Some(parent) = job.object.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut cmd = Command::new(&toolchain.clang);
    cmd.args(COMMON_FLAGS);
    if job.strict {
        cmd.args(STRICT_FLAGS);
    }
    cmd.arg("-isystem").arg(libc_dir().join("include"));
    for dir in job.include_dirs {
        cmd.arg("-I").arg(dir);
    }
    for define in job.defines {
        cmd.arg(format!("-D{define}"));
    }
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
}

/// Builds `crt0.o` and `libc.a`, rebuilding only what is out of date.
pub fn build_libc(toolchain: &Toolchain) -> Result<Libc> {
    let out = output_dir();
    let objects = out.join("libc-obj");
    std::fs::create_dir_all(&objects)?;
    let archive = out.join("libc.a");
    let crt0 = out.join("crt0.o");
    let sources = files_with_extension(&libc_dir().join("src"), &["c", "S"])?;
    let newest = newest_input(&[])?;
    let stale = |object: &Path| modified(object) < newest;

    let mut object_paths = Vec::new();
    let mut jobs: Vec<(PathBuf, PathBuf)> = Vec::new();
    for source in &sources {
        let stem = source.file_name().and_then(|n| n.to_str()).ok_or("non-UTF-8 source name")?;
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
    let failures: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .iter()
            .map(|(source, object)| {
                let include_dirs = &include_dirs;
                scope.spawn(move || {
                    compile(toolchain, &Compile { source, object, include_dirs, defines: &[], strict: true }).map_err(|e| e.to_string())
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().expect("compile thread").err()).collect()
    });
    if !failures.is_empty() {
        return err(failures.join("\n"));
    }
    if !jobs.is_empty() || !archive.is_file() {
        let _ = std::fs::remove_file(&archive);
        let mut cmd = Command::new(&toolchain.ar);
        cmd.arg("rcs").arg(&archive).args(&object_paths);
        util::run(&mut cmd)?;
        println!("libc: rebuilt {} object(s) into {}", jobs.len(), archive.display());
    }
    Ok(Libc { crt0, archive })
}

pub struct LinkSpec<'a> {
    pub name: &'a str,
    pub objects: &'a [PathBuf],
    pub stack_kib: u64,
}

/// Links a static ELF and verifies it, returning its path.
pub fn link(toolchain: &Toolchain, libc: &Libc, spec: &LinkSpec<'_>) -> Result<PathBuf> {
    let output = output_dir().join("bin").join(format!("{}.elf", spec.name));
    std::fs::create_dir_all(output.parent().expect("output directory"))?;
    let mut cmd = Command::new(&toolchain.lld);
    cmd.arg("-T")
        .arg(util::repo_root().join("userland/linker.ld"))
        .args(["-z", "max-page-size=4096", "-z", "separate-code", "-z", "norelro", "--no-dynamic-linker", "--build-id=none"])
        .args(["--gc-sections", "-static", "-s"])
        .arg("-z")
        .arg(format!("stack-size={}", spec.stack_kib * 1024))
        .arg("-o")
        .arg(&output)
        .arg(&libc.crt0)
        .args(spec.objects)
        .arg(&libc.archive);
    util::run(&mut cmd)?;
    verify_executable(&output)?;
    Ok(output)
}

/// Checks an ELF against the kernel loader's contract (docs/ABI.md) so a bad
/// link fails here with a reason instead of at boot with "invalid ELF64".
pub fn verify_executable(path: &Path) -> Result<()> {
    let data = std::fs::read(path)?;
    let word = |at: usize, len: usize| -> Result<u64> {
        let bytes = data.get(at..at + len).ok_or_else(|| format!("{}: truncated ELF", path.display()))?;
        Ok(bytes.iter().rev().fold(0u64, |acc, b| (acc << 8) | u64::from(*b)))
    };
    if data.get(..7) != Some(b"\x7fELF\x02\x01\x01") {
        return err(format!("{}: not a little-endian ELF64", path.display()));
    }
    if word(16, 2)? != 2 || word(18, 2)? != 62 {
        return err(format!("{}: not a static x86-64 ET_EXEC", path.display()));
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
            2 | 3 => return err(format!("{}: dynamic linking (PT_DYNAMIC/PT_INTERP) is not supported", path.display())),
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
/// line `// tiger-stack: <KiB>` raises the main stack above the 64 KiB default.
pub struct Program {
    pub name: String,
    pub source: PathBuf,
    pub stack_kib: u64,
}

pub fn programs() -> Result<Vec<Program>> {
    let dir = util::repo_root().join("userland/programs");
    let mut programs = Vec::new();
    for source in files_with_extension(&dir, &["c"])? {
        let name = source.file_stem().and_then(|s| s.to_str()).ok_or("non-UTF-8 program name")?.to_string();
        let text = std::fs::read_to_string(&source)?;
        let stack_kib = text
            .lines()
            .find_map(|line| line.trim().strip_prefix("// tiger-stack:"))
            .map(|value| value.trim().parse::<u64>())
            .transpose()
            .map_err(|_| format!("{}: tiger-stack must be a number of KiB", source.display()))?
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
    "hello", "greet", "printenv", "sleeper", "args", "cat", "wc", "upper", "gen", "count", "exitcode", "crash", "ping", "ip", "nslookup",
    "httpget", "nettest",
];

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
    build_programs_where(toolchain, libc, |_| true)
}

fn build_programs_where(toolchain: &Toolchain, libc: &Libc, wanted: impl Fn(&str) -> bool) -> Result<Vec<(String, PathBuf)>> {
    let obj_dir = output_dir().join("obj");
    let mut built = Vec::new();
    for program in programs()?.into_iter().filter(|p| wanted(&p.name)) {
        let object = obj_dir.join(format!("{}.o", program.name));
        let include_dirs = [util::repo_root().join("userland/programs")];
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
    Ok(())
}
