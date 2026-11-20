//! Authentic Mozilla NSS softoken/PKCS#11 and, later, certificate/TLS stack.
//!
//! This builds the real NSS 3.28.6 translation units from the checksum-pinned
//! Firefox 52.9.0esr source tree against TigerOS libc, NSPR and the existing
//! SQLite port. The softoken module is linked into the executable because NSS's
//! shared-library loader is not used on TigerOS; the NSC_* entry points, PKCS#11
//! state machine, database format and cryptography remain Mozilla's code.
//!
//! No host build substitutes for guest execution: the resulting ELF is booted
//! under QEMU and its PKCS#11 session runs in Ring 3.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::cbuild::{self, Compile, Libc, LinkSpec, Toolchain};
use crate::qemu;
use crate::util::{self, Result, err};

const VERSION: &str = "3.28.6";
const SOURCE_SHA256: &str = "c01d09658c53c1b3a496e353a24dad03b26b81d3b1d099abc26a06f81c199dd6";

fn upstream() -> Result<PathBuf> {
    let root = util::build_dir().join("ext/firefox-52.9.0esr/security/nss");
    if !root.join("lib/softoken/pkcs11.c").is_file() {
        return err(format!("NSS {VERSION} source is missing at {}", root.display()));
    }
    let header = std::fs::read_to_string(root.join("lib/nss/nss.h"))?;
    if !header.contains("#define NSS_VMAJOR 3") || !header.contains("#define NSS_VMINOR 28") || !header.contains("#define NSS_VPATCH 6") {
        return err("the NSS tree is not version 3.28.6");
    }
    Ok(root)
}

fn verify_provenance() -> Result<()> {
    let tarball = util::build_dir().join("ext/firefox-52.9.0esr.source.tar.xz");
    let marker = util::build_dir().join("ext").join(format!("nss-{VERSION}.sha256"));
    let expected = std::fs::read_to_string(&marker).unwrap_or_default();
    if expected.trim() == SOURCE_SHA256 {
        return Ok(());
    }
    if tarball.is_file() {
        let digest = util::sha256_hex(&std::fs::read(&tarball)?);
        if digest == SOURCE_SHA256 {
            std::fs::write(&marker, format!("{SOURCE_SHA256}\n"))?;
            return Ok(());
        }
        return err(format!("{}: SHA-256 is {digest}, expected {SOURCE_SHA256}", tarball.display()));
    }
    err(format!("{} is missing; NSS provenance cannot be verified", tarball.display()))
}

/// The complete freebl set needed by softoken and TLS (excluding the FIPS
/// self-test and dynamic-loader wrappers, which are not part of this build).
const FREEBL: &[&str] = &[
    "lib/freebl/freeblver.c",
    "lib/freebl/sha_fast.c",
    "lib/freebl/md2.c",
    "lib/freebl/md5.c",
    "lib/freebl/sha512.c",
    "lib/freebl/alghmac.c",
    "lib/freebl/rawhash.c",
    "lib/freebl/alg2268.c",
    "lib/freebl/arcfour.c",
    "lib/freebl/arcfive.c",
    "lib/freebl/desblapi.c",
    "lib/freebl/des.c",
    "lib/freebl/drbg.c",
    "lib/freebl/chacha20poly1305.c",
    "lib/freebl/chacha20.c",
    "lib/freebl/poly1305.c",
    "lib/freebl/cts.c",
    "lib/freebl/ctr.c",
    "lib/freebl/gcm.c",
    "lib/freebl/hmacct.c",
    "lib/freebl/rijndael.c",
    "lib/freebl/aeskeywrap.c",
    "lib/freebl/camellia.c",
    "lib/freebl/dh.c",
    "lib/freebl/ec.c",
    "lib/freebl/ecdecode.c",
    "lib/freebl/pqg.c",
    "lib/freebl/dsa.c",
    "lib/freebl/rsa.c",
    "lib/freebl/rsapkcs.c",
    "lib/freebl/shvfy.c",
    "lib/freebl/tlsprfalg.c",
    "lib/freebl/seed.c",
    "lib/freebl/jpake.c",
    "lib/freebl/mpi/mpi.c",
    "lib/freebl/mpi/mplogic.c",
    "lib/freebl/mpi/mpmontg.c",
    "lib/freebl/mpi/mpprime.c",
    "lib/freebl/mpi/mp_gf2m.c",
    "lib/freebl/mpi/mpcpucache.c",
    "lib/freebl/ecl/ecl.c",
    "lib/freebl/ecl/ecl_curve.c",
    "lib/freebl/ecl/ecl_mult.c",
    "lib/freebl/ecl/ecl_gf.c",
    "lib/freebl/ecl/ecp_aff.c",
    "lib/freebl/ecl/ecp_jac.c",
    "lib/freebl/ecl/ecp_mont.c",
    "lib/freebl/ecl/ec_naf.c",
    "lib/freebl/ecl/ecp_jm.c",
    "lib/freebl/ecl/ecp_256.c",
    "lib/freebl/ecl/ecp_384.c",
    "lib/freebl/ecl/ecp_521.c",
    "lib/freebl/ecl/ecp_256_32.c",
    "lib/freebl/ecl/ecp_25519.c",
    "lib/freebl/ecl/curve25519_64.c",
    "lib/freebl/ecl/uint128.c",
];

const UTIL: &[&str] = &[
    "lib/util/quickder.c",
    "lib/util/secdig.c",
    "lib/util/derdec.c",
    "lib/util/derenc.c",
    "lib/util/dersubr.c",
    "lib/util/dertime.c",
    "lib/util/errstrs.c",
    "lib/util/nssb64d.c",
    "lib/util/nssb64e.c",
    "lib/util/nssrwlk.c",
    "lib/util/nssilock.c",
    "lib/util/oidstring.c",
    "lib/util/pkcs1sig.c",
    "lib/util/portreg.c",
    "lib/util/secalgid.c",
    "lib/util/secasn1d.c",
    "lib/util/secasn1e.c",
    "lib/util/secasn1u.c",
    "lib/util/secitem.c",
    "lib/util/secload.c",
    "lib/util/secoid.c",
    "lib/util/sectime.c",
    "lib/util/secport.c",
    "lib/util/templates.c",
    "lib/util/utf8.c",
    "lib/util/utilmod.c",
    "lib/util/utilpars.c",
];

const SOFTOKEN: &[&str] = &[
    "lib/softoken/pkcs11.c",
    "lib/softoken/pkcs11c.c",
    "lib/softoken/pkcs11u.c",
    "lib/softoken/sdb.c",
    "lib/softoken/sftkdb.c",
    "lib/softoken/lowkey.c",
    "lib/softoken/lowpbe.c",
    "lib/softoken/padbuf.c",
    "lib/softoken/sftkhmac.c",
    "lib/softoken/sftkpars.c",
    "lib/softoken/sftkpwd.c",
    "lib/softoken/softkver.c",
    "lib/softoken/tlsprf.c",
    "lib/softoken/lgglue.c",
    "lib/softoken/jpakesftk.c",
];

const PLATFORM: &[&str] = &["userland/ports/nss/tiger_rand.c", "userland/ports/nss/tiger_softoken_glue.c"];

const DEFINES: &[&str] = &[
    "XP_UNIX",
    "TIGER",
    "NSS_USE_64",
    "NSS_X64",
    "NSS_X86_OR_X64",
    "MP_API_COMPATIBLE",
    "MP_NO_DEV_ASM",
    "RIJNDAEL_INCLUDE_TABLES",
    "SHLIB_PREFIX=\"\"",
    "SHLIB_SUFFIX=\"so\"",
    "SHLIB_VERSION=\"3\"",
    "SOFTOKEN_LIB_NAME=\"libsoftokn3.so\"",
    "SOFTOKEN_SHLIB_VERSION=\"3\"",
];

fn sqlite_source() -> Result<PathBuf> {
    let source = util::build_dir().join("ext/sqlite/sqlite-amalgamation-3460100/sqlite3.c");
    if !source.is_file() {
        return err(format!("SQLite amalgamation is missing at {}", source.display()));
    }
    Ok(source)
}

fn build_objects(toolchain: &Toolchain, name: &str, relative: &[&str], root: &Path, includes: &[PathBuf], defines: &[String], out: &Path) -> Result<Vec<PathBuf>> {
    let mut objects = Vec::new();
    for (index, source) in relative.iter().enumerate() {
        let path = root.join(source);
        if !path.is_file() {
            return err(format!("NSS source {source} is missing"));
        }
        let object = out.join(format!("{name}-{index:03}.o"));
        cbuild::compile(
            toolchain,
            &Compile { source: &path, object: &object, include_dirs: includes, defines, strict: false },
        )?;
        objects.push(object);
    }
    Ok(objects)
}

pub struct Build {
    pub test: PathBuf,
}

pub fn build(toolchain: &Toolchain, libc: &Libc) -> Result<Build> {
    verify_provenance()?;
    let nss = upstream()?;
    let (nspr_archive, nspr_source) = crate::nspr::library(toolchain)?;
    let sqlite = sqlite_source()?;
    let out = cbuild::output_dir().join("ports/nssstack");
    let objects = out.join("obj");
    std::fs::create_dir_all(&objects)?;

    let mut includes = vec![
        nss.join("lib/softoken"),
        nss.join("lib/softoken/legacydb"),
        nss.join("lib/util"),
        nss.join("lib/freebl"),
        nss.join("lib/freebl/ecl"),
        nss.join("lib/freebl/mpi"),
        nss.join("lib/certdb"),
        nss.join("lib/pk11wrap"),
        nss.join("lib/cryptohi"),
        nss.join("lib/certhigh"),
        nss.join("lib/nss"),
        nss.join("lib/ssl"),
        nspr_source.join("pr/include"),
        nspr_source.join("pr/include/private"),
        nspr_source.join("lib/ds"),
        nspr_source.join("lib/libc/include"),
        sqlite.parent().ok_or("SQLite source has no directory")?.to_path_buf(),
    ];
    includes.sort();
    includes.dedup();
    let defines: Vec<String> = DEFINES.iter().map(|define| (*define).to_string()).collect();

    let mut freebl = build_objects(toolchain, "freebl", FREEBL, &nss, &includes, &defines, &objects)?;
    let mut util_objects = build_objects(toolchain, "util", UTIL, &nss, &includes, &defines, &objects)?;
    let softoken = build_objects(toolchain, "softoken", SOFTOKEN, &nss, &includes, &defines, &objects)?;

    let repo = util::repo_root();
    let mut platform = Vec::new();
    for (index, relative) in PLATFORM.iter().enumerate() {
        let object = objects.join(format!("platform-{index:03}.o"));
        cbuild::compile(
            toolchain,
            &Compile { source: &repo.join(relative), object: &object, include_dirs: &includes, defines: &defines, strict: false },
        )?;
        platform.push(object);
    }

    let sqlite_object = objects.join("sqlite3.o");
    cbuild::compile(
        toolchain,
        &Compile {
            source: &sqlite,
            object: &sqlite_object,
            include_dirs: &includes,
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

    let test_object = objects.join("pkcs11test.o");
    cbuild::compile(
        toolchain,
        &Compile {
            source: &repo.join("userland/ports/nss/pkcs11test.c"),
            object: &test_object,
            include_dirs: &includes,
            defines: &defines,
            strict: false,
        },
    )?;

    freebl.extend(util_objects.drain(..));
    freebl.extend(softoken);
    freebl.extend(platform);
    freebl.push(sqlite_object);
    // Freebl/util/softoken call NSPR for locks, threads, files and errors. The
    // same NSPR 4.35 archive that runs the networking milestone is linked here.
    freebl.push(nspr_archive);
    freebl.insert(0, test_object);

    let test = cbuild::link(
        toolchain,
        libc,
        &LinkSpec { name: "pkcs11test", objects: &freebl, stack_kib: 512 },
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
    println!("pkcs11test: {} ({} KiB)", build.test.display(), std::fs::metadata(&build.test)?.len() / 1024);
    if opts.build_only {
        return Ok(());
    }

    let programs = vec![("c-pkcs11test".to_string(), build.test.clone())];
    let startup = vec!["c-pkcs11test".to_string()];
    // This is a 512 MiB validation image, not the 128 MiB product image: the
    // statically linked NSS stack is deliberately larger than the product
    // initramfs budget, and the certificate/TLS fixture needs the room.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let image = crate::build_image_with_resources(false, &[], None, &programs, &startup, Some("tigeros-pkcs11.img"), &[])?;

    let evidence = util::build_dir().join("nssstack");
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
    println!("booting TigerOS with native PKCS#11 ({} MiB)...", opts.memory_mib);
    let mut child = qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let started = Instant::now();
    let mut failure = None;
    loop {
        let log = read_log(&serial);
        if log.contains("pkcs11test: DONE") {
            break;
        }
        if log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            failure = Some(String::from("the kernel failed while the PKCS#11 test ran"));
            break;
        }
        if log.contains("c-pkcs11test status=") {
            failure = Some(String::from("the PKCS#11 test process exited before printing DONE (a contained fault is in the serial log)"));
            break;
        }
        if let Some(status) = child.try_wait()? {
            failure = Some(format!("QEMU exited ({status}) before the PKCS#11 test finished"));
            break;
        }
        if started.elapsed() > Duration::from_secs(300) {
            failure = Some(String::from("timed out waiting for the PKCS#11 test"));
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    std::thread::sleep(Duration::from_millis(200));
    let log = read_log(&serial);
    qmp.quit();
    let _ = child.wait();

    let mut report = String::new();
    for line in log.lines().filter(|line| line.contains("pkcs11test: ")) {
        if let Some(at) = line.find("pkcs11test: ") {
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
    let summary = log.lines().find(|line| line.contains("pkcs11test: SUMMARY")).unwrap_or("no summary line").to_string();
    if !summary.ends_with("fail=0") {
        return err(format!("the guest PKCS#11 test reported failures ({summary}); serial log: {}", serial.display()));
    }
    println!("{summary}");
    println!("evidence: {}", evidence.display());
    Ok(())
}

/// Exposed for the future certificate/TLS stages: compile one C file with the
/// same NSS include set used by the softoken build.
pub fn compile_guest(toolchain: &Toolchain, libc: &Libc, source: &Path, name: &str, extra: &[PathBuf]) -> Result<PathBuf> {
    let nss = upstream()?;
    let (_, nspr_source) = crate::nspr::library(toolchain)?;
    let sqlite = sqlite_source()?;
    let out = cbuild::output_dir().join("ports/nssstack");
    std::fs::create_dir_all(&out)?;
    let includes = vec![
        nss.join("lib/softoken"),
        nss.join("lib/util"),
        nss.join("lib/freebl"),
        nss.join("lib/freebl/ecl"),
        nss.join("lib/freebl/mpi"),
        nss.join("lib/certdb"),
        nss.join("lib/pk11wrap"),
        nss.join("lib/cryptohi"),
        nss.join("lib/certhigh"),
        nss.join("lib/nss"),
        nss.join("lib/ssl"),
        nspr_source.join("pr/include"),
        nspr_source.join("pr/include/private"),
        nspr_source.join("lib/ds"),
        nspr_source.join("lib/libc/include"),
        sqlite.parent().ok_or("SQLite source has no directory")?.to_path_buf(),
    ];
    let defines: Vec<String> = DEFINES.iter().map(|define| (*define).to_string()).collect();
    let object = out.join(format!("{name}.o"));
    cbuild::compile(toolchain, &Compile { source, object: &object, include_dirs: &includes, defines: &defines, strict: false })?;
    let mut objects = vec![object];
    objects.extend_from_slice(extra);
    cbuild::link(toolchain, libc, &LinkSpec { name, objects: &objects, stack_kib: 512 })
}
