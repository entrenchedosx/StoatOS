use std::{env, path::PathBuf};
fn main() {
    let script = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("linker.ld");
    println!("cargo:rerun-if-changed={}", script.display());
    if env::var("TARGET").unwrap_or_default() == "x86_64-unknown-none" {
        println!("cargo:rustc-link-arg-bins=-T{}", script.display());
        println!("cargo:rustc-link-arg-bins=-zmax-page-size=0x1000");
        println!("cargo:rustc-link-arg-bins=--no-dynamic-linker");
        println!("cargo:rustc-link-arg-bins=--build-id=none");
        // Full RELRO (bind now, then the kernel makes PT_GNU_RELRO read-only).
        println!("cargo:rustc-link-arg-bins=-zrelro");
        println!("cargo:rustc-link-arg-bins=-znow");
        // TLS handshakes (big-number arithmetic for RSA and elliptic curves) need far
        // more than the default 64 KiB main stack. The size reaches PT_GNU_STACK
        // through the `.stack` section in linker.ld; `-z stack-size=` alone is
        // ignored by lld when the script defines the segment explicitly.
        println!("cargo:rustc-link-arg-bin=tiger-browser=--defsym=__stack_size=524288");
        // FreeType's rasteriser recurses through the outline decomposition; the
        // demo uses the loader's full 512 KiB stack for the same reason.
        if env::var_os("CARGO_FEATURE_SHAPED_NOTES").is_some() {
            println!("cargo:rustc-link-arg-bin=tiger-notes-text=--defsym=__stack_size=524288");
            // Link arguments must come from the package that owns the binary:
            // a dependency's build script cannot add link inputs to a dependent
            // executable. `xtask` builds these three inputs for the target and
            // passes their directory in the environment.
            println!("cargo:rerun-if-env-changed=TIGEROS_TEXT_NATIVE_DIR");
            let native = PathBuf::from(
                env::var("TIGEROS_TEXT_NATIVE_DIR").expect("TIGEROS_TEXT_NATIVE_DIR must name the native text build directory"),
            );
            for name in ["libtigertext.a", "libharfbuzz.a", "libfreetype.a", "libcxx.a", "libc.a"] {
                let path = native.join(name);
                assert!(path.is_file(), "native text input missing: {}", path.display());
                println!("cargo:rustc-link-arg-bin=tiger-notes-text={}", path.display());
            }
        }
    }
}
