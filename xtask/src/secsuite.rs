//! `cargo xtask secsuite`: the StoatOS security tool collection.
//!
//! Builds genuine upstream releases with the StoatOS C toolchain, packages and
//! signs each as its own `.sapp`, and proves in a guest that every tool installs
//! from the signed catalogue, runs on a controlled fixture, survives a reboot and
//! uninstalls. Sources are pinned by URL and SHA-256 and extracted under
//! `build/ext/secsuite`; nothing is vendored except XORSearch, whose single C file
//! has no release archive of its own.
//!
//! The tools and the question each answers:
//!
//! * **ssdeep 2.13** - fuzzy hashing. Two files that are similar but not equal
//!   (a repacked binary, a modified document) get similar digests, so a sample
//!   can be correlated with a known family without exact-match hashes.
//! * **foremost 1.5.7** - file carving. Recovers files from an image or a raw
//!   blob by their headers and footers, the first step on a disk that has lost
//!   its directory entries.
//! * **pngcheck 3.0.3** - PNG structure and CRC validation. A malformed image is
//!   often the delivery vehicle for an exploit; this reports the exact chunk and
//!   field that is wrong instead of guessing.
//! * **argon2 (20190702)** - the Password Hashing Competition winner. Derives and
//!   verifies memory-hard password hashes, so stored credentials can be audited
//!   with the algorithm modern systems actually use.
//! * **XORSearch 1.11.4** - deobfuscation. Brute-forces XOR, ROL, ROT, SHIFT and
//!   ADD keys to find a hidden string or an embedded executable, which is how
//!   most script droppers hide their next stage.
//! * **xxhsum 0.8.2** - fast non-cryptographic hashing and checksum manifests
//!   (XXH32, XXH64, XXH3), for triaging large sets and spotting changed bytes.
//! * **jhead 3.08** - JPEG/EXIF metadata inspection: camera make and model,
//!   capture time, GPS and IPTC, the headers that survive re-encoding.
//! * **dump-pe 2.1.1** - PE32/PE32+ structural analysis from pe-parse: headers,
//!   sections, imports, exports, relocations and entry-point bytes.
//! * **rhash 1.4.5** - many digests (MD5, SHA-1/2/3, BLAKE2, CRC32) and hash-file
//!   verification, so a copied artefact can be proved to match its manifest.
//! * **cstool 5.0.3** - x86/x86-64 disassembly with Capstone, turning shellcode
//!   bytes into mnemonics and operands instead of an opaque blob.
//!
//! Upstream adaptations are made at build time and nowhere else:
//!
//! * `foremost` declares `extern int errno` in `api.c`, which conflicts with the
//!   thread-local errno this C library provides (glibc hides the difference
//!   behind a macro). That one redundant declaration is removed from the copy
//!   compiled here; the rest of the source is untouched.
//! * XORSearch includes `<unistd.h>` only on platforms its Makefile detects, so
//!   the header is force-included. ssdeep's directory walker is likewise given
//!   `<dirent.h>`.
//! * pe-parse compiles its Windows-only `unicode_winapi.cpp` unconditionally;
//!   that file is excluded, and `PEPARSE_VERSION` (normally a CMake definition)
//!   is supplied from the upstream `VERSION` file. `dump-pe` also gets a
//!   C-linkage declaration for `main`, as the freestanding C++ target mangles
//!   it otherwise.
//! * jhead's `mktemp` use and utility includes are handled by the C library and
//!   force-included headers; no jhead source line changes.
//!
//! These are listed in `docs/SECURITY_SUITE.md`.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cbuild::{self, Compile, Libc, LinkSpec, Toolchain};
use crate::util::{self, Result};

const PACKAGES: &str = "/usr/share/packages";
const FIXTURES: &str = "/usr/share/security";
const INDEX: &str = "/usr/share/stoatpkg/index";
const APPS: &str = "/home/stoat/Applications";

struct Release {
    name: &'static str,
    version: &'static str,
    url: &'static str,
    /// The SHA-256 of the exact archive at `url`.
    sha256: &'static str,
}

const SSDEEP: Release = Release {
    name: "ssdeep",
    version: "2.13",
    url: "https://github.com/ssdeep-project/ssdeep/releases/download/release-2.13/ssdeep-2.13.tar.gz",
    sha256: "6e4ca94457cb50ff3343d4dd585473817a461a55a666da1c5a74667924f0f8c5",
};

/// Pinned to the commit, not the moving `master` branch: the archive of a commit
/// never changes, so the checksum keeps its meaning.
const FOREMOST: Release = Release {
    name: "foremost",
    version: "1.5.7",
    url: "https://github.com/korczis/foremost/archive/9b2ccf2a6d924e7a57971af6b92e6a287d28efb1.tar.gz",
    sha256: "17a2492fb8226264aca5090e7e39c2db3c062fd4124031b7d0333b02294c6514",
};

const PNGCHECK: Release = Release {
    name: "pngcheck",
    version: "3.0.3",
    url: "https://github.com/pnggroup/pngcheck/archive/refs/tags/v3.0.3.tar.gz",
    sha256: "945ff746e04139cc062f87082d005877d9de4e8483350bd4a31f2f0c0e04c9cd",
};

const ARGON2: Release = Release {
    name: "argon2",
    version: "20190702",
    url: "https://github.com/P-H-C/phc-winner-argon2/archive/refs/tags/20190702.tar.gz",
    sha256: "daf972a89577f8772602bf2eb38b6a3dd3d922bf5724d45e7f9589b5e830442c",
};

const XORSEARCH_VERSION: &str = "1.11.4";

const XXHASH: Release = Release {
    name: "xxhash",
    version: "0.8.2",
    url: "https://github.com/Cyan4973/xxHash/archive/refs/tags/v0.8.2.tar.gz",
    sha256: "baee0c6afd4f03165de7a4e67988d16f0f2b257b51d0e3cb91909302a26a79c4",
};

const JHEAD: Release = Release {
    name: "jhead",
    version: "3.08",
    url: "https://github.com/Matthias-Wandel/jhead/archive/refs/tags/3.08.tar.gz",
    sha256: "999a81b489c7b2a7264118f194359ecf4c1b714996a2790ff6d5d2f3940f1e9f",
};

const RHASH: Release = Release {
    name: "rhash",
    version: "1.4.5",
    url: "https://github.com/rhash/RHash/archive/refs/tags/v1.4.5.tar.gz",
    sha256: "6db837e7bbaa7c72c5fd43ca5af04b1d370c5ce32367b9f6a1f7b49b2338c09a",
};

const PE_PARSE: Release = Release {
    name: "pe-parse",
    version: "2.1.1",
    url: "https://github.com/trailofbits/pe-parse/archive/refs/tags/v2.1.1.tar.gz",
    sha256: "74c4012274e6e15128a8cf4453f63bb11155bcc14ad56ca7594a259ae8ae0202",
};

const CAPSTONE: Release = Release {
    name: "capstone",
    version: "5.0.3",
    url: "https://github.com/capstone-engine/capstone/archive/refs/tags/5.0.3.tar.gz",
    sha256: "3970c63ca1f8755f2c8e69b41432b710ff634f1b45ee4e5351defec4ec8e1753",
};

const PASSWDQC: Release = Release {
    name: "passwdqc",
    version: "2.0.3",
    url: "https://www.openwall.com/passwdqc/passwdqc-2.0.3.tar.gz",
    sha256: "53b0f4bc49369f06195e9e13abb6cff352d5acb79e861004ec95973896488cf4",
};

const BEARSSL: Release = Release {
    name: "bearssl",
    version: "0.6",
    url: "https://www.bearssl.org/bearssl-0.6.tar.gz",
    sha256: "6705bba1714961b41a728dfc5debbe348d2966c117649392f8c8139efc83ff14",
};

/// Offline pcap inspection is written for StoatOS rather than ported; the
/// source lives in `userland/ports/stoat-pcap` with its licence and rationale.
const STOAT_PCAP_VERSION: &str = "1.0.0";

/// First-party digest/manifest and PNG mutation tools, with their sources and
/// licences under `userland/ports/`.
const STOAT_HASH_VERSION: &str = "1.0.0";
const STOAT_FUZZ_VERSION: &str = "1.0.0";

fn abi() -> (u32, u32) {
    (stoat_protocol::abi::ABI_MAJOR, stoat_protocol::abi::ABI_MINOR)
}

fn ext_dir() -> PathBuf {
    util::build_dir().join("ext/secsuite")
}

/// Downloads, verifies and extracts one release. A tree without the marker for
/// the expected checksum is rebuilt, so a half-extracted archive never compiles.
fn fetch(release: &Release) -> Result<PathBuf> {
    let tree = ext_dir().join(format!("{}-{}", release.name, release.version));
    let marker = tree.join(".source-sha256");
    if marker.is_file() && std::fs::read_to_string(&marker).unwrap_or_default().trim() == release.sha256 {
        return Ok(tree);
    }
    std::fs::create_dir_all(ext_dir())?;
    let tarball = ext_dir().join(format!("{}-{}.tar.gz", release.name, release.version));
    if !tarball.is_file() || util::sha256_hex(&std::fs::read(&tarball)?) != release.sha256 {
        println!("downloading {}", release.url);
        let partial = PathBuf::from(format!("{}.partial", tarball.display()));
        let mut curl = Command::new("curl");
        curl.args(["-fsSL", "--retry", "3", "-o"]).arg(&partial).arg(release.url);
        util::run(&mut curl)?;
        let digest = util::sha256_hex(&std::fs::read(&partial)?);
        if digest != release.sha256 {
            let _ = std::fs::remove_file(&partial);
            return util::err(format!("{}: SHA-256 is {digest}, expected {} (the download was removed)", release.url, release.sha256));
        }
        std::fs::rename(&partial, &tarball)?;
    }
    let _ = std::fs::remove_dir_all(&tree);
    std::fs::create_dir_all(&tree)?;
    let slashed = |path: &Path| path.to_string_lossy().replace('\\', "/");
    let mut tar = Command::new("tar");
    tar.arg("-xzf").arg(slashed(&tarball)).arg("--strip-components=1").arg("-C").arg(slashed(&tree));
    util::run(&mut tar)?;
    std::fs::write(&marker, release.sha256)?;
    Ok(tree)
}

/// Files with one of `extensions`, in a stable order.
fn sources(dir: &Path, extensions: &[&str]) -> Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| extensions.contains(&extension)))
        .collect();
    files.sort();
    Ok(files)
}

fn compile_objects(
    toolchain: &Toolchain,
    files: &[PathBuf],
    objects: &Path,
    includes: &[PathBuf],
    defines: &[String],
    extra: &[String],
) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(objects)?;
    let mut compiled = Vec::new();
    for source in files {
        let name =
            source.file_name().and_then(|name| name.to_str()).ok_or_else(|| format!("non-UTF-8 source name: {}", source.display()))?;
        let object = objects.join(format!("{name}.o"));
        cbuild::compile_with_flags(toolchain, &Compile { source, object: &object, include_dirs: includes, defines, strict: false }, extra)?;
        compiled.push(object);
    }
    Ok(compiled)
}

fn link(toolchain: &Toolchain, libc: &Libc, name: &str, objects: &mut Vec<PathBuf>, stack_kib: u64, cxx: bool) -> Result<PathBuf> {
    if cxx {
        let runtime = libc.cxx.clone().ok_or("this port needs the C++ runtime; run `cargo xtask fetch-libcxx` first")?;
        objects.push(runtime);
    }
    objects.push(libc.archive.clone());
    cbuild::link(toolchain, libc, &LinkSpec { name, objects: objects.as_slice(), stack_kib })
}

/// ssdeep 2.13: context-triggered piecewise hashes and edit-distance matching.
fn build_ssdeep(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let source = fetch(&SSDEEP)?;
    let out = util::build_dir().join("secsuite/ssdeep");
    // `sample.c` is a demonstration of the library with its own `main`; the
    // command-line tool is `main.cpp`. Linking both would be ambiguous.
    let files: Vec<PathBuf> =
        sources(&source, &["cpp", "c"])?.into_iter().filter(|path| path.file_name().is_some_and(|name| name != "sample.c")).collect();
    if files.is_empty() {
        return util::err("the ssdeep archive holds no sources");
    }
    let defines = vec![String::from("VERSION=\"2.13\"")];
    let extra: Vec<String> = ["-w", "-include", "dirent.h"].iter().map(|flag| flag.to_string()).collect();
    // On a freestanding C++ target Clang mangles `main` like any other
    // function, but the startup code calls it by its C name. Declaring it with
    // C linkage before the definition gives the definition that linkage; no
    // source line changes.
    let (entry, rest): (Vec<PathBuf>, Vec<PathBuf>) =
        files.into_iter().partition(|path| path.file_name().is_some_and(|name| name == "main.cpp"));
    if entry.is_empty() {
        return util::err("ssdeep has no main.cpp");
    }
    let header = out.join("entry-c-linkage.h");
    std::fs::write(&header, "extern \"C\" int main(int, char **);\n")?;
    let mut objects = compile_objects(toolchain, &rest, &out, std::slice::from_ref(&source), &defines, &extra)?;
    let mut entry_extra = extra.clone();
    entry_extra.push(String::from("-include"));
    entry_extra.push(header.to_string_lossy().into_owned());
    objects.extend(compile_objects(toolchain, &entry, &out, std::slice::from_ref(&source), &defines, &entry_extra)?);
    link(toolchain, libc, "ssdeep", &mut objects, 512, true)
}

/// foremost 1.5.7: header/footer file carving.
fn build_foremost(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let source = fetch(&FOREMOST)?;
    let out = util::build_dir().join("secsuite/foremost");
    std::fs::create_dir_all(&out)?;
    // The upstream file declares `extern int errno`, which cannot coexist with
    // this C library's thread-local errno. The declaration is redundant; the
    // definition and every use are unchanged.
    let api = std::fs::read_to_string(source.join("api.c"))?;
    let redundant = |line: &&str| line.split_whitespace().collect::<Vec<_>>() == ["extern", "int", "errno;"];
    let patched: String = api.lines().filter(|line| !redundant(line)).collect::<Vec<_>>().join("\n");
    let patched_path = out.join("api.c");
    std::fs::write(&patched_path, format!("{patched}\n"))?;
    let mut files = sources(&source, &["c"])?;
    for file in &mut files {
        if file.ends_with("api.c") {
            *file = patched_path.clone();
        }
    }
    let defines = vec![format!("VERSION=\"{}\"", FOREMOST.version)];
    let extra: Vec<String> = ["-w", "-fcommon"].iter().map(|flag| flag.to_string()).collect();
    let mut objects = compile_objects(toolchain, &files, &out.join("obj"), &[source], &defines, &extra)?;
    link(toolchain, libc, "foremost", &mut objects, 256, false)
}

/// pngcheck 3.0.3: chunk-by-chunk PNG validation, with zlib for compressed chunks.
fn build_pngcheck(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let source = fetch(&PNGCHECK)?;
    let (zlib_source, zlib) = crate::cports::build_zlib_archive(toolchain, libc)?;
    let out = util::build_dir().join("secsuite/pngcheck");
    let files = vec![source.join("pngcheck.c")];
    if !files[0].is_file() {
        return util::err("the pngcheck archive holds no pngcheck.c");
    }
    let defines = vec![String::from("USE_ZLIB=1")];
    let extra: Vec<String> = ["-w", "-include", "unistd.h"].iter().map(|flag| flag.to_string()).collect();
    let mut objects = compile_objects(toolchain, &files, &out, &[source, zlib_source], &defines, &extra)?;
    objects.push(zlib);
    link(toolchain, libc, "pngcheck", &mut objects, 256, false)
}

/// argon2 20190702: the reference implementation of the Password Hashing
/// Competition winner. Threads are disabled at build time (`ARGON2_NO_THREADS`)
/// because this build is single-lane; the algorithm is unchanged.
fn build_argon2(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let source = fetch(&ARGON2)?;
    let out = util::build_dir().join("secsuite/argon2");
    let files: Vec<PathBuf> =
        ["src/argon2.c", "src/core.c", "src/encoding.c", "src/ref.c", "src/thread.c", "src/blake2/blake2b.c", "src/run.c"]
            .iter()
            .map(|file| source.join(file))
            .collect();
    for file in &files {
        if !file.is_file() {
            return util::err(format!("the argon2 archive is missing {}", file.display()));
        }
    }
    let includes = vec![source.join("include"), source.join("src")];
    let defines = vec![String::from("ARGON2_NO_THREADS=1")];
    let mut objects = compile_objects(toolchain, &files, &out, &includes, &defines, &[String::from("-w")])?;
    link(toolchain, libc, "argon2", &mut objects, 256, false)
}

fn xorsearch_source() -> PathBuf {
    util::repo_root().join("userland/ports/xorsearch/XORSearch.c")
}

/// XORSearch 1.11.4: brute-force the encoding of a hidden string.
fn build_xorsearch(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let source = xorsearch_source();
    if !source.is_file() {
        return util::err(format!("XORSearch source missing at {}", source.display()));
    }
    let out = util::build_dir().join("secsuite/xorsearch");
    let include = source.parent().ok_or("bad XORSearch path")?.to_path_buf();
    let defines = vec![format!("VERSION=\"{XORSEARCH_VERSION}\"")];
    let extra: Vec<String> = ["-w", "-include", "unistd.h"].iter().map(|flag| flag.to_string()).collect();
    let mut objects = compile_objects(toolchain, &[source], &out, &[include], &defines, &extra)?;
    link(toolchain, libc, "xorsearch", &mut objects, 256, false)
}

/// xxHash 0.8.2: the reference xxhsum CLI. The dispatcher is deliberately not
/// built: this system is x86-64 only, so the plain SSE2/portable code paths are
/// the correct ones and the CLI does not need runtime CPU dispatch.
fn build_xxhsum(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let source = fetch(&XXHASH)?;
    let out = util::build_dir().join("secsuite/xxhsum");
    let files: Vec<PathBuf> =
        ["xxhash.c", "cli/xxhsum.c", "cli/xsum_os_specific.c", "cli/xsum_output.c", "cli/xsum_sanity_check.c", "cli/xsum_bench.c"]
            .iter()
            .map(|file| source.join(file))
            .collect();
    for file in &files {
        if !file.is_file() {
            return util::err(format!("the xxHash archive is missing {}", file.display()));
        }
    }
    let includes = [source.clone(), source.join("cli")];
    let mut objects = compile_objects(toolchain, &files, &out, &includes, &[], &[String::from("-w")])?;
    link(toolchain, libc, "xxhsum", &mut objects, 256, false)
}

/// jhead 3.08: EXIF/IPTC/JPEG header inspection. `mktemp` is supplied by this C
/// library; no jhead logic changes.
fn build_jhead(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let source = fetch(&JHEAD)?;
    let out = util::build_dir().join("secsuite/jhead");
    let files: Vec<PathBuf> =
        sources(&source, &["c"])?.into_iter().filter(|path| path.file_name().is_some_and(|name| name != "myglob.c")).collect();
    if files.is_empty() {
        return util::err("the jhead archive holds no sources");
    }
    let mut objects = compile_objects(toolchain, &files, &out, &[source], &[], &[String::from("-w")])?;
    link(toolchain, libc, "jhead", &mut objects, 256, false)
}

/// RHash 1.4.5: the librhash algorithm set plus the `rhash` CLI. The library is
/// compiled from its own source list rather than through its configure script;
/// `RHASH_XVERSION` is what configure would normally define.
fn build_rhash(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let source = fetch(&RHASH)?;
    let out = util::build_dir().join("secsuite/rhash");
    let mut files: Vec<PathBuf> = sources(&source.join("librhash"), &["c"])?
        .into_iter()
        .filter(|path| path.file_name().is_some_and(|name| name != "test_lib.c" && name != "test_utils.c"))
        .collect();
    for file in [
        "calc_sums.c",
        "hash_print.c",
        "common_func.c",
        "hash_update.c",
        "file.c",
        "file_mask.c",
        "file_set.c",
        "find_file.c",
        "hash_check.c",
        "output.c",
        "parse_cmdline.c",
        "rhash_main.c",
        "win_utils.c",
    ] {
        let path = source.join(file);
        if !path.is_file() {
            return util::err(format!("the RHash archive is missing {}", path.display()));
        }
        files.push(path);
    }
    let includes = [source.clone(), source.join("librhash")];
    let defines = vec![String::from("RHASH_XVERSION=0x01040500")];
    let mut objects = compile_objects(toolchain, &files, &out, &includes, &defines, &[String::from("-w")])?;
    link(toolchain, libc, "rhash", &mut objects, 256, false)
}

/// pe-parse 2.1.1: `dump-pe` over the MIT-licensed PE parser. `unicode_winapi`
/// is a Windows-only translation unit that upstream's CMake excludes elsewhere;
/// the version macro is normally generated by CMake from the `VERSION` file.
fn build_pe_parse(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let source = fetch(&PE_PARSE)?;
    let out = util::build_dir().join("secsuite/pe-parse");
    let library = source.join("pe-parser-library/src");
    let files: Vec<PathBuf> =
        sources(&library, &["cpp"])?.into_iter().filter(|path| path.file_name().is_some_and(|name| name != "unicode_winapi.cpp")).collect();
    let entry = source.join("dump-pe/main.cpp");
    if files.is_empty() || !entry.is_file() {
        return util::err("the pe-parse archive holds no parser sources");
    }
    let defines = vec![String::from("PEPARSE_VERSION=\"2.1.1\"")];
    let includes = [source.join("pe-parser-library/include"), source.join("dump-pe")];
    let mut objects = compile_objects(toolchain, &files, &out, &includes, &defines, &[String::from("-w")])?;
    let header = out.join("entry-c-linkage.h");
    std::fs::write(&header, "extern \"C\" int main(int, char **);\n")?;
    let extra = vec![String::from("-w"), String::from("-include"), header.to_string_lossy().into_owned()];
    objects.extend(compile_objects(toolchain, &[entry], &out, &includes, &defines, &extra)?);
    link(toolchain, libc, "dump-pe", &mut objects, 512, true)
}

/// Capstone 5.0.3: the x86/x86-64 decoder and `cstool`. Only the X86 backend is
/// built; the tool advertises only the architectures it can actually service.
fn build_cstool(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let source = fetch(&CAPSTONE)?;
    let out = util::build_dir().join("secsuite/cstool");
    let mut files = sources(&source, &["c"])?;
    files.extend(sources(&source.join("arch/X86"), &["c"])?);
    files.extend(
        sources(&source.join("cstool"), &["c"])?.into_iter().filter(|path| path.file_name().is_some_and(|name| name != "getopt.c")),
    );
    if files.is_empty() {
        return util::err("the Capstone archive holds no sources");
    }
    let includes = [source.join("include"), source.join("cstool")];
    let defines = vec![String::from("CAPSTONE_HAS_X86=1"), String::from("CAPSTONE_USE_SYS_DYN_MEM=1")];
    let mut objects = compile_objects(toolchain, &files, &out, &includes, &defines, &[String::from("-w")])?;
    link(toolchain, libc, "cstool", &mut objects, 512, false)
}

/// passwdqc 2.0.3: passphrase quality policy. `pwqcheck` scores a candidate
/// and `pwqgen` produces a random multi-word passphrase from the same policy.
/// Both link the real checker, not a regex comparison.
fn build_passwdqc(toolchain: &Toolchain, libc: &Libc) -> Result<(PathBuf, PathBuf)> {
    let source = fetch(&PASSWDQC)?;
    let out = util::build_dir().join("secsuite/passwdqc");
    let files: Vec<PathBuf> = [
        "concat.c",
        "md4.c",
        "passwdqc_check.c",
        "passwdqc_filter.c",
        "passwdqc_load.c",
        "passwdqc_memzero.c",
        "passwdqc_parse.c",
        "passwdqc_random.c",
        "wordset_4k.c",
    ]
    .iter()
    .map(|file| source.join(file))
    .collect();
    for file in &files {
        if !file.is_file() {
            return util::err(format!("the passwdqc archive is missing {}", file.display()));
        }
    }
    let includes = [source.clone()];
    let extra = [String::from("-w")];
    let common = compile_objects(toolchain, &files, &out, &includes, &[], &extra)?;
    let mut check = common.clone();
    check.extend(compile_objects(toolchain, &[source.join("pwqcheck.c")], &out, &includes, &[], &extra)?);
    let mut generate = common;
    generate.extend(compile_objects(toolchain, &[source.join("pwqgen.c")], &out, &includes, &[], &extra)?);
    let check_bin = link(toolchain, libc, "pwqcheck", &mut check, 256, false)?;
    let gen_bin = link(toolchain, libc, "pwqgen", &mut generate, 256, false)?;
    Ok((check_bin, gen_bin))
}

/// stoat-pcap: offline pcap and protocol inspection, written for StoatOS.
fn build_stoat_pcap(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let root = util::repo_root().join("userland/ports/stoat-pcap");
    let source = root.join("stoat-pcap.c");
    if !source.is_file() {
        return util::err(format!("the stoat-pcap source is missing at {}", source.display()));
    }
    let out = util::build_dir().join("secsuite/stoat-pcap");
    let mut objects = compile_objects(toolchain, &[source], &out, &[root], &[], &[String::from("-w")])?;
    link(toolchain, libc, "stoat-pcap", &mut objects, 256, false)
}

/// stoat-hash: SHA-256/SHA-512 digests, manifest verification and file compare,
/// written for StoatOS. FIPS 180-4 is implemented here; no coreutils code is
/// copied.
fn build_stoat_hash(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let root = util::repo_root().join("userland/ports/stoat-hash");
    let source = root.join("stoat-hash.c");
    if !source.is_file() {
        return util::err(format!("the stoat-hash source is missing at {}", source.display()));
    }
    let out = util::build_dir().join("secsuite/stoat-hash");
    let mut objects = compile_objects(toolchain, &[source], &out, &[root], &[], &[String::from("-w")])?;
    link(toolchain, libc, "stoat-hash", &mut objects, 256, false)
}

/// stoat-fuzz: deterministic PNG-aware mutation fuzzer, written for StoatOS.
fn build_stoat_fuzz(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let root = util::repo_root().join("userland/ports/stoat-fuzz");
    let source = root.join("stoat-fuzz.c");
    if !source.is_file() {
        return util::err(format!("the stoat-fuzz source is missing at {}", source.display()));
    }
    let out = util::build_dir().join("secsuite/stoat-fuzz");
    let mut objects = compile_objects(toolchain, &[source], &out, &[root], &[], &[String::from("-w")])?;
    link(toolchain, libc, "stoat-fuzz", &mut objects, 256, false)
}

/// Every `.c` file under `dir`, sorted, with its path relative to `root`.
fn tree_sources(dir: &Path, root: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    let mut entries: Vec<PathBuf> =
        std::fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?.into_iter().map(|entry| entry.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            tree_sources(&path, root, found)?;
        } else if path.extension().is_some_and(|extension| extension == "c") {
            found.push(path.strip_prefix(root).map(Path::to_path_buf).unwrap_or(path));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcap_fixture_is_a_well_formed_capture() {
        let frame = ipv4_frame([10, 0, 0, 5], [10, 0, 0, 1], 6, b"GET / HTTP/1.1\r\n\r\n");
        let original = frame.len() as u32;
        let bytes = pcap_capture(&[(frame.clone(), original)]);
        assert_eq!(bytes.len(), 24 + 16 + frame.len());
        assert_eq!(&bytes[..4], &[0xd4, 0xc3, 0xb2, 0xa1]);
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 1700000000);
        assert_eq!(u32::from_le_bytes(bytes[32..36].try_into().unwrap()), frame.len() as u32);
        assert_eq!(u32::from_le_bytes(bytes[36..40].try_into().unwrap()), original);
        assert_eq!(&bytes[40..40 + frame.len()], &frame[..]);
    }
}

/// BearSSL 0.6 `brssl`: X.509 certificate and key inspection plus chain
/// verification. BearSSL is deliberately dependency-free C, which is why it
/// ports cleanly. The library's own source tree is compiled unchanged.
fn build_brssl(toolchain: &Toolchain, libc: &Libc) -> Result<PathBuf> {
    let source = fetch(&BEARSSL)?;
    let out = util::build_dir().join("secsuite/brssl");
    let mut relative = Vec::new();
    tree_sources(&source.join("src"), &source, &mut relative)?;
    tree_sources(&source.join("tools"), &source, &mut relative)?;
    if relative.is_empty() {
        return util::err("the BearSSL archive holds no sources");
    }
    let includes = [source.join("inc"), source.join("src"), source.join("tools")];
    let extra = [String::from("-w")];
    // This target has a working RTC and time(), but its compiler does not
    // advertise a POSIX macro, so BearSSL would otherwise refuse to validate
    // certificate dates with BR_ERR_X509_TIME_UNKNOWN. The switch is BearSSL's
    // own, not a source edit.
    let defines = [String::from("BR_USE_UNIX_TIME=1")];
    // The SSL client and server commands need a resolver and trust-store UI
    // that this system does not have. Build the offline certificate, key,
    // trust-anchor, chain and verification commands only, and remove the two
    // network commands from the dispatcher and its help text. No other line of
    // BearSSL is edited.
    let mut dispatcher = std::fs::read_to_string(source.join("tools/brssl.c"))?;
    for line in
        ["\tfprintf(stderr, \"   client       run SSL client\\n\");\n", "\tfprintf(stderr, \"   server       run SSL server\\n\");\n"]
    {
        dispatcher = dispatcher.replace(line, "");
    }
    let start = dispatcher.find("\tif (eqstr(cmd, \"client\")) {").ok_or("brssl client dispatch changed upstream")?;
    let verify = dispatcher.find("\t} else if (eqstr(cmd, \"verify\")) {").ok_or("brssl verify dispatch changed upstream")?;
    if verify < start {
        return util::err("unexpected brssl command order");
    }
    dispatcher = format!(
        "{}\tif (eqstr(cmd, \"verify\")) {{\n{}",
        &dispatcher[..start],
        &dispatcher[verify + "\t} else if (eqstr(cmd, \"verify\")) {\n".len()..]
    );
    std::fs::create_dir_all(&out)?;
    let patched = out.join("brssl.c");
    std::fs::write(&patched, dispatcher)?;
    relative.retain(|file| {
        let name = file.file_name().and_then(|name| name.to_str()).unwrap_or("");
        !matches!(name, "client.c" | "server.c" | "sslio.c")
    });
    let mut objects = Vec::new();
    for file in &relative {
        let object = out.join(format!("{}.o", file.to_string_lossy().replace(['/', '\\'], "_")));
        let compile_source = if file.ends_with("tools/brssl.c") { patched.clone() } else { source.join(file) };
        cbuild::compile_with_flags(
            toolchain,
            &Compile { source: &compile_source, object: &object, include_dirs: &includes, defines: &defines, strict: false },
            &extra,
        )?;
        objects.push(object);
    }
    link(toolchain, libc, "brssl", &mut objects, 512, false)
}

fn package(
    id: &str,
    name: &str,
    version: &str,
    description: &str,
    publisher: &str,
    exec: &str,
    files: Vec<(String, Vec<u8>)>,
    key: Option<&Path>,
) -> Result<PathBuf> {
    let manifest = stoat_pkg::Manifest {
        id: id.to_string(),
        name: name.to_string(),
        version: stoat_pkg::Version::parse(version).ok_or_else(|| format!("invalid package version {version}"))?,
        description: description.to_string(),
        publisher: publisher.to_string(),
        exec: exec.to_string(),
        min_abi: abi(),
        capabilities: Vec::new(),
        depends: Vec::new(),
    };
    let unsigned = stoat_pkg::build(&manifest, &files).map_err(|error| format!("cannot build the {id} package: {error}"))?;
    let signed = match key {
        Some(path) => crate::trust::sign_with(&unsigned, &crate::trust::load_key(path)?)?,
        None => crate::trust::sign(&unsigned)?,
    };
    stoat_pkg::parse(&signed, abi()).map_err(|error| format!("the {id} package fails validation: {error}"))?;
    let out = util::build_dir().join("secsuite/packages");
    std::fs::create_dir_all(&out)?;
    let path = out.join(format!("{id}-{version}.sapp"));
    std::fs::write(&path, &signed)?;
    println!("{id} {version}: package {} KiB", signed.len().div_ceil(1024));
    Ok(path)
}

/// Builds, signs and packages every tool. Returns the `.sapp` paths in the order
/// the guest scenario installs them.
pub fn build_all(key: Option<&Path>) -> Result<Vec<PathBuf>> {
    let toolchain = Toolchain::find()?;
    let libc = cbuild::build_libc(&toolchain)?;
    println!("security suite: {}", toolchain.describe());
    let mut packages = Vec::new();

    packages.push(package(
        "ssdeep",
        "ssdeep - fuzzy hashing",
        "2.13.0",
        "Context-triggered piecewise hashes and edit-distance matching, to correlate similar but unequal files (ssdeep 2.13)",
        "ssdeep project, ported to StoatOS",
        "bin/ssdeep",
        vec![
            ("bin/ssdeep".into(), std::fs::read(build_ssdeep(&toolchain, &libc)?)?),
            ("share/COPYING".into(), std::fs::read(fetch(&SSDEEP)?.join("COPYING"))?),
            ("share/README".into(), std::fs::read(fetch(&SSDEEP)?.join("README"))?),
        ],
        key,
    )?);

    let foremost = fetch(&FOREMOST)?;
    let carve_conf = String::from(
        "# StoatOS foremost configuration: the common forensic carriers.\n\
         # extension  case-sensitive  max bytes  header  footer\n\
         png  y  200000  \\x89\\x50\\x4E\\x47\\x0D\\x0A\\x1A\\x0A\n\
         jpg  y  200000  \\xFF\\xD8\\xFF\n\
         pdf  y  500000  %PDF\n\
         zip  y  500000  \\x50\\x4B\\x03\\x04\n",
    );
    packages.push(package(
        "foremost",
        "foremost - file carving",
        FOREMOST.version,
        "Recover files from a disk image or raw blob by their headers and footers: png, jpg, pdf and zip built in, more from a config (foremost 1.5.7)",
        "Jesse Kornblum et al. (US Government), ported to StoatOS",
        "bin/foremost",
        vec![
            ("bin/foremost".into(), std::fs::read(build_foremost(&toolchain, &libc)?)?),
            ("share/README".into(), std::fs::read(foremost.join("README"))?),
            ("share/foremost.conf.sample".into(), std::fs::read(foremost.join("foremost.conf"))?),
            ("share/foremost.conf".into(), carve_conf.into_bytes()),
        ],
        key,
    )?);

    let pngcheck = fetch(&PNGCHECK)?;
    packages.push(package(
        "pngcheck",
        "pngcheck - PNG validation",
        PNGCHECK.version,
        "Validate every PNG chunk, field and CRC, and report the exact corruption instead of a generic decode failure (pngcheck 3.0.3)",
        "Andreas Dilger et al., ported to StoatOS",
        "bin/pngcheck",
        vec![
            ("bin/pngcheck".into(), std::fs::read(build_pngcheck(&toolchain, &libc)?)?),
            ("share/LICENSE".into(), std::fs::read(pngcheck.join("LICENSE"))?),
            ("share/README".into(), std::fs::read(pngcheck.join("README"))?),
        ],
        key,
    )?);

    let argon2 = fetch(&ARGON2)?;
    packages.push(package(
        "argon2",
        "argon2 - password hashing",
        "2019.7.2",
        "Derive and verify Argon2i, Argon2d and Argon2id password hashes: memory-hard, salted and parameterised (PHC reference implementation, 20190702)",
        "PHC Argon2 project, ported to StoatOS",
        "bin/argon2",
        vec![
            ("bin/argon2".into(), std::fs::read(build_argon2(&toolchain, &libc)?)?),
            ("share/LICENSE".into(), std::fs::read(argon2.join("LICENSE"))?),
            ("share/README.md".into(), std::fs::read(argon2.join("README.md"))?),
        ],
        key,
    )?);

    packages.push(package(
        "xorsearch",
        "XORSearch - deobfuscation",
        XORSEARCH_VERSION,
        "Find a hidden string or embedded executable by brute-forcing XOR, ROL, ROT, SHIFT and ADD keys (XORSearch 1.11.4)",
        "Didier Stevens (public domain), ported to StoatOS",
        "bin/xorsearch",
        vec![
            ("bin/xorsearch".into(), std::fs::read(build_xorsearch(&toolchain, &libc)?)?),
            ("share/README".into(), std::fs::read(util::repo_root().join("userland/ports/xorsearch/README.md"))?),
            ("share/rules.txt".into(), std::fs::read(util::repo_root().join("userland/ports/xorsearch/rules.txt"))?),
        ],
        key,
    )?);

    let xxhash = fetch(&XXHASH)?;
    packages.push(package(
        "xxhsum",
        "xxhsum - fast hashing",
        XXHASH.version,
        "Fast XXH32, XXH64 and XXH3 file hashing and checksum verification, for integrity triage over large file sets (xxHash 0.8.2)",
        "Yann Collet, ported to StoatOS",
        "bin/xxhsum",
        vec![
            ("bin/xxhsum".into(), std::fs::read(build_xxhsum(&toolchain, &libc)?)?),
            ("share/LICENSE".into(), std::fs::read(xxhash.join("LICENSE"))?),
            ("share/README.md".into(), std::fs::read(xxhash.join("README.md"))?),
        ],
        key,
    )?);

    let jhead = fetch(&JHEAD)?;
    packages.push(package(
        "jhead",
        "jhead - JPEG/EXIF metadata",
        "3.8.0",
        "Read JPEG EXIF, IPTC and GPS headers: camera make and model, capture time, orientation, exposure and embedded comments (jhead 3.08)",
        "Matthias Wandel, ported to StoatOS",
        "bin/jhead",
        vec![
            ("bin/jhead".into(), std::fs::read(build_jhead(&toolchain, &libc)?)?),
            ("share/readme.txt".into(), std::fs::read(jhead.join("readme.txt"))?),
            ("share/jhead.1".into(), std::fs::read(jhead.join("jhead.1"))?),
        ],
        key,
    )?);

    let rhash = fetch(&RHASH)?;
    packages.push(package(
        "rhash",
        "rhash - digest and manifest audit",
        RHASH.version,
        "Compute and verify MD5, SHA-1/2/3, BLAKE2, CRC32 and other digests, including checking a whole hash manifest against its files (RHash 1.4.5)",
        "Aleksey Kravchenko, ported to StoatOS",
        "bin/rhash",
        vec![
            ("bin/rhash".into(), std::fs::read(build_rhash(&toolchain, &libc)?)?),
            ("share/COPYING".into(), std::fs::read(rhash.join("COPYING"))?),
            ("share/README.md".into(), std::fs::read(rhash.join("README.md"))?),
        ],
        key,
    )?);

    let pe_parse = fetch(&PE_PARSE)?;
    packages.push(package(
        "dump-pe",
        "dump-pe - PE executable analysis",
        PE_PARSE.version,
        "Parse PE32 and PE32+ executables and print headers, sections, imports, exports, relocations and the first bytes at the entry point (pe-parse 2.1.1)",
        "Trail of Bits, ported to StoatOS",
        "bin/dump-pe",
        vec![
            ("bin/dump-pe".into(), std::fs::read(build_pe_parse(&toolchain, &libc)?)?),
            ("share/LICENSE".into(), std::fs::read(pe_parse.join("LICENSE"))?),
            ("share/README.md".into(), std::fs::read(pe_parse.join("README.md"))?),
        ],
        key,
    )?);

    let capstone = fetch(&CAPSTONE)?;
    packages.push(package(
        "cstool",
        "cstool - x86 disassembler",
        CAPSTONE.version,
        "Disassemble x86 and x86-64 shellcode and raw code bytes into mnemonics and operands, with optional instruction detail (Capstone 5.0.3 cstool)",
        "Capstone project, ported to StoatOS",
        "bin/cstool",
        vec![
            ("bin/cstool".into(), std::fs::read(build_cstool(&toolchain, &libc)?)?),
            ("share/LICENSE.TXT".into(), std::fs::read(capstone.join("LICENSE.TXT"))?),
            ("share/LICENSE_LLVM.TXT".into(), std::fs::read(capstone.join("LICENSE_LLVM.TXT"))?),
            ("share/README.md".into(), std::fs::read(capstone.join("README.md"))?),
        ],
        key,
    )?);

    let passwdqc = fetch(&PASSWDQC)?;
    let (pwqcheck, pwqgen) = build_passwdqc(&toolchain, &libc)?;
    packages.push(package(
        "passwdqc",
        "passwdqc - passphrase policy",
        "2.0.3",
        "Check a candidate passphrase against a real length, character-class, repetition and dictionary policy, and generate multi-word passphrases from the same policy (passwdqc 2.0.3)",
        "Openwall (Solar Designer), ported to StoatOS",
        "bin/pwqcheck",
        vec![
            ("bin/pwqcheck".into(), std::fs::read(pwqcheck)?),
            ("bin/pwqgen".into(), std::fs::read(pwqgen)?),
            ("share/passwdqc.conf".into(), std::fs::read(passwdqc.join("passwdqc.conf"))?),
            ("share/LICENSE".into(), std::fs::read(passwdqc.join("LICENSE"))?),
            ("share/README".into(), std::fs::read(passwdqc.join("README"))?),
        ],
        key,
    )?);

    let stoat_pcap = util::repo_root().join("userland/ports/stoat-pcap");
    packages.push(package(
        "stoat-pcap",
        "Stoat Pcap - capture inspection",
        STOAT_PCAP_VERSION,
        "Offline pcap inspection: IPv4 checksums, TCP/UDP/ICMP, DNS, HTTP and TLS SNI, with malformed or truncated packets reported (stoat-pcap 1.0.0)",
        "StoatOS contributors",
        "bin/stoat-pcap",
        vec![
            ("bin/stoat-pcap".into(), std::fs::read(build_stoat_pcap(&toolchain, &libc)?)?),
            ("share/README.md".into(), std::fs::read(stoat_pcap.join("README.md"))?),
            ("share/LICENSE".into(), std::fs::read(stoat_pcap.join("LICENSE"))?),
        ],
        key,
    )?);

    let stoat_hash = util::repo_root().join("userland/ports/stoat-hash");
    packages.push(package(
        "stoat-hash",
        "Stoat Hash - digest and manifest audit",
        STOAT_HASH_VERSION,
        "Compute and verify SHA-256/SHA-512 digests and manifests, with exact mismatch diagnostics and non-zero exit status (stoat-hash 1.0.0)",
        "StoatOS contributors",
        "bin/stoat-hash",
        vec![
            ("bin/stoat-hash".into(), std::fs::read(build_stoat_hash(&toolchain, &libc)?)?),
            ("share/README.md".into(), std::fs::read(stoat_hash.join("README.md"))?),
            ("share/LICENSE".into(), std::fs::read(stoat_hash.join("LICENSE"))?),
        ],
        key,
    )?);

    let stoat_fuzz = util::repo_root().join("userland/ports/stoat-fuzz");
    packages.push(package(
        "stoat-fuzz",
        "Stoat Fuzz - PNG mutation fuzzer",
        STOAT_FUZZ_VERSION,
        "Deterministic PNG-aware mutation fuzzer: parses chunks and emits malformed, seed-reproducible variants for pngcheck (stoat-fuzz 1.0.0)",
        "StoatOS contributors",
        "bin/stoat-fuzz",
        vec![
            ("bin/stoat-fuzz".into(), std::fs::read(build_stoat_fuzz(&toolchain, &libc)?)?),
            ("share/README.md".into(), std::fs::read(stoat_fuzz.join("README.md"))?),
            ("share/LICENSE".into(), std::fs::read(stoat_fuzz.join("LICENSE"))?),
        ],
        key,
    )?);

    let bearssl = fetch(&BEARSSL)?;
    packages.push(package(
        "brssl",
        "brssl - certificate and key inspection",
        "0.6.0",
        "Parse X.509 certificates and private keys, print subject/issuer/validity and verify a chain against trust anchors, using BearSSL's own validated parsers (BearSSL 0.6)",
        "BearSSL project (Thomas Pornin), ported to StoatOS",
        "bin/brssl",
        vec![
            ("bin/brssl".into(), std::fs::read(build_brssl(&toolchain, &libc)?)?),
            ("share/LICENSE.txt".into(), std::fs::read(bearssl.join("LICENSE.txt"))?),
            ("share/README.txt".into(), std::fs::read(bearssl.join("README.txt"))?),
        ],
        key,
    )?);

    // One signed index for the set, through the same generator the repository
    // uses, so `install <name>` and `install help` see these packages exactly as
    // they will after publication.
    let options = crate::Options {
        native_path: Some(util::build_dir().join("secsuite/packages")),
        native_out: Some(util::build_dir().join("secsuite/packages/index")),
        package_key: key.map(|path| path.to_path_buf()),
        ..Default::default()
    };
    crate::pkgrepo::package_index(&options)?;
    Ok(packages)
}

pub fn command(opts: &crate::Options) -> Result<()> {
    let packages = build_all(opts.package_key.as_deref())?;
    if opts.nss_build_only {
        return Ok(());
    }
    run(packages, opts.release, opts.tcg, opts.memory_mib.unwrap_or(512))
}

fn type_command(d: &mut crate::scenario::Driver<'_>, terminal: u32, line: &str, label: &str, expected: &str) -> Result<bool> {
    crate::scenario02::focus(d, terminal)?;
    let mark = d.mark();
    d.type_line(line)?;
    Ok(d.expect(label, mark, expected))
}

/// The fixtures every tool is pointed at. All are controlled and non-malicious.
fn sample_bytes() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(8192);
    for index in 0..8192usize {
        bytes.push((index.wrapping_mul(37) & 0xff) as u8);
    }
    bytes
}

/// A valid 1x1 RGBA PNG (68 bytes), and the same file with one bit flipped in
/// the IDAT CRC. pngcheck must accept the first and name the second's bad chunk.
const GOOD_PNG: [u8; 68] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00,
    0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63,
    0x60, 0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0x7a, 0x5e, 0xab, 0x3f, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42,
    0x60, 0x82,
];

const BAD_PNG: [u8; 68] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00,
    0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63,
    0x60, 0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0x85, 0x5e, 0xab, 0x3f, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42,
    0x60, 0x82,
];

fn carve_bytes() -> Vec<u8> {
    let mut bytes = vec![0x41; 256];
    bytes.extend_from_slice(&GOOD_PNG);
    bytes.extend_from_slice(&[0x42; 256]);
    bytes
}

/// `StoatOS-XOR-MARKER` XORed with 0x5A, wrapped in harmless filler.
fn obfuscated_bytes() -> Vec<u8> {
    let marker = b"StoatOS-XOR-MARKER";
    let mut bytes = vec![0x2e; 128];
    bytes.extend(marker.iter().map(|byte| byte ^ 0x5a));
    bytes.extend_from_slice(&[0x2e; 128]);
    bytes
}

const HASHME: &[u8] = b"The quick brown fox jumps over the lazy dog\n";
const HASHME_XXH64: &str = "c955cf3287bca7e4";
const HASHME_SHA256: &str = "c03905fcdab297513a620ec81ed46ca44ddb62d41cbbd83eb4a5a3592be26a69";
const HASHME_SHA512: &str =
    "a12ac6bdd854ac30c5cc5b576e1ee2c060c0d8c2bec8797423d7119aa2b962f7f30ce2e39879cbff0109c8f0a3fd9389a369daae45df7d7b286d7d98272dc5b1";

/// A 2x2 JPEG whose APP1 segment carries an EXIF IFD0 with Make, Model and
/// DateTime. Generated once with Pillow from a controlled image; no camera or
/// network data is present.
const EXIF_JPEG: &[u8] = include_bytes!("../fixtures/security/exif.jpg");

/// A minimal but structurally valid PE32+ executable: DOS stub, one `.text`
/// section at RVA 0x1000, entry point `48 31 c0 c3` (xor rax,rax; ret).
fn pe_bytes() -> Vec<u8> {
    let mut bytes = vec![0u8; 0x400];
    bytes[0..2].copy_from_slice(b"MZ");
    bytes[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    bytes[0x40..0x44].copy_from_slice(b"PE\0\0");
    bytes[0x44..0x46].copy_from_slice(&0x8664u16.to_le_bytes()); // machine x86-64
    bytes[0x46..0x48].copy_from_slice(&1u16.to_le_bytes()); // one section
    bytes[0x54..0x56].copy_from_slice(&0xf0u16.to_le_bytes()); // PE32+ optional header
    bytes[0x56..0x58].copy_from_slice(&0x0022u16.to_le_bytes()); // executable | large address aware
    bytes[0x58..0x5a].copy_from_slice(&0x20bu16.to_le_bytes()); // PE32+ magic
    bytes[0x5a] = 1; // linker 1.0
    bytes[0x5c..0x60].copy_from_slice(&0x200u32.to_le_bytes()); // SizeOfCode
    bytes[0x68..0x6c].copy_from_slice(&0x1000u32.to_le_bytes()); // AddressOfEntryPoint
    bytes[0x6c..0x70].copy_from_slice(&0x1000u32.to_le_bytes()); // BaseOfCode
    bytes[0x70..0x78].copy_from_slice(&0x140000000u64.to_le_bytes()); // ImageBase
    bytes[0x78..0x7c].copy_from_slice(&0x1000u32.to_le_bytes()); // SectionAlignment
    bytes[0x7c..0x80].copy_from_slice(&0x200u32.to_le_bytes()); // FileAlignment
    bytes[0x80..0x82].copy_from_slice(&6u16.to_le_bytes()); // OS 6.0
    bytes[0x88..0x8a].copy_from_slice(&6u16.to_le_bytes()); // subsystem 6.0
    bytes[0x90..0x94].copy_from_slice(&0x2000u32.to_le_bytes()); // SizeOfImage
    bytes[0x94..0x98].copy_from_slice(&0x200u32.to_le_bytes()); // SizeOfHeaders
    bytes[0x9c..0x9e].copy_from_slice(&3u16.to_le_bytes()); // CUI subsystem
    bytes[0xa0..0xa8].copy_from_slice(&0x100000u64.to_le_bytes()); // stack reserve
    bytes[0xa8..0xb0].copy_from_slice(&0x1000u64.to_le_bytes()); // stack commit
    bytes[0xb0..0xb8].copy_from_slice(&0x100000u64.to_le_bytes()); // heap reserve
    bytes[0xb8..0xc0].copy_from_slice(&0x1000u64.to_le_bytes()); // heap commit
    bytes[0xc4..0xc8].copy_from_slice(&16u32.to_le_bytes()); // data directories
    bytes[0x148..0x14e].copy_from_slice(b".text\0");
    bytes[0x150..0x154].copy_from_slice(&0x10u32.to_le_bytes()); // VirtualSize
    bytes[0x154..0x158].copy_from_slice(&0x1000u32.to_le_bytes()); // VirtualAddress
    bytes[0x158..0x15c].copy_from_slice(&0x200u32.to_le_bytes()); // SizeOfRawData
    bytes[0x15c..0x160].copy_from_slice(&0x200u32.to_le_bytes()); // PointerToRawData
    bytes[0x174..0x178].copy_from_slice(&0x60000020u32.to_le_bytes()); // code|execute|read
    bytes[0x200..0x204].copy_from_slice(&[0x48, 0x31, 0xc0, 0xc3]);
    bytes[0x204..0x208].copy_from_slice(&[0x90, 0x90, 0x90, 0x90]);
    bytes
}

/// Internet checksum over an IPv4 header (RFC 1071), as the kernel and every
/// capture analyser compute it.
fn ip_checksum(bytes: &[u8]) -> u16 {
    let mut sum = 0u32;
    for chunk in bytes.chunks(2) {
        let word = if chunk.len() == 2 { u16::from_be_bytes([chunk[0], chunk[1]]) } else { (chunk[0] as u16) << 8 };
        sum += word as u32;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn ipv4_frame(source: [u8; 4], destination: [u8; 4], protocol: u8, payload: &[u8]) -> Vec<u8> {
    let mut header = vec![0x45, 0, 0, 0, 0x12, 0x34, 0x40, 0, 64, protocol, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let total = (header.len() + payload.len()) as u16;
    header[2..4].copy_from_slice(&total.to_be_bytes());
    header[12..16].copy_from_slice(&source);
    header[16..20].copy_from_slice(&destination);
    let checksum = ip_checksum(&header);
    header[10..12].copy_from_slice(&checksum.to_be_bytes());
    let mut frame = vec![0x02, 0, 0, 0, 0, 5, 0x02, 0, 0, 0, 0, 1, 0x08, 0x00];
    frame.extend(header);
    frame.extend(payload);
    frame
}

fn tcp_segment(source: u16, destination: u16, payload: &[u8]) -> Vec<u8> {
    let mut tcp = vec![0u8; 20];
    tcp[0..2].copy_from_slice(&source.to_be_bytes());
    tcp[2..4].copy_from_slice(&destination.to_be_bytes());
    tcp[4..8].copy_from_slice(&1u32.to_be_bytes());
    tcp[8..12].copy_from_slice(&1u32.to_be_bytes());
    tcp[12] = 0x50; // data offset 5 words
    tcp[13] = 0x18; // PSH|ACK
    tcp[14..16].copy_from_slice(&65535u16.to_be_bytes());
    tcp.extend(payload);
    tcp
}

fn udp_segment(source: u16, destination: u16, payload: &[u8]) -> Vec<u8> {
    let mut udp = vec![0u8; 8];
    udp[0..2].copy_from_slice(&source.to_be_bytes());
    udp[2..4].copy_from_slice(&destination.to_be_bytes());
    udp[4..6].copy_from_slice(&((8 + payload.len()) as u16).to_be_bytes());
    udp.extend(payload);
    udp
}

fn dns_question(name: &str) -> Vec<u8> {
    let mut dns = vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name.split('.') {
        dns.push(label.len() as u8);
        dns.extend(label.as_bytes());
    }
    dns.push(0);
    dns.extend(1u16.to_be_bytes()); // A
    dns.extend(1u16.to_be_bytes()); // IN
    dns
}

fn tls_client_hello(name: &str) -> Vec<u8> {
    let list = 1 + 2 + name.len();
    let mut sni = Vec::new();
    sni.extend((list as u16).to_be_bytes());
    sni.push(0); // host_name
    sni.extend((name.len() as u16).to_be_bytes());
    sni.extend(name.as_bytes());
    let mut extensions = Vec::new();
    extensions.extend(0u16.to_be_bytes());
    extensions.extend((sni.len() as u16).to_be_bytes());
    extensions.extend(sni);
    let mut hello = vec![0x03, 0x03];
    hello.extend([0x42u8; 32]);
    hello.push(0); // session id length
    hello.extend(2u16.to_be_bytes());
    hello.extend([0x00, 0x2f]); // TLS_RSA_WITH_AES_128_CBC_SHA
    hello.push(1);
    hello.push(0); // null compression
    hello.extend((extensions.len() as u16).to_be_bytes());
    hello.extend(extensions);
    let mut handshake = vec![0x01];
    let length = hello.len() as u32;
    handshake.extend([(length >> 16) as u8, (length >> 8) as u8, length as u8]);
    handshake.extend(hello);
    let mut record = vec![0x16, 0x03, 0x01];
    record.extend((handshake.len() as u16).to_be_bytes());
    record.extend(handshake);
    record
}

/// A classic little-endian pcap file. Each record carries the bytes present in
/// the capture and the original on-wire length, so one packet can be truncated.
fn pcap_capture(packets: &[(Vec<u8>, u32)]) -> Vec<u8> {
    let mut out = vec![0xd4, 0xc3, 0xb2, 0xa1, 2, 0, 4, 0];
    out.extend(0u32.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(65535u32.to_le_bytes());
    out.extend(1u32.to_le_bytes()); // Ethernet
    for (index, (packet, original)) in packets.iter().enumerate() {
        out.extend((1700000000u32 + index as u32).to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend((packet.len() as u32).to_le_bytes());
        out.extend(original.to_le_bytes());
        out.extend(packet);
    }
    out
}

fn run(packages: Vec<PathBuf>, release: bool, tcg: bool, memory_mib: u32) -> Result<()> {
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let _lock = util::ValidationLock::acquire()?;
    let index = util::build_dir().join("secsuite/packages/index");
    let mut resources: Vec<(String, Vec<u8>)> = vec![
        (INDEX.to_string(), std::fs::read(&index)?),
        (format!("{FIXTURES}/sample.bin"), sample_bytes()),
        (format!("{FIXTURES}/good.png"), GOOD_PNG.to_vec()),
        (format!("{FIXTURES}/bad.png"), BAD_PNG.to_vec()),
        (format!("{FIXTURES}/carve.bin"), carve_bytes()),
        (format!("{FIXTURES}/obfuscated.bin"), obfuscated_bytes()),
        (format!("{FIXTURES}/hashme.txt"), HASHME.to_vec()),
        (format!("{FIXTURES}/hashme.sha256"), format!("{HASHME_SHA256}  {FIXTURES}/hashme.txt\n").into_bytes()),
        (format!("{FIXTURES}/exif.jpg"), EXIF_JPEG.to_vec()),
        (format!("{FIXTURES}/sample.exe"), pe_bytes()),
        (
            format!("{FIXTURES}/audit.pcap"),
            pcap_capture(
                &[
                    (
                        ipv4_frame(
                            [10, 0, 0, 5],
                            [93, 184, 216, 34],
                            6,
                            &tcp_segment(40000, 80, b"GET /audit HTTP/1.1\r\nHost: probe.stoatos.test\r\n\r\n"),
                        ),
                        0,
                    ),
                    (ipv4_frame([10, 0, 0, 5], [10, 0, 0, 1], 17, &udp_segment(53000, 53, &dns_question("example.org"))), 0),
                    (
                        ipv4_frame([10, 0, 0, 5], [93, 184, 216, 34], 6, &tcp_segment(40001, 443, &tls_client_hello("probe.stoatos.test"))),
                        0,
                    ),
                ]
                .map(|(frame, _)| {
                    let length = frame.len() as u32;
                    (frame, length)
                }),
            ),
        ),
        (format!("{FIXTURES}/bad-checksum.pcap"), {
            let mut frame = ipv4_frame([10, 0, 0, 5], [93, 184, 216, 34], 6, &tcp_segment(40000, 80, b"GET /tampered HTTP/1.1\r\n\r\n"));
            frame[24] ^= 0xff; // IPv4 header checksum, after the 14-byte Ethernet header
            let length = frame.len() as u32;
            pcap_capture(&[(frame, length)])
        }),
        (format!("{FIXTURES}/truncated.pcap"), {
            let frame = ipv4_frame([10, 0, 0, 5], [93, 184, 216, 34], 6, &tcp_segment(40000, 80, b"GET /truncated HTTP/1.1\r\n\r\n"));
            let original = frame.len() as u32;
            pcap_capture(&[(frame[..frame.len() - 20].to_vec(), original)])
        }),
        crate::trust::resource(),
    ];
    for name in ["tls-ca.pem", "tls-leaf.pem", "tls-rogue-leaf.pem"] {
        let path = util::repo_root().join("xtask/fixtures/security").join(name);
        resources.push((format!("{FIXTURES}/{name}"), std::fs::read(&path)?));
    }
    for package in &packages {
        let file = package.file_name().ok_or("bad package path")?.to_string_lossy().into_owned();
        resources.push((format!("{PACKAGES}/{file}"), std::fs::read(package)?));
    }
    // A signature byte is flipped in a copy outside the catalogue directories,
    // so the guest can prove that installation refuses an altered package.
    if let Some(package) = packages.first() {
        let mut altered = std::fs::read(package)?;
        if let Some(last) = altered.last_mut() {
            *last ^= 0x01;
        }
        resources.push((String::from("/home/stoat/Downloads/.tampered.sapp"), altered));
    }
    let image = crate::build_image_with_resources(release, &[], None, &[], &[], Some("stoatos-secsuite.img"), &resources)?;
    let evidence = util::build_dir().join("validation").join("secsuite");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(evidence.join("screenshots"))?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 128)?;
    let mut report = crate::smoke::Report { rows: Vec::new() };

    println!("boot 1: catalogue, install, run every tool...");
    let mut guest = crate::smoke::boot_guest(image.clone(), data.clone(), evidence.join("serial1.log"), memory_mib, tcg, false)?;
    let outcome = first_boot(&mut guest, &evidence.join("screenshots"), &mut report);
    if let Err(error) = &outcome {
        report.check("boot 1 scenario completed", false, error.to_string());
    }
    if outcome.is_ok() {
        let _ = guest.child.wait();
    } else {
        let _ = guest.child.kill();
    }
    drop(guest);

    if outcome.is_ok() {
        println!("boot 2: the installed tools survive a power cycle...");
        let mut guest = crate::smoke::boot_guest(image, data, evidence.join("serial2.log"), memory_mib, tcg, false)?;
        let outcome = second_boot(&mut guest, &evidence.join("screenshots"), &mut report);
        if let Err(error) = &outcome {
            report.check("boot 2 scenario completed", false, error.to_string());
        }
        let _ = guest.child.kill();
    }
    println!("\n{} checks, {} failed", report.rows.len(), report.failures());
    println!("evidence: {}", evidence.display());
    if report.failures() > 0 { util::err("the security suite scenario failed") } else { Ok(()) }
}

fn first_boot(guest: &mut crate::smoke::Guest, shots: &Path, report: &mut crate::smoke::Report) -> Result<()> {
    use std::time::Duration;
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = crate::scenario::parse_layout(&log)?;
    let terminal = crate::scenario::find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = crate::qemu::Qmp::from_child(&mut guest.child)?;
    let mut d = crate::scenario::Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    std::thread::sleep(Duration::from_millis(1500));

    type_command(
        &mut d,
        terminal,
        "install help",
        "the signed catalogue lists all fifteen tools",
        "install help: 15 package(s), 0 installed",
    )?;
    for id in [
        "ssdeep",
        "foremost",
        "pngcheck",
        "argon2",
        "xorsearch",
        "xxhsum",
        "jhead",
        "rhash",
        "dump-pe",
        "cstool",
        "passwdqc",
        "stoat-pcap",
        "brssl",
        "stoat-hash",
        "stoat-fuzz",
    ] {
        let mark = d.mark();
        d.type_line(&format!("install {id}"))?;
        let installed = d.expect("install", mark, "signed by StoatOS Test Publisher");
        d.report.check(&format!("{id} installs from its signed package"), installed, "");
    }
    type_command(&mut d, terminal, "apps", "all fifteen tools are registered", "apps: 15 installed, 0 incomplete")?;
    type_command(
        &mut d,
        terminal,
        "install /home/stoat/Downloads/.tampered.sapp",
        "an altered package is refused by package integrity verification",
        "the package is damaged: its checksum does not match",
    )?;

    type_command(&mut d, terminal, "ssdeep -V", "ssdeep reports its version", "2.13")?;
    type_command(&mut d, terminal, &format!("ssdeep {FIXTURES}/sample.bin"), "ssdeep hashes a file", "ssdeep,1.1--blocksize:hash:hash")?;
    type_command(&mut d, terminal, "foremost -V", "foremost reports its version", "1.5.7")?;
    type_command(
        &mut d,
        terminal,
        &format!("foremost -t png -c {APPS}/foremost/share/foremost.conf -i {FIXTURES}/carve.bin -o /home/stoat/carve"),
        "foremost carves the embedded PNG",
        "ran 1 program(s): exit status 0",
    )?;
    type_command(
        &mut d,
        terminal,
        "run /bin/c-cat.elf /home/stoat/carve/audit.txt",
        "foremost wrote an audit recording the recovered PNG",
        "png:= 1",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("pngcheck {FIXTURES}/good.png"),
        "pngcheck accepts a valid PNG",
        "OK: /usr/share/security/good.png",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("pngcheck {FIXTURES}/bad.png"),
        "pngcheck names the corrupted chunk",
        "CRC error in chunk IDAT",
    )?;
    let mark = d.mark();
    d.type_line(&format!("echo hunter2 | {APPS}/argon2/bin/argon2 somesalt -t 1 -m 8 -p 1 -l 16 -e"))?;
    let derived = d.expect("argon2", mark, "$argon2i$");
    d.report.check("argon2 derives an encoded Argon2i hash", derived, "");
    let mark = d.mark();
    d.type_line(&format!("xorsearch {FIXTURES}/obfuscated.bin StoatOS-XOR-MARKER"))?;
    let found = d.expect("xorsearch", mark, "Found XOR");
    d.report.check("XORSearch finds the XOR-obfuscated string", found, "");
    type_command(&mut d, terminal, &format!("xxhsum {FIXTURES}/hashme.txt"), "xxhsum computes the pinned XXH64 digest", HASHME_XXH64)?;
    type_command(
        &mut d,
        terminal,
        &format!("jhead -nofinfo {FIXTURES}/exif.jpg"),
        "jhead reads the EXIF camera make",
        "Camera make  : StoatOS",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("rhash --brief --skip-ok -c {FIXTURES}/hashme.sha256"),
        "rhash verifies the SHA-256 manifest",
        "Everything OK",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-hash/bin/stoat-hash --version"),
        "stoat-hash reports its version",
        "stoat-hash 1.0.0",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-hash/bin/stoat-hash {FIXTURES}/hashme.txt"),
        "stoat-hash computes the pinned SHA-256 digest",
        HASHME_SHA256,
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-hash/bin/stoat-hash -a sha512 {FIXTURES}/hashme.txt"),
        "stoat-hash computes the pinned SHA-512 digest",
        HASHME_SHA512,
    )?;
    type_command(
        &mut d,
        terminal,
        &format!(
            "cp {FIXTURES}/hashme.txt /home/stoat/integrity.txt; {APPS}/stoat-hash/bin/stoat-hash /home/stoat/integrity.txt > /home/stoat/integrity.sha256"
        ),
        "stoat-hash generates a manifest for the copied file",
        "ran 1 program(s): exit status 0",
    )?;
    type_command(
        &mut d,
        terminal,
        "run /bin/c-cat.elf /home/stoat/integrity.sha256",
        "the generated manifest names the digest and file",
        &format!("{HASHME_SHA256}  /home/stoat/integrity.txt"),
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-hash/bin/stoat-hash -c /home/stoat/integrity.sha256"),
        "stoat-hash accepts the intact file",
        "integrity.txt: OK",
    )?;
    let mark = d.mark();
    d.type_line(&format!("echo tampered > /home/stoat/integrity.txt; {APPS}/stoat-hash/bin/stoat-hash -c /home/stoat/integrity.sha256"))?;
    let mismatch = d.expect("stoat-hash detects the altered file", mark, "integrity.txt: FAILED");
    let nonzero = d.expect("stoat-hash reports a non-zero status", mark, "exit status 1");
    d.report.check("stoat-hash catches a tampered file with its mismatch message and exit 1", mismatch && nonzero, "");
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-fuzz/bin/stoat-fuzz --version"),
        "stoat-fuzz reports its version",
        "stoat-fuzz 1.0.0",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!(
            "{APPS}/stoat-fuzz/bin/stoat-fuzz --seed {FIXTURES}/good.png --seed-number 42 --strategy crc --out /home/stoat/mutant1.png"
        ),
        "stoat-fuzz mutates the PNG seed",
        "stoat-fuzz: strategy=crc seed=42",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!(
            "{APPS}/stoat-fuzz/bin/stoat-fuzz --seed {FIXTURES}/good.png --seed-number 42 --strategy crc --out /home/stoat/mutant2.png"
        ),
        "the same seed produces a second mutant",
        "stoat-fuzz: strategy=crc seed=42",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-hash/bin/stoat-hash --compare /home/stoat/mutant1.png /home/stoat/mutant2.png"),
        "two runs with the same seed are byte-identical",
        "MATCH",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-hash/bin/stoat-hash --compare {FIXTURES}/good.png /home/stoat/mutant1.png"),
        "the mutant differs from the valid seed",
        "MISMATCH",
    )?;
    type_command(&mut d, terminal, "pngcheck /home/stoat/mutant1.png", "pngcheck rejects the mutated IDAT CRC", "CRC error in chunk IDAT")?;
    type_command(
        &mut d,
        terminal,
        &format!("dump-pe {FIXTURES}/sample.exe > /home/stoat/pe.txt"),
        "dump-pe writes the parsed PE report",
        "ran 1 program(s): exit status 0",
    )?;
    type_command(&mut d, terminal, "run /bin/c-cat.elf /home/stoat/pe.txt", "dump-pe lists the .text section", "Sec Name: .text")?;
    type_command(&mut d, terminal, "cstool x64 4831c0c3", "cstool disassembles the entry-point shellcode", "rax, rax")?;
    type_command(
        &mut d,
        terminal,
        &format!("echo hunter2 | {APPS}/passwdqc/bin/pwqcheck -1 config={APPS}/passwdqc/share/passwdqc.conf"),
        "passwdqc rejects a weak candidate",
        "Bad passphrase (not enough different characters or classes for this length)",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("echo correct horse battery staple | {APPS}/passwdqc/bin/pwqcheck -1 config={APPS}/passwdqc/share/passwdqc.conf"),
        "passwdqc accepts a policy-compliant passphrase",
        "OK",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-pcap/bin/stoat-pcap --version"),
        "stoat-pcap reports its version",
        "stoat-pcap 1.0.0",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-pcap/bin/stoat-pcap {FIXTURES}/audit.pcap > /home/stoat/pcap.txt"),
        "stoat-pcap writes its capture report",
        "ran 1 program(s): exit status 0",
    )?;
    type_command(
        &mut d,
        terminal,
        "run /bin/c-cat.elf /home/stoat/pcap.txt",
        "stoat-pcap reads the HTTP request",
        "HTTP GET /audit host=probe.stoatos.test",
    )?;
    type_command(
        &mut d,
        terminal,
        "run /bin/c-cat.elf /home/stoat/pcap.txt",
        "stoat-pcap reads the DNS question",
        "DNS query example.org A",
    )?;
    type_command(
        &mut d,
        terminal,
        "run /bin/c-cat.elf /home/stoat/pcap.txt",
        "stoat-pcap reads the TLS ClientHello SNI",
        "TLS ClientHello SNI=probe.stoatos.test",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-pcap/bin/stoat-pcap {FIXTURES}/bad-checksum.pcap > /home/stoat/pcap-bad.txt"),
        "stoat-pcap writes its malformed-capture report",
        "ran 1 program(s): exit status 2",
    )?;
    type_command(
        &mut d,
        terminal,
        "run /bin/c-cat.elf /home/stoat/pcap-bad.txt",
        "stoat-pcap flags an invalid IPv4 checksum",
        "BAD-CHECKSUM",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-pcap/bin/stoat-pcap {FIXTURES}/truncated.pcap > /home/stoat/pcap-short.txt"),
        "stoat-pcap writes its truncated-capture report",
        "ran 1 program(s): exit status 2",
    )?;
    type_command(
        &mut d,
        terminal,
        "run /bin/c-cat.elf /home/stoat/pcap-short.txt",
        "stoat-pcap flags a truncated capture record",
        "capture truncated",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("brssl verify -CA {FIXTURES}/tls-ca.pem {FIXTURES}/tls-leaf.pem"),
        "brssl verifies a signed leaf against its CA",
        "Validation success",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("brssl verify -CA {FIXTURES}/tls-ca.pem {FIXTURES}/tls-rogue-leaf.pem"),
        "brssl rejects a leaf signed by a different CA",
        "Validation failed",
    )?;
    type_command(
        &mut d,
        terminal,
        "pkg verify",
        "every package still verifies and the altered copy is outside the catalogue",
        "15 verified, 0 refused, 15 installed",
    )?;
    type_command(&mut d, terminal, "shutdown", "the guest powers off cleanly", "powering off")?;
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while d.guest.child.try_wait()?.is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(300));
    }
    let log = d.guest.log();
    d.report.check("no kernel panic or exception during the suite", !log.contains("KERNEL PANIC") && !log.contains("EXCEPTION"), "");
    Ok(())
}

fn second_boot(guest: &mut crate::smoke::Guest, shots: &Path, report: &mut crate::smoke::Report) -> Result<()> {
    use std::time::Duration;
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = crate::scenario::parse_layout(&log)?;
    let terminal = crate::scenario::find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = crate::qemu::Qmp::from_child(&mut guest.child)?;
    let mut d = crate::scenario::Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    std::thread::sleep(Duration::from_millis(1500));

    type_command(&mut d, terminal, "apps", "the tools are still installed after a reboot", "apps: 15 installed, 0 incomplete")?;
    type_command(
        &mut d,
        terminal,
        &format!("pngcheck {FIXTURES}/good.png"),
        "an installed tool runs again without reinstalling",
        "OK: /usr/share/security/good.png",
    )?;
    type_command(&mut d, terminal, &format!("xxhsum {FIXTURES}/hashme.txt"), "xxhsum still runs after a reboot", HASHME_XXH64)?;
    type_command(
        &mut d,
        terminal,
        &format!("jhead -nofinfo {FIXTURES}/exif.jpg"),
        "jhead still runs after a reboot",
        "Camera make  : StoatOS",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("rhash --brief --skip-ok -c {FIXTURES}/hashme.sha256"),
        "rhash still verifies after a reboot",
        "Everything OK",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-hash/bin/stoat-hash {FIXTURES}/hashme.txt"),
        "stoat-hash still computes SHA-256 after a reboot",
        HASHME_SHA256,
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-hash/bin/stoat-hash -c /home/stoat/integrity.sha256"),
        "the tampered file is still rejected after a reboot",
        "integrity.txt: FAILED",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!(
            "{APPS}/stoat-fuzz/bin/stoat-fuzz --seed {FIXTURES}/good.png --seed-number 42 --strategy crc --out /home/stoat/mutant3.png"
        ),
        "stoat-fuzz still runs after a reboot",
        "stoat-fuzz: strategy=crc seed=42",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-hash/bin/stoat-hash --compare /home/stoat/mutant1.png /home/stoat/mutant3.png"),
        "the seed reproduces the same mutant after a reboot",
        "MATCH",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("dump-pe {FIXTURES}/sample.exe > /home/stoat/pe2.txt"),
        "dump-pe still writes a parsed report after a reboot",
        "ran 1 program(s): exit status 0",
    )?;
    type_command(
        &mut d,
        terminal,
        "run /bin/c-cat.elf /home/stoat/pe2.txt",
        "dump-pe still lists the .text section after a reboot",
        "Sec Name: .text",
    )?;
    type_command(&mut d, terminal, "cstool x64 4831c0c3", "cstool still disassembles after a reboot", "rax, rax")?;
    type_command(
        &mut d,
        terminal,
        &format!("echo hunter2 | {APPS}/passwdqc/bin/pwqcheck -1 config={APPS}/passwdqc/share/passwdqc.conf"),
        "passwdqc still enforces its policy after a reboot",
        "Bad passphrase (not enough different characters or classes for this length)",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("{APPS}/stoat-pcap/bin/stoat-pcap {FIXTURES}/audit.pcap > /home/stoat/pcap2.txt"),
        "stoat-pcap still writes reports after a reboot",
        "ran 1 program(s): exit status 0",
    )?;
    type_command(
        &mut d,
        terminal,
        "run /bin/c-cat.elf /home/stoat/pcap2.txt",
        "stoat-pcap still reads captures after a reboot",
        "TLS ClientHello SNI=probe.stoatos.test",
    )?;
    type_command(
        &mut d,
        terminal,
        &format!("brssl verify -CA {FIXTURES}/tls-ca.pem {FIXTURES}/tls-leaf.pem"),
        "brssl still verifies chains after a reboot",
        "Validation success",
    )?;
    for id in [
        "ssdeep",
        "foremost",
        "pngcheck",
        "argon2",
        "xorsearch",
        "xxhsum",
        "jhead",
        "rhash",
        "dump-pe",
        "cstool",
        "passwdqc",
        "stoat-pcap",
        "brssl",
        "stoat-hash",
        "stoat-fuzz",
    ] {
        type_command(&mut d, terminal, &format!("uninstall {id}"), "the tool uninstalls cleanly", &format!("uninstalled {id}"))?;
    }
    type_command(&mut d, terminal, "apps", "the registry is empty again", "apps: 0 installed, 0 incomplete")?;
    type_command(&mut d, terminal, "shutdown", "the second boot powers off cleanly", "powering off")?;
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while d.guest.child.try_wait()?.is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(300));
    }
    Ok(())
}
