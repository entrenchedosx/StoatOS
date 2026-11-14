# Mozilla TigerOS target rules

Pinned probe: `mozilla/gecko-dev` commit `5836a062726f715fda621338a17b51aff30d0a8c`
(2025-07-08). The checkout is ignored at `build/ext/gecko-dev`; its sparse set
contains `js/src`, `js/public`, `mfbt`, `config`, `build`, `python`,
`third_party/python` and `testing/mozbase`.

Apply `0001-tigeros-target.patch` after checking out the pinned commit, then
apply the SpiderMonkey probe patch:

    git -C build/ext/gecko-dev apply \
      ../../../toolchain/mozilla/0001-tigeros-target.patch
    git -C build/ext/gecko-dev apply \
      ../../../toolchain/mozilla/0002-spidermonkey-configure-and-ostream.patch

`0001` adds:

- `build/autoconf/config.sub`: accepts `tigeros*` as an OS component.
- `build/moz.configure/init.configure`: canonicalises it to the distinct
  `TigerOS` OS and kernel. It is not Linux, FreeBSD or an unknown bare-metal OS.
- `python/mozbuild/mozbuild/configure/constants.py`: adds `TigerOS` to the `OS`
  and `Kernel` enums and maps the compiler's `__TigerOS__` predefine.

`0002` is the reproducible SpiderMonkey probe patch. It adds an explicit
`--disable-rust` option, an interim `x86_64-unknown-tigeros` Rust triple for the
probe (not a native Rust target claim), and TigerOS guards for Mozilla's
diagnostic ostream paths. The guards exist because the TigerOS libc++ currently
sets `_LIBCPP_HAS_LOCALIZATION=0`: `<sstream>`, the iostream operators and
`<codecvt>` are unavailable. The patch does not remove or fake Gecko's real
formatting; it disables diagnostic printing and uses the existing non-`codecvt`
UTF-8/UTF-16 fallback.

The compiler side must be the patched clang from `toolchain/llvm`; an unpatched
clang maps `--target=x86_64-tigeros` to an unknown kernel and configure stops
with `Target C compiler target kernel (unknown) does not match --target kernel
(TigerOS)`. That is a real target mismatch, not a source-level Mozilla error.

Configure probe (run from a disposable object directory):

    PYTHON3=python sh build/ext/gecko-dev/js/src/configure \
      --target=x86_64-unknown-tigeros --host=x86_64-unknown-tigeros \
      --disable-jemalloc --without-intl-api --disable-shared-js \
      --disable-tests --enable-optimize --disable-debug \
      CC="$PWD/build/llvm-build/bin/clang --target=x86_64-unknown-tigeros" \
      CXX="$PWD/build/llvm-build/bin/clang++ --target=x86_64-unknown-tigeros"

`cargo xtask firefox-target` checks the config.sub/mozbuild side without
claiming that configure or SpiderMonkey compilation succeeded.

## Current probe result (14 November 2026)

`sh build/gecko-configure.sh` (the local driver using the patched clang,
TigerOS sysroot, zlib/pkg-config and wrappers) completes `js/src/configure` and
writes `config.status`. It passes `--disable-rust`; the Rust probe therefore
uses the explicit interim target identity and does not execute `cargo`.

A first `make -C build/ext/gecko-build/js/src -j8` compiled 76 real SpiderMonkey
objects with the patched clang. `llvm-readelf` reports ELF64 x86-64 relocatable
objects; `Interpreter.o` is 11 MiB. The build then reached the Rust/cargo step,
where the probe stops because the native TigerOS Rust PAL is not implemented.
After a later clean configure regenerated the object directory, a partial
rebuild produced 21 objects and stopped at `Unified_cpp_js_src22.o` with no
captured compiler diagnostic. No `js` shell was linked and no Mozilla code has
executed in TigerOS.

This is a **compiled-object milestone**, not a SpiderMonkey port. The remaining
build blockers are the native Rust PAL, libc++ localization/iostream support (or
permanent TigerOS Mozilla patches), a complete generated-header export step, and
the final ELF link/runtime bring-up.
