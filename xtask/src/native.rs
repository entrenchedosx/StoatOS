//! Builds and deploys an application from a standalone Cargo package.
//!
//! The package is not part of the StoatOS workspace. It is compiled for the
//! freestanding target with the same low-address code model and linker script
//! as the built-in programs, then added to a boot image together with
//! `/etc/startup-apps` so the kernel launches it after the system boots.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::util::{self, Result, err};

pub fn run(opts: &crate::Options) -> Result<()> {
    let directory = opts.native_path.as_ref().ok_or("native needs --path <app-directory>")?;
    let directory = if directory.is_absolute() { directory.clone() } else { util::repo_root().join(directory) };
    if !directory.join("Cargo.toml").is_file() {
        return err(format!("no Cargo.toml in {}", directory.display()));
    }
    let name = opts
        .native_name
        .clone()
        .or_else(|| directory.file_name().map(|n| n.to_string_lossy().into_owned()))
        .ok_or("cannot derive the app name; pass --name")?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return err(format!("invalid app name {name:?}"));
    }
    let elf = build(&directory, &name, opts.release)?;
    let deployed = util::build_dir().join("apps").join(format!("{name}.elf"));
    std::fs::create_dir_all(deployed.parent().expect("app output parent"))?;
    std::fs::copy(&elf, &deployed)?;
    println!("native ELF: {}", deployed.display());

    let resources = opts.native_assets.as_ref().map(|path| asset_files(path, &name)).transpose()?.unwrap_or_default();
    deployment_manifest(&name, &deployed, &resources)?;
    let image = crate::build_image_with_resources(
        opts.release,
        &[],
        opts.resolution,
        &[(name.clone(), deployed)],
        std::slice::from_ref(&name),
        Some("stoatos-native.img"),
        &resources,
    )?;
    println!("native image: {}", image.display());
    if opts.native_run {
        crate::smoke::run_native_demo(image, &name, opts.tcg, opts.memory_mib.unwrap_or(512), opts.data_mib.unwrap_or(128))?;
    } else {
        println!("run with: cargo xtask native --path {} --name {name} --run --tcg", directory.display());
    }
    Ok(())
}

pub(crate) fn build(directory: &Path, name: &str, release: bool) -> Result<PathBuf> {
    let target = util::repo_root().join("target").join("native");
    let mut cmd = Command::new(util::cargo());
    cmd.current_dir(util::repo_root())
        .env("CARGO_TARGET_DIR", &target)
        // The target's precompiled core uses the kernel code model; external
        // apps must use the low-address userspace model instead.
        .env("CARGO_ENCODED_RUSTFLAGS", "-C\x1fforce-frame-pointers=yes\x1f-C\x1frelocation-model=static\x1f-C\x1fcode-model=small")
        .env("CARGO_PROFILE_RELEASE_LTO", "false")
        .env("CARGO_PROFILE_RELEASE_DEBUG", "false")
        .env("CARGO_PROFILE_DEV_DEBUG", "false")
        .args(["build", "--manifest-path"])
        .arg(directory.join("Cargo.toml"))
        .args(["--target", crate::KERNEL_TARGET, "--bin", name]);
    if release {
        cmd.arg("--release");
    }
    util::run(&mut cmd)?;
    let profile = if release { "release" } else { "debug" };
    let elf = target.join(crate::KERNEL_TARGET).join(profile).join(name);
    if !elf.is_file() {
        return err(format!("external app ELF missing: {}", elf.display()));
    }
    Ok(elf)
}

/// Builds the genuine StoatMC portable component against the StoatOS SDK. The
/// normal image is launcher-driven; --run adds a boot-time validation launch.
pub fn stoatmc(opts: &crate::Options) -> Result<()> {
    ensure_game_toolchain()?;
    if let Some(path) = &opts.existing_image {
        if !opts.native_run {
            return err("stoatmc --existing-image requires --run");
        }
        let image = if path.is_absolute() { path.clone() } else { util::repo_root().join(path) };
        return crate::smoke::run_native_game(image, opts.tcg, opts.memory_mib.unwrap_or(1024), opts.data_mib.unwrap_or(128));
    }
    let directory = util::repo_root().join("examples/stoatmc-native");
    let assets = opts.native_assets.clone().unwrap_or_else(|| util::build_dir().join("stoatmc-assets"));
    if opts.native_assets.is_none() && !assets.join("manifest.json").is_file() {
        prepare_stoatmc(&assets)?;
    }
    let resources = asset_files(&assets, "stoatmc")?;
    if resources.is_empty() {
        return err("StoatMC asset pack is empty; prepare build/stoatmc-assets first");
    }
    let elf = build(&directory, "stoatmc", opts.release)?;
    let deployed = util::build_dir().join("apps/stoatmc.elf");
    std::fs::create_dir_all(deployed.parent().expect("app output"))?;
    std::fs::copy(elf, &deployed)?;
    let name = String::from("stoatmc");
    deployment_manifest(&name, &deployed, &resources)?;
    let startup = if opts.native_run { vec![name.clone()] } else { Vec::new() };
    let image = crate::build_image_with_resources(
        opts.release,
        &[],
        opts.resolution,
        &[(name, deployed)],
        &startup,
        Some("stoatos-stoatmc.img"),
        &resources,
    )?;
    println!("StoatMC native image: {}", image.display());
    if opts.native_run {
        crate::smoke::run_native_game(image, opts.tcg, opts.memory_mib.unwrap_or(1024), opts.data_mib.unwrap_or(128))?;
    } else {
        println!("StoatMC installed in the application launcher; game assets at /share/stoatmc");
    }
    Ok(())
}

/// Stable is an installed alias on the verified host, so pin its actual
/// compiler identity explicitly without asking rustup to fetch another alias.
fn ensure_game_toolchain() -> Result<()> {
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = Command::new(rustc).args(["--version", "--verbose"]).output()?;
    let version = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() || !version.lines().any(|line| line == "release: 1.99.1") {
        return err(format!(
            "StoatMC native builds require the validated Rust 1.99.1 compiler; found {}. Select that installed toolchain or explicitly revalidate a newer compiler before updating this gate.",
            version.lines().next().unwrap_or("no compiler version")
        ));
    }
    Ok(())
}

/// Expensive world generation is scoped to the game workflow and only runs
/// when a prepared scene is absent. Existing exports and player files survive.
fn prepare_stoatmc(output: &Path) -> Result<()> {
    let root = util::repo_root();
    let resources = root.join("horizon-source/.local/horizon-client/26.3");
    let mut directory = util::build_dir().join("stoatmc-export");
    let complete = |dir: &Path| ["world.bin", "world.json", "core-oracle.bin"].iter().all(|file| dir.join(file).is_file());
    if !complete(&directory) {
        // A failed earlier preparation may have left partial output. The
        // exporter intentionally refuses to replace it; choose a fresh path.
        let mut attempt = 1;
        while directory.exists() {
            attempt += 1;
            directory = util::build_dir().join(format!("stoatmc-export-prepare{attempt}"));
        }
        util::run(
            Command::new(util::cargo())
                .current_dir(&root)
                .env("CARGO_TARGET_DIR", root.join("target/stoatmc-export"))
                .args(["run", "--offline", "--manifest-path"])
                .arg(root.join("tools/stoatmc-export/Cargo.toml"))
                .arg("--")
                .arg(&resources)
                .arg(directory.join("world.bin"))
                .args(["1337", "2", "0", "0"]),
        )?;
    }
    let python = std::env::var_os("STOATOS_PYTHON").unwrap_or_else(|| if cfg!(windows) { "python".into() } else { "python3".into() });
    util::run(
        Command::new(python)
            .current_dir(&root)
            .arg(root.join("tools/package_stoatmc.py"))
            .arg("--resources")
            .arg(resources)
            .arg("--world")
            .arg(directory.join("world.bin"))
            .arg("--output")
            .arg(output),
    )?;
    Ok(())
}

/// Records exactly which independent executable and asset bytes were packaged.
fn deployment_manifest(name: &str, elf: &Path, resources: &[(String, Vec<u8>)]) -> Result<()> {
    let mut manifest = format!("{}  /bin/{name}.elf\n", util::sha256_hex(&std::fs::read(elf)?));
    for (path, bytes) in resources {
        manifest.push_str(&format!("{}  {path}\n", util::sha256_hex(bytes)));
    }
    let path = util::build_dir().join("apps").join(format!("{name}-deployment.sha256"));
    std::fs::write(&path, manifest)?;
    println!("application deployment hashes: {}", path.display());
    Ok(())
}

/// A selected asset directory is packaged deterministically and cannot escape
/// through symlinks or junctions. It never follows the original game's save dirs.
fn asset_files(directory: &Path, name: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let directory = if directory.is_absolute() { directory.to_path_buf() } else { util::repo_root().join(directory) };
    let root = directory.canonicalize().map_err(|e| format!("asset directory {}: {e}", directory.display()))?;
    let mut files = Vec::new();
    asset_walk(&root, &root, &format!("/share/{name}"), &mut files)?;
    Ok(files)
}

fn asset_walk(root: &Path, directory: &Path, prefix: &str, files: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    let mut entries = std::fs::read_dir(directory)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let resolved = path.canonicalize()?;
        if !resolved.starts_with(root) || resolved != path || entry.file_type()?.is_symlink() {
            return err(format!("asset path escapes its pack or is a symlink: {}", path.display()));
        }
        if entry.file_type()?.is_dir() {
            asset_walk(root, &resolved, prefix, files)?;
        } else if entry.file_type()?.is_file() {
            let relative = resolved.strip_prefix(root)?.to_str().ok_or("asset paths must be valid UTF-8")?.replace('\\', "/");
            let destination = format!("{prefix}/{relative}");
            if destination.len() > 255 {
                return err(format!("asset path exceeds the application ABI: {destination}"));
            }
            files.push((destination, std::fs::read(resolved)?));
        } else {
            return err(format!("unsupported asset file: {}", path.display()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn asset_pack_preserves_bytes_and_sorted_nested_paths() {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!("stoat-assets-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(root.join("z.bin"), [0, 255, 3]).unwrap();
        std::fs::write(root.join("nested/a.txt"), b"real asset").unwrap();
        let files = asset_files(&root, "game").unwrap();
        assert_eq!(
            files,
            vec![(String::from("/share/game/nested/a.txt"), b"real asset".to_vec()), (String::from("/share/game/z.bin"), vec![0, 255, 3]),]
        );
        // Every created path is directly beneath the unique temporary root.
        std::fs::remove_file(root.join("nested/a.txt")).unwrap();
        std::fs::remove_file(root.join("z.bin")).unwrap();
        std::fs::remove_dir(root.join("nested")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
