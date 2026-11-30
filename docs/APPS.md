# Installing and writing applications

TigerOS applications are standalone native programs. This page covers both sides: how a person installs and removes
them, and how a developer makes one. Everything described as *working* is exercised by `cargo xtask apps`, which
generates a project, builds and packages it, installs it in a booted guest, launches it, updates it, uninstalls it and
checks it again after a power cycle.

## For users

An application arrives as a `.tapp` package. The ready-made ones are in the public repository
[github.com/entrenchedosx/tiger-packages](https://github.com/entrenchedosx/tiger-packages); [PACKAGES.md](PACKAGES.md)
shows how to get them and install them in four steps.

* **Apps:** the window lists the packages that are ready to install, with an **Install** button each (packages handed to
  TigerOS with `cargo xtask run --package <name>` are there). Click it, check the review, click **Install**.
* **Files:** open the folder, double-click the package. *Apps* opens and shows the application's name,
  version, identifier, publisher, size, checksum and permissions, then asks **Install** or **Cancel**. A package that is
  damaged, incomplete, not an executable, or asks for privileges is refused with the reason; nothing is changed.
* **Launcher:** installed applications appear in the launcher beside the built-in ones. Type part of a name to search.
* **Terminal:** `install help` (every package this system can install, with its state), `install NAME`
  (`install file.tapp` for a file), `search TEXT`, `info NAME`, `list [--installed|--available|--updates]`,
  `pkg verify|history|clean`, `apps`, `launch id`, `uninstall id [--purge]` (also `remove`).
* **Uninstall in a window:** `open apps` (or launch *Apps* from the launcher) lists installed applications; click
  **Uninstall**, then **Confirm**. An application's saved data in `/home/tiger/AppData/<id>/` is kept unless you tick
  the box (or use `--purge`).

**Packages are signed, and only trusted publishers install.** The window shows which trusted key signed the
package. A checksum proves a package is intact; the signature is what identifies the publisher. The trusted keys
are listed in `/etc/trusted-publishers` in the read-only image, so only the image builder decides who is trusted
(see [PACKAGE_TRUST.md](PACKAGE_TRUST.md)). Installed applications run with no special privileges whatever they
ask for: they cannot launch or kill other programs, change desktop settings or power off the machine.

## How installation works (and what it guarantees)

Applications live in `/home/tiger/Applications/<id>/` on the persistent volume. There is no registry file: a directory
is an installed application exactly when it contains a valid `manifest`, which the installer writes **last**, inside
`/home/tiger/Applications/.staging/`, before renaming the whole directory into place.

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

## For developers

The step-by-step guide, the TigerUI controls and the debugging workflow are in [SDK.md](SDK.md).

Prerequisites: a TigerOS checkout (the SDK), Rust with the `x86_64-unknown-none` target, as for building TigerOS.

```text
cargo xtask new-app --name hello-tiger --path ../hello-tiger     # generate a project
cargo xtask app-build   --path ../hello-tiger                    # compile for TigerOS
cargo xtask app-package --path ../hello-tiger                    # dist/<id>-<version>.tapp
cargo xtask app-validate --path ../hello-tiger/dist/<id>-<version>.tapp   # check a package without installing it
cargo xtask app-run     --path ../hello-tiger --tcg              # boot, install, launch, screenshot
cd ../hello-tiger && cargo test --lib --target <your host triple> # the app's logic tests
```

The generated project is an ordinary Cargo package outside the TigerOS workspace. It depends on the SDK crates by path
(`tiger-rt` system calls, `tiger-ui` windows and events, `tiger-gfx` drawing). Files:

| File | Purpose |
| --- | --- |
| `src/main.rs` | the program: window, event loop, drawing |
| `src/lib.rs` | application logic with unit tests (no system calls), so it can be tested on the host |
| `tapp.manifest` | `id` (stable), `name`, `version`, `description`, `publisher` |
| `tiger-app.toml` | SDK location and the interface (ABI) version the project targets |
| `assets/` | read-only files packaged under `share/` |

`app-build` refuses to run if the project targets a newer ABI than the SDK provides, and if the SDK path is not a
TigerOS checkout, with a message saying what to change. The package records the oldest system interface the app needs;
the installer refuses it on an older system.

### What an installed application can do

* Draw into its own window and receive keyboard and mouse events (`tiger_ui::Window`).
* Read and write files under `/home` and `/tmp`; keep persistent data in `/home/tiger/AppData/<id>/`.
* Use the network (TCP/UDP, DNS), threads, shared memory, and the other ABI calls in [ABI.md](ABI.md).
* Print to the system log with `tiger_rt::print` (read it with `cat /sys/kmsg` in the Terminal).

It cannot: launch programs, signal other processes, change settings, power off, or write outside `/home` and `/tmp`.
These are capabilities and installed applications cannot be granted any; a manifest that lists one is refused.

### Compatibility rules

* Keep `id` stable across releases and raise `version` each time (`major.minor.patch`).
* Programs are static, no `std`, no libc, no dynamic loading, linked with the SDK's linker script (the generated
  `build.rs` does this).
* Use `tiger_rt::version()` at start-up and exit with a clear message if it is not the interface you built for.

## Status

| Capability | Status |
| --- | --- |
| `.tapp` format, validation, install, upgrade, uninstall, recovery (`tiger-pkg`) | WORKING AND GUEST-VERIFIED (7 host tests incl. failure injection; `cargo xtask apps`) |
| Install from Files, Terminal commands, Apps window | WORKING AND GUEST-VERIFIED |
| Installed apps in the launcher, launch from persistent storage, survive reboot | WORKING AND GUEST-VERIFIED |
| `new-app`, `app-build`, `app-package`, `app-run` | WORKING AND GUEST-VERIFIED |
| Package signatures (ECDSA P-256/SHA-256), trusted-publisher list, dependency metadata and resolution | WORKING; host tests include tampering, wrong key, missing signature, duplicate entries and dependency failures; `cargo xtask apps` exercises the refusals in a guest |
| Per-app capabilities, permission prompts | NOT IMPLEMENTED (installed apps get none) |
| Dock pins for installed apps (`/home/tiger/.dock-pins`, survive reboot) | WORKING AND GUEST-VERIFIED (`cargo xtask apps`, `productivity`) |
| Desktop icons for installed apps | NOT IMPLEMENTED (launcher and dock only) |
| Optional `icon.tico` in packages (16..64 px RGBA), corrupt icon refuses the package | WORKING AND GUEST-VERIFIED |
| Insufficient-space install on a nearly full 8 MiB disposable disk: upgrade and new app refused, old version still runs, no space leaked, registry consistent after reboot | GUEST-VERIFIED (`cargo xtask diskfull`). The installer checks space *before* writing, so this exercises that check; a write that fails half-way is covered by host failure injection only. Crash consistency across power loss is NOT claimed. |
| `new-app --template viewer|multiwindow|prefs`, `app-validate` | WORKING; templates GUEST-VERIFIED (`cargo xtask sdk`), see [SDK.md](SDK.md) |
| On-device compiler | NOT IMPLEMENTED: applications are built on the host |
