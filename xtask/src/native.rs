//! Builds and deploys an application from a standalone Cargo package.
//!
//! The package is not part of the TigerOS workspace. It is compiled for the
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

    let image = crate::build_image_with_apps(
        opts.release,
        &[],
        opts.resolution,
        &[(name.clone(), deployed)],
        std::slice::from_ref(&name),
        Some("tigeros-native.img"),
    )?;
    println!("native image: {}", image.display());
    if opts.native_run {
        crate::smoke::run_native_demo(image, &name, opts.tcg, opts.memory_mib.unwrap_or(512), opts.data_mib.unwrap_or(128))?;
    } else {
        println!("run with: cargo xtask native --path {} --name {name} --run --tcg", directory.display());
    }
    Ok(())
}

fn build(directory: &Path, name: &str, release: bool) -> Result<PathBuf> {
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
