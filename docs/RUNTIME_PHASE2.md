# TigerOS 3.0 phase 2: native runtime and toolchain — what is real

Status labels used strictly: **GUEST-VERIFIED** (a program ran in the QEMU guest and the harness read its PASS lines),
**COMPILED ONLY** (built/linked on the host, never executed in the guest), **PARTIAL**, **BLOCKED**, **NOT IMPLEMENTED**.

Suite: `cargo xtask firefox-runtime [--tcg] [--mem 1024]`. The expected check names are read from the test sources
(`rt_check("<name>"`), so a deleted or unreached check fails the suite. Evidence: `build/firefox-runtime/` (serial log,
guest lines, verdict).

| Area | Status | Evidence / limit |
| --- | --- | --- |
| C cross-compilation, sysroot, headers, startup object | **GUEST-VERIFIED** (pre-existing, extended) | `cargo xtask cbuild` (clang 22.1.8 + lld, `x86_64-unknown-none-elf` freestanding, `-nostdlibinc`, no host libraries). TigerOS is *not* a registered LLVM OS: the target is the bare-metal triple plus the sysroot in `userland/libc`, with no Linux/Windows platform macros. |
| C++ cross-compilation (libc++ 22.1.8 static, no exceptions/RTTI) | **GUEST-VERIFIED** (pre-existing `cxxrt`) | Unchanged this phase. |
| Shared libraries (`-shared`, PIC, `--hash-style=sysv`) | **GUEST-VERIFIED** | `docs/DYNAMIC_LINKING.md`; `cargo xtask elf-inspect` |
| Dynamic executables, `DT_NEEDED` chain, COPY/GLOB_DAT/JUMP_SLOT/RELATIVE/64 relocations | **GUEST-VERIFIED** | `dyntest` |
| `dlopen`/`dlsym`/`dlclose`/`dlerror`, refcounting, constructors/destructors | **GUEST-VERIFIED** | `dyntest` |
| Shared-library TLS (general dynamic, per thread) | **GUEST-VERIFIED** | `dyn-tls-*`, `dlopen-tls` |
| Hostile library rejection (12 cases) | **GUEST-VERIFIED** | `reject-*` |
| `PT_INTERP` interpreter `/lib/ld-tigeros.so` | **NOT IMPLEMENTED** | The linker lives in libc by design; see DYNAMIC_LINKING.md. |
| Advisory file locks (`fcntl` records, `flock`), release on close/exit, blocking | **GUEST-VERIFIED** | `rt-posix` (ABI 1.14 `FILE_LOCK`) |
| `mkstemp`, `mkdtemp`, `pread`, `pwrite`, atomic `rename` over a file | **GUEST-VERIFIED** | `rt-posix` (`pread/pwrite` are not atomic: no positional-I/O syscall) |
| File-backed `mmap` coherent with `read`/`write`/`msync`/`fsync` across processes | **GUEST-VERIFIED** | `rt-posix` |
| SQLite | **NOT TESTED** | Locks and `fsync` exist; no SQLite build has been run. Not advertised. |
| libm (musl 1.2.5, double + float) | see `docs/LIBM.md` | `rt-libm` |
| `<fenv.h>` over MXCSR | see `docs/LIBM.md` | `rt-libm` |
| C++ exceptions, RTTI, unwinding, iostream, locale, `<filesystem>` | **NOT IMPLEMENTED** (BLOCKED, see below) | |
| Rust custom target spec `userland/rust/x86_64-unknown-tigeros.json` | **COMPILED ONLY** | `core` + `alloc` + `compiler_builtins` build and link for it (probe, `RUSTC_BOOTSTRAP=1 -Zbuild-std`); nothing executed in the guest. |
| Rust `std` for TigerOS | **NOT IMPLEMENTED** (BLOCKED, see below) | |
| NSPR 4.35 regression | see the final report in the session notes / VALIDATION.md | `cargo xtask nspr --run` |
| SpiderMonkey / Gecko | **NOT IMPLEMENTED** | Audit only; nothing compiled or run. |

## C++ exceptions and unwinding — precise blocker

The libc++ sources at the pinned LLVM tag are present (`build/ext/llvm-runtimes`: `libcxx`, `libcxxabi`, and only the
`libunwind/include` directory). A working exception runtime needs, none of which exists yet:

1. `libunwind` sources (sparse checkout must add `libunwind/src`) built for TigerOS with `_LIBUNWIND_IS_BAREMETAL` off and
   a TigerOS `dl_iterate_phdr` (or `__register_frame`) so the unwinder can find `.eh_frame`/`.eh_frame_hdr` of the
   executable *and* of every shared object (this loader exposes no program-header iteration yet).
2. Linking `.eh_frame` into every image (the linker script discards it today) and the `.gcc_except_table` LSDA sections,
   with `-funwind-tables`/exceptions enabled for user code and for libc++ (`-fexceptions -frtti`; they are off now).
3. `libcxxabi` (`cxa_exception`, `cxa_personality`, `cxa_handlers`, `private_typeinfo`, `stdlib_exception`, ...) with
   per-thread exception globals (`__cxa_get_globals`) over the existing `__thread` support.
4. libc pieces they call: `abort`, `dl_iterate_phdr`, `pthread_once`, `getenv`, `malloc` (present), `sigaction` (present).
5. Cross-shared-library throw additionally needs (1) to span loaded objects, plus keeping `.eh_frame_hdr` mapped.

None of this was attempted in this session; no claim is made. Next step: extend the sparse checkout, add
`dl_iterate_phdr` to `dlfcn.c`, and make `cbuild` produce an exceptions-enabled libc++ variant.

## Rust `std` — precise blocker

* Only the `stable` 1.99.1 toolchain is installed. `std` for a new OS requires building the standard library from
  `rust-src` (installed this session) with `-Zbuild-std`, which stable accepts only through `RUSTC_BOOTSTRAP=1`; a pinned
  nightly (or a documented bootstrap hack) must be chosen and recorded first.
* The standard library has no `tigeros` platform module. A small, reproducible patch set against the pinned
  `library/std` (and `library/unwind`, `library/panic_abort`) is required: `sys/pal/tigeros` (stdio, fs, path, env, args,
  time, thread, sync futex, thread-local, random via `GETRANDOM`, net over the socket syscalls, process via `SPAWNV`,
  `os_str`, `alloc` via libc `malloc`), plus the `cfg(target_os = "tigeros")` arms and a `libc`-crate equivalent
  (`rust-lang/libc` has no TigerOS bindings, so a vendored shim is needed as well).
* `panic = "abort"` is fixed in the target spec; unwinding panics depend on the C++/libunwind work above.
* The target spec is real and used: `core` and `alloc` build for it. A `no_std` program is **not** reported as a `std`
  port, and no Rust program has been run in the guest this session.

## Mozilla readiness (audit only)

* `docs/FIREFOX_PORT.md` records the NSPR 4.35 result and that Firefox 52.9 ESR was a dead end. No Mozilla source was
  compiled in this session; modern SpiderMonkey needs C++17/20 with exceptions disabled but RTTI enabled in some
  modules, `libm`, `pthread`, `mmap`/`mprotect` JIT (verified in phase 1), Rust (`mozglue` `qcms`, `encoding_rs`,
  `neqo`), `dl_iterate_phdr` for crash/unwind tables, and a Python 3 `mach` build with a host clang. The host
  toolchain blocker from phase 1 (Python 2 / autoconf 2.13) applies only to old ESRs and is avoided by targeting a
  current release.
* The loader now provides what NSPR's `prlink.c` needs (`dlopen`/`dlsym`), but NSPR's guest tests were not
  re-linked against it in this session.
