//! The signed TigerDev package: the in-OS C toolchain as an installable `.tapp`.
//!
//! The compiler binary is cross-built here once (the documented bootstrap);
//! everything a user compiles is compiled inside TigerOS. The package carries
//! the compiler, its runtime helper, the TigerOS C library and math objects,
//! startup objects, every public header, TinyCC's own headers and the SDK
//! documentation. It installs into `/home/tiger/Applications/org.tigeros.tigerdev`
//! through the existing TigerPKG transaction and signature checks, so it
//! survives reboot and an upgrade keeps the working version until the new one
//! is complete.

use std::path::{Path, PathBuf};

use crate::cbuild;
use crate::util::{self, Result, err};

pub const PACKAGE_ID: &str = "org.tigeros.tigerdev";
pub const PACKAGE_NAME: &str = "TigerDev";
/// The version whose update is exercised by the acceptance run.
pub const PACKAGE_VERSION: &str = "1.0.0";
pub const UPDATE_VERSION: &str = "1.0.1";
/// The executable TigerPKG launches for this application. Launching it is the
/// compiler itself; the editor is Tiger Code, a separate signed application.
pub const EXECUTABLE: &str = "bin/cc";

/// Tiger Code ships as its own signed package so the 298 KiB editor is not in
/// the 128 MiB product initramfs, where it would exceed the measured Limine
/// boot-module budget. Installing it into `/home` keeps it persistent and lets
/// the desktop launch it through the ordinary installed-application path.
pub const CODE_PACKAGE_ID: &str = "org.tigeros.tigercode";
pub const CODE_PACKAGE_NAME: &str = "Tiger Code";
pub const CODE_PACKAGE_VERSION: &str = "1.0.0";
pub const CODE_EXECUTABLE: &str = "bin/tiger-code.elf";
pub const CODE_PACKAGE_FILE: &str = "/usr/share/packages/org.tigeros.tigercode-1.0.0.tapp";

pub struct Build {
    pub files: Vec<(String, Vec<u8>)>,
    pub packages: Vec<(String, Vec<u8>)>,
    pub code_package: Vec<u8>,
}

fn collect(dir: &Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            collect(&path, &format!("{prefix}/{name}"), out)?;
        } else {
            out.push((format!("{prefix}/{name}"), std::fs::read(&path)?));
        }
    }
    Ok(())
}

fn manifest(version: &str) -> tiger_pkg::Manifest {
    tiger_pkg::Manifest {
        id: String::from(PACKAGE_ID),
        name: String::from(PACKAGE_NAME),
        version: tiger_pkg::Version::parse(version).expect("a valid TigerDev version"),
        description: String::from("C compiler, C library and SDK headers for TigerOS"),
        // The verified publisher name is taken from the trust file, not this.
        publisher: String::new(),
        exec: String::from(EXECUTABLE),
        // Tiger Code and the driver use ordinary file, process and window
        // calls present since ABI 1.4.
        min_abi: (1, 4),
        capabilities: Vec::new(),
        depends: Vec::new(),
    }
}

fn code_manifest() -> tiger_pkg::Manifest {
    tiger_pkg::Manifest {
        id: String::from(CODE_PACKAGE_ID),
        name: String::from(CODE_PACKAGE_NAME),
        version: tiger_pkg::Version::parse(CODE_PACKAGE_VERSION).expect("a valid Tiger Code version"),
        description: String::from("Tiger Code editor with in-OS build and run"),
        // The verified publisher name is taken from the trust file, not this.
        publisher: String::new(),
        exec: String::from(CODE_EXECUTABLE),
        min_abi: (1, 4),
        capabilities: Vec::new(),
        depends: Vec::new(),
    }
}

fn code_readme() -> Vec<u8> {
    let mut text = String::new();
    text.push_str("Tiger Code — the TigerOS code editor\n");
    text.push_str("======================================\n\n");
    text.push_str("Installed at /home/tiger/Applications/org.tigeros.tigercode.\n\n");
    text.push_str("Open it with `open code` in Tiger Terminal or from the launcher.\n");
    text.push_str("Ctrl+B builds every .c file in the active document's directory and\n");
    text.push_str("Ctrl+R runs the result. The compiler comes from the signed TigerDev\n");
    text.push_str("package; without it, Build reports that no compiler is installed.\n");
    text.into_bytes()
}

fn sdk_readme() -> Vec<u8> {
    let mut text = String::new();
    text.push_str("TigerDev — the TigerOS C toolchain\n");
    text.push_str("====================================\n\n");
    text.push_str("Installed at /home/tiger/Applications/org.tigeros.tigerdev.\n\n");
    text.push_str("  bin/cc      driver: TinyCC with the SDK search paths\n");
    text.push_str("  bin/tcc     the compiler itself\n");
    text.push_str("  bin/tigerdbg    instruction-level debugger for a traced child\n");
    text.push_str("  bin/tigerbuild  incremental Tigerfile project builder\n");
    text.push_str("  include/    TigerOS public C headers\n");
    text.push_str("  lib/        libc.a, libm.a, libtcc1.a, crt1.o, crti.o, crtn.o\n");
    text.push_str("  lib/tcc/    TinyCC's own headers\n\n");
    text.push_str("Tiger Code: Ctrl+B builds the active project (Tigerfile when\n");
    text.push_str("present, otherwise every .c file in the document's directory)\n");
    text.push_str("and Ctrl+R runs the result.\n\n");
    text.push_str("Tigerdbg (replace PROG with the compiled ELF):\n\n");
    text.push_str("  tigerdbg PROG\n");
    text.push_str("  (tdbg) break main\n");
    text.push_str("  (tdbg) run\n");
    text.push_str("  (tdbg) continue\n\n");
    text.push_str("Tigerbuild (a Tigerfile lives in the project directory):\n\n");
    text.push_str("  tigerbuild build\n  tigerbuild run\n\n");
    text.push_str("From Tiger Terminal (replace PATH with the project's main.c):\n\n");
    text.push_str("  /home/tiger/Applications/org.tigeros.tigerdev/bin/cc -o hello PATH\n");
    text.push_str("  ./hello\n\n");
    text.push_str("Limits: single-threaded C only (TinyCC 0.9.27 cannot emit static\n");
    text.push_str("TLS relocations, so errno is process-global); tcc -run (JIT) is\n");
    text.push_str("unavailable by design; executables are static. See\n");
    text.push_str("share/doc/TIGERFORGE.md for the full capability matrix.\n");
    text.into_bytes()
}

/// Cross-builds the compiler and SDK and assembles the signed packages.
pub fn build(release: bool) -> Result<Build> {
    let toolchain = cbuild::Toolchain::find()?;
    println!("TigerDev: {}", toolchain.describe());
    let libc = cbuild::build_libc(&toolchain)?;
    let sdk = crate::tcc::build(&toolchain, &libc)?;
    let wrapper = cbuild::build_named(&toolchain, &libc, &["tccwrap"])?.into_iter().next().ok_or("the cc driver did not build")?;
    let devtools = cbuild::build_devtools(&toolchain, &libc)?;

    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    files.push((String::from("bin/cc"), std::fs::read(&wrapper.1)?));
    for (name, path) in &devtools {
        files.push((format!("bin/{name}"), std::fs::read(path)?));
    }
    files.push((String::from("bin/tcc"), std::fs::read(&sdk.compiler)?));
    files.push((String::from("lib/libc.a"), std::fs::read(&sdk.libc)?));
    files.push((String::from("lib/libtcc1.a"), std::fs::read(&sdk.libtcc1)?));
    files.push((String::from("lib/libm.a"), std::fs::read(&sdk.libm)?));
    files.push((String::from("lib/crt1.o"), std::fs::read(&sdk.crt1)?));
    files.push((String::from("lib/crti.o"), std::fs::read(&sdk.crti)?));
    files.push((String::from("lib/crtn.o"), std::fs::read(&sdk.crtn)?));
    collect(&util::repo_root().join("userland/libc/include"), "include", &mut files)?;
    collect(&crate::tcc::source_dir().join("include"), "lib/tcc/include", &mut files)?;
    files.push((String::from("share/doc/README.md"), sdk_readme()));
    files.push((String::from("share/doc/TIGERFORGE.md"), std::fs::read(util::repo_root().join("docs/TIGERFORGE.md"))?));
    files.push((String::from("share/doc/tinycc-port.md"), std::fs::read(util::repo_root().join("userland/ports/tcc/README.md"))?));
    files.push((
        String::from("share/tigerdev.conf"),
        format!("id={PACKAGE_ID}\nversion={PACKAGE_VERSION}\ncompiler=bin/cc\ninclude=include\nlib=lib\n").into_bytes(),
    ));

    if files.len() > tiger_pkg::MAX_FILES {
        return err(format!("TigerDev has {} files; a package holds at most 128", files.len()));
    }
    let apps = crate::build_userspace(release)?;
    let (_, code_path) = apps.iter().find(|(name, _)| *name == "tiger-code").ok_or("the Tiger Code executable did not build")?;
    let mut code_files: Vec<(String, Vec<u8>)> = Vec::new();
    code_files.push((String::from(CODE_EXECUTABLE), std::fs::read(code_path)?));
    code_files.push((String::from("share/doc/README.md"), code_readme()));
    if code_files.len() > tiger_pkg::MAX_FILES {
        return err(format!("Tiger Code has {} files; a package holds at most 128", code_files.len()));
    }
    let unsigned_code = tiger_pkg::build(&code_manifest(), &code_files).map_err(|error| format!("building Tiger Code: {error}"))?;
    tiger_pkg::parse(&unsigned_code, (tiger_protocol::abi::ABI_MAJOR, tiger_protocol::abi::ABI_MINOR))
        .map_err(|error| format!("Tiger Code fails package validation: {error}"))?;
    let code_package = crate::trust::sign(&unsigned_code)?;
    let mut packages = Vec::new();
    for version in [PACKAGE_VERSION, UPDATE_VERSION] {
        let unsigned = tiger_pkg::build(&manifest(version), &files).map_err(|error| format!("building TigerDev {version}: {error}"))?;
        // The installer's own checks, run before anything ships.
        tiger_pkg::parse(&unsigned, (tiger_protocol::abi::ABI_MAJOR, tiger_protocol::abi::ABI_MINOR))
            .map_err(|error| format!("TigerDev {version} fails package validation: {error}"))?;
        let signed = crate::trust::sign(&unsigned)?;
        packages.push((String::from(version), signed));
    }
    println!(
        "TigerDev: {} files, package {} KiB ({} and {}), signed by the validation publisher",
        files.len(),
        packages[0].1.len() / 1024,
        PACKAGE_VERSION,
        UPDATE_VERSION
    );
    println!(
        "Tiger Code: {} files, package {} KiB ({}), signed by the validation publisher",
        code_files.len(),
        code_package.len() / 1024,
        CODE_PACKAGE_VERSION
    );
    Ok(Build { files, packages, code_package })
}

/// The initramfs resources that carry the packages into the acceptance image.
/// They are staged under `/usr/share/packages`, the same directory the Security
/// edition provisions from; they are not installed until the guest asks.
pub fn resources(build: &Build) -> Vec<(String, Vec<u8>)> {
    let mut resources: Vec<(String, Vec<u8>)> = build
        .packages
        .iter()
        .map(|(version, bytes)| (format!("/usr/share/packages/org.tigeros.tigerdev-{version}.tapp"), bytes.clone()))
        .collect();
    resources.push((String::from(CODE_PACKAGE_FILE), build.code_package.clone()));
    resources
}

/// The unpacked SDK root used by host tests; not part of a product image.
pub fn unpacked_root() -> PathBuf {
    util::build_dir().join("tigerdev-package")
}

/// `cargo xtask tigerdev`: build the packages and write them to
/// `build/tigerdev/` for distribution. Signing uses the image's trusted
/// validation publisher; a real deployment signs with its own publisher key.
pub fn package(release: bool) -> Result<()> {
    let build = build(release)?;
    let out = util::build_dir().join("tigerdev");
    std::fs::create_dir_all(&out)?;
    for (version, bytes) in &build.packages {
        let path = out.join(format!("{PACKAGE_ID}-{version}.tapp"));
        std::fs::write(&path, bytes)?;
        println!("package: {} ({} KiB)", path.display(), bytes.len() / 1024);
    }
    let code_path = out.join(format!("{CODE_PACKAGE_ID}-{CODE_PACKAGE_VERSION}.tapp"));
    std::fs::write(&code_path, &build.code_package)?;
    println!("package: {} ({} KiB)", code_path.display(), build.code_package.len() / 1024);
    for (path, bytes) in &build.files {
        let target = unpacked_root().join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, bytes)?;
    }
    println!("unpacked SDK: {}", unpacked_root().display());
    Ok(())
}
