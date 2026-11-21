# Roadmap

**Purpose:** the canonical list of future work and milestone sequencing.
**Assumes:** current capabilities are defined by [STATUS.md](STATUS.md), not by
the “Done” notes here. A feature document should link here rather than maintain
a second roadmap.

Implemented and tested in 0.4: isolated Ring 3 processes with native threads and
static TLS, futex-backed synchronization, an external Cargo app build/deploy
workflow, a bounded window protocol, six Ring 3 desktop applications, process
capabilities, a persistent copy-on-write home, and the resource-exhaustion and
hostile-client checks listed in [VALIDATION.md](VALIDATION.md). Items below are
future work and must not be presented as existing capabilities.

## 3.1 hardware foundation

* **Done (Phase 2):** validated ACPI/PCI discovery; functional single-CPU IOAPIC
  redirection with vector allocation, mask/unmask, GSI translation, cleanup and
  accounting; a genuine virtio-blk INTx completion through GSI 23/vector `0x60`
  on q35; a verified PIC fallback on pc; exclusive PCI device/BAR `Claim`s and
  a legacy-32-bit `DmaBuffer`; read-only AHCI/NVMe capability probing; `/sys/net`,
  `/sys/interrupts` and `/sys/storage` reporting; and the System tab's grounded
  hardware view with scrolling.
* **Next:** ACPI `_PRT` and legacy interrupt-source-override lookup so arbitrary
  physical devices route without a test swizzle; then LAPIC timer calibration;
  only afterwards per-CPU data, AP startup, IPIs and SMP. xHCI/HID and AHCI/NVMe
  block drivers remain separate milestones.
* **Not claimed:** physical hardware, SMP execution, USB, NVMe/AHCI block I/O,
  AML power management, multi-user permissions, secure updates or an installer
  write path.

## Desktop usability

* **Done in the 0.8 desktop work** ([DESKTOP_0.8.md](DESKTOP_0.8.md)): window snapping and Super shortcuts, Alt+Tab
  by recency, resize from every edge, live interactive Terminal programs, Notes and Files data-safety fixes,
  application notifications (ABI 1.3). Next: select and copy Terminal output, word wrap in Notes, one shared
  text-input control for every application, an Alt+Tab switcher overlay, a breadcrumb bar and type-ahead in
  Files, `;`/`&&`/globbing and job control in the shell, a real pty-like terminal device (so programs can see a
  tty), and session management (log out).

## Graphics

* **Done:** TigerGlass frosted-glass compositing on the CPU, now extended by the Liquid Glass material and motion system ([LIQUID_GLASS.md](LIQUID_GLASS.md)). The old [TIGERGLASS.md](TIGERGLASS.md) record is archived history. Next: a persistent blur
  cache that survives unrelated damage, glass for application-drawn surfaces (sidebars, which need a per-region material
  request in the window protocol), a light theme (the palettes are constants today), more animation (close, menus,
  launcher, notifications) once frame times allow, and drag and resize measurements on hardware.

## Scheduler and responsiveness

* **Done in 0.4:** up to 16 threads per process (160 tasks total), per-thread
  stacks/TLS/FS base, THREAD_CREATE/EXIT/JOIN/GETTID, FUTEX_WAIT/WAKE, and futex-
  backed Mutex/Condvar. `platform-demo` proves independent TLS values, preemption,
  timed waits, join, and stack/TLS slot reuse. Next: signals (and with them
  cancellation), per-thread stack guards, priority inheritance and a general
  kernel-thread API.
* **Done after 0.7:** a C `pthread` layer, `semaphore.h` and a thread-safe C library on
  these calls ([C_PROGRAMS.md](C_PROGRAMS.md#threads)); the join/slot-reuse defects it
  uncovered are fixed. Next for threads: a thread-creation path that does not map
  80 KiB eagerly (a create+join costs about 6 ms under TCG), lazily committed or
  guarded stacks, `<threads.h>`, timed `rwlock` waits, and a futex requeue so that
  `pthread_cond_broadcast` need not wake every waiter at once.
* **Done in 0.3:** interrupt-driven virtio-blk with a kernel worker thread and a
  sleeping VFS lock (see [PERFORMANCE_0.3.md](PERFORMANCE_0.3.md)). What is left of
  it: the VFS is still one lock, so the desktop thread's own file access can wait
  behind a worker job (the likely source of the 17 ms worst input latency seen under
  load); something still holds interrupts off for up to 14 ms during the load test;
  write throughput is 3.8x lower than the old polled path in the emulator.
* A general kernel-thread API so other drivers can block, a guard page under the
  worker stack, and letting more system calls (spawn's ELF load, `WAIT`, GUI calls)
  run off the shared trap stack. User system calls still run to completion with
  interrupts off.
* ACPI `_PRT` routing and a generic MSI/MSI-X allocator; IOAPIC routing itself is
  now guest-verified for virtio-blk on q35. Then a second queue / more devices.
* Fallible allocation for the incidental kernel strings and vectors that can still
  be fatal under memory exhaustion. Priorities and measured scheduling latency.

## Graphical protocol and toolkit

* **Done in 0.3:** shared double-buffered surfaces with reference-counted lifetime
  and a flip protocol (see [GUI.md](GUI.md)). The game extension adds a bounded
  native game window/input/frame API on the same protocol. Next: damage-only
  compositing that skips
  the window-manager backing copy, shared surfaces between processes (clipboard
  images, thumbnails), a test that provokes a resize racing a present and a flip
  during a banded compose, and GPU-style buffer import.
* Cursor-shape requests, a window-resize protocol that lets an application refuse
  or constrain a size, and an application-visible minimise/restore event.
* Use the existing, tested `ContextMenu` control: desktop (wallpaper, taskbar) and
  per-application context menus, then drag and drop and a richer text control
  (multi-line field, selection, clipboard shortcuts) in TigerUI itself rather than
  only in Notes.
* File-type associations beyond text-in-Notes and ELF-as-process.
* **Done in 0.7 for programs the Terminal launches:** standard output reaches the terminal through a pipe and
  standard input can be redirected. Still open: proper tty semantics (line discipline, echo, end of file on
  the console, a pty), output from programs the launcher starts, and interactive programs in the Terminal.
* Dynamic loading and a Rust `std` port (a C library now exists, see [C_PROGRAMS.md](C_PROGRAMS.md)) only with explicit ABI contracts and
  isolated-fault tests. Static initial-exec TLS and native threads now exist; do not
  confuse them with `std::thread` or a general TLS runtime.

## Native applications

* **Done in 0.4:** standalone Cargo package build, `/etc/startup-apps` deployment
  into a boot image, and an end-to-end external GUI/filesystem demo
  (`cargo xtask native --run`). See [NATIVE_APPS.md](NATIVE_APPS.md).
* **Done in the 0.4 game extension:** `tiger-game` shared-buffer windows, frame
  pacing, fixed-step updates, input edges, bounded assets/saves; selectable
  `/share/<name>` resource packing; a freestanding `horizon-core` port, exported
  world/texture data, and a Ring 3 TigerMC scene viewer verified over two QEMU boots
  ([TIGERMC_SOURCE.md](TIGERMC_SOURCE.md)). This remains a partial component.
* Complete TigerMC gameplay needs the client/server loop, full world generation and
  meshing, wgpu or another renderer, audio, networking, and Rust `std`/adapter work.
  Pointer lock and raw relative mouse input are also still missing.
* Package signing, an on-device installer/updater, a stable external SDK versioning
  policy and a larger public runtime (std subset, networking, allocator guarantees).
* More external examples: a CPU-bound simulation, a multi-window app, and a
  long-running app with fault/recovery coverage.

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
* Phase 2 added read-only AHCI/NVMe capability probing and a safe `DmaBuffer`;
  modern virtio PCI/MMIO, real AHCI/NVMe block I/O and physical-hardware
  validation remain future work.

## Desktop and hardware

* Profile input/frame latency under filesystem/process load.
* Resolution handling beyond the modes the firmware offers; HiDPI scaling.
* Keyboard layouts/LEDs, Unicode input, USB HID, virtio GPU/network/audio.
* MADT/IOAPIC and LAPIC timer. SMP requires replacing single-CPU assumptions.
* Run on WHPX/KVM and on physical hardware; CI with pinned Rust/QEMU/OVMF and
  retained configuration-specific evidence.
