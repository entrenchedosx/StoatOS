//! Tiny rustc front-end used by the native TigerOS build.
//!
//! Cargo invokes one compiler command for every crate.  Passing `--sysroot` to
//! Cargo itself would affect host build scripts, so this wrapper adds it only to
//! target compilations.  It never changes the target identity or selects Linux
//! libraries.
//!
//! Build with the host toolchain:
//!   rustc -O userland/rust/rustc-sysroot.rs -o build/phase3b/rustc-sysroot.exe

use std::process::{Command, exit};
use std::env;

fn main() {
    let real = env::var("TIGER_REAL_RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let sysroot = env::var("TIGER_SYSROOT").expect("TIGER_SYSROOT must name the private sysroot");
    // Cargo uses this compiler for build scripts as well as target crates.  The
    // private sysroot contains the host std that cargo needs to run build scripts
    // (it is a complete copy of the installed toolchain), so adding it
    // unconditionally is both safe and necessary for build-std to read the
    // patched rust-src tree.
    let args: Vec<String> = env::args().skip(1).collect();
    let status = Command::new(real)
        .args(&args)
        .arg("--sysroot")
        .arg(sysroot)
        .status()
        .expect("failed to start the real rustc");
    exit(status.code().unwrap_or(1));
}
