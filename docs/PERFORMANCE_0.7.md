# TigerOS 0.7 performance and resource measurements

Every number here was printed by a program running in the guest (`userland/programs/bench.c`
and `runner.c`, run by `cargo xtask ctest`) or read from the build output. Both runs were
**QEMU 11.1 with software emulation (TCG) on Windows, debug build** (optimised, as the workspace
profile sets), on a loaded development host. Absolute times say little about real hardware and
vary between runs by tens of percent (the spread between the 512 MiB and 128 MiB runs is shown);
what matters is the ratios and where time goes. Nothing was measured on WHPX, KVM or a physical machine.

## Cost of a C process

| Measurement | Value | Source |
| --- | --- | --- |
| Frames held by a minimal C process (`c-sleeper`, 64 KiB default stack) | **32 frames = 128 KiB** | kernel per-process frame count via `PROCESS_INFO` |
| The same after its first `malloc` (the allocator maps a 64 KiB arena) | 49 frames = 196 KiB | same |
| The same with `-z stack-size=16384` (`c-sleeper_small`) | **20 frames = 80 KiB** | same |
| Spawn + run + wait of `c-exitcode` | 3.1-7.0 ms (30 spawns, 128 and 512 MiB runs) | `bench.c` |
| `getpid` round trip (`int 0x80`) | 1.2-1.4 us | `bench.c`, 20,000 calls |

Where the 32 frames go: 16 are the 64 KiB main stack, 4 the TLS block, about 7 the page tables of a
sparse address space (root, one level-3 table, two level-2 and three level-1 tables), and the rest the program
image (text, read-only data, data/bss, one page each at least). The stack and TLS are allocated eagerly, so
the stack size is the largest single lever: a program that needs little can ask for 16 KiB with
`-z stack-size=16384` (or `// tiger-stack: 16` in `userland/programs`) and costs 80 KiB. The default was left at
64 KiB, because a shared default of 16 KiB would make deep recursion in ported software fail where it ran before.
The 160-task limit and 31-process limit are unchanged, so the worst case for 31 default C processes is about 4 MiB.

Kernel-side per-process state added by 0.7: one 64-entry descriptor table (about 1 KiB, boxed), three console
open-file records and a working-directory string. The global tables are bounded: 512 open files, 32 pipes of 4 KiB
(at most 128 KiB of pipe buffers, allocated when a pipe is created).

## Sizes

| Item | Size |
| --- | --- |
| `c-hello` (printf, stdio, malloc-free path) | 21,056 bytes |
| `c-exitcode`, `c-gen`, `c-upper` (no stdio) | 8,760 bytes each |
| `libc.a` | 139,070 bytes (about 4,000 lines of C and assembly) |
| zlib 1.4 `c-zlib-example` / `c-minigzip` (library plus program) | 98,968 / 90,832 bytes |
| Nine demo programs in every image | 157.5 KiB of initramfs (5,750 KiB with the test programs, 5,071 KiB in the default image) |
| Preserved 128 MiB desktop boot | `smoke02 --mem 128`: 150/150 with the demos in the image |

## System calls and pipes

| Measurement | Value |
| --- | --- |
| Pipe, 4 KiB write then read inside one process | 18-24 MB/s |
| 20,000 bytes between two processes through a 4 KiB pipe | correct (`pipeline`); blocking write and read both exercised |
| `malloc`+`free` of 64 bytes | 640-690 ns per pair |
| 4,000 mixed blocks, half freed and reallocated (fragmented) | 1.3-1.7 us per operation |

## File I/O: a defect found by measuring, and its fix

The first guest measurement of file I/O to `/tmp` (a RAM file system) gave 3.1-3.3 ms for **every** call,
whether it moved 4 KiB or 64 KiB. The cause was in the VFS: `RamFs` did not override the trait's fallback for
`read_at`, `write_at`, `truncate` and `append_file`, which copy the whole file for each call. Writing a 2 MiB
file in 4 KiB pieces therefore did quadratic work. `RamFs` now does all four in place (commit "Make RamFs partial
reads, writes, truncates and appends work in place", with a model test against `Vec` operations).

| 2 MiB written and read back in the guest | Before | After |
| --- | --- | --- |
| write, 4 KiB calls | 1.12 MB/s | **19.9 MB/s** |
| read, 4 KiB calls | 1.42 MB/s | **23.4 MB/s** |
| call latency, 4 KiB | 3,260 us | **190 us** |
| write, 64 KiB calls | 17.9 MB/s | **192 MB/s** |
| read, 64 KiB calls | 22.8 MB/s | **125 MB/s** |

(512 MiB, one run each. The 128 MiB run before the fix gave 1.22 / 1.45 / 19.4 / 20.2 MB/s and 3.1 ms.)
The persistent `/home` file system already overrode these calls and was not changed. A file call still costs
roughly 0.2 ms plus the copy, because it is handed to the filesystem worker thread and back; programs that issue
millions of tiny file calls will feel that, and a block-sized buffer (stdio uses 4 KiB) is the sensible size.

## Console output and the serial port

The previous report left "slow synchronous serial output can still produce long IRQ-disabled windows" open. It
directly affects C programs, which print through the same path, so it was measured and the descriptor write was
changed; the older call was deliberately left alone.

| 16 KiB written to the console from C | Longest interrupt-off window | Longest single system call |
| --- | --- | --- |
| one ABI 1.0 `WRITE` (syscall 1), logged inside the trap as before | **38-41 ms** | 38-41 ms |
| four ABI 1.1 `write(2, ...)` calls (more than 192 bytes go to the filesystem worker thread, which runs with interrupts on) | **0.8-1.0 ms** | 0.4-0.5 ms |
| 100 short lines (130 bytes, logged inside the trap) | 0.6-0.8 ms | 0.6-0.8 ms |

Each log record still holds interrupts off while its bytes go to the UART (about 0.8 ms per 130-byte line under
TCG, as measured), so the window is bounded by one record instead of the whole
write, a factor of about 40 for 16 KiB and growing with the write size. What this does **not** fix: the ABI 1.0
`WRITE` call, the kernel's own log lines, and the time a console write takes (106 ms for 16 KiB: C programs
that print a lot should print to a file or a pipe, which is what the Terminal gives them).

## Other items from the 0.6.6 report

* **Large allocations under scheduler locks.** Not changed. The new calls allocate under the scheduler lock exactly
  as `WRITE_FILE` already does: at most 64 KiB of user data per call (`user_bytes`, now fallible instead of
  panicking), a pipe read buffer of at most 4 KiB, and 1 KiB of descriptor table at spawn. The filesystem
  buffers (up to 64 KiB) are allocated on the worker thread, outside the lock.
* **Frame-time metrics and input latency under heavy load.** Not re-measured and not changed; the existing
  `smoke02`/`interactions` suites still pass. The descriptor work adds no per-frame work and no new timers.
* **Idle cost.** 0.7 adds no kernel thread, timer or periodic task; blocked descriptor operations sleep without a
  timeout and are woken by the event that unblocks them. Idle CPU was not re-measured.

## Threads (the pthread layer)

From the `pthreads` guest test and the `bench` program (`ctest --tcg`, software emulation). Each figure is the range
over six runs (four at 512 MiB, one of them the release build, and two at 128 MiB); read them as orders of magnitude,
with the spread of tens of percent seen elsewhere in this document:

| Measurement | Value | Note |
| --- | --- | --- |
| `pthread_create` + `pthread_join` of an empty thread | **5.8-6.1 ms** | 200 in a row. The kernel maps 16 stack pages and 4 TLS pages (80 KiB, zeroed) per thread and unmaps them at the join; a process costs 32 frames and 5.0 ms for spawn + run + wait in the same emulation, so the mapping dominates. Not optimised |
| memory of a thread | 20 frames = 80 KiB | 16 stack + 4 TLS, committed at creation; a larger `pthread_attr_setstacksize` adds its size from the heap |
| uncontended `pthread_mutex_lock` + `unlock` | 52-126 ns | one compare-and-swap and one exchange, no system call |
| `malloc` + `free` of 64 bytes (`bench`), with the allocator lock | 638-784 ns per pair | against 640-690 ns without the lock (before the thread work): the lock's cost disappears in the run-to-run spread, so it is small but was not isolated. The `pthreads` test's own 100-byte `malloc` + `free` loop measured 602-1,049 ns |
| 4 threads x 3,000 increments of one counter under one mutex, giving up the CPU every 50th time while holding it | 730-901 ms, about 61-75 us per increment | a lock convoy by design: each unlock hands the CPU to the woken waiter. A real program would not yield while holding a lock |

Idle cost: the thread layer adds no timer, kernel thread or periodic work; a blocked thread sleeps on a futex with no
timeout unless the program asked for one. Idle CPU was not re-measured.

## Release profile

One `cargo xtask ctest --tcg --mem 512 --release` run (fat LTO kernel, userspace without LTO) passed 44/44 and measured,
under the same emulation: `getpid` 1.30 us; 4 KiB file write/read 20.0 / 36.3 MB/s (159 us per call); 64 KiB file
write/read 110 / 315 MB/s; spawn + run + wait 4.0 ms; the same console figures as the debug build (the serial port
dominates): 0.79 ms longest interrupt-off window for four 16 KiB descriptor writes against 39.5 ms for one ABI 1.0
write. The kernel and every userspace program also build in release mode with `cargo xtask build --release` and
`cargo xtask users --release`.

## Low memory

`lowmem` (in `ctest`) starts hog processes until the free frames reach the kernel's 512-frame reserve, then fills
the reserve to the last page it may take, and checks that allocation returns `ENOMEM`, that file, pipe and process
calls keep working or fail cleanly, and that killing the hogs returns the memory.

| Machine | Free frames at start | After hogs | In the test process, exhausted | After release |
| --- | --- | --- | --- | --- |
| 512 MiB | 116,395 | 2,495 | **512** | 116,375 |
| 128 MiB | 18,025 | 1,808 | **512** | 18,075 |

The reserve is why 512 is the floor: user mappings fail with `-12` once 512 frames remain, so the kernel heap can
still grow for the next system call. Without the reserve (the allocator had none before 0.7) a process could take every frame; that case was not run against the old kernel. The 20-frame difference at
512 MiB is page-table frames of processes the desktop reclaims shortly after.

## Not measured

Idle CPU, WHPX/KVM behaviour, real disks, more than one run per configuration, release builds, and anything
on physical hardware.
