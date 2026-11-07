# Roadmap

Isolated userspace, preemptive scheduling and a persistent home are implemented.
[VALIDATION.md](VALIDATION.md) records the actual checks. Items below are future
work and must not be presented as existing capabilities.

## Scheduler and responsiveness

* IRQ-driven virtio requests, sleeping filesystem mutexes and safe cancellation.
* Owned kernel stacks/continuations for blocking workers; retain the current
  no-blocking-syscall-stack rule until this exists.
* Resource quotas, fallible kernel allocation and long-duration spawn/kill/wait
  stress. Priorities and measured scheduling latency after correctness.

## Userspace migration

* Versioned window creation/event queues and validated shared pixel surfaces.
* Move a small editor into an ELF while preserving trusted Notes as a fallback.
* Route stdout to launching terminals, add asynchronous exit notifications and
  proper tty semantics. Current stdout is logged; stdin is nonblocking.
* TLS, dynamic loading and richer allocation only with explicit ABI contracts
  and isolated-fault tests.

## Storage

* Host-interoperable FAT32 or another mature persistent format. Keep existing
  snapshot volumes readable and provide migration.
* Torn-sector/device-cache/interrupted-write testing before crash-consistency
  claims. Alternating banks alone do not establish power-loss guarantees.
* Handles, partial I/O, larger files, permissions and resource accounting.
* Modern virtio PCI/MMIO, AHCI/NVMe and physical-hardware validation.

## Desktop and hardware

* File dialogs, search/replace, drag-and-drop and broader selection testing.
* Profile input/frame latency under filesystem/process load; preserve damage
  redraw and avoid repainting unchanged surfaces.
* General userspace-owned windows with compositor disconnect cleanup.
* Keyboard layouts/LEDs, Unicode input, USB HID, virtio GPU/network/audio.
* MADT/IOAPIC and LAPIC timer. SMP requires replacing single-CPU assumptions.
* CI with pinned Rust/QEMU/OVMF and retained configuration-specific evidence.
