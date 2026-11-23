//! `cargo xtask xpcom-string`: build the genuine Mozilla XPCOM string layer
//! (`xpcom/string`, `xpcom/ds/nsTArray.cpp`, `xpcom/base/nsCRTGlue.cpp`), the
//! real Rust `nsstring` bridge, and the Mozilla units they reference from the
//! pinned Gecko tree, then execute the acceptance program in TigerOS.
//!
//! This is a component slice, not libxul: no XPCOM component manager, no
//! nsDebugImpl and no Gecko runtime is claimed. Every C++ and Rust source in
//! the build comes from the pinned Mozilla revision; the only platform file is
//! `userland/ports/xpcomstring/oom_abort.cpp`, which supplies the documented
//! `NS_ABORT_OOM` crash contract because nsDebugImpl is not part of the slice.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::cbuild;
use crate::mozilla_native::{MOZILLA_REVISION, NATIVE_TARGET, revision, run_logged};
use crate::qemu;
use crate::rust_native;
use crate::util::{self, Result, err};

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
    pub data_mib: u32,
}

/// The number the guest must report. A deleted or skipped case fails the gate
/// even if every remaining line says PASS.
const EXPECTED_CHECKS: usize = 21;

/// `UNIFIED_SOURCES` of `xpcom/string/moz.build`; `RustStringAPI.cpp` is the
/// C++ half of the Rust bridge and is referenced by the linked crate.
const XPCOM_STRING_SOURCES: &[&str] = &[
    "nsASCIIMask.cpp",
    "nsReadableUtils.cpp",
    "nsTDependentString.cpp",
    "nsTDependentSubstring.cpp",
    "nsTextFormatter.cpp",
    "nsTLiteralString.cpp",
    "nsTPromiseFlatString.cpp",
    "nsTString.cpp",
    "nsTStringComparator.cpp",
    "nsTStringRepr.cpp",
    "nsTSubstring.cpp",
    "nsTSubstringTuple.cpp",
    "RustStringAPI.cpp",
];

/// The mfbt unit the string layer references. The rest of mfbt's
/// `UNIFIED_SOURCES` (SHA-1, JSON, random, ...) is unrelated to this slice and
/// compiling it would only add dead objects.
const MFBT_SOURCES: &[&str] = &["Assertions.cpp"];

/// The double-conversion units `mozilla::Printf` uses for floating-point
/// formatting. The string-to-double parsers are not referenced.
const DOUBLE_CONVERSION_SOURCES: &[&str] = &[
    "bignum-dtoa.cc",
    "bignum.cc",
    "cached-powers.cc",
    "double-to-string.cc",
    "fast-dtoa.cc",
    "fixed-dtoa.cc",
];

/// `memory/mozalloc/moz.build` (`MOZ_MEMORY` is off: no jemalloc, matching the
/// SpiderMonkey configure used for this tree).
const MOZALLOC_SOURCES: &[&str] = &["mozalloc.cpp", "mozalloc_abort.cpp", "mozalloc_oom.cpp"];

/// The one mozglue unit the slice references: `mozilla::Printf`'s
/// `PrintfTarget` implementation, which `mozilla/Sprintf.h` (included by the
/// formatter) is built on.
const MOZGLUE_SOURCES: &[&str] = &["Printf.cpp"];

fn stage_dir() -> PathBuf {
    util::build_dir().join("xpcom-string")
}

/// `git show` of a pinned blob. The gecko-dev checkout is sparse; a few headers
/// that the string slice includes live outside the checked-out directories.
fn pinned_blob(gecko: &Path, path: &str) -> Result<Vec<u8>> {
    let output = Command::new("git")
        .args(["-C", &gecko.to_string_lossy(), "show", &format!("HEAD:{path}")])
        .output()
        .map_err(|e| format!("cannot run git show for {path}: {e}"))?;
    if !output.status.success() {
        return err(format!("{} is missing from the checkout and from the pinned revision", path));
    }
    Ok(output.stdout)
}

/// Mozilla's build scripts need `ply`, which the gecko-dev build virtualenv
/// provides. There is no vendored copy in this repository.
fn moz_python() -> Result<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).ok_or("cannot locate the home directory")?;
    let srcdirs = PathBuf::from(home).join(".mozbuild").join("srcdirs");
    if let Ok(entries) = std::fs::read_dir(&srcdirs) {
        for entry in entries.flatten() {
            for candidate in ["Scripts/python.exe", "bin/python3", "bin/python"] {
                let path = entry.path().join("_virtualenvs").join("build").join(candidate);
                if path.is_file() {
                    return Ok(path);
                }
            }
        }
    }
    err(format!(
        "cannot find Mozilla's build virtualenv under {}; run `cargo xtask firefox-target` (or the documented configure) first",
        srcdirs.display()
    ))
}

fn llvm_tool(name: &str) -> Result<PathBuf> {
    let candidates = [
        util::build_dir().join("llvm-build/bin").join(format!("{name}.exe")),
        util::build_dir().join("llvm-build/bin").join(name),
        PathBuf::from(format!("C:/Program Files/LLVM/bin/{name}.exe")),
        PathBuf::from(format!("/usr/bin/{name}")),
    ];
    for path in candidates {
        if path.is_file() {
            return Ok(path);
        }
    }
    util::which(name).ok_or_else(|| format!("cannot find {name}; install LLVM").into())
}

struct Compiler {
    cxx: PathBuf,
    includes: Vec<PathBuf>,
    stage: PathBuf,
}

impl Compiler {
    fn compile(&self, source: &Path, object: &Path, defines: &[&str], log_name: &str) -> Result<()> {
        let mut command = Command::new(&self.cxx);
        // Mozilla's build has its own warning configuration; this slice is not
        // a Mozilla build, so diagnostics are not part of the gate.
        command.args(["-std=gnu++20", "-O1", "-w", "-fPIC"]).args(["-fno-exceptions", "-fno-rtti"]);
        for define in defines {
            command.arg(format!("-D{define}"));
        }
        for include in &self.includes {
            command.arg("-I").arg(include);
        }
        command.arg("-c").arg(source).arg("-o").arg(object);
        let log = self.stage.join("logs").join(format!("{log_name}.log"));
        run_logged(command, &log, &format!("compile {}", source.display()))
    }
}

fn ensure_headers(gecko: &Path, include: &Path, python: &Path, stage: &Path) -> Result<()> {
    std::fs::create_dir_all(include)?;
    let error_list = include.join("ErrorList.h");
    let script = "import sys, ErrorList; ErrorList.error_list_h(open(sys.argv[1], 'w'))";
    let mut command = Command::new(python);
    command.current_dir(gecko.join("xpcom/base")).args(["-c", script]).arg(&error_list);
    run_logged(command, &stage.join("logs/error-list.log"), "ErrorList.h generation")?;

    let root = util::repo_root();
    let mut command = Command::new(python);
    command
        .arg(root.join("toolchain/mozilla/gen_xpidl_header.py"))
        .args(["--srcdir", &gecko.to_string_lossy()])
        .args(["--outdir", &include.to_string_lossy()]);
    command.arg("-I").arg(gecko.join("xpcom/base")).arg("-I").arg(gecko.join("xpcom/io"));
    for idl in ["xpcom/base/nsISupports.idl", "xpcom/base/nsrootidl.idl", "xpcom/io/nsIInputStream.idl", "xpcom/io/nsIOutputStream.idl"] {
        command.arg(gecko.join(idl));
    }
    run_logged(command, &stage.join("logs/xpidl.log"), "XPIDL header generation")?;

    // Mozilla's export step maps these headers into `dist/include/mozilla`;
    // the JS configure does not produce them, so copy the pinned files. A few
    // headers live outside the sparse checkout and come from the pinned blob.
    let exports: [(&str, &str); 3] = [
        ("xpcom/base/Logging.h", "mozilla/Logging.h"),
        ("xpcom/threads/StaticString.h", "mozilla/StaticString.h"),
        ("xpcom/ds/ArrayIterator.h", "mozilla/ArrayIterator.h"),
    ];
    for (source, destination) in exports {
        let target = include.join(destination);
        std::fs::create_dir_all(target.parent().expect("header directory"))?;
        std::fs::copy(gecko.join(source), &target)?;
    }
    let remove_paren = include.join("mozilla/dom/quota/RemoveParen.h");
    std::fs::create_dir_all(remove_paren.parent().expect("header directory"))?;
    std::fs::write(&remove_paren, pinned_blob(gecko, "dom/quota/RemoveParen.h")?)?;
    let region = include.join("nsRegionFwd.h");
    std::fs::write(&region, pinned_blob(gecko, "gfx/src/nsRegionFwd.h")?)?;
    Ok(())
}

fn build_rust_nsstring(gecko: &Path, stage: &Path, target: &Path, cxx: &Path, cc: &Path) -> Result<PathBuf> {
    let (sysroot, libc_source, _) = rust_native::prepare_native_sources()?;
    let wrapper = stage.join(if cfg!(windows) { "rustc-sysroot.exe" } else { "rustc-sysroot" });
    if !wrapper.is_file() {
        let root = util::repo_root();
        let mut command = Command::new("rustc");
        command.args(["-O", "--edition=2021"]).arg(root.join("userland/rust/rustc-sysroot.rs")).arg("-o").arg(&wrapper);
        run_logged(command, &stage.join("logs/rust-wrapper.log"), "native Rust compiler wrapper")?;
    }
    let real_sysroot = rust_native::host_rustc()?;
    let real_rustc = real_sysroot.join("bin").join(if cfg!(windows) { "rustc.exe" } else { "rustc" });

    let project = stage.join("rust");
    std::fs::create_dir_all(project.join("src"))?;
    let path = |value: &Path| value.to_string_lossy().replace('\\', "/");
    let manifest = format!(
        "[package]\nname = \"tiger-nsstring\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"staticlib\"]\n\n[dependencies]\nnsstring = {{ path = \"{}\" }}\n\n[patch.crates-io]\nbitflags = {{ path = \"{}\" }}\nencoding_rs = {{ path = \"{}\" }}\n\n[workspace]\n",
        path(&gecko.join("xpcom/rust/nsstring")),
        path(&gecko.join("third_party/rust/bitflags")),
        path(&gecko.join("third_party/rust/encoding_rs"))
    );
    // Mozilla builds `nsstring` as an rlib. Cargo needs a staticlib target to
    // emit an archive for the C++ link; this wrapper is that target, and the
    // C++ `nsReadableUtils.h` entry points resolve against the real crate.
    std::fs::write(project.join("Cargo.toml"), manifest)?;
    std::fs::write(project.join("src/lib.rs"), "pub use nsstring::nsAString;\n")?;

    let target_dir = stage.join("rust-target");
    let libc_arg = format!("patch.crates-io.libc.path=\"{}\"", path(&libc_source));
    let mut command = Command::new("cargo");
    command
        .current_dir(&project)
        .env("RUSTC", &wrapper)
        .env("TIGER_REAL_RUSTC", &real_rustc)
        .env("TIGER_SYSROOT", &sysroot)
        .env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_TARGET_DIR", &target_dir)
        .env("CC", cc)
        .env("CXX", cxx)
        .env("AR", llvm_tool("llvm-ar")?)
        .args(["build", "--release", "--offline"])
        .args(["-Z", "build-std=std,panic_abort", "-Z", "json-target-spec"])
        .args(["--target", &target.to_string_lossy()])
        .args(["--config", &libc_arg]);
    run_logged(command, &stage.join("logs/nsstring.log"), "native nsstring build")?;
    let archive = target_dir.join("x86_64-unknown-tigeros-native/release/libtiger_nsstring.a");
    if !archive.is_file() {
        return err(format!("the native nsstring build produced no {}", archive.display()));
    }
    Ok(archive)
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let root = util::repo_root();
    let gecko = root.join("build/ext/gecko-dev");
    let stage = stage_dir();
    // Evidence must describe this run, not a previous source list.
    let logs = stage.join("logs");
    let _ = std::fs::remove_dir_all(&logs);
    std::fs::create_dir_all(&logs)?;

    println!("gate 1/5: pinned Mozilla source and configured headers");
    let actual = revision(&gecko)?;
    if actual != MOZILLA_REVISION {
        return err(format!("Mozilla is at {actual}, expected pinned {MOZILLA_REVISION}"));
    }
    let dist_include = root.join("build/ext/gecko-build/dist/include");
    if !dist_include.join("mozilla/Assertions.h").is_file() {
        return err(
            "the Mozilla object directory has no exported headers; run the documented js/src configure (build/gecko-configure.sh) first",
        );
    }
    let python = moz_python()?;
    let include = stage.join("include");
    ensure_headers(&gecko, &include, &python, &stage)?;
    println!("Mozilla revision: {actual}");

    println!("gate 2/5: C/C++ toolchain and runtime");
    let toolchain = cbuild::Toolchain::find()?;
    println!("C toolchain: {}", toolchain.describe());
    let libc = cbuild::build_libc(&toolchain)?;
    let cxx = libc.cxx.clone().ok_or("the pinned libc++ sources are missing; run `cargo xtask fetch-libcxx`")?;
    let cxx_wrapper = util::build_dir().join(if cfg!(windows) { "tigeros-cxx.bat" } else { "tigeros-cxx" });
    let cc_wrapper = util::build_dir().join(if cfg!(windows) { "tigeros-cc.bat" } else { "tigeros-cc" });
    if !cxx_wrapper.is_file() || !cc_wrapper.is_file() {
        return err("the TigerOS C/C++ compiler wrappers are missing; run `cargo xtask cbuild`");
    }
    let nspr = util::build_dir().join("c/ports/nspr/libnspr4.a");
    if !nspr.is_file() {
        return err("the guest NSPR archive is missing; run `cargo xtask nspr` once to build it");
    }

    let compiler = Compiler {
        cxx: cxx_wrapper.clone(),
        includes: vec![
            include.clone(),
            dist_include.clone(),
            gecko.join("xpcom/string"),
            gecko.join("xpcom/base"),
            gecko.join("xpcom/build"),
            gecko.join("xpcom/ds"),
            gecko.join("gfx/src"),
            gecko.join("mfbt"),
            root.join("build/ext/nspr-4.35/nspr/pr/include"),
            root.join("build/ext/nspr-4.35/nspr/lib/libc/include"),
            root.join("build/ext/nspr-4.35/tiger-src/pr/include"),
        ],
        stage: stage.clone(),
    };
    let objects = stage.join("obj");
    let _ = std::fs::remove_dir_all(&objects);
    std::fs::create_dir_all(&objects)?;
    let defines = ["MOZILLA_CLIENT", "MOZILLA_INTERNAL_API", "XP_UNIX=1", "HAVE_64BIT_BUILD=1", "NDEBUG=1"];
    let mut built: Vec<PathBuf> = Vec::new();

    println!("gate 3/5: compile the genuine XPCOM string layer and its dependencies");
    for name in XPCOM_STRING_SOURCES {
        let object = objects.join(format!("xpcom-{}", name.replace(".cpp", ".o")));
        compiler.compile(&gecko.join("xpcom/string").join(name), &object, &defines, &format!("xpcom-{name}"))?;
        built.push(object);
    }
    for (source, name) in [(gecko.join("xpcom/ds/nsTArray.cpp"), "ns-array"), (gecko.join("xpcom/base/nsCRTGlue.cpp"), "ns-crt-glue")] {
        let object = objects.join(format!("{name}.o"));
        compiler.compile(&source, &object, &defines, name)?;
        built.push(object);
    }
    for name in MFBT_SOURCES {
        let object = objects.join(format!("mfbt-{}", name.replace(".cpp", ".o")));
        compiler.compile(&gecko.join("mfbt").join(name), &object, &defines, &format!("mfbt-{name}"))?;
        built.push(object);
    }
    let mut conversion_defines = defines.to_vec();
    conversion_defines.push("MOZ_DOUBLE_CONVERSION_IN_MFBT");
    for name in DOUBLE_CONVERSION_SOURCES {
        let object = objects.join(format!("dc-{}", name.replace(".cc", ".o")));
        compiler.compile(
            &gecko.join("mfbt/double-conversion/double-conversion").join(name),
            &object,
            &conversion_defines,
            &format!("dc-{name}"),
        )?;
        built.push(object);
    }
    for name in MOZALLOC_SOURCES {
        let object = objects.join(format!("mozalloc-{}", name.replace(".cpp", ".o")));
        compiler.compile(&gecko.join("memory/mozalloc").join(name), &object, &defines, &format!("mozalloc-{name}"))?;
        built.push(object);
    }
    for name in MOZGLUE_SOURCES {
        let object = objects.join(format!("mozglue-{}", name.replace(".cpp", ".o")));
        compiler.compile(&gecko.join("mozglue/misc").join(name), &object, &defines, &format!("mozglue-{name}"))?;
        built.push(object);
    }
    let test_source = root.join("userland/ports/xpcomstring/string_test.cpp");
    let test_object = objects.join("string-test.o");
    compiler.compile(&test_source, &test_object, &defines, "string-test")?;
    built.push(test_object);
    let oom_object = objects.join("oom-abort.o");
    compiler.compile(&root.join("userland/ports/xpcomstring/oom_abort.cpp"), &oom_object, &defines, "oom-abort")?;
    built.push(oom_object);

    println!("gate 4/5: build the Rust nsstring bridge and link");
    let rust_archive = build_rust_nsstring(&gecko, &stage, &root.join(NATIVE_TARGET), &cxx_wrapper, &cc_wrapper)?;
    println!("Rust nsstring archive: {} ({} bytes)", rust_archive.display(), std::fs::metadata(&rust_archive)?.len());
    let elf = stage.join("xpcom-string-test.elf");
    let _ = std::fs::remove_file(&elf);
    let mut link = Command::new(llvm_tool("ld.lld")?);
    link.args(["--image-base=0x400000", "-e", "_start"])
        .args(["-z", "max-page-size=4096", "-z", "separate-code", "-z", "norelro"])
        .args(["--no-dynamic-linker", "--build-id=none", "--gc-sections", "-static", "--eh-frame-hdr"])
        .args(["-z", "stack-size=262144"])
        .arg("-o")
        .arg(&elf)
        .arg(&libc.crt0)
        .args(&built)
        .arg(&rust_archive)
        .arg(&nspr)
        .arg(&cxx)
        .arg(&libc.archive);
    run_logged(link, &stage.join("logs/link.log"), "XPCOM string link")?;
    cbuild::verify_executable(&elf)?;
    println!("test ELF: {} ({} bytes)", elf.display(), std::fs::metadata(&elf)?.len());

    println!("gate 5/5: boot TigerOS and execute the XPCOM string suite");
    let extra_apps = vec![("xpcom-string-test".to_string(), elf)];
    let startup = vec!["xpcom-string-test".to_string()];
    crate::LARGE_PAYLOAD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    let image = crate::build_image_with_resources(opts.release, &[], None, &extra_apps, &startup, Some("tigeros-xpcom.img"), &[])?;
    let data = stage.join("data.img");
    let _ = std::fs::remove_file(&data);
    crate::image::ensure_data_image_mib(&data, opts.data_mib)?;
    let serial = stage.join("serial.log");
    let _ = std::fs::remove_file(&serial);
    println!("booting the guest ({} MiB, {})...", opts.memory_mib, if opts.tcg { "TCG" } else { "auto accelerator" });
    let config = qemu::Config {
        network: false,
        image,
        data_image: data,
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        absolute_pointer: true,
    };
    let mut child = qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let finished = wait_for(&mut child, &serial, "XPCOM-DONE", Duration::from_secs(900));
    std::thread::sleep(Duration::from_millis(300));
    let log = std::fs::read(&serial).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
    qmp.quit();
    let _ = child.wait();

    let mut passed = 0usize;
    let mut failures = 0usize;
    for line in log.lines().filter(|line| line.contains("XPCOM-")) {
        if let Some(rest) = line.find("XPCOM-PASS ").map(|at| line[at + 11..].trim_end()) {
            println!("  [PASS] {rest}");
            passed += 1;
        } else if let Some(rest) = line.find("XPCOM-FAIL ").map(|at| line[at + 11..].trim_end()) {
            println!("  [FAIL] {rest}");
            failures += 1;
        }
    }
    let summary = done_totals(&log);
    let totals_match = summary == Some((passed, failures));
    let done = summary.is_some();
    let no_kernel_fault = !log.contains("KERNEL EXCEPTION") && !log.contains("KERNEL PANIC");
    println!("XPCOM string checks: {passed} passed, {failures} failed, done={done}, totals_match={totals_match}");
    let result = finished.is_ok() && totals_match && failures == 0 && no_kernel_fault && passed == EXPECTED_CHECKS;
    let verdict = format!(
        "TigerOS XPCOM string layer: {}\nchecks={passed}/{EXPECTED_CHECKS} failures={failures}\nserial={}\n",
        if result { "GUEST-VERIFIED" } else { "FAILED" },
        serial.display()
    );
    std::fs::write(stage.join("result.txt"), &verdict)?;
    println!("{verdict}");
    if !result {
        if let Err(error) = finished {
            println!("  boot error: {error}");
        }
        return err("the XPCOM string suite did not complete successfully");
    }
    Ok(())
}

fn done_totals(log: &str) -> Option<(usize, usize)> {
    log.lines().find_map(|line| {
        let rest = line.split_once("XPCOM-DONE pass=")?.1;
        let (pass, fail) = rest.split_once(" fail=")?;
        Some((pass.trim().parse().ok()?, fail.split_whitespace().next()?.parse().ok()?))
    })
}

fn wait_for(child: &mut std::process::Child, serial: &Path, needle: &str, timeout: Duration) -> Result<()> {
    let started = Instant::now();
    loop {
        let log = std::fs::read(serial).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
        if log.contains(needle) {
            return Ok(());
        }
        if log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            return err("the kernel reported a fatal error before the XPCOM suite finished");
        }
        if let Some(status) = child.try_wait()? {
            return err(format!("QEMU exited ({status}) before {needle:?} appeared"));
        }
        if started.elapsed() > timeout {
            let tail: Vec<&str> = log.lines().rev().take(12).collect();
            return err(format!("timed out waiting for {needle:?}; last lines, newest first: {tail:?}"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
