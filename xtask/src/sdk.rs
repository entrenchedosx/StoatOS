//! The developer workflow for third-party StoatOS applications:
//!
//! ```text
//! cargo xtask new-app --name hello-stoat        generate a project
//! cargo xtask app-build   --path hello-stoat    compile it for StoatOS
//! cargo xtask app-package --path hello-stoat    make dist/<id>-<version>.sapp
//! cargo xtask app-run     --path hello-stoat    boot StoatOS, install it, launch it
//! ```
//!
//! A project is an ordinary Cargo package outside the StoatOS workspace. It
//! builds against the SDK crates (`stoat-rt`, `stoat-ui`, `stoat-gfx`,
//! `stoat-protocol`) by path, so it needs a StoatOS checkout but never changes
//! it. `stoat-app.toml` records the SDK location and the ABI the project was
//! generated for; a project made for a newer ABI than this checkout is refused
//! with a readable message instead of failing at run time.

use std::path::{Path, PathBuf};
use std::process::Command;

use stoat_pkg::{Manifest, Version};

use crate::util::{self, Result, err};

const ABI: (u32, u32) = (stoat_protocol::abi::ABI_MAJOR, stoat_protocol::abi::ABI_MINOR);

fn valid_name(name: &str) -> bool {
    (3..=40).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && name.as_bytes()[0].is_ascii_lowercase()
        && !name.ends_with('-')
}

fn title_case(name: &str) -> String {
    name.split('-')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map_or(String::new(), |first| first.to_ascii_uppercase().to_string() + chars.as_str())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn project_dir(opts: &crate::Options) -> Result<PathBuf> {
    let dir = opts.native_path.clone().ok_or("this command needs --path <project-directory>")?;
    let dir = if dir.is_absolute() { dir } else { std::env::current_dir()?.join(dir) };
    if !dir.join("stoat-app.toml").is_file() {
        return err(format!(
            "{} is not a StoatOS app project (no stoat-app.toml); create one with `cargo xtask new-app --name <name>`",
            dir.display()
        ));
    }
    Ok(dir)
}

/// `key = value` lines of a project file.
fn read_kv(path: &Path) -> Result<Vec<(String, String)>> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string()))
        .collect())
}

fn get<'a>(kv: &'a [(String, String)], key: &str) -> Option<&'a str> {
    kv.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

// --------------------------------------------------------------- new-app

pub fn new_app(opts: &crate::Options) -> Result<()> {
    let name = opts.native_name.clone().ok_or("new-app needs --name <app-name> (lowercase letters, digits and '-')")?;
    let dir = match &opts.native_path {
        Some(path) if path.is_absolute() => path.clone(),
        Some(path) => std::env::current_dir()?.join(path),
        None => std::env::current_dir()?.join(&name),
    };
    let template = opts.native_template.clone().unwrap_or_else(|| String::from("counter"));
    generate_with(&name, &dir, &template)?;
    println!("created {} from the {template} template", dir.display());
    println!("  build:   cargo xtask app-build   --path {}", dir.display());
    println!("  package: cargo xtask app-package --path {}", dir.display());
    println!("  run:     cargo xtask app-run     --path {} --tcg", dir.display());
    println!("  host tests (the app logic in src/lib.rs): cargo test --lib --target <your host triple>");
    Ok(())
}

/// The starter templates: name, one-line description, main and lib sources.
pub const TEMPLATES: [(&str, &str); 4] = [
    ("counter", "a window with a button (the smallest app)"),
    ("viewer", "a text viewer using the native file picker, scrolling and read errors"),
    ("multiwindow", "several independent windows; closing one keeps the others"),
    ("prefs", "settings saved in the app's persistent data directory"),
];

fn template_sources(template: &str) -> Result<(&'static str, &'static str, &'static str)> {
    Ok(match template {
        "counter" => (include_str!("../templates/app/main.rs.in"), include_str!("../templates/app/lib.rs.in"), "A StoatOS application."),
        "viewer" => (
            include_str!("../templates/viewer/main.rs.in"),
            include_str!("../templates/viewer/lib.rs.in"),
            "Opens and scrolls text files chosen in the file picker.",
        ),
        "multiwindow" => (
            include_str!("../templates/multiwindow/main.rs.in"),
            include_str!("../templates/multiwindow/lib.rs.in"),
            "Several independent windows in one program.",
        ),
        "prefs" => (
            include_str!("../templates/prefs/main.rs.in"),
            include_str!("../templates/prefs/lib.rs.in"),
            "Keeps its settings in the persistent data directory.",
        ),
        other => {
            let names: Vec<&str> = TEMPLATES.iter().map(|t| t.0).collect();
            return err(format!("unknown template {other:?}; choose one of: {}", names.join(", ")));
        }
    })
}

/// Writes a new project from the default template.
pub fn generate(name: &str, dir: &Path) -> Result<()> {
    generate_with(name, dir, "counter")
}

/// Writes a new project into `dir` (which must not exist or be empty).
pub fn generate_with(name: &str, dir: &Path, template: &str) -> Result<()> {
    let (main_source, lib_source, description) = template_sources(template)?;
    let name = name.to_string();
    if !valid_name(&name) {
        return err(format!("invalid app name {name:?}: use 3 to 40 lowercase letters, digits and '-', starting with a letter"));
    }
    if dir.exists() && std::fs::read_dir(dir)?.next().is_some() {
        return err(format!("{} already exists and is not empty; nothing was changed", dir.display()));
    }
    let sdk = util::repo_root().to_string_lossy().replace('\\', "/");
    // The package id is the app name: there is no registry or domain behind it.
    let id = name.clone();
    let title = title_case(&name);
    let crate_name = name.replace('-', "_");
    let fill = |template: &str| -> String {
        template
            .replace("{{name}}", &name)
            .replace("{{crate}}", &crate_name)
            .replace("{{id}}", &id)
            .replace("{{title}}", &title)
            .replace("{{sdk}}", &sdk)
            .replace("{{abi}}", &format!("{}.{}", ABI.0, ABI.1))
    };
    let files: [(&str, &str); 10] = [
        ("Cargo.toml", include_str!("../templates/app/Cargo.toml.in")),
        ("build.rs", include_str!("../templates/app/build.rs.in")),
        (".cargo/config.toml", include_str!("../templates/app/cargo-config.toml.in")),
        ("stoat-app.toml", include_str!("../templates/app/stoat-app.toml.in")),
        ("sapp.manifest", include_str!("../templates/app/sapp.manifest.in")),
        ("src/main.rs", main_source),
        ("src/lib.rs", lib_source),
        ("assets/README.txt", include_str!("../templates/app/assets-readme.in")),
        ("README.md", include_str!("../templates/app/README.md.in")),
        (".gitignore", "/target\n/dist\n"),
    ];
    for (relative, template) in files {
        let path = dir.join(relative);
        std::fs::create_dir_all(path.parent().expect("file has a parent"))?;
        let mut text = fill(template);
        if relative == "sapp.manifest" {
            text = text.replace("description = A StoatOS application.", &format!("description = {description}"));
        }
        std::fs::write(&path, text)?;
    }
    // A starter icon in the StoatOS icon format (see docs/APPS.md); replace it
    // with your own 16..64 pixel RGBA image encoded the same way.
    let icon = stoat_pkg::icon::Icon::gradient(48, [250, 190, 60], [200, 90, 20]);
    std::fs::write(dir.join(stoat_pkg::icon::ICON_FILE), icon.encode().map_err(|e| format!("cannot encode the starter icon: {e}"))?)?;
    Ok(())
}

// ------------------------------------------------------------- app-build

/// Builds the project and returns its ELF.
pub fn build_project(dir: &Path, release: bool) -> Result<PathBuf> {
    let config = read_kv(&dir.join("stoat-app.toml"))?;
    let name = get(&config, "name").ok_or("stoat-app.toml has no name")?.to_string();
    if let Some(abi) = get(&config, "abi") {
        let (major, minor) = abi.split_once('.').ok_or("stoat-app.toml: abi must look like 1.12")?;
        let wanted: (u32, u32) = (major.parse()?, minor.parse()?);
        if wanted > ABI {
            return err(format!(
                "this project needs StoatOS interface {}.{} but this SDK provides {}.{}; update the StoatOS checkout (git pull) or lower `abi` in stoat-app.toml",
                wanted.0, wanted.1, ABI.0, ABI.1
            ));
        }
    }
    let sdk = PathBuf::from(get(&config, "sdk").ok_or("stoat-app.toml has no sdk path")?);
    if !sdk.join("userspace").join("linker.ld").is_file() {
        return err(format!(
            "the SDK path {} is not a StoatOS checkout (no userspace/linker.ld); fix `sdk` in stoat-app.toml",
            sdk.display()
        ));
    }
    // Missing pieces are reported by name, before a long build fails with a
    // compiler message that does not say what to do.
    for krate in ["stoat-rt", "stoat-ui", "stoat-gfx"] {
        if !sdk.join("crates").join(krate).join("Cargo.toml").is_file() {
            return err(format!(
                "the SDK at {} has no crates/{krate}: the checkout is incomplete or too old; update it (git pull) or fix `sdk` in stoat-app.toml",
                sdk.display()
            ));
        }
    }
    if let Ok(output) = Command::new("rustup").args(["target", "list", "--installed"]).output()
        && output.status.success()
        && !String::from_utf8_lossy(&output.stdout).lines().any(|l| l.trim() == crate::KERNEL_TARGET)
    {
        return err(format!(
            "the Rust target {} is not installed; StoatOS applications are built for it. Run: rustup target add {}",
            crate::KERNEL_TARGET,
            crate::KERNEL_TARGET
        ));
    }
    let target = dir.join("target");
    let mut cmd = Command::new(util::cargo());
    cmd.current_dir(dir)
        .env("CARGO_TARGET_DIR", &target)
        .env(
            "CARGO_ENCODED_RUSTFLAGS",
            "-C\x1fforce-frame-pointers=yes\x1f-C\x1frelocation-model=static\x1f-C\x1fcode-model=small\x1f--cfg\x1fgetrandom_backend=\"custom\"\x1f--cfg\x1faes_backend=\"soft\"\x1f--cfg\x1fpolyval_backend=\"soft\"\x1f--cfg\x1fpoly1305_backend=\"soft\"\x1f--cfg\x1fchacha20_backend=\"soft\"",
        )
        .env("CARGO_PROFILE_RELEASE_LTO", "false")
        .args(["build", "--target", crate::KERNEL_TARGET, "--bin", &name]);
    if release {
        cmd.arg("--release");
    }
    util::run(&mut cmd)?;
    let elf = target.join(crate::KERNEL_TARGET).join(if release { "release" } else { "debug" }).join(&name);
    let bytes = std::fs::read(&elf).map_err(|e| format!("{}: {e}", elf.display()))?;
    stoat_elf::parse(&bytes).map_err(|e| {
        format!("the built program is not a valid StoatOS executable ({e:?}); check that build.rs links the SDK linker script")
    })?;
    println!("built {} ({} KiB)", elf.display(), bytes.len() / 1024);
    Ok(elf)
}

pub fn app_build(opts: &crate::Options) -> Result<()> {
    build_project(&project_dir(opts)?, opts.release).map(|_| ())
}

// ----------------------------------------------------------- app-package

/// Reads the manifest of a project, filling the executable path and ABI.
fn project_manifest(dir: &Path) -> Result<(Manifest, String)> {
    let manifest = dir.join("sapp.manifest");
    let kv = match manifest.try_exists()? {
        true => read_kv(&manifest)?,
        false => read_kv(&dir.join("tapp.manifest"))?,
    };
    let config = read_kv(&dir.join("stoat-app.toml"))?;
    let name = get(&config, "name").ok_or("stoat-app.toml has no name")?.to_string();
    let min_abi = match get(&config, "abi") {
        Some(abi) => {
            let (major, minor) = abi.split_once('.').ok_or("stoat-app.toml: abi must look like 1.12")?;
            (major.parse()?, minor.parse()?)
        }
        None => ABI,
    };
    let manifest = Manifest {
        id: get(&kv, "id").ok_or("sapp.manifest has no id")?.to_string(),
        name: get(&kv, "name").ok_or("sapp.manifest has no name")?.to_string(),
        version: Version::parse(get(&kv, "version").ok_or("sapp.manifest has no version")?)
            .ok_or("sapp.manifest: version must look like 1.2.3")?,
        description: get(&kv, "description").unwrap_or("").to_string(),
        publisher: get(&kv, "publisher").unwrap_or("").to_string(),
        exec: format!("bin/{name}"),
        min_abi,
        capabilities: get(&kv, "capabilities")
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(String::from)
            .collect(),
        depends: get(&kv, "depends").unwrap_or("").split(',').map(str::trim).filter(|c| !c.is_empty()).map(String::from).collect(),
    };
    Ok((manifest, name))
}

fn collect_assets(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            return err(format!("{} is a symbolic link; packages contain only regular files", path.display()));
        }
        if file_type.is_dir() {
            collect_assets(root, &path, out)?;
        } else if path.file_name().is_some_and(|n| n != "README.txt") {
            let relative = path.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
            out.push((format!("share/{relative}"), std::fs::read(&path)?));
        }
    }
    Ok(())
}

/// Builds the project and writes its package; returns the package path.
pub fn package_project(dir: &Path, release: bool) -> Result<PathBuf> {
    package_project_signed(dir, release, None)
}

/// As [`package_project`], signing with the publisher key in `key` when one is
/// given. Without a key the package is written unsigned, and a StoatOS system
/// refuses to install it: only a signature from a trusted publisher installs.
pub fn package_project_signed(dir: &Path, release: bool, key: Option<&Path>) -> Result<PathBuf> {
    let (manifest, name) = project_manifest(dir)?;
    let elf = build_project(dir, release)?;
    let mut files = vec![(manifest.exec.clone(), std::fs::read(&elf)?)];
    collect_assets(&dir.join("assets"), &dir.join("assets"), &mut files)?;
    // An optional icon at the project root. It is checked here with the same
    // code the installer uses, so a bad icon is reported before anything ships.
    let icon_path = dir.join(stoat_pkg::icon::ICON_FILE);
    if icon_path.is_file() {
        let icon = std::fs::read(&icon_path)?;
        stoat_pkg::icon::Icon::parse(&icon).map_err(|e| format!("{} is not a valid icon: {e}", icon_path.display()))?;
        files.push((stoat_pkg::icon::ICON_FILE.to_string(), icon));
    }
    let unsigned = stoat_pkg::build(&manifest, &files).map_err(|e| format!("cannot build the package: {e}"))?;
    let bytes = match key {
        Some(path) => {
            let publisher = crate::trust::load_key(path)?;
            println!("publisher key: {} ({}...)", path.display(), &publisher.public_hex()[..16]);
            crate::trust::sign_with(&unsigned, &publisher)?
        }
        None => unsigned,
    };
    // The same checks the installer runs: a package that this refuses never ships.
    let package = stoat_pkg::parse(&bytes, ABI).map_err(|e| format!("the package fails validation: {e}"))?;
    let out = dir.join("dist");
    std::fs::create_dir_all(&out)?;
    let path = out.join(format!("{}-{}.sapp", manifest.id, manifest.version));
    std::fs::write(&path, &bytes)?;
    println!(
        "packaged {} {} ({}): {} files, {} KiB, sha256 {}",
        manifest.name,
        manifest.version,
        name,
        package.files.len(),
        bytes.len() / 1024,
        &stoat_pkg::hex(&package.digest)[..16]
    );
    println!("package: {}", path.display());
    match key {
        Some(_) => println!("Signed. A StoatOS system that trusts this publisher can install it."),
        None => println!("This package is UNSIGNED: StoatOS refuses to install it. Sign it with --key <publisher.key>."),
    }
    Ok(path)
}

pub fn app_package(opts: &crate::Options) -> Result<()> {
    package_project_signed(&project_dir(opts)?, opts.release, opts.package_key.as_deref()).map(|_| ())
}

// ----------------------------------------------------------- app-validate

/// What to do about each way a package can be wrong.
fn package_hint(error: &stoat_pkg::PkgError) -> &'static str {
    use stoat_pkg::PkgError::*;
    match error {
        NotAPackage => "Pass a .sapp file made by `cargo xtask app-package`.",
        Truncated | Corrupt | FileCorrupt(_) => {
            "The file is damaged. Copy or download it again, or rebuild it with `cargo xtask app-package`."
        }
        TooLarge => "Packages are limited to 24 MiB with at most 128 files of 16 MiB each; remove large assets.",
        Manifest(_) => "Fix sapp.manifest (id, name, version as 1.2.3, one key = value per line) and package again.",
        BadPath(_) => "Package paths must be relative plain names; remove links and `..` from assets/.",
        BadExecutable(_) => "Build with `cargo xtask app-build` (static x86-64, SDK linker script); a host build will not run.",
        AbiTooNew { .. } => "Lower `abi` in stoat-app.toml if you do not use the newer calls, or run a newer StoatOS.",
        Capability(_) => "Installed apps cannot be granted privileges: remove `capabilities` from sapp.manifest.",
        BadIcon(_) => "icon.tico must be 16..64 pixel RGBA in the StoatOS icon format (the generated starter shows how).",
        Unsigned => {
            "The package has no publisher signature. Sign it with `cargo xtask app-package --key <publisher.key>`; StoatOS refuses to install unsigned packages."
        }
        Untrusted => {
            "The signature does not verify against a trusted publisher key: the file was altered after signing, or it is signed by another key."
        }
    }
}

/// Checks a package with the installer's own code, without installing it.
pub fn app_validate(opts: &crate::Options) -> Result<()> {
    let path = opts.native_path.clone().ok_or("app-validate needs --path <package.sapp>")?;
    if path.is_dir() {
        return err(format!("{} is a folder; pass a .sapp file (build one with `cargo xtask app-package --path {0}`)", path.display()));
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    println!("package: {} ({} KiB)", path.display(), bytes.len().div_ceil(1024));
    let package = match stoat_pkg::parse(&bytes, ABI) {
        Ok(package) => package,
        Err(error) => {
            println!("INVALID: {error}");
            println!("hint: {}", package_hint(&error));
            return err("the package is not valid");
        }
    };
    let m = &package.manifest;
    println!("id:          {}", m.id);
    println!("name:        {} {}", m.name, m.version);
    println!("publisher:   {}", if m.publisher.is_empty() { "(none given)" } else { &m.publisher });
    println!("description: {}", m.description);
    println!("needs ABI:   {}.{} (this SDK provides {}.{})", m.min_abi.0, m.min_abi.1, ABI.0, ABI.1);
    println!("capabilities: {}", if m.capabilities.is_empty() { "none".to_string() } else { m.capabilities.join(", ") });
    println!("depends:     {}", if m.depends.is_empty() { "nothing".to_string() } else { m.depends.join(", ") });
    match package.signature {
        Some(_) => println!("signature:   ECDSA P-256 signature over the package body ({})", &stoat_pkg::hex(&package.body_digest)[..16]),
        None => println!("signature:   none (unsigned)"),
    }
    println!("files:       {} ({} KiB installed)", package.files.len(), package.total_bytes().div_ceil(1024));
    for file in &package.files {
        println!("  {:<28} {:>8} bytes  sha256 {}", file.path, file.data.len(), &stoat_pkg::hex(&file.sha256)[..12]);
    }
    let icon = package.files.iter().find(|f| f.path == stoat_pkg::icon::ICON_FILE);
    println!("icon:        {}", if icon.is_some() { "present and valid" } else { "none (the launcher shows a generic icon)" });
    println!("sha256:      {}", stoat_pkg::hex(&package.digest));
    if let Some(trust_path) = &opts.trust_file {
        let text = std::fs::read_to_string(trust_path).map_err(|e| format!("cannot read {}: {e}", trust_path.display()))?;
        let trust = stoat_pkg::TrustedPublishers::parse(&text).map_err(|e| format!("{}: {e}", trust_path.display()))?;
        match package.publisher(&trust) {
            Ok(publisher) => println!("trusted:     yes, signed by {} ({})", publisher.name, &stoat_pkg::hex(&publisher.key)[..16]),
            Err(error) => {
                println!("trusted:     NO: {error}");
                return err("the package is not signed by a trusted publisher");
            }
        }
    } else {
        println!("trusted:     not checked (pass --trust <trusted-publishers> to verify the signature)");
    }
    println!(
        "VALID: it passes the checks the installer runs (format, checksums, paths, manifest, executable, ABI, privileges, dependencies, icon)."
    );
    Ok(())
}

// --------------------------------------------------------------- app-run

pub fn app_run(opts: &crate::Options) -> Result<()> {
    let dir = project_dir(opts)?;
    let package = package_project(&dir, opts.release)?;
    let (manifest, name) = project_manifest(&dir)?;
    crate::smoke::run_app_package(
        package,
        &manifest.id,
        &name,
        opts.tcg,
        opts.memory_mib.unwrap_or(512),
        opts.data_mib.unwrap_or(128),
        opts.release,
    )
}
