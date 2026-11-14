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
`--disable-rust` option; when disabled, `js/src/rust` is removed from the build
graph and the shell links the separately built `libjsrust.a` through `OS_LIBS`
(a prebuilt-archive probe, not a claim that cargo ran). `mozglue-static` uses
the in-tree `mozbuild` crate so its build script can find `config.status`. The
patch also carries an interim `x86_64-unknown-tigeros` Rust triple (not a native
Rust target claim) and TigerOS guards for Mozilla's diagnostic ostream paths. The guards exist because the TigerOS libc++ currently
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

`sh build/gecko-configure.sh` completes `js/src/configure` and writes
`config.status`. Besides the patched clang and TigerOS sysroot it now:

- builds `toolchain/mozilla/host-nsinstall.c` into `build/host-tools/` and uses
  it as the host `nsinstall`. With `--host=TigerOS` Mozilla would cross-link
  `nsinstall.c` as a TigerOS ELF that Windows cannot execute; a WINNT host build
  instead requires ATL/MFC headers that this machine lacks. The launcher runs
  Mozilla's own `config/nsinstall.py` with the mozbuild virtualenv Python.
- applies `_build_manifests/install/dist_include` with Mozilla's
  `process_install_manifest` action, so `dist/include/mozilla` (mfbt) and the js
  headers exist before compilation. The standalone `export` target alone leaves
  only a handful of headers installed.

`libjsrust.a` is built separately from the interim Rust std, with
`CARGO_TARGET_DIR` inside the object directory so `mozbuild` finds
`config.status`:

    cd build/ext/gecko-dev/js/src/rust
    RUSTC_BOOTSTRAP=1 \
    AR="C:/Program Files/LLVM/bin/llvm-ar.exe" \
    CARGO_TARGET_DIR="$PWD/build/ext/gecko-build/rust-target" \
    CC="... clang --target=x86_64-unknown-tigeros --sysroot=..." \
    CXX="... clang++ --target=x86_64-unknown-tigeros --sysroot=..." \
    cargo build --release -Z build-std=std,panic_abort -Zjson-target-spec \
      --target userland/rust/x86_64-unknown-tigeros-std.json

The resulting 10.1 MB archive is copied to
`build/tigeros-sysroot/usr/lib/libjsrust.a`, where `OS_LIBS += ["-ljsrust"]`
links it into the shell.

With that archive and the header export in place, `make -C build/ext/gecko-build
-j4` compiles 93 real SpiderMonkey objects with the patched clang
(`llvm-readelf`: ELF64 x86-64 relocatable). TigerOS now provides a real
`SA_SIGINFO`/`ucontext_t` signal ABI (kernel `SignalFrame` extended with
`siginfo_t` and a writable register context; libc types and `REG_*` indices),
so `WasmSignalHandlers.cpp` compiles with a TigerOS `mcontext` branch; the
guest `sigtest` exercises the new handler form. Editline is disabled for
TigerOS because there is no termios/tty layer.

The build currently stops in `mozglue/misc/decimal/moz-decimal-utils.h`, which
uses `std::ostringstream` and `std::setprecision`; TigerOS libc++ is built with
`_LIBCPP_HAS_LOCALIZATION=0`, so the stringstream types are undefined. No `js`
shell was linked and no Mozilla code has executed in TigerOS.

This is a **compiled-object milestone**, not a SpiderMonkey port. The next real
blockers are libc++ localization/iostream support (stringstream diagnostics),
the rest of the object set, the final ELF link and guest runtime bring-up.
