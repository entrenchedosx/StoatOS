# TigerOS

TigerOS is a small, from-scratch x86-64 operating system written in Rust. It boots
through UEFI with the [Limine](https://github.com/limine-bootloader/limine) bootloader,
runs its own kernel, and presents **Tiger Desktop**: a graphical shell with a window
manager, taskbar, launcher and applications, alongside independently scheduled
Ring 3 Rust ELF programs with private address spaces, native threads/TLS and a
persistent data disk. Standalone Cargo applications can be built outside the OS
workspace, packaged into an image and launched as native apps. A native game
foundation adds shared-buffer frames, fixed-step timing, bounded assets/saves and
a partial Horizon/TigerMC component.

The 0.6 visual redesign is in progress: [implementation, limits and validation](docs/DESIGN_0.6.md).
It adds the native coastline desktop, top panel, floating dock and translucent
windows while preserving the existing isolated applications. This is a partial
release implementation; see the record for unfinished requirements.

![Tiger Desktop visual redesign running in QEMU](docs/images/premium-desktop-06.png)

*Real screenshots captured from QEMU by the smoke test: [launcher](docs/images/launcher.png), [settings](docs/images/settings.png), [fatal-error screen](docs/images/fatal-error.png).*

*Screenshots from the isolated-application run (`cargo xtask smoke02`):
[Tiger Processes](docs/images/processes-userspace.png),
[Tiger Settings after a real click changed the accent](docs/images/settings-userspace.png),
[Tiger About](docs/images/about-userspace.png),
[crash notification](docs/images/notification.png),
[Notes reopened after reboot](docs/images/persisted-notes.png). The older
[userspace IPC](docs/images/processes.png) image is from the first userspace milestone.*

*An independently compiled external app, captured by `cargo xtask native --run`:
[Native Gallery](docs/images/native-gallery.png).*

*A real TigerMC scene from the 0.4 game extension, captured from QEMU after
emulated keyboard input: [TigerMC native scene](docs/images/tigermc-native.png).*

> **Current scope.** All six desktop applications run as separate Ring 3 ELF
> processes with their own address spaces, talking to a kernel compositor through
> a bounded, ownership-checked window protocol (shared, kernel-protected pixel
> buffers with a copying fallback). The compositor, window manager, VFS and drivers are still kernel code,
> so this is a monolithic kernel with isolated applications, not a microkernel.
> `/home` persists on a separate virtio disk (Tiger COW FS v2). Native user
> threads, static initial-exec TLS and futex-backed Mutex/Condvar are implemented;
> Rust `std`, dynamic linking and networking are not; the concrete std-port
> prerequisites are in [TIGERMC_COMPATIBILITY.md](docs/TIGERMC_COMPATIBILITY.md#rust-standard-library-route).
> Statically linked **C programs** run natively (a small C library over POSIX-style descriptors, pipes and
> spawn; zlib 1.4 and its own test programs run unmodified; POSIX threads, semaphores and a thread-safe `malloc`
> and stdio on one CPU): see [C_PROGRAMS.md](docs/C_PROGRAMS.md) and the
> honest limits in [POSIX_COMPATIBILITY.md](docs/POSIX_COMPATIBILITY.md). Linux binaries do not run.
> C++20 programs with the upstream LLVM libc++ (no exceptions or RTTI) and anonymous `mmap`/`mprotect`/`munmap`
> run too. **There is no web browser**: a native Chromium port is blocked, and
> [BROWSER_PORT.md](docs/BROWSER_PORT.md) lists exactly what stands in the way.
> A partial TigerMC component executes real Horizon terrain code and exported world data in a Ring 3
> process; the complete gameplay client still does not run. Multicore Ring 3
> scheduling is guest-verified on QEMU with 2 and 4 vCPUs for the `smp-test`,
> page-allocation and process-teardown acceptance workloads. Those exact
> trusted initramfs images are the only unpinned workloads; ordinary command-line
> and window-owning applications, their forks and kernel workers remain pinned
> to CPU 0 while the SMP corruption investigation is open. Tested only
> under QEMU TCG: no physical-hardware, acceleration or crash-consistency claim.
> See [status](docs/STATUS.md) and [validation](docs/VALIDATION.md).

## What is in the box

| Area | What exists |
| --- | --- |
| Boot | Limine v12 (base revision 6) handoff, higher-half kernel, validated boot info |
| CPU | GDT/TSS with IST stacks, IDT with 256 assembly stubs, exception diagnostics with backtraces |
| Memory | bitmap frame allocator, own page tables (W^X, guard pages, write-combined framebuffer), growable heap |
| Time | PIT tick (1 kHz), uptime, RTC wall clock, local-APIC virtual wire for legacy IRQs |
| Input | PS/2 keyboard (scancode set 1, modifiers, repeat) and mouse (IntelliMouse wheel) |
| Graphics | integer-only 2-D renderer: back buffer, damage tracking, anti-aliased shapes, shadows, alpha, bitmap fonts |
| Desktop | wallpaper, taskbar with labelled uptime/UTC clock, launcher, shortcuts, cursor, window manager |
| Apps | Tiger Terminal, Files, Notes, Settings, About, Processes, each a Ring 3 ELF built on the shared TigerUI toolkit; kernel-hosted compatibility build behind `--legacy`; independently compiled `native-gallery` demo through `cargo xtask native`; optional launcher-driven TigerMC component |
| Processes | Ring 3, private page tables, ELF64 loader with PT_TLS, int80 ABI v1 (54 calls), up to 16 threads per process and 160 tasks, futexes, per-process capabilities, `/home`+`/tmp`-only write policy, 4-tick preemption, sleep/wait, fault containment, x87/XMM context, monotonic-microsecond/memory diagnostics and the `tiger-game` window/input/timing layer |
| Storage | persistent `/home` (copy-on-write v2, up to 1 GiB, ranged I/O, rename, truncate, sync) on a separate virtio-blk disk; RAM initramfs root and `/tmp`, generated read-only `/sys` |
| Power | ACPI S5 shutdown, 8042/triple-fault reboot |
| Tooling | `cargo xtask` builds the image, runs QEMU, runs automated end-to-end tests, and packages external apps/assets (including the optional TigerMC component) |

## Quick start

Prerequisites: a Rust toolchain installed with [rustup](https://rustup.rs) (the pinned
toolchain file adds the `x86_64-unknown-none` target automatically), [QEMU](https://www.qemu.org)
with its UEFI firmware (the Windows installer bundles it; on Debian/Ubuntu install
`qemu-system-x86 ovmf`), and `curl` (used once to download the pinned Limine release).

```bash
cargo xtask doctor      # check that everything needed is installed
cargo xtask run         # build, create the disk image, boot it in a QEMU window
```

The mouse needs no capture: `cargo xtask run` gives the guest QEMU's absolute pointer
(`vmmouse`), so the TigerOS pointer sits exactly under the host cursor and leaves the
window only when the host cursor does. If the guest does not find that device (a
different QEMU command line, or real hardware) it falls back to the relative PS/2
mouse, which QEMU only delivers while it holds a grab: click in the window to capture it
and release with **Ctrl+Alt+G**. `cargo xtask run --rel-pointer` forces the relative mouse.

The optional TigerMC build needs the supplied `TigerMC/` source and resources, Rust
1.99.1 (the validated compiler), and Python with Pillow. It is not required for the
normal OS image; see [docs/NATIVE_APPS.md](docs/NATIVE_APPS.md).

Inside TigerOS: the **Meta (Windows) key** or the **TigerOS** taskbar button opens the
launcher, **Alt+Tab** switches windows, **Ctrl+Alt+T** opens a terminal. All shortcuts are
listed in `/home/tiger/Documents/shortcuts.txt` inside the running system.

### All commands

| Command | Purpose |
| --- | --- |
| `cargo xtask doctor` | report which host tools were found |
| `cargo xtask build [--release]` | build the kernel ELF for `x86_64-unknown-none` |
| `cargo xtask users [--release]` | build the standalone userspace executables |
| `cargo xtask native --path dir [--name name] [--assets dir] [--run]` | build an external Cargo app, package it and optional read-only resources, and optionally boot and verify it |
| `cargo xtask tigermc [--run] [--tcg] [--mem MiB] [--existing-image path]` | build the optional native TigerMC component and image, or validate a built image |
| `cargo xtask data-image [--data-image path]` | create a blank writable data image only if absent |
| `cargo xtask image [--release]` | build the bootable GPT/FAT32 disk image `build/tigeros-<profile>.img` |
| `cargo xtask run [--release] [--headless] [--mem MiB] [--tcg] [--serial-stdio]` | boot the image in QEMU |
| `cargo xtask smoke [--release] [--tcg] [--mem MiB] [--reboot] [--fault pagefault\|stack-overflow\|oom]` | automated end-to-end test (below) |
| `cargo xtask interactions [--tcg]` | cross-window drag/drop, clipboard, tooltip and sorting interaction suite (two boots) |
| `cargo xtask shots [--tcg] [--mem N]` | boots, opens every application, launcher, menu, tooltip and a notification, and saves screenshots (no assertions; see [TigerGlass](docs/TIGERGLASS.md)) |
| `cargo xtask ux [--tcg] [--mem N]` | desktop usability acceptance: Terminal programs and interactive input, Notes editing and data safety, Files operations, window snapping/Alt+Tab/Super shortcuts, failure feedback, input stress, persistence across a power cycle (two boots); also records launch and frame timings |
| `cargo xtask gui-fault [--tcg]` | GUI attach-failure, handle-destroy and window-stress suite on a fault-injection kernel |
| `cargo xtask test` | host-side unit tests of all portable crates and the tooling |
| `cargo xtask fetch` | download and verify the pinned Limine bootloader |
| `cargo xtask prune [--apply] [--build-caches]` | show or remove old validation artifacts (and optionally Cargo incremental caches) |
| `cargo xtask clean` | remove generated build output and `target/` (preserves writable disks) |

Environment overrides: `QEMU_SYSTEM_X86_64` (emulator path), `TIGEROS_OVMF_CODE` and
`TIGEROS_OVMF_VARS` (UEFI firmware images), and `TIGEROS_RETAIN_GIB` (the prune
artifact budget, default 4 GiB). Acceleration (WHPX/KVM/HVF) is requested
automatically with software emulation (`--tcg`) as the fallback.

The serial console (kernel log) is written to `build/serial.log`, or to the terminal with
`--serial-stdio`. Inside TigerOS the same log is available through `dmesg` and `/sys/kmsg`.

`run` creates `build/data.img` on first use and preserves it across later builds and
`xtask clean`. Use `--data-image path` for another persistent volume. The boot image
`build/tigeros-<profile>.img` is separate and may be rebuilt freely. Documents and
settings under `/home/tiger` persist; `/tmp` and the initramfs root are volatile.
Never replace a data image whose contents you want to keep.

### Validation artifact retention

Every QEMU run creates a private data disk and raw capture files under
`build/validation/<configuration>[-runN]/`. These are generated, ignored by Git,
and can consume tens of gigabytes. The cleanup command is safe by default:

```text
cargo xtask prune          # dry-run plan; no deletions
cargo xtask prune --apply  # remove the displayed disposable files
```

`prune` only scans direct recognized run directories beneath
`build/validation`. For each configuration it leaves the newest successful run
and the newest failed (or interrupted) run intact, then a global 4 GiB budget
compacts the oldest remaining test disks and raw captures. Older runs lose only
disposable `data*.img` files and raw `screenshots/*.ppm` captures; `results.txt`,
serial logs and PNG evidence remain. A run containing a `.prune-pin` file is
never touched. Smoke and native test runs perform the same bounded cleanup
automatically after writing their evidence, so repeated suites cannot grow
`build/` without limit. The command refuses to run while a QEMU process or the
`.validation-running` harness lock is present, and it rejects
symlinked/junctioned directories or files instead of following them outside the
run. `--build-caches` also reclaims Cargo incremental caches, which are
regenerable but make the next build slower. This is a local retention policy,
not a replacement for backing up evidence you want to keep indefinitely.

Inside Tiger Terminal, try `ps`, `run /bin/worker-a.elf`, `open processes`,
`send PID Hello` and `kill PID`. Native runtime examples and the versioned syscall
contract are documented in [docs/ABI.md](docs/ABI.md).

The disk image is a standard UEFI-bootable GPT disk, so it can also be written to a USB
stick — but TigerOS has only been run in QEMU (see [docs/STATUS.md](docs/STATUS.md)).

## Testing

TigerOS is tested at three levels; none of them is simulated:

1. **Host unit tests** (`cargo xtask test`) - portable crate tests:
   graphics primitives and blending, PS/2 decoding, the VFS and tar format, text editing,
   command parsing, ACPI parsing, GPT/FAT image construction, ELF validation,
   persistent filesystem recovery/error handling, undo/redo and wait queues.
2. **Boot-time self-tests** — every boot, before the desktop starts, the kernel checks its
   exception handling, frame allocator, page mapper, W^X protections, stack guard pages,
   heap (including growth and leak detection) and timer. Standalone ELF tests then
   check syscall pointers, read/write/free, wait/sleep, timer fairness, x87/XMM state,
   and contained userspace faults. Kernel setup failures halt; failed userspace
   assertions cause a nonzero process exit and fail the integration gate.
3. **End-to-end smoke test** (`cargo xtask smoke`) — boots the real image in QEMU/OVMF,
   injects keyboard and mouse input through the *emulated PS/2 hardware* over QMP, and
   verifies the result from the kernel's serial log and from screenshots: typing into the
   terminal, opening the launcher, dragging, resizing, minimising, maximising and closing
   windows, saving files from Notes, changing the theme in Settings, ACPI power-off, and
   process launch/stdin/IPC/termination, Notes undo/redo and exact document contents
   after shutdown and a second complete QEMU boot on the same data disk, plus
   (with `--fault`) that deliberate kernel page faults, stack overflows and memory exhaustion produce
   the right diagnostics and fatal-error screen. Screenshots land in `build/screenshots/`.

A fourth, focused layer exercises the graphical failure paths: `cargo xtask
gui-fault` boots a kernel built with the test-only `fault-test-gui-attach`
feature, refuses the next native window attachment, and checks from guest state
that the surface, handle, focus target, taskbar entry and quotas are released —
including handle destroys that do not end the process, create/destroy churn, the
destroyed-handle ring's overflow fallback and a client killed during IPC.

The external-app layer, `cargo xtask native --run`, builds a package outside the
workspace, boots it with QEMU, verifies its serial markers and captures a real
screenshot. It is a deployment test, not a test that Rust `std` or arbitrary
desktop libraries run on TigerOS.

The game layer, `cargo xtask tigermc --run`, builds the real `horizon-core`
freestanding port and viewer, packages exported world/texture data, boots twice,
injects keyboard/pointer input, verifies the frame changes, checks process reaping
and the launcher, and reloads viewer state after a complete VM restart. It also
exercises asset errors, arena reclamation and large allocations. This is a
**partial** native component, not the complete gameplay client.

## Repository layout

```
kernel/            the kernel binary (no_std, x86_64-unknown-none)
  src/arch/        GDT, IDT, PIC, PIT, RTC, APIC, serial, entry stubs
  src/boot/        Limine protocol bindings and boot-info validation
  src/memory/      frames, paging, heap, self-tests
  src/process.rs   scheduler, lifecycle, syscalls and IPC
  src/drivers/     PS/2, framebuffer
  src/wm/          window manager
  src/desktop/     taskbar, launcher, shortcuts, settings, compositor
  src/apps/        terminal, files, notes, settings, about
  src/ui/          theme, widgets, icons, cursors, wallpapers
crates/
  tiger-gfx/       2-D renderer and fonts      (host-tested)
  tiger-input/     PS/2 and keymap decoding    (host-tested)
  tiger-vfs/       VFS, RAM fs, tar            (host-tested)
  tiger-util/      bitmap, text buffer, ACPI parsing, ...  (host-tested)
  tiger-elf/       bounded static ELF64 validator (host-tested)
  tiger-rt/        no_std userspace ABI wrappers and runtime
  tiger-game/      no_std game window/input/time/asset services
userspace/         standalone Rust programs and isolation probes
examples/          external applications built outside the workspace
  tigermc-native/  Horizon core integration and native CPU scene viewer
tools/             host exporter and asset packaging
ports/             preserved Horizon core port manifest/patch
extask/             build, image, QEMU and test automation
assets/            fonts (OFL) and the initramfs contents
boot/limine.conf   bootloader configuration
docs/              architecture, status, roadmap
tests/             how the test layers fit together
```

## Documentation

* [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — how the system is built
* [docs/STATUS.md](docs/STATUS.md) — what works, what is partial, what is not implemented
* [docs/ROADMAP.md](docs/ROADMAP.md) — the path to user space and a fuller desktop
* [docs/ABI.md](docs/ABI.md), [storage](docs/STORAGE.md), [desktop](docs/DESKTOP.md)
* [docs/NATIVE_APPS.md](docs/NATIVE_APPS.md) — external build and deployment workflow
* [docs/TIGERMC_SOURCE.md](docs/TIGERMC_SOURCE.md) — preserved source, port and evidence
* [docs/TIGERMC_COMPATIBILITY.md](docs/TIGERMC_COMPATIBILITY.md) — Horizon dependency/compatibility audit
* [docs/VALIDATION.md](docs/VALIDATION.md) - actual integration evidence and limits

## License

MIT — see [LICENSE](LICENSE). Bundled fonts (Inter, JetBrains Mono) are under the SIL Open
Font License; their licence texts are in `assets/fonts/`. Limine is BSD-2-Clause.
