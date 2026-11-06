# TigerOS

TigerOS is a small, from-scratch x86-64 operating system written in Rust. It boots
through UEFI with the [Limine](https://github.com/limine-bootloader/limine) bootloader,
runs its own kernel, and presents **Tiger Desktop**: a graphical shell with a window
manager, taskbar, launcher and five applications — all drawn by the kernel itself.

![Tiger Desktop](docs/images/desktop.png)

*Real screenshots captured from QEMU by the smoke test: [launcher](docs/images/launcher.png), [settings](docs/images/settings.png), [fatal-error screen](docs/images/fatal-error.png).*

> **Honest scope.** TigerOS is a *kernel-hosted* desktop. The applications are
> components linked into the kernel and run in ring 0. There is no user space, no
> system calls, no process isolation and no persistent storage yet. See
> [docs/STATUS.md](docs/STATUS.md) for what is verified and what is not.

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
| Apps | Tiger Terminal, Tiger Files, Tiger Notes, Tiger Settings, Tiger About |
| Storage | RAM file system seeded from an initramfs, read-only `/sys` with live kernel data (**volatile**) |
| Power | ACPI S5 shutdown, 8042/triple-fault reboot |
| Tooling | `cargo xtask` builds the image, runs QEMU, and runs automated end-to-end tests |

## Quick start

Prerequisites: a Rust toolchain installed with [rustup](https://rustup.rs) (the pinned
toolchain file adds the `x86_64-unknown-none` target automatically), [QEMU](https://www.qemu.org)
with its UEFI firmware (the Windows installer bundles it; on Debian/Ubuntu install
`qemu-system-x86 ovmf`), and `curl` (used once to download the pinned Limine release).

```bash
cargo xtask doctor      # check that everything needed is installed
cargo xtask run         # build, create the disk image, boot it in a QEMU window
```

Click inside the QEMU window to capture the mouse; release it with **Ctrl+Alt+G**.
Inside TigerOS: the **Meta (Windows) key** or the **TigerOS** taskbar button opens the
launcher, **Alt+Tab** switches windows, **Ctrl+Alt+T** opens a terminal. All shortcuts are
listed in `/home/tiger/Documents/shortcuts.txt` inside the running system.

### All commands

| Command | Purpose |
| --- | --- |
| `cargo xtask doctor` | report which host tools were found |
| `cargo xtask build [--release]` | build the kernel ELF for `x86_64-unknown-none` |
| `cargo xtask image [--release]` | build the bootable GPT/FAT32 disk image `build/tigeros-<profile>.img` |
| `cargo xtask run [--release] [--headless] [--mem MiB] [--tcg] [--serial-stdio]` | boot the image in QEMU |
| `cargo xtask smoke [--release] [--tcg] [--mem MiB] [--reboot] [--fault pagefault\|stack-overflow\|oom]` | automated end-to-end test (below) |
| `cargo xtask test` | host-side unit tests of all portable crates and the tooling |
| `cargo xtask fetch` | download and verify the pinned Limine bootloader |
| `cargo xtask clean` | remove `build/` and `target/` |

Environment overrides: `QEMU_SYSTEM_X86_64` (emulator path), `TIGEROS_OVMF_CODE` and
`TIGEROS_OVMF_VARS` (UEFI firmware images). Acceleration (WHPX/KVM/HVF) is requested
automatically with software emulation (`--tcg`) as the fallback.

The serial console (kernel log) is written to `build/serial.log`, or to the terminal with
`--serial-stdio`. Inside TigerOS the same log is available through `dmesg` and `/sys/kmsg`.

The disk image is a standard UEFI-bootable GPT disk, so it can also be written to a USB
stick — but TigerOS has only been run in QEMU (see [docs/STATUS.md](docs/STATUS.md)).

## Testing

TigerOS is tested at three levels; none of them is simulated:

1. **Host unit tests** (`cargo xtask test`) — about 180 tests for the portable crates:
   graphics primitives and blending, PS/2 decoding, the VFS and tar format, text editing,
   command parsing, ACPI parsing, GPT/FAT image construction.
2. **Boot-time self-tests** — every boot, before the desktop starts, the kernel checks its
   exception handling, frame allocator, page mapper, W^X protections, stack guard pages,
   heap (including growth and leak detection) and timer, and halts on the first failure.
3. **End-to-end smoke test** (`cargo xtask smoke`) — boots the real image in QEMU/OVMF,
   injects keyboard and mouse input through the *emulated PS/2 hardware* over QMP, and
   verifies the result from the kernel's serial log and from screenshots: typing into the
   terminal, opening the launcher, dragging, resizing, minimising, maximising and closing
   windows, saving files from Notes, changing the theme in Settings, ACPI power-off, and
   (with `--fault`) that deliberate page faults, stack overflows and memory exhaustion produce
   the right diagnostics and fatal-error screen. Screenshots land in `build/screenshots/`.

## Repository layout

```
kernel/            the kernel binary (no_std, x86_64-unknown-none)
  src/arch/        GDT, IDT, PIC, PIT, RTC, APIC, serial, entry stubs
  src/boot/        Limine protocol bindings and boot-info validation
  src/memory/      frames, paging, heap, self-tests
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
xtask/             build, image, QEMU and test automation
assets/            fonts (OFL) and the initramfs contents
boot/limine.conf   bootloader configuration
docs/              architecture, status, roadmap
tests/             how the test layers fit together
```

## Documentation

* [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — how the system is built
* [docs/STATUS.md](docs/STATUS.md) — what works, what is partial, what is not implemented
* [docs/ROADMAP.md](docs/ROADMAP.md) — the path to user space and a fuller desktop

## License

MIT — see [LICENSE](LICENSE). Bundled fonts (Inter, JetBrains Mono) are under the SIL Open
Font License; their licence texts are in `assets/fonts/`. Limine is BSD-2-Clause.
