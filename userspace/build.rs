use std::{env, path::PathBuf};
fn main() {
    let script = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("linker.ld");
    println!("cargo:rerun-if-changed={}", script.display());
    if env::var("TARGET").unwrap_or_default() == "x86_64-unknown-none" {
        println!("cargo:rustc-link-arg-bins=-T{}", script.display());
        println!("cargo:rustc-link-arg-bins=-zmax-page-size=0x1000");
        println!("cargo:rustc-link-arg-bins=--no-dynamic-linker");
        println!("cargo:rustc-link-arg-bins=--build-id=none");
        // TLS handshakes (big-number arithmetic for RSA and elliptic curves) need far
        // more than the default 64 KiB main stack.
        println!("cargo:rustc-link-arg-bin=tiger-browser=-zstack-size=4194304");
    }
}
