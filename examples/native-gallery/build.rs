use std::{env, path::PathBuf};

fn main() {
    // Reuse the SDK's checked linker script rather than keeping a second copy
    // that can drift from the loader contract.
    let script = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../userspace/linker.ld");
    println!("cargo:rerun-if-changed={}", script.display());
    if env::var("TARGET").unwrap_or_default() == "x86_64-unknown-none" {
        println!("cargo:rustc-link-arg-bins=-T{}", script.display());
        println!("cargo:rustc-link-arg-bins=-zmax-page-size=0x1000");
        println!("cargo:rustc-link-arg-bins=--no-dynamic-linker");
        println!("cargo:rustc-link-arg-bins=--build-id=none");
    }
}
