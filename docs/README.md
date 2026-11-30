# TigerOS documentation

Current release: **3.1.0**. Current userspace ABI: **1.21**.

This page is the entry point. It points to the document that owns each claim;
it does not repeat status claims of its own.

## Start here

- [README](../README.md) — build, boot and the main commands.
- [STATUS.md](STATUS.md) — authoritative capability and verification matrix.
- [FEATURE_COMPLETENESS.md](FEATURE_COMPLETENESS.md) — feature inventory and open gaps, with the gate for each row.
- [VALIDATION.md](VALIDATION.md) — executed runs, configuration and evidence paths.
- [DESKTOP_READINESS.md](DESKTOP_READINESS.md) — everyday-desktop acceptance record.
- [ARCHITECTURE.md](ARCHITECTURE.md) — kernel and system structure.
- [ABI.md](ABI.md) — syscall and feature-bit contract.

## Browser and Mozilla: which document answers what

The project browser is separate from the Mozilla port and they do not share a
runtime:

- [BROWSER.md](BROWSER.md) — the project's own HTML/CSS/JavaScript engine.
- [BROWSER_COMPATIBILITY.md](BROWSER_COMPATIBILITY.md) — what the project browser renders on real sites.
- [BROWSER_PORT.md](BROWSER_PORT.md) — the blocked Chromium port.
- [FIREFOX_PORT.md](FIREFOX_PORT.md) — the Firefox port narrative.
- [FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md) — the Firefox requirements matrix.
- [NSPR.md](NSPR.md), [NSS.md](NSS.md) — the Mozilla dependency ports.

## By task

| I want to... | Read |
| --- | --- |
| Build, boot or debug | [README quick start](../README.md#requirements), [BOOT_MEMORY.md](BOOT_MEMORY.md), [BOOT_SELFTEST.md](BOOT_SELFTEST.md) |
| Write a native app | [SDK.md](SDK.md), [APPS.md](APPS.md), [NATIVE_APPS.md](NATIVE_APPS.md), [USER_APPS.md](USER_APPS.md), [GUI.md](GUI.md) |
| Build an external Cargo app | [NATIVE_APPS.md](NATIVE_APPS.md), [RUST_NATIVE.md](RUST_NATIVE.md) |
| Write C or port C/C++ code | [C_PROGRAMS.md](C_PROGRAMS.md), [POSIX_COMPATIBILITY.md](POSIX_COMPATIBILITY.md), [LIBM.md](LIBM.md), [DYNAMIC_LINKING.md](DYNAMIC_LINKING.md) |
| Work on the kernel | [ARCHITECTURE.md](ARCHITECTURE.md), [SECURITY_AUDIT.md](SECURITY_AUDIT.md), [STORAGE.md](STORAGE.md), [NETWORKING.md](NETWORKING.md) |
| Work on the desktop | [DESKTOP.md](DESKTOP.md), [GUI.md](GUI.md), [GUI_SECURITY.md](GUI_SECURITY.md), [LIQUID_GLASS.md](LIQUID_GLASS.md), [DND.md](DND.md), [AUDIO.md](AUDIO.md) |
| Work on text and fonts | [TYPOGRAPHY.md](TYPOGRAPHY.md), [GUI.md](GUI.md) |
| Use the on-device toolchain | [TIGERDEV.md](TIGERDEV.md), [TIGERFORGE.md](TIGERFORGE.md), [C_PROGRAMS.md](C_PROGRAMS.md) |
| Review security | [SECURITY_AUDIT.md](SECURITY_AUDIT.md), [ADVERSARIAL_SECURITY.md](ADVERSARIAL_SECURITY.md), [ARCHITECTURE_HARDENING.md](ARCHITECTURE_HARDENING.md) |
| Work on the browser | [BROWSER.md](BROWSER.md), [BROWSER_COMPATIBILITY.md](BROWSER_COMPATIBILITY.md), [BROWSER_PERFORMANCE.md](BROWSER_PERFORMANCE.md), [BROWSER_PORT.md](BROWSER_PORT.md) |
| Work on Firefox/NSS/NSPR | [FIREFOX_PORT.md](FIREFOX_PORT.md), [FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md), [NSPR.md](NSPR.md), [NSS.md](NSS.md) |
| Work on TigerWin | [TIGERWIN.md](TIGERWIN.md), [TIGERWIN_COMPATIBILITY.md](TIGERWIN_COMPATIBILITY.md), [WINDOWS_COMPATIBILITY.md](WINDOWS_COMPATIBILITY.md) |
| Work on TigerMC | [TIGERMC_SOURCE.md](TIGERMC_SOURCE.md), [TIGERMC_COMPATIBILITY.md](TIGERMC_COMPATIBILITY.md), [TIGERMC_PERFORMANCE.md](TIGERMC_PERFORMANCE.md) |
| Install or distribute a package | [PACKAGES.md](PACKAGES.md), [PACKAGE_TRUST.md](PACKAGE_TRUST.md), [SECURITY_SUITE.md](SECURITY_SUITE.md) |
| Read a performance number | [PERFORMANCE_BASELINE.md](PERFORMANCE_BASELINE.md), [TIGERRENDER.md](TIGERRENDER.md), [TIGERMC_PERFORMANCE.md](TIGERMC_PERFORMANCE.md) |
| See future work | [ROADMAP.md](ROADMAP.md) |

## Status vocabulary

Feature statuses:

| Word | Meaning |
| --- | --- |
| **WORKING** | Implemented and exercised by the cited test or run. |
| **PARTIAL** | Real implementation with the stated limits. |
| **UNTESTED** | Implemented, but no named test has exercised it. |
| **NOT IMPLEMENTED** | No implementation exists. |
| **BLOCKED** | Work needs a missing dependency or environment. |

Evidence qualifiers are separate from feature status: **HOST-VERIFIED**,
**BOOT-VERIFIED**, **GUEST-VERIFIED**, **VISUALLY VERIFIED**, **TCG-ONLY** and
**HARDWARE UNVERIFIED**. A claim without a qualifier covers only the
configuration named in its owning document. [VALIDATION.md](VALIDATION.md)
holds the run record.

Security tables also use **ENFORCED**, **PARTIALLY ENFORCED**, **NOT SHIPPED**
and **VALIDATED, NOT GUEST-INSTALLED**; their local definitions are in the
security documents.

## First build, first app

1. `cargo xtask doctor` checks the host tools.
2. `cargo xtask run` builds and boots the desktop.
3. `cargo xtask test` runs host tests.
4. `cargo xtask smoke --tcg` drives a real guest and keeps its evidence.
5. `cargo xtask new-app`, `app-build`, `app-package` and `app-run` walk through
   the external application path. See [SDK.md](SDK.md).

## Generated files

`target/`, boot images and `build/validation/` runs are disposable.
`build/data.img` is the guest's persistent home disk and is not. `cargo xtask
prune` shows what it would remove; `cargo xtask prune --apply` deletes only
recognised disposable files. TigerMC source and resources have their own
preservation record in [TIGERMC_SOURCE.md](TIGERMC_SOURCE.md).

## History

Old design, phase and release records are listed in [HISTORY.md](HISTORY.md).
When they disagree with a current document, the current document wins.
