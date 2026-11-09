# Native browser port (0.9)

**Outcome of this work: the browser is BLOCKED. No Chromium, Firefox or other browser engine runs on TigerOS, no
browser is installed, and no web page has been rendered.** Nothing here should be read as a browser. What was built are
the runtime foundations a browser port needs first, each with a guest test, and an exact account of what stands between
TigerOS and Chromium. Status words: **WORKING AND GUEST-VERIFIED**, **COMPILES BUT NOT RUNNING**, **PARTIAL**,
**NOT IMPLEMENTED**, **BLOCKED**.

## 1. Which browser, which revision

* **Chosen target: Chromium** (the brief's preference). Not switched to Firefox or anything smaller; a different engine
  would need your approval first.
* **Upstream revision (not downloaded):** Chromium **157.0.8103.50**, the current Stable release on the Linux channel
  according to the official release feed (`chromiumdash.appspot.com/fetch_releases`, read 2026-11-09). Source commit
  `049750111b1e5c11565c792b2aeed5541f332bad`, main-branch position 1717349. Component revisions from the same feed:
  V8 `440c1c463e2e528c309af5067952e7b11631507f`, Skia `ca84ce0a6f1659748188469a89361ccea71e3a64`, ANGLE
  `751417514a521b2e92d6928260c62122138824d3`, Dawn `3c24c91e70eaf701ae92ab8cc414669cc4c38892`, DevTools
  `12ada949de6a27116dea47c600da5322f44c64f4`, WebRTC `95554e4a0c5c343fdc989387d9d0ce18e2a2294b`.
* **Licence:** Chromium's own code is BSD-3-Clause with many third-party components under their own licences. I did not audit
  the third-party list; redistribution rights are therefore **UNVERIFIED** until that is done.
* **Source acquisition: NOT DONE, deliberately.** Chromium's own build instructions at this tag (`docs/linux/build_instructions.md`)
  ask for **at least 100 GB of free disk space**, 8 GB of RAM at minimum (more than 16 GB recommended), and say the shared git
  cache mirrors ~30 GB for Chromium. This machine has one drive with about 47-61 GB free (it was 96 % full when this work started).
  The brief says not to download an enormous tree when the capacity is insufficient, so nothing was fetched.

## 2. What was added (all guest-verified)

| Piece | Status | Evidence |
| --- | --- | --- |
| **Real upstream libc++** (headers and library sources of LLVM 22.1.8, commit `ca7933e47d3a3451d81e72ac174dcb5aa28b59d1`, the same commit as the installed clang) compiled for TigerOS into `libcxx.a` (323 KB) with 19 upstream source files | WORKING AND GUEST-VERIFIED | `cargo xtask fetch-libcxx` (49 MiB sparse checkout) then `cargo xtask cbuild`; the `cxxrt` guest test |
| C++ start-up: constructors of static objects before `main` (`.init_array`, priorities honoured), destructors at exit (`__cxa_atexit`, `.fini_array`), thread-safe function-local statics, pure-virtual traps | WORKING AND GUEST-VERIFIED | `userland/cxx/cxxrt.cpp`, `start.c`, `linker.ld`; guest checks `cxxrt` and `cxxrt-static-destructor-at-exit` |
| A C++20 program using `std::vector`, `std::string`, `std::unordered_map`, `std::map`, `std::sort`, `std::unique_ptr`, `std::shared_ptr`, `std::function`, lambdas, `std::optional`, `std::variant`, `std::atomic`, `std::mutex`, virtual dispatch, `new`/`delete`, 5,000 allocations of varying size | WORKING AND GUEST-VERIFIED | `userland/programs/cxxrt.cpp` prints `cxxrt PASS ...` in the guest; 54 KB ELF |
| `mmap`/`munmap`/`mprotect` (anonymous private memory) with real semantics: `PROT_NONE` guard pages, read-only pages, W^X enforcement, partial `munmap` that splits a mapping, executing code written into a mapped page | WORKING AND GUEST-VERIFIED | ABI 1.4 calls 90 and 91 ([ABI.md](ABI.md#abi-14-memory-mapping)); guest test `mmaptest`; four fault cases (`guard`, `readonly`, `nx`, `unmapped`) end the program with a contained page fault while the kernel keeps running |
| C++-includable C headers (C linkage, `restrict`), `<wchar.h>` types, `<math.h>` constants and declarations, `strtold` | WORKING AND GUEST-VERIFIED (compiled by every C++ program) | `userland/libc/include`, 31 headers wrapped |
| A tiny exact libm subset: `trunc`, `floor`, `ceil`, `round` and their `f` forms | WORKING AND GUEST-VERIFIED (used by `std::unordered_map` rehashing) | `userland/libc/src/math.c` |

Honest limits of the C++ runtime: **no exceptions and no RTTI** (programs build with `-fno-exceptions -fno-rtti`; a failed
allocation or a libc++ hardening check aborts); no `<iostream>`, locales, wide characters or `<filesystem>` (libc++ is
configured without them); `<random>`'s `random_device` is absent; `<charconv>` floating-point is not built; `long double` parsing
has double precision; no libm beyond the subset above (the rest is declared but undefined, so a program that calls `sin` fails
to link instead of getting a wrong answer); static linking only. libc++ hardening is on in "fast" mode with abort.

## 3. Compatibility matrix (verified from the repository, 2026-11-09)

"Verified" means I read the code or ran a guest test; "No" means only the symbol or an assumption exists.

| Subsystem | What Chromium needs | TigerOS today | Missing work | Verified |
| --- | --- | --- | --- | --- |
| Address space | tens of GB of virtual reservations (PartitionAlloc, V8 pointer-compression cage), demand paging, large `mmap` | user space ends at 2 GiB (`0x8000_0000`); `mmap` memory comes from one 64 MiB window shared with `malloc`; every page is backed immediately (no lazy or reserved pages); one call maps at most 16 MiB | a new user memory layout, reservations that cost nothing until touched, demand paging, a much larger window | Yes (kernel code) |
| `mmap` family | file-backed, shared, fixed, `madvise`, `mremap` | anonymous private only, `mprotect`/`munmap` on it (new) | file-backed, shared, `MAP_FIXED`, `madvise`, `mremap` | Yes (guest test) |
| Process model | multi-process, fork or a spawn mode, process groups | `SPAWNV` with argv, environment, cwd, descriptor map; 31 process leaders system-wide; no fork, no exec, no process groups | nothing blocks spawn-style launching, but the limit of 31 and the missing group control need work | Yes |
| Threads | dozens of threads per process, TLS, futex, condvars | up to 16 per process, 160 tasks system-wide; pthreads, futex, semaphores work; **static local-exec TLS only** (no dynamic TLS) | higher limits; dynamic TLS if any shared object is ever used | Yes (guest tests) |
| Shared memory and IPC | cross-process shared memory, Unix sockets or pipes with descriptor passing (Mojo) | pipes (4 KiB, 32 system-wide) and sockets; kernel shared memory exists only for window surfaces; no descriptor passing | general shared-memory objects, `socketpair`, descriptor passing | Yes |
| Signals | `SIGSEGV` handlers, `SIGCHLD`, `SIGTERM`, `SIGPIPE` | none | a signal model | Yes |
| File descriptors | thousands | 64 per process, 512 system-wide | raise the limits | Yes |
| Event loop | `epoll`, `eventfd`, `timerfd` (or `poll`) | `poll` on sockets only | `poll` on pipes and files, an `eventfd`-like object | Yes |
| C/C++ runtime | libc++/libc++abi, libunwind (or no exceptions), `<atomic>`, TLS | libc++ subset **works** (section 2); no exceptions, no RTTI, no locales, no iostream | decide Chromium's needs against the build it ships (it is built without exceptions and RTTI, with its own libc++ checkout) | Yes (guest test) |
| libm / wide characters / locale | ICU, `sin`/`cos`/`pow`/`exp`, wide strings | none (4 functions in `libm`) | a real libm, `wchar` functions | Yes |
| Networking | TCP, UDP, DNS, non-blocking sockets, `poll` | TCP/UDP/ICMP, DHCP, DNS, BSD sockets, `poll` (ABI 1.2) | verified only with plain HTTP to QEMU's user network | Yes |
| **TLS and certificates** | BoringSSL (shipped in the tree), a root-store, trusted time, secure randomness | **none**: no TLS library, no certificate store; the CPU's `RDRAND` bit is detected but no randomness call exists; wall time is the RTC | an entropy source and syscall, a CA bundle, certificate validation, trusted time (NTP or documented RTC trust) | Yes |
| Graphics | a native Ozone/Views platform, shared-memory surfaces | window surfaces up to 1920x1080 with shared back/front buffers, damage, focus, input events, clipboard | an Ozone platform implementation, resize, IME-less text input, cursors, popups | Yes |
| Input | key events, text input, mouse, wheel, cursors | PS/2 keyboard and mouse (absolute pointer under QEMU), delivered as events | text composition; touch is out of scope | Yes |
| Filesystem | profile, cache, `fsync`, `rename`, large files, `/proc` and `/dev/shm` probes | persistent COW home (`/home`), 128 MiB test disk, no `mmap` of files, no `/proc`, no `/dev` | file-backed `mmap`, larger volumes | Yes |
| Sandbox | seccomp-bpf, namespaces, `setuid` | per-process address spaces, capability bits, W^X; no users, no seccomp | a policy layer (TigerOS capabilities could play the role) | Yes |
| Build system | GN and Ninja with a target OS for TigerOS, a sysroot, Linux/Windows host | none for this target; `cbuild` builds C and C++ of this repository only | add `target_os` for TigerOS to Chromium's GN toolchain (large: Fuchsia and Cast are the precedents), a sysroot, host tools | Yes |
| Disk and RAM to build | at least 100 GB disk, 16+ GB RAM | 47-61 GB free, one drive | more disk | Yes |

## 4. Blockers, in dependency order

1. **Disk.** Chromium's source and a build do not fit on this machine's single drive.
2. **Address space and memory model.** A 2 GiB user space with a 64 MiB mapping window and eager page backing cannot host
   Chromium's allocator or V8's reservations. This is a kernel redesign, not a missing call.
3. **A GN/Ninja target for TigerOS** and a cross sysroot, plus building Chromium's own tools on a supported host.
4. **IPC and shared memory** between browser, renderer and GPU/network processes (Mojo needs shared memory and descriptor passing).
5. **Signals, `poll` on every descriptor type, more descriptors and threads.**
6. **TLS with certificate validation, secure randomness and trusted time.** Until these exist HTTPS cannot be claimed; the Terminal's
   `httpget` speaks plain HTTP only.
7. **libm, wide characters and locale support** (Chromium ships ICU, but its builds assume these C library pieces).
8. **An Ozone platform** that presents into TigerGlass windows.

## 5. Continuation plan (each step is independently useful and testable)

1. Free or add 100+ GB, then `fetch` the pinned revision (record the tarball or checkout hash).
2. Raise the memory model: reserved-but-untouched ranges, demand paging, a larger user window; extend `mmap` to file-backed and
   `MAP_FIXED`; give processes more than 64 descriptors and 16 threads.
3. Add shared memory objects, `socketpair`, descriptor passing, `poll` on pipes, signals.
4. Add `getrandom` backed by `RDRAND` mixed with timer jitter, then port a certificate-validating TLS stack (BoringSSL ships with
   Chromium; a smaller library such as mbedTLS or BearSSL can prove the path first) and a CA bundle; test against a local HTTPS
   server and prove invalid certificates are rejected.
5. Write a libm (or port musl's) and the wide-character functions.
6. Bring up a standalone Chromium component first (`base`, then `net`, then `skia`) built with a TigerOS GN toolchain; run its unit
   tests in the guest, as `cxxrt` and `mmaptest` do for the runtime.
7. Only then the content layer, V8 (jitless first: no executable mappings needed), and an Ozone platform for TigerGlass windows.

## 6. Storage

| | Size |
| --- | --- |
| LLVM runtimes sparse checkout (`build/ext/llvm-runtimes`) | 49 MiB |
| `build/c` after building libc, libc++ and every C and C++ program | 3.4 MiB |
| Free space on the drive at the start / during the work | 47 GiB / 61 GiB |

The checkout lives under `build/ext/` (git-ignored, the same place as the other pinned third-party sources); `cargo xtask prune`
is unchanged and `TigerMC/` was not touched.
