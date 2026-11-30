# TigerOS documentation map

This is the entry point for TigerOS documentation. It answers two questions:
**where do I start?** and **which document owns this claim?** It does not replace
the documents it links to, and it does not add new status claims.

- **Current capability status:** [STATUS.md](STATUS.md)
- **Executed runs and evidence:** [VALIDATION.md](VALIDATION.md)
- **Userspace ABI:** [ABI.md](ABI.md) (currently ABI 1.19)
- **Build and boot:** [README quick start](../README.md#quick-start)

## Status vocabulary

Use these feature statuses everywhere. A document that uses a different label
should explain it locally and link back here.

| Status | Meaning |
| --- | --- |
| **WORKING** | Implemented and verified as described by the cited test or run. |
| **PARTIAL** | A real implementation with stated limits; some required behaviour is absent or unverified. |
| **UNTESTED** | Implemented or written, but not exercised by a named test. |
| **NOT IMPLEMENTED** | No implementation exists. |
| **MISSING** | A control or capability is absent from the system; used mainly by security matrices. It is equivalent to **NOT IMPLEMENTED**, not a weaker form of it. |
| **BLOCKED** | Work cannot proceed because of an external dependency, such as missing host tooling, disk space or unavailable hardware. This is stronger than "not started". |

These are **evidence qualifiers**, not feature statuses:

| Qualifier | Meaning |
| --- | --- |
| **HOST-VERIFIED** / **HOST-TESTED ONLY** | A host unit test or host tool exercised the code; no guest execution is implied. |
| **BOOT-VERIFIED** | A boot-time self-test ran in the kernel. |
| **UNVERIFIED** | Written or implemented, but not exercised; same status meaning as **UNTESTED**. |
| **GUEST-VERIFIED** | A program ran inside the QEMU guest and its result was recorded. |
| **VISUALLY VERIFIED** | A human inspected a real guest capture. This proves appearance, not interaction or hardware behaviour. |
| **TCG-ONLY** / **QEMU-ONLY** | The run used software emulation, not WHPX/KVM/HVF or physical hardware. |
| **HARDWARE UNVERIFIED** | No physical-machine run exists. |
| **CONFIGURED** | Configure/target checks accept the platform; compilation or execution is not proven. |
| **COMPILED ONLY** | Target objects were produced, but link or guest execution is not proven. |
| **VALIDATED** | Structural, package or manifest validation passed; it does not imply install or execution unless stated. |
| **IMPLEMENTED BUT UNTESTED** | Code exists and compiles; no relevant test has run. |

Security and delivery matrices also use these terms:

| Term | Meaning |
| --- | --- |
| **ENFORCED** | The control is implemented; the evidence column states its test scope. |
| **ENFORCED AND GUEST-TESTED** | The control is implemented and exercised by a guest test or boot assertion; any narrower configuration is stated inline. |
| **PARTIALLY ENFORCED** | A real control exists, but important cases or rights remain uncovered. |
| **NOT SHIPPED** | The artifact or feature was built/validated but is not in the product image; it does not mean the code is absent. |
| **VALIDATED, NOT GUEST-INSTALLED** | A package or artifact passed structural validation, but no guest install/launch was run. |
| **UNCHANGED** | The cited work did not alter that artifact or product image; it is not a capability verdict. |
| **REMOVED on request** | A capability was deliberately removed by product direction; it is not an unimplemented feature. |

A claim that omits a configuration qualifier means the configuration in the
owning document, not universal coverage. When in doubt, [VALIDATION.md](VALIDATION.md)
is the evidence record, not an implication of broader testing.

## Reader paths

| If you are... | Read in this order |
| --- | --- |
| **New to the project** | [README quick start](../README.md#quick-start) → [ARCHITECTURE.md](ARCHITECTURE.md) → [STATUS.md](STATUS.md) → [VALIDATION.md](VALIDATION.md) |
| **Building, booting or debugging** | [README commands](../README.md#all-commands) → [BOOT_MEMORY.md](BOOT_MEMORY.md) → [BOOT_SELFTEST.md](BOOT_SELFTEST.md) → [VALIDATION.md](VALIDATION.md) |
| **Writing a native app** | [SDK.md](SDK.md) → [ABI.md](ABI.md) → [APPS.md](APPS.md) → [NATIVE_APPS.md](NATIVE_APPS.md) → [GUI.md](GUI.md) |
| **Porting C or C++ code** | [C_PROGRAMS.md](C_PROGRAMS.md) → [POSIX_COMPATIBILITY.md](POSIX_COMPATIBILITY.md) → [LIBM.md](LIBM.md) → [DYNAMIC_LINKING.md](DYNAMIC_LINKING.md) |
| **Working on the kernel** | [ARCHITECTURE.md](ARCHITECTURE.md) → [SECURITY_AUDIT.md](SECURITY_AUDIT.md) → [SECURITY_PHASE33.md](SECURITY_PHASE33.md) → [STORAGE.md](STORAGE.md) → [NETWORKING.md](NETWORKING.md) |
| **Working on the desktop** | [DESKTOP.md](DESKTOP.md) → [GUI.md](GUI.md) → [LIQUID_GLASS.md](LIQUID_GLASS.md) → [TIGERRENDER.md](TIGERRENDER.md) → [TIGERRENDER2.md](TIGERRENDER2.md) → [DND.md](DND.md) → [AUDIO.md](AUDIO.md) |
| **Checking a status claim** | [STATUS.md](STATUS.md) → [VALIDATION.md](VALIDATION.md) → the feature document's own evidence section |
| **Working on browser/Mozilla work** | [BROWSER.md](BROWSER.md) → [BROWSER_COMPATIBILITY.md](BROWSER_COMPATIBILITY.md) → [BROWSER_PORT.md](BROWSER_PORT.md) → [FIREFOX_PORT.md](FIREFOX_PORT.md) → [FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md) → [NSPR.md](NSPR.md) → [NSS.md](NSS.md) → [RUST_NATIVE.md](RUST_NATIVE.md) |
| **Working on TigerMC** | [TIGERMC_SOURCE.md](TIGERMC_SOURCE.md) → [TIGERMC_COMPATIBILITY.md](TIGERMC_COMPATIBILITY.md) → [TIGERMC_PERFORMANCE.md](TIGERMC_PERFORMANCE.md) → [NATIVE_APPS.md](NATIVE_APPS.md) |
| **Reviewing historical implementation records** | [TIGERGLASS.md](TIGERGLASS.md), [DESIGN_0.6.md](DESIGN_0.6.md) through [DESIGN_0.6.6.md](DESIGN_0.6.6.md), [HANDOFF_0.4.md](HANDOFF_0.4.md), [RUNTIME_PHASE2.md](RUNTIME_PHASE2.md), [RUNTIME_PHASE2B.md](RUNTIME_PHASE2B.md) |

## First build, first boot, first app, first test

1. **Check the host:** `cargo xtask doctor` prints the tools it found and what is
   missing. It is a host-tool report, not a guest test.
2. **Boot:** `cargo xtask run` builds the image, creates `build/data.img` on first
   use, and opens QEMU. A healthy boot reaches Tiger Desktop and writes
   `build/serial.log`.
3. **Host tests:** `cargo xtask test` runs portable crate and tooling tests; it
   does not boot a guest.
4. **Guest smoke:** `cargo xtask smoke --tcg` drives the emulated PS/2 input and
   checks the serial log and screenshots. Exact assertions and evidence paths are
   in [VALIDATION.md](VALIDATION.md).
5. **First app:** follow the [SDK tutorial](SDK.md) `new-app` → `app-build` →
   `app-package` → `app-run --tcg` sequence. `app-run` boots a guest, installs and
   launches the app, and writes its evidence under `build/`.
6. **Clean up:** `cargo xtask prune` is a dry run; `cargo xtask prune --apply`
   removes disposable validation artifacts. See the safe-delete notes below.

## Common tasks

| Task | Start here |
| --- | --- |
| Check host prerequisites | [README quick start](../README.md#quick-start); `cargo xtask doctor` |
| Build and boot | [README quick start](../README.md#quick-start); `cargo xtask run` |
| Find every xtask command | [README all commands](../README.md#all-commands) |
| Run host tests, C tests, smoke or UX suites | [README commands](../README.md#all-commands) and [VALIDATION.md](VALIDATION.md) |
| Find a serial log or screenshot | README: `build/serial.log`, `build/validation/`, `--serial-stdio`; evidence paths are named in [VALIDATION.md](VALIDATION.md) |
| Create, package and install an app | [SDK.md](SDK.md) for the tutorial; [APPS.md](APPS.md) for `.tapp` install/upgrade/uninstall |
| Build an external Cargo app | [NATIVE_APPS.md](NATIVE_APPS.md); `cargo xtask native --path ... --run` |
| Write a C program | [C_PROGRAMS.md](C_PROGRAMS.md); limits in [POSIX_COMPATIBILITY.md](POSIX_COMPATIBILITY.md) |
| Use windows, input, clipboard or DnD | [GUI.md](GUI.md), [DND.md](DND.md), [ABI.md](ABI.md) |
| Review everyday desktop readiness | [DESKTOP_READINESS.md](DESKTOP_READINESS.md) |
| Understand `/home` and persistence | [STORAGE.md](STORAGE.md); safe-delete notes below |
| Clean build artifacts | [README validation artifact retention](../README.md#validation-artifact-retention); `cargo xtask prune --apply` |
| Review security posture | [ADVERSARIAL_SECURITY.md](ADVERSARIAL_SECURITY.md), [SECURITY_AUDIT.md](SECURITY_AUDIT.md), [SECURITY_PHASE33.md](SECURITY_PHASE33.md), [STATUS.md](STATUS.md) |
| Read a performance number | [PERFORMANCE_BASELINE.md](PERFORMANCE_BASELINE.md), [TIGERRENDER.md](TIGERRENDER.md), [TIGERRENDER2.md](TIGERRENDER2.md), [PERFORMANCE_0.3.md](PERFORMANCE_0.3.md), [PERFORMANCE_0.7.md](PERFORMANCE_0.7.md), [PERFORMANCE_2_3.md](PERFORMANCE_2_3.md), [TIGERMC_PERFORMANCE.md](TIGERMC_PERFORMANCE.md) |
| Find future work | [ROADMAP.md](ROADMAP.md) only; feature docs should link there rather than keeping their own roadmap |

## What is safe to remove

- **Disposable:** `target/`, generated boot images (`build/tigeros-<profile>.img`),
  and old validation run directories. `cargo xtask prune` removes only recognised
  disposable run artifacts and keeps the newest passing and failing runs plus
  serial logs and PNG evidence. Use `cargo xtask clean` to remove generated build
  output and `target/`.
- **Not disposable:** `build/data.img` is the persistent `/home` disk. Both
  `cargo xtask clean` and normal builds preserve it; deleting or replacing it
  loses documents and settings under `/home/tiger`. Use `--data-image` to point
  at a different disk intentionally.
- **Volatile by design:** `/tmp` and the initramfs root. They do not survive a
  reboot.
- **Do not clean blindly:** `TigerMC/` is an untracked source/resource tree with
  its own preservation record. Do not run `git clean` on it or delete its
  resources; see [TIGERMC_SOURCE.md](TIGERMC_SOURCE.md).

## Browser and Mozilla: which document answers what

The names are easy to confuse, so keep these claims separate:

| Claim | Owning document |
| --- | --- |
| Tiger Browser: TigerOS's own HTML/CSS browser engine with a bounded genuine SpiderMonkey DOM/console binding and PNG-only image decoding | [BROWSER.md](BROWSER.md) |
| Tiger Browser performance: Phase 46 measurements, loader/network/cache fixes and remaining bottlenecks | [BROWSER_PERFORMANCE.md](BROWSER_PERFORMANCE.md) |
| Chromium/native browser port: **BLOCKED**; runtime prerequisites built, no browser runs | [BROWSER_PORT.md](BROWSER_PORT.md) |
| Mozilla NSPR 4.35: guest-verified port | [NSPR.md](NSPR.md) and [FIREFOX_PORT.md](FIREFOX_PORT.md) |
| Mozilla NSS: freebl cryptography runs; certificate database, PKCS#11 and NSS TLS are incomplete | [NSS.md](NSS.md) and [STATUS.md](STATUS.md) |
| SpiderMonkey: shell links/executes under the recorded configuration; Gecko and the Firefox frontend do not | [FIREFOX_PORT.md](FIREFOX_PORT.md) and [FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md) |
| Native Rust standard library port and its test scope | [RUST_NATIVE.md](RUST_NATIVE.md) |
| HTTPS in Tiger Browser: rustls in the browser process, distinct from the Mozilla NSS TLS effort | [BROWSER.md](BROWSER.md#https-and-entropy-what-is-and-is-not-guaranteed) |

"Tiger Browser" is not Firefox, Chromium, Gecko or WebKit. A successful
NSPR/NSS/SpiderMonkey test does not make a browser, and a Tiger Browser HTTPS
test does not mean Mozilla NSS TLS is complete.

## TigerMC: which document answers what

| Question | Owning document |
| --- | --- |
| What source was received, how it was preserved, and what core code was ported | [TIGERMC_SOURCE.md](TIGERMC_SOURCE.md) |
| Which Horizon APIs and behaviours are compatible, partial, untested or missing | [TIGERMC_COMPATIBILITY.md](TIGERMC_COMPATIBILITY.md) |
| Measured renderer timing and the TCG/WHPX comparison | [TIGERMC_PERFORMANCE.md](TIGERMC_PERFORMANCE.md) |
| How the native component is built, packaged and launched | [NATIVE_APPS.md](NATIVE_APPS.md) |
| Whether the product is a playable client | [STATUS.md](STATUS.md): partial Horizon-scene component, not a complete gameplay client |

TigerMC performance numbers are measurements of a partial scene viewer, not
evidence of playable-client performance or compatibility.

## Historical records and archives

These files preserve what was true at a named revision or phase. They are
evidence, not current status:

- [TIGERGLASS.md](TIGERGLASS.md) — **archived** frosted-glass implementation
  record. Current material and motion system: [LIQUID_GLASS.md](LIQUID_GLASS.md).
- [DESIGN_0.6.md](DESIGN_0.6.md) and the numbered `DESIGN_0.6.*` files — the
  0.6 redesign record and its phase notes.
- [PACKAGES.md](PACKAGES.md) — getting and installing apps from the public tiger-packages repository.
- [UX_COHERENCE.md](UX_COHERENCE.md) — naming, wording, Settings and System Information pass; before/after screens.
- [DESKTOP_0.8.md](DESKTOP_0.8.md), [DESKTOP_2_2.md](DESKTOP_2_2.md),
  [DESKTOP_2_3.md](DESKTOP_2_3.md) — desktop implementation records.
- [HANDOFF_0.4.md](HANDOFF_0.4.md), [RUNTIME_PHASE2.md](RUNTIME_PHASE2.md),
  [RUNTIME_PHASE2B.md](RUNTIME_PHASE2B.md) — handoff and runtime phase records.
- [FULL_CODEBASE_AUDIT.md](FULL_CODEBASE_AUDIT.md) — historical audit; current
  security findings are in [SECURITY_AUDIT.md](SECURITY_AUDIT.md).
- [GENERAL_PURPOSE_OS.md](GENERAL_PURPOSE_OS.md) — phase assessment, not the
  current status matrix.

When a historical record conflicts with [STATUS.md](STATUS.md) or
[LIQUID_GLASS.md](LIQUID_GLASS.md), the current document wins and the historical
file should be read only for its named revision and evidence.
