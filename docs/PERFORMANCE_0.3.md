# TigerOS 0.3: storage, memory and graphics measurements

Everything here was measured by the kernel's own counters or by the test scenario
(`cargo xtask smoke02`) on one machine: QEMU 11.1 with OVMF, q35, one vCPU, on a
Windows host, accelerator `auto` (this host falls back to software emulation, see
[STATUS.md](STATUS.md)). Nothing was measured on real hardware. Figures from one run
are marked as such; where a number varied between runs, every run is listed. "Before"
is the commit this work started from (`97970dd` plus the measurement instruments of
`ffed918`); "after" is the tree in which this document was committed.

## 1. Disk I/O no longer stalls the machine

**What changed.** File system system calls used to run inside the trap with
interrupts off, polling the disk. They are now handed to a kernel worker thread
that runs with interrupts enabled behind a sleeping mutex and sleeps on the disk's
completion interrupt (details in [STORAGE.md](STORAGE.md)).

**Workload.** `io-load`: four passes of write 16 MiB in 64 KiB calls, flush, read
back and compare every byte, while `tick-probe` sleeps 1 ms in a loop and records
how late each wake-up is, and the harness types five commands into the Terminal,
switches windows and moves the pointer. 80,138 disk requests in total, both before
and after.

| Metric | Before | After (3 runs) |
| --- | --- | --- |
| Typed commands that ran while the transfer was running | 1 of 5 | 5 of 5, 5 of 5, 5 of 5 |
| Interrupt-off sections longer than 1 ms | 1,121 | 48, 45, 50 |
| Longest interrupt-off section | 16,172 us | 5,365 / 13,883 / 6,484 us |
| Mean delay of the probe's 1 ms sleep | 12.3 ms | 7.7 / 7.8 / 7.8 ms |
| Longest delay of the probe's 1 ms sleep | 30 ms | 37 / 38 / 70 ms |
| Longest input latency (interrupt to desktop) | 9,253 us | 4,939 / 16,963 / 18,544 us |
| Longest single file call seen by the client | 22 ms | 56 / 56 / 85 ms |
| Write 64 MiB, flush (client wall time) | 3,931 ms | 12,777 / 13,283 / 14,057 ms |
| Read 64 MiB back (client wall time) | 2,286 ms | 11,112 / 10,353 / 10,449 ms |
| Completion interrupts | 0 (polled) | 42,602 / 42,618 / 42,590 |
| Requests completed by the interrupt handler | n/a | 12,349 / 12,343 / 12,407 |
| Requests completed by the timed re-check (lost-interrupt net) | n/a | 225 / 218 / 242 |
| Timeouts | 0 | 0 |

**Reading it honestly.**

* The clear gain is that other work now proceeds during disk I/O: the desktop and
  Terminal process every typed command (1 of 5 before), and there are about 23 times
  fewer long interrupt-off sections.
* The *worst* single interrupt-off section and the *worst* input latency are **not**
  consistently better: the best after-run is half the before value, the other two are
  as bad or worse. Something other than the disk path still holds interrupts off for
  up to 14 ms (a system call that runs under the scheduler lock) and the desktop thread
  can wait for the VFS lock while the worker holds it across a commit. Neither was
  tracked down.
* **Raw throughput fell by about 3.8x.** In this emulator the old driver finished each
  request inside the I/O instruction; the new one pays for an interrupt (QEMU delivers
  42,600 of them for 80,138 requests; the rest are caught by the 150 us spin) and a
  context switch per wait. A real device with a real latency would not have this
  trade-off; this one does, and no tuning beyond the spin was attempted.
* Without a working completion interrupt the same code ran about 60x slower (107 s for
  one pass): on q35, legacy PCI interrupts are routed only through the IOAPIC, which
  TigerOS does not drive, so the PIC line never fired (0 interrupts in 47,377
  requests). MSI-X removes the need for routing tables; that is the path now used.

**Fault injection and races.** `cargo xtask disk-fault` stalls the device after 500
writes (the notification register is no longer written): the request timed out after
2 s (shortened in that build), the device was reset and the queue rebuilt, the
operation was retried and the rest of the scenario (117 checks) passed; `/sys/storage`
showed `io_timeouts=1`. The interrupt/sleep race is closed by marking the thread asleep
while the queue lock is held, so the interrupt cannot run between the check and the
sleep; it is exercised by the 42,000 interrupts above, not by a dedicated stress test.

## 2. Memory at 128 MiB

**Profile.** `/sys/memory` reports frames used and free, the low-water mark, kernel
heap, process frames, window surfaces, window-manager backing and an
"unaccounted" figure. At 128 MiB (Terminal, Files, Notes and About open, before any
change): 145 free frames, low-water mark 0 (the exhaustion test ran the machine to
zero), **63 MiB unaccounted**. The unaccounted memory was the bootloader's own
allocations, which the kernel never gave back.

**Change.** Memory Limine marks reclaimable is returned to the frame allocator once
the boot data has been copied (about 50 MiB at 128 MiB, 12.9 MiB remain unaccounted).
Nothing else was changed for memory: the profile showed no other single large item
worth optimising (kernel heap 36.9 MiB committed after the allocator self-test, window
surfaces 7.8 MiB and WM backing 8.5 MiB with all six apps open).

| 128 MiB, debug build | Before | After reclaim only | Final tree (shared surfaces) |
| --- | --- | --- | --- |
| Free frames, Terminal + Files + Notes + About open | 145 | 12,767 | 11,413 (44.6 MiB) |
| Free frames, all six apps open | not reachable | 11,195 | 9,127 (35.7 MiB) |
| Lowest free-frame count reached | 0 | 1,141 | 0 (the exhaustion test takes every frame, then recovers) |
| Full six-app scenario | failed (`-12`, "could not start") | passes | passes: 138 of 138 checks, debug and release |

The last column has about 8 MiB less free memory with six apps than the middle one,
and that is a cost of shared surfaces, not a leak: the kernel's old private copy of
each window lived in kernel heap that had already been committed (36.9 MiB after the
allocator self-test, 53 MiB later) and so used no *new* frames; the shared buffers do,
while the heap, which never shrinks, keeps the slack the copies no longer use.
Client-private pages fell from 18.2 MiB to 10.4 MiB and surface memory rose from 7.8
to 15.7 MiB, so per-window cost is unchanged (the two sums are 26.0 and 26.1 MiB).
Returning that heap slack is future work.
**Floor.** 128 MiB boots and passes the whole scenario, debug and release (138 of 138
checks, six apps, Notes save and reopen, clipboard, process termination, file
operations and persistence across a full reboot). At 124, 120, 112, 104, 96 and 64 MiB
nothing reaches the kernel's serial log (it ends after the firmware's boot line), so
the boot stops before the kernel runs. The floor is therefore between 124 and 128
MiB with this firmware and bootloader; 125 to 127 MiB were not tried, and the cause
of the failure below 128 MiB was not investigated.

Shared surfaces do not change memory per window: two buffers either way (3,750 KiB
copying: 1,875 KiB in the kernel plus 1,875 KiB in the client; 3,752 KiB shared).
The kernel threads add 272 KiB of stacks.

## 3. Window presentation

800x600, 60 full-window frames, three runs each. "Copy" is the original protocol
(client pixels copied through a system call into a kernel buffer, then into the
window's surface); "shared" is the default now (the kernel copies only the damaged
rectangle into the retiring buffer); "zero-copy" is a client that redraws every
pixel and says so.

| Per frame | Copy | Shared | Shared, zero-copy |
| --- | --- | --- | --- |
| Bytes copied by the kernel to present | 3,750 KiB | 1,875 KiB | 0 |
| Longest interrupt-off section while presenting | 259 / 266 / 267 us | 123 / 138 / 168 us | 5 / 8 / 18 us |
| Client time for draw + present | 1.7 / 2.2 / 2.3 ms | 0.3 / 0.4 / 0.4 ms | 0.1 / 0.1 / 0.4 ms |
| Compositor time per paint | 81 / 98 / 98 us | 124 / 150 / 153 us | 111 / 145 / 154 us |
| Memory per window | 3,750 KiB | 3,752 KiB | 3,752 KiB |

(The client clock has 1 ms resolution over 60 frames, so the client-time rows are
indicative; the byte and interrupt-off rows are the kernel's own counters. The
compositor takes about 40 us longer per paint with shared surfaces: it reads in
32-row bands, taking the window-server lock for each. Only 1 to 4 paints fell inside
each measurement window.)

## 4. What the hostile-client test covers

`surface-probe` passed in every smoke02 run since it was added: unknown, foreign and
stale handles; wrong-sized, null, kernel-range, unmapped and read-only structures;
presenting the buffer that is already front, a third buffer, unknown flags, empty and
overflowing rectangles; the copying present on a shared window; five system calls given
pointers into a surface; flip and synchronisation semantics checked by reading both
buffers back; a refused second map; unmap and map again; 40 create/map/present/
destroy cycles; four full-HD windows that cannot fit the budget; and four children: one
executes from a surface (page fault), one touches it after destroying the window (page
fault), one crashes while presenting (invalid instruction) and one exits holding it. After
each step the kernel's count of shared runs and shared frames is back where it started.

Not covered: a resize racing a present (the stale path) has no dedicated test, only
the desktop's own window resizes in smoke02; the banded-read restart on a flip during a
compose is never provoked; two clients racing on one CPU is all there is, since there
is only one CPU.
