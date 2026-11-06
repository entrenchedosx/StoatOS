# TigerOS architecture

TigerOS is a small monolithic kernel plus a desktop shell, all in one `no_std` binary.
This document describes how the pieces fit together. For what is verified and what is
missing, read [STATUS.md](STATUS.md).

## 1. Boot

```
UEFI firmware (OVMF) ──► Limine (BOOTX64.EFI) ──► kernel ELF at 0xffffffff80000000
        reads \EFI\BOOT\limine.conf, loads \boot\tigeros.elf and \boot\initramfs.tar
```

* The kernel implements the Limine protocol itself (`kernel/src/boot/limine.rs`),
  written against the v12 `PROTOCOL.md`: base revision **6**, request markers, and the
  HHDM, memory-map, framebuffer, executable-address, RSDP, module, bootloader-info,
  firmware-type, date and TSC-frequency requests. (The `limine` crate was not used: its
  current release needs nightly Rust.)
* `_start` (assembly, `arch/entry.rs`) switches to a kernel-owned 512 KiB stack that has an
  unmapped guard page below it, then calls `kernel_main`.
* `boot::init` validates the handoff (a missing HHDM, memory map or kernel address is a
  panic with a clear message) and copies it into an owned `BootInfo`.
* The linker script (`kernel/linker.ld`) produces three page-aligned `PT_LOAD` segments:
  text (R+X), rodata (R), data+bss (R+W), so W^X can be enforced later.

## 2. CPU setup and interrupts

* **GDT/TSS** (`arch/gdt.rs`): flat 64-bit segments plus a TSS whose Interrupt Stack Table
  gives #DF, NMI and #MC their own 32 KiB stacks (each with a guard page). User-mode
  descriptors are installed for the future ring-3 entry code but nothing uses them yet.
* **IDT** (`arch/idt.rs`): all 256 vectors point at generated 16-byte assembly stubs that
  normalise the stack (dummy error code where the CPU pushes none), push the vector, and
  jump to a common routine that saves every GPR into a `TrapFrame` and calls the Rust
  dispatcher. The frame layout is exactly what a future preemptive scheduler needs.
* **Exceptions are fatal** except breakpoint and NMI. The fatal path (`fatal.rs`) never
  touches the heap or blocks on a lock: it builds a report in fixed buffers, prints it to
  the serial port, draws it on the framebuffer (`panic_screen.rs`) and halts. Page faults
  are decoded (access type, present/protection, null-pointer and guard-page hints) and a
  frame-pointer backtrace is printed after verifying each frame is mapped.
* **Legacy interrupts**: Limine (base revision 5+) enables the local APIC and masks LINT0,
  the pin the 8259 PIC uses. `arch/apic.rs` unmasks it in ExtINT mode ("virtual wire") so
  PIT and PS/2 interrupts keep flowing through the PIC. Spurious IRQ 7/15 are detected.
* **Locks** (`sync.rs`): `SpinLock` disables interrupts while held (so a handler can never
  deadlock against the code it interrupted) and panics, naming the lock, if it spins
  implausibly long. `Once` is a minimal write-once cell.

## 3. Memory

```
0xffff_8000_0000_0000..   direct map of RAM (HHDM, set by Limine, 2 MiB pages, RW+NX)
0xffff_a000_0000_0000..   kernel heap window (16 MiB mapped at boot, grows on demand to 1 GiB)
0xffff_c000_0000_0000..   MMIO window (local APIC registers, uncached)
0xffff_ffff_8000_0000..   kernel image: text R+X, rodata R, data/bss RW+NX
```

* **Frames** (`memory/frames.rs` + `tiger_util::bitmap`): one bit per 4 KiB frame up to the
  highest usable address; the bitmap is carved out of the first big-enough usable region.
  Only memory the bootloader marked *usable* is ever handed out; the first MiB is withheld.
  Double frees are detected and logged.
* **Paging** (`memory/paging.rs`): the kernel replaces Limine's tables with its own
  (built on the `x86_64` crate's mapper). The framebuffer is mapped write-combining through
  PAT entry 5 (the mapper refuses the PAT bit, so it is set directly in the PTE). Stack
  guard pages are simply left unmapped. A lock-free page-table walker lets the fatal path
  check addresses safely.
* **Heap** (`memory/heap.rs`): `linked_list_allocator` wrapped in an interrupt-safe lock with
  on-demand growth, statistics, and a diagnostic on failure. Failure returns null, which makes
  `alloc` panic into the fatal screen. Interrupt handlers never allocate.

## 4. Input

PS/2 only (`drivers/ps2.rs`): the controller is reset and configured explicitly, left in
*translation* mode so keyboards deliver scancode set 1, and the mouse is switched into
IntelliMouse mode when it supports the wheel. IRQ 1/12 share one handler that drains the
output buffer and demultiplexes by the aux bit. Decoding is pure logic in `tiger-input`
(scancode state machine, US keymap, modifier/lock tracking, repeat detection, mouse packet
resynchronisation, bounded pointer with sub-pixel remainders). Decoded events enter a
256-slot queue (`input.rs`) that collapses consecutive pointer moves so motion can never
crowd out clicks or keys.

## 5. Graphics

`tiger-gfx` is a dependency-free, integer-only software renderer.

* Pixels are `0xAARRGGBB` with straight alpha in a heap **back buffer**. Drawing goes
  through a clipped, origin-translated `Canvas`.
* Primitives: rectangles, lines, gradients, rounded rectangles, circles, thick lines and
  polygons with anti-aliasing (distance estimates; 8 sub-scanlines with exact horizontal
  coverage), separable soft **box shadows**, and text.
* **Fonts** are rasterised at build time (`crates/tiger-gfx/build.rs`, using `fontdue` on the
  host) from Inter and JetBrains Mono into 8-bit coverage bitmaps, so the kernel contains no
  font engine and uses no floating point.
* `drivers/framebuffer.rs` presents *damaged rectangles only*. `tiger_gfx::pixel` converts
  canonical pixels to the real format (32/24/16 bpp, any channel order); the common XRGB
  case is a row-wise `memcpy`.

## 6. Desktop and window manager

* **Damage-driven composition.** State changes record damage (`Region`, with merging that
  never loses covered pixels). `Desktop::paint` repaints only those rectangles, back to
  front: wallpaper (pre-rendered), shortcuts, windows (each with its own surface, shadow and
  rounded corners), taskbar, launcher, cursor. Moving the mouse repaints only the cursor's
  small rectangle.
* **Windows** (`wm/`): z-order, focus, title-bar drag, edge/corner resize, minimise,
  maximise (double-click), close, pointer capture while a button is held, Alt+Tab, Alt+F4,
  clamping so a title bar can never be lost off-screen.
* **Applications** implement `apps::App`: events in (key, pointer in client coordinates,
  focus, tick, resize), a canvas to paint on, requests out (open an app, close, shut down).
  This is deliberately shaped like a future userspace window protocol. Today they are
  ordinary Rust objects in the kernel.
* **Settings** are one `Settings` value; the desktop diffs it after every callback and
  re-renders only what depends on what changed, then stores it in `/etc/tiger-desktop.conf`.

## 7. File systems

`tiger-vfs` provides the `FileSystem` trait, a mount table, `RamFs` (capacity-limited),
`GeneratedFs` (read-only files computed on read) and a ustar reader/writer. At boot the
kernel unpacks `initramfs.tar` (loaded by Limine as a module) into a root `RamFs` and mounts
a `GeneratedFs` at `/sys` exposing live data (`version`, `uptime`, `meminfo`, `cpuinfo`,
`display`, `boot`, `memmap`, `interrupts`, `render`, `kmsg`). Everything is volatile.

## 8. Event loop

`run_desktop` (`main.rs`) is a cooperative loop on the boot CPU: drain input → advance
timers and repaint dirty windows → handle power requests → composite and present damage →
sleep with `sti; hlt` (checked with interrupts masked so no wake-up can be lost). It is not
a preemptive scheduler, and applications must return promptly from their callbacks.

## 9. Build and test tooling

`cargo xtask` (the `xtask/` crate) downloads Limine v12.9.6 and verifies it against pinned
SHA-256 digests, packs `assets/initramfs/` into a ustar archive, builds a GPT disk with a
FAT32 EFI system partition (byte-for-byte reproducible: fixed GUIDs, fixed timestamps),
discovers QEMU and the UEFI firmware, and implements the QMP client used by the smoke test.
The test scenario locates controls from a `layout:` line the kernel logs at start-up, so the
tool does not duplicate the desktop's geometry.

## 10. Unsafe code policy

`unsafe_op_in_unsafe_fn` is denied workspace-wide and every `unsafe` block carries a
`// SAFETY:` comment. Unsafe code is concentrated in: boot protocol structures, assembly
stubs and port/MSR/CR access (`arch/`), page-table and frame manipulation (`memory/`),
framebuffer access, and the fatal path. The portable crates contain essentially none.
