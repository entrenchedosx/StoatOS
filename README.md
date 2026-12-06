# StoatOS

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/stoatos-dark.svg">
  <img width="260" src="assets/brand/stoatos-light.svg" alt="StoatOS">
</picture>

StoatOS is an x86-64 operating system written from scratch in Rust. It boots
through UEFI with Limine, runs its own kernel and drivers, and starts a graphical
desktop with isolated Ring 3 applications. The workspace version is **3.1.0**
and the userspace ABI is **1.23**.

![StoatOS desktop running in QEMU](docs/images/stoatos/desktop.png)

The everyday desktop is usable now: browse and manage files, edit notes, read
PDFs, view PNG/JPEG/BMP images, edit CSV spreadsheets, install signed `.sapp`
packages, use the browser, and run a Terminal. It is still QEMU-only and has the
limits listed below. [STATUS.md](docs/STATUS.md) is the authoritative capability
record; [DESKTOP_READINESS.md](docs/DESKTOP_READINESS.md) tracks the consumer
desktop work and its acceptance evidence.

## Requirements

- A Rust toolchain installed with [rustup](https://rustup.rs) (the repository
  pins the stable channel and the `x86_64-unknown-none` target).
- [QEMU](https://www.qemu.org) with UEFI firmware. On Debian/Ubuntu install
  `qemu-system-x86` and `ovmf`; on Windows the QEMU installer includes OVMF.
- `curl` for the pinned Limine download.

```bash
cargo xtask doctor      # report missing host tools
cargo xtask run         # build, create build/data.img, boot in QEMU
```

`run` uses QEMU's absolute pointer by default. Use `--rel-pointer` for the
relative PS/2 path, or `--serial-stdio` to put the kernel log in the terminal.
The root filesystem and `/tmp` are in the initramfs; `/home` lives on a separate
writable disk and survives rebuilds and reboots. `cargo xtask clean` preserves
that disk. Never delete `build/data.img` unless you want to lose the files in
the guest.

Code and the StoatDev compiler are separate signed packages. The development
acceptance suite builds both with the validation publisher and boots a
disposable guest that trusts that publisher.

```bash
cargo xtask stoatforge --tcg --mem 512
```

For distribution, build with `cargo xtask stoatdev`, sign the packages with
the publisher's key, and use the matching public trust configuration. See
[publisher trust](docs/PACKAGE_TRUST.md).

## What works

- **Desktop:** launcher and system search, dock, notifications, window focus,
  drag, resize, snapping, minimise/maximise, Alt+Tab, clipboard, cross-window
  file drag and drop, and a liquid-glass compositor.
- **Files:** browsing, tabs, multi-select, decoded picture thumbnails, rename,
  copy/cut/paste, Trash and restore, archive listing/extraction/creation, properties and file
  associations.
- **Everyday apps:** Terminal, Notes, Calculator, Help, Code (installable
  package, with the StoatDev compiler package), System Information, Processes,
  Settings, Files, Apps, Browser, StoatSheet, Image Viewer and PDF Reader. PDF and JPEG support is real parsing and decoding, not
  a placeholder. StoatSheet evaluates formulas and saves CSV.
- **Packages:** signed `.sapp` install, upgrade and uninstall; dependency
  metadata, publisher keys, disk-space checks and a graphical Apps window.
  The signed security catalogue includes ssdeep, foremost, pngcheck, argon2,
  XORSearch, xxhsum, jhead, rhash, dump-pe, cstool, passwdqc, stoat-pcap,
  stoat-hash, stoat-fuzz and brssl; see [SECURITY_SUITE.md](docs/SECURITY_SUITE.md).
- **Browser:** the project's own HTML/CSS engine with a bounded JavaScript/Web
  API layer, tabs, cookies, HTTPS and PNG images. It is not Firefox or Chromium.
- **Windows compatibility:** StoatWin runs a tested subset of Win32 PE programs,
  including GUI fixtures and per-thread TEB/TLS. It is not a general Windows
  runtime.
- **Settings:** light and dark appearance, accent colour, wallpaper, clock
  format, pointer speed, glass tier, reduced motion and desktop icons apply
  live and persist.
- **Validation:** host unit tests, boot-time self-tests, and QEMU workflows that
  drive the real framebuffer and emulated input. See
  [VALIDATION.md](docs/VALIDATION.md).

QEMU screenshots show [the launcher](docs/images/stoatos/launcher.png),
[Files](docs/images/stoatos/files.png), [dark Settings](docs/images/stoatos/dark-settings.png),
[light Settings](docs/images/stoatos/light-settings.png), [Terminal](docs/images/stoatos/terminal.png),
[System Information](docs/images/stoatos/system-information.png), [Browser](docs/images/stoatos/browser.png),
[Stoat Apps](docs/images/stoatos/apps.png), [Code](docs/images/stoatos/code-editor.png) and
[the installer](docs/images/stoatos/installer.png).

## Build and test

```bash
cargo xtask build                 # kernel ELF
cargo xtask test                  # host tests for portable crates and tooling
cargo xtask smoke --tcg           # end-to-end QEMU smoke test
cargo xtask bench --tcg           # desktop frame/CPU/allocation benchmark vs bench/baseline-b0fc90b5.txt
python scripts/check_branding.py  # source and asset identity check
cargo xtask ux --tcg --mem 1024   # desktop usability workflow
cargo xtask browser --tcg --mem 1024
cargo xtask bootlimit --tcg       # 128 MiB boot budget
cargo xtask prune                 # dry-run cleanup of generated evidence
```

Use `cargo xtask --help` for the full command list. QEMU evidence is written
under `build/validation/`; serial logs and screenshots are retained there.
Acceleration is requested automatically, with `--tcg` as the explicit software
fallback. The current test environment is QEMU/TCG on Windows; physical hardware
and accelerated runs are not verified.

## Limits

- The system runs on QEMU/OVMF. There is no physical-hardware, GPU or HiDPI
  support, and most validation is TCG only.
- There is one user session. File ownership, multi-user permissions and a
  production update channel are not implemented.
- The graphical installer writes only to a blank SATA disk and is tested on
  disposable QEMU disks. Recovery, custom partitioning and physical-hardware
  installation are not supported.
- PDF support is a bounded reader: no encryption, forms, JavaScript, patterns,
  transparency groups, page rotation or arbitrary embedded fonts. JPEG is
  baseline sequential only.
- The browser has no WebSocket, IndexedDB, service workers, media playback,
  WebGL or full CORS isolation.
- StoatWin does not provide a CRT, general Win32 API, process creation or
  arbitrary Windows application support.
- Music/video playback, a screenshot utility, removable-media hot-plug and full
  accessibility settings are still missing. No placeholder UI is shipped for
  them.

## Layout

```text
kernel/       kernel, drivers, compositor, desktop and built-in windows
crates/       portable renderer, input, VFS, ELF, package, UI and runtime crates
userspace/    standalone Ring 3 programs
examples/     external application builds
packages/     signed package repository metadata
xtask/        build, image, QEMU and validation automation
docs/         architecture, status, SDK and feature documents
assets/       fonts and initramfs resources
```

## Documentation

Start with the [documentation map](docs/README.md). The core references are
[STATUS.md](docs/STATUS.md), [VALIDATION.md](docs/VALIDATION.md),
[ARCHITECTURE.md](docs/ARCHITECTURE.md), [ABI.md](docs/ABI.md),
[SDK.md](docs/SDK.md), [DESKTOP.md](docs/DESKTOP.md) and
[STOATWIN.md](docs/STOATWIN.md).

## License

MIT. Bundled fonts are under the SIL Open Font License; Limine is BSD-2-Clause.
See [LICENSE](LICENSE) and the licence files next to the bundled assets.
