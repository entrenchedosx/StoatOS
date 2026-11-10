# Firefox (Gecko, SpiderMonkey) port: assessment, 2.0 checkpoint

**Outcome: BLOCKED at Stage A. No Firefox source was downloaded, nothing was built, no browser runs on
TigerOS, and there is no browser icon.** This document is an assessment with measured numbers. It does not
describe a browser. Every Firefox capability below is **NOT IMPLEMENTED** or **BLOCKED** unless the row says
otherwise.

## 1. Measurements (10 November 2026, development host)

| Item | Measured |
| --- | --- |
| Free space on the only drive (`C:`) | **22.5 GiB** of 931 GiB (98 % used) |
| `build/` / `target/` in the repository | 9.0 GiB / 3.6 GiB |
| RAM / logical CPUs | 15.5 GiB / 12 |
| Tools present | clang 22.1.8, Python 3.11.1, CMake 4.4.1, Rust/Cargo 1.99.1, Node 26.7, git 2.55 |
| Tools missing | Ninja |
| Repository HEAD | `8621d31`; `TigerMC/`, `.gitignore` and `kernel/src/desktop/shortcuts.rs` untouched |

Mozilla's documented minimum for an ordinary **Linux** Firefox build is 30 GB free. A cross build for a new OS
needs more: a full source tree (several GiB), host tools, an object directory for Gecko and its Rust crates, a
Rust standard library built for the target, and the OS image. 22.5 GiB is below the documented minimum for the
easy case, so the checkout and build were **not started**. Needed before continuing: **at least 60 GiB free
on a drive the build may use** (a second drive or a freed one); this is an estimate, not a measured figure.
No user data was deleted to make room.

## 2. Upstream revision (candidate, not verified buildable)

Read with `git ls-remote` only (no object download) from `https://github.com/mozilla-firefox/firefox`:

* Latest release tag seen: `FIREFOX_160_0_RELEASE` -> `2887d9de1f69c0e9776413da80e7ba0d1225dd9b`.
* Latest ESR base tag seen: `FIREFOX_ESR_153_BASE` -> `2aac0427df5aa5ba72fb831b201b08bd62125b0a`.
* Recommendation: pin an ESR line for a long-lived port; the final choice is made when the checkout is
  possible. **"Buildable" is unverified for both.**

## 3. Capability matrix: what Firefox needs against TigerOS

| Need | TigerOS today | Status |
| --- | --- | --- |
| Cross-compile target for clang | `cbuild` builds this repository's C/C++ for a bare x86-64 ELF target; no registered triple, no sysroot Mozilla's configure can probe | NOT IMPLEMENTED |
| **Rust `std` for TigerOS** (Gecko links Rust: style system, WebRender, neqo, many crates) | no rustc target and no `std` port; the kernel and `userspace/` are `no_std` | BLOCKED (largest single item) |
| Dynamic linking (`libxul.so`, NSS, `dlopen`) | static linking only, no dynamic TLS, no loader, no `dlopen` | NOT IMPLEMENTED |
| Static libxul alternative | not a supported Mozilla configuration | UNPROVEN |
| C++ exceptions, RTTI, libunwind | none; libc++ is built without exceptions and RTTI | NOT IMPLEMENTED |
| libm, wide chars, locale, `iconv` | 4 libm functions only | NOT IMPLEMENTED |
| NSPR platform layer | none | NOT IMPLEMENTED |
| Threads, TLS, futex, condvars | 64 threads per process, pthreads, futex, semaphores, static TLS | WORKING AND GUEST-VERIFIED (limits may be too low) |
| Processes: fork, exec, wait | COW fork from a single-threaded leader, `execve`, `wait` | WORKING AND GUEST-VERIFIED; no process groups |
| IPC (`ipc/chromium`) | pipes, AF_UNIX `socketpair`, `SCM_RIGHTS`, shared memory, `poll`/`epoll`/`eventfd` | WORKING AND GUEST-VERIFIED; no process-shared mutex/condvar |
| Signals | handlers, masks, SIGSEGV repair, SIGPIPE, SIGCHLD | WORKING AND GUEST-VERIFIED; no `sigaltstack`, no `SA_SIGINFO` |
| Memory: reserve, demand paging, `mprotect`, W^X | 128 TiB space, demand paging, `mprotect`, shared file maps up to 64 MiB | WORKING AND GUEST-VERIFIED; no `madvise`/`mremap` |
| SpiderMonkey JIT | needs RW to RX via `mprotect` (supported); untested | UNPROVEN; interpreter first, JIT off, documented |
| Networking | TCP/UDP/DNS/DHCP, BSD sockets, poll | WORKING AND GUEST-VERIFIED for plain HTTP only |
| **TLS and certificates** | none; no entropy syscall, RTC wall time only, no CA store | NOT IMPLEMENTED |
| Graphics | TigerGlass window surfaces (shared buffers, damage, input, clipboard, up to 1920x1080) | WORKING AND GUEST-VERIFIED for native apps |
| **Gecko widget/compositor for TigerGlass** | a new `widget/tiger` and software compositor path must be written | NOT IMPLEMENTED |
| Fonts (outline fonts, FreeType or equivalent) | no font files or outline-font stack in the image | NOT IMPLEMENTED |
| Profile storage (SQLite, fsync, rename, locking) | persistent COW home, `fsync`, rename; no `flock`/`fcntl` locks, no `/proc`, `/dev` | PARTIAL |
| Sandboxing | per-process address spaces, capability bits, W^X; no seccomp | PARTIAL |
| Build system (`mach`/`configure`) | no TigerOS target | NOT IMPLEMENTED |
| Host build | Mozilla's supported cross path is Linux-hosted; Windows-hosted cross build to a custom OS is unproven | UNPROVEN |
| Guest RAM | Firefox needs far more than 128 MiB; size must be measured | not measured |

No single-process shortcut was introduced. If one is ever used for bring-up it must be labelled insecure and
cannot count as completion.

## 4. Dependency order (nothing past Stage A is done)

1. **Storage**: at least 60 GiB usable on a build drive, then shallow-fetch the pinned tag (record the hash)
   outside the repository, for example under git-ignored `build/ext/`.
2. **Toolchain target**: a TigerOS triple, a sysroot with libc, libc++, headers and libm, a Rust target spec;
   decide dynamic or static linking (loader with `dlopen` and dynamic TLS, or a proven static configuration).
3. **Rust `std` for TigerOS** (`build-std`) on the existing syscall layer; it gates every Gecko Rust crate.
4. **Randomness, time, TLS prerequisites**: `getrandom` (RDRAND plus timer jitter), a trusted-time policy, a CA
   bundle, then NSS/NSPR with validation on, tested against a valid and a deliberately invalid certificate.
5. **libm and wide-character support.**
6. **SpiderMonkey shell** (`js/src`) in the guest, interpreter first. An intermediate milestone, not Firefox.
7. **Gecko with a headless widget** rendering a local page to a buffer; still not Firefox.
8. **`widget/tiger` and a software compositor** into a TigerGlass window; input, resize, clipboard.
9. **Firefox frontend**, profile persistence, tabs, packaging at `/apps/firefox/`, desktop icon and launcher,
   then the 15 acceptance tests and the regression matrix.
10. Branding: a modified redistributed build needs independent branding; keep Mozilla's licences.

## 5. What this checkpoint did

* Verified HEAD, disk, RAM and tools; read the existing browser-port record.
* Resolved candidate upstream tags with metadata-only queries.
* Wrote this document. **No code, kernel, ABI or image changes. No Firefox source fetched.**

## 6. Next executable step

Provide a build drive (or free space) of at least 60 GiB, then run step 1 and measure the real checkout size
before committing to a full build. Work that needs no Firefox source and fits the current disk: `getrandom`
(kernel, libc, guest test), libm and wide-char support, `sigaltstack`, `madvise`/`mremap`, and a Rust `std`
target prototype that runs a hello program in the guest.

## 7. Honest classification

| Capability | Classification |
| --- | --- |
| Firefox source checkout | BLOCKED (disk) |
| TigerOS cross-toolchain for Gecko | NOT IMPLEMENTED |
| Rust std target | BLOCKED |
| SpiderMonkey, Gecko | NOT IMPLEMENTED |
| Graphics backend | NOT IMPLEMENTED |
| HTTPS with validation | NOT IMPLEMENTED |
| Firefox frontend, tabs, profile | NOT IMPLEMENTED |
| Desktop icon / preinstalled app | NOT IMPLEMENTED (deliberately not faked) |
| Acceptance tests 1-15 | NOT RUN |
