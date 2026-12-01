//! `cargo xtask rust-native`: boot the native `target_os=stoatos` Rust std
//! acceptance program and report the guest's own results.
//!
//! The compiler and std build are driven separately because they use a private
//! patched sysroot; this command verifies the produced ELF, packages it as a
//! startup application, boots QEMU, and refuses to pass on a missing marker.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::qemu;
use crate::util::{self, Result, err};

pub struct Options {
    pub tcg: bool,
    pub memory_mib: u32,
    pub data_mib: u32,
}

const APP: &str = "rt-rust-native";

const STD_FILES: &[&str] = &[
    "std/build.rs",
    "std/src/os/mod.rs",
    "std/src/os/unix/mod.rs",
    // These files are created by the patch. The loop removes them before a
    // reapply; the real rust-src has no source for them.
    "std/src/os/stoatos/mod.rs",
    "std/src/os/stoatos/raw.rs",
    "std/src/os/stoatos/fs.rs",
    "std/src/sys/args/unix.rs",
    "std/src/sys/fs/unix.rs",
    "std/src/sys/paths/unix.rs",
    "std/src/sys/random/mod.rs",
    "std/src/sys/thread/unix.rs",
];

fn run_checked(mut command: Command, what: &str) -> Result<()> {
    let output = command.output().map_err(|e| format!("cannot start {what}: {e}"))?;
    if !output.status.success() {
        return err(format!("{what} failed:\n{}", String::from_utf8_lossy(&output.stderr)));
    }
    Ok(())
}

fn apply_reverse_checks(root: &Path, patch: &Path) -> bool {
    Command::new("git")
        .current_dir(root)
        .args(["apply", "--check", "--reverse", "-p1"])
        .arg(patch)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn apply_patch(root: &Path, patch: &Path) -> Result<()> {
    let check = Command::new("git")
        .current_dir(root)
        .args(["apply", "--check", "-p1"])
        .arg(patch)
        .output()
        .map_err(|e| format!("cannot start git apply: {e}"))?;
    if !check.status.success() {
        return err(format!(
            "patch no longer applies to the pinned source; refusing to build a mismatched std:\n{}",
            String::from_utf8_lossy(&check.stderr)
        ));
    }
    run_checked(
        {
            let mut command = Command::new("git");
            command.current_dir(root).args(["apply", "-p1"]).arg(patch);
            command
        },
        "git apply",
    )
}

fn copy_tree(source: &Path, destination: &Path) -> Result<()> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn find_libc_source() -> Result<PathBuf> {
    let cargo = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(".cargo")))
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".cargo")))
        .ok_or("cannot locate Cargo home; set CARGO_HOME")?;
    for registry in std::fs::read_dir(cargo.join("registry/src"))? {
        let registry = registry?.path();
        let candidate = registry.join("libc-0.2.189");
        if candidate.is_dir() {
            return Ok(candidate);
        }
    }
    err("libc 0.2.189 source is not installed; run cargo fetch for the pinned Rust build")
}

pub(crate) fn host_rustc() -> Result<PathBuf> {
    let version = Command::new("rustc").arg("--version").output()?;
    let version = String::from_utf8_lossy(&version.stdout);
    if !version.starts_with("rustc 1.99.1 ") {
        return err(format!("native Rust requires the pinned rustc 1.99.1, found {version:?}"));
    }
    let output = Command::new("rustc").arg("--print").arg("sysroot").output()?;
    if !output.status.success() {
        return err("rustc --print sysroot failed");
    }
    let sysroot = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    let compiler = sysroot.join("bin").join(if cfg!(windows) { "rustc.exe" } else { "rustc" });
    if !compiler.is_file() {
        return err(format!("real rustc missing at {}", compiler.display()));
    }
    Ok(sysroot)
}

pub(crate) fn prepare_native_sources() -> Result<(PathBuf, PathBuf, bool)> {
    let root = util::repo_root();
    let stage = util::build_dir().join("phase3b");
    let real_sysroot = host_rustc()?;
    let private_sysroot = stage.join("sysroot");
    let library = private_sysroot.join("lib/rustlib/src/rust/library");
    if !library.is_dir() {
        println!("native Rust: copying the pinned sysroot and rust-src once...");
        copy_tree(&real_sysroot, &private_sysroot)?;
    }
    let real_library = real_sysroot.join("lib/rustlib/src/rust/library");
    let std_patch = root.join("userland/rust/patches/rust-std-stoatos.patch");
    let mut sources_changed = false;
    if !apply_reverse_checks(&library, &std_patch) {
        for file in STD_FILES {
            let source = real_library.join(file);
            let target = library.join(file);
            if source.is_file() {
                std::fs::create_dir_all(target.parent().unwrap())?;
                std::fs::copy(&source, &target)?;
            } else {
                let _ = std::fs::remove_file(&target);
            }
        }
        apply_patch(&library, &std_patch)?;
        sources_changed = true;
    }

    let libc = stage.join("libc-stoatos");
    let libc_patch = root.join("userland/rust/patches/libc-stoatos.patch");
    if !apply_reverse_checks(&libc, &libc_patch) {
        let source = find_libc_source()?;
        if libc.exists() {
            std::fs::remove_dir_all(&libc)?;
        }
        copy_tree(&source, &libc)?;
        apply_patch(&libc, &libc_patch)?;
        sources_changed = true;
    }
    Ok((private_sysroot, libc, sources_changed))
}

fn build_native_elf() -> Result<PathBuf> {
    let root = util::repo_root();
    let stage = util::build_dir().join("phase3b");
    let (private_sysroot, libc_source, sources_changed) = prepare_native_sources()?;
    let target_dir = stage.join("target");
    // A std build script or PAL change must not reuse rlibs compiled from the
    // previous patch set. Cargo does not fingerprint rust-src changes reliably
    // enough for this private sysroot, so invalidate only when a patch had to
    // be applied.
    if sources_changed && target_dir.exists() {
        std::fs::remove_dir_all(&target_dir)?;
    }
    let real_sysroot = host_rustc()?;
    let real_rustc = real_sysroot.join("bin").join(if cfg!(windows) { "rustc.exe" } else { "rustc" });
    // Rebuild the host wrapper in a fresh directory. A stale executable must
    // not survive a source change or an interrupted build.
    let wrapper_dir = stage.join("rust-wrapper-native");
    match std::fs::remove_dir_all(&wrapper_dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return err(format!("cannot clear native Rust wrapper {}: {error}", wrapper_dir.display())),
    }
    std::fs::create_dir_all(&wrapper_dir)?;
    let wrapper = wrapper_dir.join(if cfg!(windows) { "rustc-sysroot.exe" } else { "rustc-sysroot" });
    let wrapper_source = root.join("userland/rust/rustc-sysroot.rs");
    println!("native Rust: building the sysroot compiler wrapper...");
    let mut command = Command::new(&real_rustc);
    command.args(["-O", "--edition=2021"]).arg(&wrapper_source).arg("-o").arg(&wrapper);
    run_checked(command, "host rustc wrapper build")?;

    let toolchain = crate::cbuild::Toolchain::find()?;
    let libc = crate::cbuild::build_libc(&toolchain)?;
    let cxx = libc.cxx.clone().ok_or("native Rust needs libcxx.a; run cargo xtask fetch-libcxx and cbuild")?;
    let objects = stage.join("native-objects");
    std::fs::create_dir_all(&objects)?;
    let shim = objects.join("linux_shim.o");
    crate::cbuild::compile(
        &toolchain,
        &crate::cbuild::Compile {
            source: &root.join("userland/rust/linux_shim.c"),
            object: &shim,
            include_dirs: &[],
            defines: &[],
            strict: false,
        },
    )?;
    let ffi = objects.join("rustffi.o");
    crate::cbuild::compile(
        &toolchain,
        &crate::cbuild::Compile {
            source: &root.join("userland/rust/rustffi.c"),
            object: &ffi,
            include_dirs: &[],
            defines: &[],
            strict: false,
        },
    )?;
    let ffi_cxx = objects.join("rustffi_cxx.o");
    crate::cbuild::compile(
        &toolchain,
        &crate::cbuild::Compile {
            source: &root.join("userland/rust/rustffi.cpp"),
            object: &ffi_cxx,
            include_dirs: &[],
            defines: &[],
            strict: false,
        },
    )?;

    let stubs = objects.join("stublibs");
    std::fs::create_dir_all(&stubs)?;
    for name in ["gcc_s", "util", "rt", "pthread", "m", "dl", "c"] {
        let archive = stubs.join(format!("lib{name}.a"));
        if !archive.is_file() {
            let mut command = Command::new(toolchain.ar());
            command.arg("rcs").arg(&archive);
            run_checked(command, "archive stub creation")?;
        }
    }

    let target = root.join("userland/rust/x86_64-unknown-stoatos-native.json");
    let mut clean = Command::new("cargo");
    clean
        .args(["clean", "--manifest-path"])
        .arg(root.join("userland/rust/rt-rust-native/Cargo.toml"))
        .arg("--target-dir")
        .arg(&target_dir)
        .args(["-p", "rt-rust-native"]);
    let _ = clean.status();
    let mut rustflags = format!("-L native={}", stubs.display());
    for arg in [libc.crt0, shim, cxx, libc.archive, ffi, ffi_cxx] {
        rustflags.push_str(&format!(" -C link-arg={}", arg.display()));
    }
    let mut command = Command::new("cargo");
    command
        .current_dir(root.join("userland/rust/rt-rust-native"))
        .env("RUSTC", &wrapper)
        .env("STOAT_REAL_RUSTC", &real_rustc)
        .env("STOAT_SYSROOT", &private_sysroot)
        .env("RUSTC_BOOTSTRAP", "1")
        .env("RUSTFLAGS", rustflags)
        .args(["build", "--release", "-Z", "build-std=std,panic_abort", "-Zjson-target-spec"])
        .arg("--config")
        .arg(format!("patch.crates-io.libc.path=\"{}\"", libc_source.display().to_string().replace('\\', "/")))
        .args(["--target", &target.to_string_lossy(), "--target-dir", &target_dir.to_string_lossy()]);
    let output = command.output().map_err(|e| format!("cannot start cargo: {e}"))?;
    if !output.status.success() {
        return err(format!("native Rust std build failed:\n{}", String::from_utf8_lossy(&output.stderr)));
    }
    let elf = target_dir.join("x86_64-unknown-stoatos-native/release/rt-rust-native");
    if !elf.is_file() {
        return err(format!("native Rust build did not produce {}", elf.display()));
    }
    Ok(elf)
}

fn start_echo_server(stop: Arc<AtomicBool>, hits: Arc<AtomicUsize>) -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("cannot bind native Rust TCP fixture: {e}"))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    hits.fetch_add(1, Ordering::Relaxed);
                    let _ = stream.read_exact(&mut [0u8; 4]);
                    let _ = stream.write_all(b"pong");
                    let _ = stream.flush();
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => break,
            }
        }
    });
    Ok(port)
}

fn wait_for_boot(child: &mut std::process::Child, serial: &Path, marker: &str, timeout: Duration) -> Result<()> {
    let started = Instant::now();
    loop {
        let log = std::fs::read(serial).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        if log.contains(marker) {
            return Ok(());
        }
        if log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            return err("kernel exception or panic during native Rust run");
        }
        if let Some(status) = child.try_wait()? {
            return err(format!("QEMU exited before {marker}: {status}"));
        }
        if started.elapsed() > timeout {
            return err(format!("timed out waiting for {marker}"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn elf_path() -> PathBuf {
    util::build_dir().join("phase3b/target/x86_64-unknown-stoatos-native/release/rt-rust-native")
}

pub fn run(opts: &Options) -> Result<()> {
    // This fixture adds the 299 KiB native Rust std acceptance binary and is
    // booted at 1 GiB. The 128 MiB product module budget is measured by
    // `bootlimit`; without this declaration the gate refuses its own image.
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let elf = if std::env::var_os("STOATOS_RUST_NATIVE_SKIP_BUILD").is_some() { elf_path() } else { build_native_elf()? };
    if !elf.is_file() {
        return err(format!("native Rust ELF missing: {}; run the Phase 3B native std build first", elf.display()));
    }
    let bytes = std::fs::read(&elf)?;
    if bytes.get(0..4) != Some(b"\x7fELF") || bytes.get(4) != Some(&2) || bytes.get(5) != Some(&1) {
        return err("native Rust artifact is not a 64-bit little-endian ELF");
    }
    let magic = &bytes[..16];
    if magic[7] != 0 {
        return err("native Rust artifact does not use the StoatOS System V OS/ABI byte");
    }

    let evidence = util::build_dir().join("rust-native");
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    // This disk belongs to the test: boot 1 writes, boot 2 must read the same
    // bytes after the VM was stopped without an orderly guest shutdown.
    let _ = std::fs::remove_file(&data);
    crate::image::ensure_data_image_mib(&data, opts.data_mib)?;

    let stop = Arc::new(AtomicBool::new(false));
    let hits = Arc::new(AtomicUsize::new(0));
    let port = start_echo_server(stop.clone(), hits.clone())?;
    println!("native Rust TCP fixture: 127.0.0.1:{port} (guest uses 10.0.2.2:{port})");
    let image = crate::build_image_with_resources(
        false,
        &[],
        None,
        &[(APP.to_string(), elf.clone())],
        &[APP.to_string()],
        Some("stoatos-rust-native.img"),
        &[("/etc/rt-net-port".to_string(), port.to_string().into_bytes())],
    )?;

    let first_serial = evidence.join("boot1-serial.log");
    let second_serial = evidence.join("boot2-serial.log");
    let _ = std::fs::remove_file(&first_serial);
    let _ = std::fs::remove_file(&second_serial);

    println!("native Rust boot 1: write and runtime checks...");
    let mut outcome = Ok(());
    {
        let mut child = boot(&image, &data, &first_serial, opts)?;
        let mut qmp = qemu::Qmp::from_child(&mut child)?;
        if let Err(error) = wait_for_boot(&mut child, &first_serial, "rt: rt-rust done failures=0", Duration::from_secs(180)) {
            outcome = Err(error);
        }
        std::thread::sleep(Duration::from_millis(300));
        qmp.quit();
        let _ = child.wait();
    }
    let first_log = std::fs::read(&first_serial).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    if outcome.is_ok() {
        for marker in [
            "rt: target_os=stoatos=true",
            "rt: PASS rust-environment",
            "rt: PASS rust-runtime-randomness",
            "rt: PASS rust-monotonic-clock",
            "rt: PASS rust-realtime-clock",
            "rt: PASS rust-four-threads-mutex",
            "rt: PASS rust-thread-local-storage",
            "rt: PASS rust-abi-stat.size",
            "rt: PASS rust-abi-stat.st_size",
            "rt: PASS rust-abi-stat.st_atim",
            "rt: PASS rust-abi-dirent.size",
            "rt: PASS rust-abi-dirent.d_name",
            "rt: PASS rust-abi-pthread_mutex_t.size",
            "rt: PASS rust-abi-pthread_cond_t.size",
            "rt: PASS rust-abi-sigaction.size",
            "rt: PASS rust-abi-msghdr.size",
            "rt: PASS rust-abi-sockaddr_in.size",
            "rt: PASS rust-abi-timespec.size",
            "rt: PASS rust-abi-iovec.size",
            "rt: PASS rust-abi-pthread_t.size",
            "rt: PASS rust-abi-sigset_t.size",
            "rt: PASS rust-abi-sockaddr.size",
            "rt: PASS rust-filesystem-write-read",
            "rt: PASS rust-filesystem-metadata",
            "rt: PASS rust-filesystem-directories-seek",
            "rt: PASS rust-c-ffi",
            "rt: PASS rust-cxx-ffi-roundtrip",
            "rt: PASS rust-process-spawn-wait",
            "rt: PASS rust-tcp-send-receive",
            "rt: PASS rust-tcp-connect-error",
            "rt: PASS rust-runtime-stress",
            "rt: PASS rust-std-exit",
            "rt: rt-rust done failures=0",
        ] {
            if !first_log.contains(marker) {
                outcome = Err(format!("boot 1 missing guest marker: {marker}").into());
            }
        }
    }

    println!("native Rust TCP fixture accepted {} connection(s)", hits.load(Ordering::Relaxed));
    println!("native Rust boot 2: verify persistence after hard stop...");
    if outcome.is_ok() {
        let mut child = boot(&image, &data, &second_serial, opts)?;
        let mut qmp = qemu::Qmp::from_child(&mut child)?;
        if let Err(error) = wait_for_boot(&mut child, &second_serial, "rt: rt-rust done failures=0", Duration::from_secs(180)) {
            outcome = Err(error);
        }
        std::thread::sleep(Duration::from_millis(300));
        qmp.quit();
        let _ = child.wait();
    }
    stop.store(true, Ordering::Relaxed);
    let second_log = std::fs::read(&second_serial).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    if outcome.is_ok() {
        for marker in [
            "rt: PASS rust-persistence-after-reboot",
            "rt: PASS rust-filesystem-metadata",
            "rt: rt-rust done failures=0",
            " rt-rust-native status=0 ",
        ] {
            if !second_log.contains(marker) {
                outcome = Err(format!("boot 2 missing guest marker: {marker}").into());
            }
        }
    }
    for log in [&first_log, &second_log] {
        if log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            outcome = Err("kernel exception or panic during native Rust run".into());
        }
    }

    let passed = outcome.is_ok();
    let report = format!(
        "StoatOS native Rust std: {}\nelf={}\nboot1={}\nboot2={}\ntcp_port={}\n",
        if passed { "PASS" } else { "FAIL" },
        elf.display(),
        first_serial.display(),
        second_serial.display(),
        port
    );
    std::fs::write(evidence.join("result.txt"), &report)?;
    println!("{report}");
    if let Err(error) = outcome {
        for line in first_log.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev() {
            println!("{line}");
        }
        return err(format!("native Rust guest verification failed: {error}"));
    }
    println!("native Rust guest evidence: {}", evidence.display());
    Ok(())
}

fn boot(image: &Path, data: &Path, serial: &Path, opts: &Options) -> Result<std::process::Child> {
    let config = qemu::Config {
        network: true,
        image: image.to_path_buf(),
        data_image: data.to_path_buf(),
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.to_path_buf()),
        qmp_stdio: true,
        absolute_pointer: true,
    };
    qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}").into())
}
