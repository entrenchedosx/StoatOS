//! Third-party C software built for TigerOS.
//!
//! Sources are never vendored. Each port pins one official release by URL and
//! SHA-256, downloads it into `build/ext/` on first use, verifies the hash
//! before extracting, and extracts into a directory of its own. The port is then
//! compiled with the same toolchain and C library as native programs. Changes to
//! the upstream sources are not made in place: they would be listed in the
//! port's `README.md` under `userland/ports/<name>/`.

use std::path::PathBuf;
use std::process::Command;

use crate::cbuild::{self, Compile, Libc, LinkSpec, Toolchain};
use crate::util::{self, Result, err};

struct Release {
    name: &'static str,
    version: &'static str,
    url: &'static str,
    /// The SHA-256 of the tarball as published by the project at its download page.
    sha256: &'static str,
}

const ZLIB: Release = Release {
    name: "zlib",
    version: "1.4",
    url: "https://zlib.net/zlib-1.4.tar.gz",
    sha256: "02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584",
};

fn ext_dir() -> PathBuf {
    util::build_dir().join("ext")
}

/// Downloads (if needed), verifies and extracts a release; returns the
/// directory holding its top-level source tree.
fn fetch(release: &Release) -> Result<PathBuf> {
    let tree = ext_dir().join(format!("{}-{}", release.name, release.version));
    let marker = tree.join(format!("{}-{}", release.name, release.version));
    if marker.is_dir() {
        return Ok(marker);
    }
    std::fs::create_dir_all(ext_dir())?;
    let tarball = ext_dir().join(format!("{}-{}.tar.gz", release.name, release.version));
    if !tarball.is_file() {
        println!("downloading {}", release.url);
        let partial = tarball.with_extension("gz.partial");
        util::run(Command::new("curl").args(["-fsSL", "--retry", "3", "-o"]).arg(&partial).arg(release.url))?;
        std::fs::rename(&partial, &tarball)?;
    }
    let digest = util::sha256_hex(&std::fs::read(&tarball)?);
    if digest != release.sha256 {
        // A file that does not match its published hash is not extracted, and
        // not kept where a later run could trust it.
        let _ = std::fs::remove_file(&tarball);
        return err(format!("{}: SHA-256 is {digest}, expected {} (the download was removed)", release.url, release.sha256));
    }
    let _ = std::fs::remove_dir_all(&tree);
    std::fs::create_dir_all(&tree)?;
    // Extraction is a plain tar call with the archive and destination passed as
    // arguments; nothing inside the archive is executed.
    util::run(Command::new("tar").arg("-xzf").arg(&tarball).arg("-C").arg(&tree))?;
    if !marker.is_dir() {
        return err(format!("{} did not unpack to {}", tarball.display(), marker.display()));
    }
    println!("{} {} verified (sha256 {}) and extracted to {}", release.name, release.version, release.sha256, marker.display());
    Ok(marker)
}

fn out_dir(name: &str) -> PathBuf {
    cbuild::output_dir().join("ports").join(name)
}

/// zlib's own sources: the library without its optional assembler variants.
const ZLIB_SOURCES: &[&str] = &[
    "adler32", "compress", "crc32", "deflate", "gzclose", "gzlib", "gzread", "gzwrite", "infback", "inffast", "inflate", "inftrees",
    "trees", "uncompr", "zutil",
];

/// Build flags only; no zlib source file is modified.
const ZLIB_DEFINES: &[&str] = &["HAVE_UNISTD_H=1", "HAVE_STDARG_H=1", "HAVE_VSNPRINTF=1"];

/// Compiles zlib's library into `libz.a` and returns its source directory and
/// the archive. The archive is shared with other ports (libpng links zlib), so
/// it is built separately from zlib's own test programs.
fn build_zlib_archive(toolchain: &Toolchain, libc: &Libc) -> Result<(PathBuf, PathBuf)> {
    let _ = libc; // the C library flags come from `toolchain`; kept for symmetry
    let source = fetch(&ZLIB)?;
    let out = out_dir("zlib");
    let objects = out.join("obj");
    std::fs::create_dir_all(&objects)?;
    let defines: Vec<String> = ZLIB_DEFINES.iter().map(|d| d.to_string()).collect();
    let include_dirs = [source.clone()];

    let mut archive_members = Vec::new();
    let failures: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = ZLIB_SOURCES
            .iter()
            .map(|name| {
                let (source, objects, defines, include_dirs) = (&source, &objects, &defines, &include_dirs);
                let object = objects.join(format!("{name}.o"));
                archive_members.push(object.clone());
                scope.spawn(move || {
                    let file = source.join(format!("{name}.c"));
                    cbuild::compile(toolchain, &Compile { source: &file, object: &object, include_dirs, defines, strict: false })
                        .map_err(|e| e.to_string())
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().expect("compile thread").err()).collect()
    });
    if !failures.is_empty() {
        return err(failures.join("\n"));
    }
    let archive = out.join("libz.a");
    let _ = std::fs::remove_file(&archive);
    let mut cmd = Command::new(toolchain.ar());
    cmd.arg("rcs").arg(&archive).args(&archive_members);
    util::run(&mut cmd)?;
    Ok((source, archive))
}

fn build_zlib(toolchain: &Toolchain, libc: &Libc) -> Result<Vec<(String, PathBuf)>> {
    let (source, archive) = build_zlib_archive(toolchain, libc)?;
    let out = out_dir("zlib");
    let objects = out.join("obj");
    let defines: Vec<String> = ZLIB_DEFINES.iter().map(|d| d.to_string()).collect();
    let include_dirs = [source.clone()];

    let mut programs = Vec::new();
    for (program, file, stack_kib) in [("zlib-example", "test/example.c", 192), ("minigzip", "test/minigzip.c", 192)] {
        let object = objects.join(format!("{program}.o"));
        let file: PathBuf = source.join(file);
        cbuild::compile(
            toolchain,
            &Compile { source: &file, object: &object, include_dirs: &include_dirs, defines: &defines, strict: false },
        )?;
        let elf = cbuild::link(toolchain, libc, &LinkSpec { name: program, objects: &[object, archive.clone()], stack_kib })?;
        programs.push((cbuild::image_name(program), elf));
    }
    Ok(programs)
}

/// libpng as vendored by the Firefox source tree (`media/libpng`, upstream
/// libpng 1.6.26 with Mozilla's APNG patch). The files are compiled exactly as
/// they are: no source patch is applied for TigerOS.
const LIBPNG_TREE: &str = "build/ext/firefox-52.9.0esr/media/libpng";

const LIBPNG_SOURCES: &[&str] = &[
    "png", "pngerror", "pngget", "pngmem", "pngpread", "pngread", "pngrio", "pngrtran", "pngrutil", "pngset", "pngtrans", "pngwio",
    "pngwrite", "pngwtran", "pngwutil",
];

/// Builds libpng and its guest test. `pnglibconf.h` in the Firefox tree leaves
/// the ARM NEON and Intel SSE code paths disabled unless Mozilla's own build
/// defines its `MOZ_PNG_*` switches, so the portable C sources are what this
/// builds. `FT_CONFIG_OPTION_USE_PNG` selects the sequential-read configuration
/// that the vendored `pnglibconf.h` provides for FreeType consumers; without it
/// only Firefox's progressive-reader API is declared. No source file is changed.
pub fn build_libpng(toolchain: &Toolchain, libc: &Libc) -> Result<(String, PathBuf)> {
    let source = util::repo_root().join(LIBPNG_TREE);
    if !source.join("png.c").is_file() {
        return err(format!(
            "libpng sources missing at {}; the Firefox source tree is required (build/ext/firefox-52.9.0esr)",
            source.display()
        ));
    }
    let (zlib_source, zlib_archive) = build_zlib_archive(toolchain, libc)?;
    let out = out_dir("libpng");
    let objects = out.join("obj");
    std::fs::create_dir_all(&objects)?;
    let include_dirs = [source.clone(), zlib_source];
    let defines: Vec<String> = vec!["FT_CONFIG_OPTION_USE_PNG=1".to_string()];

    let mut archive_members = Vec::new();
    let failures: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = LIBPNG_SOURCES
            .iter()
            .map(|name| {
                let (source, objects, defines, include_dirs) = (&source, &objects, &defines, &include_dirs);
                let object = objects.join(format!("{name}.o"));
                archive_members.push(object.clone());
                scope.spawn(move || {
                    let file = source.join(format!("{name}.c"));
                    cbuild::compile(toolchain, &Compile { source: &file, object: &object, include_dirs, defines, strict: false })
                        .map_err(|e| e.to_string())
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().expect("compile thread").err()).collect()
    });
    if !failures.is_empty() {
        return err(failures.join("\n"));
    }
    let archive = out.join("libpng.a");
    let _ = std::fs::remove_file(&archive);
    let mut cmd = Command::new(toolchain.ar());
    cmd.arg("rcs").arg(&archive).args(&archive_members);
    util::run(&mut cmd)?;

    let program = util::repo_root().join("userland/programs/rt-png.c");
    let object = objects.join("rt-png.o");
    let test_includes = [source.clone(), util::repo_root().join("userland/rt")];
    cbuild::compile(
        toolchain,
        &Compile { source: &program, object: &object, include_dirs: &test_includes, defines: &defines, strict: true },
    )?;
    let elf = cbuild::link(toolchain, libc, &LinkSpec { name: "rt-png", objects: &[object, archive, zlib_archive], stack_kib: 512 })?;
    Ok(("c-rt-png".to_string(), elf))
}

/// `cargo xtask libpng`: builds the port without booting, so its compile errors
/// are visible on their own. The guest run is part of `firefox-runtime`.
pub fn run_libpng() -> Result<()> {
    let toolchain = Toolchain::find()?;
    let libc = cbuild::build_libc(&toolchain)?;
    let (name, elf) = build_libpng(&toolchain, &libc)?;
    println!("{name}: {} ({} bytes)", elf.display(), std::fs::metadata(&elf)?.len());
    Ok(())
}

/// Builds every ported program and returns `(image name, ELF)` pairs.
pub fn build_all(toolchain: &Toolchain, libc: &Libc) -> Result<Vec<(String, PathBuf)>> {
    build_zlib(toolchain, libc)
}

/// `cargo xtask cports`: builds the ported programs and reports their sizes.
pub fn run() -> Result<()> {
    let toolchain = Toolchain::find()?;
    let libc = cbuild::build_libc(&toolchain)?;
    for (name, elf) in build_all(&toolchain, &libc)? {
        println!("{name}: {} ({} bytes)", elf.display(), std::fs::metadata(&elf)?.len());
    }
    Ok(())
}
