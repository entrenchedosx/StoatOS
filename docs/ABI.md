# StoatOS userspace ABI 1.23

ABI **major version 1** is unchanged: syscall 0 still returns `1`, and every call
and number of version 1.0 (0-56) keeps its arguments, results and behaviour.
**Minor version 23** adds call 138, `SET_WALLPAPER`; see
[ABI 1.23](#abi-123-user-picture-wallpaper) below. The Image Viewer uses it to
make the picture the person opened the desktop wallpaper. It requires the new
`WALLPAPER` capability (bit 4), which only the Image Viewer's process identity
receives; the kernel validates and copies the file, so an application can never
write arbitrary wallpaper metadata or another app's settings.
**Minor version 22** adds call 137, `LAUNCH_PACKAGE`, with feature bit 31
(`PACKAGE_LAUNCH`); see [ABI 1.22](#abi-122-installed-package-launch) below.
It starts a signed installed package by id with an optional path argument and
requires the existing `LAUNCH` capability.
**Minor version 21** adds call 136, `SET_GS_BASE`, with feature bit 30
(`GS_BASE`); see [ABI 1.21](#abi-121-user-gs-base) below. It installs the real
per-thread `IA32_GS_BASE` for a user address and grants no kernel access.
**Minor version 20** adds calls 128-135 for ownership-checked child tracing,
with feature bit 29 (`TRACING`); see
[ABI 1.20](#abi-120-child-tracing) below. It is a small native interface, not
ptrace or GDB compatibility.
**Minor version 19** adds call 127, `GETSOCKOPT`, with feature bit 28
(`SOCKET_OPTIONS`); see [ABI 1.19](#abi-119-getsockopt) below.
**Minor version 18** adds calls 124-126, `TIMERFD_CREATE`, `TIMERFD_SETTIME` and
`TIMERFD_GETTIME`, with feature bit 27 (`TIMERS`); see
[ABI 1.18](#abi-118-timer-descriptors) below.
**Minor version 17** adds call 123, `MREMAP`, with feature bit 26
(`MEMORY_REMAP`); see [ABI 1.17](#abi-117-mremap) below.
**Minor version 9** (StoatOS 1.1) adds call 102, `SOCKETPAIR`, AF_UNIX stream
sockets and feature bit 17 (`UNIX_SOCKETS`); see
[ABI 1.9](#abi-19-unix-domain-sockets).
**Minor version 8** (StoatOS 1.1) adds call 101, `FORK`, with copy-on-write
private memory and feature bit 16 (`PROCESS_FORK`); see [ABI 1.8](#abi-18-fork).
**Minor version 7** (StoatOS 1.1) adds calls 99-100, `MSYNC` and `FSYNC`, a
bounded unified file page cache, coherent `MAP_SHARED` regular-file mappings
and feature bit 15 (`FILE_CACHE`); see
[ABI 1.7](#abi-17-page-cache-and-shared-file-mappings).
**Minor version 6** (StoatOS 1.0) adds calls 93-98 for POSIX signals and
shared memory, feature bits 13 (`SIGNALS`) and 14 (`SHARED_MEMORY`), and raises
the descriptor, pipe, process and thread limits; see
[ABI 1.6](#abi-16-signals-and-shared-memory) below.
**Minor version 5** (StoatOS 1.0) replaces the fixed 2 GiB user window with a
128 TiB lower-half layout, lazy anonymous mappings, a real VMA table and
file-backed private mappings. It adds call 92 (`MMAP`) and feature bits 11
(`DEMAND_PAGING`) and 12 (`FILE_MAPPING`); see [ABI 1.5](#abi-15-demand-paging-and-file-mappings).
**Minor version 4** (the 0.9 native-runtime work) adds calls 90 and 91, `MPROTECT` and `MUNMAP`, and feature
bit 10 (`MEMORY_MAPPING`); see [ABI 1.4](#abi-14-memory-mapping) below.
**Minor version 3** (the 0.8 desktop-usability work) adds call 89, `NOTIFY`, and
feature bit 9 (`NOTIFICATIONS`); see [ABI 1.3](#abi-13-notify) below.
**Minor version 2** (StoatOS 0.8) adds calls 73-88 for IPv4 sockets, DNS and
interface reporting, and sets feature bit 8 (`NETWORKING`). See
[docs/NETWORKING.md](NETWORKING.md) for the socket address forms, timeout and
blocking semantics, and the four-argument `sendto`/`recvfrom` convention.
**Minor version 1** (StoatOS 0.7) adds calls 57-72, the System V initial process
stack, `PT_GNU_STACK` sizing and the `fs:0` thread pointer, so that ordinary C
programs can run. A program learns what the kernel offers with `ABI_INFO` (57).
The sections below up to [ABI 1.1 additions](#abi-11-additions) describe ABI 1.0
and are still accurate.

## ABI 1.0 (StoatOS 0.4 game extension)

StoatOS native programs are separate, statically linked x86-64 ELF64 `ET_EXEC`
files. They execute in Ring 3 with a private lower-half address space. The
`stoat-rt` crate supplies the Rust entry macro, panic handler, safe wrappers,
threads, futexes and TLS-aware startup; applications do not link kernel code or
receive kernel pointers. ABI version 1 is unchanged: 0.4 added calls 46-51;
the 0.4 game extension adds the compatible clock and memory-query extensions
52-53 below; the desktop interaction work adds compatible drag calls 54-56.

## Calling convention

The v1 entry mechanism is a DPL3 interrupt gate at vector `0x80`, using
`int 0x80` and `iretq`. An interrupt gate is intentional: the processor changes
to the TSS kernel stack, saves user flags/segments/stack, and clears IF before
the kernel examines arguments. This avoids `sysret` canonical-address hazards
and does not require userspace to configure `GS`. There is no GS-relative CPU
state, so this ABI does not need `swapgs`.

Pass the syscall number in `rax`; arguments go in `rdi`, `rsi`, `rdx`, `r10`.
The return is a signed 64-bit value in `rax`: nonnegative success or a negative
error. Other general-purpose registers are preserved. The compiler must treat
the trap as a memory barrier. No syscall accepts a host-native Rust reference,
trait object, `String` layout, or null-terminated string across the boundary.
Paths/text are UTF-8 pointer/byte-length pairs, and buffers are pointer/length
pairs. User memory permissions must be checked for every page of the complete
range before copying. Scalar arithmetic and canonical address checks precede
page-table walks. Supervisor mappings are never acceptable user buffers.

| Number | Operation | Arguments | Success |
| --- | --- | --- | --- |
| 0 | VERSION | none | `1` |
| 1 | WRITE | UTF-8 pointer, length | bytes sent to stdout |
| 2 | EXIT | exit code (low 8 bits) | does not return |
| 3 | SLEEP | milliseconds | `0` after wake-up |
| 4 | TIME | none | monotonic uptime in milliseconds |
| 5 | GETPID | none | calling process ID |
| 6 | READ_FILE | path pointer, path length, output pointer, capacity | bytes copied |
| 7 | WRITE_FILE | path pointer, path length, input pointer, length | bytes written; replaces file contents |
| 8 | REMOVE | path pointer, path length | `0` |
| 9 | SPAWN | executable path pointer, path length | new PID |
| 10 | ALLOC | number of 4096-byte pages (1-4096) | page-aligned, zero-filled private address |
| 11 | GUI_TEXT | UTF-8 pointer, length (at most 1024 bytes) | bytes accepted; updates this process's graphical status |
| 12 | YIELD | none | `0` after rescheduling |
| 13 | WAIT | child PID | child exit status after termination; faults return 128 + exception vector |
| 14 | READ_INPUT | output pointer, capacity | bytes copied or `-11` when no input is available |
| 15 | FREE | allocation base, page count | `0`; releases a complete allocation |
| 16 | WINDOW_CREATE | `CreateSpec` pointer, size 112 | process-owned window handle |
| 17 | WINDOW_DESTROY | handle | `0` |
| 18 | WINDOW_PRESENT | handle, `PresentSpec` pointer, size 40 | `0` |
| 19 | WINDOW_EVENT | handle, writable `Event` pointer, size 32 | `1` event, `0` empty |
| 20 | WINDOW_TITLE | handle, UTF-8 pointer, length | `0` |
| 21 | CLIP_SET | UTF-8 pointer, length (at most 64 KiB) | `0` |
| 22 | CLIP_GET | writable buffer, capacity | bytes copied |
| 23 | GUI_WAIT | handle, timeout in milliseconds | `0` after wake-up or timeout |
| 24 | READ_DIR | path pointer, path length, writable buffer, byte capacity | bytes of 272-byte `DirRecord`s |
| 25 | STAT | path pointer, path length, writable 40-byte `FileInfo` | `0` |
| 26 | MKDIR | path pointer, path length | `0`; **mutating** |
| 27 | PROCESS_INFO | writable buffer, capacity | bytes of text: one process per line |
| 28 | KILL | PID | `0`; see capabilities |
| 29 | SEND_INPUT | PID, pointer, length | bytes queued; own children only |
| 30 | LAUNCH_APP | application kind, optional argument pointer, length | `0` once queued; needs `LAUNCH` |
| 31 | LAUNCH_ARG | writable buffer, capacity | bytes of this process's launch argument |
| 32 | POWER | `0` shutdown, `1` reboot | `0`; needs `POWER` |
| 33 | SYSTEM_INFO | writable buffer, capacity | version, uptime, memory and display text |
| 34 | READ_AT | 48-byte `FileIo` pointer | bytes read |
| 35 | WRITE_AT | 48-byte `FileIo` pointer | bytes written; **mutating** |
| 36 | TRUNCATE | path pointer, path length, new size | `0`; **mutating** |
| 37 | RENAME | old path, old length, new path, new length | `0`; **mutating** (both paths) |
| 38 | SYNC | none | `0` after a device flush |
| 39 | WINDOW_CANCEL_CLOSE | handle | `0`; cancels the shell's close deadline |
| 40 | SETTINGS_GET | writable buffer, capacity | bytes of `key=value` desktop settings in force |
| 41 | SETTINGS_SET | pointer, length (at most 1024) | revision number; needs `SETTINGS` |
| 42 | PROCESS_MESSAGES | writable buffer, capacity | `GUI_TEXT` records: PID, newline, text, `0x1E` |
| 43 | SURFACE_MAP | handle, writable 32-byte `SurfaceInfo` pointer, 32 | `0`; gives the window two shared pixel buffers and maps them into the caller (or returns the current mapping) |
| 44 | SURFACE_PRESENT | handle, 24-byte `SurfacePresent` pointer, 24 | the buffer to draw into next (`0`/`1`), or `2` if the mapping is stale after a resize |
| 45 | SURFACE_UNMAP | handle | `0`; returns the window to the copying path and releases the buffers |
| 46 | THREAD_CREATE | executable entry, argument | new thread ID; the entry runs with a private stack and TLS image |
| 47 | THREAD_EXIT | status (low 8 bits) | does not return; ends only the calling thread |
| 48 | THREAD_JOIN | thread ID | that thread's exit status; its stack, TLS and slot are released (first, or as it exits if the caller was already waiting) |
| 49 | GETTID | none | calling thread ID |
| 50 | FUTEX_WAIT | 4-byte-aligned address, expected `u32`, timeout ms (`0` = forever) | `0` on wake; `-11` if the value differed; `-110` on timeout |
| 51 | FUTEX_WAKE | 4-byte-aligned address, count (`0` = all) | number of threads woken |
| 52 | MONOTONIC_US | none | nondecreasing elapsed microseconds; calibrated TSC, or PIT resolution when unavailable |
| 53 | MEMORY_INFO | writable output pointer, exact size 32, two reserved zero arguments | `0`; writes the calling process's committed-memory snapshot |
| 54 | DRAG_BEGIN | window handle, `STOAT-FILES/1` payload pointer/length, copy flag (0 move, 1 copy) | `0`; the kernel validates and owns a copy of the payload |
| 55 | DRAG_GET | window handle, writable buffer, capacity | payload bytes; only the window selected as the destination |
| 56 | DRAG_CANCEL | window handle | `0`; cancels a drag owned by that window |
| 57 | ABI_INFO | writable pointer, exact size 64 | `0`; eight `u64`: major, minor, feature bits, max descriptors, max path, max argument bytes, max arguments, pipe capacity |
| 58 | OPEN | path pointer, path length, flags, mode (ignored) | descriptor number |
| 59 | CLOSE | descriptor | `0` |
| 60 | READ | descriptor, writable buffer, length | bytes read (`0` = end of file); may be fewer than asked |
| 61 | WRITE (descriptor) | descriptor, buffer, length | bytes written; at most 64 KiB per call, so a larger write returns a short count |
| 62 | LSEEK | descriptor, signed offset, origin (0 set, 1 current, 2 end) | the new position |
| 63 | FSTAT | descriptor, writable 40-byte `FileInfo`, exact size 40 | `0`; `kind` 2 = console, 3 = pipe |
| 64 | DUP | descriptor | the lowest free descriptor, sharing the open file |
| 65 | DUP2 | old, new | `new`; closes what `new` held |
| 66 | READDIR | directory descriptor, writable buffer, capacity (at least 272) | bytes of 272-byte `DirRecord`s; `0` at the end |
| 67 | SPAWNV | 104-byte spawn request, exact size 104 | new PID; see below |
| 68 | CHDIR | path pointer, path length | `0` |
| 69 | GETCWD | writable buffer, capacity | bytes written including the terminating NUL; `-34` if it does not fit |
| 70 | PIPE | writable pointer to two `i32` | `0`; read end then write end |
| 71 | CLOCK_GETTIME | clock (0 wall clock, 1 monotonic), writable 16-byte `{i64 seconds, u64 nanoseconds}` | `0` |
| 72 | FCNTL | descriptor, command, argument | per command; see below |
| 118 | GETCPU | none | logical CPU index executing the calling thread (stable per-CPU slot); used by the SMP acceptance workload |

Errors use negative conventional values: `-1` not permitted (missing
capability, or a process that is not the caller's child), `-2` absent
process/file, `-11` retry, `-12` allocation failure, `-13` access denied
(a mutation outside `/home` and `/tmp`, or an identity mismatch), `-14` invalid
user memory, `-22` invalid argument, `-28` no space or quota exhausted, `-38`
unknown syscall, `-16` busy (a copying present on a window that uses shared
surfaces, or a thread already blocked in join), `-110` futex timeout. A thread
entry outside an executable mapping is `-13`. Filesystem and process operations may report additional
documented errors in future ABI-compatible extensions. Programs should handle
all negative values. Syscall 14 is an initial input endpoint, not a POSIX tty;
readiness and routing limitations are listed in STATUS.md.

### Privileges

Authority is a per-process capability set, fixed by whoever created the
process and never changeable by the process itself. A program cannot obtain a
capability by choosing an executable name or a window kind. `stoat_protocol::caps`
defines four capabilities, and the desktop grants them only to the applications it
launches:

| Capability | Needed for | Granted to |
| --- | --- | --- |
| `KILL_ANY` | KILL of a process the caller did not start | Terminal, Processes |
| `POWER` | POWER | Terminal |
| `LAUNCH` | LAUNCH_APP | Terminal, Files |
| `SETTINGS` | SETTINGS_SET | Settings |

Every process started with SPAWN (including everything the Terminal runs) begins
with none, whatever its parent holds. Without a capability a process can still end
itself and the processes it started, and deliver input only to its own children.
SETTINGS_GET, process listing, clipboard and file reads are unprivileged.

**Filesystem write policy.** WRITE_FILE, REMOVE, MKDIR, WRITE_AT, TRUNCATE and
RENAME (both paths) apply only to paths under `/home` and `/tmp` after `.` and
`..` are resolved. Elsewhere (`/bin`, `/etc`, `/sys`, and the roots themselves)
they fail with `-13`, even where the underlying filesystem is writable, so a
program cannot replace the executables the desktop launches. This is a fixed
policy for all unprivileged processes, not a general permission system: there are
no users, owners or per-file modes, and every process can read every file.
`cap-test` (below) checks each rule from Ring 3, including path-traversal spellings.

SPAWN returns `-12` when all 32 process slots are in use. Collecting a child's
status (WAIT) frees its bookkeeping; the memory is released and the slot becomes
reusable when the desktop's housekeeping next runs, a few milliseconds later, so a
program that spawns immediately after reaping should retry briefly.

READ_FILE requires capacity for the entire file and returns `-22` if the output
is too small. The kernel validates writable output pages before copying.
Relative paths resolve from `/home/stoat`. WAIT accepts the caller's own
children, and reports `-2` for an unrelated or absent PID. Normal EXIT status is
the low eight bits; supervisor page faults produce status 142, and externally
killed processes produce status 137. FREE requires an exact allocation base
and page count; partial frees and repeated frees return `-22`.

File buffers and stdout are limited to 64 KiB per call; paths are at most 255
bytes. Standard input is a 256-byte, nonblocking per-process queue fed through
the desktop/terminal. It has no tty line discipline. `stoat-status` consumes
queued text and publishes it through GUI_TEXT. The terminal's `send PID TEXT`
command provides a convenient way to exercise this route.

`GUI_TEXT` (syscall 11) is the original, minimal graphical operation: it copies
text into a kernel-owned, per-process status record that Processes shows
(through PROCESS_MESSAGES). Real windows use the surface protocol of syscalls
16-23, 39 and 43-45, documented in [GUI.md](GUI.md); the product desktop applications use it.
The application owns its scheduling, layout and pixels; the kernel owns the
compositor, focus and input dispatch. Pixels travel either by bounded copy
(`WINDOW_PRESENT`) or through shared buffers (`SURFACE_*`, the default).

### Blocking

The file system calls (READ_FILE, WRITE_FILE, REMOVE, SPAWN, READ_DIR, STAT, MKDIR,
READ_AT, WRITE_AT, TRUNCATE, RENAME, SYNC) are validated at the call and then
executed by a kernel worker thread: the caller sleeps until the result arrives
(shown as `FsWait` in Processes) while every other task keeps running. A
process that is killed while its request is queued is not answered. The ABI is
unchanged: results and error codes are the same as when the calls ran inside the
trap.

### Threads, TLS and futexes

A process is a leader task plus up to 63 sibling threads (64 threads including the
main thread). Siblings share the leader's address space/CR3, heap, open window set,
capabilities, working directory, descriptor table and stdin queue. Each sibling has
its own trap frame, kernel-visible thread ID, 64 KiB user stack at a per-slot
address, saved x87/XMM state and FS-relative TLS image. The global task table holds
512 tasks; at most 128 of them can be process leaders, so threads cannot consume the
process slots reserved for new programs.

`THREAD_CREATE` accepts an entry point that must lie in an executable mapping; the
entry receives the supplied argument and must not return. `THREAD_EXIT` ends only
the caller and returns its low-eight-bit status to a joiner. When the last thread
exits, the whole process exits with that thread's status and its normal reaping
path runs. `exit` (syscall 2) still terminates every thread immediately.
`THREAD_JOIN` may wait for a sibling. The target's stack and TLS mappings and its thread
slot are released exactly once, **whether the target had already terminated when the
join was called or terminates while the caller sleeps in it** (before the pthread
follow-up to 0.7 only the first case released them, so a thread that was joined while
still running kept its slot until the process ended). It is not a general `waitpid` and does not accept a
thread ID from another process. Joining a thread that is itself blocked in join reports
`-16`. Repeating a completed join returns the recorded status again, until the thread's
task-table entry is reused (below); after that the ID is unknown and a join reports `-2`.

The 512-entry task table is shared by all processes. The entry of a thread that has
terminated and been joined, and the entries of threads of a process that has been
reaped, are reused by the next `THREAD_CREATE` or process launch; before that follow-up
they were never reused, so after about 150 threads had been created since boot no
process could create another thread and a new process could start only in the slot of
a finished process. A thread that terminates and is
never joined keeps its entry (and its stack and TLS) until its process ends, like a
zombie.

The C library's `pthread` layer (`userland/libc`, see
[C_PROGRAMS.md](C_PROGRAMS.md#threads)) is built from these calls in user space and
needs nothing else from the kernel. `THREAD_EXIT` carries only 8 bits, so a
`pthread_exit` value is kept in a control record in the heap, not in the status; the
process ends when the last thread has gone, which the library arranges by calling
`exit(0)` from that thread; and a detached thread, which nobody joins, is joined by the
library at the next `pthread_create` so that its slot is released.

Static initial-exec TLS is supported. The loader reads `PT_TLS`, validates its
alignment and bounds, and maps a private copy for every thread in the
`0x0000_7e00_0000_0000` window (16 KiB per slot, 64 KiB stride, four pages). The x86-64
variant-II thread pointer is `base + align_up(memsz, align)`, and the scheduler
programs `IA32_FS_BASE` for each thread. `R_X86_64_TPOFF64`/local-exec accesses and
the linker's `PT_TLS` metadata are therefore usable. There is no dynamic TLS
(`__tls_get_addr`), TLS destructor, `FSGSBASE` permission for userspace, or
per-thread stack guard page.

`FUTEX_WAIT` checks an aligned 32-bit word in the calling process's address space
and sleeps only if it still equals the expected value. `FUTEX_WAKE` wakes waiters
on that word in the same process; `count == 0` wakes all. A process may have at
most 64 futex waiters. A wake-up and a value mismatch are both reported through the
documented return values; a timeout returns `-110`. A signal can wake a futex wait
(ABI 1.6); otherwise these waits are not interruptible. `stoat-rt::sync::Mutex` and `Condvar` are built on these
calls; the kernel does not provide POSIX semaphores or pthreads.

### Frame clock and memory diagnostics

MONOTONIC_US uses the TSC calibrated against PIT channel 2 immediately, allowing
sub-millisecond frame intervals. It has the system tick source's origin and a
nondecreasing clamp; a missing calibrated TSC falls back to the PIT counter with
coarser resolution. It is not UTC or a guarantee of microsecond sleep accuracy.
The existing TIME call retains its PIT/coalesced-tick selection, so the two calls
can differ before TIME's TSC latch activates: measure an interval with one clock.
`stoat_rt::time_us` and `stoat_rt::time::Instant` use this extension; the wrapper
falls back to TIME on an older kernel. `time::sleep` rounds nonzero fractional
milliseconds up to the scheduler resolution and caps one call at 24 hours.

MEMORY_INFO writes four little-endian `u64`s in this order:

| Offset | Field | Meaning |
| --- | --- | --- |
| 0 | heap_bytes | bytes reserved by anonymous VMAs, including lazy pages that are not committed |
| 8 | private_frames | process-owned image, heap, stack, TLS and page-table frames; excludes shared surfaces |
| 16 | allocations | live anonymous VMA count |
| 24 | heap_limit_bytes | anonymous-arena limit, currently 96 TiB |

The size must be exactly 32 and both reserved arguments zero (`-22` otherwise).
Null, read-only, freed or shared-surface output pointers fail with `-14` through
the ordinary whole-buffer validation path. It does not inspect another process
or report live Rust-object sizes. The snapshot includes all sibling threads.

ALLOC reserves up to 16 GiB per call from the anonymous arena and is demand-paged
(ABI 1.5); there is no fixed 64 MiB per-process window. The C library still caps
one `malloc` request at 16 MiB through its own arena accounting. `Pages` owns full
ranges. The runtime
allocator uses reusable 1-MiB arenas for objects up to 128 KiB, and directly
reclaimable page ranges for larger objects, including an alignment/header
overhead within the per-call limit. One fully empty arena stays warm; additional
empty arenas now return their pages. It remains a bounded `core`/`alloc` runtime,
not a Rust standard-library port.

## ABI 1.1 additions

All ABI 1.1 errors are the negated Linux `errno` numbers; `stoat_protocol::abi::errno`
lists them and `userland/libc/include/errno.h` uses the same values. Open flags
(`O_CREAT 0100`, `O_EXCL 0200`, `O_TRUNC 01000`, `O_APPEND 02000`, `O_NONBLOCK 04000`,
`O_DIRECTORY 0200000`, `O_CLOEXEC 02000000`) and the `lseek` origins are the Linux x86-64
values as well. A host test compares the call numbers here with the C header
(`userland/libc/include/stoat/syscall.h`).

### Descriptors

A process has at most 128 descriptors; the system has at most 1024 open descriptions and 64 pipes. A
*descriptor* is a small number; the *open file* behind it holds the flags and the position.
`DUP`, `DUP2`, `FCNTL(F_DUPFD)` and spawn inheritance make several descriptors share one open
file and therefore one position, as POSIX specifies. The lowest free number is always chosen.
Descriptors 0, 1 and 2 start as the console (standard input is the process's own input queue;
output goes to the system log) unless the creating process redirected them. Every descriptor is
closed when its process exits, crashes or is killed, and a pipe end held by a dead process stops
counting at once. `/sys/files` reports the open files and pipes in the system.

Files are identified **by path**: the VFS has no inode handle, so renaming or deleting an open file
affects the holder. There are no hard or symbolic links.

`OPEN` accepts `O_RDONLY`, `O_WRONLY`, `O_RDWR` with `O_CREAT`, `O_EXCL`, `O_TRUNC`, `O_APPEND`,
`O_NONBLOCK`, `O_DIRECTORY` and `O_CLOEXEC`; any other bit, or access mode 3, is `-22`. Anything that
could change a file (a write mode, `O_CREAT`, `O_TRUNC`) is held to the `/home` + `/tmp` write policy
and fails with `-13` elsewhere, with `..` resolved first. A directory opens read-only and is read with
`READDIR`; `.` and `..` are not listed and `LSEEK(fd, 0, SEEK_SET)` rewinds it. Relative paths resolve
from the process's working directory, which starts as `/home/stoat`.

`READ` and `WRITE` on files run on the filesystem worker like `READ_AT` does, so the caller sleeps
while every other task keeps running, and a second operation on the same open file waits for the first.
Writes of more than 256 bytes to the console are also handed to that worker, so a slow serial port does
not hold interrupts off for the length of a large write.

A pipe holds 4096 bytes. A write of at most 4096 bytes is all-or-nothing; a longer one writes what fits.
A read on an empty pipe and a write on a full one block, unless the open file is non-blocking (`-11`).
When every write end is closed a read returns `0` once the data is drained; writing with no read end left
returns `-32` (`EPIPE`; `SIGPIPE` is defined but not generated). Reading standard input blocks until another process
delivers input with `SEND_INPUT` (29); it never reports end of file.

`FCNTL`: `F_DUPFD (0)` duplicates to a number of at least `argument`; `F_GETFD`/`F_SETFD (1, 2)` read and
set `FD_CLOEXEC` (`execve` closes a descriptor that carries it when the new image commits); `F_GETFL`/`F_SETFL (3, 4)`
read the flags and change `O_APPEND` and `O_NONBLOCK`. Anything else is `-22`.

### SPAWNV

`SPAWNV` creates a process from a 104-byte request of thirteen little-endian `u64`: `path_ptr`,
`path_len`, `argv_ptr`, `argv_len`, `argc`, `env_ptr`, `env_len`, `envc`, `cwd_ptr`, `cwd_len`,
`map_ptr`, `map_count` and `flags` (reserved, must be zero). `argv` and `env` are blocks of
NUL-terminated strings with exactly `argc`/`envc` entries; `argc` must be 1-256, `envc` at most 128, and
the two blocks together at most 32 KiB (larger is `-7`; a block whose string count differs from its count
is `-22`). `cwd_len == 0` inherits the caller's directory; otherwise it must name a directory (`-2` or
`-20`). `map` holds `map_count` (at most 16) pairs of `i32`, (child descriptor, caller descriptor): the
child gets its own reference to the caller's open file at that number, and a caller descriptor of `-1`
leaves the child's descriptor closed. Descriptors 0-2 that the map does not mention are inherited from the
caller; no other descriptor is. The child starts with no capabilities, whatever its parent holds.

Failures: `-2` no such file, `-21` a directory, `-8` not a loadable executable, `-7` arguments too long,
`-9` a mapping that names a closed descriptor, `-22` a malformed request or a repeated child number, `-12`
out of memory or no free process slot. `WAIT` (13) collects the status as before. The old `SPAWN` (9)
still gives the child an empty environment and fresh console descriptors; a plain executable gets
`argv[0] = path`, while a `#!` script starts its interpreter with the script's own
`[interp, script, ...]` vector, exactly as `EXECVE` does. ABI 1.8
adds `fork`. `execve` arrived in ABI 1.10 and `WAIT4` with any-child support (`waitpid(-1)`, `WNOHANG`) in ABI 1.13.

### Initial stack

The kernel builds the System V x86-64 stack for every process. At entry `rsp` is 16-byte aligned and
points at `argc`; above it are the `argv` pointers and a null, the `envp` pointers and a null, and the
auxiliary vector (`AT_PAGESZ` = 4096, then `AT_NULL`); the strings are at the top of the stack. `rsp` at
entry is therefore no longer `STACK_TOP - 8`; programs built with `stoat_rt::entry!` realign the stack
themselves and are unaffected. The main stack is 64 KiB unless the ELF's `PT_GNU_STACK` `p_memsz` asks for
16-512 KiB (`ld.lld -z stack-size=`); an executable stack is still refused. `fs:0` holds the thread pointer
(the System V TLS self-pointer), so the address of a thread-local variable can be taken.

### Resources and failure behaviour

User mappings keep 512 frames (2 MiB) back for the kernel heap, so a process cannot take physical memory to
the point where a system call cannot allocate: its allocation fails with `-12` while the kernel keeps
working. Kernel buffers for user data are allocated fallibly. A process that crashes is ended with status
128 plus the CPU exception vector and everything it held is released; `c-fdleak`, `c-crash` and `c-lowmem`
in `cargo xtask ctest` check this inside the guest.

## ABI 1.3: NOTIFY

| Call | Number | Arguments | Result |
| --- | --- | --- | --- |
| `NOTIFY` | 89 | `rdi` title pointer, `rsi` title length, `rdx` message pointer, `r10` message length | 0, or `-22` (`EINVAL`) |

Posts a notification card above the taskbar (the same cards the kernel uses for
"Cannot open application" or a storage reset). The title is 1-64 bytes and the
message 0-180 bytes, both UTF-8 without control characters (a message may contain
newlines); anything else is `EINVAL` and a bad pointer is `EFAULT`. Notifications are advice,
not a delivery guarantee: the kernel accepts at most 6 per 10 seconds for the whole
system and silently drops the rest (the call still returns 0), and the desktop folds
identical consecutive notices into one card. No capability is required, because a
notice can only show text; the budget stops a misbehaving program from covering the
screen. Native Rust programs call `stoat_rt::notify(title, message)`; C headers define
`STOAT_SYS_NOTIFY`. Since ABI 1.6, `ABI_INFO` reports minor version 6 and feature mask `0x7fff`
(1.5 reported 5 and `0x1fff`, 1.4 reported 4 and `0x7ff`, 1.3 reported 3 and `0x3ff`).

## ABI 1.4: memory mapping

| Call | Number | Arguments | Result |
| --- | --- | --- | --- |
| `MPROTECT` | 90 | `rdi` address, `rsi` length, `rdx` protection (`PROT_READ` 1, `PROT_WRITE` 2, `PROT_EXEC` 4, or 0 for `PROT_NONE`) | 0, `-22` (`EINVAL`: unaligned, empty, not inside memory from `ALLOC`, or unmapped), `-13` (`EACCES`: writable and executable together) |
| `MUNMAP` | 91 | `rdi` address, `rsi` length | 0, or `-22` (`EINVAL`) |

Both act only on memory the process obtained from `ALLOC` (the C library's `mmap`). Address and length are
multiples of 4096 and every page of the range must belong to such an allocation: the program's own code, data,
stacks and shared window surfaces cannot be re-protected or released this way. A range may span part of an
allocation or several; `MUNMAP` of the middle splits the allocation and returns the frames.

* `PROT_NONE` keeps the frame but clears the page-table entry's present bit, so a user access faults (the process
  ends with status 142 and the kernel keeps running) and a system call given a buffer that touches the page fails
  with `-14` (`EFAULT`) as a whole. Restoring access keeps the page's contents.
* Pages are never writable and executable at once (W^X): `PROT_WRITE | PROT_EXEC` is refused. A program that
  generates code writes it, then calls `MPROTECT` with `PROT_READ | PROT_EXEC` and jumps to it (`mmaptest` does).
* ABI 1.4 mappings came from one 64 MiB window and every page was backed eagerly. ABI 1.5 replaced that allocator:
  see the next section. `MPROTECT` and `MUNMAP` keep the same numbers and arguments, and now act on the dynamic VMA
  table (anonymous, file-backed and shared mappings); the program image, stacks, TLS and shared window surfaces
  remain non-removable.

C headers define `STOAT_SYS_MPROTECT` and `STOAT_SYS_MUNMAP`; Rust constants are `abi::syscall::MPROTECT` and
`MUNMAP`; feature bit 10 is `abi::features::MEMORY_MAPPING`. Guest checks: `mmaptest`, the `crash` modes `guard`,
`readonly`, `nx`, `unmapped`, and `badptr` (an unassigned call number, 200, returns `ENOSYS`).

## ABI 1.5: demand paging and file mappings

| Call | Number | Arguments | Result |
| --- | --- | --- | --- |
| `MMAP` | 92 | `rdi` address hint, `rsi` length, `rdx` protection, `r10` flags, `r8` descriptor, `r9` file offset | mapping address, or a negative error |

The whole canonical lower half is available to a process: the image, stacks,
TLS and mmap arena live in non-overlapping windows below `0x0000_8000_0000_0000`
(128 TiB). The anonymous arena runs from `0x0000_1000_0000_0000` to
`0x0000_7000_0000_0000`; a reservation may be at most 16 GiB and a process may
hold at most 256 VMAs. Address arithmetic is overflow-checked and a mapping
never overlaps another VMA, the image, a stack or TLS.

Anonymous mappings (`MAP_PRIVATE | MAP_ANONYMOUS`, descriptor -1) are **lazy**:
`MMAP` records a VMA and returns without allocating a data frame. The first
read or write commits one zero-filled frame; a page never touched costs
nothing. The same applies to the C library's `mmap`, heap growth and thread
stacks. `ALLOC` (call 10) and the legacy fixed windows keep their eager
behaviour. `munmap` releases only the pages that were committed and splits a VMA
when the range is in its middle; adjacent compatible VMAs are merged.

`MAP_FIXED` places an anonymous or shared mapping exactly at a page-aligned
address. It deliberately **fails with `ENOMEM` on an overlap** instead of
replacing an existing mapping, so a stray address cannot destroy the program
image. `PROT_NONE` keeps a committed frame but removes user access; a later
`mprotect` restores it. `PROT_WRITE | PROT_EXEC` remains refused (`EACCES`).

A readable descriptor with `MAP_PRIVATE` creates a private **snapshot** of the
file (at most 16 MiB in ABI 1.5; ABI 1.7 raises the resource limit to 64 MiB,
page-aligned offset): the kernel reads the bytes through
the filesystem worker at mapping time, zero-fills the tail of the final page,
and the mapping remains valid after the descriptor is closed. Writes never
reach the file. ABI 1.7 adds coherent `MAP_SHARED` regular-file mappings;
`MAP_FIXED` of a private file snapshot remains unimplemented and fails with
`ENOSYS`. A page beyond end-of-file reads as zero.

Feature bits 11 and 12 are `DEMAND_PAGING` and `FILE_MAPPING`. Guest checks:
`vmtest` (high addresses, laziness, zero fill, guards, NX, W^X, partial unmap,
splitting/merging, boundary and overflow cases), `mmaptest` and `badptr`.

## ABI 1.6: signals and shared memory

| Call | Number | Arguments | Result |
| --- | --- | --- | --- |
| `SIGRETURN` | 93 | none; the kernel reads the frame at the user stack pointer | 0, or `-22`/`-14` for a damaged frame; does not return normally |
| `SIGACTION` | 94 | `rdi` signal, `rsi` handler, `rdx` mask, `r10` flags, `r8` old-state output (24 bytes, or 0) | previous handler, or a negative error |
| `SIGPROCMASK` | 95 | `rdi` how (0 block, 1 unblock, 2 set), `rsi` set pointer, `rdx` old-set output (8 bytes, or 0) | 0, or a negative error |
| `SIGALTSTACK` | 117 | `rdi` `stack_t` input (24 bytes: sp, flags, size; or 0), `rsi` old `stack_t` output (24 bytes, or 0) | 0, or `-22`/`-14` |
| `SHM_OPEN` | 96 | `rdi` name pointer, `rsi` name length, `rdx` flags, `r10` initial size | descriptor, or a negative error |
| `SHM_UNLINK` | 97 | `rdi` name pointer, `rsi` name length | 0, or a negative error |
| `SHM_TRUNCATE` | 98 | `rdi` shared-memory descriptor, `rsi` new size | 0, or a negative error |

**Signals.** The supported set is `SIGINT`, `SIGILL`, `SIGABRT`, `SIGFPE`,
`SIGSEGV`, `SIGTERM`, `SIGUSR1`, `SIGUSR2`, `SIGCHLD` and `SIGPIPE`; numbers
1-31 are accepted for installation and masking, but only these have a defined
delivery. `SIGKILL` cannot be caught, blocked or ignored. `SIGSTOP`, job control,
queued signals (`sigqueue`) and `SA_RESTORER` are not implemented; `sa_restorer`
is accepted for source compatibility and ignored. `SA_ONSTACK` and
`sigaltstack` are implemented for the calling thread: registration validates a
writable user mapping of at least 4 KiB, delivery switches to the stack top
unless a handler is already running on it (nested delivery stays on the current
stack), and `SIGRETURN` restores the previous on-stack state. Disabling an
active alternate stack is refused. `SA_SIGINFO` handlers receive a kernel-built
`siginfo_t` and a writable `ucontext_t`; `si_addr` is the CR2 value captured at
the page-fault trap boundary (or the interrupted RIP for non-page hardware
faults), stored per task so it survives deferred/blocked delivery. `si_code`
distinguishes `SEGV_MAPERR` and `SEGV_ACCERR` using the fault error code. The
register edits a handler makes are applied on `SIGRETURN`, after the same
selector, stack and executable-address validation as a normal frame.

Dispositions, the pending set and the blocked mask are **process-wide** and held
by the leader task; any thread may run a handler. A caught, unblocked signal is
delivered on the return to Ring 3 by writing a kernel-built frame on the
interrupted stack (or the registered alternate stack for `SA_ONSTACK`) and
pointing the trap frame at the handler. Returning executes a fixed read-only trampoline page
(`mov rax, 93; int 0x80; ud2` at `0x0000_7df0_0000_0000`) mapped into every
address space, which calls `SIGRETURN`. The kernel validates the frame magic,
user selectors, canonical stack and an executable resume address before
restoring it; a forged frame can only reproduce a user context the process could
already run. `SA_NODEFER`, `SA_RESETHAND`, `SA_SIGINFO` and `SA_RESTART` are
accepted.

A default-fatal signal ends the process with status `128 + signal` (`SIGTERM`
143, `SIGKILL` 137). Hardware faults with no handler keep the ABI 1.x status
`128 + CPU vector` (null/write 142, divide 128, invalid opcode 134, privileged
instruction 141), so existing crash tests are unchanged. Installing a handler
for `SIGSEGV`, `SIGILL` or `SIGFPE` delivers the fault instead and lets the
handler repair it; returning retries the faulting instruction. `SIGCHLD` is
queued when a child ends and the parent has a handler; default `SIGCHLD` is
ignore and `waitpid` remains independent of it. A blocked system call is woken
by a caught signal, which runs before the call resumes; descriptor operations
that were restarted report `EINTR` only when the delivery happens at the restart
point, so applications should not yet rely on universal `EINTR` delivery.

`KILL` (28) gained a second argument: `rsi` is the signal number, and 0 keeps
the ABI 1.0 meaning (`SIGKILL`). A process may signal itself and its own
children; signalling any other process needs the `KILL_ANY` capability.

**Shared memory.** A named object is created by `SHM_OPEN` with `O_CREAT`
(initially empty; `O_EXCL` refuses an existing name), sized with `SHM_TRUNCATE`
(the `ftruncate` C wrapper) and mapped with `MAP_SHARED` from its descriptor.
The table holds at most 16 objects, each at most 32 MiB, with names of up to 63
characters plus a leading slash. Frames are allocated lazily and owned by the
object; descriptor and mapping references keep it alive, `SHM_UNLINK` removes
the name immediately, and the storage is freed when the last descriptor and
mapping are gone. A shrink while a mapping exists is refused with `EBUSY`.
A named object also records the creating process's sandbox root, if it has one.
A restricted process may open or unlink only objects created under its own
root; any other name is `EACCES`, including names whose object it can guess.
Objects created by a trusted process stay reachable by trusted processes as
before, and a descriptor received over `SCM_RIGHTS` remains the supported way
to share an object across the boundary.
`MAP_SHARED | MAP_ANONYMOUS` creates the same kind of object without a name; a
private mapping of a shared object is refused with `EINVAL`, and a writable
mapping requires a writable descriptor. Guest check: `shmtest` (two processes,
10,000 atomic increments, unlink/close lifetime, anonymous shared mapping).

ABI 1.6 also raises the process limits: 128 process leaders, 64 threads per
process, 512 tasks system-wide, 128 descriptors per process, 1024 shared
descriptions and 64 pipes. Feature bits 13 and 14 are `SIGNALS` and
`SHARED_MEMORY`; `ABI_INFO` reports 1.6 and `0x7fff`. Guest checks: `sigtest`,
`sigtest-unhandled`, `shmtest`, `pthreads` and `many-processes`.

## ABI 1.7: page cache and shared file mappings

| Call | Number | Arguments | Result |
| --- | --- | --- | --- |
| `MSYNC` | 99 | `rdi` address, `rsi` length, `rdx` flags (`MS_ASYNC` 1, `MS_INVALIDATE` 2, `MS_SYNC` 4) | 0, or a negative error |
| `FSYNC` | 100 | `rdi` regular-file descriptor | 0, or a negative error |

**Page cache.** The kernel keeps a bounded cache of regular-file pages keyed by
normalised VFS path. A path is the only stable identity the VFS exposes; there is
no inode handle, so a rename or unlink while a shared mapping is live is refused
with `EBUSY` rather than allowing a new file at the same path to alias the old
frames. The cache is limited to 64 MiB (16,384 frames), and a single cached file
is limited to 64 MiB. A shared mapping loads its file once; ordinary reads and
writes then observe the same cached bytes. Clean unmapped files may be evicted.
Dirty or mapped files are never silently discarded, and allocation fails with
`ENOMEM`/`ENOSPC` rather than dropping unpersisted data. `/sys/pagecache` reports
files, pages, bytes, maximum bytes, hits, misses and writebacks.

Ordinary reads do not populate the cache; a cache miss goes to the filesystem. A
write through a descriptor updates an already-cached file in place after the
filesystem write succeeds. `WRITE_FILE` replaces a cached image, so existing
mappings see the replacement. The cache is not a second filesystem and has no
inode lifetime independent of the path.

**`MAP_SHARED` regular files.** `mmap` with `MAP_SHARED` and a regular-file
descriptor returns a VMA whose present PTEs point directly at cache frames. Every
mapping of the same path therefore shares writes, including mappings in different
processes. The mapping remains valid after the descriptor is closed, because the
VMA holds its own cache reference. A writable mapping requires a writable
descriptor; a read-only mapping of a writable file is allowed. W^X is still
enforced. `MAP_PRIVATE` remains an eager private snapshot and never writes back.
Mapping beyond the current EOF is zero-filled; those pages are not written back
until the file grows. Partial pages beyond EOF read as zero. Truncating, renaming
or removing a file with a live shared mapping returns `EBUSY`.

`MSYNC` requires a page-aligned range that lies entirely in shared regular-file
mappings. It snapshots dirty pages, writes them through the VFS, marks a page
clean only if its version still matches (so a concurrent mapped write is not
lost), and then flushes the filesystem. The current implementation performs the
same synchronous writeback for `MS_ASYNC`, `MS_SYNC` and `MS_INVALIDATE`; the
invalidate and asynchronous forms are not separately implemented. `FSYNC`
flushes every dirty cached page of that path and then the filesystem; a
non-regular descriptor returns `EINVAL`. `fdatasync` is a C-library alias of
`FSYNC`. These calls establish persistence through the VFS and device flush; they
are **not** a claim of crash consistency.

Feature bit 15 is `FILE_CACHE`; `ABI_INFO` reports 1.7 and `0xffff` at this level.
Guest check: `cachetest` (two processes, shared writes, read/write coherence,
`MSYNC`/`FSYNC`, private isolation, descriptor-close lifetime, EOF mapping,
`EBUSY` on truncate/unlink, read-only mapping protection).

## ABI 1.8: fork

`FORK` (101) takes no arguments. It creates a child process with a copied VMA
table and lower-half page tables; private present pages are marked copy-on-write
and share their physical frame until either side writes. Shared-memory and
shared-file mappings keep their existing shared identity, so the child observes
the same shared writes. The child has a new PID and TID, the parent is recorded
for `WAIT`, and both processes resume from the same user instruction: the parent
returns the child PID from `FORK`, the child returns `0`.

The child inherits the descriptor table (all open-file descriptions, offsets and
flags, including `FD_CLOEXEC` metadata), the working directory, signal
dispositions and blocked mask, terminal input queue and static TLS image. Pending
signals are cleared. It does not inherit desktop application identity, a window,
surface mappings or capabilities. Private memory, the heap and the stack are
isolated by COW. If the child writes a private COW page, it receives a private
copy; the parent's bytes are unchanged. A shared file or shared-memory mapping is
not COW and remains visible to both.

`FORK` is accepted only from a single-threaded process leader; a process with
live siblings, or a non-leader thread, gets `EAGAIN`. It also returns `EAGAIN`
when no process slot is free and `ENOMEM` when the address-space or descriptor
copy cannot be allocated. ABI 1.8 itself has no `vfork` or `clone`, and no
any-child wait; `execve` arrived in ABI 1.10 and `waitpid(-1)`/`WNOHANG` with
`WAIT4` in ABI 1.13. `waitpid(pid, ...)` collects the child and reports the
ordinary exit status. Feature bit 16 is
`PROCESS_FORK`; `ABI_INFO` reports 1.8 and `0x1ffff` at this level. Guest check:
`forktest` (parent/child return values, COW heap and global isolation, shared
descriptor offset, child exit status 7 reaped by the parent).

## ABI 1.9: Unix-domain sockets

`SOCKETPAIR` (102) takes `rdi` domain (`AF_UNIX`), `rsi` type (`SOCK_STREAM`),
`rdx` protocol (0) and `r10` a writable pointer to two `i32` descriptors. It
returns `0` and writes the connected pair, or a negative error. The existing
socket calls (73-80) also accept `AF_UNIX` for `SOCKET`, `BIND`, `CONNECT`,
`LISTEN`, `ACCEPT`, `SEND`, `RECV`, `POLL` and `SHUTDOWN` where those calls apply.

Local stream sockets use pathname addresses of at most 107 bytes. For a
restricted process the name is resolved against its working directory and held
to the sandbox path policy: `BIND` needs write permission on the resolved path
and `CONNECT` read permission, so a confined process can neither impersonate a
service name nor reach one outside its root. A trusted process keeps the
historical exact-string address. A listener has
a bounded accept queue; `accept` returns a connected endpoint. `send` copies into
the peer's bounded 64 KiB receive buffer; `recv` drains it. Closing or `shutdown`
is visible as EOF to the peer, a listener close releases pending endpoints, and
`poll` reports readable/writable/EOF readiness through the same descriptor layer
as network sockets. The endpoint table has 64 slots for the boot; ids are never
reused, so a stale duplicated descriptor cannot alias a new socket. A closed
socket keeps its slot, which means at most 64 endpoints can be created between
boots. The table is bounded, not a general file-descriptor namespace.

Not implemented: abstract namespace addresses, `SOCK_DGRAM`/`SOCK_SEQPACKET`,
`sendmsg`/`recvmsg`, `SCM_RIGHTS` descriptor passing, credentials, socket
permissions and `SIGPIPE` generation. `MSG_PEEK`, `MSG_WAITALL` and other flags
outside the existing network subset are not promised. Feature bit 17 is
`UNIX_SOCKETS`; `ABI_INFO` reports 1.9 and `0x3ffff`. Guest check:
`unixsockettest` (both `socketpair` directions, `poll`, named bind/connect/accept
and shutdown EOF).

## ABI 1.10: exec, descriptor passing and SIGPIPE

### `EXECVE` (103)

`EXECVE` takes `rdi` = a pointer to the same 80-byte `stoat_spawn_spec` block
`SPAWNV` uses, and `rsi` = its size. The descriptor map must be empty
(`map = 0`, `map_count = 0`) and `flags` must be 0; a request that carries a map
is refused with `EINVAL` rather than silently ignored, because `exec` keeps the
existing descriptor table. `cwd_len = 0` keeps the current working directory.

`EXECVE` and `SPAWNV` use one parser for the wire block (`parse_spawn_request` in
`process/posix.rs`), so a malformed block cannot mean different things to the two
calls. An empty argument vector (`argc = 0`, `argv_len = 0`, `argv_ptr` may be
null) is accepted for `EXECVE`: the initial stack is laid out with `argc = 0` and
`argv[0] = NULL`, as Linux allows. `SPAWNV` still requires at least one argument.
The libc wrappers bound the vectors at 256 arguments, 128 environment entries and
32 KiB in total before allocating; `execvp`/`execvpe` search `PATH` (default
`/bin:/home/stoat/bin`) for a name without `/`, while `execv`/`execve` use the path
as written. There is no shebang interpreter and no `fexecve`.

On success the call does not return: the process image is replaced and execution
starts at the new entry point with a fresh System V initial stack. The process
keeps its PID, TID, parent, identity and window. It keeps every descriptor except
those marked `FD_CLOEXEC`, which are closed at the commit point; it keeps the
working directory (unless the request names another one) and the blocked signal
mask. Caught dispositions revert to `SIG_DFL`, ignored ones stay ignored and
pending signals are cleared, as POSIX specifies. Private memory, copy-on-write
shares, the mapping table, static TLS and the thread pointer are replaced, so the
new image starts with no inherited address space; shared-memory and shared-file
mappings of the old image are released.

StoatOS files carry no mode bits: executable access is decided by ELF validation,
not by an `x` bit, and there is no `setuid`/`setgid` or capability gain on exec. A
process that already holds launcher capabilities keeps them across exec, exactly
as POSIX keeps credentials; an installed application starts with none. This is a
documented property, not an authentication policy.

A failed `EXECVE` returns to the caller and leaves it running unchanged:
`ENOENT` for a missing path, `ENOEXEC` for a file that is not a loadable ELF64
image, `EISDIR` for a directory, `E2BIG` for an argv/env block above the ABI
limits, `ENOMEM` when the new address space cannot be built, and `EFAULT` for a
bad user pointer. The call is refused with `EAGAIN` when the process has more
than one live thread: POSIX would terminate the other threads, and this kernel
does not pretend to do so. The replaced address space is freed by the desktop's
housekeeping pass, after the CPU has left it, so a page table that is still the
active CR3 is never freed underneath a running task.

Feature bit 18 is `PROCESS_EXEC`. Guest checks: `execve` (`exectest`,
`execchild`, `execprobe`, `execthreads`, `orphantest`, `execrun`): image
replacement, PID preservation, argv and environment, the empty argument list,
`execl`/`execle`/`execvp` PATH search/`execvpe`, pipe/eventfd/timerfd/socket
inheritance, `FD_CLOEXEC`, failed-exec descriptor and memory preservation,
`ENOENT`/`ENOEXEC`/`EISDIR`/`EFAULT`/`EINVAL`/`E2BIG` failures, twelve malformed
ELF images, four concurrent children, parent-exit-before-child, the `EAGAIN`
refusal for a multithreaded process, and the native fork+exec launcher.

### `SENDMSG` (104) / `RECVMSG` (105)

Both take `rdi` = descriptor, `rsi` = pointer to a 56-byte `struct msghdr` in the
x86-64 layout, `rdx` = flags. At most eight `struct iovec` entries and 64 KiB of
payload are accepted in one call (`EMSGSIZE` otherwise). `recvmsg` writes the
peer address length as zero (a connected local socket has no address to report)
and updates `msg_flags` and `msg_controllen`.

Ancillary data supports exactly `SOL_SOCKET`/`SCM_RIGHTS`: one or more control
records carrying `int` descriptors, at most 32 per message and 64 unread in one
endpoint. Any other level/type is refused with `EOPNOTSUPP`; an invalid
descriptor number is `EBADF` and nothing is sent. The kernel transfers a
reference to the open-file *description*, not a copy of descriptor numbers, so
the receiver shares the file offset and flags, exactly as `dup` would.

A sent descriptor becomes visible to the reader when it consumes the first byte
of the message that carried it; a message with no bytes delivers immediately, so
pure `SCM_RIGHTS` messages work. `msg_controllen` describes the record actually
written. If the control buffer is too small, or the receiving process has no free
descriptor, `MSG_CTRUNC` is set, and descriptors that cannot be installed are
closed rather than leaked. Closing a socket that still holds unread descriptors
releases them. Descriptors are only passed within a process tree that already
shares the socket: there are no credentials, no pid passing and no
`SCM_CREDENTIALS` (refused with `EOPNOTSUPP`).

Per-call flags (`SEND` and `RECV` in `r10`, `SENDMSG` and `RECVMSG` in `rdx`)
combine only `MSG_DONTWAIT` (0x40, this call does not block) and `MSG_NOSIGNAL`
(0x4000, no `SIGPIPE`); any other bit is `EOPNOTSUPP`. Until the 1.2 hardening
pass the kernel read these from the description's flags instead and so ignored
both. A plain `read`/`recv` (no control buffer) that consumes the byte a
descriptor travelled with closes that descriptor, as POSIX specifies; descriptors
beyond the control buffer are closed and `MSG_CTRUNC` is set. A socket that is
reachable only through descriptors queued in unreachable sockets (a socket sent
through its own peer, or two pairs exchanging ends) is collected by the kernel
when a descriptor is closed, so such cycles cannot pin endpoint slots.

Feature bit 19 is `DESCRIPTOR_PASSING`. Guest checks: `fdpass` (file, socket and
cross-process passing, shared offset, `EBADF`/`EOPNOTSUPP` refusals, and an
open-description count that does not grow when unread descriptors are dropped
with their socket).

### `SIGPIPE`

A write or send whose reader is gone generates `SIGPIPE` as well as returning
`EPIPE`, which is what portable code expects: with the default disposition the
process ends with status 141, and with `SIG_IGN` the call simply reports `EPIPE`.
`MSG_NOSIGNAL` suppresses the signal. Guest check: `fdtest` (ignored disposition
returns `EPIPE`; a child with `SIG_DFL` ends with 141).

## ABI 1.11: event counters and readiness sets

### `EVENTFD` (106)

`EVENTFD(initial, flags)` creates a counter descriptor. `flags` may combine
`EFD_SEMAPHORE` (1), `EFD_NONBLOCK` (0x800) and `EFD_CLOEXEC` (0x80000); anything
else is `EINVAL`, as is an initial value of `u64::MAX`. `write` adds a
little-endian `u64` to the counter; `read` returns the total and resets it, or
returns one and decrements a semaphore counter. Both require at least eight
bytes and use the first eight. A read of a zero counter blocks unless
`EFD_NONBLOCK` is set (`EAGAIN`). An addition that would reach `u64::MAX` blocks
or reports `EAGAIN`, so a counter can never overflow silently. `poll` reports
`POLLIN` while the counter is non-zero and `POLLOUT` while it can still grow.

### `EPOLL_CREATE` (107), `EPOLL_CTL` (108), `EPOLL_WAIT` (109)

`EPOLL_CREATE(flags)` creates a readiness set; `flags` may be `EPOLL_CLOEXEC`
(0x80000). `EPOLL_CTL(set, op, fd, events)` with `op` 1 add, 2 delete, 3 modify
takes a packed 12-byte `struct epoll_event {u32 events; u64 data}`; `events` may
combine `EPOLLIN`, `EPOLLOUT`, `EPOLLERR`, `EPOLLHUP`, `EPOLLRDHUP`, `EPOLLET`
and `EPOLLONESHOT`. `EPOLL_WAIT(set, events, maxevents, timeout_ms)` writes up to
`maxevents` (at most 64) records and returns how many, `0` on timeout, and a
negative error otherwise; a negative timeout waits indefinitely.

Readiness is computed by one kernel function for every descriptor kind: console
input (`POLLIN` when bytes are queued), console output (always writable), regular
files and directories (always readable and writable), pipes (data, `POLLHUP` when
no writer remains, `POLLERR` when no reader remains), sockets (local and network),
and event counters. `POLLERR`, `POLLHUP` and `POLLNVAL` are reported regardless of
the requested mask. `POLL` uses the same function, so pipes, files and event
counters are pollable; `poll` reports a timeout as zero ready descriptors, not as
an error.

Level-triggered entries are reported on every wait while they remain ready.
`EPOLLET` entries are reported only when their readiness changes (the kernel
remembers what it last reported), and `EPOLLONESHOT` disables the entry after one
report. A descriptor closed while registered is silently dropped, as Linux does.
A registration belongs to the open-file *description* the number named when it
was added, not to the number: closing a registered descriptor and reusing its
number for another object drops the old interest instead of applying it to the
new object, and `EPOLL_CTL_ADD` of the reused number succeeds. A shared-memory
descriptor cannot be registered (`EPERM`). `EPOLLET` is derived from the change in
readiness between two scans, so a level that is consumed and refilled between
two waits without the scan seeing the lower level is not reported again; this is a
known limitation. A set is bound to the process that created it: registrations name descriptor
numbers of that process, so `epoll_ctl`/`epoll_wait` from another process return
`EPERM`, and a readiness set cannot be registered in another set (`EINVAL`).
Limits: 32 sets, 64 counters and 128 registrations per set; `ENFILE`/`ENOSPC`
when exhausted. A wait is interruptible and reports `EINTR`.

Feature bit 20 is `EVENT_DRIVEN_IO`. Guest check: `iowait` (counter modes and
overflow, `poll` readiness, level- and edge-triggered sets for pipe/socket/
counter, closed-descriptor removal, `EEXIST`/`EBADF`/`EINVAL` errors, a 40 ms
timeout that really expires, and a wait woken by another process).

## Executable and memory contract

The loader accepts little-endian x86-64 ELF64 version 1, System V ABI, with at
most 32 program headers. Three executable forms are supported:

* `ET_EXEC` at its link address (the original form);
* static PIE: `ET_DYN` with `PT_DYNAMIC` and no `PT_INTERP`. The kernel chooses a
  2 MiB-aligned bias in `0x01000000..0x30000000` from the random source, maps
  segments at `bias + p_vaddr` and applies the validated `R_X86_64_RELATIVE`
  entries itself. Only image-base randomization, not full ASLR;
* dynamic PIE: `ET_DYN` (or `ET_EXEC`) whose `PT_INTERP` is exactly
  `/lib/ld-stoatos.so`. The kernel loads that fixed, read-only system image as
  well, passes `AT_BASE = 0` and a private prelinked tag, and transfers control
  to the interpreter. The interpreter resolves `DT_NEEDED`, relocates both
  images and enters `AT_ENTRY`; see
  [DYNAMIC_LINKING.md](DYNAMIC_LINKING.md). Any other interpreter path, and an
  `ET_DYN` file without `PT_DYNAMIC`, is `ENOEXEC`.

A single `PT_TLS` initial-exec template is supported as described above. Each
loadable segment starts on a 4096-byte boundary with congruent file offset, is
readable, and cannot be writable and executable simultaneously. Segment page
ranges may not overlap. The entry address must be inside an executable LOAD
segment. Executable stacks, overlapping segments, kernel-space addresses and
relocation arithmetic that would overflow are refused without touching the
calling process.

Executable segments occupy `0x00400000..0x40000000`; their total rounded memory
size is limited to 16 MiB. Per-thread TLS occupies four pages per slot in
`0x68000000..0x68100000`; per-thread stacks occupy 16 pages per slot below
`0x7ff00000`, leaving unmapped gaps between slots. Bytes between file size and
memory size are zeroed.
The kernel supplies private stack/heap regions outside the image range and
retains ownership of page tables and all higher-half mappings. Applications
must not set IOPL, interrupt flags directly, or access devices. A userspace
exception terminates the offending process, while kernel exceptions retain the
existing fatal diagnostics.

Only `int 0x80` is enabled. Fast `SYSCALL` and `SYSENTER` entry routes are
disabled rather than leaving bootloader-programmed privileged entry points
available to Ring 3. A direct `SYSCALL` instruction therefore causes a contained
invalid-opcode exception. NX support is required for user address spaces.

The freestanding `x86_64-unknown-none` target uses no red zone. The scheduler
saves/restores legacy x87/MMX/XMM state using FXSAVE/FXRSTOR, while AVX and XSAVE
remain disabled. Programs must follow that target contract and must not enable
AVX/extended-vector compiler features.

## Building applications

`cargo xtask image` builds the userspace package before packaging `/bin/*.elf`
into the initramfs. Build applications independently with:

```powershell
cargo xtask users
cargo xtask users --release
```

The userspace build script installs
`userspace/linker.ld`, which links text at `0x400000` and separates RX, R, and RW
LOAD segments. The userspace code model override is required because the
workspace's default target flags use the higher-half kernel code model.
xtask scopes these overrides to its child process and disables userspace release
LTO because the precompiled core library uses a different code model. Kernel
release LTO remains enabled. Direct external builds must use equivalent scoped
flags and the userspace linker script. The supported external workflow is
`cargo xtask native`, described in [NATIVE_APPS.md](NATIVE_APPS.md). It builds a
package that is not a workspace member, copies the ELF into `/bin`, writes
`/etc/startup-apps`, and can boot the result and verify the application's own
markers and screenshot.

A minimal application is:

```rust
#![no_std]
#![no_main]
stoat_rt::entry!(main);
fn main() -> ! {
    stoat_rt::print("Hello from Ring 3\n");
    stoat_rt::exit(0)
}
```

The entry macro establishes SysV stack alignment before calling Rust. Panics
print a diagnostic and exit with code 101. `stoat_rt::Pages` owns an allocation
and releases it on drop; it offers checked Rust slices over mapped user pages.
This is a small native runtime, not the Rust standard library. There is no Rust
`std`, pthread, signal, `mmap`, socket or dynamic-loader layer. C programs use the separate
C library of [C_PROGRAMS.md](C_PROGRAMS.md), whose limits are listed in
[POSIX_COMPATIBILITY.md](POSIX_COMPATIBILITY.md). `stoat-rt`
provides only its documented wrappers, `thread`, `futex`, `sync`, `time`,
`process`, `fs` and the bounded arena allocator. The optional `stoat-game` crate
adds game-facing services on top of those calls: shared-buffer windows with
full/damage presentation, decoded input edges, fixed-step frame timing, and bounded
asset/save transfers. It adds no separate graphics ABI. Pointer lock, raw relative
motion, fullscreen, audio and GPU access remain absent. `platform-demo` contains
native probes for the clock and memory extensions. None of these Rust interfaces is
`std` or POSIX compatibility; `stoat_rt::posix` wraps the ABI 1.1 calls.

## Included programs and evidence

| ELF | Purpose |
| --- | --- |
| `/bin/worker-a.elf` | CPU-bound loop for 350 ms without sleeping/yielding, then wake/exit |
| `/bin/worker-b.elf` | Independently compiled peer of worker A in its own address space |
| `/bin/syscall-test.elf` | ABI, pointers, allocation/free, filesystem, sleep and child spawn/wait assertions |
| `/bin/fault-test.elf` | Deliberate Ring 3 access to supervisor-only kernel memory |
| `/bin/stoat-status.elf` | Continuously publishes desktop text through graphical IPC until terminated |
| `/bin/fault-null.elf` | Null-page read must produce contained PF14/status 142 |
| `/bin/fault-write.elf` | Write to RX text must produce contained PF14/status 142 |
| `/bin/fault-nx.elf` | Execute a private RW+NX heap page; must produce PF14/status 142 |
| `/bin/fault-syscall.elf` | Unsupported fast SYSCALL must produce UD6/status 134 |
| `/bin/fault-privileged.elf` | CLI at CPL3/IOPL0 must produce GP13/status 141 |
| `/bin/gui-probe.elf`, `/bin/gui-probe-child.elf` | Raw malformed window/present/event/title arguments, quotas, foreign handles and crash cleanup |
| `/bin/surface-probe.elf`, `/bin/surface-probe-child.elf` | Hostile shared-surface client: invalid, foreign and stale handles, malformed structures and pointers, wrong-buffer presents, kernel calls handed pointers into a surface, quota, create/map/destroy churn, and children that execute from a surface, use it after destroying the window, crash while presenting or exit holding one |
| `/bin/gui-bench.elf` | Presentation cost of the copying, shared and zero-copy strategies, read from the kernel's own counters |
| `/bin/io-load.elf`, `/bin/tick-probe.elf` | Four passes of 16 MiB write, flush and verify while a second process measures how late its 1 ms sleeps wake |
| `/bin/storage-test.elf` | Six MiB file create/verify/rename/truncate/delete, capacity errors, disk exhaustion on small volumes |
| `/bin/cap-test.elf` | Every capability denial and write-policy rule from an unprivileged process, then a crash with an open window |
| `/bin/gui-flood.elf` | A client that stops reading events while input keeps arriving: bounded queue, overflow event, newest events kept |
| `/bin/exhaust-test.elf` | Memory window, process table and surface budget driven to their limits, then recovery with no leaked frames |
| `/bin/platform-demo.elf` | Two four-thread waves: TLS isolation, timer preemption, mutex/condvar, atomic, timed futex, join and stack/TLS slot reuse, plus a `/home` round trip; game-extension probes additionally exercise four queued mutex waiters, microsecond clock samples, empty-arena reclamation/reuse, 4-MiB page allocations and hostile memory-query pointers |
| `/bin/stoat-terminal.elf`, `stoat-files`, `stoat-notes`, `stoat-settings`, `stoat-about`, `stoat-processes`, `stoat-browser`, `stoat-installer`, `stoat-calculator`, `stoat-help`, `stoat-code`, `stoat-image` | The product desktop applications, started by the launcher with their capabilities. StoatSheet and PDF Reader share the Notes and Image executables through launch modes. |

`cargo xtask stoatmc` additionally installs `/bin/stoatmc.elf` and a selected
`/share/stoatmc` asset pack. The normal image has neither. The component runs as
an unprivileged Ring 3 process and exits with status 0 after saving its viewer
state; see [NATIVE_APPS.md](NATIVE_APPS.md).

A `cargo xtask native --run` image additionally contains the independent
`native-gallery` example. It verifies version 1, a persistent `/home` write/read/
remove cycle, creates a 640x360 shared-memory window, paints it, leaves it visible
long enough for a QMP screenshot, and exits with status 0. The default image does
not contain that program.

The worker loops read TIME but never request a scheduling point while busy.
Kernel timer-preemption counters and both completion messages are required to
establish preemptive execution. A heartbeat alone would not prove this.
The two workers keep different x87 and XMM15 bit patterns live across the busy
loop and check both on completion, exercising floating-point state isolation.
The syscall test also repeats allocation/free 128 times, checks zeroing and
address reuse, and waits on a child after its address space has been reclaimed.
It launches each hostile ELF and checks its fault exit code before reporting
`isolation probes PASS null write NX syscall privileged`.
`syscall-test` exits nonzero at its first failed assertion. Build success is not
a substitute for QEMU execution; actual integration results are recorded in
STATUS.md and the test logs.


## ABI 1.12: secure random bytes

### `GETRANDOM` (110)

`GETRANDOM(buffer, length, flags)` fills `buffer` with cryptographically secure random bytes and returns
`length`. `length` is 1 to 256 and `flags` must be 0 (`EINVAL` otherwise); a bad pointer is `EFAULT`, and `EAGAIN`
means the generator has not been seeded yet (it refuses rather than return predictable bytes). Feature bit 21 is
`SECURE_RANDOM`. The C library's `getrandom()` in `<sys/random.h>` splits larger requests.

The generator is ChaCha20 with fast key erasure (`stoat_util::random`, checked against the RFC 8439 vector). It is
seeded at boot from `RDRAND` (when the CPU has it), timing jitter of the time-stamp counter and the clocks, and each
request mixes in fresh `RDRAND`/TSC material. `/sys/random` reports which sources were used. **QEMU's default CPU model
has no `RDRAND`, so a default QEMU guest is seeded by timing jitter only, which is weaker; boot with `-cpu max` for a
hardware source.** Guest check: `randtest`.

## ABI 1.13: memory advice, sandboxing, entropy report and wait status

ABI minor version 13 adds calls 111-115 and four feature bits (22-25). Existing numbers, arguments and results are
unchanged. All errors remain negative Linux `errno` values.

### `MADVISE` (111)

`MADVISE(address, length, advice)`. The address and length must be page aligned. `MADV_NORMAL`, `MADV_RANDOM`,
`MADV_SEQUENTIAL` and `MADV_WILLNEED` are accepted as hints. `MADV_DONTNEED` releases the committed private pages of
a dynamic mapping (`mmap`/`ALLOC`) while keeping the range reserved with its protection: the next access faults in a
fresh zeroed page, and the returned frames become available to the system. Shared file and shared-memory mappings are
refused with `EINVAL` because their pages belong to another owner. `MADV_FREE` is not implemented (its lazy
semantics would be misrepresented by eager discard) and returns `EOPNOTSUPP`. Feature bit 22 is `MEMORY_ADVICE`.
The C declaration is `madvise()` in `<sys/mman.h>`. Guest checks: `ff-jit`.

This is the interface a JavaScript engine uses to hand nursery pages back without unmapping them.

### `SANDBOX_SPAWN` (112)

`SANDBOX_SPAWN(spec, spec_len, root, root_len)` starts a child process with a kernel-enforced restricted policy. The
request block is the `SPAWNV` one (104 bytes, same argv/env/cwd/descriptor map). `root` is an absolute, normalised
directory below `/home` or `/tmp`; `/`, `/home`, `/tmp` themselves, relative paths, `..` components and paths with
empty components are refused (`EACCES` or `EINVAL`). Returns the child's PID.

Resource limits and thread limits are fixed by the kernel: the frame budget is an eighth of usable frames, capped at
64 MiB and floored at 4 MiB; the thread limit is 8 including the main thread. The child receives no capabilities and
no launcher identity.

### The restricted process class

A restricted process is not a userspace flag. The kernel checks the policy on every relevant operation:

* **Paths.** Every path is normalised by the VFS first, then the policy is applied. Reads are allowed only inside the
  root plus a read-only allowlist (`/sys/meminfo`, `/sys/random`, `/sys/version`, `/sys/uptime`, `/sys/cpuinfo`);
  writes are allowed only inside the root (and must also satisfy the normal `/home`+`/tmp` userspace write policy).
  `open`, `stat`, `readdir`, `chdir`, `mmap`-by-path, `spawn` and `exec` all go through that check.
* **Process creation.** `SPAWNV`, `SANDBOX_SPAWN` and `EXECVE` return `EPERM`. A content process cannot manufacture a
  peer with a wider root or replace the image the policy protects.
* **Signals.** A restricted process may signal only itself; `KILL` of any other process is `EPERM`, independently of
  the capability table.
* **Quotas.** A committed-frame allocation beyond the budget fails the same way physical exhaustion does, so the
  faulting process dies alone. `THREAD_CREATE` beyond the thread limit returns `EAGAIN`.
* **Inheritance.** `fork` copies the policy, so forking cannot launder authority. Descriptors passed with
  `SCM_RIGHTS` remain usable: an explicitly authorised handle is the supported broker channel and does not let the
  child *name* a path outside its root.

`/sys/sandbox` lists every live process with its class, root, committed frames, frame limit, live threads and thread
limit, so a test can verify confinement against kernel state rather than trusting the application. Feature bit 23 is
`SANDBOX`. The C helper is `stoat_spawn_sandbox()` in `<stoat/stoat.h>`. Guest checks: `ff-sandbox`.

**This is a foundation, not Fission.** It does not implement a syscall allowlist, per-handle rights reduction, a
broker service, mount/namespace isolation, or content-process JIT policy. Those remain phase-7 requirements; see
`docs/FIREFOX_REQUIREMENTS.md` (PRC-008, SEC-001).

### `SANDBOX_INFO` (113)

`SANDBOX_INFO(info, 64, root_buffer, root_capacity)` writes eight little-endian `u64`s: class (0 trusted, 1
restricted), flags (`MAY_SPAWN` bit 0, `MAY_READ_SYSTEM_INFO` bit 1, `MAY_USE_WINDOW` bit 2), frame limit, committed
frames, thread limit, live threads, root length and a reserved word. It returns the root's length and copies at most
`root_capacity` bytes of it. A trusted process reports class 0, all three flags, `u64::MAX` frames and the 64-thread
process limit.

### `RANDOM_INFO` (114)

`RANDOM_INFO(info, 64)` returns eight `u64`s: ready, strong, assessed entropy credit in bits, reserved, RDRAND words
absorbed, jitter samples absorbed, requests served and bytes served. `ready` means `GETRANDOM` will answer;
`strong` means a hardware seed was absorbed. Jitter credit is conservative and capped; a jitter-only boot reports
`strong=0` and `/sys/random` says so in words. Device-completion timing from the disk and network interrupts is
accumulated lock-free and mixed into the next request. Feature bit 24 is `ENTROPY_REPORT`. Guest check: `ff-runner`
also verifies `/sys/random` reports a strength, and `randtest` covers `GETRANDOM` itself.

### `WAIT4` (115)

`WAIT4(pid, status_ptr, options, 0)`. `pid > 0` waits for that child, `pid <= 0` for any child. `options` accepts
only `WNOHANG` (1); anything else is `EINVAL`. When nothing has finished and `WNOHANG` is set it returns 0; with no
such child it returns `ECHILD`; otherwise it returns the child's PID and writes a 32-bit POSIX wait status at
`status_ptr` (which may be NULL).

A child whose parent has `SIGCHLD` set to `SIG_IGN` is reaped automatically.
That decision is made from the parent's state *before* a blocked waiter is
woken, and a parent blocked in `WAIT4` for that specific child keeps it
collectable: waking the parent and then treating it as uninterested would
return `ECHILD` for a status the call was waiting for.

The status is `exit_code << 8` for a normal exit, and the signal number (with the core bit clear) when a signal
ended the process, so `WIFSIGNALED`/`WTERMSIG` work. A CPU exception without a handler is reported as the signal it
would have delivered (`SIGFPE`, `SIGILL`, `SIGSEGV` or `SIGBUS`). The kernel records the signal that ended a process
separately from the historical `128 + signal`/`128 + vector` exit status, so an ordinary `exit(134)` is still a normal
exit and is not mistaken for a SIGABRT death. A blocking `WAIT4` re-executes the trap when a child exits, so it collects fresh state instead of trusting
a value computed earlier. Feature bit 25 is `WAIT_STATUS`. libc `waitpid()`/`wait()` use this call. Guest checks:
`ff-ipc`, `ff-sandbox`, `ff-stress`.

### Kernel-thread self-test surface

The boot self-test of the general kernel-thread pool (spawn, sleep/wake, exit, join, slot reuse and guard-page
registration) is recorded in `/sys/selftest` as a `kernel-threads ok: ...` line as well as the kernel log, because
the log ring can roll over before a guest test reads it.

## ABI 1.14: advisory file locks and dynamically linked executables

ABI minor version 14 adds calls 116-117. Existing numbers, arguments and results are unchanged. There is no new feature
bit for either: a program that needs locks or an alternate signal stack probes the call and treats `ENOSYS` as "not available".

### `FILE_LOCK` (116)

`FILE_LOCK(fd, command, request_ptr, 0)` with `command` 0 = set, 1 = get. `request_ptr` points at 40 bytes:
`type: i32` (0 read lock, 1 write lock, 2 unlock), `kind: i32` (0 record lock, 1 `flock`), `start: i64`, `len: i64`
(0 = to end of file), `pid: i64` (output of *get*), `reserved: i64`. `fd` must be an open regular file (`EBADF`
otherwise).

* *Record locks* (`kind 0`, `fcntl(F_SETLK/F_GETLK/F_SETLKW)`): byte ranges, owned by the process. Setting a range
  replaces the caller's own locks over it, splitting locks that extend beyond it; unlocking a sub-range leaves the rest.
* *`flock` locks* (`kind 1`, whole file, `start` and `len` must be 0): owned by the open file description, so a forked child
  that inherited the description shares the lock and a second `open` of the same file conflicts. The two families never
  conflict with each other.
* Read locks coexist; a write lock conflicts with any other owner's overlapping lock. A conflict returns `EAGAIN` and
  *get* describes the conflicting lock (`pid`, range, type) or returns type 2 (none). The kernel never blocks: the C
  library's `F_SETLKW` and blocking `flock` retry with a 2-10 ms sleep.
* A lock is discarded as soon as its process has ended or the description that acquired it has been closed everywhere,
  so a crashed or exited process cannot leave a stale lock. At most 256 locks exist; beyond that `ENOLCK`.
* Files are identified by absolute path (no inode identity yet, FS-004). Locks are advisory: ordinary `read`/`write` and
  `mmap` ignore them.

Guest checks: `rt-posix` (`cargo xtask firefox-runtime`): conflicts across forked processes, shared readers, range split,
release on close and on process exit, blocking `F_SETLKW`, `flock` description ownership and `EINVAL`/`EBADF` paths.

### Dynamically linked executables (no new call)

The kernel's ELF loader accepts a `PT_DYNAMIC` program header in an ET_EXEC image (it is data inside a writable LOAD
segment). Phase 25 added executable `ET_DYN` and the real `PT_INTERP` path through `/lib/ld-stoatos.so`; the in-process
dynamic linker remains for `dlopen` (docs/DYNAMIC_LINKING.md).

### `SIGALTSTACK` (117)

`SIGALTSTACK(stack, old)` reads a 24-byte `stack_t` (`ss_sp`, `ss_flags`, `ss_size`, or a null pointer to query) and
writes the previous 24-byte description to `old` when non-null. Registration validates that the range is a writable
user mapping of at least 4 KiB and that it does not overlap the current stack. `SA_ONSTACK` delivery switches to the
stack top with the ABI-required 16-byte alignment, nested delivery stays on the current alternate stack, and
`SIGRETURN` restores the previous on-stack state. Disabling an active alternate stack is refused with `EINVAL`; invalid
configurations return `EINVAL` or `EFAULT` without changing state. `si_addr` on `SA_SIGINFO` faults is the CR2 value
captured at the page-fault trap boundary, kept per task through deferred delivery.

## ABI 1.15: capacity-aware `RECVFROM2`

ABI minor version 15 adds call 119, `RECVFROM2(fd, buffer, length, record)`. The fourth argument points to a 24-byte
record: `capacity: u32` (input), `length: u32` (output), then 16 address bytes. The kernel reads `capacity` before it
receives, rejects a capacity below 2 with `EINVAL` before consuming a datagram, and writes at most
`min(capacity, 16)` address bytes. `length` reports the full `sockaddr_in` size even when the copy was truncated.

ABI 1.2's `RECVFROM` has no capacity argument. It now refuses a non-null address with `EINVAL`; a null address still
receives the payload and reports no source. This is a deliberate compatibility constraint: the old entry point cannot
be made safe for arbitrary direct callers, and the libc `recvfrom()` uses `RECVFROM2`. Call 118 is documented here as
`GETCPU`, returning the logical CPU index that the kernel already implements.

## ABI 1.16: the system audio mixer

ABI minor version 16 adds calls 120–122, the device-independent audio output
documented in [AUDIO.md](AUDIO.md). One format is accepted and reported:
48 000 Hz, two channels, interleaved signed 16-bit.

| Call | Number | Arguments | Result |
| --- | ---: | --- | --- |
| `AUDIO_INFO` | 120 | `buffer`, `length` | 32 on success, `EINVAL` unless `length` is exactly 32, `ENODEV` when no device is initialised |
| `AUDIO_WRITE` | 121 | `samples`, `bytes` | bytes accepted, `EINVAL` for a zero length, a length above 16 KiB or a length that is not a multiple of 4, `ENODEV` without a device |
| `AUDIO_CONTROL` | 122 | `volume`, `mute` | `volume \| mute << 8`, `EINVAL` for a volume above 100 or a mute above 1, `ENODEV` without a device |

`AUDIO_INFO` fills a 32-byte record of eight little-endian `u32` fields:
`present`, `rate`, `channels`, `volume`, `muted`, `queued_frames`,
`played_frames`, `starved_frames`. The buffer is validated as a writable user
range before anything is written, exactly like the other output calls.

`AUDIO_WRITE` is a **short-write** call: it copies what fits in the 128 KiB
mixer ring and returns that count. A player that gets a short count waits and
writes the rest; the kernel never blocks, never sleeps and never allocates on
this path, which is what makes it safe to drain from the timer tick.

`AUDIO_CONTROL` treats `-1` (`u64::MAX`) as "leave this value unchanged", so the
same call reads the state (pass `-1, -1`), sets the gain, sets mute, or does
both. A non-zero volume clears mute, because turning the gain up while muted
otherwise looks like a dead control. The result packs the state so one call can
report both values.

The `stoat-protocol` host test compares every call number in this table, the C
header and the Rust constants, and `ABI_INFO` now reports minor version 16.

## ABI 1.17: `mremap`

Call 123 resizes one existing **private** mapping without copying its bytes.

| Argument | Meaning |
| --- | --- |
| `old_address` | page-aligned start of the mapping; zero is `EINVAL` |
| `old_size` | current length in bytes; non-zero, a multiple of 4096, and the range must be exactly one mapping |
| `new_size` | requested length in bytes; non-zero and a multiple of 4096 |
| `flags` | `MREMAP_MAYMOVE` (1) and `MREMAP_FIXED` (2); any other bit is `EINVAL` |
| `new_address` | destination for `MREMAP_FIXED`; page-aligned, free, and `MREMAP_MAYMOVE` must also be set |

Shrinking frees only the pages above the new end and splits nothing else.
Growing extends the mapping in place when the address range above it is free,
which keeps every existing pointer valid. Otherwise `MREMAP_MAYMOVE` picks a
free arena range, or uses `new_address` under `MREMAP_FIXED`, reserves the
destination first, and moves the present page-table entries; mapped frames,
permissions, file/object references and copy-on-write bits move with them. A
page-table allocation failure rolls the whole call back, leaving the original
mapping unchanged. `MREMAP_FIXED` refuses to unmap anything, including the
source range, so a malformed call cannot destroy another mapping.

Shared mappings (anonymous or file-backed) are refused with `EINVAL`: another
process sees those pages, so resizing one process's view would silently change
the peer's mapping. There is no `MREMAP_DONTUNMAP` and no huge-page support.
Errors are `EINVAL` for a malformed or non-private range and `ENOMEM` when no
placement is possible; the libc `mremap()` returns `MAP_FAILED` for either.
The guest test `mremaptest` checks in-place growth, shrink, a move that keeps
contents, `MREMAP_FIXED`, refusal without `MAYMOVE`, refusal of a shared
mapping, and that a failed call leaves the original mapping intact.

## ABI 1.19: getsockopt

ABI minor version 19 adds call 127, `GETSOCKOPT`. It exists because a portable
runtime cannot finish a nonblocking connect without `SO_ERROR`: after `poll`
reports a connecting socket writable, the runtime asks the socket whether the
connect succeeded or failed. Before this call the libc reported `ENOPROTOOPT`,
so genuine Mozilla NSPR treated every completed connect as a failure.

| Call | Number | Arguments | Result |
| --- | ---: | --- | --- |
| `GETSOCKOPT` | 127 | `fd`, `level`, `option`, `value*` | 0, writing a 4-byte `int`; `EOPNOTSUPP` for any option except `SO_ERROR` |

The fourth argument is the value buffer. The libc wrapper checks the caller's
`socklen_t` capacity (at least 4 bytes), passes the pointer, and updates the
length to 4. `level` must be `SOL_SOCKET` and `option` must be `SO_ERROR`
(0x1007); anything else reports `EOPNOTSUPP` rather than an invented value.
`SO_ERROR` returns the socket's pending error — a refused or reset connect, or
zero — and clears it, so a second call reports zero. A connecting socket has no
error until it fails. `SETSOCKOPT` with `SO_ERROR` remains `EINVAL`: POSIX does
not define setting the error.

The guest test `c-nsprtest` checks the blocking connect, the nonblocking
`PR_Connect` → `PR_Poll` → `PR_ConnectContinue` sequence and a refused
connection, all through NSPR's own use of this call.

## ABI 1.18: timer descriptors

ABI minor version 18 adds calls 124-126, the `timerfd` family. A timer is a
kernel object behind an ordinary open-file description, so `dup`, `fork`
inheritance and the usual `close` lifetime apply, and the descriptor is
readable through `read`, `poll` and `epoll`.

| Call | Number | Arguments | Result |
| --- | ---: | --- | --- |
| `TIMERFD_CREATE` | 124 | `clockid`, `flags` | descriptor; `EINVAL` unless the clock is `CLOCK_MONOTONIC` (1) and flags are only `TFD_NONBLOCK` (0x800) and `TFD_CLOEXEC` (0x80000) |
| `TIMERFD_SETTIME` | 125 | `fd`, `flags`, `itimerspec` | 0; `TFD_TIMER_ABSTIME` (1) is the only accepted flag |
| `TIMERFD_GETTIME` | 126 | `fd`, `itimerspec` | 0, filling the remaining time |

The `itimerspec` wire record is four little-endian `u64` fields: interval
seconds, interval nanoseconds, value seconds and value nanoseconds. Each
nanoseconds field must be below 1 000 000 000 or the call fails with `EINVAL`.
A zero value disarms the timer; a non-zero value with a zero interval fires
once. `TFD_TIMER_ABSTIME` interprets the value as an absolute monotonic
deadline (the same millisecond timeline as `CLOCK_MONOTONIC`); otherwise it is
a relative delay. The kernel timeline has millisecond granularity, so
sub-millisecond requests round **up** to one millisecond rather than firing
always. `TIMERFD_GETTIME` reports the time remaining, not the originally
requested setting.

Reading returns one `u64` expiration count. Expirations accumulate while the
timer is not read, so a slow reader loses no ticks; a read consumes and clears
the count. A blocking read sleeps until the timer is due and then returns 8
bytes, a `TFD_NONBLOCK` descriptor with nothing pending returns `EAGAIN`, and a
non-timer descriptor returns `EINVAL`. `POLLIN`/`EPOLLIN` report readability
while the count is non-zero.

A timer that fires while a task sleeps in `poll`, `epoll_wait` or a blocking
`timerfd` read wakes that task on the next scheduler turn, which rescans
readiness. That wake is **not** the caller's timeout: `epoll_wait` still
returns 0 only when its own timeout expires. `CLOCK_REALTIME` is refused rather
than accepted without wall-clock discipline, and `TFD_TIMER_CANCEL_ON_SET` is
not implemented. Closing the last descriptor releases the timer.

`mremaptest` and `timerfdtest` are the guest regression tests; both are part of
the 67-check `cargo xtask ctest` run.

## ABI 1.23: user picture wallpaper

ABI minor version 23 adds one call. The nine built-in wallpaper styles are
compiled in; this call lets the picture a person already opened in the Image
Viewer become the tenth, personal style without giving applications the
Settings capability or a way to name an arbitrary config value.

| Call | Number | Arguments | Result |
| --- | ---: | --- | --- |
| `SET_WALLPAPER` | 138 | `path*`, `path_len` | Settings revision the change was queued with, or a negative error |

`path` is a normalised user path in the same namespace rules as `OPEN`, and the
caller needs `caps::WALLPAPER` (bit 4). The kernel reads the file off the
scheduler lock, decodes it with the shared bounded `stoat_gfx::jpeg` decoder
(the same one the viewer used to display it), and rejects anything that is not
a baseline JPEG or is larger than 16 MiB. A valid picture is copied to
`/home/stoat/.wallpaper.jpg`; the source file can then be edited or deleted
without breaking the desktop. The kernel submits `wallpaper = Picture` through
the ordinary settings channel, so the choice is persisted in
`stoat-desktop.conf` like every built-in style and is restored on the next
boot. If the file is later missing or damaged, the desktop logs it and falls
back to Forest rather than leaving a blank backdrop.

`WALLPAPER` is granted by process identity to `IMAGE_VIEWER` only. The PDF mode
of the same executable has no such capability, and installed packages receive
no capabilities. The viewer shows the action only for a JPEG it decoded
successfully; PNG and BMP remain viewable but are not accepted as wallpaper.

## ABI 1.22: installed package launch

ABI minor version 22 adds one call. It closes the association gap for an
application installed from a signed `.sapp` package whose id is not one of the
kernel's fixed `AppKind` launcher identities. Without this call, Files could
see a package's signed `share/associations` declaration but had no way to pass
the opened path to a package the kernel did not already know by name.

| Call | Number | Arguments | Result |
| --- | ---: | --- | --- |
| `LAUNCH_PACKAGE` | 137 | `id*`, `id_len`, `arg*`, `arg_len` | 0 after the launch is queued, or a negative error |

`id` must satisfy the StoatPKG package-id grammar (3-64 lowercase ASCII
letters, digits, `.` and `-`, beginning and ending alphanumeric, no `..`). An
empty `arg_len` means no argument; otherwise `arg` is a normalised path in the
same namespace rules as `LAUNCH_APP`, including the sandbox read check. The
call requires `caps::LAUNCH`; installed applications receive no capabilities,
so they cannot use it to start one another. The launched package is loaded
through the ordinary installed-application registry and starts with no
capabilities, exactly as when the launcher opens it. The package's own signed
association declaration decides which package Files asks to open, and removing
the package removes that declaration.

The call is asynchronous: success means the request was queued to the desktop,
not that the process has attached a window. A package that disappeared or
failed validation after the request is reported by the desktop's normal
"Couldn't open the app" path. `PACKAGE_LAUNCH` is feature bit 31.

## ABI 1.21: user GS base

ABI minor version 21 adds one call. It exists so a Windows compatibility
runtime can point `GS` at a real Thread Environment Block and let compiled
`gs:[0x58]` / `gs:[0x30]` instructions execute on the CPU without emulation.

| Call | Number | Arguments | Result |
| --- | ---: | --- | --- |
| `SET_GS_BASE` | 136 | `base`, 0, 0, 0 | 0, or `-EINVAL` |

`base` must be zero or a 16-byte-aligned address in the user half
(`< 0x0000_8000_0000_0000`); zero clears the base. The value is stored per task
and written to `IA32_GS_BASE` on every context switch to that task, so it is
thread-local scheduler state rather than a global switch. A task that never
calls it runs with a clear GS base, as before. The kernel itself uses no
GS-relative state, so there is no `swapgs` requirement. `GS_BASE` is feature
bit 30.

## ABI 1.20: child tracing

ABI minor version 20 adds eight calls that let one process debug a child it
explicitly started. There is **no attach**: a task has trace state only when its
parent used `TRACE_SPAWN`, and every later call is checked against the tracer
PID recorded on that child. A debugger that exits causes its traced children to
be killed, so debug authority never outlives the process that was granted it.
The implementation is in `kernel/src/process/debug.rs`; the C bindings are
`<stoat/debug.h>` and `stoat_trace_spawn()`.

| Call | Number | Arguments | Result |
| --- | ---: | --- | --- |
| `TRACE_SPAWN` | 128 | `spawn_spec*`, `len`, 0, 0 | new child PID, stopped before its first instruction |
| `TRACE_WAIT` | 129 | `pid`, `stop*`, 64, 0 | 0; copies one 64-byte stop record |
| `TRACE_CONTINUE` | 130 | `pid`, `signal`, 0, 0 | 0; signal 0 resumes, a non-zero signal terminates the target |
| `TRACE_STEP` | 131 | `pid`, 0, 0, 0 | 0; executes one instruction and reports `STEP` |
| `TRACE_GETREGS` | 132 | `pid`, `regs*`, 192, 0 | 0; copies the stopped 24-word register file |
| `TRACE_READ_MEM` | 133 | `pid`, `address`, `buffer*`, `length` | bytes copied (1-4096) |
| `TRACE_BREAK` | 134 | `pid`, `address`, `SET|CLEAR`, 0 | 0 |
| `TRACE_KILL` | 135 | `pid`, 0, 0, 0 | 0 |

`TRACE_SPAWN` accepts the same spawn specification as `SPAWNV`; the child
inherits descriptors 0-2 and starts in `DebugStop`, pinned to CPU 0. `TRACE_WAIT`
returns one stop record per wait and blocks until a stop or exit occurs. The
record is eight little-endian `u64`s: event, signal, pid, status, RIP, fault
address, CPU vector and error code. Events are `EXIT=0`, `INITIAL=1`,
`BREAKPOINT=2`, `STEP=3` and `FAULT=4`. Status uses the `WAIT4` encoding
(`code << 8` for a normal exit, the signal number for a signal death), so
`WIFEXITED`/`WEXITSTATUS` behave as in the C library.

`TRACE_GETREGS` returns 24 little-endian `u64`s in this order: r15, r14, r13,
r12, r11, r10, r9, r8, rdi, rsi, rbp, rbx, rdx, rcx, rax, rip, rflags, rsp,
cs, ss, vector, error, fault address and fs_base. Only a stopped target has a
stable register file; calling it while running is `EBUSY`. `TRACE_READ_MEM`
reads only present user pages of the traced child and never commits a lazy page
as a side effect; at most 4096 bytes per call. It cannot name kernel or another
process's memory.

A software breakpoint is installed by the kernel on a present, user,
executable page. The kernel saves the original byte, writes `int3` through the
direct map, and leaves the page's protection bits unchanged, so W^X remains
intact. A `#BP` stop reports the address of the replaced instruction. Continue
from a breakpoint temporarily restores the original byte, single-steps that one
instruction, and re-arms the breakpoint without reporting an extra stop. Step
uses the architectural trap flag. Faults in a traced leader are contained as
`FAULT` records with the real vector, RIP, CR2 and error code instead of taking
the ordinary signal path. Sibling threads are not traced: there is no
stop-the-world protocol, and this interface makes no such claim.

At most 32 breakpoints may be active. Duplicate set is a no-op, clear of an
unknown address is `ENOENT`, and invalid or non-executable addresses are
rejected before any byte is written. A target that exits keeps its status until
`TRACE_WAIT` collects it. No call permits attaching to an unrelated process,
reading kernel memory, or changing another process's registers; `TRACE_SPAWN`
is refused for a sandboxed process. This is instruction-level debugging, not
source-level debugging: TinyCC 0.9.27 emits `.symtab` but no DWARF, and the ABI
has no local-variable or source-line queries.
