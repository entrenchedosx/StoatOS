# StoatOS architecture

**Purpose:** explain how the kernel, processes, memory, storage, graphics and tooling fit together.
**Assumes:** basic x86-64 and Rust familiarity plus the README quick start; capability status is owned by
[STATUS.md](STATUS.md), not this design document.

StoatOS is an x86-64 monolithic Rust kernel. The original graphical desktop runs
as a preemptible kernel task alongside standalone Ring 3 ELF64 processes. A dedicated virtio-blk disk backs persistent /home. See
[STATUS.md](STATUS.md) and [VALIDATION.md](VALIDATION.md) for evidence and limits.

## Boot and CPU entry

UEFI/OVMF loads pinned Limine v12.9.6, the higher-half kernel ELF and initramfs.
StoatOS implements Limine base revision 6 bindings. _start switches to a guarded
512 KiB boot stack; owned boot information validates the handoff.

The GDT contains kernel and user code/data descriptors plus a TSS. RSP0 points
to a guarded supervisor-only 256 KiB entry stack; #DF, NMI and #MC use separate
guarded IST stacks. Syscalls never suspend a kernel continuation on RSP0, so
one entry stack suffices on the boot CPU.

The IDT stubs save a uniform TrapFrame: all GPRs, vector/error and hardware
RIP/CS/RFLAGS/RSP/SS. Only int 0x80 is DPL3. The interrupt gate changes stacks
through the TSS and clears IF before Rust dispatch. iretq restores the chosen
frame, including SS:RSP in long mode for both kernel and user contexts.

No kernel code uses GS-relative state; no user GS pointer is followed, so this
ABI needs no swapgs. Unused SYSCALL/SYSENTER entry paths are disabled explicitly.
FSGSBASE and OSXSAVE are disabled; each user thread still receives a private
IA32_FS_BASE for initial-exec TLS, while AVX remains unsupported. Userspace
requires NX/NXE, and CR0.WP enforces supervisor write protection.

The PIT supplies approximately 1 kHz through PIC/local-APIC virtual wire. IRQs
are acknowledged before scheduling. PS/2 handlers retain the bounded event
queue. ACPI MADT discovery identifies the IOAPIC, its ID, address and GSI base.
The IOAPIC redirection table is now programmed for registered routes: vectors
`0x60..=0x7f` are allocated uniquely, polarity and trigger flags are applied,
the local APIC is the destination, and release masks the GSI and clears the
handler. Dispatch is bounded and unhandled vectors are counted rather than
dispatched. A genuine virtio-blk legacy INTx completion has been verified on
q35 through GSI 23/vector `0x60`; the pc fallback restores PIRQ routing and
uses the legacy PIC when IOAPIC delivery cannot be verified. SMP startup and targeted IPIs exist for the named acceptance workloads; general
multicore scheduling, the LAPIC timer, generic MSI and USB remain unimplemented.

## Firmware and PCI discovery (3.1)

The boot path now reads the Limine RSDP and validates the RSDT/XSDT and each
table's signature, length and checksum through the direct map. `kernel/src/acpi.rs`
retains a structured `Platform` report covering FADT/S5, MADT local/x2APIC
processors, IOAPICs, interrupt-source overrides, MCFG ECAM ranges and HPET. A
missing or malformed RSDP is a warning, not a panic. This is table discovery,
not an AML interpreter or power-management implementation.

`kernel/src/pci.rs` probes the ACPI ECAM window when MCFG exists and falls back
to the architectural CF8/CFC mechanism otherwise. It enumerates every function
on the reachable buses, decodes BARs and MSI/MSI-X capability presence, and
records a stable boot-time registry. Each ECAM bus is mapped 1 MiB at a time so
enumeration does not reserve the whole 256 MiB configuration region. No BAR is
assigned by the enumerator. A separate `Claim` layer provides exclusive device
and BAR ownership to drivers, validates resource shape before use, reports the
owners through `/sys/pci`, and rolls back on failed probes. virtio-blk uses it
for its function and I/O BAR.

`/sys/acpi` and `/sys/pci` expose the validated reports. `/sys/install` is a
read-only installer plan: it parses an attached GPT/MBR, reports partitions and
refuses destructive installation. It cannot write. `cargo xtask hardware`
boots fifteen q35/pc variants, from one to eight exposed CPUs, with a
disposable GPT target, forced virtio-blk INTx through the IOAPIC, AHCI, NVMe,
xHCI input and the legacy PIC fallback; those runs are guest evidence, not
physical-hardware validation.

## Address spaces and ownership

| Window | Purpose |
| --- | --- |
| 0x00400000..0x40000000 | static user image, at most 16 MiB total rounded segments |
| 0x40000000..0x48000000 | eight 16-MiB shared-surface mapping slots |
| 0x0000100000000000..0x0000700000000000 | VMA arena: lazy anonymous, file and shared mappings (96 TiB) |
| 0x00007df000000000 | read-only signal-return trampoline, one page |
| 0x00007ffffffff000 | top of the main stack (grows down, guard page) |
| 0x00007e0000000000.. | per-thread TLS: 16 KiB used per 64 KiB slot |
| 0x00007ff000000000.. | per-thread 64 KiB stack, 128 KiB slot stride |
| HHDM, typically 0xffff800000000000 | supervisor direct map |
| 0xffffa00000000000 | shared supervisor heap window |
| 0xffffc00000000000 | uncached kernel MMIO |
| 0xffffffff80000000 | kernel RX/R/RW image sections |

The bitmap frame allocator, kernel W^X, framebuffer PAT mapping, guarded stacks
and growable linked-list heap remain. Each user process owns a PML4, lower-half
table frames and user pages. Its upper 256 PML4 entries share long-lived
supervisor tables. Heap growth stays inside this shared hierarchy.

memory/user.rs rejects W+X, zero-fills new frames and tracks ownership. The
host-tested stoat-elf parser validates the entire static x86-64 ET_EXEC before
allocation: bounds, program headers, alignment, readable non-overlapping
segments, BSS, permissions and executable entry. A static PIE is accepted with
`R_X86_64_RELATIVE` relocations, and `PT_INTERP` may name the system dynamic
interpreter; other relocations belong to that interpreter. A validated
`PT_TLS` template is copied into every thread's private TLS slot, and the
scheduler sets that thread's FS base.

Syscalls check the entire address range and output write permission before
copying through owned physical pages' HHDM aliases. They never form Rust
references to unchecked user addresses. Null, unmapped, supervisor,
noncanonical, overflowing and cross-page buffers are rejected. IF remains
clear and no sibling user thread can change mappings during the copy.
Private mapping records are sorted after a successful map; per-page validation,
copying and executable-entry checks use binary lookup. Unmapping compacts the
records once without allocating, preserving that order. Failed map rollback
returns only the newly appended frames, leaving the prior sorted records intact.

The desktop reaper frees only inactive user spaces and records their exact
owned-frame count before teardown. Global free counts are diagnostic because
other tasks can allocate while reaping runs with interrupts enabled. Shared
kernel tables are never freed. Exit metadata survives memory reaping until
WAIT collects it. Orphans are recyclable after boot validation. PIDs increase
monotonically independently of reusable slots.

## Scheduling and synchronisation

process.rs has 512 task slots: desktop PID0, two kernel threads (idle and the
filesystem worker), up to 128 process leaders and their sibling threads, with
runnable, sleeping, waiting, kernel-sleep, filesystem-wait, futex-wait, joining
and terminated states. A process has one leader plus at most 63 siblings; siblings
share CR3, heap, windows, capabilities and stdin, while each task carries its own
TrapFrame, stack, TLS mapping, FS base and FPU state. Four PIT ticks form a
round-robin quantum. TrapFrame, CR3, FS base and aligned FXSAVE64/FXRSTOR64
x87/MMX/XMM state are switched together. The freestanding Rust target uses no red
zone; floating-point/SSE state is isolated, while AVX/XSAVE remain unavailable.

The timer path neither allocates nor frees. Sleep and futex deadlines are checked
at scheduling points; a timed-out futex returns `-110`. A fixed-capacity
host-tested wait queue registers child exit events atomically with blocking.
Termination wakes a parent with status; killing a waiter cancels its registration.
Thread exit wakes a joining sibling; the last thread runs the ordinary process
exit path. Joining releases the target's stack and TLS mappings, and a second
thread wave reuses those slots. Desktop remains runnable and uses
sti; hlt while idle, providing a context when all user processes block.

Spin locks mask interrupts. Syscalls complete synchronously or record a
blocked state and reschedule through trap return. No Rust continuation or lock
guard crosses a process switch; the scheduler lock drops before the epilogue.
File system calls do not run in the trap: the call validates its arguments, queues a
job and sleeps; the filesystem worker thread runs it with interrupts enabled behind a
sleeping mutex (`KMutex`) and completes the call by writing the result into the
sleeper's saved registers. A kernel thread blocks by marking itself asleep with
interrupts off and yielding through a kernel-only software interrupt, so an
interrupt that wakes it cannot be lost; an idle thread halts the CPU when nothing is
runnable. There is no general kernel-thread API for drivers and no priority
scheduler. Other system calls, trusted callbacks and the desktop's own file access can
still delay preemption.

## Native API and fault containment

[ABI.md](ABI.md) documents int80 ABI v1: stdout, bounded nonblocking stdin,
filesystem read/write/remove, exit, time/sleep, PID, spawn/wait, threads, join,
futexes, page allocation/free, yield and graphical text IPC. Paths are UTF-8 pointer/length
pairs; no Rust object layout crosses the boundary. stdout goes to serial/log;
Terminal send or the process window routes stdin.

stoat-rt supplies entry/panic support, wrappers, an owned Pages allocation,
threads, futexes, TLS-aware startup, `Mutex`/`Condvar`, time and filesystem
helpers. userspace/linker.ld separates low-address RX/R/RW segments and emits
PT_TLS from `.tdata`/`.tbss`. xtask uses a private userspace target directory and
small code model instead of kernel linker flags.

The 0.4 game-platform extension adds a calibrated microsecond monotonic clock
(syscall 52) for frame deltas/profiling and a process-local committed-memory
snapshot (53).
Scheduler deadlines retain the existing millisecond uptime path. ALLOC supports
4096 pages/16 MiB per range within the 64-MiB private heap window. Large Rust
allocations return their pages directly; small-object arenas retain at most one
fully empty arena. The futex mutex keeps its contended state when a woken waiter
acquires the lock so unlock passes the wake to remaining sleepers; condvar
relocking uses the same acquisition path. `platform-demo` contains native probes
for these changes. The optional `stoat-game` crate builds game-facing services on
this ABI: shared-buffer windows with full/damage presentation, decoded input edges,
fixed-step frame timing, and bounded asset/save I/O. `examples/stoatmc-native` sits
on that layer. None of these interfaces is `std`, libc or POSIX compatibility, and
pointer lock/raw relative input remain absent.

Two independent workers busy-loop without yielding while preserving different
x87/XMM15 sentinels. Kernel verification requires successful exits, repeated
timer preemptions and comparable service. Another ELF asserts syscall, pointer,
filesystem, allocation reuse, sleep and child-wait contracts. Dedicated probes
fault on supervisor/null/read-only/NX accesses, disabled SYSCALL and CLI.

Synchronous Ring3 faults terminate only the offender and schedule another task.
Kernel faults retain allocation-free fatal diagnostics, framebuffer report and
halt. NMI/machine check retain kernel treatment. Original desktop apps remain
trusted kernel code. No multi-user credentials, filesystem permissions,
resource quotas or general kernel-OOM recovery are claimed.

## Page cache, shared mappings and local sockets

The regular-file page cache (`memory/page_cache.rs`) is a bounded, frame-backed
cache keyed by normalised VFS path, because the VFS exposes no inode handle. It
holds at most 64 MiB (16,384 frames); a single cached file is also capped at
64 MiB. Each present page owns a physical frame and records dirty and version
state. Clean files with no mapping may be evicted; dirty or mapped files are
retained, so pressure cannot silently discard unpersisted bytes. Allocation is
fallible. The cache does not perform disk I/O under its spin lock: the VFS layer
snapshots dirty pages, writes them through the filesystem worker, then marks a
page clean only when its version is unchanged. `/sys/pagecache` exposes the
counters.

A shared regular-file `MAP_SHARED` loads the file once into the cache and installs
PTEs that point directly at cache frames; all mappings of the same path,
including mappings in different processes, therefore see the same bytes. The VMA
holds its own cache reference, so closing the descriptor does not invalidate the
mapping. Whole-file loading happens before the VMA is published, keeping sleeping
VFS work out of the page-fault path; faults only install a present cache frame.
A mapping beyond EOF has zero pages that are not written back until the file
grows. Truncate, unlink and rename of a mapped path return `EBUSY`; the cache has
no inode identity that could keep the old bytes reachable under a removed name.
`MSYNC` and `FSYNC` snapshot dirty pages, write through the VFS and flush it.
They establish normal persistence, not crash consistency. Private file mappings
remain eager snapshots and never write back.

`fork` clones the lower-half page tables and VMA records. Present private frames
are marked with a software COW bit and a reference count; both processes initially
share them read-only. A write fault copies the frame, installs a writable PTE and
drops the old COW reference, while the last reference returns the frame to the
allocator. Shared-memory and shared-file VMAs keep their original shared
identity rather than becoming COW. The child gets a cloned descriptor table with
the same open-file descriptions and offsets, its own task slot and a new PID; the
live trap frame is copied with `rax = 0`. Pending signals, capabilities, window
identity and surface mappings are deliberately not inherited.

`execve` reuses the loader that `spawn` uses: `Scheduler::load_image` builds a
new address space, initial stack and TLS image and returns nothing until every
fallible step has succeeded. The commit is a `space.replace` plus a new trap
frame, so a failed exec leaves the caller exactly as it was. An address space
that the CPU is currently running in cannot be freed inside the system call, so
it is pushed onto a small `retired` list; the desktop's housekeeping pass, which
already frees reaped spaces outside the scheduler lock, drops the retired ones
after the next context switch has moved CR3 elsewhere. Caught signal dispositions
revert to the default and close-on-exec descriptors close at the commit point;
ignored dispositions, the blocked mask, the working directory, open descriptions
and the process's window survive. Everything that can fail, including reading the
descriptor table, is decided before the commit point. The pending-signal set is
cleared by exec, which differs from POSIX (pending signals survive); that is a
recorded divergence, not an intended feature. The retired list is also reclaimed
by the kernel's idle loop (`run_desktop`, scheduler task 0), the same loop that
reaps exited processes; it does not depend on any application window.

AF_UNIX stream endpoints (`process/local.rs`) share the existing socket
description type and are distinguished by a high id bit. Each endpoint has a
bounded 64 KiB receive queue and a peer link; sends append to the peer's queue,
receives drain it, and close/shutdown marks EOF. A listener keeps a bounded
accept queue and releases pending endpoints when it closes. The global table has
64 slots; ids carry a generation, so a closed slot can be reused and a stale
duplicated descriptor can never alias the socket that took the slot. An endpoint
remembers that it *had* a peer, which is what turns a send after the peer's close
into `EPIPE` (with `SIGPIPE`) instead of `ENOTCONN`.

`SENDMSG`/`SCM_RIGHTS` transfers a reference to the open-file *description*.
The sender's table resolves a descriptor number to a description and retains it;
the endpoint's receive queue records the description together with the stream
position of the message's first byte (or "byte-less" for a pure descriptor
message). `RECVMSG` installs each description into the receiver's table once the
reader has consumed past that position, so descriptors travel with their bytes
and never become visible early. Teardown is the delicate part: closing an
endpoint returns the descriptions still queued in it, and the scheduler releases
each one, which may close further sockets, so the drain runs to a fixed point.
`RECVMSG` binds each description with `stoat_fd::bind`, which takes its own
reference, and then drops the queue's reference; omitting that second step made
every received descriptor immortal (fixed in the 1.2 hardening pass). Reference
counts cannot free a cycle, so `Scheduler::collect_inflight_cycles` runs at the end
of every socket-release pass: an endpoint is reachable if its description has a
reference that is not an in-flight copy, or if a reachable endpoint's queue holds
it; the queues of unreachable endpoints are drained and released.

Readiness has one implementation (`process/event.rs`): `readiness()` maps a
descriptor of a process to `POLLIN`/`POLLOUT`/`POLLERR`/`POLLHUP`/`POLLNVAL` for
consoles, regular files, directories, pipes, sockets and event counters. `POLL`
and `EPOLL_WAIT` both call it, so a wait cannot disagree with the other about a
descriptor's state. Blocking readiness calls sleep the task in `NetWait` with a
deadline; the scheduler's switch wakes a `NetWait` task whose deadline passed, a
pipe or socket change wakes it through `wake_io`/`wake_socket_waiters`, and the
system call is restarted from the top rather than resumed, so the state that
woke it is always re-examined. A readiness set holds descriptor numbers of the
process that created it, which is why it is refused to any other process.

## Filesystem and block I/O

The VFS retains RamFs, initramfs ustar and generated /sys. A separate PCI
transitional virtio-blk device identified by GET_ID STOATDATA backs /home.
The driver never writes the boot disk. It uses bounded 4 KiB requests (eight in
flight) on one virtqueue, owned contiguous DMA memory (`drivers/dma.rs`, with an
explicit legacy 32-bit bound and leak-on-failed-reset) and an MSI-X
completion interrupt that wakes the sleeping requester. A timeout resets the device,
rebuilds the queue and retries once; a device that will not reset is marked dead and
its DMA memory stays allocated until a reset acknowledges ownership has ended. See
STORAGE.md, section "Block I/O path".

Stoat Snapshot FS v1 is an explicit initial format reusing tested tar/RAM code:
two checksummed, generation-numbered ustar banks. Each mutation writes and
flushes an inactive payload, then writes and flushes its header. Failure rolls
back RAM and poisons further writes until remount. Blank disks are seeded from
initramfs; unknown/corrupt nonblank media is refused. Mount failure visibly
falls back to volatile home.

This is not a FAT32 kernel driver: the boot partition's FAT builder runs on
the host. Legacy v1 snapshot images keep their 4 MiB archive cap and whole-tree write
amplification; new disks use the copy-on-write v2 format described in STORAGE.md.
The VFS lock is a sleeping mutex held across disk waits; it is still one lock, so the
desktop thread's own file access waits behind a running worker job.
Normal reboot persistence is tested; power-loss/crash consistency is not
claimed. [STORAGE.md](STORAGE.md) specifies the format and error behaviour.

## Graphics and migration

The integer-only renderer retains clipped back-buffer drawing, alpha, shapes,
shadows and build-time fonts. Damage rectangles are composited back-to-front
and only damaged framebuffer regions are presented.

The original apps share desktop task0 and return promptly from callbacks.
Stoat Processes displays copied per-process GUI_TEXT records, routes stdin,
and manages programs it launches. The status logic executes in a genuine ELF;
the compositor owns rendering. Shared pixel surfaces are implemented and used by
the isolated Ring 3 applications; a separate general-purpose window server is
still future work. Notes gains bounded undo/redo; Files gains editable paths/history and ELF
launch. Settings use /home/stoat/stoat-desktop.conf.
See [DESKTOP.md](DESKTOP.md).

## Tooling and evidence

xtask image builds apps/kernel, embeds /bin/*.elf in initramfs and constructs
the reproducible GPT/FAT32 boot image. run creates a separate writable data
image only if absent; clean preserves user data images. Limine bytes are
SHA-256 pinned. QMP uses anonymous child pipes, with no local TCP requirement.

External applications are ordinary standalone Cargo packages, not workspace
members. `cargo xtask native` builds one with the userspace linker script and
code model, adds `/bin/<name>.elf` and `/etc/startup-apps`, and can boot the image.
The kernel treats that list as trusted initramfs configuration and launches each
named executable after the built-in boot workload. This is a packaging and launch
path, not an on-device installer, package manager or signature check. See
[NATIVE_APPS.md](NATIVE_APPS.md).

Smoke injects real emulated PS/2 input (relative, or with `--abs-pointer` absolute events through the vmmouse device) and captures actual logs/screenshots.
A second QEMU process reuses the same disk and reopens the Notes document,
comparing the expected byte count and FNV-1a hash. Configuration-specific
evidence is retained under build/validation.

Architecture entry/return semantics follow the
[Intel SDM](https://www.intel.com/content/www/us/en/developer/articles/technical/intel-sdm.html).
Unsafe code is concentrated in CPU entry, owned paging, DMA, framebuffer and
fatal paths, with local safety comments.
