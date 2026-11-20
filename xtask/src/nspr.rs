//! Mozilla NSPR 4.35 port for TigerOS.
//!
//! The official NSPR release tarball is downloaded into `build/ext/` and its
//! SHA-256 is checked before anything is extracted. The verified tree is copied
//! into a staging directory, where platform-dispatch patches and the TigerOS
//! `_tiger.cfg`/`_tiger.h` are applied. Mozilla's NSPR sources are then compiled
//! with the same freestanding Clang target as the rest of the C runtime and
//! linked into `libnspr4.a`.
//!
//! `cargo xtask nspr --run` builds the guest test and boots TigerOS; the
//! decision about whether it passed is made from the guest's own output in the
//! serial log, not on the host.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::cbuild::{self, Compile, Libc, LinkSpec, Toolchain};
use crate::qemu;
use crate::util::{self, Result, err};

pub const VERSION: &str = "4.35";
pub const URL: &str = "https://archive.mozilla.org/pub/nspr/releases/v4.35/src/nspr-4.35.tar.gz";
pub const SHA256: &str = "7ea3297ea5969b5d25a5dd8d47f2443cda88e9ee746301f6e1e1426f8a6abc8f";

fn ext_root() -> PathBuf {
    util::build_dir().join("ext").join(format!("nspr-{VERSION}"))
}

fn pristine_root() -> PathBuf {
    ext_root().join("nspr")
}

pub fn source_root() -> PathBuf {
    ext_root().join("tiger-src")
}

fn port_dir() -> PathBuf {
    util::repo_root().join("userland/ports/nspr")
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

/// Downloads (if needed), verifies and extracts the official NSPR release.
fn fetch() -> Result<PathBuf> {
    let root = ext_root();
    std::fs::create_dir_all(&root)?;
    let tarball = root.join(format!("nspr-{VERSION}.tar.gz"));
    if !tarball.is_file() {
        println!("downloading {URL}");
        let partial = tarball.with_extension("gz.partial");
        util::run(Command::new("curl").args(["-fsSL", "--retry", "3", "-o"]).arg(&partial).arg(URL))?;
        std::fs::rename(&partial, &tarball)?;
    }
    let digest = util::sha256_hex(&std::fs::read(&tarball)?);
    if digest != SHA256 {
        let _ = std::fs::remove_file(&tarball);
        return err(format!("{URL}: SHA-256 is {digest}, expected {SHA256} (the download was removed)"));
    }
    let pristine = pristine_root();
    if !pristine.join("pr/include/prinit.h").is_file() {
        std::fs::create_dir_all(&root)?;
        // The archive's top directory is nspr-4.35; stripping it leaves nspr/.
        util::run(Command::new("tar").arg("-xzf").arg(&tarball).arg("-C").arg(&root).arg("--strip-components=1"))?;
    }
    if !pristine.join("pr/include/prinit.h").is_file() {
        return err(format!("NSPR did not unpack to {}", pristine.display()));
    }
    Ok(pristine)
}

fn replace_once(text: &str, old: &str, new: &str, file: &str) -> Result<String> {
    let count = text.matches(old).count();
    if count != 1 {
        return err(format!("{file}: expected exactly one platform-dispatch anchor, found {count}"));
    }
    Ok(text.replace(old, new))
}

/// Adds `|| defined(TIGER)` to exactly one preprocessor line, preserving the
/// line's trailing continuation backslash. Working line by line avoids embedding
/// NSPR's continuation characters in Rust string literals.
fn add_tiger_to_line(text: &str, needle: &str, file: &str) -> Result<String> {
    let mut count = 0;
    let mut lines = Vec::new();
    for line in text.lines() {
        if line.contains(needle) && !line.contains("defined(TIGER)") {
            let (body, continuation) = match line.strip_suffix('\\') {
                Some(body) => (body, "\\"),
                None => (line, ""),
            };
            lines.push(format!("{body} || defined(TIGER) {continuation}"));
            count += 1;
        } else {
            lines.push(line.to_string());
        }
    }
    if count != 1 {
        return err(format!("{file}: expected one {needle:?} line, found {count}"));
    }
    Ok(lines.join("\n"))
}

/// Like add_tiger_to_line, but changes only the first matching line (used where
/// two platform checks share a prefix but only one is the relevant branch).
fn add_tiger_to_first_line(text: &str, needle: &str, file: &str) -> Result<String> {
    let mut done = false;
    let mut lines = Vec::new();
    for line in text.lines() {
        if !done && line.contains(needle) && !line.contains("defined(TIGER)") {
            let (body, continuation) = match line.strip_suffix('\\') {
                Some(body) => (body, "\\"),
                None => (line, ""),
            };
            lines.push(format!("{body} || defined(TIGER) {continuation}"));
            done = true;
        } else {
            lines.push(line.to_string());
        }
    }
    if !done {
        return err(format!("{file}: no line matching {needle:?}"));
    }
    Ok(lines.join("\n"))
}

/// Adds `|| defined(TIGER)` to the closest preceding `#if` line of an anchor.
/// Used where several platform lists share the same prefix but only the block
/// containing the anchor is relevant.
fn add_tiger_to_preceding_if(text: &str, anchor: &str, file: &str) -> Result<String> {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let anchor_index = lines.iter().position(|line| line.trim() == anchor).ok_or_else(|| format!("{file}: anchor {anchor:?} not found"))?;
    let mut at = anchor_index;
    while at > 0 && !lines[at].starts_with("#if ") {
        at -= 1;
    }
    if !lines[at].starts_with("#if ") {
        return err(format!("{file}: no #if before {anchor:?}"));
    }
    if lines[at].contains("defined(TIGER)") {
        return Ok(lines.join("\n"));
    }
    let line = lines[at].clone();
    let (body, continuation) = match line.strip_suffix('\\') {
        Some(body) => (body, "\\"),
        None => (line.as_str(), ""),
    };
    lines[at] = format!("{body} || defined(TIGER) {continuation}");
    Ok(lines.join("\n"))
}

/// Inserts a TIGER priority branch before NSPR's Linux branch, which is the one
/// whose `PT_PRIO_MIN` uses `sched_get_priority_min`.
fn insert_tiger_priority(text: &str) -> Result<String> {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let min_line = lines
        .iter()
        .rposition(|line| line.contains("#define PT_PRIO_MIN") && line.contains("sched_get_priority_min"))
        .ok_or("NSPR _pth.h: PT_PRIO_MIN anchor not found")?;
    let mut at = min_line;
    while at > 0 && !lines[at].starts_with("#elif defined(LINUX)") {
        at -= 1;
    }
    if !lines[at].starts_with("#elif defined(LINUX)") {
        return err("NSPR _pth.h: Linux priority branch not found");
    }
    lines.splice(
        at..at,
        [
            "#elif defined(TIGER)".to_string(),
            "/* TigerOS runs one scheduling policy at one priority. */".to_string(),
            "#define PT_PRIO_MIN            0".to_string(),
            "#define PT_PRIO_MAX            0".to_string(),
        ],
    );
    Ok(lines.join("\n"))
}

/// Applies the platform-dispatch patches to the staged copy. They add a TIGER
/// branch and the TIGER entries in the pthread platform lists; no NSPR algorithm
/// or API is changed.
fn apply_patches(staged: &Path) -> Result<()> {
    let prosdep = staged.join("pr/include/md/prosdep.h");
    let text = std::fs::read_to_string(&prosdep)?;
    let text = replace_once(
        &text,
        "#elif defined(LINUX) || defined(__GNU__) || defined(__GLIBC__)\n#include \"md/_linux.h\"",
        "#elif defined(TIGER)\n#include \"md/_tiger.h\"\n\n#elif defined(LINUX) || defined(__GNU__) || defined(__GLIBC__)\n#include \"md/_linux.h\"",
        "prosdep.h",
    )?;
    std::fs::write(&prosdep, text)?;

    let pth = staged.join("pr/include/md/_pth.h");
    let text = std::fs::read_to_string(&pth)?;
    let text = add_tiger_to_line(&text, "defined(AIX) || defined(SOLARIS)", "_pth.h invalid handle")?;
    let text = add_tiger_to_line(&text, "defined(__GNU__)|| defined(__GLIBC__)", "_pth.h sigtimedwait")?;
    let text = insert_tiger_priority(&text)?;
    let text = add_tiger_to_line(&text, "defined(HPUX) || defined(SOLARIS)", "_pth.h yield")?;
    std::fs::write(&pth, text)?;

    // ptio.c chooses the select() fd_set argument type before NSPR's platform
    // header is visible. Add TigerOS to that platform list; select() itself is
    // not used because _PR_USE_POLL is in effect.
    let ptio = staged.join("pr/src/pthreads/ptio.c");
    let text = std::fs::read_to_string(&ptio)?;
    let text = add_tiger_to_first_line(&text, "#elif (defined(AIX) && !defined(AIX4_1))", "ptio.c select fd_set type")?;
    let text = add_tiger_to_preceding_if(&text, "#define _PR_FCNTL_FLAGS O_NONBLOCK", "ptio.c fcntl flags")?;
    std::fs::write(&ptio, text)?;

    // uxrng.c has a platform-selected noise source. TigerOS gets its own branch
    // backed by the real ABI 1.12 GETRANDOM call rather than a /dev/urandom
    // assumption or a clock-only fallback.
    let uxrng = staged.join("pr/src/md/unix/uxrng.c");
    let text = std::fs::read_to_string(&uxrng)?;
    let text = replace_once(
        &text,
        "#elif (defined(LINUX) || defined(FREEBSD)",
        "#elif defined(TIGER)\n\n#include <sys/random.h>\n\nstatic size_t\nGetHighResClock(void *buf, size_t maxbytes)\n{\n    ssize_t n = getrandom(buf, maxbytes, 0);\n    return (n > 0) ? (size_t)n : 0;\n}\n\n#elif (defined(LINUX) || defined(FREEBSD)",
        "uxrng.c TIGER getrandom branch",
    )?;
    std::fs::write(&uxrng, text)?;
    Ok(())
}

const PATCH_REVISION: &str = "5";

fn stage(pristine: &Path) -> Result<PathBuf> {
    let staged = source_root();
    let marker = staged.join("pr/include/md/_tiger.h");
    let revision_file = staged.join(".tiger-patch-revision");
    let revision = std::fs::read_to_string(&revision_file).unwrap_or_default();
    if !marker.is_file() || revision.trim() != PATCH_REVISION {
        let _ = std::fs::remove_dir_all(&staged);
        copy_tree(pristine, &staged)?;
        apply_patches(&staged)?;
        std::fs::write(&revision_file, PATCH_REVISION)?;
    }
    // The TigerOS headers are ours and may change independently of the
    // extracted Mozilla tree: copy them on every build.
    std::fs::copy(port_dir().join("_tiger.cfg"), staged.join("pr/include/md/_tiger.cfg"))?;
    std::fs::copy(port_dir().join("_tiger.h"), staged.join("pr/include/md/_tiger.h"))?;
    // NSPR's makefiles generate these build-identification headers in the
    // object directory. The manual cross-build has no make step, so emit the
    // same small headers that the version modules include.
    let bld = "#define _PL_BUILD_DATE \"2026-11-11\"\n\
#define _PL_BUILD_NUMBER \"1\"\n\
#define _PL_BUILD_VERSION \"4.35\"\n\
#define _PR_BUILD_DATE \"2026-11-11\"\n\
#define _PR_BUILD_NUMBER \"1\"\n\
#define _PR_BUILD_VERSION \"4.35\"\n";
    std::fs::write(staged.join("lib/ds/_pl_bld.h"), bld)?;
    std::fs::write(staged.join("lib/libc/src/_pl_bld.h"), bld)?;
    std::fs::write(staged.join("pr/include/private/_pr_bld.h"), bld)?;
    // NSPR's configure step copies the selected md/*.cfg to prcpucfg.h; the
    // manual build has to generate the same public header itself.
    std::fs::copy(port_dir().join("_tiger.cfg"), staged.join("pr/include/prcpucfg.h"))?;
    Ok(staged)
}

/// The NSPR sources actually compiled: every module its own build uses for the
/// pthread implementation, plus the PL_ compatibility library and page-size
/// helper. The list mirrors NSPR 4.35's `pr/src/*/Makefile.in` and
/// `pr/src/md/unix/objs.mk`; it is not a hand-written subset of APIs.
const SOURCES: &[&str] = &[
    // pr/src/misc
    "pr/src/misc/pralarm.c",
    "pr/src/misc/pratom.c",
    "pr/src/misc/prcountr.c",
    "pr/src/misc/prdtoa.c",
    "pr/src/misc/prenv.c",
    "pr/src/misc/prerr.c",
    "pr/src/misc/prerror.c",
    "pr/src/misc/prerrortable.c",
    "pr/src/misc/prinit.c",
    "pr/src/misc/prinrval.c",
    "pr/src/misc/pripc.c",
    "pr/src/misc/prlog2.c",
    "pr/src/misc/prlong.c",
    "pr/src/misc/prnetdb.c",
    "pr/src/misc/praton.c",
    "pr/src/misc/prolock.c",
    "pr/src/misc/prrng.c",
    "pr/src/misc/prsystem.c",
    "pr/src/misc/prtime.c",
    "pr/src/misc/prthinfo.c",
    "pr/src/misc/prtpool.c",
    "pr/src/misc/prtrace.c",
    // Version module (normally built from the top-level pr/src directory).
    "pr/src/prvrsion.c",
    // NSPR's allocator and its zone/segment debugging backend.
    "pr/src/malloc/prmalloc.c",
    "pr/src/malloc/prmem.c",
    "pr/src/memory/prseg.c",
    // pr/src/io (pthread implementation: socket/file I/O is in ptio.c)
    "pr/src/io/prfdcach.c",
    "pr/src/io/prmwait.c",
    "pr/src/io/priometh.c",
    "pr/src/io/pripv6.c",
    "pr/src/io/prmapopt.c",
    "pr/src/io/prlayer.c",
    "pr/src/io/prlog.c",
    "pr/src/io/prmmap.c",
    "pr/src/io/prpolevt.c",
    "pr/src/io/prprf.c",
    "pr/src/io/prscanf.c",
    "pr/src/io/prstdio.c",
    // pr/src/linking
    "pr/src/linking/prlink.c",
    // pr/src/threads
    "pr/src/threads/prcmon.c",
    "pr/src/threads/prrwlock.c",
    "pr/src/threads/prtpd.c",
    // pr/src/pthreads
    "pr/src/pthreads/ptio.c",
    "pr/src/pthreads/ptsynch.c",
    "pr/src/pthreads/ptthread.c",
    "pr/src/pthreads/ptmisc.c",
    // pr/src/md (generic Unix platform + the tiny Linux MD glue that NSPR uses
    // for _MD_EarlyInit and _MD_CleanupBeforeExit)
    "pr/src/md/prosdep.c",
    "pr/src/md/unix/unix.c",
    "pr/src/md/unix/unix_errors.c",
    "pr/src/md/unix/uxproces.c",
    "pr/src/md/unix/uxrng.c",
    "pr/src/md/unix/uxshm.c",
    "pr/src/md/unix/uxwrap.c",
    "pr/src/md/unix/linux.c",
    // lib/ds and lib/libc: NSPR's PL_ arena/hash/string compatibility library
    "lib/ds/plarena.c",
    "lib/ds/plhash.c",
    "lib/ds/plvrsion.c",
    "lib/libc/src/base64.c",
    "lib/libc/src/plerror.c",
    "lib/libc/src/plgetopt.c",
    "lib/libc/src/plvrsion.c",
    "lib/libc/src/strcase.c",
    "lib/libc/src/strcat.c",
    "lib/libc/src/strchr.c",
    "lib/libc/src/strcmp.c",
    "lib/libc/src/strcpy.c",
    "lib/libc/src/strdup.c",
    "lib/libc/src/strlen.c",
    "lib/libc/src/strpbrk.c",
    "lib/libc/src/strstr.c",
    "lib/libc/src/strtok.c",
];

const DEFINES: &[&str] = &["XP_UNIX", "TIGER", "_PR_PTHREADS", "_NSPR_BUILD_", "_PR_POLL_AVAILABLE", "_PR_USE_POLL", "HAVE_SOCKLEN_T"];

/// Compiles NSPR into `build/c/ports/nspr/libnspr4.a` and returns the archive
/// with its staged include tree. Other Mozilla components (NSS) link this same
/// archive instead of rebuilding or imitating NSPR.
pub fn library(toolchain: &Toolchain) -> Result<(PathBuf, PathBuf)> {
    let pristine = fetch()?;
    let source = stage(&pristine)?;
    let out = cbuild::output_dir().join("ports/nspr");
    let objects = out.join("obj");
    std::fs::create_dir_all(&objects)?;
    let include_dirs =
        [source.join("pr/include"), source.join("pr/include/private"), source.join("lib/ds"), source.join("lib/libc/include")];
    let defines: Vec<String> = DEFINES.iter().map(|define| (*define).to_string()).collect();

    let mut members = Vec::new();
    for (index, relative) in SOURCES.iter().enumerate() {
        let input = source.join(relative);
        if !input.is_file() {
            return err(format!("NSPR source {relative} is missing from {}", source.display()));
        }
        let object = objects.join(format!("{index:03}-{}.o", relative.replace(['/', '.'], "_")));
        cbuild::compile(
            toolchain,
            &Compile { source: &input, object: &object, include_dirs: &include_dirs, defines: &defines, strict: false },
        )?;
        members.push(object);
    }
    let archive = out.join("libnspr4.a");
    let _ = std::fs::remove_file(&archive);
    let mut command = Command::new(toolchain.ar());
    command.arg("rcs").arg(&archive).args(&members);
    util::run(&mut command)?;
    println!("NSPR {VERSION}: {} objects -> {} ({} KiB)", members.len(), archive.display(), std::fs::metadata(&archive)?.len() / 1024);
    Ok((archive, source))
}

/// Compiles NSPR and links the two guest programs against it.
pub fn build(toolchain: &Toolchain, libc: &Libc) -> Result<Build> {
    let (archive, source) = library(toolchain)?;
    let test = build_program(toolchain, libc, &source, &archive, "nsprtest")?;
    let app = build_program(toolchain, libc, &source, &archive, "nsprmoz")?;
    Ok(Build { test, app })
}

pub struct Build {
    pub test: PathBuf,
    pub app: PathBuf,
}

/// Compiles one guest program in `userland/ports/nspr` and links it against the
/// NSPR archive. The stack bound matches the `// tiger-stack:` comment in the
/// sources; NSPR's poll and thread start-up paths are deeper than a plain C
/// program's.
fn build_program(toolchain: &Toolchain, libc: &Libc, source: &Path, archive: &Path, name: &str) -> Result<PathBuf> {
    let out = cbuild::output_dir().join("ports/nspr");
    let object = out.join(format!("{name}.o"));
    let include_dirs = [source.join("pr/include")];
    let defines: Vec<String> = vec!["XP_UNIX".to_string(), "TIGER".to_string()];
    cbuild::compile(
        toolchain,
        &Compile {
            source: &port_dir().join(format!("{name}.c")),
            object: &object,
            include_dirs: &include_dirs,
            defines: &defines,
            strict: false,
        },
    )?;
    cbuild::link(toolchain, libc, &LinkSpec { name, objects: &[object, archive.to_path_buf()], stack_kib: 384 })
}

pub struct Options {
    pub tcg: bool,
    pub memory_mib: u32,
}

fn read_log(path: &Path) -> String {
    std::fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

/// Waits until every needle is in the serial log. The guest runs the NSPR unit
/// test first and the integrated application as its child, so both summaries
/// are required before the run is judged.
fn wait_for_all(child: &mut std::process::Child, serial: &Path, needles: &[&str], timeout: Duration) -> Result<()> {
    let started = Instant::now();
    loop {
        let log = read_log(serial);
        if needles.iter().all(|needle| log.contains(needle)) {
            return Ok(());
        }
        if log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            return err("the kernel failed while the NSPR programs were running");
        }
        if let Some(status) = child.try_wait()? {
            return err(format!("QEMU exited ({status}) before {needles:?} appeared"));
        }
        if started.elapsed() > timeout {
            return err(format!("timed out waiting for {needles:?} after {:.0} s", started.elapsed().as_secs_f64()));
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// Serves the document both NSPR programs fetch. The body names the runtime so
/// a response produced by any other server cannot satisfy the check.
fn serve_http(stop: Arc<AtomicBool>, hits: Arc<AtomicUsize>) -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:8080").map_err(|e| format!("cannot bind the host HTTP server on 127.0.0.1:8080: {e}"))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    hits.fetch_add(1, Ordering::Relaxed);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut request = [0u8; 2048];
                    let _ = stream.read(&mut request);
                    let body = b"Mozilla NSPR on TigerOS\n";
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                    let _ = stream.flush();
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => break,
            }
        }
    });
    Ok(port)
}

/// Echoes UDP datagrams back to their sender. QEMU's user network maps the
/// guest's 10.0.2.2 to the host loopback, so this is a real round trip through
/// the guest's own UDP stack.
fn serve_udp_echo(stop: Arc<AtomicBool>) -> Result<std::net::UdpSocket> {
    let socket =
        std::net::UdpSocket::bind("127.0.0.1:8091").map_err(|e| format!("cannot bind the host UDP echo server on 127.0.0.1:8091: {e}"))?;
    socket.set_nonblocking(true)?;
    let echo = socket.try_clone()?;
    std::thread::spawn(move || {
        let mut buffer = [0u8; 2048];
        while !stop.load(Ordering::Relaxed) {
            match echo.recv_from(&mut buffer) {
                Ok((length, peer)) => {
                    let _ = echo.send_to(&buffer[..length], peer);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => break,
            }
        }
    });
    Ok(socket)
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let toolchain = Toolchain::find()?;
    let libc = cbuild::build_libc(&toolchain)?;
    let build = build(&toolchain, &libc)?;

    let stop = Arc::new(AtomicBool::new(false));
    let hits = Arc::new(AtomicUsize::new(0));
    let http_port = serve_http(stop.clone(), hits.clone())?;
    if http_port != 8080 {
        return err(format!("the host HTTP server bound port {http_port}, but the guest expects 8080"));
    }
    let udp = serve_udp_echo(stop.clone())?;
    let udp_port = udp.local_addr()?.port();
    println!("host fixtures: HTTP 127.0.0.1:8080, UDP echo 127.0.0.1:{udp_port} (guest sees both as 10.0.2.2)");

    // The integration program reads this file through NSPR's own file API, so
    // the fixture values travel through the guest's filesystem, not argv.
    let config = format!("host=10.0.2.2\nport=8080\nudp_port={udp_port}\nname=example.com\n");
    let resources = vec![("/usr/share/tiger/nspr-mozilla.conf".to_string(), config.into_bytes())];
    let programs = vec![("c-nsprtest".to_string(), build.test.clone()), ("c-nsprmoz".to_string(), build.app.clone())];
    let startup = vec!["c-nsprtest".to_string()];
    let image = crate::build_image_with_resources(false, &[], None, &programs, &startup, Some("tigeros-nspr.img"), &resources)?;

    let evidence = util::build_dir().join("nspr");
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    let _ = std::fs::remove_file(&data);
    crate::image::ensure_data_image_mib(&data, 128)?;
    let serial = evidence.join("serial.log");
    let _ = std::fs::remove_file(&serial);
    let qemu_config = qemu::Config {
        network: true,
        image,
        data_image: data,
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        absolute_pointer: true,
    };
    println!("booting TigerOS with NSPR {VERSION} and the integration program ({} MiB)...", opts.memory_mib);
    let mut child = qemu::command(&qemu_config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let outcome = wait_for_all(&mut child, &serial, &["nspr: DONE", "nsprmoz: DONE"], Duration::from_secs(900));
    std::thread::sleep(Duration::from_millis(250));
    let log = read_log(&serial);
    qmp.quit();
    let _ = child.wait();
    stop.store(true, Ordering::Relaxed);

    let mut report = String::new();
    for line in log.lines().filter(|line| line.contains("nspr: ") || line.contains("nsprmoz: ") || line.contains("c-nsprmoz status=")) {
        if let Some(at) = line.find("nspr") {
            let text = &line[at..];
            println!("  {text}");
            report.push_str(text);
            report.push('\n');
        }
    }
    let nspr_summary = log.lines().find(|line| line.contains("nspr: SUMMARY")).map(str::to_string);
    let app_summary = log.lines().find(|line| line.contains("nsprmoz: SUMMARY")).map(str::to_string);
    let passed = |summary: &Option<String>| summary.as_deref().is_some_and(|line| line.ends_with("fail=0"));
    let host_hits = hits.load(Ordering::Relaxed);
    report.push_str(&format!("host_http_hits={host_hits}\n"));
    let _ = std::fs::write(evidence.join("result.txt"), &report);

    if let Err(error) = outcome {
        return err(format!("{error}; serial log: {}", serial.display()));
    }
    if !passed(&nspr_summary) {
        return err(format!(
            "the guest NSPR test reported failures ({}); serial log: {}",
            nspr_summary.unwrap_or_else(|| "no summary line".into()),
            serial.display()
        ));
    }
    if !passed(&app_summary) {
        return err(format!(
            "the NSPR integration program reported failures ({}); serial log: {}",
            app_summary.unwrap_or_else(|| "no summary line".into()),
            serial.display()
        ));
    }
    if host_hits == 0 {
        return err("the guest NSPR programs never reached the host HTTP server");
    }
    println!("NSPR guest test: {}", nspr_summary.unwrap());
    println!("NSPR integration program: {}", app_summary.unwrap());
    println!("host server served {host_hits} request(s); evidence: {}", evidence.display());
    Ok(())
}
