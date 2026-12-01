//! The StoatOS in-OS C toolchain: a genuine TinyCC 0.9.27 port.
//!
//! The compiler binary is cross-compiled here (the bootstrap step a new
//! operating system needs once), then installed into StoatOS together with the
//! SDK: the C library, TinyCC's runtime helpers, startup objects and public
//! headers. Compilation of user programs happens **inside** StoatOS, by the
//! `/usr/bin/cc` installed this way. Nothing in this module invokes the host
//! compiler when a guest program is compiled.
//!
//! Sources are fetched by URL, checked against a pinned SHA-256 before
//! extraction, and adapted only by `userland/ports/tcc/stoatos.patch` plus the
//! new `tcc_stoatos.c` target unit. See that directory's README for the exact
//! provenance and the four target changes.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cbuild::{self, Compile, LinkSpec, Toolchain};
use crate::util::{self, Result, err};

/// The TinyCC release this port is built from.
pub const TCC_VERSION: &str = "0.9.27";
pub const TCC_URL: &str = "https://github.com/TinyCC/tinycc/archive/refs/tags/release_0_9_27.tar.gz";
/// SHA-256 of that tarball (verified before extraction; a mismatch deletes it).
pub const TCC_SHA256: &str = "439760025dcb2df0281566bb2b98fead52cb6bafa697f2147d94d2222ef71363";

fn port_dir() -> PathBuf {
    util::repo_root().join("userland/ports/tcc")
}

/// The extracted, patched compiler source tree.
pub fn source_dir() -> PathBuf {
    util::build_dir().join("ext").join(format!("tinycc-{TCC_VERSION}"))
}

/// Downloads, verifies, extracts and patches TinyCC once. Returns its root.
pub fn ensure_source() -> Result<PathBuf> {
    let root = source_dir();
    let marker = root.join(".stoatos-ready");
    if marker.is_file() {
        return Ok(root);
    }
    if root.exists() {
        std::fs::remove_dir_all(&root)?;
    }
    std::fs::create_dir_all(&root)?;

    let tarball = util::build_dir().join("ext").join(format!("tinycc-{TCC_VERSION}.tar.gz"));
    if !tarball.is_file() {
        println!("downloading {TCC_URL}");
        let partial = tarball.with_extension("gz.partial");
        util::run(Command::new("curl").args(["-fsSL", "--retry", "3", "-o"]).arg(&partial).arg(TCC_URL))?;
        std::fs::rename(&partial, &tarball)?;
    }
    let digest = util::sha256_hex(&std::fs::read(&tarball)?);
    if digest != TCC_SHA256 {
        let _ = std::fs::remove_file(&tarball);
        return err(format!(
            "TinyCC {TCC_VERSION}: SHA-256 is {digest}, expected {TCC_SHA256}; the download was removed"
        ));
    }
    // Extract with the archive named relative to the destination. A
    // drive-letter path would make GNU tar treat it as a remote host, while
    // bsdtar (Windows) does not accept GNU's `--force-local`; a relative path
    // is accepted by both.
    let relative = format!("../tinycc-{TCC_VERSION}.tar.gz");
    util::run(
        Command::new("tar")
            .current_dir(&root)
            .args(["-xzf", &relative, "--strip-components=1"]),
    )?;

    // The patch is the complete list of upstream modifications. `git apply`
    // works outside a repository and fails loudly if the tree is not the
    // expected release.
    let mut patch = Command::new("git");
    patch
        .current_dir(&root)
        .args(["apply", "--whitespace=nowarn"])
        .arg(port_dir().join("stoatos.patch").to_string_lossy().replace('\\', "/"));
    util::run(&mut patch).map_err(|e| format!("applying the TinyCC StoatOS patch: {e}"))?;
    std::fs::copy(port_dir().join("tcc_stoatos.c"), root.join("tcc_stoatos.c"))?;
    std::fs::copy(port_dir().join("config.h"), root.join("config.h"))?;
    // TinyCC does not bundle <stdint.h>; StoatOS's libc headers expect the
    // compiler to supply it, as clang does on the host build.
    std::fs::copy(port_dir().join("include/stdint.h"), root.join("include/stdint.h"))?;
    if !root.join("tccelf.c").is_file() {
        return err(format!("TinyCC extraction did not produce {}", root.display()));
    }
    std::fs::write(&marker, b"0.9.27 + stoatos.patch\n")?;
    println!("TinyCC {TCC_VERSION} verified (sha256 {TCC_SHA256}) and patched in {}", root.display());
    Ok(root)
}

/// The installed developer toolchain, as host paths ready to become image
/// resources.
pub struct Sdk {
    pub compiler: PathBuf,
    pub libc: PathBuf,
    pub libtcc1: PathBuf,
    pub crt1: PathBuf,
    pub crti: PathBuf,
    pub crtn: PathBuf,
    pub libm: PathBuf,
}

/// Cross-compiles the compiler and builds every SDK member for StoatOS. This is
/// the only host compilation in the workflow; it produces the compiler, not the
/// user's programs.
pub fn build(toolchain: &Toolchain, libc: &cbuild::Libc) -> Result<Sdk> {
    let source = ensure_source()?;
    let out = cbuild::output_dir().join("tcc");
    std::fs::create_dir_all(&out)?;

    let object = out.join("tcc.o");
    cbuild::compile(
        toolchain,
        &Compile {
            source: &source.join("tcc.c"),
            object: &object,
            // `config.h` is generated beside the sources; do not put TinyCC's
            // own `include/` on this compile's path: its stdarg.h is for code
            // compiled *by* TinyCC, not for building TinyCC with clang.
            include_dirs: std::slice::from_ref(&source),
            defines: &[
                "TCC_TARGET_X86_64".to_string(),
                "TCC_TARGET_ARCH=\"x86_64\"".to_string(),
                "TCC_TARGET_STOATOS".to_string(),
                "CONFIG_TCC_STATIC".to_string(),
            ],
            strict: false,
        },
    )?;
    let compiler = cbuild::link(toolchain, libc, &LinkSpec { name: "tcc", objects: &[object], stack_kib: 512 })?;
    println!("cc: {} ({} KiB)", compiler.display(), std::fs::metadata(&compiler)?.len() / 1024);

    let sdk_libc = cbuild::build_sdk_libc(toolchain)?;
    println!("sdk libc: {} ({} KiB)", sdk_libc.display(), std::fs::metadata(&sdk_libc)?.len() / 1024);

    let libtcc1 = build_libtcc1(toolchain, &source, &out)?;
    let crti = build_empty_object(toolchain, &out, "crti")?;
    let crtn = build_empty_object(toolchain, &out, "crtn")?;
    let libm = empty_archive(toolchain, &out.join("libm.a"))?;

    Ok(Sdk { compiler, libc: sdk_libc, libtcc1, crt1: libc.crt0.clone(), crti, crtn, libm })
}

/// TinyCC's runtime support library. `va_list.c` implements the x86-64
/// `__va_start`/`__va_arg` that its own `stdarg.h` calls; `alloca86_64.S`
/// provides `alloca`; `libtcc1.c` provides the 64-bit division and
/// floating-point conversion helpers its code generator can emit.
fn build_libtcc1(toolchain: &Toolchain, source: &Path, out: &Path) -> Result<PathBuf> {
    let objects_dir = out.join("libtcc1-obj");
    std::fs::create_dir_all(&objects_dir)?;
    let sources = ["lib/va_list.c", "lib/libtcc1.c", "lib/alloca86_64.S"];
    let mut objects = Vec::new();
    for name in sources {
        let source_path = source.join(name);
        let object = objects_dir.join(format!(
            "{}.o",
            source_path.file_stem().and_then(|stem| stem.to_str()).ok_or("non-UTF-8 libtcc1 source")?
        ));
        cbuild::compile_guest(
            toolchain,
            &Compile { source: &source_path, object: &object, include_dirs: &[], defines: &[], strict: false },
        )?;
        objects.push(object);
    }
    let archive = out.join("libtcc1.a");
    let _ = std::fs::remove_file(&archive);
    let mut cmd = Command::new(toolchain.ar());
    cmd.arg("rcs").arg(&archive).args(&objects);
    util::run(&mut cmd)?;
    Ok(archive)
}

/// An intentionally empty object for `crti.o`/`crtn.o`. TinyCC adds both around
/// every link; StoatOS's C runtime has no per-file init/fini sections of its
/// own, so empty objects are the correct content.
fn build_empty_object(toolchain: &Toolchain, out: &Path, name: &str) -> Result<PathBuf> {
    let source = out.join(format!("{name}.c"));
    if !source.is_file() {
        std::fs::write(&source, "/* StoatOS SDK: intentionally empty startup object. */\n")?;
    }
    let object = out.join(format!("{name}.o"));
    cbuild::compile_guest(
        toolchain,
        &Compile { source: &source, object: &object, include_dirs: &[], defines: &[], strict: false },
    )?;
    Ok(object)
}

/// `libm.a` is empty because the StoatOS C library archive already contains the
/// vendored libm objects. The file exists so `-lm` is a valid request.
fn empty_archive(toolchain: &Toolchain, path: &Path) -> Result<PathBuf> {
    let _ = std::fs::remove_file(path);
    let mut cmd = Command::new(toolchain.ar());
    cmd.arg("rcs").arg(path);
    util::run(&mut cmd)?;
    Ok(path.to_path_buf())
}

/// Every file below `dir`, as VFS paths under `prefix`.
fn collect(dir: &Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            collect(&path, &format!("{prefix}/{name}"), out)?;
        } else {
            out.push((format!("{prefix}/{name}"), std::fs::read(&path)?));
        }
    }
    Ok(())
}

impl Sdk {
    /// The SDK as initramfs resources. The validation image is explicitly a
    /// large-payload fixture: the compiler, archive, headers and documentation
    /// are not part of the 128 MiB Desktop product image.
    pub fn resources(&self) -> Result<Vec<(String, Vec<u8>)>> {
        let compiler = std::fs::read(&self.compiler)?;
        let mut out = vec![
            ("/usr/bin/tcc".to_string(), compiler.clone()),
            // StoatOS has no symbolic links; the same image is installed twice.
            ("/usr/bin/cc".to_string(), compiler),
            ("/usr/lib/libc.a".to_string(), std::fs::read(&self.libc)?),
            // TinyCC looks for its support library next to CONFIG_TCCDIR
            // (`{B}/libtcc1.a`), not in the ordinary library search path.
            ("/usr/lib/tcc/libtcc1.a".to_string(), std::fs::read(&self.libtcc1)?),
            ("/usr/lib/libtcc1.a".to_string(), std::fs::read(&self.libtcc1)?),
            ("/usr/lib/libm.a".to_string(), std::fs::read(&self.libm)?),
            ("/usr/lib/crt1.o".to_string(), std::fs::read(&self.crt1)?),
            ("/usr/lib/crti.o".to_string(), std::fs::read(&self.crti)?),
            ("/usr/lib/crtn.o".to_string(), std::fs::read(&self.crtn)?),
            (
                "/usr/share/doc/stoatos-sdk/README.md".to_string(),
                std::fs::read(port_dir().join("README.md"))?,
            ),
        ];
        collect(&util::repo_root().join("userland/libc/include"), "/usr/include", &mut out)?;
        collect(&source_dir().join("include"), "/usr/lib/tcc/include", &mut out)?;
        Ok(out)
    }
}
