# Native Rust standard library on StoatOS

Status: **GUEST-VERIFIED** for the acceptance suite in this document. This is
not a claim that every Rust or Mozilla crate already works.

> **Related claims — keep these separate.** This page owns the native Rust
> standard-library port. [NSPR.md](NSPR.md), [NSS.md](NSS.md) and
> [FIREFOX_PORT.md](FIREFOX_PORT.md) own Mozilla component status;
> [BROWSER.md](BROWSER.md) owns the Stoat Browser and
> [BROWSER_PORT.md](BROWSER_PORT.md) owns the blocked Chromium port. The
> canonical claim index is
> [docs/README.md](README.md#browser-and-mozilla-which-document-answers-what).

## Toolchain and target

- Rust `1.99.1`, commit `58cf8f9c3`.
- `rust-src` is required; the build uses `-Zbuild-std=std,panic_abort`.
- Native target: `userland/rust/x86_64-unknown-stoatos-native.json`
  (`os = "stoatos"`, `llvm-target = "x86_64-unknown-stoatos"`).
- The private sysroot is `build/phase3b/sysroot`. The installed toolchain is
  never modified. `userland/rust/rustc-sysroot.rs` builds the small rustc
  wrapper that supplies `--sysroot`.

`RUSTC_BOOTSTRAP=1` is still required because `-Zbuild-std` is an unstable
toolchain facility. It is not a stable Rust feature and this document does not
claim otherwise. The patch also adds `stoatos` to `std/build.rs`'s supported
platform list, so downstream crates no longer need the `restricted_std` gate.

## Reproducible patches

Two reviewed patches are applied to pinned upstream sources:

| Patch | Upstream source | Purpose |
| --- | --- | --- |
| `userland/rust/patches/libc-stoatos.patch` | `libc 0.2.189` | StoatOS `stat`, `dirent`, pthread, signal, socket, ABI and errno definitions from `userland/libc/include`; no Linux `stat64` layout |
| `userland/rust/patches/rust-std-stoatos.patch` | Rust 1.99.1 `library/` | `std::os::stoatos`, native file times, args, random (`getrandom`), thread names, `current_exe`, and the StoatOS platform module |

The patches contain only the corresponding `library/` or `libc` source files;
no complete compiler source tree is duplicated. The workflow restores the
touched files from the installed `rust-src`/Cargo registry and applies the
patches again when their reverse check fails, so a changed patch cannot be
silently ignored.

## Commands

```sh
cargo xtask rust-native --tcg --mem 1024
```

The workflow:

1. verifies Rust 1.99.1 and the real `rustc` sysroot;
2. creates/reuses the private sysroot and applies both patches;
3. builds the sysroot wrapper, StoatOS libc, the C and C++ FFI objects, and the
   native std application;
4. packages `rt-rust-native` as a boot startup application with a temporary
   TCP fixture file;
5. boots QEMU twice on one data disk, hard-stopping the first boot after the
   suite, and verifies the second boot reads the persisted `/home` file; and
6. fails unless every required guest PASS marker and `status=0` line is present.

Set `STOATOS_RUST_NATIVE_SKIP_BUILD=1` to boot the last built ELF without
recompiling. Test evidence is written under `build/rust-native/`.

## Mozilla `jsrust`

The real Mozilla `js/src/rust` library is now built with the native target and
linked into the real SpiderMonkey shell. This is a separate, recorded workspace:
the pinned Mozilla source is not edited by hand.

```sh
cargo xtask mozilla-native --tcg --mem 1024
```

The workflow has four explicit gates:

1. verify Mozilla revision `5836a062726f715fda621338a17b51aff30d0a8c`, the
   patched `js/src/rust` workspace, and Rust 1.99.1;
2. build the genuine `libjsrust.a` for
   `userland/rust/x86_64-unknown-stoatos-native.json`, with
   `target_os=stoatos`, the private sysroot, patched libc, and `--locked` with
   the recorded `toolchain/mozilla/jsrust-Cargo.lock`;
3. regenerate the Mozilla backend from the applied patches, select the archive
   via `-ljsrust`, relink, verify `ET_EXEC` base `0x400000` and page-aligned
   LOAD segments, then strip and hash the shell; and
4. boot StoatOS twice and require all 26 JavaScript/WebAssembly checks and both
   exit-0 launches.

The `0002` Mozilla patch records both the controlled `js/src/rust` workspace
and the shell's StoatOS `LINK_FLAGS`. The link evidence is
`build/mozilla-native/link.log`, the archive and shell hashes are in
`build/mozilla-native/*.sha256`, and the guest serial log is
`build/js-shell/serial.log`.

Verified native evidence (15 November 2026): `libjsrust.a` is 9,869,394 bytes,
SHA-256 `54adc866021ab5cb526df23aa08758fd5bf02921fe481db1ff8f0df13a8cd825`;
the shell is 18,291,688 bytes, SHA-256
`0f42a0a481db1b6c0301b97d14e6a296ca701786736554c11b808bfc2532d9c9`.
This removes the interim Linux-ABI Rust archive from the verified Mozilla link,
but it does not make XPCOM, style, layout or Gecko run.

## Guest acceptance checks

The guest prints every result; the host does not infer a PASS from compilation.
The native suite covers:

- `target_os=stoatos=true`, arguments and environment;
- `println!`, allocation, vectors, panic-abort exit;
- four native threads, barrier, mutex, exactly 4000 increments, TLS;
- monotonic/realtime clocks and sleeps;
- ABI size/offset comparisons against C (`stat`, `dirent`, pthread mutex and
  condition variables, `sigaction`, `msghdr`, `sockaddr_in`, `timespec`,
  `iovec`, `pthread_t`, `sigset_t`);
- filesystem write/read/sync, metadata, directory create/list/rename/remove,
  and seek;
- C FFI and C++ calling a Rust `#[no_mangle] extern "C"` symbol;
- a real TCP connection to a host fixture, send/receive, and a closed-port
  connect error (the timeout argument is exercised; a deterministic packet-drop
  timeout is not claimed);
- runtime stress: repeated thread creation/join, allocation, files, and timed
  waits; and
- reboot persistence from `/home` after a hard stop.

## ABI and libc notes

StoatOS has no timestamps in its on-disk format; `stat` reports zero times and
synthesized permission bits. Rust uses the real `st_atim`/`st_mtim`/`st_ctim`
fields, not Linux’s split fields. `ioctl(FIONBIO)` and `ioctl(FIOCLEX)` are real
translations to descriptor flags. `MAP_STACK` is accepted as the anonymous
mapping hint it is. `pthread_attr_getguardsize` reports the page-sized gap that
the kernel leaves between user thread stacks.

The native PAL uses the generic Unix implementation where its behavior matches
StoatOS, with the target-specific modules above. IPv6 is not implemented by the
kernel: `AF_INET6` sockets fail with `EAFNOSUPPORT`; the Rust `sockaddr_in6`
and `sockaddr_storage` definitions are standard ABI placeholders, not evidence
of an IPv6 stack. `termios`, job control, process-shared pthread objects,
`getsockopt`, and arbitrary `ioctl` requests are not implemented. Rust panics
abort rather than unwind across the C ABI.

## Current limitations

- `RUSTC_BOOTSTRAP=1`/`-Zbuild-std` is a temporary unstable-toolchain dependency.
- Dynamic Rust linking is not supported; the binary is static and uses the
  StoatOS low-address ELF contract.
- UDP is supported by the C socket layer but is not yet in the native Rust
  acceptance suite.
- No full Gecko build is attempted in this phase.
