//! Host-side acceptance for the first-class `x86_64-unknown-tigeros` toolchain.
//!
//! These checks do not boot QEMU. They prove that the patched clang recognises
//! the OS, emits the right ELF/unwind objects, and that the Rust and Mozilla
//! target descriptions agree. Guest execution is covered by `firefox-runtime`.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::util::{self, Result, err};

struct Report {
    passed: usize,
    failed: usize,
    skipped: usize,
}

impl Report {
    fn check(&mut self, name: &str, ok: bool, detail: &str) {
        if ok {
            self.passed += 1;
            println!("  [PASS] {name}");
        } else {
            self.failed += 1;
            println!("  [FAIL] {name}{}", if detail.is_empty() { String::new() } else { format!(" - {detail}") });
        }
    }

    /// An artifact that only exists after the (long) Mozilla build. Skipping is
    /// printed, never silent, and does not count as a pass.
    fn skip(&mut self, name: &str, why: &str) {
        self.skipped += 1;
        println!("  [SKIP] {name} - {why}");
    }
}

fn count_files(dir: &Path, extension: &str) -> usize {
    let mut count = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|value| value.to_str()) == Some(extension) {
                count += 1;
            }
        }
    }
    count
}

fn run_tool(program: &Path, args: &[&str], stdin: Option<&str>) -> Result<(bool, String)> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    let output = if let Some(text) = stdin {
        use std::io::Write;
        use std::process::Stdio;
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("cannot run {}: {e}", program.display()))?;
        child.stdin.as_mut().unwrap().write_all(text.as_bytes())?;
        child.wait_with_output()?
    } else {
        cmd.output().map_err(|e| format!("cannot run {}: {e}", program.display()))?
    };
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    Ok((output.status.success(), text))
}

fn candidate_clang() -> Option<PathBuf> {
    let root = util::repo_root();
    let mut candidates = Vec::new();
    if let Ok(value) = std::env::var("TIGEROS_CLANG") {
        candidates.push(PathBuf::from(value));
    }
    candidates.push(root.join("build/llvm-build/bin/clang.exe"));
    candidates.push(root.join("build/llvm-build/bin/clang"));
    candidates.into_iter().find(|p| p.is_file())
}

fn readobj() -> Option<PathBuf> {
    let root = util::repo_root();
    [
        root.join("build/llvm-build/bin/llvm-readobj.exe"),
        root.join("build/llvm-build/bin/llvm-readobj"),
        PathBuf::from(r"C:\Program Files\LLVM\bin\llvm-readobj.exe"),
        PathBuf::from("/usr/bin/llvm-readobj"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

pub fn run() -> Result<()> {
    let clang = candidate_clang()
        .ok_or_else(|| "no TigerOS clang found: build it with `cargo xtask toolchain-build`, or set TIGEROS_TIGEROS_CLANG".to_string())?;
    let mut report = Report { passed: 0, failed: 0, skipped: 0 };
    println!("TigerOS target acceptance: {}", clang.display());

    let (ok, out) = run_tool(&clang, &["--version"], None)?;
    report.check("clang runs", ok && out.contains("22.1.8"), out.lines().next().unwrap_or(""));

    let (ok, out) = run_tool(&clang, &["--target=x86_64-unknown-tigeros", "-dumpmachine"], None)?;
    report.check("triple is x86_64-unknown-tigeros", ok && out.trim() == "x86_64-unknown-tigeros", out.trim());

    let (ok, macros) = run_tool(&clang, &["--target=x86_64-unknown-tigeros", "-dM", "-E", "-x", "c", "-"], Some(""))?;
    let has_tigeros = macros.lines().any(|l| l.trim() == "#define __TigerOS__ 1");
    let has_linux = macros.lines().any(|l| l.starts_with("#define __linux__"));
    let has_freebsd = macros.lines().any(|l| l.starts_with("#define __FreeBSD__"));
    report.check("__TigerOS__ macro is defined", ok && has_tigeros, "");
    report.check("no __linux__ identity", ok && !has_linux, "patched target leaked __linux__");
    report.check("no __FreeBSD__ identity", ok && !has_freebsd, "patched target leaked __FreeBSD__");

    let scratch = util::build_dir().join("firefox-target");
    std::fs::create_dir_all(&scratch)?;
    let c_source = scratch.join("probe.c");
    let c_object = scratch.join("probe.o");
    std::fs::write(&c_source, "int tigeros_probe(int x) { return x + 42; }\n")?;
    let (ok, out) = run_tool(
        &clang,
        &[
            "--target=x86_64-unknown-tigeros",
            "-ffreestanding",
            "-fno-stack-protector",
            "-fno-pic",
            "-c",
            c_source.to_str().unwrap(),
            "-o",
            c_object.to_str().unwrap(),
        ],
        None,
    )?;
    let elf = std::fs::read(&c_object).map(|b| b.starts_with(b"\x7fELF")).unwrap_or(false);
    report.check("C compilation emits ELF", ok && elf, out.lines().next().unwrap_or(""));

    let cpp_source = scratch.join("probe.cpp");
    let cpp_object = scratch.join("probe-cpp.o");
    std::fs::write(
        &cpp_source,
        "#include <typeinfo>\nstruct Base { virtual ~Base() = default; };\nstruct Derived : Base {};\nint f() { try { throw Derived{}; } catch (const Base& e) { return typeid(e) == typeid(Derived); } }\n",
    )?;
    let include = crate::cbuild::libcxx_root().join("libcxx/include");
    let site_include = crate::cbuild::cxx_site_dir();
    let (ok, out) = run_tool(
        &clang,
        &[
            "--target=x86_64-unknown-tigeros",
            "-std=c++17",
            "-ffreestanding",
            "-fno-stack-protector",
            "-fno-pic",
            "-fexceptions",
            "-frtti",
            "-funwind-tables",
            "-isystem",
            site_include.to_str().unwrap(),
            "-isystem",
            include.to_str().unwrap(),
            "-isystem",
            util::repo_root().join("userland/libc/include").to_str().unwrap(),
            "-c",
            cpp_source.to_str().unwrap(),
            "-o",
            cpp_object.to_str().unwrap(),
        ],
        None,
    )?;
    report.check("C++ exceptions and RTTI compile", ok, out.lines().next().unwrap_or(""));

    // Localized libc++ streams, the facility SpiderMonkey's decimal formatter
    // needs. This compiles the same headers and config the engine uses; the
    // guest executable that exercises formatting at runtime is `rt-cxx` under
    // `cargo xtask firefox-runtime`.
    let stream_source = scratch.join("probe-stream.cpp");
    let stream_object = scratch.join("probe-stream.o");
    std::fs::write(
        &stream_source,
        "#include <iomanip>\n#include <locale>\n#include <sstream>\nextern \"C\" int stream_probe() {\n  std::ostringstream out;\n  out.imbue(std::locale::classic());\n  out << std::fixed << std::setprecision(2) << 1.5;\n  return out.str() == \"1.50\";\n}\n",
    )?;
    let (ok, out) = run_tool(
        &clang,
        &[
            "--target=x86_64-unknown-tigeros",
            "-std=c++17",
            "-ffreestanding",
            "-fno-stack-protector",
            "-fno-pic",
            "-fexceptions",
            "-frtti",
            "-funwind-tables",
            "-isystem",
            site_include.to_str().unwrap(),
            "-isystem",
            include.to_str().unwrap(),
            "-isystem",
            util::repo_root().join("userland/libc/include").to_str().unwrap(),
            "-c",
            stream_source.to_str().unwrap(),
            "-o",
            stream_object.to_str().unwrap(),
        ],
        None,
    )?;
    report.check("libc++ localized streams compile", ok, out.lines().next().unwrap_or(""));
    if let Some(readobj) = readobj() {
        let (ok, sections) = run_tool(&readobj, &["--section-headers", cpp_object.to_str().unwrap()], None)?;
        report.check("C++ object has .eh_frame", ok && sections.contains(".eh_frame"), "");
        report.check("C++ object has .gcc_except_table", ok && sections.contains(".gcc_except_table"), "");
    } else {
        report.check("llvm-readobj is available", false, "set TIGEROS_LLVM_READOBJ or build it");
    }

    // PIC plus a real shared-object link through the patched TigerOS driver.
    let pic_source = scratch.join("probe-pic.cpp");
    let pic_object = scratch.join("probe-pic.o");
    let shared_object = scratch.join("probe.so");
    std::fs::write(&pic_source, "extern \"C\" int tigeros_shared(int x) { return x * 3; }\n")?;
    let (ok, _out) = run_tool(
        &clang,
        &[
            "--target=x86_64-unknown-tigeros",
            "-std=c++17",
            "-fPIC",
            "-ffreestanding",
            "-fno-stack-protector",
            "-fno-exceptions",
            "-fno-rtti",
            "-c",
            pic_source.to_str().unwrap(),
            "-o",
            pic_object.to_str().unwrap(),
        ],
        None,
    )?;
    let (link_ok, link_out) = run_tool(
        &clang,
        &[
            "--target=x86_64-unknown-tigeros",
            "-fuse-ld=lld",
            "-nostdlib",
            "-shared",
            pic_object.to_str().unwrap(),
            "-o",
            shared_object.to_str().unwrap(),
        ],
        None,
    )?;
    let is_shared = readobj().is_some_and(|readobj| {
        run_tool(&readobj, &["--file-headers", shared_object.to_str().unwrap()], None)
            .map(|(_, headers)| headers.contains("ET_DYN") || headers.contains("SharedObject"))
            .unwrap_or(false)
    });
    report.check(
        "shared library links as ELF DYN",
        ok && link_ok && is_shared,
        if link_ok { "the shared object is not ET_DYN" } else { link_out.lines().next().unwrap_or("") },
    );

    let rust_spec = util::repo_root().join("userland/rust/x86_64-unknown-tigeros.json");
    let rust_native = std::fs::read_to_string(&rust_spec).unwrap_or_default();
    report.check(
        "native Rust spec names tigeros/tigeros",
        rust_native.contains("\"llvm-target\": \"x86_64-unknown-tigeros\"") && rust_native.contains("\"os\": \"tigeros\""),
        "userland/rust/x86_64-unknown-tigeros.json",
    );
    let mut rust_cfg = Command::new("rustc");
    rust_cfg.env("RUSTC_BOOTSTRAP", "1").args(["-Zunstable-options", "--print", "cfg", "--target", rust_spec.to_str().unwrap()]);
    let rust_cfg = rust_cfg.output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    report.check(
        "rustc reports target_os=tigeros",
        rust_cfg.contains("target_os=\"tigeros\"") && !rust_cfg.contains("target_os=\"linux\""),
        "native target JSON needs -Zjson-target-spec and rust-src for std",
    );

    let gecko = util::repo_root().join("build/ext/gecko-dev");
    if gecko.is_dir() {
        let config_sub = gecko.join("build/autoconf/config.sub");
        let (ok, out) = run_tool(Path::new("sh"), &[config_sub.to_str().unwrap(), "x86_64-unknown-tigeros"], None)?;
        report.check("Mozilla config.sub accepts TigerOS", ok && out.trim() == "x86_64-unknown-tigeros", out.trim());
        let init = std::fs::read_to_string(gecko.join("build/moz.configure/init.configure")).unwrap_or_default();
        let constants = std::fs::read_to_string(gecko.join("python/mozbuild/mozbuild/configure/constants.py")).unwrap_or_default();
        report.check(
            "mozbuild knows the TigerOS OS and kernel",
            init.contains("os.startswith(\"tigeros\")") && constants.contains("\"TigerOS\""),
            "apply toolchain/mozilla patches to the probe checkout",
        );
    } else {
        report.check("Mozilla probe checkout exists", false, "build/ext/gecko-dev is absent");
    }

    // Artifacts of the long SpiderMonkey build: explicit PASS/FAIL/SKIP, never a
    // silent success. A configured object directory must contain real objects.
    let objdir = util::repo_root().join("build/ext/gecko-build");
    if objdir.join("config.status").is_file() {
        let config = std::fs::read_to_string(objdir.join("config.status")).unwrap_or_default();
        report.check(
            "SpiderMonkey configure completed for TigerOS",
            config.contains("x86_64-unknown-tigeros"),
            "config.status does not record the TigerOS target",
        );
        let objects = count_files(&objdir.join("js"), "o");
        report.check("SpiderMonkey C++ objects compiled", objects > 0, "no object files under build/ext/gecko-build/js");
        if objects > 0 {
            println!("         {objects} SpiderMonkey object files");
        }
        let jsrust = util::repo_root().join("build/tigeros-sysroot/usr/lib/libjsrust.a");
        if jsrust.is_file() {
            report.check(
                "jsrust staticlib present in the TigerOS sysroot",
                std::fs::read(&jsrust).map(|bytes| bytes.starts_with(b"!<arch>")).unwrap_or(false),
                "libjsrust.a is not an ar archive",
            );
        } else {
            report.skip("jsrust staticlib present in the TigerOS sysroot", "no libjsrust.a in the sysroot yet");
        }
        let shell = ["dist/bin/js", "js/src/shell/js"].into_iter().map(|path| objdir.join(path)).find(|path| path.is_file());
        match shell {
            Some(shell) => report.check(
                "SpiderMonkey js shell linked",
                std::fs::read(&shell).map(|bytes| bytes.starts_with(b"\x7fELF")).unwrap_or(false),
                "the shell is not an ELF image",
            ),
            None => report.check(
                "SpiderMonkey js shell linked",
                false,
                "no dist/bin/js or js/src/shell/js; link the shell before claiming a target pass",
            ),
        }
    } else {
        for name in [
            "SpiderMonkey configure completed for TigerOS",
            "SpiderMonkey C++ objects compiled",
            "jsrust staticlib present in the TigerOS sysroot",
            "SpiderMonkey js shell linked",
        ] {
            report.skip(name, "build/ext/gecko-build is absent");
        }
    }

    println!("TigerOS target acceptance: {} passed, {} failed, {} skipped", report.passed, report.failed, report.skipped);
    if report.failed != 0 {
        return err("TigerOS target acceptance failed");
    }
    Ok(())
}
