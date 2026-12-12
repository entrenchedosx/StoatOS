# StoatOS documentation

Current release: **3.1.0**. Userspace ABI: **1.23**. Validated tree:
`main`, 12 December 2026.

This page is the entry point. Each document owns one kind of claim; current
status is in [STATUS.md](STATUS.md) and gate results are in [VALIDATION.md](VALIDATION.md).

## Current state

- **Usable desktop.** Boots from UEFI through Limine into an isolated Ring 3
  desktop with launcher, dock, windows, Files, Terminal, Notes, Settings,
  StoatSheet, Image Viewer, PDF Reader, Browser and signed applications.
- **Real document and image support.** PNG, baseline and progressive JPEG, and
  BMP decode; PDF pages are parsed and rendered; CSV formulas evaluate. These
  are bounded implementations, not full format engines.
- **Ten wallpapers.** Forest, Winter, Midnight and Dunes are procedural; Coast,
  Alpine, Rainforest, Meadow and Lagoon are photographic JPEGs; the person's own
  picture becomes the tenth entry when set from the Image Viewer.
- **Verified at this tree.** Host tests **875/0** in 29 suites, desktop UX
  **414/0** including a second boot, glass cache **240 comparisons / 0
  mismatches**, package apps **68/0**, legacy smoke **101/0**, screenshot tour
  **44/0**, build and image **PASS**, and the branding audit **0 findings**. Boot
  ELF 3,137,400 bytes; initramfs 1,548 KiB against the unchanged 2,856 KiB
  budget. The branding audit exempts only the verbatim contents of immutable
  `docs/evidence/` records; live files are still scanned.
- **Not there yet.** QEMU/TCG only, one user session, no GPU/HiDPI, no
  removable-media mount or hot-plug, no modification-time sort, no music/video
  playback. See [STATUS.md](STATUS.md) and [ROADMAP.md](ROADMAP.md).

## Start here

| Question | Document |
| --- | --- |
| How do I build and boot it? | [README](../README.md) |
| What does it actually do today? | [STATUS.md](STATUS.md) — authoritative capability record |
| Which gate covers each feature? | [FEATURE_COMPLETENESS.md](FEATURE_COMPLETENESS.md) |
| What was run, and where is the evidence? | [VALIDATION.md](VALIDATION.md) |
| Is it usable as an everyday desktop? | [DESKTOP_READINESS.md](DESKTOP_READINESS.md) |
| What is next? | [ROADMAP.md](ROADMAP.md) |
| How is the system built? | [ARCHITECTURE.md](ARCHITECTURE.md) |
| What is the syscall and feature-bit contract? | [ABI.md](ABI.md) |
| Was this document once different? | [HISTORY.md](HISTORY.md) |

## Screenshots

Captures live in [images/stoatos](images/stoatos). The shell and app images are
from the 12 December 2026 QEMU/OVMF run at 1280 x 800; `installer.png` is from
the installer acceptance run of the same day. They are emulator captures, not
hardware photographs.

[Desktop](images/stoatos/desktop.png) ·
[Launcher](images/stoatos/launcher.png) ·
[Files](images/stoatos/files.png) ·
[Terminal](images/stoatos/terminal.png) ·
[Notes](images/stoatos/notes.png) ·
[Settings, dark](images/stoatos/dark-settings.png) ·
[Settings, light](images/stoatos/light-settings.png) ·
[Processes](images/stoatos/processes.png) ·
[System Information](images/stoatos/system-information.png) ·
[Browser](images/stoatos/browser.png) ·
[Stoat Apps](images/stoatos/apps.png) ·
[Code](images/stoatos/code-editor.png) ·
[Context menu](images/stoatos/context-menu.png) ·
[Overlapping windows](images/stoatos/overlapping-windows.png) ·
[Installer](images/stoatos/installer.png)

## By task

| I want to… | Read |
| --- | --- |
| Build, boot or debug | [README quick start](../README.md#requirements), [BOOT_MEMORY.md](BOOT_MEMORY.md), [BOOT_SELFTEST.md](BOOT_SELFTEST.md) |
| Write a native app | [SDK.md](SDK.md), [APPS.md](APPS.md), [NATIVE_APPS.md](NATIVE_APPS.md), [USER_APPS.md](USER_APPS.md), [GUI.md](GUI.md) |
| Build an external Cargo app | [NATIVE_APPS.md](NATIVE_APPS.md), [RUST_NATIVE.md](RUST_NATIVE.md) |
| Write C or port C/C++ code | [C_PROGRAMS.md](C_PROGRAMS.md), [POSIX_COMPATIBILITY.md](POSIX_COMPATIBILITY.md), [LIBM.md](LIBM.md), [DYNAMIC_LINKING.md](DYNAMIC_LINKING.md) |
| Work on the kernel | [ARCHITECTURE.md](ARCHITECTURE.md), [ARCHITECTURE_HARDENING.md](ARCHITECTURE_HARDENING.md), [STORAGE.md](STORAGE.md), [NETWORKING.md](NETWORKING.md) |
| Work on the desktop | [DESKTOP.md](DESKTOP.md), [GUI.md](GUI.md), [GUI_SECURITY.md](GUI_SECURITY.md), [LIQUID_GLASS.md](LIQUID_GLASS.md), [DND.md](DND.md), [AUDIO.md](AUDIO.md) |
| Work on text and fonts | [TYPOGRAPHY.md](TYPOGRAPHY.md), [GUI.md](GUI.md) |
| Use the on-device toolchain | [STOATDEV.md](STOATDEV.md), [STOATFORGE.md](STOATFORGE.md), [C_PROGRAMS.md](C_PROGRAMS.md) |
| Review security | [SECURITY_AUDIT.md](SECURITY_AUDIT.md), [ADVERSARIAL_SECURITY.md](ADVERSARIAL_SECURITY.md), [ARCHITECTURE_HARDENING.md](ARCHITECTURE_HARDENING.md) |
| Work on the browser | [BROWSER.md](BROWSER.md), [BROWSER_COMPATIBILITY.md](BROWSER_COMPATIBILITY.md), [BROWSER_PERFORMANCE.md](BROWSER_PERFORMANCE.md), [BROWSER_PORT.md](BROWSER_PORT.md) |
| Work on Firefox/NSS/NSPR | [FIREFOX_PORT.md](FIREFOX_PORT.md), [FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md), [NSPR.md](NSPR.md), [NSS.md](NSS.md) |
| Work on StoatWin | [STOATWIN.md](STOATWIN.md), [STOATWIN_COMPATIBILITY.md](STOATWIN_COMPATIBILITY.md), [WINDOWS_COMPATIBILITY.md](WINDOWS_COMPATIBILITY.md) |
| Work on StoatMC | [STOATMC_SOURCE.md](STOATMC_SOURCE.md), [STOATMC_COMPATIBILITY.md](STOATMC_COMPATIBILITY.md), [STOATMC_PERFORMANCE.md](STOATMC_PERFORMANCE.md) |
| Install or distribute a package | [PACKAGES.md](PACKAGES.md), [PACKAGE_TRUST.md](PACKAGE_TRUST.md), [SECURITY_SUITE.md](SECURITY_SUITE.md) |
| Read a performance number | [PERFORMANCE_BASELINE.md](PERFORMANCE_BASELINE.md), [STOATRENDER.md](STOATRENDER.md), [STOATMC_PERFORMANCE.md](STOATMC_PERFORMANCE.md) |
| Understand the mission and hardware assessment | [GENERAL_PURPOSE_OS.md](GENERAL_PURPOSE_OS.md) |
| See future work | [ROADMAP.md](ROADMAP.md) |

## Browser and Mozilla: which document answers what

These are separate claims and separate code bases. Keep them apart.

| Question | Document |
| --- | --- |
| What does StoatOS's own browser engine do? | [BROWSER.md](BROWSER.md) |
| Which sites and standards does it handle? | [BROWSER_COMPATIBILITY.md](BROWSER_COMPATIBILITY.md) |
| How fast is it? | [BROWSER_PERFORMANCE.md](BROWSER_PERFORMANCE.md) |
| Why is a Chromium port blocked? | [BROWSER_PORT.md](BROWSER_PORT.md) |
| What would a Firefox/Gecko port need? | [FIREFOX_PORT.md](FIREFOX_PORT.md), [FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md) |
| What do the Mozilla runtime pieces do? | [NSPR.md](NSPR.md), [NSS.md](NSS.md), [RUST_NATIVE.md](RUST_NATIVE.md) |

## Status vocabulary

Feature statuses:

| Word | Meaning |
| --- | --- |
| **WORKING** | Implemented and exercised by the cited test or run. |
| **PARTIAL** | Real implementation with the stated limits. |
| **NOT IMPLEMENTED** | No implementation exists; no placeholder UI is shipped. |
| **BLOCKED** | Work needs a missing dependency or environment. |

Evidence qualifiers are separate from feature status: **HOST-VERIFIED**,
**BOOT-VERIFIED**, **GUEST-VERIFIED**, **VISUALLY VERIFIED**, **TCG-ONLY** and
**HARDWARE UNVERIFIED**. A claim without a qualifier covers only the
configuration named in its owning document. [VALIDATION.md](VALIDATION.md)
holds the current run record.

## First build, first app

1. `cargo xtask doctor` checks the host tools.
2. `cargo xtask run` builds and boots the desktop.
3. `cargo xtask test` runs host tests.
4. `cargo xtask ux --tcg --mem 1024` drives the everyday workflow in a real guest.
5. `cargo xtask new-app`, `app-build`, `app-package` and `app-run` walk through
   the external application path. See [SDK.md](SDK.md).

## Documentation policy

- **Living documents** (`docs/*.md`) describe the current tree. When they
  disagree with [STATUS.md](STATUS.md) or [ABI.md](ABI.md), the current
  document named as owner wins.
- **Evidence** (`docs/evidence/`) keeps raw logs, hashes and per-increment
  records. It is historical by definition and is not a current capability claim.
- **Retired documents** are listed in [HISTORY.md](HISTORY.md). They remain in
  git history; the working tree keeps only documents that still describe or
  support the current system. Old design, performance and handoff snapshots
  were pruned at `164dc24b` rather than left to contradict current pages.

## Generated files

`target/`, boot images and `build/validation/` runs are disposable.
`build/data.img` is the guest's persistent home disk and is not. `cargo xtask
prune` shows what it would remove; `cargo xtask prune --apply` deletes only
recognised disposable files. StoatMC source and resources have their own
preservation record in [STOATMC_SOURCE.md](STOATMC_SOURCE.md).
