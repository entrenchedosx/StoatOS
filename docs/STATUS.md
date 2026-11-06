# TigerOS status

Statuses: **WORKING** (implemented and verified as described), **PARTIAL** (works within stated
limits), **UNTESTED** (implemented but not exercised), **NOT IMPLEMENTED**.

"Verified" below means one of: a host unit test, a boot-time self-test, or the automated
QEMU smoke test (`cargo xtask smoke`), which drives the *emulated* PS/2 hardware and inspects
the serial log and screenshots. Everything was run on QEMU 11.1 with OVMF on Windows, with
WHPX acceleration and also with pure software emulation (TCG), in debug and release builds.
**It has not been run on physical hardware.**

## Boot and kernel

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| UEFI boot via Limine v12.9.6 (base revision 6) | WORKING | boots in QEMU/OVMF every run; Limine and its EFI binary are pinned by SHA-256 |
| BIOS (legacy) boot | NOT IMPLEMENTED | the image contains no BIOS stage; kernel itself is firmware-agnostic |
| Higher-half kernel, own stack with guard page | WORKING | self-test; stack-overflow fault test hits the guard page |
| Boot-info validation | WORKING | missing HHDM/memmap/kernel address panic with a message |
| GDT, TSS, IST stacks, IDT | WORKING | breakpoint round trip at boot; #DF on IST proven by the stack-overflow test |
| CPU exception diagnostics | WORKING | page-fault and double-fault tests check text and on-screen report |
| Fatal-error screen + serial report + backtrace | WORKING | screenshot-verified in all three `--fault` runs; framebuffer must be 32 bpp XRGB, else serial only |
| Panic and allocation-failure handlers | WORKING | `--fault oom` exhausts memory: the allocator logs the request, `alloc` panics, the fatal screen is drawn without allocating |
| Serial logging, in-memory log ring (`dmesg`) | WORKING | |
| Timer: PIT 1 kHz tick, uptime | WORKING | self-test and wall-clock comparison |
| RTC wall clock (UTC) | WORKING | read once at boot, advanced by uptime; shown in the taskbar |
| Local APIC virtual wire for PIC interrupts | WORKING | required for any legacy IRQ on Limine base revision 5+ |
| IOAPIC / LAPIC timer / MSI | NOT IMPLEMENTED | legacy PIC + PIT only |
| Synchronisation primitives | WORKING | interrupt-disabling spin lock with deadlock detection, `Once` |
| Preemptive multitasking / kernel threads | NOT IMPLEMENTED | the desktop is a cooperative event loop |
| SMP | NOT IMPLEMENTED | only the boot CPU runs |

## Memory

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| Physical frame allocator | WORKING | 2048-frame stress, contiguous 2 MiB, zeroing, double-free detection (self-test + host tests) |
| Own page tables, direct map, W^X kernel image | WORKING | self-test checks section permissions |
| Write-combining framebuffer mapping (PAT) | WORKING | mapping set up at boot; performance benefit not measured |
| Stack guard pages | WORKING | self-test + overflow fault test |
| Kernel heap with growth | WORKING | self-test grows 16 → 36 MiB and checks for leaks |
| Memory below 1 MiB, reclaiming bootloader memory | NOT IMPLEMENTED | withheld / never reclaimed |
| Operation with little RAM | PARTIAL | smoke test passes with 128 MiB; smaller sizes not tried |

## Input

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| PS/2 keyboard: make/break, shift, ctrl, alt, caps/num lock, repeat, backspace, enter | WORKING | decoder unit tests; typing verified end to end in the smoke test |
| Typed characters (US layout) | WORKING | other layouts not supported |
| PS/2 mouse: motion, buttons, drag, wheel | WORKING | decoder tests; click/drag/resize verified end to end (wheel scrolling verified on the terminal) |
| Keyboard LEDs | NOT IMPLEMENTED | |
| USB input, absolute pointing devices | NOT IMPLEMENTED | PS/2 only |
| Real PS/2 hardware / laptop touchpads | UNTESTED | |

## Graphics and desktop

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| Framebuffer discovery and pixel formats (32/24/16 bpp, any channel order) | PARTIAL | conversion unit-tested; only 32 bpp XRGB seen on a device (QEMU) |
| Back buffer, dirty-rectangle presentation, clipping, alpha | WORKING | unit tests + screenshots |
| Anti-aliased shapes, gradients, shadows, bitmap text | WORKING | unit tests + screenshots |
| Resolution | PARTIAL | 1280x800 requested in `limine.conf`; any resolution the firmware offers should work but only 1280x800 was run |
| Wallpaper, branding, taskbar, launcher, shortcuts, cursor | WORKING | screenshots; clicks on all of them verified |
| Clock and uptime labelled in the taskbar | WORKING | UTC from the RTC |
| Window manager: focus, z-order, drag, resize, minimise, maximise, close | WORKING | each verified by the smoke test through the log |
| Window clipping / repainting correctness | WORKING | damage tracking property-tested; overlapping windows verified visually |
| Multiple monitors, HiDPI scaling, GPU acceleration | NOT IMPLEMENTED | |
| Window animations, translucency of windows | NOT IMPLEMENTED | |

## Applications (kernel-resident, not isolated processes)

| App | Status | Notes |
| --- | --- | --- |
| Tiger Terminal | WORKING | 32 commands (`help clear echo about uptime mem ls cat cd pwd mkdir touch rm cp mv stat head tail wc grep hexdump date cpu display dmesg mounts ver open history reboot shutdown exit`), history, Tab completion, redirection (`>`, `>>`), scrollback. Tab and redirection verified end to end; most other commands verified only by being executed. No pipes, no scripting, no external programs |
| Tiger Files | WORKING | browse, places, inspect/preview, new file/folder, delete, open in Notes; keyboard navigation, create and delete verified; mouse list interaction and scrollbar dragging are UNTESTED |
| Tiger Notes | WORKING | typing, selection, clipboard, auto-indent, scrolling; open/save verified end to end; mouse selection and double-click word select are UNTESTED; undo/redo is NOT IMPLEMENTED |
| Tiger Settings | WORKING | accent, wallpaper, desktop shortcuts, clock format, pointer speed; accent change verified; the other controls are UNTESTED end to end |
| Tiger About | WORKING | all values read from the live kernel |

## File systems and storage

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| VFS with mount table | WORKING | host tests |
| RAM file system | WORKING | **volatile** — contents are lost on shutdown; 32 MiB cap |
| initramfs (Limine module, ustar) | WORKING | 7 files unpacked each boot |
| `/sys` generated file system | WORKING | `cat /sys/...` verified |
| Disk drivers, persistent file systems | NOT IMPLEMENTED | no AHCI/NVMe/virtio-blk driver, no FAT/ext driver in the kernel |

## Power

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| Shut down (ACPI S5) | WORKING | smoke test: the VM powers off; uses the FADT and the DSDT `_S5_` object found by byte-pattern scan |
| Restart | WORKING | smoke `--reboot`: the 8042 reset pulse resets the machine (QEMU exits under `-no-reboot`); the triple-fault fallback has never been exercised |

## Not implemented (by design, for now)

Ring-3 user space, system calls, ELF loading, process isolation, preemptive scheduling,
persistent storage, USB, networking, audio, SMP, ACPI beyond power-off, hardware graphics
drivers. See [ROADMAP.md](ROADMAP.md).
