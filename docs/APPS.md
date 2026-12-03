# Installing and writing applications

StoatOS applications are standalone native programs. This page covers both sides: how a person installs and removes
them, and how a developer makes one. Everything described as *working* is exercised by `cargo xtask apps`, which
generates a project, builds and packages it, installs it in a booted guest, launches it, updates it, uninstalls it and
checks it again after a power cycle.

## For users

An application arrives as a `.sapp` package. The ready-made ones are in the public repository
[github.com/entrenchedosx/StoatPackages](https://github.com/entrenchedosx/StoatPackages); [PACKAGES.md](PACKAGES.md)
shows how to get them and install them in four steps.

* **Apps:** the window lists the packages that are ready to install, with an **Install** button each (packages handed to
  StoatOS with `cargo xtask run --package <name>` are there). Click it, check the review, click **Install**.
* **Files:** open the folder, double-click the package. *Apps* opens and shows the application's name,
  version, identifier, publisher, size, checksum and permissions, then asks **Install** or **Cancel**. A package that is
  damaged, incomplete, not an executable, or asks for privileges is refused with the reason; nothing is changed.
* **Launcher:** installed applications appear in the launcher beside the built-in ones. Type part of a name to search.
* **Terminal:** `install help` (every package this system can install, with its state), `install NAME`
  (`install file.sapp` for a file), `search TEXT`, `info NAME`, `list [--installed|--available|--updates]`,
  `pkg verify|history|clean`, `apps`, `launch id`, `uninstall id [--purge]` (also `remove`).
* **Uninstall in a window:** `open apps` (or launch *Apps* from the launcher) lists installed applications; click
  **Uninstall**, then **Confirm**. An application's saved data in `/home/stoat/AppData/<id>/` is kept unless you tick
  the box (or use `--purge`).

**Packages are signed, and only trusted publishers install.** The window shows which trusted key signed the
package. A checksum proves a package is intact; the signature is what identifies the publisher. The trusted keys
are listed in `/etc/trusted-publishers` in the read-only image, so only the image builder decides who is trusted
(see [PACKAGE_TRUST.md](PACKAGE_TRUST.md)). Installed applications run with no special privileges whatever they
ask for: they cannot launch or kill other programs, change desktop settings or power off the machine.

## How installation works (and what it guarantees)

Applications live in `/home/stoat/Applications/<id>/` on the persistent volume. There is no registry file: a directory
is an installed application exactly when it contains a valid `manifest`, which the installer writes **last**, inside
`/home/stoat/Applications/.staging/`, before renaming the whole directory into place.

* A failed or interrupted install leaves nothing registered. Staging leftovers are removed at the next start; a version
  set aside by an upgrade that died is put back.
* An upgrade keeps the working version until the new one is complete. The same version again is refused; an older one
  is refused unless `--update` is given.
* Files are read back and re-checked after writing, before the new version replaces the old one.
* Space is checked before writing starts.
* Package paths are validated (relative, plain names, no `..`, no links); a package cannot write outside its own
  directory. The executable must be a static x86-64 ELF the loader accepts, and the system interface version it needs
  must not be newer than the system's.
* Limits: 24 MiB per package, 128 files, 16 MiB per file.

The guarantees are tested with failure injection (every possible step of an install and an upgrade failing, with the
old version required to survive) and with real corrupt, truncated, non-ELF and privileged packages in a booted guest.
Package trust is tested the same way: an unsigned package, one signed by an untrusted key, a correctly signed package
whose manifest byte was changed after signing, and a package whose dependency is absent are all refused by the running
system, with the refusal reason shown to the user ([PACKAGE_TRUST.md](PACKAGE_TRUST.md)).

## Applications outside the boot image

An optional application does not have to be part of the boot module. If an image is built without an application's
`/bin` executable, its launcher entry, desktop icon and file associations stay: the desktop resolves the same
application through the installed-application registry instead (`AppKind::package_id`). The package's executable
declares the same Ring 3 window kind, so the window, its title and its identity are unchanged. Nothing gains a
privilege; the installed copy runs exactly like any other third-party application.

Code has shipped this way since Phase 38 (its 298 KiB was the first thing moved out of the 128 MiB boot module).
Help, Calculator and About now ship the same way; the table lives in `AppKind::package_id`, and an application not
listed there is part of the boot image's contract.

A third-party package does not need an `AppKind` entry for its file associations. If its signed
`share/associations` declaration names an extension and no built-in identity claims that package id, Files calls
`LAUNCH_PACKAGE` (ABI 1.22, call 137) with the package id and the opened path. The kernel checks the caller's `LAUNCH`
capability, resolves the installation through StoatPKG and starts it with no capabilities. The package therefore
integrates with the launcher, the application centre and declared file associations while remaining completely outside
the kernel and boot image. The `pkgflow` gate exercises this with a signed `.probe` association on a package id the
kernel does not know.

The shipped image now uses that path for all three. `PRODUCT_APPS` omits Help, Calculator and About; every writable
volume a build creates carries their signed packages under `/home/.stoatos/packages`; and the kernel's first-boot
provisioning pass installs them through the same StoatPKG path before the desktop appears. It then records that it
ran (`/home/.stoatos/desktop-provisioned`), so a reboot never reinstalls, and an application the user uninstalled
stays uninstalled. A fresh volume provisions again.

Measured on the current tree (`cargo xtask image`, debug): the initramfs falls from **2837 KiB to 2544 KiB**
(293 KiB less) and the boot payload from **5921 KiB to 5730 KiB**, while the three debug packages occupy
**638 KiB** of persistent storage (Help 204, Calculator 204, About 228). `MODULE_BUDGET_KIB` was not raised.

The Phase 62 tree measures **2565 KiB** for the product initramfs and **5764 KiB** of boot payload; the extra
21 KiB over Phase 60 is the added association/launcher code, not application content. The unchanged
`MODULE_BUDGET_KIB` is **2856 KiB**.

### Code: runtime install, update and reboot proof

Code is the real application for the persistent-repository acceptance test. A fresh data volume is seeded with a
signed repository at `/home/.stoatos/repository` containing Code **1.0.0** and **1.0.1**, and the product image
contains no `/bin/stoat-code.elf`. `cargo xtask pkgflow --tcg --mem 512` opens the Apps window, but first installs
Code from the Terminal with `install stoatcode --version 1.0.0`; installation is a runtime StoatPKG transaction, not
an image build. The gate launches the installed copy from the launcher, sees its row in the application centre, and
opens `code-association.c` from Files through the package's signed `share/associations` declaration (`c`, `h`).
It then updates in place to 1.0.1, launches the updated app with the pre-update `project=/home/stoat/MyProject`
setting intact, removes it (launcher, Apps and association all fall back with no installed-package residue),
reinstalls it, feeds it a truncated archive (refused as *the package is incomplete (truncated)* with Code still
installed), and reboots the same data image. On boot 2 Code is still 1.0.1, the launcher starts it, the Apps row
and `.c` association still work, and the same project setting is read. The kernel and initramfs SHA-256 values are
identical before and after the two boots. **84 checks, 0 failed**; evidence in
`docs/evidence/pkgflow/`.

`cargo xtask app-store --tcg` is the acceptance gate (32 checks, three boots of one unchanged image and disk). It
checks that the shipped initramfs contains none of the three ELFs, that a fresh volume provisions all three, that
Help and Calculator open through `open help` / `open calculator` with no `/bin` copy, that both open again after a
full restart, that Help updates 1.0.0 → 1.0.1 from a downloaded package, that it uninstalls, and that it stays
uninstalled after another boot while Calculator still opens. The packages are signed by a desktop publisher
distinct from the validation publisher, so a Security image that trusts only the validation key refuses them.

[BOOT_MEMORY.md](BOOT_MEMORY.md) records the measurements and the memory-budget context.

## For developers

The step-by-step guide, the StoatUI controls and the debugging workflow are in [SDK.md](SDK.md).

Prerequisites: a StoatOS checkout (the SDK), Rust with the `x86_64-unknown-none` target, as for building StoatOS.

```text
cargo xtask new-app --name hello-stoat --path ../hello-stoat     # generate a project
cargo xtask app-build   --path ../hello-stoat                    # compile for StoatOS
cargo xtask app-package --path ../hello-stoat                    # dist/<id>-<version>.sapp
cargo xtask app-validate --path ../hello-stoat/dist/<id>-<version>.sapp   # check a package without installing it
cargo xtask app-run     --path ../hello-stoat --tcg              # boot, install, launch, screenshot
cd ../hello-stoat && cargo test --lib --target <your host triple> # the app's logic tests
```

The generated project is an ordinary Cargo package outside the StoatOS workspace. It depends on the SDK crates by path
(`stoat-rt` system calls, `stoat-ui` windows and events, `stoat-gfx` drawing). Files:

| File | Purpose |
| --- | --- |
| `src/main.rs` | the program: window, event loop, drawing |
| `src/lib.rs` | application logic with unit tests (no system calls), so it can be tested on the host |
| `sapp.manifest` | `id` (stable), `name`, `version`, `description`, `publisher` |
| `stoat-app.toml` | SDK location and the interface (ABI) version the project targets |
| `assets/` | read-only files packaged under `share/` |

`app-build` refuses to run if the project targets a newer ABI than the SDK provides, and if the SDK path is not a
StoatOS checkout, with a message saying what to change. The package records the oldest system interface the app needs;
the installer refuses it on an older system.

### What an installed application can do

* Draw into its own window and receive keyboard and mouse events (`stoat_ui::Window`).
* Read and write files under `/home` and `/tmp`; keep persistent data in `/home/stoat/AppData/<id>/`.
* Use the network (TCP/UDP, DNS), threads, shared memory, and the other ABI calls in [ABI.md](ABI.md).
* Print to the system log with `stoat_rt::print` (read it with `cat /sys/kmsg` in the Terminal).

It cannot: launch programs, signal other processes, change settings, power off, or write outside `/home` and `/tmp`.
These are capabilities and installed applications cannot be granted any; a manifest that lists one is refused.

### Compatibility rules

* Keep `id` stable across releases and raise `version` each time (`major.minor.patch`).
* Programs are static, no `std`, no libc, no dynamic loading, linked with the SDK's linker script (the generated
  `build.rs` does this).
* Use `stoat_rt::version()` at start-up and exit with a clear message if it is not the interface you built for.

## Status

| Capability | Status |
| --- | --- |
| `.sapp` format, validation, install, upgrade, uninstall, recovery (`stoat-pkg`) | WORKING AND GUEST-VERIFIED (7 host tests incl. failure injection; `cargo xtask apps`) |
| Install from Files, Terminal commands, Apps window | WORKING AND GUEST-VERIFIED |
| Installed apps in the launcher, launch from persistent storage, survive reboot | WORKING AND GUEST-VERIFIED |
| `new-app`, `app-build`, `app-package`, `app-run` | WORKING AND GUEST-VERIFIED |
| Package signatures (ECDSA P-256/SHA-256), trusted-publisher list, dependency metadata and resolution | WORKING; host tests include tampering, wrong key, missing signature, duplicate entries and dependency failures; `cargo xtask apps` exercises the refusals in a guest |
| Per-app capabilities, permission prompts | NOT IMPLEMENTED (installed apps get none) |
| Dock pins for installed apps (`/home/stoat/.dock-pins`, survive reboot) | WORKING AND GUEST-VERIFIED (`cargo xtask apps`, `productivity`) |
| Desktop icons for installed apps | NOT IMPLEMENTED (launcher and dock only) |
| Optional `icon.tico` in packages (16..64 px RGBA), corrupt icon refuses the package | WORKING AND GUEST-VERIFIED |
| Insufficient-space install on a nearly full 8 MiB disposable disk: upgrade and new app refused, old version still runs, no space leaked, registry consistent after reboot | GUEST-VERIFIED (`cargo xtask diskfull`). The installer checks space *before* writing, so this exercises that check; a write that fails half-way is covered by host failure injection only. Crash consistency across power loss is NOT claimed. |
| `new-app --template viewer|multiwindow|prefs`, `app-validate` | WORKING; templates GUEST-VERIFIED (`cargo xtask sdk`), see [SDK.md](SDK.md) |
| On-device compiler | NOT IMPLEMENTED: applications are built on the host |
