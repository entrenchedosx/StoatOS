//! Third-party C software built for StoatOS.
//!
//! Sources are never vendored. Each port pins one official release by URL and
//! SHA-256, downloads it into `build/ext/` on first use, verifies the hash
//! before extracting, and extracts into a directory of its own. The port is then
//! compiled with the same toolchain and C library as native programs. Changes to
//! the upstream sources are not made in place: they would be listed in the
//! port's `README.md` under `userland/ports/<name>/`.

use std::path::{Path, PathBuf};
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
    // Extraction is a plain tar call with the archive named relative to the
    // destination; nothing inside the archive is executed. A drive-letter path
    // makes GNU tar treat it as a remote host, while bsdtar rejects GNU's
    // `--force-local`, so the relative form is the one both accept.
    let archive = tarball.file_name().ok_or("bad archive path")?.to_string_lossy().into_owned();
    let relative = format!("../{archive}");
    util::run(Command::new("tar").current_dir(&tree).args(["-xzf", &relative]))?;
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
pub(crate) fn build_zlib_archive(toolchain: &Toolchain, libc: &Libc) -> Result<(PathBuf, PathBuf)> {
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

/// FreeType 2.7.1 as vendored by the Firefox 52.9esr tree. The library is
/// built from its single-object sources. FreeType's configuration headers are
/// generated into the build directory, so no upstream file is modified: the
/// generated `ftmodule.h` registers only the modules compiled here, and the
/// generated `ftoption.h` disables the optional zlib stream wrapper (WOFF and
/// gzip-compressed fonts are therefore not claimed).
const FREETYPE_TREE: &str = "build/ext/firefox-52.9.0esr/modules/freetype2";

const FREETYPE_SOURCES: &[&str] = &[
    "src/base/ftbase.c",
    "src/base/ftbitmap.c",
    "src/base/ftinit.c",
    "src/base/ftsystem.c",
    "src/base/ftdebug.c",
    "src/truetype/truetype.c",
    "src/sfnt/sfnt.c",
    "src/cff/cff.c",
    "src/psaux/psaux.c",
    "src/psnames/psnames.c",
    "src/pshinter/pshinter.c",
    "src/autofit/autofit.c",
    "src/smooth/smooth.c",
    "src/raster/raster.c",
];

/// Only the modules whose sources are in [`FREETYPE_SOURCES`]. The default
/// list also names BDF, PCF, Type 1, CID, Type 42, PFR and Windows FNT, which
/// this port does not build.
const FREETYPE_MODULES: &str = "\
FT_USE_MODULE( FT_Driver_ClassRec, tt_driver_class )\n\
FT_USE_MODULE( FT_Driver_ClassRec, cff_driver_class )\n\
FT_USE_MODULE( FT_Module_Class, psaux_module_class )\n\
FT_USE_MODULE( FT_Module_Class, psnames_module_class )\n\
FT_USE_MODULE( FT_Module_Class, pshinter_module_class )\n\
FT_USE_MODULE( FT_Module_Class, sfnt_module_class )\n\
FT_USE_MODULE( FT_Module_Class, autofit_module_class )\n\
FT_USE_MODULE( FT_Renderer_Class, ft_smooth_renderer_class )\n\
FT_USE_MODULE( FT_Renderer_Class, ft_raster1_renderer_class )\n";

/// Writes the two configuration headers FreeType expects into the build tree
/// and returns the directory that must come first on the include path.
fn freetype_config(source: &Path) -> Result<PathBuf> {
    let config = out_dir("freetype").join("config");
    let header = config.join("freetype/config");
    std::fs::create_dir_all(&header)?;
    std::fs::write(header.join("ftmodule.h"), FREETYPE_MODULES)?;
    let option = std::fs::read_to_string(source.join("include/freetype/config/ftoption.h"))?;
    // Disable FreeType's own gzip stream: it is only needed for WOFF and
    // compressed PCF, and this port deliberately has no zlib dependency.
    let option = option.replacen("#define FT_CONFIG_OPTION_USE_ZLIB", "/* #define FT_CONFIG_OPTION_USE_ZLIB */", 1);
    std::fs::write(header.join("ftoption.h"), option)?;
    Ok(config)
}

/// Builds FreeType from the Firefox tree into `libfreetype.a` and returns its
/// source directory and archive.
pub fn build_freetype_archive(toolchain: &Toolchain) -> Result<(PathBuf, PathBuf)> {
    let source = util::repo_root().join(FREETYPE_TREE);
    if !source.join("src/base/ftbase.c").is_file() {
        return err(format!(
            "FreeType sources missing at {}; the Firefox source tree is required (build/ext/firefox-52.9.0esr)",
            source.display()
        ));
    }
    let config = freetype_config(&source)?;
    let out = out_dir("freetype");
    let objects = out.join("obj");
    std::fs::create_dir_all(&objects)?;
    let include_dirs = [config, source.join("include")];
    let defines = ["FT2_BUILD_LIBRARY".to_string()];

    let mut archive_members = Vec::new();
    for name in FREETYPE_SOURCES {
        let source = source.join(name);
        let object = objects.join(format!("{}.o", name.replace('/', "-")));
        cbuild::compile(
            toolchain,
            &Compile { source: &source, object: &object, include_dirs: &include_dirs, defines: &defines, strict: false },
        )?;
        archive_members.push(object);
    }
    let archive = out.join("libfreetype.a");
    let _ = std::fs::remove_file(&archive);
    let mut cmd = Command::new(toolchain.ar());
    cmd.arg("rcs").arg(&archive).args(&archive_members);
    util::run(&mut cmd)?;
    println!("FreeType 2.7.1: {} ({} objects)", archive.display(), archive_members.len());
    Ok((source.join("include"), archive))
}

/// `cargo xtask freetype`: builds the port without booting.
pub fn run_freetype() -> Result<()> {
    let toolchain = Toolchain::find()?;
    let (_, archive) = build_freetype_archive(&toolchain)?;
    println!("libfreetype.a: {} bytes", std::fs::metadata(&archive)?.len());
    Ok(())
}

/// HarfBuzz 1.4.1 as vendored by the Firefox 52.9esr tree. The tree carries
/// HarfBuzz's sources but not the UCDN Unicode-data companion, so the four
/// files of `src/hb-ucdn` at the 1.4.1 tag are fetched individually and each
/// verified against the SHA-256 of the official 1.4.1 release tarball. They are
/// downloaded rather than extracted because Windows' bsdtar cannot create one
/// symbolic link present elsewhere in that archive.
const HARFBUZZ_UCDN: &[(&str, &str)] = &[
    ("ucdn.c", "505673b04f34ab2858d87537658340ef89325d37a57e8bed472d1981ac3a6c83"),
    ("ucdn.h", "97bad2118e37707ba098892778a6cd0ba844a642649da2f8ad08c5cc8424833c"),
    ("unicodedata_db.h", "443c72bdb7cd1887a257bbbaf2e004d641da139f9b30c202de386424232d9da5"),
    ("COPYING", "ec20cbe051200fc846caf4dc253cf660e874a2d9e4f3a682e08354b567fae409"),
];

fn fetch_ucdn() -> Result<PathBuf> {
    let dir = ext_dir().join("harfbuzz-1.4.1-ucdn");
    std::fs::create_dir_all(&dir)?;
    for (name, sha256) in HARFBUZZ_UCDN {
        let file = dir.join(name);
        if file.is_file() && util::sha256_hex(&std::fs::read(&file)?) == *sha256 {
            continue;
        }
        let url = format!("https://raw.githubusercontent.com/harfbuzz/harfbuzz/1.4.1/src/hb-ucdn/{name}");
        println!("downloading {url}");
        let partial = dir.join(format!("{name}.partial"));
        util::run(Command::new("curl").args(["-fsSL", "--retry", "3", "-o"]).arg(&partial).arg(&url))?;
        let digest = util::sha256_hex(&std::fs::read(&partial)?);
        if digest != *sha256 {
            let _ = std::fs::remove_file(&partial);
            return err(format!("{url}: SHA-256 is {digest}, expected {sha256} (the download was removed)"));
        }
        std::fs::rename(&partial, &file)?;
    }
    Ok(dir)
}

const HARFBUZZ_TREE: &str = "build/ext/firefox-52.9.0esr/gfx/harfbuzz";

/// Platform back ends for Windows, macOS, GLib, ICU and Graphite2 are not part
/// of this port; neither are the upstream test programs.
const HARFBUZZ_SKIP: &[&str] = &[
    "hb-coretext.cc",
    "hb-directwrite.cc",
    "hb-glib.cc",
    "hb-gobject-structs.cc",
    "hb-graphite2.cc",
    "hb-icu.cc",
    "hb-uniscribe.cc",
    "main.cc",
    "test.cc",
    "test-buffer-serialize.cc",
    "test-size-params.cc",
    "test-would-substitute.cc",
];

/// Builds HarfBuzz and its FreeType bridge into `libharfbuzz.a`. UCDN supplies
/// Unicode general categories, combining classes and scripts; `HB_NO_MT`
/// selects the single-threaded mutex/atomic implementation because a shaping
/// buffer is owned by one caller at a time.
pub fn build_harfbuzz_archive(toolchain: &Toolchain) -> Result<(PathBuf, PathBuf)> {
    let (freetype_include, _) = build_freetype_archive(toolchain)?;
    let source = util::repo_root().join(HARFBUZZ_TREE);
    if !source.join("src/hb-shape.cc").is_file() {
        return err(format!(
            "HarfBuzz sources missing at {}; the Firefox source tree is required (build/ext/firefox-52.9.0esr)",
            source.display()
        ));
    }
    let ucdn = fetch_ucdn()?;
    let src = source.join("src");
    let out = out_dir("harfbuzz");
    let objects = out.join("obj");
    std::fs::create_dir_all(&objects)?;
    let include_dirs = [src.clone(), freetype_include, ucdn.clone()];
    let defines = [
        "HAVE_UCDN=1".to_string(),
        "HAVE_FREETYPE=1".to_string(),
        // `HAVE_OT` selects HarfBuzz's main OpenType shaper (and the shaping
        // data member it uses); `HAVE_FALLBACK` keeps the last-resort shaper.
        "HAVE_OT=1".to_string(),
        "HAVE_FALLBACK=1".to_string(),
        "HB_NO_MT=1".to_string(),
    ];

    let mut files: Vec<PathBuf> = std::fs::read_dir(&src)?
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "cc"))
        .filter(|path| {
            let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
            !HARFBUZZ_SKIP.contains(&name)
        })
        .collect();
    files.sort();
    let mut archive_members = Vec::new();
    // UCDN is a C library used by HarfBuzz's Unicode callbacks.
    let ucdn_object = objects.join("ucdn.o");
    cbuild::compile(
        toolchain,
        &Compile { source: &ucdn.join("ucdn.c"), object: &ucdn_object, include_dirs: &include_dirs, defines: &defines, strict: false },
    )?;
    archive_members.push(ucdn_object);
    for source in &files {
        let object = objects.join(format!("{}.o", source.file_stem().and_then(|stem| stem.to_str()).unwrap_or("harfbuzz")));
        cbuild::compile(toolchain, &Compile { source, object: &object, include_dirs: &include_dirs, defines: &defines, strict: false })?;
        archive_members.push(object);
    }
    let archive = out.join("libharfbuzz.a");
    let _ = std::fs::remove_file(&archive);
    let mut cmd = Command::new(toolchain.ar());
    cmd.arg("rcs").arg(&archive).args(&archive_members);
    util::run(&mut cmd)?;
    println!("HarfBuzz 1.4.1: {} ({} objects, UCDN bundled)", archive.display(), archive_members.len());
    Ok((src, archive))
}

/// `cargo xtask harfbuzz`: builds both text libraries without booting.
pub fn run_harfbuzz() -> Result<()> {
    let toolchain = Toolchain::find()?;
    let (_, archive) = build_harfbuzz_archive(&toolchain)?;
    println!("libharfbuzz.a: {} bytes", std::fs::metadata(&archive)?.len());
    Ok(())
}

/// Builds the native FreeType + HarfBuzz demonstration against both real
/// static libraries. The demo is a normal StoatOS C program: the C library
/// supplies file and memory services, and the kernel's GUI syscalls supply the
/// window and its pixels.
pub fn build_fontdemo(toolchain: &Toolchain, libc: &Libc) -> Result<(String, PathBuf)> {
    let (freetype_include, freetype) = build_freetype_archive(toolchain)?;
    let (harfbuzz_include, harfbuzz) = build_harfbuzz_archive(toolchain)?;
    let source = util::repo_root().join("userland/programs/fontdemo.c");
    let object = out_dir("fontdemo").join("fontdemo.o");
    let include_dirs = [util::repo_root().join("userland/programs"), freetype_include, harfbuzz_include];
    cbuild::compile(toolchain, &Compile { source: &source, object: &object, include_dirs: &include_dirs, defines: &[], strict: false })?;
    let elf = cbuild::link(
        toolchain,
        libc,
        // The loader caps a user stack at 512 KiB (stoat-elf::MAX_STACK_BYTES).
        // The shaper and rasterizer use heap buffers, so this is ample.
        &LinkSpec { name: "fontdemo", objects: &[object, harfbuzz, freetype], stack_kib: 512 },
    )?;
    Ok(("fontdemo".to_string(), elf))
}

/// `cargo xtask fontdemo`: builds the demo and reports its size.
pub fn run_fontdemo() -> Result<()> {
    let toolchain = Toolchain::find()?;
    let libc = cbuild::build_libc(&toolchain)?;
    let (name, elf) = build_fontdemo(&toolchain, &libc)?;
    println!("{name}: {} ({} bytes)", elf.display(), std::fs::metadata(&elf)?.len());
    Ok(())
}

/// Builds the C bridge Stoat Notes uses and stages it with both archives in
/// one directory. `crates/stoat-text/build.rs` receives that directory as
/// `STOATOS_TEXT_NATIVE_DIR` and passes the three inputs to the Rust link.
///
/// The bridge is compiled like every other C program in the repository: the
/// same freestanding target, code model and warning policy as fontdemo. No
/// font parser is added to the kernel and no source file is modified.
/// ICU 58's bidi engine, as vendored by the Firefox 52.9esr tree. Only the
/// files UAX #9 needs are built: `ubidi.c` and its line/paragraph helpers, the
/// bidi property trie (with the pregenerated `ubidi_props_data.h`), general
/// categories from `uchar.c`, its trie reader, the UTF-8 safe-body helpers and
/// ICU's allocator wrappers. `ustring.cpp` (the whole UnicodeString class) is
/// replaced by the two length helpers in `tt_shim.c`.
const ICU_COMMON: &str = "build/ext/firefox-52.9.0esr/intl/icu/source/common";
const ICU_BIDI_C: &[&str] = &["ubidi", "ubidiln", "ubidi_props", "ubidiwrt", "uchar", "utf_impl", "cmemory"];
const ICU_BIDI_CXX: &[&str] = &["utrie2"];

/// Builds the shared Stoat Type library (`libstoattext.a`): the public C ABI,
/// ICU's bidi engine and the native text bridge, plus staged copies of the
/// FreeType/HarfBuzz/C++/libc archives that the Rust link rule names.
///
/// The library is the same one every application uses; only its glyph cache and
/// face list are per process. `cargo xtask notes-text` links this archive, and
/// so does the text test suite.
pub fn build_stoat_text(toolchain: &Toolchain) -> Result<PathBuf> {
    let (freetype_include, freetype) = build_freetype_archive(toolchain)?;
    let (harfbuzz_include, harfbuzz) = build_harfbuzz_archive(toolchain)?;
    // FreeType's stream object references the C library's stdio and setjmp
    // entry points even when every face is opened from memory. The project's
    // libc supplies them; its malloc is pre-empted by the bridge's allocator.
    let libc = cbuild::build_libc(toolchain)?;
    let cxx = libc
        .cxx
        .as_ref()
        .ok_or("the shaped Notes build needs the C++ runtime (libcxx.a); fetch the pinned LLVM sources with `cargo xtask fetch-libcxx`")?;
    let root = util::repo_root();
    let icu = root.join(ICU_COMMON);
    if !icu.join("ubidi.c").is_file() {
        return err(format!("ICU bidi sources missing at {}; the Firefox source tree is required", icu.display()));
    }
    let out = out_dir("stoat-text");
    let objects = out.join("obj");
    std::fs::create_dir_all(&objects)?;
    let include_dirs = [root.join("userland/text"), freetype_include, harfbuzz_include, icu.clone()];
    let mut members = Vec::new();
    for name in ["stoat_text", "tt_bidi", "tt_shim"] {
        let object = objects.join(format!("{name}.o"));
        let source = root.join(format!("userland/text/{name}.c"));
        cbuild::compile(
            toolchain,
            &Compile { source: &source, object: &object, include_dirs: &include_dirs, defines: &[], strict: false },
        )?;
        members.push(object);
    }
    for name in ICU_BIDI_C {
        let object = objects.join(format!("icu-{name}.o"));
        cbuild::compile(
            toolchain,
            &Compile {
                source: &icu.join(format!("{name}.c")),
                object: &object,
                include_dirs: std::slice::from_ref(&icu),
                defines: &[],
                strict: false,
            },
        )?;
        members.push(object);
    }
    for name in ICU_BIDI_CXX {
        let object = objects.join(format!("icu-{name}.o"));
        cbuild::compile_bare_cxx(
            toolchain,
            &Compile {
                source: &icu.join(format!("{name}.cpp")),
                object: &object,
                include_dirs: std::slice::from_ref(&icu),
                defines: &[],
                strict: false,
            },
        )?;
        members.push(object);
    }
    let archive = out.join("libstoattext.a");
    let _ = std::fs::remove_file(&archive);
    let mut cmd = Command::new(toolchain.ar());
    cmd.arg("rcs").arg(&archive).args(&members);
    util::run(&mut cmd)?;
    // Stage copies so the directory is a self-contained link input set and a
    // later archive rebuild cannot leave the Rust build with a stale mix.
    std::fs::copy(&harfbuzz, out.join("libharfbuzz.a"))?;
    std::fs::copy(&freetype, out.join("libfreetype.a"))?;
    std::fs::copy(cxx, out.join("libcxx.a"))?;
    std::fs::copy(&libc.archive, out.join("libc.a"))?;
    println!(
        "Stoat Type library: {} ({} KiB, {} objects, ICU bidi 58)",
        archive.display(),
        std::fs::metadata(&archive)?.len() / 1024,
        members.len()
    );
    Ok(out)
}

/// Everything a C program needs to link against the shared text library.
/// Returned as individual link inputs in dependency order.
pub fn stoat_text_link_inputs(toolchain: &Toolchain) -> Result<(PathBuf, Vec<PathBuf>)> {
    let out = build_stoat_text(toolchain)?;
    let inputs = ["libstoattext.a", "libharfbuzz.a", "libfreetype.a", "libcxx.a", "libc.a"].iter().map(|name| out.join(name)).collect();
    Ok((util::repo_root().join("userland/text"), inputs))
}

/// `cargo xtask stoat-text`: builds the bridge without booting.
pub fn run_stoat_text() -> Result<()> {
    let toolchain = Toolchain::find()?;
    let out = build_stoat_text(&toolchain)?;
    println!("native text inputs: {}", out.display());
    Ok(())
}

/// libpng as vendored by the Firefox source tree (`media/libpng`, upstream
/// libpng 1.6.26 with Mozilla's APNG patch). The files are compiled exactly as
/// they are: no source patch is applied for StoatOS.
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
