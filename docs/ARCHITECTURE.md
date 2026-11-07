# TigerOS architecture

TigerOS is a single-CPU x86-64 monolithic Rust kernel. The original graphical
desktop runs as a preemptible kernel task alongside standalone Ring 3 ELF64
processes. A dedicated virtio-blk disk backs persistent /home. See
[STATUS.md](STATUS.md) and [VALIDATION.md](VALIDATION.md) for evidence and limits.

## Boot and CPU entry

UEFI/OVMF loads pinned Limine v12.9.6, the higher-half kernel ELF and initramfs.
TigerOS implements Limine base revision 6 bindings. _start switches to a guarded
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
FSGSBASE and OSXSAVE are disabled; TLS and AVX are unsupported. Userspace requires
NX/NXE, and CR0.WP enforces supervisor write protection.

The PIT supplies approximately 1 kHz through PIC/local-APIC virtual wire. IRQs
are acknowledged before scheduling. PS/2 handlers retain the bounded event
queue. IOAPIC, SMP, LAPIC timer, MSI and USB remain unimplemented.

## Address spaces and ownership

| Window | Purpose |
| --- | --- |
| 0x00400000..0x40000000 | static user image, at most 16 MiB total rounded segments |
| 0x60000000..0x61000000 | private page allocations, first-fit reuse |
| 64 KiB below 0x7fff0000 | private user stack, unmapped guard boundaries |
| HHDM, typically 0xffff800000000000 | supervisor direct map |
| 0xffffa00000000000 | shared supervisor heap window |
| 0xffffc00000000000 | uncached kernel MMIO |
| 0xffffffff80000000 | kernel RX/R/RW image sections |

The bitmap frame allocator, kernel W^X, framebuffer PAT mapping, guarded stacks
and growable linked-list heap remain. Each user process owns a PML4, lower-half
table frames and user pages. Its upper 256 PML4 entries share long-lived
supervisor tables. Heap growth stays inside this shared hierarchy.

memory/user.rs rejects W+X, zero-fills new frames and tracks ownership. The
host-tested tiger-elf parser validates the entire static x86-64 ET_EXEC before
allocation: bounds, program headers, alignment, readable non-overlapping
segments, BSS, permissions and executable entry. Dynamic loading and TLS are
unsupported.

Syscalls check the entire address range and output write permission before
copying through owned physical pages' HHDM aliases. They never form Rust
references to unchecked user addresses. Null, unmapped, supervisor,
noncanonical, overflowing and cross-page buffers are rejected. IF remains
clear and no sibling user thread can change mappings during the copy.

The desktop reaper frees only inactive user spaces and asserts the physical
free-frame count increases by exactly the recorded ownership count. Shared
kernel tables are never freed. Exit metadata survives memory reaping until
WAIT collects it. Orphans are recyclable after boot validation. PIDs increase
monotonically independently of reusable slots.

## Scheduling and synchronisation

process.rs has 34 slots: desktop PID0, two kernel threads (idle and the
filesystem worker) and 31 processes, with runnable, sleeping, waiting, kernel-sleep,
filesystem-wait and terminated states. Four PIT ticks form a round-robin quantum.
TrapFrame, CR3 and aligned FXSAVE64/FXRSTOR64 x87/MMX/XMM state are switched
together. The freestanding Rust target uses no red zone or compiler FP/vector
instructions; AVX/XSAVE remain unavailable.

The timer path neither allocates nor frees. Sleep deadlines are checked at
scheduling points. A fixed-capacity host-tested wait queue registers child
exit events atomically with blocking. Termination wakes a parent with status;
killing a waiter cancels its registration. Desktop remains runnable and uses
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
filesystem read/write/remove, exit, time/sleep, PID, spawn/wait, page
allocation/free, yield and graphical text IPC. Paths are UTF-8 pointer/length
pairs; no Rust object layout crosses the boundary. stdout goes to serial/log;
Terminal send or the process window routes stdin.

tiger-rt supplies entry/panic support, wrappers and an owned Pages allocation.
userspace/linker.ld separates low-address RX/R/RW segments. xtask uses a private
userspace target directory and small code model instead of kernel linker flags.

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

## Filesystem and block I/O

The VFS retains RamFs, initramfs ustar and generated /sys. A separate PCI
transitional virtio-blk device identified by GET_ID TIGERDATA backs /home.
The driver never writes the boot disk. It uses bounded 4 KiB requests (eight in
flight) on one virtqueue, owned contiguous DMA memory, negotiated FLUSH and an MSI-X
completion interrupt that wakes the sleeping requester. A timeout resets the device,
rebuilds the queue and retries once; a device that will not reset is marked dead and
its DMA memory stays allocated until a reset acknowledges ownership has ended. See
STORAGE.md, section "Block I/O path".

Tiger Snapshot FS v1 is an explicit initial format reusing tested tar/RAM code:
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
Tiger Processes displays copied per-process GUI_TEXT records, routes stdin,
and manages programs it launches. The status logic executes in a genuine ELF;
the compositor owns rendering. Shared pixel surfaces and a complete window
server are future work. Notes gains bounded undo/redo; Files gains editable
paths/history and ELF launch. Settings use /home/tiger/tiger-desktop.conf.
See [DESKTOP.md](DESKTOP.md).

## Tooling and evidence

xtask image builds apps/kernel, embeds /bin/*.elf in initramfs and constructs
the reproducible GPT/FAT32 boot image. run creates a separate writable data
image only if absent; clean preserves user data images. Limine bytes are
SHA-256 pinned. QMP uses anonymous child pipes, with no local TCP requirement.

Smoke injects real emulated PS/2 input (relative, or with `--abs-pointer` absolute events through the vmmouse device) and captures actual logs/screenshots.
A second QEMU process reuses the same disk and reopens the Notes document,
comparing the expected byte count and FNV-1a hash. Configuration-specific
evidence is retained under build/validation.

Architecture entry/return semantics follow the
[Intel SDM](https://www.intel.com/content/www/us/en/developer/articles/technical/intel-sdm.html).
Unsafe code is concentrated in CPU entry, owned paging, DMA, framebuffer and
fatal paths, with local safety comments.
