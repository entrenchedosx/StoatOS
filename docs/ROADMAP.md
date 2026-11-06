# Roadmap

The kernel and desktop are deliberately structured so that the big missing pieces slot in
without rewriting what exists. This is the order in which they would be built.

## 1. Cooperative → preemptive tasks

* The interrupt stubs already save a full `TrapFrame`; add a `Task` with its own kernel stack
  and a context switch in the timer IRQ path.
* Move the desktop event loop into a task; give blocking primitives (sleep, wait-for-input)
  a wait queue instead of the current polling loop.
* Replace the PIC/PIT with IOAPIC routing and the LAPIC timer (needs a MADT parser).

## 2. User space

* Syscall entry (`syscall`/`sysret`, MSRs `STAR`/`LSTAR`/`FMASK`); the GDT already has user
  descriptors in a `sysret`-compatible order.
* Per-process address spaces (clone the kernel half of the PML4), user stacks, `swapgs` in
  the interrupt stubs for ring-3 entries.
* An ELF loader over the VFS; a minimal libc-free runtime crate (`tiger-rt`) for apps.
* A window protocol: the `apps::App` trait (events in, pixels/requests out) is shaped for this.
  Application surfaces would become shared memory mapped into the app and the compositor.

## 3. Storage

* PCI enumeration, then virtio-blk (easy to test under QEMU) and AHCI/NVMe for real machines.
* A FAT32 driver first (the boot partition is FAT32 already), then a native file system.
* Mount it through the existing `FileSystem` trait; give Settings a persistent backing file.

## 4. Desktop depth

* Undo/redo and find in Tiger Notes; a real file-open dialog; drag-and-drop between windows.
* Keyboard layouts beyond US; keyboard LEDs; IME-free text input for more of Unicode.
* USB (xHCI) HID for keyboards and mice; PS/2 stays as the fallback.
* Window animations and translucency using the existing alpha compositor; multi-monitor.

## 5. Hardware and platform

* Native GPU drivers (start with virtio-gpu and Bochs/QEMU std VGA mode setting).
* Networking (virtio-net, then a small TCP/IP stack), audio (Intel HDA).
* Real-hardware bring-up: PS/2 quirks, ACPI beyond S5, SMP.

## Quality work that should not wait

* Run on physical hardware and fix what that finds (none of it has been tried).
* Exercise heap exhaustion and other rare failure paths in the smoke test.
* Add a CI workflow that runs `cargo xtask test` and `cargo xtask smoke --tcg`.
