//! Kernel build script: wires in the linker script and exports build metadata
//! (shown in Tiger About and `uname`-style output) as compile-time environment
//! variables. Nothing time-dependent is embedded so builds stay reproducible.

use std::path::PathBuf;
use std::process::Command;
use std::{env, fs};

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let target = env::var("TARGET").unwrap_or_default();

    // The linker script only applies to the freestanding kernel target; host
    // `cargo check` runs of this crate must not receive it.
    if target == "x86_64-unknown-none" {
        let script = manifest_dir.join("linker.ld");
        println!("cargo:rerun-if-changed={}", script.display());
        println!("cargo:rustc-link-arg-bins=-T{}", script.display());
        println!("cargo:rustc-link-arg-bins=-zmax-page-size=0x1000");
        // Relocatable PIE: Limine applies the relative relocations and, when
        // enabled in limine.conf, a random KASLR slide. No interpreter: the
        // kernel is still a static image with a PT_DYNAMIC relocation table.
        println!("cargo:rustc-link-arg-bins=-pie");
        println!("cargo:rustc-link-arg-bins=--no-dynamic-linker");
    }

    let (git, dirty) = git_state(&manifest_dir);
    println!("cargo:rustc-env=TIGEROS_GIT_COMMIT={git}");
    println!("cargo:rustc-env=TIGEROS_GIT_DIRTY={}", if dirty { "dirty" } else { "clean" });
    println!("cargo:rustc-env=TIGEROS_RUSTC={}", rustc_version());
    println!("cargo:rustc-env=TIGEROS_PROFILE={}", env::var("PROFILE").unwrap_or_else(|_| "unknown".into()));
    println!("cargo:rustc-env=TIGEROS_TARGET={target}");

    if let Some(root) = manifest_dir.parent() {
        let head = root.join(".git").join("HEAD");
        if head.exists() {
            println!("cargo:rerun-if-changed={}", head.display());
            // Follow a symbolic ref so a new commit on the branch triggers a rebuild.
            if let Ok(text) = fs::read_to_string(&head)
                && let Some(reference) = text.trim().strip_prefix("ref: ")
            {
                let ref_path = root.join(".git").join(reference);
                if ref_path.exists() {
                    println!("cargo:rerun-if-changed={}", ref_path.display());
                }
            }
        }
    }
    println!("cargo:rerun-if-changed=build.rs");
}

fn git_state(dir: &PathBuf) -> (String, bool) {
    let run = |args: &[&str]| -> Option<String> {
        let out = Command::new("git").args(args).current_dir(dir).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let hash = run(&["rev-parse", "--short=10", "HEAD"]).filter(|s| !s.is_empty());
    let dirty = run(&["status", "--porcelain"]).map(|s| !s.is_empty()).unwrap_or(false);
    (hash.unwrap_or_else(|| "unversioned".into()), dirty)
}

fn rustc_version() -> String {
    let rustc = env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    Command::new(rustc)
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".into())
}
