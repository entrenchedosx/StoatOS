# Executed validation

**Purpose:** what has actually been run, on which tree, with which result.
**What it is not:** a claim that every gate or configuration was covered.
A passing entry proves only the named run; [STATUS.md](STATUS.md) owns the
resulting capability claim, and [FEATURE_COMPLETENESS.md](FEATURE_COMPLETENESS.md)
maps each feature to its gate.

## Environment

QEMU **11.1.0** with OVMF firmware on **Windows 11**. Keyboard and pointer input
enters through emulated PS/2 devices over QMP; the guest framebuffer is captured
by the harness. **Every run below is software emulation (TCG).** The Windows
hypervisor platform (WHPX) is unavailable in this session (`0x80070005`), so
acceleration and physical hardware are **not validated** anywhere in this tree.

## Current full-tree run

Pinned to `main` at **`164dc24b`** ("Show decoded picture thumbnails in Files"),
**6 December 2026**. This is the last run set executed on the exact committed
tree.

| Gate | Result | Retained evidence |
| --- | --- | --- |
| `cargo xtask build` | **PASS** | `build/phase80-build.log` |
| `cargo xtask test` | **815 passed, 0 failed** | `build/phase80-test.log` |
| `cargo xtask ux --tcg --mem 512` | **399 checks, 0 failed**, including the second boot | `build/phase80-ux.log`, `build/validation/debug-tcg-512m-ux-disk128m-run72/` |
| `cargo xtask apps --tcg --mem 512` | **68 checks, 0 failed** | `build/phase80-apps.log` |
| `cargo xtask image` | **PASS** | `build/phase80-image.log` |

The UX run exercises the ordinary desktop path, not a fixture view: it opens the
real Pictures folder through the Ring 3 Files window and asserts five decoded
thumbnail lines in the serial log:

```
files: thumbnail path=/home/stoat/Documents/pictures/alpha.png image=8x8 bytes=91 cache=1
files: thumbnail path=/home/stoat/Documents/pictures/beta.bmp image=4x4 bytes=102 cache=2
files: thumbnail path=/home/stoat/Documents/pictures/broken.png unavailable reason=PNG chunk is too large
files: thumbnail path=/home/stoat/Documents/pictures/photo.jpg image=32x24 bytes=887 cache=4
files: thumbnail path=/home/stoat/Documents/pictures/unsupported.jpg unavailable reason=unsupported image format; PNG, JPEG and BMP are supported
```

The same run then opens the PNG, BMP and JPEG in the Image Viewer and asserts
the corrupt/unsupported error windows, so the listing remains usable. The run
directory holds `serial.log`, `results.txt` and the full screenshot set.

### Boot artifacts on this tree

Extracted from the EFI system partition of `build/stoatos-debug.img`
(1 MiB partition offset):

| Artifact | Size | SHA-256 |
| --- | --- | --- |
| `boot/stoatos.elf` | **3,129,160 bytes** | `4277675921d5139ccfe2be4c914aa3b20b52313e3df0f1b98a0d7e29f1b8405d` |
| `boot/initramfs.tar` | **1,552,896 bytes (1516 KiB)** | `62b990d4a17901e075c0f4883e4790fd45eb5e731b906f41d177c950e013cad2` |

`MODULE_BUDGET_KIB` remains **2,856 KiB**, leaving **1,340 KiB** of initramfs
headroom. The reported boot payload is **4,572 KiB** and the image is **66 MiB**.
The budget and its history are in [BOOT_MEMORY.md](BOOT_MEMORY.md).

## Gate index

QEMU commands exist in `xtask/src/main.rs`; the branding audit is
`scripts/check_branding.py`. Rows marked *not re-run at this HEAD* had
passing runs earlier in the project, but their retained output is from a
different tree and must not be read as a result for `164dc24b`.

| Command | What it drives | What it proves | Evidence |
| --- | --- | --- | --- |
| `cargo xtask build` | Compiles the kernel ELF for `x86_64-unknown-none` | The kernel, drivers, compositor and desktop compile | `build/phase80-build.log` |
| `cargo xtask test` | Host unit tests of the portable crates and `xtask` | Host-side parsing, VFS, package, UI-model and tooling logic | `build/phase80-test.log` |
| `cargo xtask ux --tcg --mem 512` | Full desktop usability workflow across two boots: Terminal, Notes, Files, Image Viewer, PDF, StoatSheet, windows, input, settings | The everyday paths a person uses, on the real framebuffer | `build/phase80-ux.log`; `build/validation/debug-tcg-512m-ux-disk128m-run72/` |
| `cargo xtask apps --tcg --mem 512` | SDK build, package install/upgrade/uninstall, launch, reboot | The signed application platform end to end | `build/phase80-apps.log` |
| `cargo xtask image` | Builds the bootable disk image and packs the initramfs | The product image boots and every packed member round-trips | `build/phase80-image.log` |
| `python scripts/check_branding.py` | Audits every tracked or untracked file name and live-file content for the retired product identity | **PASS**, 0 findings across 7,411 files. Contents of immutable records under `docs/evidence/` are exempt and retained verbatim; those names are still checked | local run |
| `cargo xtask smoke --tcg` | Headless boot, QMP keyboard/pointer, launcher and basic windows | Boot, input and the legacy desktop path — *not re-run at this HEAD* | `build/validation/` (last retained run) |
| `cargo xtask smoke02 --tcg --mem 1024` | Isolated Ring 3 apps, clipboard, settings, reboot persistence | Process isolation plus settings/persistence — *not re-run at this HEAD* | `build/validation/debug-tcg-512m-desktop02-disk128m-run3/` |
| `cargo xtask interactions --tcg --mem 512` | Menus, selection, drag/drop, window controls | Pointer-driven desktop behaviour — *not re-run at this HEAD* | `build/validation/debug-tcg-512m-interactions-disk128m/` |
| `cargo xtask browser --tcg --mem 1024` | Local HTTP fixtures against the project's own engine | HTML/CSS/JS, HTTPS, PNG and module behaviour — *not re-run at this HEAD* | `build/validation/debug-tcg-512m-browser-disk128m-run9/` |
| `cargo xtask bootlimit --tcg` | Oversized initramfs failure and budget-sized boot | The 128 MiB boot-memory limit still holds — *not re-run at this HEAD* | `build/validation/bootlimit/` |
| `cargo xtask hardware --tcg` | ACPI/PCI discovery on `q35` and `pc`, several CPU counts | Firmware, PCI and USB-HID discovery — *not re-run at this HEAD* | `build/validation/` (last retained run) |
| `cargo xtask nettest` | virtio-net guest ICMP, DNS, TCP and HTTP | The guest network stack against a local fixture — *not re-run at this HEAD* | `build/validation/` (last retained run) |
| `cargo xtask ctest --tcg --mem 1024` | C library and ported C programs, twice | The C runtime and POSIX subset in the guest — *not re-run at this HEAD* | `build/validation/` (last retained run) |
| `cargo xtask security --tcg` | Host tests, C pointer/signal/containment tests, SMP matrix | Security and fault-containment checks — *not re-run at this HEAD* | `build/validation/` (last retained run) |
| `cargo xtask adversarial --tcg` | Hostile-input fuzzing and the guest sandbox/stress suite | Parser robustness and sandbox denial — *not re-run at this HEAD* | `build/validation/` (last retained run) |
| `cargo xtask install-test --tcg --mem 1024` | Graphical install to a disposable SATA disk, then reboot | Installer write/verify path on emulated disks — *not re-run at this HEAD* | `build/validation/installer-debug-tcg-1024m/` |

The branding exemption is content-only and scoped to `docs/evidence/`. A deliberate
old-name occurrence in a live file still fails the audit; the rationale and the
exact rule live in `scripts/check_branding.py`.

## How to reproduce

```bash
cargo xtask build
cargo xtask test
cargo xtask ux --tcg --mem 512
cargo xtask apps --tcg --mem 512
cargo xtask image
```

Other gates use the same pattern, for example
`cargo xtask browser --tcg --mem 1024` or `cargo xtask bootlimit --tcg`.
`cargo xtask --help` lists every command. `cargo xtask doctor` reports missing
host tools. QEMU runs write their logs and screenshots under `build/validation/`;
`cargo xtask prune` shows which generated evidence is disposable.

## Limits of this evidence

- **TCG only.** No WHPX, KVM or physical-machine boot was executed; performance
  and timing numbers from these runs do not describe hardware.
- **Emulated hardware.** Virtio block/net, PS/2 input, AC'97 audio, OVMF and the
  emulated framebuffer stand in for real devices. Driver behaviour on physical
  hardware is unverified.
- **Per-run scope.** A gate proves only the checks it actually asserts on that
  run. A passing `ux` run does not prove the browser, installer or network path.
- **Tree scope.** Only the run table above is pinned to `164dc24b`. Re-running a
  gate on a later tree requires a new entry; do not inherit an old result.
- **No coverage claim.** Untested paths are listed as such in
  [STATUS.md](STATUS.md) and [FEATURE_COMPLETENESS.md](FEATURE_COMPLETENESS.md);
  absence from this page is not evidence of correctness.

## History

Detailed phase narratives, raw serial logs and per-increment evidence live in
[`docs/evidence/`](evidence/) (for example
[`phase80-files-thumbnails`](evidence/phase80-files-thumbnails/README.md)) and
in git history. They are provenance, not current capability claims. This page
records only the current tree and the gate index above.
