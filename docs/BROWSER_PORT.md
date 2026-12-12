# Chromium/native browser port (1.1)

**Outcome of this work: the Chromium/native port is BLOCKED. Stoat Browser is the separate shipping browser
([BROWSER.md](BROWSER.md)), not this work. No Chromium, Firefox or other third-party engine runs on StoatOS, and none
has rendered a page.** Nothing here should be read as a browser. What was built are
the runtime foundations a browser port needs first, each with a guest test, and an exact account of what stands between
StoatOS and Chromium. Status words: **WORKING AND GUEST-VERIFIED**, **COMPILES BUT NOT RUNNING**, **PARTIAL**,
**NOT IMPLEMENTED**, **BLOCKED**.

> **Related claims — keep these separate.** This page owns the Chromium/native port and its blockers.
> [BROWSER.md](BROWSER.md) owns the separate Stoat Browser (own HTML/CSS engine, bounded genuine JavaScript DOM binding, no Gecko).
> [FIREFOX_PORT.md](FIREFOX_PORT.md) and [FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md) own Mozilla NSPR,
> NSS and SpiderMonkey status; neither is a browser. The canonical claim index is
> [docs/README.md](README.md#browser-and-mozilla-which-document-answers-what).

**1.0 update (10 November 2026).** The 0.9 matrix below is kept as the record of what was known then. ABI 1.5 and 1.6
have since removed the 2 GiB/64 MiB/eager-allocation blocker: the user address space is 128 TiB with a 96 TiB VMA
arena, anonymous memory is demand-paged, private file snapshots and `MAP_FIXED` work, named shared memory spans
processes, and POSIX signals have a verified subset. The guest tests `vmtest`, `mmaptest`, `sigtest`, `shmtest` and
`lowmem` pass at 512 and 128 MiB (see [VALIDATION.md](VALIDATION.md)). At that point shared **writable file** mappings,
`madvise`, `mremap`, descriptor passing, `socketpair`, a full event loop and TLS/HTTPS were still missing; the disk
requirement was unchanged, so no browser source was fetched. The 1.1 update below records what has since changed.

**1.1 update (10 November 2026).** ABI 1.7 adds a bounded coherent page cache and shared
writable regular-file mappings with `msync`/`fsync`; ABI 1.8 adds `fork` with COW private
memory; ABI 1.9 adds AF_UNIX stream sockets and `socketpair`; ABI 1.11 adds `execve`,
`SCM_RIGHTS` descriptor passing over `sendmsg`/`recvmsg`, `SIGPIPE`, `poll` on every
descriptor type, `eventfd` and `epoll` — all guest-tested. Still missing for a browser are
`madvise`/`mremap`, per-file inode lifetime, process groups and job control, dynamic TLS,
and the existing libm/locale/toolchain/disk blockers. No browser source was downloaded.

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
| **Real upstream libc++** (headers and library sources of LLVM 22.1.8, commit `ca7933e47d3a3451d81e72ac174dcb5aa28b59d1`, the same commit as the installed clang) compiled for StoatOS into `libcxx.a` (323 KB) with 19 upstream source files | WORKING AND GUEST-VERIFIED | `cargo xtask fetch-libcxx` (49 MiB sparse checkout) then `cargo xtask cbuild`; the `cxxrt` guest test |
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

**Snapshot note:** this table is the 0.9/1.1 checkpoint record. Later ABI work is
listed in the updates above and in [STATUS.md](STATUS.md); do not read a row here
as a claim about the current tree without checking those updates.

"Verified" means I read the code or ran a guest test; "No" means only the symbol or an assumption exists.

| Subsystem | What Chromium needs | StoatOS today | Missing work | Verified |
| --- | --- | --- | --- | --- |
| Address space | tens of GB of virtual reservations (PartitionAlloc, V8 pointer-compression cage), demand paging, large `mmap` | 128 TiB canonical lower half, 96 TiB VMA arena, demand paging, 16 GiB single reservation, 256 VMAs per process; a touched page costs one frame, an untouched one costs nothing (`vmtest`) | still no per-process address-space accounting limit or overcommit policy; a deliberate large `mmap` is refused at 16 GiB per call | Yes (guest tests) |
| `mmap` family | file-backed, shared, fixed, `madvise`, `mremap` | anonymous private/shared, `MAP_FIXED`, private snapshots and coherent shared regular-file mappings up to 64 MiB; `msync`/`fsync`; mapped paths are `EBUSY` for truncate/rename/unlink | `madvise`, `mremap`, more than 64 MiB from one file, inode lifetime across rename/unlink | Yes (guest tests) |
| Process model | multi-process, fork or a spawn mode, process groups | `SPAWNV` with argv/environment/cwd/descriptor map; COW `fork` from a single-threaded leader; `execve` with argv/env and close-on-exec; 128 process leaders and 512 tasks; no process groups or job control | process groups and job control for zygote/relaunch and renderer sandboxing, credentials | Yes (guest test) |
| Threads | dozens of threads per process, TLS, futex, condvars | up to 64 per process, 512 tasks system-wide; pthreads, futex and semaphores work; **static local-exec TLS only** (no dynamic TLS) | dynamic TLS if any shared object is ever used; per-thread CPU affinity and scheduling policies | Yes (guest tests) |
| Shared memory and IPC | cross-process shared memory, Unix sockets or pipes with descriptor passing (Mojo) | named shared memory, anonymous shared mappings, pipes, IPv4 sockets, AF_UNIX stream sockets and `socketpair` (64 endpoints, 64 KiB queues), `SCM_RIGHTS` descriptor passing over `sendmsg`/`recvmsg` with a 64-description per-message cap and leak-free teardown | process-shared mutex/condvar, Mojo-style message pipes, descriptor passing over pipes | Yes (guest test) |
| Signals | `SIGSEGV` handlers, `SIGCHLD`, `SIGTERM`, `SIGPIPE` | process-wide dispositions/mask, handler frames and return trampoline, blocked signals, `SIGSEGV` repair, `SIGCHLD`, `SIGPIPE` on pipe/socket writes with no reader (`MSG_NOSIGNAL` suppresses it, default action is death with status 141); `SA_SIGINFO`/`ucontext_t` with writable registers; no alternate stack, queued signals, `SIGSTOP`/`SIGCONT` or timer signals | alternate stacks, `sigqueue`, job-control stop/continue, universal interrupted-syscall `EINTR` | Yes (guest test) |
| File descriptors | thousands | 128 per process, 1024 shared descriptions, 64 pipes, 64 event counters and 128 readiness sets | raise the limits further, add `timerfd`/`signalfd`, `dup3`/`pipe2` flags | Yes (guest test) |
| Event loop | `epoll`, `eventfd`, `timerfd` (or `poll`) | `poll` on every descriptor type (sockets, pipes, files, directories, terminals) with timeouts, `eventfd` counters, `epoll` with level and edge triggering, shared `poll`/`epoll` readiness | `timerfd`, `signalfd`, `epoll` on regular files as Chromium expects (it uses level-triggered sockets for most of this) | Yes (guest test) |
| C/C++ runtime | libc++/libc++abi, libunwind (or no exceptions), `<atomic>`, TLS | libc++ subset **works** (section 2); no exceptions, no RTTI, no locales, no iostream | decide Chromium's needs against the build it ships (it is built without exceptions and RTTI, with its own libc++ checkout) | Yes (guest test) |
| libm / wide characters / locale | ICU, `sin`/`cos`/`pow`/`exp`, wide strings | none (4 functions in `libm`) | a real libm, `wchar` functions | Yes |
| Networking | TCP, UDP, DNS, non-blocking sockets, `poll` | TCP/UDP/ICMP, DHCP, DNS, BSD sockets, `poll` (ABI 1.2) | verified only with plain HTTP to QEMU's user network | Yes |
| **TLS and certificates** | BoringSSL (shipped in the tree), a root-store, trusted time, secure randomness | **no Chromium-compatible TLS integration**: BoringSSL is not linked and no Chromium root store exists. `GETRANDOM` (ABI 1.12) and RTC time now exist, and Stoat Browser has separate rustls HTTPS, but neither supplies Chromium's certificate/TLS stack | integrate BoringSSL, a CA bundle and certificate validation; define trusted time (NTP or documented RTC trust) | Yes (for the separate Stoat Browser stack, not Chromium) |
| Graphics | a native Ozone/Views platform, shared-memory surfaces | window surfaces up to 1920x1080 with shared back/front buffers, damage, focus, input events, clipboard | an Ozone platform implementation, resize, IME-less text input, cursors, popups | Yes |
| Input | key events, text input, mouse, wheel, cursors | PS/2 keyboard and mouse (absolute pointer under QEMU), delivered as events | text composition; touch is out of scope | Yes |
| Filesystem | profile, cache, `fsync`, `rename`, large files, `/proc` and `/dev/shm` probes | persistent COW home (`/home`), 128 MiB test disk, 64 MiB coherent shared file cache, `fsync` per regular file; no `/proc`, `/dev` or `/dev/shm` path | inode identity across rename/unlink, larger volumes, crash consistency | Yes |
| Sandbox | seccomp-bpf, namespaces, `setuid` | per-process address spaces, capability bits, W^X; no users, no seccomp | a policy layer (StoatOS capabilities could play the role) | Yes |
| Build system | GN and Ninja with a target OS for StoatOS, a sysroot, Linux/Windows host | none for this target; `cbuild` builds C and C++ of this repository only | add `target_os` for StoatOS to Chromium's GN toolchain (large: Fuchsia and Cast are the precedents), a sysroot, host tools | Yes |
| Disk and RAM to build | at least 100 GB disk, 16+ GB RAM | 47-61 GB free, one drive | more disk | Yes |

## 4. Blockers, in dependency order

1. **Disk.** Chromium's source and a build do not fit on this machine's single drive.
2. **Address space and memory model.** The former 2 GiB/64 MiB/eager-allocation blocker is removed (128 TiB, VMAs,
   demand paging), and shared writable file mappings now work, but a cached file/mapping is capped at 64 MiB and there is
   no `madvise`/`mremap`, inode-stable mapping or overcommit policy. Large parts of Chromium's allocator still need those
   semantics.
3. **A GN/Ninja target for StoatOS** and a cross sysroot, plus building Chromium's own tools on a supported host.
4. **IPC and shared memory** between browser, renderer and GPU/network processes: shared memory, AF_UNIX sockets and
   `socketpair`, `sendmsg`/`recvmsg` and `SCM_RIGHTS` descriptor passing exist, so Mojo's bootstrap channel can be
   expressed; what remains is process-shared synchronization (mutex/condvar in shared memory).
5. **Signals, `poll` on every descriptor type, more descriptors and threads.** A verified signal subset now exists, including
   `SIGPIPE`; alternate stacks, signal queues, job-control stop/continue and `EINTR` on every blocking descriptor still need work.
6. **TLS with certificate validation, secure randomness and trusted time.** Until
   these exist for Chromium, its HTTPS cannot be claimed; the Terminal's `httpget`
   speaks plain HTTP only. Stoat Browser's separate userspace rustls HTTPS is not
   Chromium's TLS stack and does not satisfy this requirement.
7. **libm, wide characters and locale support** (Chromium ships ICU, but its builds assume these C library pieces).
8. **An Ozone platform** that presents into StoatGlass windows.

## 5. Continuation plan (each step is independently useful and testable)

1. Free or add 100+ GB, then `fetch` the pinned revision (record the tarball or checkout hash).
2. Extend the memory model: `madvise`/`mremap`, inode-stable mappings, a per-call file map above 64 MiB and an overcommit
   policy. Reserved-but-untouched ranges, demand paging, a 128 TiB window, `MAP_FIXED` and coherent shared file mappings are
   already in place; descriptors and threads are now 128 and 64.
3. Add process groups, job control and `timerfd`, then the remaining signals work (alternate stacks, queued signals).
4. Add `getrandom` backed by `RDRAND` mixed with timer jitter, then port a certificate-validating TLS stack (BoringSSL ships with
   Chromium; a smaller library such as mbedTLS or BearSSL can prove the path first) and a CA bundle; test against a local HTTPS
   server and prove invalid certificates are rejected.
5. Write a libm (or port musl's) and the wide-character functions.
6. Bring up a standalone Chromium component first (`base`, then `net`, then `skia`) built with a StoatOS GN toolchain; run its unit
   tests in the guest, as `cxxrt` and `mmaptest` do for the runtime.
7. Only then the content layer, V8 (jitless first: no executable mappings needed), and an Ozone platform for StoatGlass windows.

## 6. Storage

| | Size |
| --- | --- |
| LLVM runtimes sparse checkout (`build/ext/llvm-runtimes`) | 49 MiB |
| `build/c` after building libc, libc++ and every C and C++ program | 3.4 MiB |
| Free space on the drive at the start / during the work | 47 GiB / 61 GiB |
| Free space at the 1.1 checkpoint (10 November 2026) | 27 GiB; `build/` 8.8 GiB, `target/` 3.5 GiB, validation artifacts 5.68 GiB |

The checkout lives under `build/ext/` (git-ignored, the same place as the other pinned third-party sources); `cargo xtask prune`
is unchanged and `horizon-source/` was not touched.


**2.0 note (10 November 2026).** The brief now targets Firefox. Assessment, measurements and the blocker are in [FIREFOX_PORT.md](FIREFOX_PORT.md): 22.5 GiB free disk and no Rust std target stop it before any source is fetched.
