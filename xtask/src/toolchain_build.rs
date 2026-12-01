//! Reproducible build of the pinned, StoatOS-patched LLVM/Clang toolchain.

use std::path::PathBuf;
use std::process::Command;

use crate::util::{self, Result, err};

const LLVM_COMMIT: &str = "ca7933e47d3a3451d81e72ac174dcb5aa28b59d1";

pub fn build() -> Result<()> {
    let root = util::repo_root();
    let source = root.join("build/ext/llvm-runtimes");
    let llvm = source.join("llvm");
    if !llvm.join("CMakeLists.txt").is_file() {
        return err(format!("LLVM source is missing at {}; clone llvm/llvm-project at {LLVM_COMMIT} there first", source.display()));
    }
    if let Some(git) = util::which("git") {
        let mut head = Command::new(git);
        head.current_dir(&source).args(["rev-parse", "HEAD"]);
        if let Ok(output) = head.output() {
            let found = String::from_utf8_lossy(&output.stdout);
            if output.status.success() && found.trim() != LLVM_COMMIT {
                return err(format!(
                    "LLVM checkout is {} but the project pins {LLVM_COMMIT}; check out the pin before building",
                    found.trim()
                ));
            }
        }
    }

    let patch = root.join("toolchain/llvm/0001-stoatos-target.patch");
    if !patch.is_file() {
        return err(format!("missing target patch {}", patch.display()));
    }
    // `git apply --check` is cheap and avoids rebuilding an unpatched toolchain.
    let mut check = Command::new(util::which("git").ok_or("git is required to apply the LLVM patch")?);
    check.current_dir(&source).args(["apply", "--check", patch.to_str().unwrap()]);
    let patch_applies = check.status().map(|s| s.success()).unwrap_or(false);
    if patch_applies {
        let mut apply = Command::new("git");
        apply.current_dir(&source).args(["apply", patch.to_str().unwrap()]);
        util::run(&mut apply)?;
        println!("toolchain: applied {}", patch.display());
    } else {
        // A previously patched checkout fails --check. Only continue when the
        // target implementation is actually present; otherwise refuse to build
        // a toolchain that silently lacks the StoatOS target.
        let triple = std::fs::read_to_string(source.join("llvm/lib/TargetParser/Triple.cpp")).unwrap_or_default();
        if !triple.contains("stoatos") {
            return err(format!(
                "{} does not apply and the checkout has no StoatOS target; check out {LLVM_COMMIT} and clean the tree",
                patch.display()
            ));
        }
        println!("toolchain: target patch already present");
    }

    let build = root.join("build/llvm-build");
    std::fs::create_dir_all(&build)?;
    let cmake = util::which("cmake").ok_or("cmake is required to build LLVM")?;
    let jobs = std::env::var("STOATOS_LLVM_JOBS").unwrap_or_else(|_| "8".to_string());
    // A sparse LLVM source tree may contain clang but not lld. Build lld when its
    // sources are present; otherwise build the compiler and use the system lld.
    let has_lld = source.join("lld/CMakeLists.txt").is_file();
    let projects = if has_lld { "clang;lld" } else { "clang" };
    let build_targets = if has_lld { "clang lld" } else { "clang" };

    let configure = format!(
        "-S \"{}\" -B \"{}\" -G Ninja -DCMAKE_BUILD_TYPE=Release -DLLVM_ENABLE_PROJECTS={} \
         -DLLVM_TARGETS_TO_BUILD=X86 -DLLVM_ENABLE_ASSERTIONS=OFF -DLLVM_INCLUDE_TESTS=OFF \
         -DLLVM_INCLUDE_BENCHMARKS=OFF -DLLVM_INCLUDE_EXAMPLES=OFF -DLLVM_INCLUDE_DOCS=OFF \
         -DCLANG_ENABLE_STATIC_ANALYZER=OFF -DCLANG_ENABLE_ARCMT=OFF -DLLVM_ENABLE_DIA_SDK=OFF",
        llvm.display(),
        build.display(),
        projects
    );

    if cfg!(windows) {
        let vcvars = find_vcvars().ok_or("Visual Studio x64 build tools (vcvars64.bat) were not found")?;
        let ninja = util::which("ninja")
            .or_else(|| vcvars.parent().map(|p| p.join("../../Common7/IDE/CommonExtensions/Microsoft/CMake/Ninja/ninja.exe")))
            .ok_or("ninja was not found; install it or use the Visual Studio CMake bundle")?;
        let batch = build.join("stoatos-llvm-build.bat");
        let text = format!(
            "@echo off\r\ncall \"{}\" >nul\r\ncmake {} -DCMAKE_MAKE_PROGRAM=\"{}\"\r\ncmake --build \"{}\" --target {} -- -j {}\r\n",
            vcvars.display(),
            configure,
            ninja.display(),
            build.display(),
            build_targets,
            jobs
        );
        std::fs::write(&batch, text)?;
        println!("toolchain: configuring and building LLVM/Clang from {}", llvm.display());
        let mut cmd = Command::new("cmd");
        cmd.args(["/c", batch.to_str().unwrap()]);
        util::run(&mut cmd)?;
    } else {
        let projects_arg = format!("-DLLVM_ENABLE_PROJECTS={projects}");
        let mut cmd = Command::new(&cmake);
        cmd.args([
            "-S",
            llvm.to_str().unwrap(),
            "-B",
            build.to_str().unwrap(),
            "-G",
            "Ninja",
            "-DCMAKE_BUILD_TYPE=Release",
            &projects_arg,
            "-DLLVM_TARGETS_TO_BUILD=X86",
            "-DLLVM_ENABLE_ASSERTIONS=OFF",
            "-DLLVM_INCLUDE_TESTS=OFF",
            "-DLLVM_INCLUDE_BENCHMARKS=OFF",
            "-DLLVM_INCLUDE_EXAMPLES=OFF",
            "-DLLVM_INCLUDE_DOCS=OFF",
            "-DCLANG_ENABLE_STATIC_ANALYZER=OFF",
            "-DCLANG_ENABLE_ARCMT=OFF",
            "-DLLVM_ENABLE_DIA_SDK=OFF",
        ]);
        util::run(&mut cmd)?;
        let mut cmd = Command::new(&cmake);
        let mut args = vec!["--build", build.to_str().unwrap(), "--target"];
        args.extend(build_targets.split_whitespace());
        args.extend(["--", "-j", jobs.as_str()]);
        cmd.args(args);
        util::run(&mut cmd)?;
    }

    let clang = if cfg!(windows) { build.join("bin/clang.exe") } else { build.join("bin/clang") };
    if !clang.is_file() {
        return err(format!("LLVM build finished but {} is missing", clang.display()));
    }
    println!("toolchain: built {}", clang.display());
    crate::firefox_target::run()
}

fn find_vcvars() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
        r"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
        r"C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat",
        r"C:\Program Files (x86)\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat",
    ];
    candidates.into_iter().map(PathBuf::from).find(|p| p.is_file())
}
