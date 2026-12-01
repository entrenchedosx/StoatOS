# Mozilla NSPR 4.35 for StoatOS

This directory holds the StoatOS-specific part of the NSPR port. The Mozilla
source is **not vendored**: `cargo xtask nspr` downloads the official release
tarball into `build/ext/` and verifies its SHA-256 before extracting it.

| | |
| --- | --- |
| Upstream | `https://archive.mozilla.org/pub/nspr/releases/v4.35/src/nspr-4.35.tar.gz` |
| Version | NSPR 4.35 |
| SHA-256 | `7ea3297ea5969b5d25a5dd8d47f2443cda88e9ee746301f6e1e1426f8a6abc8f` |
| Licence | MPL 2.0 (upstream `nspr/LICENSE`) |

## What is StoatOS-specific here

* `_stoat.cfg` - the x86-64 LP64 processor description for NSPR's
  `pr/include/md/` selection.
* `_stoat.h` - the platform layer: poll, monotonic clock, pthread model,
  lock-free atomics, large `off_t`, and explicit absence of `dlopen`, SysV IPC,
  IPv6 and `select`.
* `nsprtest.c` - the guest program that exercises the real NSPR API inside
  StoatOS.

## Upstream files changed at build time

The build copies the verified tree into `build/ext/nspr-4.35/stoat-src` and
applies two textual patches there; the downloaded tarball is never modified.
Both changes are only platform dispatch:

1. `pr/include/md/prosdep.h` - add `#elif defined(STOAT) #include "md/_stoat.h"`
   before the Linux branch. Without a STOAT branch NSPR has no way to select a
   new OS; defining `LINUX` to reuse `_linux.h` would falsely claim Linux
   semantics and is deliberately not done.
2. `pr/include/md/_pth.h` - add `STOAT` to the pthread platform lists:
   the invalid-handle convention, the `PT_NO_SIGTIMEDWAIT` list (StoatOS has no
   `sigtimedwait`, so NSPR uses its mutex/condition-variable suspend path), the
   `sched_yield()` definition, and the priority-range constants (one priority).

No NSPR algorithm, API or internal data structure is replaced. Every `PR_*`
function in the guest test resolves to Mozilla's own implementation.

## Build and test

```
cargo xtask nspr --run
```

The command builds the pinned NSPR with the same freestanding Clang target used
for the rest of the C runtime, links `libnspr4.a` and `c-nsprtest.elf`, then
boots StoatOS in QEMU and reads the guest's own `nspr:` results from the serial
log. `cargo xtask ctest` also runs the NSPR test with the other guest C tests.
