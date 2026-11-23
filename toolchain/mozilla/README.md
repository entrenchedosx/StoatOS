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
Rust target claim) and TigerOS adapters for Mozilla diagnostics. TigerOS libc++
is now built with `_LIBCPP_HAS_LOCALIZATION=1` over the C-locale runtime in
`userland/libc/src/locale.c`, so `<sstream>`, `<iomanip>`, the iostream operators
and the classic locale facets are real libc++ facilities. Remaining guards are
for Linux-specific diagnostics (for example page-fault counters) and the
non-`codecvt` UTF-8/UTF-16 path; the patch does not remove or fake Gecko's
formatting.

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
-j4` builds 270 real target objects (93 under `js/src`; JIT, wasm, irregexp,
frontend, gc, shell, fdlibm and mozglue) with the patched clang (`llvm-readelf`:
ELF64 x86-64 relocatable). TigerOS provides the `SA_SIGINFO`/`ucontext_t` signal
ABI with a real CR2 fault address and `sigaltstack`; `WasmSignalHandlers.cpp`
compiles with a TigerOS `mcontext` branch. Editline is disabled because there is
no termios/tty layer. libc++ is built with `_LIBCPP_HAS_LOCALIZATION=1` and a
real classic C locale, so Mozilla's `std::ostringstream`/`setprecision` code
uses the normal libc++ implementation rather than a TigerOS-specific shim.

The link produces `dist/bin/js`: a 23 MB stripped, static x86-64 ELF image at
`0x400000` (separate loadable segments, 4 KiB maximum page size). `make` still
returns 2 after the successful link because of unrelated `js-gdb.py` and host
Cargo workspace targets; the shell itself is complete.

The genuine shell is **guest-verified**, not just linked. `cargo xtask js
--release --mem 1024 --data-mib 128` boots a dedicated 66 MiB test image and
runs `/js/smoke.js` twice in two separate shell processes. Both launches pass
11 checks (22/22 total) with `--baseline-eager --ion-eager`: arithmetic,
strings, objects, arrays, closures, exceptions, GC, typed arrays,
promises/microtasks, a hot loop, and a real WebAssembly module/export call.
The shell creates its JIT runtime; no per-function optimization-status probe is
exposed, so the JIT claim is JIT-enabled execution, not introspection. Gecko,
NSS and a browser are still absent.

## XPCOM string slice (23 November 2026)

`cargo xtask xpcom-string --tcg --mem 512` builds and guest-tests the first
genuine XPCOM component. It uses the same configured object directory
(`build/ext/gecko-build/dist/include`) as the SpiderMonkey probe, plus the
patched clang/libc++ wrappers from `cargo xtask cbuild`.

The compile list is the real `xpcom/string` library list, plus the dependency
closure the link needs:

* `xpcom/string`'s `UNIFIED_SOURCES` (13 units, including `RustStringAPI.cpp`),
  `xpcom/ds/nsTArray.cpp`, `xpcom/base/nsCRTGlue.cpp`;
* the mfbt unit (`Assertions.cpp`), the six double-conversion formatting units,
  `memory/mozalloc`'s three units, and `mozglue/misc/Printf.cpp` that the layer
  references;
* the Rust `nsstring` crate, built with the native `target_os=tigeros` std and
  the vendored `encoding_rs`/`bitflags` sources, producing
  `libtiger_nsstring.a`. The archive is linked into the C++ test, whose
  `NS_ConvertUTF8toUTF16` and `NS_ConvertASCIItoUTF16` calls resolve to its
  bridge symbols.

Headers are generated exactly as Mozilla's build generates them:
`ErrorList.h` by `xpcom/base/ErrorList.py`, and the XPIDL headers
(`nsISupports.h`, `nsrootidl.h`, `nsIInputStream.h`, `nsIOutputStream.h`) by
`print_header` in `xpcom/idl-parser/xpidl/header.py` through the tracked driver

    python toolchain/mozilla/gen_xpidl_header.py \
      --srcdir build/ext/gecko-dev --outdir build/xpcom-string/include \
      -I build/ext/gecko-dev/xpcom/base -I build/ext/gecko-dev/xpcom/io \
      build/ext/gecko-dev/xpcom/base/nsISupports.idl ...

The driver needs Mozilla's build virtualenv (it provides `ply`). Headers that a
full gecko-dev checkout exports into `dist/include/mozilla` but this slice does
not build (`Logging.h`, `StaticString.h`, `ArrayIterator.h`) are copied from the
pinned tree; `dom/quota/RemoveParen.h` and `gfx/src/nsRegionFwd.h` come from the
pinned blob because the sparse checkout omits them.

`NS_ABORT_OOM` is the one symbol the slice cannot obtain from Mozilla:
`nsDebugImpl.cpp` links the XPCOM application runtime. `userland/ports/xpcomstring/oom_abort.cpp`
supplies the contract `nsDebug.h` uses for standalone builds (`MOZ_CRASH`), and
the capability docs state that nsDebugImpl is absent.

Evidence: `build/xpcom-string/{serial.log,result.txt,logs/}`; 21/21 guest
checks, no kernel fault. This is a string/array layer only — no component
manager, `nsISupports` lifecycle, XPCOM threads, widget or Gecko runtime.
