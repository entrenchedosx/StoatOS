# TigerOS 0.4 handoff

This document began as a snapshot of the 0.3.1 hardening tree. Its historical sections
describe the starting point for the 0.4 work; the delta below records what 0.4 added.
It is not a promise that unimplemented interfaces exist. The authoritative details remain
[ARCHITECTURE.md](ARCHITECTURE.md), [ABI.md](ABI.md), [GUI.md](GUI.md),
[STORAGE.md](STORAGE.md) and [STATUS.md](STATUS.md), but some of those documents
predate the 0.3.1 compositor and suppression changes; the corrections are noted at
the end.

Starting commit for this run: `749c432` (`Fix frame-cleanup race in housekeeping`).
Ending code commit: `cba7497` (`Bound compositor lock holds and protect sleeping
virtio waiters`); the handoff itself is committed immediately afterwards.

A later 0.4 game-platform extension is recorded in [VALIDATION.md](VALIDATION.md):
`tiger-game` services, microsecond/memory diagnostics, selectable asset packs, and a
partial native TigerMC component built from the preserved Horizon core. It does not
change the claims below about the complete game, Rust `std`, GPU support or
physical hardware.

## 0.4 delta (implemented)

* Scheduler: up to 16 user threads per process, 160 task slots, a separate
  31-process-leader limit, THREAD_CREATE/EXIT/JOIN/GETTID, per-thread stacks and
  FS-relative TLS. A leader and its siblings share CR3, heap, windows, capabilities
  and stdin; each task has its own frame, stack, TLS, FS base and FPU state.
* Synchronisation: FUTEX_WAIT/FUTEX_WAKE on process-local aligned words, timed
  waits, and futex-backed `tiger-rt::sync::Mutex`/`Condvar`. `platform-demo`
  exercises contended aggregation, preemption, TLS isolation and slot reuse.
* TLS: validated `PT_TLS` initial-exec templates, 16 KiB per-thread slots, x86-64
  variant-II thread pointers, and scheduler FS-base switching. No dynamic TLS or
  userspace FSGSBASE.
* External apps: standalone Cargo packages outside the workspace,
  `cargo xtask native`, `/etc/startup-apps` packaging and an end-to-end GUI/
  filesystem demo. See [NATIVE_APPS.md](NATIVE_APPS.md).
* Game extension (later, separate validated work): `tiger-game` window/input/time/
  asset services and a partial native TigerMC component executing real
  `horizon-core` terrain code and exported assets in Ring 3. QEMU passes 13/13 over
  two boots; the complete TigerMC client is still not a TigerOS application.
* Still absent: Rust `std`/libc/pthreads, signals, dynamic linking, networking,
  audio, SMP and hardware validation.

## 1. Kernel and userspace architecture

> Historical 0.3.1 details follow. Statements below that user threads/TLS are
> absent, that the scheduler has 34 slots, or that TLS is unsupported are superseded
> by the 0.4 delta above and by [ABI.md](ABI.md)/[STATUS.md](STATUS.md).

* Single-CPU, higher-half, monolithic x86-64 Rust kernel. UEFI/OVMF boots pinned
  Limine v12.9.6 (base revision 6). The kernel has its own page tables, a guarded
  boot/entry stack, a TSS with a 256 KiB RSP0 entry stack, IST stacks for #DF/NMI/#MC,
  and an IDT whose only DPL3 gate is `int 0x80`.
* No SMP, no IOAPIC routing, no LAPIC timer, no MSI other than the hand-programmed
  virtio-blk MSI-X vector, and no general-purpose kernel-thread API. The PIT runs at
  approximately 1 kHz through the PIC/local-APIC virtual wire; TSC calibration and a
  latch keep uptime monotonic when QEMU delivers PIT ticks late.
* The scheduler has 34 slots: desktop PID 0, the idle kernel thread, the filesystem
  worker (`kfs`), and at most 31 user processes. User PIDs are monotonic; a slot is
  reusable only after the desktop's housekeeping reaps the terminated address space.
  States are runnable, sleeping, waiting, GUI-waiting, kernel-sleeping, filesystem-
  waiting and terminated. Four PIT ticks form the round-robin quantum. TrapFrame,
  CR3 and aligned FXSAVE64/FXRSTOR64 state are switched together.
* Every user process is a static x86-64 `ET_EXEC` ELF in Ring 3 with a private
  lower-half PML4 and shared supervisor upper-half mappings. User images live in
  `0x00400000..0x40000000` (16 MiB total), private allocations in
  `0x60000000..0x64000000`, the stack below `0x7fff0000`, and shared surface slots at
  `0x40000000` (eight 16 MiB slots). The loader validates bounds, W^X, overlapping
  segments, BSS and the entry point; dynamic linking, relocations, TLS, `PT_INTERP`
  and AVX/XSAVE are unsupported.
* A system call enters through the interrupt gate with IF cleared and runs on the
  shared kernel stack while holding the scheduler lock. It must not block. Filesystem
  calls validate arguments, enqueue an `FsRun` closure, put the process in `FsWait`,
  and return `DEFERRED`; `kfs` runs the job with interrupts enabled behind a sleeping
  `KMutex` and writes the result into the sleeper's saved `rax`. The filesystem
  worker has a 256 KiB stack without a guard page.
* virtio-blk has one queue with eight slots, a hand-programmed MSI-X vector, and
  interrupt suppression while requests are outstanding. A waiter marks itself
  asleep under the queue lock; while any waiter is asleep, a submission may not
  enable suppression. `/sys/storage` exposes `io_suppressed_with_sleepers` and the
  live `io_sleepers` count, and the desktop workload asserts both return to zero.
* Six desktop applications run as isolated Ring 3 processes by default: Terminal,
  Files, Notes, Settings, About and Processes. The original kernel-hosted versions
  remain available with `--legacy` and are regression-tested separately. The
  compositor, window manager, input dispatch and desktop task run in the kernel.
* `tiger-rt` is `no_std`: entry/panic support, ABI wrappers, a fallible `Pages` type,
  and a userspace global allocator built from bounded 1 MiB first-fit arenas (at most
  24 retained per process; large surfaces use owned page ranges). There is no std,
  libc, pthread, TLS or dynamic loader.

## 2. Syscall and application interfaces

`int 0x80`, ABI version 1. `rax` selects the call; `rdi`, `rsi`, `rdx`, `r10` carry
arguments; the signed result is in `rax`. Pointers are validated page by page before
copying through owned physical pages; no Rust reference, trait object, `String`
layout or null-terminated string crosses the boundary. Errors are negative
conventional values (`-1` permission, `-2` absent, `-11` retry, `-12` no memory,
`-13` access denied, `-14` bad user memory, `-16` busy, `-22` invalid, `-28` no
space/quota, `-38` unknown).

The stable call groups are:

* Process/IO: VERSION 0, WRITE 1, EXIT 2, SLEEP 3, TIME 4, GETPID 5, READ_FILE 6,
  WRITE_FILE 7, REMOVE 8, SPAWN 9, ALLOC 10, GUI_TEXT 11, YIELD 12, WAIT 13,
  READ_INPUT 14, FREE 15, READ_DIR 24, STAT 25, MKDIR 26, PROCESS_INFO 27, KILL 28,
  SEND_INPUT 29, LAUNCH_APP 30, LAUNCH_ARG 31, POWER 32, SYSTEM_INFO 33, READ_AT 34,
  WRITE_AT 35, TRUNCATE 36, RENAME 37, SYNC 38, SETTINGS_GET 40, SETTINGS_SET 41,
  PROCESS_MESSAGES 42.
* Windows: WINDOW_CREATE 16, WINDOW_DESTROY 17, WINDOW_PRESENT 18,
  WINDOW_EVENT 19, WINDOW_TITLE 20, CLIP_SET 21, CLIP_GET 22, GUI_WAIT 23,
  WINDOW_CANCEL_CLOSE 39, SURFACE_MAP 43, SURFACE_PRESENT 44, SURFACE_UNMAP 45.

`WINDOW_CREATE` takes a 112-byte `CreateSpec`; client areas are 64..=1920 by
64..=1080 pixels, at most four windows per process and eight globally, and a 32 MiB
surface budget. `WINDOW_PRESENT` takes a 40-byte `PresentSpec` (six u32 fields plus
u64 pixels and u64 byte length); a single transfer is at most 256 KiB and source
stride/padding is validated. `WINDOW_EVENT` returns a 32-byte `Event` (KEY, POINTER,
FOCUS, RESIZE, CLOSE, POINTER_LEFT, OVERFLOW, SETTINGS). Event queues hold 64 entries
and report overflow rather than growing without bound.

Filesystem mutation is limited to paths under `/home` and `/tmp` after resolving
`.` and `..`; `/bin`, `/etc`, `/sys` and roots are read-only to userspace. Four
capabilities are fixed at creation: `KILL_ANY`, `POWER`, `LAUNCH`, `SETTINGS`.
Everything spawned by a process starts with none. There are no users, file owners,
modes, file descriptors, pipes, sockets or signals.

Filesystem calls block by sleeping in `FsWait` (READ_FILE, WRITE_FILE, REMOVE,
SPAWN, READ_DIR, STAT, MKDIR, READ_AT, WRITE_AT, TRUNCATE, RENAME, SYNC). The
desktop's own file access uses the same VFS mutex and can wait behind a worker job.
Other calls run to completion on the trap stack with interrupts off; this is the
source of the remaining present-time latency described below.

## 3. Memory management and graphics APIs

Memory:

* Bitmap physical-frame allocator with contiguous allocation, zeroing, double-free
  detection and a growable linked-list kernel heap (`0x6000_0000..0x6400_0000` in
  user space maps to the supervisor heap window). Kernel W^X and a PAT
  write-combining framebuffer mapping are in place. Bootloader memory that Limine
  marks reclaimable is returned after boot.
* `AddressSpace` owns the lower-half page tables and user frames. It validates whole
  ranges for read/write before copying; user buffers cannot point at supervisor
  memory, shared surface mappings or freed pages. New frames are zeroed and W^X is
  enforced.
* Shared surfaces use `memory::shared`: a fixed table of 16 `RunId` slots, each one
  physically contiguous, zeroed run. Reference counts cover the window and every
  user mapping; a stale `RunId` is harmless because the slot has a generation. Runs
  are freed when the last reference drops. `surface-probe` checks runs/frames return
  to baseline after hostile churn and process death.

Graphics:

* `tiger-gfx` provides owned `Surface`/`Canvas` clipping, alpha, shapes, shadows and
  bitmap fonts. The compositor renders into a kernel back buffer and copies only
  damaged rectangles to the framebuffer.
* A window has either a kernel-owned copy surface or a shared run with two pixel
  buffers. Copying presents copy the client's validated pixels into the kernel
  surface; shared presents flip the finished buffer to front in O(1) and return the
  other buffer. By default the kernel synchronizes the damaged rectangle into the
  retiring buffer; `PRESENT_FULL_REDRAW` skips that copy for clients that redraw all
  pixels.
* The compositor now copies a copy-mode window in 32-row bands, taking the window-
  server lock per band, so a whole-window blit no longer masks interrupts. Copying
  presents are tiled by the v1 protocol and are not atomic whole-frame snapshots.
  Shared composition retains one run reference, resolves the extent once, reads in
  32-row bands and restarts up to three times if a flip occurs mid-composition, so a
  well-behaved client never shows a mix of two frames. A resize gives the window a
  new run; the client's old mapping keeps its frames alive until it maps again, and
  presents against the old run return `SURFACE_STALE`.
* There is no GPU acceleration, vsync, multi-monitor support, HiDPI scaling, runtime
  mode change, cursor-shape protocol, window transparency or shared surface between
  processes. The framebuffer is presented through a software back buffer.

## 4. Supported Rust/runtime capabilities

* `x86_64-unknown-none`, `no_std`, no red zone. Static `ET_EXEC` only; the userspace
  linker script puts RX/R/RW at low addresses. Programs must not enable AVX/XSAVE,
  set IOPL/IF, or use TLS/FSGSBASE.
* Legacy x87/MMX/XMM state is saved and restored across preemption. Floating point
  and SSE code compiled for the target work; extended vector state does not.
* `tiger-rt` wrappers, `tiger-ui` `Window` and controls, `tiger-gfx` drawing,
  `tiger-protocol` wire types, and `alloc` collections are available. The global
  allocator is bounded by the process heap window; ordinary `Vec` allocation failure
  aborts the process (the kernel contains the fault).
* User programs have one thread of control. There is no `std`, libc, `futex`, signal,
  `mmap` beyond ALLOC, file descriptor, `poll`, socket, DNS, TLS, dynamic library,
  environment block, current-working-directory syscall, or general clock beyond
  monotonic milliseconds and the kernel's RTC-derived wall clock text.
* Input is a bounded per-process stdin queue (256 bytes) plus window events (64
  entries). There is no tty line discipline, pipes, job control or terminal stdout
  routing; stdout goes to serial/dmesg and PROCESS_MESSAGES displays GUI text.

## 5. Missing standard-library and threading functionality

For larger native Rust applications, the main gaps are:

* No `std` port or libc. `std::thread`, `std::sync::Mutex`, `Condvar`, `mpsc`,
  `std::time::Instant` beyond the provided wrappers, `std::fs`, `std::net`,
  `std::process` and panic unwinding are absent.
* No user-space threads, clone/futex, TLS, thread-local allocator state, signals or
  async executor. The scheduler switches processes, not threads within a process.
* No dynamic loader, shared libraries, relocations or `dlopen`; everything is
  statically linked into one ELF.
* No general virtual-memory API (mmap/mprotect/brk); only page-granular ALLOC/FREE
  inside the fixed heap window. No stack growth or guard page for user stacks beyond
  the fixed mapping, and no guard page under the 256 KiB filesystem-worker stack.
* No file descriptors, directories as handles, seekable open files, permissions or
  users. File I/O is path-based and limited to 64 KiB per call (256 KiB surface
  transfer, 16 MiB image, 4 KiB COW blocks).
* No networking, audio, USB, GPU, gamepad, camera, clipboard images or interprocess
  shared memory. Only the boot CPU exists; there is no SMP or CPU affinity.
* Kernel allocation failure is still fatal outside the bounded surface/GUI paths;
  there is no general kernel-OOM recovery, and the heap does not shrink.

## 6. Current graphics, audio and networking limitations

* Graphics: software-only, 32 bpp XRGB framebuffer in practice (other formats have
  conversion code but only 32 bpp was observed), default 1280x800, damage-rectangle
  presentation, no vsync, no GPU, no hardware cursor, no animations/transparency, no
  multi-monitor/HiDPI, no fullscreen or runtime resolution change. Window resize is
  desktop-driven and cannot be constrained by the client. Copy presents are
  tile-visible rather than atomic; shared presents are flip-consistent for a
  well-behaved client. Six apps are the tested workload; eight windows is the server
  maximum.
* Audio: **not implemented**. There is no audio device, mixing, PCM, MIDI or
  synchronization API.
* Networking: **not implemented**. No NIC driver, IP/TCP/UDP, sockets, DNS, TLS or
  HTTP client. virtio-net is not present.
* Input: PS/2 keyboard and mouse only (plus QEMU vmmouse absolute pointing). US
  keyboard layout, no LEDs, no USB HID, touchpad, gamepad or IME. Pointer/keyboard
  events are best-effort under overflow.
* Storage: native Tiger COW FS v2 only at `/home`; not FAT32/ext4, no host-compatible
  format, no crash/power-loss consistency claim, one VFS mutex, one virtio queue.

## 7. Issues that could block a native Rust game / Minecraft port

1. No `std`, threads, TLS or dynamic libraries; a game engine's job system, asset
   loader and networking stacks would need ports or replacements.
2. No GPU/OpenGL/Vulkan/software rasterizer contract beyond TigerUI's CPU canvas;
   the compositor is a 32-row-band software blit, measured around 0.6–2.6 ms per
   800x600 copy-mode paint and 0.8–3.6 ms for shared composition on TCG, and the
   present path still spends roughly 0.8–3.3 ms per tile-syscall with interrupts off.
3. No audio and no networking, both required by a complete Minecraft-like port.
4. Single CPU, 31 process slots, no user threads, no priority scheduling. World
   generation, chunk meshing and simulation would compete with composition and the
   single filesystem worker.
5. Memory: the tested floor is 128 MiB; with six apps about 9k–11k frames are free at
   128 MiB, and the kernel heap is 45–53 MiB. Large voxel worlds, meshes and audio
   buffers need a new memory budget and probably a reclaimable/shrinkable heap.
6. Storage throughput and latency: 64 MiB of COW I/O takes roughly 5–15 s wall time
   in TCG (host-dependent), with 64 KiB maximum per file syscall and 4 KiB COW blocks;
   there is no asynchronous file API, mmap or asset streaming path.
7. No standard timing/graphics/input event loop beyond `GUI_WAIT` and 1 ms uptime;
   no vsync, no frame deadline, no audio clock.
8. No suspend/save-state, no process sandbox beyond capabilities, no file
   permissions, and no crash-consistency guarantee for saves.
9. Copy presents are tiled, shared presents need a client that respects front/back
   ownership, and the compositor can restart shared frames; a game renderer must
   handle `SURFACE_STALE`, resize events and flip synchronization.
10. Hardware validation is absent: all evidence is QEMU 11.1/OVMF TCG on one Windows
    host (WHPX unavailable); SMP, real devices, real timing and real GPU behavior are
    unverified.

## 8. Exact verified test commands

Run from the repository root on the Windows host with QEMU installed (the xtask uses
`C:\Program Files\qemu\qemu-system-x86_64.exe`; TCG is the verified accelerator):

```text
cargo fmt --all -- --check
cargo xtask test
cargo clippy --workspace --exclude tiger-userspace --all-targets -- -D warnings
cargo clippy -p tiger-kernel --target x86_64-unknown-none -- -D warnings
cargo clippy -p tiger-kernel --target x86_64-unknown-none --features fault-test-disk -- -D warnings
cargo clippy -p tiger-userspace --target x86_64-unknown-none -- -D warnings
cargo xtask build

cargo xtask smoke --tcg
cargo xtask smoke02 --tcg --mem 512
cargo xtask smoke02 --tcg --mem 128
cargo xtask smoke02 --tcg --mem 256
cargo xtask gui-fault --tcg
cargo xtask disk-fault --tcg
cargo xtask smoke --fault pagefault --tcg
cargo xtask smoke --fault stack-overflow --tcg
cargo xtask smoke --fault oom --tcg
```

Use a new writable data image for every concurrent-free run: xtask creates a fresh
one per evidence directory. Never point two QEMU processes at the same writable
image. `--release` and `--resolution 1024x768` have historical passing runs; rerun
them before relying on either. `cargo xtask smoke02 --mem 128` is the tight memory
case; below 128 MiB the kernel is not reached on this firmware.

On the 0.3.1 tree, the host suite is 304 tests (19 + 8 + 64 + 38 + 9 + 16 + 86 + 46 +
18), all passing. The final 512 MiB and 128 MiB smoke02 runs each passed 140 checks
(the previous 138 checks plus the suppression invariant and the live-waiter release
check). Disk fault passed 141/141, GUI fault 47/47, legacy 94/94, and page-fault,
stack-overflow and OOM 8/8 each, all on the final tree.

## 9. Remaining bugs and technical debt

* **Copy-present syscall latency.** The 256 KiB bounded transferring present still
  runs entirely inside the scheduler-locked system call. The final 512 MiB GUI
  benchmark measured 2,107–2,160 µs, the 128 MiB benchmark 3,130–3,320 µs, and the
  512 MiB I/O-under-load phase 1,784 µs (an earlier same-code 512 sample was
  832–1,052 µs). The 512 MiB GUI benchmark had 0–2 sections over 1 ms, but the
  512 MiB I/O load had four, including a 3,348 µs lock section. Moving the second
  copy to a worker requires a deferred ABI/result path, not just a lock change.
* **Shared-sync present latency.** A non-full-redraw shared present copies the
  damaged rectangle inside the scheduler-locked syscall: 815–994 µs in the final
  512 MiB run, 820–957 µs at 128 MiB, and 631–1,073 µs in the earlier sample. The
  full-width contiguous fast path is in place; a deferred copy is not.
* **Shared-frame release.** `memory::shared::release` currently frees each physical
  frame while holding the shared-frame table lock, and some callers hold the GUI or
  scheduler lock. A full-HD surface is thousands of frees. This was not isolated as a
  measured >1 ms section in the final runs, but it is a credible long-critical-section
  and memory-accounting risk; deferred/free-outside-lock drainage is the natural fix.
* **Resize/present race coverage.** `surface-probe` covers stale constants and
  churn, but the dedicated resize-racing-present and flip-during-banded-compose tests
  requested by the roadmap are still missing. The full scenario resizes desktop
  windows and exercises the stale path indirectly.
* **Compositor copies are banded, not deferred.** GUI-benchmark lock holds are now
  49–278 µs, but copy-mode composition still performs the whole blit in 32-row
  chunks and does not promise a whole-frame snapshot. One I/O-under-load sample
  still produced a 3,348 µs lock section. Shared composition restarts on a flip,
  bounded at three.
* **VFS single lock.** The desktop's own file access can wait behind the filesystem
  worker's `KMutex`; the worker stack has no guard page; there is no general driver
  thread API.
* **GUI allocation paths.** `WINDOW_CREATE` title strings and some status/notification
  paths still use infallible `String` allocation under memory pressure; the OOM
  scenario does not create a window at the same time.
* **Outliers and environment.** Disk and present timings vary substantially between
  TCG runs; one 256 MiB I/O run measured 17.9/27.3 s while 128 MiB measured
  10.5/11.9 s and 512 MiB 5.6/4.8 s. Treat single runs as samples, not guarantees.
  No WHPX/KVM, SMP, physical hardware or real device has been tested.
* **Docs drift.** `ARCHITECTURE.md` still says shared surfaces are future work and
  describes an exact free-frame assertion that was removed after it proved racy;
  `STORAGE.md` still describes 4 KiB requests/suppressed interrupt notifications;
  `STATUS.md`/`VALIDATION.md` quote 138 smoke02 checks and 139 disk-fault checks,
  while the 0.3.1 tree has 140 and 141 respectively.
  Update those documents when the next agent touches the corresponding subsystems;
  do not use their stale numbers as current evidence.
