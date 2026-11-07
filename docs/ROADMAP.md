# Roadmap

Implemented and tested: isolated Ring 3 processes, preemptive scheduling, a
bounded window protocol, six Ring 3 desktop applications, process capabilities,
a persistent copy-on-write home, and the resource-exhaustion and hostile-client
checks listed in [VALIDATION.md](VALIDATION.md). Items below are future work and
must not be presented as existing capabilities.

## Scheduler and responsiveness

* **IRQ-driven virtio requests and a sleeping filesystem lock.** Today every disk
  request is polled with interrupts disabled under the VFS lock, so a large write
  freezes input and preemption for its duration. The wall-clock deadline only
  guarantees that a hung device cannot wedge the kernel forever. This is the most
  valuable stability item left.
* Owned kernel stacks/continuations for blocking workers; retain the current
  no-blocking-syscall-stack rule until this exists.
* Fallible allocation for the incidental kernel strings and vectors that can still
  be fatal under memory exhaustion. Priorities and measured scheduling latency.

## Graphical protocol and toolkit

* Shared pixel surfaces with an explicit lifetime and aliasing proof, replacing
  the current bounded copies. Until then copying is the safe, documented design.
* Cursor-shape requests, a window-resize protocol that lets an application refuse
  or constrain a size, and an application-visible minimise/restore event.
* Use the existing, tested `ContextMenu` control: desktop (wallpaper, taskbar) and
  per-application context menus, then drag and drop and a richer text control
  (multi-line field, selection, clipboard shortcuts) in TigerUI itself rather than
  only in Notes.
* File-type associations beyond text-in-Notes and ELF-as-process.
* Route stdout to the launching terminal and add proper tty semantics. Stdout is
  logged; stdin is a nonblocking 256-byte queue.
* TLS, dynamic loading and richer allocation only with explicit ABI contracts and
  isolated-fault tests.

## Security model

* Users, file ownership and modes. Today there is one session; every process can
  read every file and share the clipboard, and mutation is restricted by path.
* Capabilities are a fixed set of four granted at launch. Finer grants (a Settings
  scope, per-directory write access) and revocable handles would need a design
  of their own.

## Storage

* Host-interoperable FAT32 or another mature persistent format, with migration for
  the native formats.
* Torn-sector, device-cache and interrupted-write testing before any
  crash-consistency claim. The existing fault tests inject failures at simulated
  write-request boundaries only.
* Modern virtio PCI/MMIO, AHCI/NVMe and physical-hardware validation.

## Desktop and hardware

* Profile input/frame latency under filesystem/process load.
* Resolution handling beyond the modes the firmware offers; HiDPI scaling.
* Keyboard layouts/LEDs, Unicode input, USB HID, virtio GPU/network/audio.
* MADT/IOAPIC and LAPIC timer. SMP requires replacing single-CPU assumptions.
* Run on WHPX/KVM and on physical hardware; CI with pinned Rust/QEMU/OVMF and
  retained configuration-specific evidence.
