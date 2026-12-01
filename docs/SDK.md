# StoatOS application SDK: from an empty folder to an installed app

**Purpose:** the end-to-end tutorial for a native StoatOS application, from `new-app` to a running guest.
**Assumes:** a StoatOS checkout, Rust with the `x86_64-unknown-none` target, and QEMU only for guest runs;
[APPS.md](APPS.md) owns packaging/install guarantees and [ABI.md](ABI.md) owns the syscall contract.

## If you are trying to do X, start here

| Goal | Read |
| --- | --- |
| Write and run a native StoatOS app | This tutorial; `cargo xtask new-app`, `app-build`, `app-run` |
| Package or install a `.sapp` | [APPS.md](APPS.md) |
| Build an external Cargo app outside the workspace | [NATIVE_APPS.md](NATIVE_APPS.md) |
| Look up a syscall, feature bit or ABI minor version | [ABI.md](ABI.md) |
| Build windows and controls | [GUI.md](GUI.md); reusable controls below |
| Write a C program instead | [C_PROGRAMS.md](C_PROGRAMS.md) and [POSIX_COMPATIBILITY.md](POSIX_COMPATIBILITY.md) |
| Port NSPR, NSS or SpiderMonkey | [NSPR.md](NSPR.md), [NSS.md](NSS.md), [FIREFOX_PORT.md](FIREFOX_PORT.md), [RUST_NATIVE.md](RUST_NATIVE.md) |
| Debug a failed build or guest run | [Debugging workflow](#debugging-workflow); [VALIDATION.md](VALIDATION.md) for evidence conventions |

This is the developer guide. [APPS.md](APPS.md) describes the package format and what the installer guarantees;
[ABI.md](ABI.md) lists the system calls. This Rust workflow uses a development computer and a StoatOS checkout.
For compilation and debugging in the guest, use the [StoatDev C toolchain](STOATDEV.md).

## What you need

* a StoatOS checkout (it is the SDK: `crates/stoat-rt`, `crates/stoat-ui`, `crates/stoat-gfx`, the linker script);
* Rust with the target StoatOS uses: `rustup target add x86_64-unknown-none`;
* QEMU, only if you want `app-run` or the guest scenarios.

`app-build` checks these and says what is missing (wrong or missing target, SDK path that is not a checkout, SDK
older than the project's `abi`).

## Tutorial

```text
cargo xtask new-app --name notes-viewer --template viewer --path ../notes-viewer
cargo xtask app-build    --path ../notes-viewer      # compile for StoatOS
cargo xtask app-package  --path ../notes-viewer      # dist/notes-viewer-0.1.0.sapp
cargo xtask app-validate --path ../notes-viewer/dist/notes-viewer-0.1.0.sapp
cargo xtask app-run      --path ../notes-viewer --tcg   # boot a guest, install, launch, screenshot
cd ../notes-viewer && cargo test --lib --target <your host triple>   # the logic's unit tests
```

`--template` chooses the starting point (default `counter`):

| Template | What it shows | Guest-verified by |
| --- | --- | --- |
| `counter` | the smallest app: a window and a button | `cargo xtask apps` |
| `viewer` | the native file picker with a file-type filter, a read-only text view, scrolling, read errors, clean exit | `cargo xtask sdk` |
| `multiwindow` | several windows with separate state; closing one keeps the others; exit when the last closes | `cargo xtask sdk` |
| `prefs` | preferences saved in `/home/stoat/AppData/<id>/settings.conf`, restored on the next start and after a reboot | `cargo xtask sdk` |

On a running StoatOS, put the `.sapp` under `/home/stoat`, open it in Files (or use the Terminal) and launch it:

```text
install /home/stoat/notes-viewer-0.1.0.sapp
apps
launch notes-viewer
uninstall notes-viewer          # --purge also removes /home/stoat/AppData/<id>
```

`app-validate` runs the installer's own checks on a package **without installing it** and says what is wrong and what
to do about it: not a package, truncated or damaged, too large, bad manifest, unsafe path, executable that cannot run,
needs a newer interface, asks for a privilege, damaged icon. A valid package is intact and well formed. Publisher
trust is separate: the installer refuses unsigned or wrongly signed packages, and `app-validate --trust <keys>`
reports the verifying publisher.

## The interface your program can rely on

* Programs are static x86-64 ELF executables, `#![no_std]`, linked with the SDK linker script by the generated
  `build.rs`. No libc, no dynamic loading.
* Start with `if rt::version() != Ok(rt::ABI_VERSION) { exit }` so an older system refuses you with a message.
* `Window::create(title, w, h, rt::protocol::app_kind::ABOUT)` makes a window. `ABOUT` is the identity for programs with
  no special rights: it grants nothing. Installed applications get **no** capabilities (they cannot launch or signal
  other programs, change settings or power off), and a manifest that lists one is refused.
* Files: `rt::read_file`, `write_file`, `stat`, `read_dir_page`, `mkdir`, `rename`, `remove`. Writing is allowed under
  `/home` and `/tmp`; keep your data in `/home/stoat/AppData/<id>/`. The disk may be full or read-only: handle errors.
* Logging: `rt::print("...")` goes to the system log (`cat /sys/kmsg` in the Terminal, or the serial log in a QEMU run).
* The shared `stoat_ui::ui::theme::palette` exposes functions that read the process appearance and constants for
  dark-theme defaults in compile-time declarations.
* Events arrive through `window.poll_event()` and `window.wait(ms)`; with several windows poll each one and wait on any
  (an event for any window of the process wakes the wait).

### StoatUI controls

`stoat_ui` supplies the controls the system applications use. Each is a model you feed events to and paint, so you stay in
charge of the window and the loop:

| Control | Use |
| --- | --- |
| `picker::PickerModal` + `rtfs::RtFs` | open and save file chooser: folders, typed name or path, file-type filter, Cancel and Open/Save, replace-file warning, readable errors. `on_key`, `on_pointer(screen, ev, now_ms)` and `paint(canvas, screen, theme)` return a `PickerEvent` (`Chosen(path)`, `Cancelled`, `Changed`, `None`). The picker only chooses a path; the kernel's permission checks still apply when you open it. |
| `controls::TextField` | single-line editor with selection, word movement, clipboard and UTF-8 handling (`on_key_clip`). |
| `controls::ListView`, `Button`, `Scroll` | lists and buttons with hover, press and keyboard handling. |
| `tabs::TabBar` | tab strip with click, Ctrl+Tab, Ctrl+PageUp/PageDown. |
| `dialog::Dialog` | modal confirmation with a default and a cancel button; while open it consumes every key and click. |
| `progress::Progress` | a bar that shows only what you report (`set(done)`), or an honest "Working..." for work whose size is unknown. |
| `ui::widgets`, `ui::theme` | buttons, scrollbars, palette and fonts shared with the system applications. |

The viewer template is the shortest complete example of the picker; Notes (Ctrl+Shift+O, Ctrl+Shift+S) uses the
same `PickerModal`, and Processes uses `TabBar` and `Progress`.

## Debugging workflow

1. Put the logic in `src/lib.rs` and test it on the host (`cargo test --lib --target <host triple>`).
2. Print state with `rt::print`; `cargo xtask app-run --tcg` boots a guest, installs and launches your package and keeps
   `build/validation/app-run/serial.log` and a screenshot.
3. A crashed program is reported by the desktop ("Application stopped: ... exited with status 134"); the serial log
   shows the fault address and the faulting process.
4. To script a guest session (keys, clicks, log checks) copy `xtask/src/scenario09.rs`: it launches installed apps,
   clicks and types through QEMU, and asserts on lines your program printed.

## Limits and honest status

* No on-device compiler and no per-app permissions. `.sapp` packages are signed with ECDSA P-256 and checked against the trusted-publisher keys; see [PACKAGE_TRUST.md](PACKAGE_TRUST.md).
* Packages: 24 MiB, 128 files, 16 MiB per file. The installer checks free space before writing; a refusal leaves the
  installed version running (guest-verified on a nearly full disposable disk: `cargo xtask diskfull`).
* The picker lists up to 2000 entries per folder and the viewer template loads files up to 256 KiB.
