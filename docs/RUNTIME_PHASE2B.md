# TigerOS 3.0 phase 2B: C++ ABI, Rust std and application runtime

Status labels: **GUEST-VERIFIED**, **COMPILED ONLY**, **PARTIAL**, **BLOCKED**, **NOT IMPLEMENTED**.
All guest checks below were produced by `cargo xtask firefox-runtime --tcg --mem 1024`
and read from the guest serial log; the host does not mark a check passed unless the
guest printed `rt: PASS`.

## C++ exceptions and RTTI — GUEST-VERIFIED

`libcxx.a` now contains the pinned LLVM 22.1.8 libc++abi, libunwind and libc++:

- libc++abi: exception allocation, `__cxa_throw`/`begin/end_catch`, personality,
  guards, thread exit hooks, `private_typeinfo`, demangler, `stdlib_exception`,
  `stdlib_stdexcept`, `stdlib_typeinfo`.
- libunwind: DWARF unwind, register save/restore, `dl_iterate_phdr` discovery.
- libc++: built with `LIBCXX_BUILDING_LIBCXXABI` so it does not define a second
  `std::terminate`/new-handler implementation.
- Every C++ source is compiled with `-fexceptions -frtti -funwind-tables`; the
  linked ELF keeps `.gcc_except_table`, `.eh_frame` and `PT_GNU_EH_FRAME`.
- libunwind's C sources (`UnwindLevel1.c`) are built with `-funwind-tables`.
  Without that, the first `__unw_step` over `_Unwind_RaiseException` has no FDE
  and phase 1 ends before any user personality runs.
- Static executables are linked with lld's default layout at `0x400000`, so the
  ELF header and phdr table are inside the first LOAD segment. The previous custom
  script left them unmapped; `dl_iterate_phdr` reported zero phdrs and exceptions
  were uncaught.

Guest checks: `cxx-int-throw-catch`, `cxx-basic-throw-catch`,
`cxx-stack-unwind-recursive`, `cxx-destructor-runs-during-unwind`,
`cxx-nested-try-catch-and-rethrow`, `cxx-typeid-runtime-type`,
`cxx-dynamic-cast`, `cxx-std-containers`, `cxx-four-threads-mutex`,
`cxx-thread-local-storage`, `cxx-dl-iterate-phdr`.

Cross-DSO (`libcxxthrow.so`): `cxx-exception-across-shared-library`,
`cxx-catch-rethrow-inside-shared-library`, `cxx-shared-library-dlopen`,
`cxx-exception-through-dlsym`, `cxx-dladdr-shared-object` — all **GUEST-VERIFIED**.

## Dynamic linker — PARTIAL

Added `dl_iterate_phdr` (main executable from its mapped headers, every DSO from
its copied phdrs), `struct dl_phdr_info`, `link.h`/`elf.h`, and `dladdr` over each
object's dynamic symbol table. Exceptions rely on both APIs in the guest.

Still absent: symbol versioning, GNU hash, separate `PT_INTERP` interpreter,
`RTLD_NEXT`, `dlmopen`, and a general dependency graph beyond the existing
`DT_NEEDED` handling. The in-process loader remains the architecture; modern
Mozilla should not assume full glibc `ld.so` behaviour.

## Rust std — PARTIAL (Linux-ABI PAL), guest execution GUEST-VERIFIED

The custom `x86_64-unknown-tigeros` target previously had `core`/`alloc` only.
`userland/rust/x86_64-unknown-tigeros-std.json` builds real `std` with
`cargo -Z build-std=std,panic_abort` from the installed `rust-src`. The target
selects std's Linux PAL (`os = linux`); `userland/rust/linux_shim.c` provides the
Linux-ABI names/layouts that PAL needs on TigerOS:

- `stat64`/`fstat64` translation to the Linux x86_64 layout, `open64`, `lseek64`,
  `mmap64`;
- `__errno_location`, `__xpg_strerror_r`, `realpath`, `readlink`;
- `gettid` and futex through TigerOS syscall 49/50/51; `statx` reports `ENOSYS`
  so std falls back to `stat64`;
- `getauxval(AT_PAGESZ)`, `sigaltstack`, `pause`, `pthread_setname_np`;
- `pthread_getattr_np` deliberately fails so std does not invent stack bounds.

`xtask` compiles the shim, creates the empty `-lgcc_s/-lpthread/...` archives,
links the TigerOS `crt0.o`, libc, libc++ and a separately compiled C FFI object,
and patches ELF OS/ABI from GNU/Linux (3) to System V (0). This is a Linux-ABI
platform layer, not yet a native `sys/pal/tigeros`; a native PAL remains required
for full target parity, and `RUSTC_BOOTSTRAP=1` is still needed with the pinned
stable toolchain.

Guest checks: `rust-four-threads-mutex`, `rust-filesystem-write-read`,
`rust-filesystem-metadata`, `rust-c-ffi`, `rust-std-exit` — **GUEST-VERIFIED**.

## SQLite — GUEST-VERIFIED (single boot)

Upstream SQLite 3.46.1 amalgamation (`sqlite-amalgamation-3460100.zip`) is built
with `SQLITE_OS_UNIX=1`, threads, WAL and loadable extensions disabled, and linked
with `rt-sqlite`. Guest checks: `sqlite-open`, `sqlite-create-table`,
`sqlite-insert-commit`, `sqlite-query-in-transaction`, `sqlite-rollback`,
`sqlite-integrity-check`, `sqlite-write-lock-contention`,
`sqlite-reopen-sees-committed-rows`, `sqlite-database-file-persisted`.

Persistence across a real reboot has **not** been verified; the runtime suite
recreates its data image, so SQLite durability across reboot remains **PARTIAL**.

Fetch command (the source tree is ignored under `build/`):

    mkdir -p build/ext/sqlite
    curl -L -o build/ext/sqlite/sqlite.zip \
      https://www.sqlite.org/2024/sqlite-amalgamation-3460100.zip
    unzip -q build/ext/sqlite/sqlite.zip -d build/ext/sqlite

`cargo xtask firefox-runtime` fails explicitly if that tree is absent.

## Mozilla — historical probe (superseded by Phase 2E)

A modern probe used `mozilla/gecko-dev` commit `5836a062726f715fda621338a17b51aff30d0a8c`
(2025-07-08), sparse-checked out to `js/src`, `js/public`, `mfbt`, `config`,
`build`, `python` and `third_party/python` (about 583 MiB). This section records
the Phase 2B state only. Phase 2E later compiled 270 objects, linked the genuine
shell and executed JavaScript in the guest (`cargo xtask js`, 22/22 checks); see
`FIREFOX_REQUIREMENTS.md` and `VALIDATION.md`.

Exact configure sequence on the host:

1. Unpatched `build/autoconf/config.sub` rejects `x86_64-unknown-tigeros`:
   `Invalid configuration ... OS 'tigeros' not recognized`.
2. After adding `tigeros*` to `config.sub`, `build/moz.configure/init.configure`
   rejects it: `Unknown OS: tigeros`.
3. After adding a canonical `TigerOS` branch there, mozbuild rejects the value:
   `'TigerOS' is not a valid value for Kernel` (the `OS` and `Kernel` enums and
   their preprocessor tables in `mozbuild/configure/constants.py` need entries).
4. With those local probe entries added, configure reaches the compiler check and
   stops with `Target C compiler target kernel (unknown) does not match --target
   kernel (TigerOS)`: clang maps `--target=x86_64-tigeros` but does not predefine
   `__TigerOS__`, and the TigerOS freestanding target is `x86_64-unknown-none-elf`,
   not the `x86_64-tigeros` triple Gecko derives.

So the first real port task is a supported clang target triple and predefined OS
macro (plus matching Rust target plumbing), not a source-level compile fix. These
changes were made only in the ignored `build/ext/gecko-dev` probe tree and are not
part of the TigerOS commit. The Rust `std` and C++ ABI requirements above were not
reached. NSPR 4.35 remains the genuine Mozilla C library exercised by the existing
`nspr` gate.

## Regression evidence

- `cargo xtask lint` — PASS.
- `cargo xtask test` — PASS.
- `cargo xtask firefox-runtime --tcg --mem 1024` — PASS, 7 programs, 125 checks.
- `cargo xtask bootlimit` — PASS, 7 checks, including the 128 MiB budget image.
- `cargo xtask ctest --tcg` — PASS, 63 checks over two boots (512 MiB test image;
  `rt-cxx` is excluded from this image so its exception tables do not consume the
  128 MiB base payload budget; the runtime suite still runs it at 1024 MiB).
- `cargo xtask nspr --run --tcg` — PASS, 28 checks, genuine Mozilla NSPR 4.35.
- `cargo xtask apps --tcg` — PASS, 52 checks (install, launch, update, uninstall,
  reboot persistence).
- `cargo xtask browser --tcg` — PASS, 59 checks (HTTP/HTTPS, certificates,
  redirect, profile persistence, relaunch).
- `cargo xtask nettest --tcg` — PASS, 7 checks (ICMP, DNS, TCP, HTTP).
- `cargo xtask ux --tcg` — PASS, 135 checks.
- `cargo xtask diskfull --tcg` — PASS, 30 checks.
- `cargo xtask disk-fault --tcg` — PASS, 151 checks.
- `cargo xtask gui-fault --tcg` — 47 checks; first run timed out waiting for the
  stress probe's child window under Full Glass (20 s), clean retry passed 47/47.
  This is TCG timing, not an ABI failure; it remains a flaky gate.
- `cargo xtask smoke --mem 128 --tcg --release` — 78 checks, 1 failure: the
  second-boot persistence scenario timed out waiting for `userspace: verified`
  (kernel diagnostic: workers/fault/GUI/platform true, `preemption=Unfair`);
  the desktop itself booted.
- `cargo xtask smoke --mem 128 --tcg` (debug kernel) — Limine does not load the
  debug boot payload at 128 MiB (no kernel serial output). Release boots.
- `smoke02`, `interactions` and `bootstress` were not run in this pass.

## Outstanding phase 2 blockers

1. Native Rust `std` PAL rather than the Linux-ABI shim; remove reliance on
   `RUSTC_BOOTSTRAP=1` with a pinned toolchain or recorded source patch set.
2. Loader symbol versioning/GNU hash/`PT_INTERP` decision and constructor/destructor
   ordering beyond the current in-process model.
3. SQLite durability across a real reboot and cross-process locking tests.
4. ~~A first-class clang target triple and OS predefine for TigerOS, then Gecko
   configure support (`config.sub`, mozbuild OS/Kernel enums) and an actual
   SpiderMonkey/Gecko build and execution.~~ Done for the standalone
   SpiderMonkey shell in Phase 2E; full Gecko embedding remains open.
5. Remaining regression work: `smoke02`, `interactions`, `bootstress`, the
   second-boot 128 MiB smoke timeout, and the debug-kernel 128 MiB payload.
