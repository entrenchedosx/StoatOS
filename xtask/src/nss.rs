//! Mozilla NSS 3.28.6 (freebl and NSS utility) for TigerOS.
//!
//! The source is the authentic NSS tree shipped in the pinned Firefox
//! 52.9.0esr release tarball already extracted into `build/ext/`. The tarball
//! is identified by its SHA-256 so the provenance of every compiled file is
//! fixed. Only `lib/freebl` and `lib/util` are staged; the platform patch adds
//! a TigerOS branch to NSS's own RNG backend so `RNG_SystemRNG` reads the
//! kernel CSPRNG through the ABI `GETRANDOM` call instead of `/dev/urandom`.
//! No cryptographic algorithm is modified.
//!
//! The guest program calls NSS's real `SHA256_*`, `SHA384_*`, `SHA512_*`,
//! `HMAC_*`, `AES_*` and `RNG_*` entry points with NIST/RFC known-answer
//! vectors. A host build is never used as a substitute for guest execution.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::cbuild::{self, Compile, Libc, LinkSpec, Toolchain};
use crate::qemu;
use crate::util::{self, Result, err};

pub const VERSION: &str = "3.28.6";
pub const SOURCE_TARBALL: &str = "firefox-52.9.0esr.source.tar.xz";
pub const SOURCE_SHA256: &str = "c01d09658c53c1b3a496e353a24dad03b26b81d3b1d099abc26a06f81c199dd6";

fn ext_root() -> PathBuf {
    util::build_dir().join("ext").join("firefox-52.9.0esr")
}

fn upstream_root() -> Result<PathBuf> {
    let root = ext_root().join("security/nss");
    let header = root.join("lib/nss/nss.h");
    let text = std::fs::read_to_string(&header)
        .map_err(|_| format!("NSS {VERSION} is not extracted at {} (run the Firefox source fetch first)", root.display()))?;
    if !text.contains("#define NSS_VMAJOR 3") || !text.contains("#define NSS_VMINOR 28") || !text.contains("#define NSS_VPATCH 6") {
        return err(format!("{} is not NSS {VERSION}", header.display()));
    }
    Ok(root)
}

/// Records (and checks once) the checksum of the release tarball the tree came
/// from, so a mismatch is noticed before its code is compiled.
fn verify_provenance() -> Result<()> {
    let tarball = util::build_dir().join("ext").join(SOURCE_TARBALL);
    if !tarball.is_file() {
        return err(format!("{} is missing; NSS provenance cannot be verified", tarball.display()));
    }
    let marker = util::build_dir().join("ext").join(format!("nss-{VERSION}.sha256"));
    let expected = std::fs::read_to_string(&marker).unwrap_or_default();
    if expected.trim() != SOURCE_SHA256 {
        let digest = util::sha256_hex(&std::fs::read(&tarball)?);
        if digest != SOURCE_SHA256 {
            return err(format!("{}: SHA-256 is {digest}, expected {SOURCE_SHA256}", tarball.display()));
        }
        std::fs::write(&marker, format!("{SOURCE_SHA256}\n"))?;
    }
    Ok(())
}

fn stage_root() -> PathBuf {
    util::build_dir().join("ext").join(format!("nss-{VERSION}")).join("tiger-src")
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

const PATCH_REVISION: &str = "2";

fn stage(upstream: &Path) -> Result<PathBuf> {
    let staged = stage_root();
    let marker = staged.join(".tiger-patch-revision");
    let revision = std::fs::read_to_string(&marker).unwrap_or_default();
    if !staged.join("lib/freebl/blapi.h").is_file() || revision.trim() != PATCH_REVISION {
        let _ = std::fs::remove_dir_all(&staged);
        copy_tree(&upstream.join("lib/freebl"), &staged.join("lib/freebl"))?;
        copy_tree(&upstream.join("lib/util"), &staged.join("lib/util"))?;
        // NSS's generated error-string table is produced by its own build and
        // is not part of the source tree; freebl's algorithms do not need it,
        // so that module is left out of the build.
        std::fs::write(&marker, PATCH_REVISION)?;
    }
    Ok(staged)
}

/// freebl modules compiled for the first milestone: the hash implementations
/// and their raw-hash table, HMAC, AES (CBC/CTR/GCM machinery), the NSS DRBG
/// and its platform RNG, plus the version module.
const FREEBL_SOURCES: &[&str] = &[
    "lib/freebl/sha512.c",
    "lib/freebl/sha_fast.c",
    "lib/freebl/md5.c",
    "lib/freebl/md2.c",
    "lib/freebl/rawhash.c",
    "lib/freebl/alghmac.c",
    "lib/freebl/hmacct.c",
    "lib/freebl/rijndael.c",
    "lib/freebl/ctr.c",
    "lib/freebl/cts.c",
    "lib/freebl/gcm.c",
    "lib/freebl/drbg.c",
    "lib/freebl/rsa.c",
    "lib/freebl/rsapkcs.c",
    // NSS's own multiprecision arithmetic, used by RSA/ECDSA/DSA and by the
    // DRBG's self-tests.
    "lib/freebl/mpi/mpi.c",
    "lib/freebl/mpi/mplogic.c",
    "lib/freebl/mpi/mpmontg.c",
    "lib/freebl/mpi/mpprime.c",
    "lib/freebl/mpi/mp_gf2m.c",
    "lib/freebl/mpi/mpcpucache.c",
];

/// The TigerOS platform RNG module. NSS selects one of these per operating
/// system (unix_rand.c, win_rand.c, os2_rand.c); this is the TigerOS one.
const PLATFORM_SOURCES: &[&str] = &["tiger_rand.c"];

/// NSS's PORT_/SECITEM_ compatibility layer. Freebl calls these for every
/// allocation and error report; they are Mozilla's implementations, linked
/// from the same source tree.
const UTIL_SOURCES: &[&str] = &["lib/util/secitem.c", "lib/util/secport.c", "lib/util/secoid.c"];

const DEFINES: &[&str] =
    &["XP_UNIX", "TIGER", "NSS_USE_64", "NSS_X64", "NSS_X86_OR_X64", "MP_API_COMPATIBLE", "MP_NO_DEV_ASM", "RIJNDAEL_INCLUDE_TABLES"];

fn include_dirs(staged: &Path, nspr: &Path) -> Vec<PathBuf> {
    vec![
        staged.join("lib/freebl"),
        // blapit.h includes ecl-exp.h and mpi headers by bare name; NSS's own
        // build puts these subdirectories on the include path too.
        staged.join("lib/freebl/ecl"),
        staged.join("lib/freebl/mpi"),
        staged.join("lib/util"),
        nspr.join("pr/include"),
        nspr.join("pr/include/private"),
        nspr.join("lib/ds"),
        nspr.join("lib/libc/include"),
    ]
}

fn archive(toolchain: &Toolchain, objects: &[PathBuf], path: &Path) -> Result<()> {
    let _ = std::fs::remove_file(path);
    let mut command = Command::new(toolchain.ar());
    command.arg("rcs").arg(path).args(objects);
    util::run(&mut command)?;
    Ok(())
}

pub struct Build {
    pub test: PathBuf,
}

pub fn build(toolchain: &Toolchain, libc: &Libc) -> Result<Build> {
    verify_provenance()?;
    let upstream = upstream_root()?;
    let staged = stage(&upstream)?;
    let (nspr_archive, nspr_source) = crate::nspr::library(toolchain)?;
    let includes = include_dirs(&staged, &nspr_source);
    let defines: Vec<String> = DEFINES.iter().map(|define| (*define).to_string()).collect();

    let out = cbuild::output_dir().join("ports/nss");
    let objects_dir = out.join("obj");
    std::fs::create_dir_all(&objects_dir)?;
    let mut freebl_objects = Vec::new();
    for (index, relative) in FREEBL_SOURCES.iter().enumerate() {
        let source = staged.join(relative);
        if !source.is_file() {
            return err(format!("NSS source {relative} is missing from {}", staged.display()));
        }
        let object = objects_dir.join(format!("freebl-{index:03}-{}.o", relative.replace(['/', '.'], "_")));
        cbuild::compile(
            toolchain,
            &Compile { source: &source, object: &object, include_dirs: &includes, defines: &defines, strict: false },
        )?;
        freebl_objects.push(object);
    }
    for (index, name) in PLATFORM_SOURCES.iter().enumerate() {
        let source = util::repo_root().join("userland/ports/nss").join(name);
        let object = objects_dir.join(format!("platform-{index:03}-{name}.o"));
        cbuild::compile(
            toolchain,
            &Compile { source: &source, object: &object, include_dirs: &includes, defines: &defines, strict: false },
        )?;
        freebl_objects.push(object);
    }
    let freebl = out.join("libfreebl.a");
    archive(toolchain, &freebl_objects, &freebl)?;

    let mut util_objects = Vec::new();
    for (index, relative) in UTIL_SOURCES.iter().enumerate() {
        let source = staged.join(relative);
        let object = objects_dir.join(format!("util-{index:03}-{}.o", relative.replace(['/', '.'], "_")));
        cbuild::compile(
            toolchain,
            &Compile { source: &source, object: &object, include_dirs: &includes, defines: &defines, strict: false },
        )?;
        util_objects.push(object);
    }
    let nssutil = out.join("libnssutil.a");
    archive(toolchain, &util_objects, &nssutil)?;

    let test_object = out.join("nsstest.o");
    cbuild::compile(
        toolchain,
        &Compile {
            source: &util::repo_root().join("userland/ports/nss/nsstest.c"),
            object: &test_object,
            include_dirs: &includes,
            defines: &defines,
            strict: false,
        },
    )?;
    println!(
        "NSS {VERSION}: freebl {} objects ({} KiB), nssutil {} objects ({} KiB)",
        freebl_objects.len(),
        std::fs::metadata(&freebl)?.len() / 1024,
        util_objects.len(),
        std::fs::metadata(&nssutil)?.len() / 1024
    );
    let test = cbuild::link(
        toolchain,
        libc,
        &LinkSpec { name: "nsstest", objects: &[test_object, freebl, nssutil, nspr_archive], stack_kib: 512 },
    )?;
    Ok(Build { test })
}

pub struct Options {
    pub tcg: bool,
    pub memory_mib: u32,
    pub build_only: bool,
}

fn read_log(path: &Path) -> String {
    std::fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let toolchain = Toolchain::find()?;
    let libc = cbuild::build_libc(&toolchain)?;
    let build = build(&toolchain, &libc)?;
    println!("nsstest: {} ({} KiB)", build.test.display(), std::fs::metadata(&build.test)?.len() / 1024);
    if opts.build_only {
        return Ok(());
    }

    let programs = vec![("c-nsstest".to_string(), build.test.clone())];
    let startup = vec!["c-nsstest".to_string()];
    let image = crate::build_image_with_resources(false, &[], None, &programs, &startup, Some("tigeros-nss.img"), &[])?;

    let evidence = util::build_dir().join("nss");
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    let _ = std::fs::remove_file(&data);
    crate::image::ensure_data_image_mib(&data, 128)?;
    let serial = evidence.join("serial.log");
    let _ = std::fs::remove_file(&serial);

    let config = qemu::Config {
        network: false,
        image,
        data_image: data,
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        absolute_pointer: false,
    };
    println!("booting TigerOS with the native NSS test ({} MiB)...", opts.memory_mib);
    let mut child = qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let started = Instant::now();
    let mut failure = None;
    loop {
        let log = read_log(&serial);
        if log.contains("nsstest: DONE") {
            break;
        }
        if log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            failure = Some(String::from("the kernel failed while the NSS test ran"));
            break;
        }
        if let Some(status) = child.try_wait()? {
            failure = Some(format!("QEMU exited ({status}) before the NSS test finished"));
            break;
        }
        if started.elapsed() > Duration::from_secs(300) {
            failure = Some(String::from("timed out waiting for the NSS test"));
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    std::thread::sleep(Duration::from_millis(200));
    let log = read_log(&serial);
    qmp.quit();
    let _ = child.wait();

    let mut report = String::new();
    for line in log.lines().filter(|line| line.contains("nsstest: ")) {
        if let Some(at) = line.find("nsstest: ") {
            let text = &line[at..];
            println!("  {text}");
            report.push_str(text);
            report.push('\n');
        }
    }
    std::fs::write(evidence.join("result.txt"), &report)?;
    if let Some(failure) = failure {
        return err(format!("{failure}; serial log: {}", serial.display()));
    }
    let summary = log.lines().find(|line| line.contains("nsstest: SUMMARY")).unwrap_or("no summary line").to_string();
    if !summary.ends_with("fail=0") {
        return err(format!("the guest NSS test reported failures ({summary}); serial log: {}", serial.display()));
    }
    println!("{summary}");
    println!("evidence: {}", evidence.display());
    Ok(())
}
