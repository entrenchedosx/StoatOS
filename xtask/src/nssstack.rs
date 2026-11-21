//! Authentic Mozilla NSS softoken, initialization and certificate stack.
//!
//! The source is the checksum-pinned NSS 3.28.6 tree from Firefox 52.9.0esr.
//! TigerOS links softoken into the executable instead of loading
//! `libsoftokn3.so`; `userland/ports/nss/pk11load_static.c` is NSS's own
//! module loader with only that internal-module branch replaced. Everything
//! else - PKCS#11, softoken, the SQLite certificate database, PKIX-free
//! certificate chain verification and libssl later - is Mozilla's code.
//!
//! Every result reported by this harness is produced by a Ring 3 guest.

use std::path::{Path, PathBuf};
use std::sync::Arc;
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

/// The complete freebl set needed by softoken, certificate verification and TLS.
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

const BASE: &[&str] = &[
    "lib/base/arena.c",
    "lib/base/error.c",
    "lib/base/errorval.c",
    "lib/base/hashops.c",
    "lib/base/libc.c",
    "lib/base/tracker.c",
    "lib/base/item.c",
    "lib/base/utf8.c",
    "lib/base/list.c",
    "lib/base/hash.c",
];

const DEV: &[&str] = &["lib/dev/devslot.c", "lib/dev/devtoken.c", "lib/dev/devutil.c", "lib/dev/ckhelper.c"];

const PKI: &[&str] = &[
    "lib/pki/asymmkey.c",
    "lib/pki/certificate.c",
    "lib/pki/cryptocontext.c",
    "lib/pki/symmkey.c",
    "lib/pki/trustdomain.c",
    "lib/pki/tdcache.c",
    "lib/pki/certdecode.c",
    "lib/pki/pkistore.c",
    "lib/pki/pkibase.c",
    "lib/pki/pki3hack.c",
];

/// `pk11load.c` is replaced by `userland/ports/nss/pk11load_static.c`.
const PK11WRAP: &[&str] = &[
    "lib/pk11wrap/dev3hack.c",
    "lib/pk11wrap/pk11akey.c",
    "lib/pk11wrap/pk11auth.c",
    "lib/pk11wrap/pk11cert.c",
    "lib/pk11wrap/pk11cxt.c",
    "lib/pk11wrap/pk11err.c",
    "lib/pk11wrap/pk11kea.c",
    "lib/pk11wrap/pk11list.c",
    "lib/pk11wrap/pk11mech.c",
    "lib/pk11wrap/pk11merge.c",
    "lib/pk11wrap/pk11nobj.c",
    "lib/pk11wrap/pk11obj.c",
    "lib/pk11wrap/pk11pars.c",
    "lib/pk11wrap/pk11pbe.c",
    "lib/pk11wrap/pk11pk12.c",
    "lib/pk11wrap/pk11pqg.c",
    "lib/pk11wrap/pk11sdr.c",
    "lib/pk11wrap/pk11skey.c",
    "lib/pk11wrap/pk11slot.c",
    "lib/pk11wrap/pk11util.c",
];

const CERTDB: &[&str] = &[
    "lib/certdb/alg1485.c",
    "lib/certdb/certdb.c",
    "lib/certdb/certv3.c",
    "lib/certdb/certxutl.c",
    "lib/certdb/crl.c",
    "lib/certdb/genname.c",
    "lib/certdb/stanpcertdb.c",
    "lib/certdb/polcyxtn.c",
    "lib/certdb/secname.c",
    "lib/certdb/xauthkid.c",
    "lib/certdb/xbsconst.c",
    "lib/certdb/xconst.c",
];

const CRYPTOHI: &[&str] =
    &["lib/cryptohi/sechash.c", "lib/cryptohi/seckey.c", "lib/cryptohi/secsign.c", "lib/cryptohi/secvfy.c", "lib/cryptohi/dsautil.c"];

const CERTHIGH: &[&str] = &[
    "lib/certhigh/certhtml.c",
    "lib/certhigh/certreq.c",
    "lib/certhigh/crlv2.c",
    "lib/certhigh/ocsp.c",
    "lib/certhigh/ocspsig.c",
    "lib/certhigh/certhigh.c",
    "lib/certhigh/certvfy.c",
    "lib/certhigh/certvfypkix.c",
    "lib/certhigh/xcrldist.c",
];

/// NSS's genuine TLS protocol implementation. It is linked only into the TLS
/// guest fixture so the certificate-only tests keep their smaller binary.
const SSL: &[&str] = &[
    "lib/ssl/dtlscon.c",
    "lib/ssl/prelib.c",
    "lib/ssl/ssl3con.c",
    "lib/ssl/ssl3gthr.c",
    "lib/ssl/sslauth.c",
    "lib/ssl/sslcon.c",
    "lib/ssl/ssldef.c",
    "lib/ssl/sslenum.c",
    "lib/ssl/sslerr.c",
    "lib/ssl/sslerrstrs.c",
    "lib/ssl/sslinit.c",
    "lib/ssl/ssl3ext.c",
    "lib/ssl/ssl3exthandle.c",
    "lib/ssl/sslmutex.c",
    "lib/ssl/unix_err.c",
    "lib/ssl/sslnonce.c",
    "lib/ssl/sslreveal.c",
    "lib/ssl/sslsecur.c",
    "lib/ssl/sslsnce.c",
    "lib/ssl/sslsock.c",
    "lib/ssl/ssltrace.c",
    "lib/ssl/sslver.c",
    "lib/ssl/authcert.c",
    "lib/ssl/cmpcert.c",
    "lib/ssl/sslinfo.c",
    "lib/ssl/ssl3ecc.c",
    "lib/ssl/tls13con.c",
    "lib/ssl/tls13exthandle.c",
    "lib/ssl/tls13hkdf.c",
    "lib/ssl/sslcert.c",
    "lib/ssl/sslgrp.c",
];

const NSS_INIT: &[&str] = &["lib/nss/nssinit.c", "lib/nss/nssoptions.c", "lib/nss/nssver.c"];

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
    // TigerOS uses NSS's classic certificate-chain verifier, not libpkix.
    "NSS_DISABLE_LIBPKIX",
    "SHLIB_PREFIX=\"\"",
    "SHLIB_SUFFIX=\"so\"",
    "SHLIB_VERSION=\"3\"",
    "SOFTOKEN_LIB_NAME=\"libsoftokn3.so\"",
    // softoken's sdb.c tightens a new DB to 0600; TigerOS has no mode bits.
    "chmod=tiger_chmod",
    "SOFTOKEN_SHLIB_VERSION=\"3\"",
];

fn sqlite_source() -> Result<PathBuf> {
    let source = util::build_dir().join("ext/sqlite/sqlite-amalgamation-3460100/sqlite3.c");
    if !source.is_file() {
        return err(format!("SQLite amalgamation is missing at {}", source.display()));
    }
    Ok(source)
}

fn includes(nss: &Path, nspr: &Path, sqlite: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![
        // The NSS SSL sources include <syslog.h> on Unix; TigerOS has no
        // syslog service, so the port supplies its declaration-only header.
        util::repo_root().join("userland/ports/nss/include"),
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
        nss.join("lib/pki"),
        nss.join("lib/base"),
        nss.join("lib/dev"),
        nss.join("lib/pkcs7"),
        nss.join("lib/smime"),
        nss.join("lib/ssl"),
        nspr.join("pr/include"),
        nspr.join("pr/include/private"),
        nspr.join("lib/ds"),
        nspr.join("lib/libc/include"),
        sqlite.parent().unwrap_or(sqlite).to_path_buf(),
    ];
    dirs.sort();
    dirs.dedup();
    dirs
}

fn build_objects(
    toolchain: &Toolchain,
    name: &str,
    relative: &[&str],
    root: &Path,
    includes: &[PathBuf],
    defines: &[String],
    out: &Path,
) -> Result<Vec<PathBuf>> {
    let mut objects = Vec::new();
    for (index, source) in relative.iter().enumerate() {
        let path = root.join(source);
        if !path.is_file() {
            return err(format!("NSS source {source} is missing"));
        }
        let object = out.join(format!("{name}-{index:03}.o"));
        cbuild::compile(toolchain, &Compile { source: &path, object: &object, include_dirs: includes, defines, strict: false })?;
        objects.push(object);
    }
    Ok(objects)
}

pub struct Build {
    pub test: PathBuf,
    objects: Vec<PathBuf>,
    includes: Vec<PathBuf>,
    defines: Vec<String>,
    nspr_archive: PathBuf,
    objects_dir: PathBuf,
}

pub fn build(toolchain: &Toolchain, libc: &Libc) -> Result<Build> {
    verify_provenance()?;
    let nss = upstream()?;
    let (nspr_archive, nspr_source) = crate::nspr::library(toolchain)?;
    let sqlite = sqlite_source()?;
    let includes = includes(&nss, &nspr_source, &sqlite);
    let defines: Vec<String> = DEFINES.iter().map(|define| (*define).to_string()).collect();
    let out = cbuild::output_dir().join("ports/nssstack");
    let objects_dir = out.join("obj");
    std::fs::create_dir_all(&objects_dir)?;

    let mut objects = build_objects(toolchain, "freebl", FREEBL, &nss, &includes, &defines, &objects_dir)?;
    objects.extend(build_objects(toolchain, "util", UTIL, &nss, &includes, &defines, &objects_dir)?);
    objects.extend(build_objects(toolchain, "softoken", SOFTOKEN, &nss, &includes, &defines, &objects_dir)?);

    let repo = util::repo_root();
    for (index, relative) in PLATFORM.iter().enumerate() {
        let object = objects_dir.join(format!("platform-{index:03}.o"));
        cbuild::compile(
            toolchain,
            &Compile { source: &repo.join(relative), object: &object, include_dirs: &includes, defines: &defines, strict: false },
        )?;
        objects.push(object);
    }

    let sqlite_object = objects_dir.join("sqlite3.o");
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
    objects.push(sqlite_object);

    let test_object = objects_dir.join("pkcs11test.o");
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
    let mut link_objects = vec![test_object];
    link_objects.extend(objects.iter().cloned());
    link_objects.push(nspr_archive.clone());
    let test = cbuild::link(toolchain, libc, &LinkSpec { name: "pkcs11test", objects: &link_objects, stack_kib: 512 })?;
    Ok(Build { test, objects, includes, defines, nspr_archive, objects_dir })
}

impl Build {
    /// Link a guest program against the same authentic softoken/freebl/util
    /// base. `stack` adds NSS initialization, PKCS#11 wrap, certificate DB and
    /// chain verification; `extra` are additional source files.
    fn guest(&self, toolchain: &Toolchain, libc: &Libc, source: &Path, name: &str, stack: bool, tls: bool) -> Result<PathBuf> {
        let nss = upstream()?;
        let repo = util::repo_root();
        let mut objects = Vec::new();
        if stack {
            let mut sources = Vec::new();
            sources.extend_from_slice(BASE);
            sources.extend_from_slice(DEV);
            sources.extend_from_slice(PKI);
            sources.extend_from_slice(PK11WRAP);
            sources.extend_from_slice(CERTDB);
            sources.extend_from_slice(CRYPTOHI);
            sources.extend_from_slice(CERTHIGH);
            sources.extend_from_slice(NSS_INIT);
            if tls {
                sources.extend_from_slice(SSL);
            }
            objects.extend(build_objects(toolchain, "stack", &sources, &nss, &self.includes, &self.defines, &self.objects_dir)?);
            let pk11load = self.objects_dir.join("pk11load-static.o");
            cbuild::compile(
                toolchain,
                &Compile {
                    source: &repo.join("userland/ports/nss/pk11load_static.c"),
                    object: &pk11load,
                    include_dirs: &self.includes,
                    defines: &self.defines,
                    strict: false,
                },
            )?;
            objects.push(pk11load);
        }

        let test_object = self.objects_dir.join(format!("{name}.o"));
        cbuild::compile(
            toolchain,
            &Compile { source, object: &test_object, include_dirs: &self.includes, defines: &self.defines, strict: false },
        )?;
        let mut link_objects = vec![test_object];
        link_objects.extend(objects);
        link_objects.extend(self.objects.iter().cloned());
        link_objects.push(self.nspr_archive.clone());
        cbuild::link(toolchain, libc, &LinkSpec { name, objects: &link_objects, stack_kib: 512 })
    }
}

pub enum Mode {
    Pkcs11,
    Init,
    Db,
    Cert,
    Tls,
}

impl Mode {
    fn needs_network(&self) -> bool {
        matches!(self, Mode::Tls)
    }
}

pub struct Options {
    pub mode: Mode,
    pub tcg: bool,
    pub memory_mib: u32,
    pub build_only: bool,
}

/// A deliberately broken TLS peer for the negative handshake path: it accepts
/// a TCP connection and closes it without a ServerHello. The client must fail
/// the handshake and must not send the HTTP request.
fn serve_interrupted(stop: &std::sync::Arc<std::sync::atomic::AtomicBool>) -> Result<()> {
    use std::net::TcpListener;
    let listener =
        TcpListener::bind("127.0.0.1:8447").map_err(|e| format!("cannot bind interrupted TLS fixture on 127.0.0.1:8447: {e}"))?;
    listener.set_nonblocking(true)?;
    let stop = stop.clone();
    std::thread::spawn(move || {
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => drop(stream),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
    });
    Ok(())
}

/// A TLS peer that completes the handshake with the valid certificate, reads
/// the request, then drops the connection without any HTTP response. The client
/// must report truncation rather than a successful empty response.
fn serve_abrupt(stop: &std::sync::Arc<std::sync::atomic::AtomicBool>) -> Result<()> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use std::io::Read;
    use std::net::TcpListener;

    let fixtures = util::repo_root().join("tests/fixtures/tls");
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(fixtures.join("good.pem"))
        .map_err(|e| format!("good.pem: {e}"))?
        .collect::<std::result::Result<_, _>>()?;
    let key = PrivateKeyDer::from_pem_file(fixtures.join("good.key")).map_err(|e| format!("good.key: {e}"))?;
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:8449").map_err(|e| format!("cannot bind abrupt TLS fixture on 127.0.0.1:8449: {e}"))?;
    listener.set_nonblocking(true)?;
    let stop = stop.clone();
    std::thread::spawn(move || {
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
                    let config = config.clone();
                    std::thread::spawn(move || {
                        let Ok(mut connection) = rustls::ServerConnection::new(config) else { return };
                        let mut request = [0u8; 4096];
                        let mut tls = rustls::Stream::new(&mut connection, &mut stream);
                        let _ = tls.read(&mut request);
                        // Drop without close_notify or an HTTP response.
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
    });
    Ok(())
}

fn read_log(path: &Path) -> String {
    std::fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

fn run_guest(test: &Path, program: &str, prefix: &str, opts: &Options) -> Result<()> {
    let programs = vec![(program.to_string(), test.to_path_buf())];
    let startup = vec![program.to_string()];
    // Validation image (512 MiB): the statically linked Mozilla stack is
    // deliberately larger than the 128 MiB product initramfs.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut resources = Vec::new();
    if opts.mode.needs_network() {
        // The TLS fixtures' CAs are trusted only by this disposable test image.
        let fixtures = util::repo_root().join("tests/fixtures/tls");
        resources.push(("/etc/ssl/certs/tiger-test-ca.der".to_string(), std::fs::read(fixtures.join("ca.der"))?));
        resources.push(("/etc/ssl/certs/tiger-test-future-ca.der".to_string(), std::fs::read(fixtures.join("futureca.der"))?));
    }
    let image =
        crate::build_image_with_resources(false, &[], None, &programs, &startup, Some(&format!("tigeros-{prefix}.img")), &resources)?;

    let evidence = util::build_dir().join("nssstack");
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join(format!("data-{prefix}.img"));
    let _ = std::fs::remove_file(&data);
    crate::image::ensure_data_image_mib(&data, 128)?;
    let serial = evidence.join(format!("{prefix}-serial.log"));
    let _ = std::fs::remove_file(&serial);

    let config = qemu::Config {
        network: opts.mode.needs_network(),
        image,
        data_image: data,
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        absolute_pointer: false,
    };
    // The TLS fixture is a genuine host-side TLS server. QEMU user networking
    // exposes the host loopback as 10.0.2.2, so the guest reaches ordinary TCP
    // and then lets NSS perform the handshake over it.
    let tls_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let tls_seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    if opts.mode.needs_network() {
        crate::scenario06::serve_tls(&tls_stop, &tls_seen)?;
        serve_interrupted(&tls_stop)?;
        serve_abrupt(&tls_stop)?;
    }
    println!("booting TigerOS with {prefix} ({} MiB)...", opts.memory_mib);
    let mut child = qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let started = Instant::now();
    let mut failure = None;
    loop {
        let log = read_log(&serial);
        if log.contains(&format!("{prefix}: DONE")) {
            break;
        }
        if log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            failure = Some(String::from("the kernel failed while the NSS test ran"));
            break;
        }
        if log.contains(&format!("{program} status=")) || log.contains(&format!("c-{program} status=")) {
            failure = Some(String::from("the NSS test process exited before printing DONE (a contained fault is in the serial log)"));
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
    tls_stop.store(true, std::sync::atomic::Ordering::Relaxed);

    let mut report = String::new();
    for line in log.lines().filter(|line| line.contains(&format!("{prefix}: "))) {
        if let Some(at) = line.find(&format!("{prefix}: ")) {
            let text = &line[at..];
            println!("  {text}");
            report.push_str(text);
            report.push('\n');
        }
    }
    std::fs::write(evidence.join(format!("{prefix}-result.txt")), &report)?;
    if let Some(failure) = failure {
        return err(format!("{failure}; serial log: {}", serial.display()));
    }
    let summary = log.lines().find(|line| line.contains(&format!("{prefix}: SUMMARY"))).unwrap_or("no summary line").to_string();
    if !summary.ends_with("fail=0") {
        return err(format!("the guest NSS test reported failures ({summary}); serial log: {}", serial.display()));
    }
    println!("{summary}");
    println!("evidence: {}", evidence.display());
    Ok(())
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let toolchain = Toolchain::find()?;
    let libc = cbuild::build_libc(&toolchain)?;
    let build = build(&toolchain, &libc)?;
    let (test, program, prefix) = match opts.mode {
        Mode::Pkcs11 => (build.test.clone(), "c-pkcs11test", "pkcs11test"),
        Mode::Init => {
            let source = util::repo_root().join("userland/ports/nss/nssinit_test.c");
            let test = build.guest(&toolchain, &libc, &source, "nssinit-test", true, false)?;
            (test, "c-nssinit-test", "nssinit")
        }
        Mode::Db => {
            let source = util::repo_root().join("userland/ports/nss/nssdb_test.c");
            let test = build.guest(&toolchain, &libc, &source, "nssdb-test", true, false)?;
            (test, "c-nssdb-test", "nssdb")
        }
        Mode::Cert => {
            let source = util::repo_root().join("userland/ports/nss/certverify_test.c");
            let test = build.guest(&toolchain, &libc, &source, "certverify-test", true, false)?;
            (test, "c-certverify-test", "certverify")
        }
        Mode::Tls => {
            let source = util::repo_root().join("userland/ports/nss/nsstls_test.c");
            let test = build.guest(&toolchain, &libc, &source, "nsstls-test", true, true)?;
            (test, "c-nsstlstest", "nsstls")
        }
    };
    println!("{program}: {} ({} KiB)", test.display(), std::fs::metadata(&test)?.len() / 1024);
    if opts.build_only {
        return Ok(());
    }
    run_guest(&test, program, prefix, opts)
}
