# Firefox requirements matrix

**This file is the permanent tracking document for the StoatOS/Mozilla Firefox
port.** It covers all seven phases, not only the phase that produced it. Later
development sessions must update the affected rows, with evidence, rather than
starting a new checklist.

> **Related claims — keep these separate.** This matrix owns Mozilla component
> requirements and status. [FIREFOX_PORT.md](FIREFOX_PORT.md) is the narrative
> implementation record; [NSPR.md](NSPR.md) and [NSS.md](NSS.md) own those
> component ports. The independent Stoat Browser is [BROWSER.md](BROWSER.md);
> the Chromium port is [BROWSER_PORT.md](BROWSER_PORT.md) and is **BLOCKED**.
> The canonical claim index is
> [docs/README.md](README.md#browser-and-mozilla-which-document-answers-what).

Last updated: 24 November 2026 (Phase 45 — the genuine Mozilla XPCOM object foundation,
`nsISupports`, `NS_TableDrivenQI`, `nsCOMPtr`, `RefPtr`, inherited refcounting, atomic
refcounts across real NSPR threads and Gecko's own `mozilla::Mutex`/`mozilla::CondVar`
synchronization code are GUEST-VERIFIED by `cargo xtask xpcom-core` (47/47); the Phase 41
string layer remains 21/21. There is still no XPCOM threads layer, component manager or
Gecko runtime. Earlier: Phase 29 — the text stack is a shared userspace archive,
`libstoattext.a`, with ICU 58 bidi levels and L2 order, per-cluster fallback, and caret/
hit-testing over shaped clusters; the shaped Notes integration passes 14/14 and the native
engine suite 25/25. Phase 28 added genuine FreeType 2.7.1 and HarfBuzz 1.4.1 shaping in a
native StoatGlass window. The product Notes binary remains bitmap-only and no Gecko build
or runtime is claimed. See `docs/TYPOGRAPHY.md` and `docs/VALIDATION.md` Phase 29).

## How to read this

Status values, used strictly:

| Status | Meaning |
| --- | --- |
| `GUEST-VERIFIED` | Exercised by a program running in the QEMU guest, with a result recorded in `docs/VALIDATION.md` or the suite named in the row. |
| `PARTIAL` | Real implementation with stated limits; some required behaviour is absent or unverified. |
| `CONFIGURED` | Target/configure checks accept the platform; compilation or execution is not yet proven. |
| `COMPILED ONLY` | Real target objects were produced by the compiler, but no link or guest execution is proven. |
| `HOST-TESTED ONLY` | Unit-tested on the host, never exercised in the guest. |
| `IMPLEMENTED BUT UNTESTED` | Code exists and compiles; no test has run. |
| `MISSING` | No implementation. |
| `BLOCKED` | Work cannot proceed because of an external dependency (host tools, disk, unavailable hardware), not merely unstarted work. |

A syscall existing, or a name appearing in a header, is never enough for
`GUEST-VERIFIED`. The final Firefox port is a project-level goal: **no row may
claim Firefox itself is ready until phase 6 and 7 rows are green.**

## Phase map

1. Kernel, memory and process foundations.
2. Native application compatibility: libc, POSIX, C++, Rust target, dynamic
   linking.
3. Networking, TLS and internet infrastructure.
4. Graphics, fonts, desktop input and multimedia.
5. Mozilla dependencies: NSPR, NSS, SpiderMonkey, Gecko platform adaptation.
6. Actual Firefox compilation, native execution and StoatGlass integration.
7. Full browser functionality, sandboxing, media, compatibility, production
   hardening.

## 1. Kernel, memory and process foundations

| ID | Requirement | Subsystem | Current implementation | Missing behaviour | Source | Status | Test coverage | Remaining blocker | Phase |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| KRN-001 | Higher-half kernel, own page tables, kernel/user separation | `kernel/src/memory/paging.rs`, `arch/gdt.rs` | Kernel in higher half, per-process CR3, supervisor-only kernel mappings, guard-page kernel stacks, IST for #DF/NMI/#MC | No KPTI-equivalent for kernel data; kernel and user share the same PGD | `memory/paging.rs`, `arch/gdt.rs` | GUEST-VERIFIED | `smoke`, `syscall-test`, `ff-jit` (signal isolation); self-test checks section permissions | Meltdown-class isolation not addressed (single-CPU, emulated target today) | 1, 7 |
| KRN-002 | CPU exceptions and diagnostic report | `arch/idt.rs`, `fatal.rs` | IDT, TSS, IST stacks; fault report with CR2/RIP, serial and screen | No recovery of kernel faults inside drivers | `arch/idt.rs`, `fatal.rs` | GUEST-VERIFIED | `--fault pagefault/stack-overflow/oom`, crash containment tests | Kernel faults remain fatal by design | 1 |
| KRN-003 | General kernel-thread facility with guarded stacks, sleep/wake, join, reuse | `arch/stack.rs`, `process/ksched.rs` | Static pool of 6 × 64 KiB stacks each with an unmapped guard page; spawn/sleep/wake/return/join and slot reuse; filesystem worker moved onto a guarded stack | No priority, no cancellation, no per-thread names registry; pool is fixed at 6 | `arch/stack.rs`, `process/ksched.rs` | GUEST-VERIFIED | Boot self-test `kernel threads: ok` (spawn, sleep/wake, join, reuse, guard registration), recorded in `/sys/selftest` and read by `ff-runner` | Fixed pool size; no dynamic growth | 1 |
| KRN-004 | Blocking system calls without holding the shared kernel stack | `process.rs`, `process/ksched.rs` | Only filesystem calls are handed to a worker; sockets restart the trap and sleep; syscalls run with interrupts off | No preemptible syscall execution, no per-task kernel stacks; a long non-filesystem syscall still runs to completion with IF=0 | `process.rs::syscall` | PARTIAL | `ff-ipc` backpressure and blocking waits; `iowait` | Architectural limit before serious networking/TLS work | 1, 3 |
| KRN-005 | Multiple CPUs (SMP) | — | Boot CPU only | Everything: startup, locks, per-CPU data, IPIs | — | MISSING | — | Deliberately not attempted; partial SMP is worse than a stable UP kernel | 7 |
| KRN-006 | IOAPIC routing and LAPIC timer | `arch/pic.rs`, `arch/apic.rs` | Legacy PIC + PIT, LAPIC virtual wire for legacy IRQs | No IOAPIC programming, no LAPIC timer, no per-device routing beyond the one MSI-X disk | `arch/pic.rs` | MISSING | — | Blocks reliable device interrupts on real hardware and q35 without the virtual wire | 1, 7 |
| KRN-007 | MSI/MSI-X | `drivers/virtio_blk.rs` | Hand-programmed MSI-X entry for virtio-blk only | No generic MSI infrastructure, no MSI (non-X), no other devices | `drivers/virtio_blk.rs` | PARTIAL | Disk self-test + `disk-fault`; 42k+ interrupts under load | Generic PCI/MSI layer required for GPU, audio, modern NIC | 4, 7 |
| KRN-008 | Preemptive scheduling and context switching | `process.rs::switch`, `pick` | Round-robin, 4-tick quantum, wake preference, per-thread FPU state, trap-return switching | No priorities, no deadline scheduling, no CPU affinity, no accounting beyond switch counts | `process.rs` | GUEST-VERIFIED | `platform-demo`, `threads`, `ff-stress` waves, preemption counters | Fairness under mixed loads not measured | 1 |
| KRN-009 | Reliable timer interrupts and wakeups | `time.rs`, `process/ksched.rs` | PIT 1 kHz, TSC fallback when ticks are lost, timed sleeps woken on tick | No per-CPU timer, no high-resolution timer queue; wakeups have tick granularity | `time.rs` | PARTIAL | Boot timer self-test, `nanosleep_20ms_error` measurement in `ff-stress` | TCG coalescing is compensated, not fixed; real hardware unmeasured | 1 |
| KRN-010 | High-resolution monotonic time | `time.rs` | Calibrated TSC, `CLOCK_MONOTONIC` microseconds, monotonic clamp | No `clock_nanosleep` absolute deadlines, no vDSO | `time.rs` | GUEST-VERIFIED | `misc`, `ff-stress` timings, `benchmarks` | Wall clock has no NTP discipline | 1, 3 |
| KRN-011 | Machine-check/NMI containment | `arch/gdt.rs`, `fatal.rs` | IST stacks and handlers | No recovery policy | `arch/gdt.rs` | PARTIAL | Stack-overflow fault test | Hardware MCE untested | 7 |
| BOOT-001 | 128 MiB boot compatibility and bounded initramfs | `xtask/src/image.rs`, `docs/BOOT_MEMORY.md` | Product debug/release and C-test debug/release images boot at 128 MiB; programs are zlib-compressed; the image builder refuses an over-budget initramfs | The debug `legacy-desktop` smoke image does not reach the kernel at 128 MiB; ctest debug margin is 81 KiB (3247/3328) | `xtask/src/main.rs`, `xtask/src/ctest.rs` | PARTIAL | `ctest` at 128 MiB debug/release, `bootlimit` 7 checks, smoke release 128 (94) | Reduce the debug desktop footprint or provide a userspace-desktop smoke image; do not raise the budget blindly | 1, 6 |

## 2. Memory

| ID | Requirement | Subsystem | Current implementation | Missing behaviour | Source | Status | Test coverage | Remaining blocker | Phase |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| MEM-001 | Per-process address spaces and demand paging | `memory/user.rs` | 128 TiB lower half, 256 VMAs, lazy anonymous/file mappings, zero-fill on fault, guard gaps, per-space teardown | Fixed VMA cap, no large-page user mappings, no swap | `memory/user.rs` | GUEST-VERIFIED | `vmtest`, `mmaptest`, `ff-stress` | VMA cap will be hit by Gecko's mapping patterns | 1 |
| MEM-002 | W^X enforcement | `memory/user.rs`, `process.rs` | `Prot` rejects write+execute; `mprotect` refuses RWX with `EACCES`; every PTE built through `page_pte` | No per-process "no execute" policy inheritance beyond PTE flags; no SMEP/SMAP use | `memory/user.rs` | GUEST-VERIFIED | `ff-jit` (RW→RX call, RWX refused, signal on write to RX) | — | 1 |
| MEM-003 | JIT-compatible executable memory | `process.rs::memory_call`, `mmap_call` | Private RW mapping → write code → `mprotect(RX)` → execute → drop X and patch → RX again; no RWX window; x86-64 instruction cache is coherent | No dual-mapped (W^X alias) allocator, no `PROT_EXEC`-only pool, no explicit `__builtin___clear_cache` contract | `memory/user.rs::protect` | GUEST-VERIFIED | `ff-jit` executes generated x86-64 code | A dual-mapping design with explicit ownership would be needed for high-frequency patching | 1, 5 |
| MEM-004 | Copy-on-write fork | `memory/user.rs::fork_copy` | PTE-level COW with COW reference counting, VMA clone, shared file/object references retained, quota inherited | Single-threaded fork only | `memory/user.rs` | GUEST-VERIFIED | `forktest`, `ff-stress` 40 fork/COW cycles | No multithreaded fork (POSIX allows restricting it, Firefox avoids it) | 1 |
| MEM-005 | Coherent shared file mappings | `memory/page_cache.rs`, `user.rs` | Path-keyed page cache (64 MiB), shared mappings across processes, `msync`/`fsync` writeback, writable requires writable fd | No inode identity: rename/unlink/truncate of a mapped path return `EBUSY`; 64 MiB cap | `memory/page_cache.rs` | GUEST-VERIFIED | `cachetest`, `ff-ipc` shared object | Needs inode-based identity to behave like a real filesystem | 1, 2 |
| MEM-006 | `MAP_PRIVATE` file mapping semantics | `user.rs::map_file_contents` | Eager private snapshot, no writeback | Not lazy, not coherent with subsequent file writes, 64 MiB limit | `memory/user.rs` | PARTIAL | `mmaptest` | Firefox maps libraries and data files privately at scale | 1 |
| MEM-007 | `madvise` | `process.rs::madvise_call` | `MADV_DONTNEED` discards private committed pages, keeping the reservation; hints accepted; `MADV_FREE` refused honestly | No `MADV_FREE`, no huge-page advice, no readahead | `memory/user.rs::discard` | GUEST-VERIFIED | `ff-jit` (release, re-zero, error cases) | — | 1 |
| MEM-008 | `mremap` | `memory/user.rs::mremap`, `process.rs::mremap_call` | ABI 1.17 call 123: private mappings only; in-place grow when the tail is free, shrink frees only the tail, `MREMAP_MAYMOVE` moves present PTEs with frames and COW bits, `MREMAP_FIXED` only into free space, rollback on page-table failure, shared mappings refused | No `MREMAP_DONTUNMAP`, no shared remap, no huge pages; one VMA per call | `memory/user.rs`, `process.rs` | GUEST-VERIFIED | `mremaptest` in `ctest` (65 checks) | — | 2 |
| MEM-009 | Mapping/resource limits and accounting | `user.rs` quota, `process.rs` | Per-space committed-frame quota (used by sandbox), 256 VMA cap, 16 GiB arena cap, frame statistics | No global per-user accounting, no `RLIMIT_AS`/`RLIMIT_DATA` interface | `memory/user.rs` | PARTIAL | `ff-sandbox` quota kill, `lowmem` | Real limits API for ports | 1, 2 |
| MEM-010 | Memory exhaustion containment | `memory/frames.rs`, fault path | Fault-time OOM kills only the faulting process; kernel reserve; quota fail is the same path | Page-cache exhaustion policy is retention-biased | `memory/frames.rs` | GUEST-VERIFIED | `lowmem`, `ff-sandbox` hog | — | 1 |
| MEM-011 | Guard pages for user stacks | `user.rs`, `process.rs` | Main and thread stack windows separated by unmapped gaps; overflow faults are contained | No explicit `PROT_NONE` guard page below every thread stack (relies on window layout) | `process.rs` | PARTIAL | Crash `stack-overflow` test | Firefox worker stacks are large; verify layout per stack | 1 |
| MEM-012 | Address-space size and fragmentation | `user.rs` | 128 TiB window, first-fit VMA list, split/merge | 256 VMA cap, no compaction | `user.rs` | PARTIAL | `vmtest` | Long-running browser fragmentation | 1, 7 |

## 3. Processes, threads and scheduling

| ID | Requirement | Subsystem | Current implementation | Missing behaviour | Source | Status | Test coverage | Remaining blocker | Phase |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| PRC-001 | Process creation (`SPAWNV`) | `process.rs::spawn`, `posix.rs` | Bounded static ELF load, argv/env/cwd/fd map, full validation before commit | Static linking only, no `posix_spawn` attributes beyond fd actions | `process/posix.rs` | GUEST-VERIFIED | `spawn-failures`, `ff-stress` 45 spawns | — | 1 |
| PRC-002 | `fork` | `process.rs::fork_process` | COW private memory, shared descriptions/offsets, signal dispositions, TLS template | Leader-only, single-threaded | `process.rs` | GUEST-VERIFIED | `forktest`, `ff-stress` | — | 1 |
| PRC-003 | `execve` and failed-exec atomicity | `process.rs::exec_process`, `posix.rs::parse_spawn_request`, `resolve_program` | New image loaded and validated before the commit point; old space retired safely; `CLOEXEC` honoured; empty argv; libc `PATH` search; raw request validation; shebang scripts and `PT_INTERP` resolved in the filesystem worker before the commit | Cannot exec from a multithreaded process (`EAGAIN`); no `fexecve`, no `setuid` semantics | `process.rs` | GUEST-VERIFIED | `exectest` (inheritance, malformed images, limits), `execthreads`, `orphantest`, `exec-launcher`, `dlphase` failed-exec rollback | — | 1 |
| PRC-004 | `wait`/`waitpid`, any child, nonblocking, POSIX status | `process.rs::wait4_call`, libc | `WAIT4` (ABI 1.13): specific or any child, `WNOHANG`, ECHILD, POSIX status incl. signal death mapping | No job control (`WUNTRACED`/`WCONTINUED`), no process groups | `process.rs` | GUEST-VERIFIED | `ff-ipc` (`waitpid(-1,WNOHANG)`, SIGKILL status), `ff-sandbox`, `ff-stress` | — | 1 |
| PRC-005 | Orphans and parent exit | `process.rs::end_group` | Children reparented to pid 0; no dangling parent; exit status retained until collected | No init/subreaper adoption and reaping; zombie of pid 0 is never collected | `process.rs` | PARTIAL | `many-processes`, `ff-ipc` | Firefox content processes must be reaped by their parent; a crashed parent needs a reaper | 1 |
| PRC-006 | PID/handle generation safety | `process.rs` | Monotonic PID/TID (never reused until wrap), descriptor generation in `stoat-fd`, socket generation | `waitpid` by numeric PID only; no pidfd; no process generation token | `process.rs`, `crates/stoat-fd` | PARTIAL | `fdtest`, `descriptor-cleanup-*` | pidfd-style handles for race-free supervision | 1, 7 |
| PRC-007 | Capability inheritance restrictions | `process.rs::spawn`, `fork_process` | Spawn/fork children start with no capabilities; app identity is only set by the desktop launcher | No capability protocol for brokers beyond fd passing | `process.rs` | GUEST-VERIFIED | `cap-test`, `ff-sandbox` | — | 1 |
| PRC-008 | Kernel-enforced process classes | `process/sandbox.rs`, `SANDBOX_SPAWN` | Restricted class: private root, read allowlist, no spawn/exec, no signals to others, frame and thread quotas, inherited by fork; trusted class unaffected | No seccomp-style syscall filter, no per-handle rights reduction, no broker service, no namespace/mount isolation | `process/sandbox.rs` | GUEST-VERIFIED | `ff-sandbox` (18 escape attempts denied, quota kill, thread limit) | Full Fission isolation needs syscall filtering, broker IPC and per-handle rights | 1, 7 |
| PRC-009 | Per-process resource limits | `user.rs` quota, `process.rs` thread/file caps | Frame quota for restricted processes; 128 fds, 64 threads, 128 processes | No `getrlimit`/`setrlimit`, no CPU-time limits, no per-process IPC queue budget | `process.rs` | PARTIAL | `ff-sandbox`, `ff-stress` | — | 1, 6 |
| PRC-010 | Native program launcher (`fork`+`execve`+`waitpid`) | `userland/programs/execrun.c`, Terminal `run` | The Terminal starts `/bin/c-execrun.elf`; the launcher forks, execs the requested image with forwarded argv/environment/cwd, waits, and returns the child's status (127 missing, 126 other failures, 128+signal) | One foreground launcher per `run`; no interactive shell language, job control or asynchronous status report in the Terminal | `execrun.c` | GUEST-VERIFIED | `exec-launcher` in `ctest`, `apps` Terminal `run` check | — | 1 |
| THR-001 | Thread create/exit/join | `process.rs` | THREAD_CREATE/EXIT/JOIN/GETTID, private stack and TLS, FPU state, slot reuse | 64 per process | `process.rs` | GUEST-VERIFIED | `threads`, `pthreads`, `platform-demo`, `ff-stress` | — | 1 |
| THR-002 | Detached threads | libc `pthread` | — | `pthread_detach`, detached-at-create | `userland/libc/src/pthread.c` | MISSING | — | Needed by Gecko thread pools | 2 |
| THR-003 | Thread-local storage | `process.rs` | Initial-exec `PT_TLS`, per-thread FS base, 16 KiB slots | Dynamic TLS for shared libraries now exists (`__tls_get_addr`, GUEST-VERIFIED in `dyntest`; blocks are not freed at thread exit); still no TLS destructors, no FSGSBASE | `process.rs` | GUEST-VERIFIED | `platform-demo`, `ff-stress` TLS check | Dynamic TLS is required by NSS/Gecko shared libraries | 2 |
| THR-004 | Thread cancellation | — | — | `pthread_cancel`, cleanup handlers, deferred cancellation | — | MISSING | — | — | 2, 7 |
| THR-005 | Per-thread signal masks and `pthread_kill` | — | Masks are process-wide | Per-thread blocked mask and directed signals | `process/signal.rs` | MISSING | — | NSPR uses thread-directed signalling | 2 |
| SYNC-001 | Futex | `process.rs` | Wait/wake on aligned words, 64 waiters, timed wait | No PI futex, no robust list | `process.rs` | GUEST-VERIFIED | `platform-demo`, `pthreads` | Robust futexes needed for crash-safe mutexes | 2, 7 |
| SYNC-002 | Process-shared synchronisation | — | Only private futexes and shared memory | `PTHREAD_PROCESS_SHARED` mutexes/condvars | — | MISSING | — | — | 2, 7 |
| SCH-001 | Priority and starvation control | `process.rs` | Round robin only | Priorities, nice, real-time classes | — | MISSING | — | Not needed until a real browser workload is measurable | 7 |
| SCH-002 | Scheduler fairness under load | `process.rs` | Wake preference, round robin, one-shot hints | No measurement of fairness | `process.rs` | PARTIAL | `ff-stress` waves complete; fairness not measured | Compare browser-like load before changing the scheduler | 1, 7 |

## 4. IPC and shared resources

| ID | Requirement | Subsystem | Current implementation | Missing behaviour | Source | Status | Test coverage | Remaining blocker | Phase |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| IPC-001 | Unix-domain stream sockets, `socketpair` | `process/sockets.rs`, `local.rs` | AF_UNIX stream sockets, bounds, partial transfers, EOF, generation-safe ids | No `SOCK_SEQPACKET`, no `sendmsg` timestamps/creds, no `shutdown` subtleties beyond tested | `process/local.rs` | GUEST-VERIFIED | `unixsockettest`, `ff-ipc` | SOCK_SEQPACKET is useful for Gecko IPC; datagram exists for UDP only | 1 |
| IPC-002 | Descriptor passing (`SCM_RIGHTS`) | `process/local.rs` | Passing files/sockets, reference counting, queue-held refs released on close | No rights reduction on receipt; no `MSG_PEEK` with fds | `process/local.rs` | GUEST-VERIFIED | `fdpass`, `ff-ipc` (child→parent) | Rights masking for broker hand-off | 1, 7 |
| IPC-003 | Pipes | `stoat-fd` | Blocking/nonblocking, EOF, `EPIPE`, 4 KiB buffer, 64 system-wide | No `splice`/`vmsplice`, no pipe resizing | `crates/stoat-fd` | GUEST-VERIFIED | `pipeline`, `stdin-pipe`, `ff-ipc` backpressure | — | 1 |
| IPC-004 | Named shared memory | `memory/shm.rs` | 16 objects, 32 MiB each, lazy shared frames, descriptor+mapping refs, unlink lifetime | No file sealing, no POSIX shared memory names on a filesystem | `memory/shm.rs` | GUEST-VERIFIED | `shmtest`, `ff-ipc`, `ff-stress` | — | 1 |
| IPC-005 | `poll`, `epoll`, `eventfd`, `timerfd` | `process/event.rs` | Level/edge/oneshot, counters, timeouts, cross-process wakeups; ABI 1.18 timer descriptors (`TIMERFD_CREATE/SETTIME/GETTIME`, monotonic clock, absolute/periodic, blocking read, `POLLIN`), and a timer expiry wakes a sleeping readiness wait for a rescan without faking its timeout | No `EPOLLEXCLUSIVE`, no `signalfd`/`inotify`, no realtime-clock timers or `TFD_TIMER_CANCEL_ON_SET` | `process/event.rs` | GUEST-VERIFIED | `iowait`, `timerfdtest`, `ff-ipc` eventfd wake, `ff-stress` | `signalfd`/`inotify` still needed by some event loops | 1, 2 |
| IPC-006 | Bounded queues, backpressure, partial transfer | sockets/pipes | Buffers bounded; nonblocking `EAGAIN`; restartable trap on partial | No per-process IPC quota | `process/local.rs` | GUEST-VERIFIED | `ff-ipc` fill-until-EAGAIN and drain | — | 1 |
| IPC-007 | Peer crash recovery | sockets, process exit | EOF and `EPIPE`/`SIGPIPE`, descriptors released on exit/crash/kill | Pipe and socket queue memory reclaimed only with owner teardown | `process.rs::end_group` | GUEST-VERIFIED | `descriptor-cleanup-*`, `ff-ipc` crash child | — | 1 |
| IPC-008 | Generation-safe handle reuse | `stoat-fd`, `shm`, sockets | Descriptor ids internally generation-tagged; socket ids generation-tagged; stale numeric fd returns EBADF | No exported handle token; SCM_RIGHTS gives a plain descriptor in the receiver | `crates/stoat-fd` | PARTIAL | `fdtest`, `fdpass` stale cases | Handle-rights model for the sandbox broker | 1, 7 |

## 5. Filesystem and storage

| ID | Requirement | Subsystem | Current implementation | Missing behaviour | Source | Status | Test coverage | Remaining blocker | Phase |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| FS-001 | POSIX file API subset | libc, `stoat-fd`, VFS | open/close/read/write/lseek/fstat/dup/dup2/fcntl/readdir/stat/mkdir/rename/truncate/sync | No symlinks, hard links, `O_TMPFILE`, `mmap` by offset over 64 MiB, `fchmod`, `utime` | `userland/libc/src/sys.c` | PARTIAL | `fileio`, `fdtest`, `ff-ipc` | Gecko profile code uses more of this surface | 2 |
| FS-002 | Durable writes and flush | `fs.rs`, COW FS | Synchronous flush on mutation, `fsync`/`fdatasync`, persistence across reboot | No directory-entry durability model, no torn-write recovery | `fs.rs` | PARTIAL | `persistence-written`, `cachetest` | Crash consistency is a project-level gap | 7 |
| FS-003 | Users, permissions, ownership | — | A single implicit user; write policy limits userspace to `/home` and `/tmp` | `chmod`/`chown`/`umask`, setuid, ACLs | — | MISSING | — | Profiles and downloads need per-user separation | 7 |
| FS-004 | Stable file identity | VFS | Path-keyed cache | inode numbers, rename/unlink while mapped, hard links | VFS | MISSING | — | Page-cache identity and `fstat` inode for SQLite (places/history) | 1, 2 |
| FS-005 | Extended attributes / locking | `kernel/src/process/filelock.rs` | Advisory `fcntl` record locks and `flock` (ABI 1.14): range split, release on close/exit, blocking via libc retry | Mandatory locks, xattrs, inode identity (locks are path-keyed), kernel-side blocking/wakeup | `docs/ABI.md` | PARTIAL | `rt-posix` (GUEST-VERIFIED) | SQLite not yet run | 2, 6 |

## 6. Networking, TLS and internet infrastructure

| ID | Requirement | Subsystem | Current implementation | Missing behaviour | Source | Status | Test coverage | Remaining blocker | Phase |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| NET-001 | IPv4 TCP/UDP/ICMP | `net/mod.rs`, `process/sockets.rs` | TCP client/server, UDP, ICMP, retries, DNS resolver | No raw sockets restrictions beyond tested; window/scale options limited | `net/mod.rs` | GUEST-VERIFIED | `nettest`, `dnstest`, Stoat Browser HTTPS run | HTTP/2 and modern congestion control not present | 3 |
| NET-002 | DNS | `net/dns.rs` | A-record resolver, retries, timeouts, malformed-reply rejection, fixture tests | No AAAA, CNAME chains beyond tested, DNSSEC | `net/dns.rs` | GUEST-VERIFIED | `dnstest`, `nslookup` | IPv6/DNSSEC for modern web | 3 |
| NET-003 | IPv6 | — | — | Entire stack | — | MISSING | — | Many sites are IPv6-first | 3 |
| NET-004 | TLS and certificate validation | NSS 3.28.6 softoken/libssl; Stoat Browser's own rustls stack | NSS now supplies PKCS#11, SQLite certificate storage, X.509 chain/trust/hostname/validity checking and a real TLS 1.2 client in Ring 3. `nsstls` completes a verified local HTTPS exchange and rejects expired, not-yet-valid, wrong-name, untrusted and interrupted fixtures plus abrupt post-handshake truncation | No public trust store, TLS 1.3, client certs, OCSP enforcement, certificate transparency or HTTP/2; the NSS release is a legacy compatibility target, not production security; StoatWeb's stack remains separate | `userland/ports/nss`, `xtask/src/nssstack.rs`, `docs/NSS.md`; `StoatWeb` is separate | PARTIAL (NSS fixture GUEST-VERIFIED) | `STOATOS_QEMU_CPU=max cargo xtask nsstls --tcg --mem 1024` (34 checks); `certverify` (34); `cargo xtask browser` (not NSS) | Gecko/Necko integration and a supported production NSS release remain open | 3, 5 |
| NET-005 | Socket options and async readiness | `kernel/src/net`, `process/sockets.rs` | `SO_REUSEADDR`, `SO_ERROR`, timeouts, `TCP_NODELAY`, poll/epoll; a listener reports readable only when its four-slot accept queue holds a connection, and owns four listening sockets so several handshakes complete before `accept` | `SO_REUSEPORT`, `TCP_KEEPALIVE`, `accept4`, `SOCK_NONBLOCK` at create; the `listen` backlog argument does not size the queue | `kernel/src/net/mod.rs`, `process/sockets.rs` | PARTIAL (listener/accept GUEST-VERIFIED) | `listentest` 14/14: idle listener not readable, nonblocking `EAGAIN`, blocking accept of a real host connection, four pending, overflow drops the fifth, listener still usable; `net/iowait` | NSPR/Necko option coverage | 3 |
| NET-006 | HTTP/2, QUIC | — | — | Entire protocols | — | MISSING | — | Necko supplies HTTP/2; QUIC needs UDP GSO or userspace implementation | 3, 6 |
| NET-007 | Network stack robustness | `net/mod.rs` | Bounds-checked parsing, retransmission, DNS fuzz fixture, hostile client tests | No fuzzing of TCP state machine | `net/mod.rs` | PARTIAL | `dnstest`, `nettest`, hostile clients | Production hardening | 7 |

## 7. Graphics, fonts, input and multimedia

| ID | Requirement | Subsystem | Current implementation | Missing behaviour | Source | Status | Test coverage | Remaining blocker | Phase |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| GRF-001 | Framebuffer, compositor, windows | `display.rs`, `wm/`, `gui.rs` | Software compositor, shared-memory surfaces, damage tracking, stoatGlass effects | No GPU, no scaled/HiDPI, one 32-bpp format seen in a device | `wm/` | GUEST-VERIFIED | `smoke`, `smoke02`, screenshots | Firefox needs a widget backend on top of this, not X11/Wayland | 4, 6 |
| GRF-002 | 2D acceleration | — | CPU raster only | GPU or blitter | — | MISSING | — | Optional but needed for usable video/scrolling | 7 |
| GRF-003 | Input: keyboard, pointer, focus | `drivers/ps2.rs`, `input.rs`, `wm/` | PS/2 and vmmouse, keymap, pointer events, focus, drag/drop | USB HID, touch, IME, dead keys, non-US layouts, pointer lock | `input.rs` | PARTIAL | `smoke`, `ux`, `interactions` | Real hardware and IME | 4 |
| GRF-004 | Fonts and text shaping | `userland/programs/fontdemo.c`, `xtask/src/cports.rs` | Real FreeType 2.7.1 and HarfBuzz 1.4.1 behind the shared Ring 3 archive `libstoattext.a`; ICU 58.2 bidi levels/L2 order, multi-face per-cluster fallback, UTF-8, Arabic joining, `rlig`, GPOS marks, kerning, `dlig`, bounded cache, shaped caret/hit/visual mapping; fonts loaded from `/usr/share/fonts/stoat`; shaped Notes (`stoat-notes-text`) is the Rust integration and `stoat.notes.text` is the installable package | UAX #14 line breaking, the wider ICU (collation/locale data), fontconfig-style matching/cache, variable/color fonts, shipping the shaped path in the product Notes binary, a second desktop-app integration, guest installation of the package | `fontdemo.c`, `stoat_text.c`, `crates/stoat-text`, `kernel/src/apps/notes.rs`, `docs/TYPOGRAPHY.md` | PARTIAL | `typography --tcg --mem 1024`: 26/26; `notes-text`: 14/14 with a bidi row (5 runs); `text-suite`: 25/25; package built/validated | Full ICU/layout and Gecko font enumeration; product `stoat-notes` and other Rust apps remain bitmap; shaped Notes is a 1024 MiB fixture and an uninstalled package | 4, 5 |
| GRF-005 | Image decoding | Stoat Browser's own decoders | PNG/JPEG in StoatWeb (separate) | libjpeg-turbo/libpng/libwebp integration in the OS ABI | — | MISSING | — | Firefox bundles its own decoders but needs SIMD/thread support and memory | 4, 5 |
| MED-001 | Audio output | — | — | Device driver, mixer, cubeb backend | — | MISSING | — | HTML audio/video | 4, 7 |
| MED-002 | Video decode | — | — | Codec libraries, hardware or optimised software decode, YUV surfaces | — | MISSING | — | Modern web video | 7 |
| MED-003 | Clipboard and drag/drop for content | `clipboard.rs`, `drag.rs` | Text and file clipboard, cross-window drag | HTML clipboard flavours, images | `clipboard.rs` | PARTIAL | `smoke02`, `interactions` | — | 4, 6 |

## 8. Native application compatibility (phase 2)

| ID | Requirement | Subsystem | Current implementation | Missing behaviour | Source | Status | Test coverage | Remaining blocker | Phase |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| POSIX-001 | C library | `userland/libc`, `userland/libm` | Substantial subset plus phase 2C: `fcntl` record locks, `flock`, `mkstemp`, `mkdtemp`, `pread`/`pwrite`, `<fenv.h>`, `<endian.h>`, `dlopen` family, `grp.h`/`pwd.h`, `utime`, wide string primitives (`wcs*`, `wmem*`, ASCII `mbs*`/`wcs*` conversions), `swprintf`, `tzset`, `pthread_getattr_np`; Phase 41 added `memalign` (mozalloc); `chmod`/`chown` report `ENOSYS` rather than pretending | Locales, Unicode-correct multibyte conversion, `iconv`, `statvfs`, `realpath`, `syslog`, `pselect`; `pread`/`pwrite` are not atomic (no positional-I/O syscall) | `userland/libc/src/{flock,tempfile,fenv,dlfcn,wchar,misc,pthread}.c` | PARTIAL | `ctest`, NSPR suite, `rt-posix` (27 checks), `cargo xtask cbuild` | Ports pull in more than this subset | 2 |
| POSIX-002 | libm | `userland/libm` (musl 1.2.5, vendored) | All double and float C99 functions listed in `docs/LIBM.md`; `<fenv.h>` over MXCSR; built with `-fno-math-errno` | `long double` variants (declared, undefined), `<complex.h>`, errno reporting | `docs/LIBM.md` | GUEST-VERIFIED | `rt-libm` 30 checks incl. NaN/inf/±0/subnormals, ULP bounds, exceptions, four rounding modes, 4-thread reproducibility | `long double` for C++ `<cmath>` overloads | 2 |
| POSIX-003 | C++ runtime | LLVM libc++/libc++abi/libunwind 22.1.8, static | Containers, strings, smart pointers, atomics, mutex, virtual dispatch; libc++abi exceptions and unwinding; RTTI/typeinfo; cross-DSO exceptions; TLS; `_LIBCPP_HAS_LOCALIZATION=1` with a real classic C locale, `std::ostringstream`/`std::istringstream`/`std::setprecision`, integer/floating formatting, stream state and locale facets | `<filesystem>`, `<random>` devices, non-C locales, every libc++ facility; guest C++ threads are exercised | `userland/libcxx`, `userland/libc/src/locale.c`, `userland/programs/rt-cxx.cpp`, `docs/RUNTIME_PHASE2B.md` | GUEST-VERIFIED | `cargo xtask firefox-runtime` (144 checks after Phase 23, seven stream checks), `rt-cxx`, `rt-cxx-dso` | Remaining library coverage is feature-level, not an ABI blocker | 2, 5 |
| POSIX-004 | Dynamic linking | `userland/libc/src/dlfcn.c`, `userland/interp`, `crates/stoat-elf`, `kernel/src/process.rs` | In-process ELF64 linker: shared objects, `DT_NEEDED` chain, `RELATIVE/64/GLOB_DAT/JUMP_SLOT/COPY/DTPMOD64/DTPOFF64`, general-dynamic TLS, constructors/destructors, `dlopen/dlsym/dlclose/dlerror` with refcounts, search restricted to `/lib` and `/usr/lib`, 12 hostile-input rejections. **Phase 25:** executable `ET_DYN` static PIE with a kernel-chosen 2 MiB-aligned bias and kernel-applied validated `R_X86_64_RELATIVE`; a real `/lib/ld-stoatos.so` `PT_INTERP` interpreter (static `ET_EXEC`, no TLS of its own) that loads `DT_NEEDED`, binds the executable first and enters `AT_ENTRY`; executable-first symbol scope; library constructors/destructors; shebang scripts through real interpreters (`/bin/c-tsh.elf`) | Not stock Linux `ld.so` compatibility: no symbol versioning, `DT_GNU_HASH`-only objects, IFUNC, `DT_REL`/`DT_RELR`, `PT_TLS` in `DT_NEEDED` libraries, `dlopen` in a prelinked process, lazy binding; no shared library pages between processes; image-base randomization is not full ASLR | `docs/DYNAMIC_LINKING.md` | GUEST-VERIFIED (within stated limits) | `dyntest` 38 checks; `dlphase` 21 checks (PIE, `PT_INTERP`, constructor/destructor, missing library, shebang, reaping, rollback) | Stock dynamic ELF portability; unwinder still needs `dl_iterate_phdr` on images whose headers are not mapped | 2, 5 |
| POSIX-005 | Rust target / `std` | `userland/rust/x86_64-unknown-stoatos-native.json`, `userland/rust/patches/`, `userland/rust/rt-rust-native` | Native Rust 1.99.1 `std` builds with `os=stoatos` from pinned patches and guest-runs with `target_os=stoatos=true`: threads/TLS, mutex/barrier, ABI layout checks against C, filesystem and directories, C and C++ FFI, TCP send/receive and connect error, runtime stress, and `/home` persistence across a hard reboot. The interim Linux-ABI path and its 136-check Firefox runtime gate remain intact | Removal of `RUSTC_BOOTSTRAP=1`/`-Zbuild-std`; UDP acceptance; IPv6, termios, process-shared objects, arbitrary ioctls, and native unwind integration | `docs/RUST_NATIVE.md`, `userland/rust/patches/*.patch`, `docs/VALIDATION.md` Phase 3B | GUEST-VERIFIED (native std acceptance); Linux-ABI path also PASS | `cargo xtask rust-native --tcg --mem 1024` (two boots, all guest markers); `firefox-runtime` 144/144; C 65/65; SpiderMonkey 26/26 | Unstable-toolchain dependency and the documented platform subset; not a claim that every Mozilla crate builds | 2, 5 |
| POSIX-006 | pthreads | libc | create/join/exit, mutex (3 kinds), condvar, once, keys, rwlock, barrier, spin, semaphore, TLS | Detach, cancel, process-shared objects, robust mutexes, per-thread signals | `userland/libc/src/pthread.c` | PARTIAL | `pthreads`, `pthread_exit` | — | 2 |
| POSIX-007 | `select` and readiness compatibility | libc | `select` implemented over poll; poll/epoll native | `pselect`, signal masks | `userland/libc/src/select.c` | PARTIAL | NSPR tests | — | 2 |
| POSIX-008 | C++ exceptions and unwinding | `userland/cxx`, `libcxxabi`, `libunwind` | Itanium exception objects, personality, `_Unwind_*`, cross-DSO unwinding through `dl_iterate_phdr`, per-thread exception state | No native Rust PAL unwind integration; no exception support in the freestanding `--disable-rust` Mozilla probe objects | `docs/RUNTIME_PHASE2B.md` | GUEST-VERIFIED | `rt-cxx`, `rt-cxx-dso` (125-check suite) | Required for Gecko/SpiderMonkey error paths | 2, 5 |
| POSIX-009 | System call surface for ports | ABI 1.19 | 127 calls; ABI 1.17 adds `MREMAP` (123), ABI 1.18 adds `TIMERFD_CREATE/SETTIME/GETTIME` (124-126) and ABI 1.19 adds `GETSOCKOPT` with `SO_ERROR` (127), with feature bits 26-28 | `getrlimit`, `sigpending`, `sigsuspend`, `signalfd`, `statvfs`, robust futex; positional I/O is implemented in libc over `lseek`+`read`/`write`, not a native atomic syscall | `docs/ABI.md` | PARTIAL | `ctest` (67 checks, two boots), `firefox-runtime` (144 checks), `rt-posix`, guest `sigtest`, `mremaptest`, `timerfdtest` | Grown from real port requirements, not from POSIX name-matching | 2 |
| POSIX-010 | Time zone / locale data | — | UTC only | `TZ`, `localtime`, locale collation | — | MISSING | — | Intl in SpiderMonkey/Firefox | 2, 5 |

## 9. Mozilla dependencies and platform adaptation (phase 5)

| ID | Requirement | Subsystem | Current implementation | Missing behaviour | Source | Status | Test coverage | Remaining blocker | Phase |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| MOZ-001 | NSPR | `userland/ports/nspr` | Genuine Mozilla NSPR 4.35, built from the SHA-256-verified upstream release tarball, running in the guest: 64/64 unit checks (runtime init, 4 concurrent + 40 reused threads, thread-private storage, locks, condvars with signal and timeout, monotonic time, alarms and cancellation, files/metadata/pipes/poll, TCP client, nonblocking connect through `PR_ConnectContinue`, refused connect, listener bind/listen/sockname/nonblocking accept, UDP round trip, DNS, fd and thread exhaustion) plus an 18/18 integrated application started through the kernel's `fork`/`execve`/`waitpid` | Not integrated into a Gecko build; static archive only, no shared library; no accepted TCP connection (no inbound host path); `PR_Shm*`, `PR_LoadLibrary` and IPv6 unsupported | `userland/ports/nspr`, `xtask/src/nspr.rs`, `docs/NSPR.md` | GUEST-VERIFIED | `cargo xtask nspr --tcg --mem 512`: `nspr: SUMMARY pass=64 fail=0`, `nsprmoz: SUMMARY pass=18 fail=0`, 3 host HTTP requests, exit status 0 | Runs in a 512 MiB validation image, not the 128 MiB product boot; needed ABI 1.19 `GETSOCKOPT`/`SO_ERROR` and an implicit UDP bind | 5 |
| MOZ-002 | NSS / TLS for Gecko | `userland/ports/nss`, `xtask/src/nssstack.rs` | Authentic Mozilla NSS 3.28.6 from the SHA-256-pinned Firefox 52.9.0esr source, linked with NSPR 4.35 and SQLite 3.46.1, running in Ring 3. Genuine softoken/PKCS#11, SQLite `cert9.db`/`key4.db`, classic X.509 chain/trust/hostname/validity validation and libssl are built. `pkcs11` 24 checks, `nssinit` 11, `nssdb` 9, `certverify` 34 and `nsstls` 34 all pass. The TLS test negotiates TLS 1.2 `TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256` against a local test CA, performs an HTTP/1.1 GET, and rejects expired, not-yet-valid, wrong-hostname, untrusted and interrupted fixtures plus abrupt post-handshake truncation | No Gecko/Necko integration; legacy NSS release not accepted as production security; no public trust store, TLS 1.3, client certificates, OCSP enforcement, HTTP/2 or session-resumption claim. The fixture CA is installed only in a disposable validation image | `userland/ports/nss`, `xtask/src/nssstack.rs`, `docs/NSS.md` | PARTIAL, GUEST-VERIFIED (controlled fixture) | `STOATOS_QEMU_CPU=max cargo xtask nsstls --tcg --mem 1024`: 34 checks, `SUMMARY fail=0`; default CPU fails closed with `strong=0`; `certverify`: 34 checks | A maintained NSS release, Gecko integration and a real trust-store policy remain required; do not promote this compatibility stack to production | 5 |
| MOZ-003 | SpiderMonkey | `build/ext/gecko-dev` (2025-07-08 probe) | Modern `js/src` configure completes for `x86_64-unknown-stoatos`. The Rust dependency is now genuine native `jsrust`: `libjsrust.a` is built with Rust 1.99.1 and `target_os=stoatos` from the controlled `js/src/rust` workspace, then selected by the real linker. The shell is an 18,291,688-byte static x86-64 ELF at base `0x400000` with page-aligned LOAD segments. The guest initializes self-hosted/JIT code and passes arithmetic, strings, objects, arrays, closures, exceptions, GC, typed arrays, promises, a hot JIT loop, and WebAssembly compilation, memory and traps; two independent launches exit 0 | Full Gecko embedding, direct per-function optimization-status introspection, broader JS/module coverage, Intl, and the complete Mozilla Rust/XPCOM graph | `toolchain/mozilla`, `userland/programs/js-runner.c`, `userland/js/smoke.js`, `xtask/src/mozilla_native.rs`, `xtask/src/jsshell.rs` | GUEST-VERIFIED (native Rust link) | `cargo xtask mozilla-native --tcg --mem 1024`: 26/26 checks, 0 failures, `done=true`, two `exit0=true` launches; native archive SHA-256 `54adc866...`; shell SHA-256 `0f42a0a4...`; ELF base/segment checks | The shell is a large-payload test image, not part of the 128 MiB product image; Gecko browser/XPCOM integration is still absent | 5 |
| MOZ-004 | Gecko platform/XPCOM | `build/ext/gecko-dev/xpcom`, `xtask/src/xpcomcore.rs`, `xtask/src/xpcomstring.rs` | From pinned Gecko 142 (`5836a062`), the genuine **XPCOM object foundation** runs in the guest: real `nsISupports` vtable and XPIDL IIDs, table-driven `NS_TableDrivenQI`, `AddRef`/`Release`, canonical `nsISupports` and invalid-interface paths, `nsCOMPtr`/`RefPtr`/`already_AddRefed`/`CallQueryInterface`, inherited refcounting, `mozilla::ThreadSafeAutoRefCnt` across NSPR threads, and Gecko's own `mozilla::Mutex`/`mozilla::CondVar` synchronization layer (`mozglue/misc/Mutex_posix.cpp`, `ConditionVariable_posix.cpp`, `TimeStamp_posix.cpp`; 47/47 checks). The Phase 41 string layer (`nsTString`, UTF-8/UTF-16, `nsTextFormatter`, `nsTArray`, Rust `nsstring`) remains 21/21. XPIDL headers, including every `xpcom/threads` interface and the test interfaces, come from Mozilla's `print_header` emitter; `nsISupportsImpl.cpp`, `nsCOMPtr.cpp`, the mozglue POSIX units and `TimeStamp_posix.cpp` are compiled upstream units | The XPCOM threads layer (`nsThread`, event queues/targets, timers), component manager and registry, cycle collector, `nsDebugImpl`, xpcomglue, `NS_InitXPCOM`/`NS_InitMinimalXPCOM`, widget backend, prefs, profile service, Gecko DOM/layout/graphics | `xtask/src/xpcomcore.rs`, `xtask/src/xpcom_build.rs`, `userland/ports/xpcomcore/`, `toolchain/mozilla/gen_xpidl_header.py` | PARTIAL (object foundation and sync GUEST-VERIFIED) | `cargo xtask xpcom-core --tcg --mem 512`: 47/47, `done=true`, totals matched, no kernel fault; `cargo xtask xpcom-string`: 21/21 | Static test images, not libxul; no component creation through a component manager; the cross-thread test uses NSPR threads, not `nsThread` | 5, 6 |
| MOZ-005 | Necko | — | — | Mozilla's networking layer over NSPR/NSS sockets | — | MISSING | — | — | 5, 6 |
| MOZ-006 | Rust-based Mozilla components (style, mp4parse, etc.) | `userland/rust/patches/`, `build/ext/gecko-dev/third_party/rust/mp4parse`, `build/ext/gecko-dev/js/src/rust`, `build/ext/gecko-dev/xpcom/rust/nsstring` | Two genuine Mozilla crates now build for `x86_64-unknown-stoatos` and run in the guest: `jsrust` (through SpiderMonkey) and `nsstring` (through the XPCOM string suite), the latter with vendored `encoding_rs 0.8.35` and `bitflags 2.9.0` selected from `third_party/rust`. Genuine vendored `mp4parse 0.17.0` compiles for the native target but has not been guest-run. The style-system crates are not in this sparse checkout | Guest-link/run of a style or layout crate; the full style/XPCOM dependency graph; build-system integration | `docs/RUST_NATIVE.md`, `xtask/src/xpcomstring.rs`, `build/mozilla-native/` | PARTIAL (jsrust and nsstring GUEST-VERIFIED; mp4parse COMPILED ONLY) | `cargo xtask mozilla-native`; `cargo xtask xpcom-string --tcg --mem 512` | The Gecko workspace is sparse; no style component checkout or complete Gecko dependency graph | 5 |
| MOZ-007 | ICU / Intl | — | — | ICU data, locale, Unicode collation | — | MISSING | — | Modern Firefox requires ICU | 5 |
| MOZ-008 | Mozilla build system adaptation | `toolchain/mozilla/0001-stoatos-target.patch`, `0002-spidermonkey-configure-and-ostream.patch` | `config.sub`, mozbuild `OS`/`Kernel` enums and compiler target checks know StoatOS; `js/src/configure` completes with a StoatOS sysroot and no Linux/FreeBSD identity. The 0002 patch records the controlled `js/src/rust` workspace and the `LINK_FLAGS` that give the shell base `0x400000` and page-aligned LOAD segments. The native `libjsrust.a` is built separately and selected by `-ljsrust`; `make -C build/ext/gecko-build/js/src/shell ../../../dist/bin/js` succeeds and produces the verified ELF. A full `make` can still return 2 after linking because of unrelated `js-gdb.py`/host Cargo helper targets | Full Gecko/XPCOM build and Gecko runtime integration | `toolchain/mozilla`, `xtask/src/mozilla_native.rs` | PARTIAL | `cargo xtask mozilla-native --tcg --mem 1024`; `cargo xtask firefox-target`; 270 objects; backed by 26/26 guest checks | Native Rust std still needs unstable `-Zbuild-std`; full make helper failures remain | 6 |

## 10. Firefox compilation and desktop integration (phase 6)

| ID | Requirement | Subsystem | Current implementation | Missing behaviour | Source | Status | Test coverage | Remaining blocker | Phase |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| FF-001 | Genuine modern Firefox source cross-compiles | — | — | Everything | — | MISSING | — | Phases 2–5 | 6 |
| FF-002 | Firefox binary runs natively on the StoatOS kernel | — | — | Everything | — | MISSING | — | — | 6 |
| FF-003 | Launch from StoatGlass (desktop icon, double-click) | `.sapp` platform, launcher | Platform can install and launch native packages; no browser to launch | The actual browser package | `kernel/src/apps`, SDK | PARTIAL | `apps`, `sdk` | Depends on FF-001/002 | 6 |
| FF-004 | Multiprocess architecture (parent + content processes) | New sandbox foundation | Kernel can start restricted processes with private roots and quotas; launcher is not a Firefox parent process | A real broker protocol, per-content-process handles, process-per-site policy | `process/sandbox.rs` | PARTIAL | `ff-sandbox`, `ff-ipc` | Phase 6 integration; syscall filtering and handle rights | 6, 7 |
| FF-005 | Profile, cookies, bookmarks, downloads persist | `/home` COW FS | Files persist across reboot; Stoat Browser uses this | Firefox profile semantics, locking, SQLite I/O patterns | `fs.rs` | PARTIAL | `persistence-*` | SQLite needs `fcntl` locks, `fsync`, inode identity | 6 |
| FF-006 | HTTPS certificate validation in Firefox | `userland/ports/nss`, `docs/NSS.md` | NSS 3.28.6 performs certificate-chain, trust, validity and hostname verification and a real TLS 1.2 handshake in a controlled guest fixture. Firefox/Gecko does not yet call it | A supported production NSS release, Gecko/Necko trust integration, public CA policy, client certificates and modern TLS/HTTP coverage | `docs/NSS.md` | PARTIAL (controlled NSS fixture; Firefox missing) | `nsstls` 34 checks; `certverify` 34 checks | Phase 5/6 integration; legacy NSS release | 6 |
| FF-007 | Media playback in Firefox | — | — | Audio/video device layers | — | MISSING | — | Phase 4 | 6, 7 |

## 11. Production hardening (phase 7)

| ID | Requirement | Subsystem | Current implementation | Missing behaviour | Source | Status | Test coverage | Remaining blocker | Phase |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| SEC-001 | Content-process sandbox sufficient for untrusted web content | `process/sandbox.rs` | Path confinement, no spawn/exec, signal restriction, quotas; hostile tests | Syscall allowlist/filter, per-handle rights reduction, brokered services, namespace isolation, JIT memory policy per process | `process/sandbox.rs` | PARTIAL | `ff-sandbox` | Real Fission requires more than path confinement; documented gap | 7 |
| SEC-002 | Address-space layout randomisation | — | Fixed layout windows | ASLR for stack, heap, mmap, PIE base | — | MISSING | — | Entropy architecture exists; layout is fixed | 7 |
| SEC-003 | Crash isolation of system components | `fatal.rs`, process containment | User processes contained; kernel-hosted desktop/compositor/drivers remain fatal | Driver/compositor restart | `fatal.rs` | PARTIAL | Fault tests | Large architectural change | 7 |
| SEC-004 | Secure entropy for TLS | `random.rs` | ChaCha20 DRBG with key erasure; RDRAND when present; conservative jitter credit; `/sys/random` and `RANDOM_INFO` distinguish ready from strong. The NSS TLS fixture fails closed before NSS initialization when the kernel reports `strong=0` | A hardware/device entropy source on CPUs without RDRAND; no entropy certification; no production entropy policy | `random.rs` | PARTIAL (TLS fixture gated) | `randtest`, `ff-runner`; `nsstls` reports weak fail-closed and strong RDRAND pass | QEMU's default CPU has no RDRAND: strength is reported as weak, not hidden | 3, 7 |
| SEC-005 | Updates and security maintenance | `.sapp` platform | Transactional install/upgrade/uninstall | Signed packages, update channel, rollback policy | `kernel/src/apps/installer.rs` | PARTIAL | `apps`, `diskfull` | Firefox security updates must be deliverable | 7 |
| SEC-006 | Crash reporting / diagnostics for the browser | `log.rs`, fatal screen | Kernel log ring, dmesg, serial, fatal screen | Per-process crash dumps, symbolised stacks | `log.rs` | PARTIAL | Fault tests | — | 7 |

## Phase 1 evidence (12 November 2026)

`cargo xtask firefox-foundation --tcg --mem 1024`: **PASS, 24 host checks, 0 failures**, guest
`ff: SUMMARY pass=11 fail=0`. The guest programs are `ff-jit` (W^X, `MADV_DONTNEED`, isolated SIGSEGV),
`ff-ipc` (two processes, descriptor passing, shared memory, eventfd/epoll, backpressure, crash EOF,
reclamation), `ff-sandbox` (18 denied escape attempts, quota kill, 8-thread limit, brokered handles,
fork inheritance) and `ff-stress` (40 fork/COW cycles; 15 waves x 3 processes x 4 threads; shared
memory; 8 MiB fault cost; counters reclaimed), plus `/sys` surface and kernel-log checks.

Measured in that suite (QEMU TCG, debug kernel, 1024 MiB, not hardware): fork/COW median 448 us
(n=40), spawn median 1.52 ms (n=45), `pthread_create` median 360 us (n=4), 20 ms sleep error median
3.15 ms (n=10), UNIX socket 97.0 MiB/s (one 4 MiB run), shared-memory notify 10.2 ms (one run).
Exact numbers and their limits are in `docs/VALIDATION.md`.

Regression runs on the changed tree: lint, 531 host tests, debug and release kernels, cbuild, ctest
63/63 (debug 512 and 128; release 512 and 128), the foundation suite, smoke (94 checks), smoke02
(150), ux (135), interactions (114), apps (52), sdk (48), browser (59), nettest (7), diskfull (30),
gui-fault (47), disk-fault (151), visual (5) and the three fault injections (8 checks each). `bootlimit` measured a real cost of this phase: the Phase 1 kernel reduced the module
budget that still boots at 128 MiB from 6656 KiB to 3328 KiB (the product initramfs is about 2.5 MiB;
the 128 MiB product boot still passes). This headroom loss is a Phase 2 investigation item, not a
claim that 128 MiB support regressed.

## Phase 2 evidence (13 November 2026)

`cargo xtask firefox-runtime --mem 1024` (debug kernel, QEMU auto accelerator): **PASS, 95 guest checks (99 harness rows), 0 failures** across
`dyntest` (38), `rt-libm` (30) and `rt-posix` (27). Evidence: `build/firefox-runtime/{result.txt,guest-lines.txt,serial.log}`.
First-run failures are preserved in `build/firefox-runtime-failed-*` (three consecutive runs lost the whole libm program
to an infinite loop that was traced to `sqrt` lowering to a call to itself without `-fno-math-errno`; one run showed
a `libm-rounding-modes` check failing, which was a test-construction problem in a compound check and was split into three
isolated checks that now pass). Docs: `docs/DYNAMIC_LINKING.md`, `docs/LIBM.md`, `docs/RUNTIME_PHASE2.md`.

## Phase 2C evidence (14 November 2026)

**Compiler target — host-verified.** LLVM 22.1.8 at
`ca7933e47d3a3451d81e72ac174dcb5aa28b59d1` is patched by
`toolchain/llvm/0001-stoatos-target.patch`. `clang --target=x86_64-unknown-stoatos
-dumpmachine` returns `x86_64-unknown-stoatos`; predefined macros are
`__StoatOS__=1`, `__ELF__=1`, `__unix__=1`, with no `__linux__`/`__FreeBSD__`.
C and C++ objects are ELF64 x86-64; the C++ object carries `.eh_frame` and
`.gcc_except_table`; `ld.lld` links a StoatOS object against the sysroot.
`cargo xtask firefox-target` passes 13/13 target checks.

**Rust — PARTIAL.** `userland/rust/x86_64-unknown-stoatos.json` reports
`target_os="stoatos"`, `target_family="unix"` and builds `core` for the native
spec. The working guest-verified `std` still uses the Linux-ABI PAL; no native
`sys/pal/stoatos` exists. Mozilla's probe therefore passes `--disable-rust` and
sets the Rust triple to `x86_64-unknown-stoatos` only as an interim identity.

**Mozilla configure — CONFIGURED.** With the patched clang, StoatOS sysroot and
local Mozilla patch set, modern SpiderMonkey (2025-07-08 probe) completes
`js/src/configure`; `config.status` is produced and the RecursiveMake backend
runs. Fixes include `config.sub`, mozbuild `OS`/`Kernel` enums, the compiler's
`__StoatOS__` check, zlib/pkg-config discovery, compiler runtime libraries and
the StoatOS C++ header set.

**SpiderMonkey objects — COMPILED ONLY.** With a prebuilt `libjsrust.a` from
the interim StoatOS Rust std (10.1 MB), the corrected header export and the new
`SA_SIGINFO`/`ucontext_t` signal ABI, the build compiles 93 real `js/src`
objects with the patched StoatOS clang (`llvm-readelf`: ELF64 x86-64
relocatable), including the WASM signal-handler backend. It then stops in
`mozglue/misc/decimal/moz-decimal-utils.h`, which uses `std::ostringstream` and
`std::setprecision`; StoatOS libc++ has `_LIBCPP_HAS_LOCALIZATION=0`, so those
types are undefined. No `js` shell was linked and no Mozilla code has run in the
guest. This row is **not** a SpiderMonkey port.

**Runtime/API work required by real compilation.** Added `grp.h`, `pwd.h`,
`utime.h`, wide-character strings and ASCII conversions, `swprintf`, `tzset`,
`pthread_getattr_np`/`pthread_attr_getstack`, and `chmod`/`chown`/`symlink`
entry points that report `ENOSYS` instead of pretending success. `pthread_cond_t`
was padded to pointer alignment for embedded C++ condition variables. Phase 2E
then enabled `_LIBCPP_HAS_LOCALIZATION=1` with a real classic C locale and
out-of-line locale/stream facets; Mozilla's diagnostic ostream paths now use the
same libc++ implementation as every other StoatOS C++ program.

**Verification run during this phase:** `cargo xtask firefox-target` 13/13;
`cargo xtask lint` clean; `cargo xtask test` pass; `cargo xtask cbuild` builds
`libc.a`, `libcxx.a` and the C/C++/DLL programs; Mozilla configure completes;
`make -C build/ext/gecko-build/js/src` compiles target objects. (Phase 2E below
supersedes the guest-execution and localization limits of this section.)

## Phase 2E evidence (14 November 2026)

**Real SpiderMonkey execution — GUEST-VERIFIED.** The genuine Mozilla shell at
`build/ext/gecko-build/dist/bin/js` is a 23 MB stripped static x86-64 ELF image
linked at `0x400000`; 270 target objects were compiled (93 under `js/src`).
`cargo xtask js --release --mem 1024 --data-mib 128` builds a dedicated 66 MiB
test image (the base 128 MiB initramfs is unchanged), boots two sequential shell
processes, and reports **22/22 checks, 0 failures, two exit-0 launches**. Both
launches run with `--baseline-eager --ion-eager`; the shell creates its JIT
runtime and executes a hot loop, but the shell exposes no per-function
optimization-status probe, so this is evidence of JIT-enabled execution rather
than a claim that every function was inspected after code generation. The
WebAssembly check is a real module instantiation and exported-function call
returning 42, not a compile-only claim. Evidence: `build/js-shell/serial.log`,
`build/js-shell/result.txt`, `build/js-final2.log`. First failures preserved:
the shell initially failed to open the script (`EINVAL`) because libc's
multiple-pushback `ungetc` dropped `/` and `*` during the BOM probe, and then
failed parsing because the same pushback defect removed the comment opener;
both defects were fixed in `userland/libc/src/stdio.c` rather than patched in
Mozilla. Earlier failed runs are retained under `build/js-run*.log`.

**libc++ streams and locale — GUEST-VERIFIED.** `_LIBCPP_HAS_LOCALIZATION=1`,
`std::ostringstream`/`istringstream`, `setprecision`, numeric facets, locale
`classic()` and the C-locale runtime are exercised by seven guest stream checks
in `cargo xtask firefox-runtime` (136 checks total).

**Signals — GUEST-VERIFIED.** CR2 is captured at the page-fault trap boundary
and stored per task, including across deferred/blocked delivery; `SA_SIGINFO`
handlers receive the real fault address, distinct threads receive distinct
addresses, nested delivery preserves them, and `sigaltstack`/`SA_ONSTACK`
delivers on a validated alternate stack. `cargo xtask ctest` passes 63 checks on
both boots, including unhandled-fault containment and invalid-context rejection.

## Phase 2F evidence and Gecko boundary (14 November 2026)

Phase 2F did not rebuild Mozilla. It reran the existing genuine shell and the rest of the
supported matrix through the normal target directory, after fixing a validation-harness
defect: `build_kernel` ran Cargo with an explicit `CARGO_TARGET_DIR` but packed the kernel
from `target/`. That stale kernel explains the earlier Terminal log discrepancy; with the
correct selector, `smoke` passes the Tab-completion assertion at release 128/512 and debug
256/512. The full matrix is recorded in `docs/VALIDATION.md`: 63/63 C checks on debug and
release at 128 and 512 MiB, 136 runtime checks, 24 foundation checks, 19 target checks,
26 SpiderMonkey checks, 28/28 NSPR checks, and the desktop/browser/network/fault suites.
The debug `legacy-desktop` smoke image still does not boot at 128 MiB; release 128 does.

The ctest initramfs is now 3247 KiB debug (81 KiB margin) and 3022 KiB release. The
runtime-only C++/SQLite/dynamic executables are no longer packed into the C-gate image;
`firefox-runtime` still runs them. `nettest` now packs only its guest program (2513 KiB).
The 66 MiB SpiderMonkey test image and the 23 MB shell remain separate from the product
image.

**JIT and WebAssembly remain GUEST-VERIFIED.** Both launches force Baseline and Ion eager
compilation and create the JIT runtime; the shell does not expose per-function optimization
status, so this is JIT-enabled execution, not a claim that a particular function was
inspected after Ion compilation. The WebAssembly checks instantiate real modules, call an
exported function returning 42, read and write a `WebAssembly.Memory`, and catch a real
`unreachable` trap. No Gecko, NSS, Necko or Firefox binary exists yet.

### Dependency boundary for the first genuine Gecko-rendered page

The pinned source is Mozilla `5836a062726f715fda621338a17b51aff30d0a8c` (2025-07-08). The
current sparse checkout contains `js/src`, `js/public`, `mfbt`, `xpcom`, `intl`, `modules`,
`memory`, `mozglue` and build/config files. It does **not** contain `toolkit`, `gfx`,
`widget`, `netwerk`, `security/nss`, the browser application or the in-tree font/ICU
data. Extending the checkout is the first mechanical step; it is not evidence that those
trees compile or run.

| Dependency | Current StoatOS state | Boundary to the first rendered page |
| --- | --- | --- |
| Native Rust PAL/`std` | PARTIAL: working `std` selects the Linux-ABI shim; native identity spec exists | Implement the native `std` PAL, then build Mozilla's Rust components without `--disable-rust` |
| XPCOM/Gecko platform | PARTIAL: the genuine XPCOM object foundation (`nsISupports`, `NS_TableDrivenQI`, `nsCOMPtr`, `RefPtr`, inherited and thread-safe refcounting) and the string layer are guest-verified; the XPCOM threads layer, component manager and Gecko platform are absent | Add `toolkit`, `gfx`, `widget`, `netwerk`, `security/nss` and the in-tree font/ICU data to the sparse checkout; add StoatOS platform adapters and configure rules |
| NSPR | GUEST-VERIFIED standalone (4.35, 64 unit checks plus 18 integrated) | Link the Mozilla tree against this NSPR and exercise its IPC/poll paths from XPCOM |
| NSS/freebl and certificate trust | PARTIAL | Authentic NSS 3.28.6 softoken/PKCS#11, SQLite certificate store, X.509 validation and a controlled TLS 1.2 fixture run in the guest; a maintained NSS release, public trust-store policy and Gecko integration remain missing |
| Necko and IPv6/HTTP2 | MISSING; StoatOS has IPv4 TCP/UDP/DNS only | Bring up Necko after NSS; local `file:`/`data:` first-page tests do not require it |
| Widget/compositor | StoatGlass is a StoatOS compositor, not an `nsIWidget` backend | Start with Mozilla's headless widget/offscreen surface; then implement a StoatGlass `nsIWidget`, shared surfaces, input, focus and clipboard |
| Fonts/ICU | PARTIAL: real FreeType 2.7.1 + HarfBuzz 1.4.1 in a native demo and a feature-gated real Notes build; the product Notes and other Rust apps keep the bitmap `stoat-gfx` fallback; ICU still MISSING | Add bidi/line layout and ICU data, ship a text service for product apps, then one real text page; a first page can still use a CSS rectangle with no text to isolate layout/paint |
| IPC/sandbox | PARTIAL: process classes, quotas, handle passing; no syscall filter or broker | Add Gecko's broker/child protocols and Fission policy after a single-process render works |
| Profiles/SQLite | PARTIAL: SQLite runtime guest-tested; libc now gives `stat`/`fstat`/`dup` a stable path-derived inode identity, and NSS's certificate DB works | Add persistent rename-hard inode semantics, `mremap`, richer POSIX limits/locking and profile locking |

### Concrete sequence to the first page

1. **Make the toolchain and Rust PAL unconditional.** Build the native `std` PAL and Mozilla
   Rust crates for `x86_64-unknown-stoatos`; keep the current prebuilt `libjsrust.a` only for
   the SpiderMonkey probe. This is the hard prerequisite for Gecko, which cannot use
   `--disable-rust`.
2. **Extend the checkout and configure a headless Gecko.** Add `toolkit`, `gfx`, `widget`,
   `netwerk`, `security/nss`, `intl/icu` and the font directories to the sparse checkout
   (the `xpcom` tree is already present), then port the StoatOS branches in Mozilla's
   configure/platform files. Select
   the in-tree **headless widget** and an offscreen software surface before writing a
   StoatGlass widget.
3. **Prove XPCOM and layout in one process.** Build `xpcshell`/a minimal embedding binary
   first, then a headless Firefox-like binary. Load a local HTML document containing only a
   colored CSS rectangle and capture the offscreen surface. This avoids NSS, Necko and
   fonts while proving parse, style, layout, paint and pixel readback.
4. **Add the StoatOS platform surface.** Replace the headless sink with StoatGlass shared
   memory, window creation, keyboard/mouse events and resize/damage. Verify a second frame
   and real input, not just a static screenshot.
5. **Add the text stack.** FreeType and HarfBuzz are now present for native apps; add
   bidi/line layout and ICU, then a real text page with shaping,
   bidi and fallback. Only then claim Gecko can render ordinary web text.
6. **Add NSS and Necko.** Build NSS, trust storage and PKCS#11, then Necko's socket/poll
   integration. HTTPS and modern web navigation remain blocked until this step.
7. **Add profile, IPC and sandbox.** Stable file identity/SQLite locking, Gecko's parent and
   content process protocols, and a syscall-filter/handle-rights model. Fission/content
   isolation is not claimed before this step.

Until step 3 succeeds, there is no Gecko-rendered page and therefore no Firefox port. The
SpiderMonkey shell is a real engine milestone, not a browser.

## Current summary (honest)

* Phase 1 foundations: substantially implemented and guest-verified in the new
  `cargo xtask firefox-foundation` suite (processes, threads, W^X/JIT memory,
  IPC, sandbox denial, quota containment, reclamation, timings). Kernel-level
  gaps remain: SMP, IOAPIC/LAPIC timer, blocking syscalls outside the filesystem
  worker, VMA cap, mremap.
* Phase 2C removed the compiler and Mozilla platform-identification blockers:
  `x86_64-unknown-stoatos` is a real clang target, Rust has a native identity
  spec, Mozilla configure completes, and real SpiderMonkey objects compile.
* Phase 2E links and runs the genuine SpiderMonkey shell: 270 objects, a static
  23 MB ELF, 26/26 guest checks over two launches, real WebAssembly execution
  and forced Baseline/Ion JIT flags. The native Rust PAL, full Gecko embedding,
  per-function JIT introspection and the browser remain open.
* Phase 3: IPv4 TCP/UDP/DNS work; NSS softoken, certificate validation and a
  controlled TLS fixture now run, but Gecko/Necko integration is absent and
  StoatWeb's TLS is not a substitute.
* Phase 4: no font shaping, no audio, no video, no GPU. Gecko cannot render text
  without a shaping stack.
* Phases 5–7: NSPR and a genuine, guest-verified SpiderMonkey shell exist;
  Gecko is not started and Firefox does not exist. The port is still **not
  ready**.

**Firefox readiness: not ready, and this document does not claim otherwise.**
The kernel now has the multiprocess, memory, IPC and confinement foundations a
browser needs; the user-space compatibility layer and Mozilla build are the
dominant remaining work.

## Phase 3A boundary (14 November 2026)

Phase 3A did **not** start a Gecko or Rust compiler build. The host C: volume
had 6.67 GiB free, below the space required for a full Gecko object tree, and
`cargo xtask prune` retained the recent validation evidence. The supported
`--build-caches` path removed 5.66 GiB of disposable Rust incremental caches,
raising free space to 11.94 GiB; no persistent image, Mozilla/LLVM source,
validation run or user file was removed. This is still not enough for a full
Gecko build.

A storage-independent native-target probe was run against the pinned Rust
1.99.1 source. With `os=stoatos`, Rust selects the generic Unix PAL rather than
the Linux PAL. Upstream `libc` 0.2.189 then fails with `unresolved import
unistd`; a local StoatOS type table based on `userland/libc/include` moved the
failure into `std` itself, which still expects Linux-shaped `stat` fields,
socket constants and platform modules (375 diagnostics). That is a real
`std`/`libc` fork boundary, not a target-JSON defect. The probe files were
removed; the logs are retained in `build/phase3a*`.

At that point no XPCOM, Gecko HTML/CSS/layout/paint or StoatGlass rendering
was attempted or claimed; Phase 41 later built only the XPCOM string layer. The
genuine SpiderMonkey 26/26 result and all prior Phase 2F evidence remain the
latest executed baseline. The next safe action is
to provide roughly 30 GiB or more of free build space and implement a pinned,
maintained StoatOS `libc`/`std` patch series before configuring Gecko.

## Update rules for later sessions

1. Change a row only with evidence: name the suite or test that ran, and add
   the result to `docs/VALIDATION.md`.
2. Never upgrade `PARTIAL` to `GUEST-VERIFIED` because a syscall exists or a
   program compiled.
3. Record new blockers in the row that discovered them, not in a chat log.
4. When a phase adds new required behaviour, add a row; do not renumber
   existing IDs.
5. The project is complete only when every mandatory row in phases 1–7 is
   `GUEST-VERIFIED` and the Firefox acceptance criteria in
   `docs/FIREFOX_PORT.md` hold on real hardware.

## Phase 3B update (14 November 2026)

The native Rust blocker recorded in POSIX-005 is resolved for the documented
acceptance surface. `x86_64-unknown-stoatos-native.json` now runs a genuine
`os=stoatos` `std` built from reviewed patches to Rust 1.99.1 and `libc`
0.2.189. `cargo xtask rust-native --tcg --mem 1024` guest-verifies arguments,
environment, allocation, stdio, four threads and synchronization, TLS, clocks,
C ABI layout, filesystem and persistence, C and C++ FFI, TCP send/receive and a
closed-port connect error, process spawn, and runtime stress. The interim Linux-ABI path remains and its 136-check regression
passes. Mozilla's genuine vendored `mp4parse 0.17.0` also compiles as a library
for the native target (`COMPILED ONLY`; not yet guest-run).

This does **not** mean the Mozilla Rust dependency graph is ready. The native
target still relies on `RUSTC_BOOTSTRAP=1`/`-Zbuild-std`, has no native
unwinding across FFI, and lacks IPv6, termios, process-shared pthread objects
and arbitrary ioctl support. The next Gecko prerequisite is to build the pinned
Mozilla `jsrust`/style dependency graph with this target and replace the
freestanding `--disable-rust` SpiderMonkey link. A full Gecko checkout still
does not fit in the available host space.
## Phase 3C update (15 November 2026)

The interim Linux-ABI Mozilla Rust dependency has been removed from the
verified SpiderMonkey link. `cargo xtask mozilla-native --tcg --mem 1024`
builds the genuine `js/src/rust` workspace with Rust 1.99.1 and
`target_os=stoatos`, records the native archive hash, regenerates the Mozilla
backend from the repaired patch set, relinks the shell with
`-Wl,--image-base=0x400000` and page-aligned LOAD segments, and guest-verifies
26/26 JavaScript/WebAssembly checks over two launches. At that point this was not a Gecko or XPCOM milestone: `xpcom/` is present, but the JS-only build has no XPCOM target
and `XPCOMInit.cpp` depends on `ipc/chromium`, chrome, docshell and
`js/xpconnect/loader`; `servo/components/style` is not checked out. See
`docs/VALIDATION.md` Phase 3C for the exact gate and its unexecuted regressions.

## Phase 41 XPCOM string layer (23 November 2026)

`cargo xtask xpcom-string --tcg --mem 512` builds the first genuine XPCOM
component for `x86_64-unknown-stoatos` from Gecko `5836a062` and executes it in
the guest: **21/21 checks, 0 failures, `done=true`, totals matched, no kernel
fault**.

What is compiled, all from the pinned Mozilla tree:

- `xpcom/string` exactly as its `UNIFIED_SOURCES` lists it, including
  `RustStringAPI.cpp` (the C++ side of the Rust string bridge): `nsTSubstring`,
  `nsString`, `nsAutoString`, `nsDependentString`, `nsLiteralString`,
  `nsTextFormatter`, `nsReadableUtils`, `nsASCIIMask`, the tuple and comparator
  units.
- `xpcom/ds/nsTArray.cpp` and `xpcom/base/nsCRTGlue.cpp`.
- The mfbt unit (`Assertions.cpp`), the six double-conversion formatting units,
  the three `mozalloc` units, and `mozglue/misc/Printf.cpp` that the layer
  references. `fmt` is not part of this closure.
- The real Rust `nsstring` crate with vendored `encoding_rs` and `bitflags`,
  built with the native `target_os=stoatos` std. The guest conversion checks
  call `nsstring_fallible_append_utf8_impl` and its Latin-1 counterpart through
  `NS_ConvertUTF8toUTF16` and `NS_ConvertASCIItoUTF16`.
- `ErrorList.h` is generated by Mozilla's `xpcom/base/ErrorList.py`, and
  `nsISupports.h`, `nsrootidl.h`, `nsIInputStream.h` and `nsIOutputStream.h` by
  `print_header` in `xpcom/idl-parser/xpidl/header.py` through
  `toolchain/mozilla/gen_xpidl_header.py`.

The guest checks exercise `nsTSubstring` storage, `AppendInt`, UTF-8→UTF-16 for
BMP and astral text (surrogate pairs), UTF-16→UTF-8 round trips, U+FFFD
replacement for invalid and truncated sequences, `AppendUTF16toUTF8`,
`nsTextFormatter` string/integer/double/`%S`/width formatting, zero-padding,
copy-on-write isolation, `ReplaceLiteral`, `CompressWhitespace`,
`nsDependentCString::Find`/`RFind`, the case-insensitive comparator, and
`nsTArray` storage/sort/remove.

`nsTextFormatter` consumes a leading `0` as part of the width, so `%04x` is
space-padded; the test asserts that and the zero-padded `%+04x` form. This is
Mozilla's behaviour, not a test adjustment.

At the time of Phase 41 this was **not** XPCOM: there was no component manager,
registry, `nsISupports` refcounting/cycle collector, XPCOM threads layer,
xpcomglue, or Gecko runtime. Phase 42 adds the object foundation above.
`NS_ABORT_OOM` is supplied by `userland/ports/xpcomstring/oom_abort.cpp` with the
contract `nsDebug.h` itself uses for standalone builds (`MOZ_CRASH`), because
`nsDebugImpl.cpp` links the whole application runtime. The image is a dedicated
test image, not the 128 MiB product boot.


## Phase 42 XPCOM object foundation (23 November 2026)

`cargo xtask xpcom-core --tcg --mem 512` compiles Mozilla's object foundation
from Gecko `5836a062` and executes it in the guest: **43/43 checks, 0 failures,
`done=true`, totals matched, no kernel fault**.

New upstream units: `xpcom/base/nsISupportsImpl.cpp` (the real
`NS_TableDrivenQI`), `xpcom/base/nsCOMPtr.cpp`, and the headers
`nsISupportsImpl.h`, `nsISupportsUtils.h`, `nsCOMPtr.h` and `nsID.h`, linked
with the Phase 41 `xpcom/string` closure and Rust `nsstring` bridge. XPIDL
headers for every `xpcom/threads` interface (15 files, required by
`nsThreadUtils.h`) and for the test-only `nsIStoatProbe`/`nsIStoatProbeChild`
interfaces are generated by Mozilla's `print_header`; the test classes use
`NS_DECL_ISUPPORTS`, `NS_IMPL_ISUPPORTS`, `NS_DECL_ISUPPORTS_INHERITED` and
`NS_IMPL_ISUPPORTS_INHERITED`.

Guest-verified behaviour: XPIDL IID constants; the zero-based refcount
contract; balanced `AddRef`/`Release`; destruction exactly on the last release;
`nsCOMPtr` scope/forget/swap and null-QI; `RefPtr` raw/copy/forget ownership;
table-driven QI for both interfaces, pointer adjustment to the second base,
canonical `nsISupports`, `NS_ERROR_NO_INTERFACE` with a cleared out-parameter,
QI back from the adjusted pointer, `CallQueryInterface` success/failure;
interface methods including `nsString` and UTF-8 astral round trips; inherited
refcounting; a real NSPR worker whose final `Release` destroys an
`NS_DECL_THREADSAFE_ISUPPORTS` object on that worker; and four NSPR threads
performing 4 000 AddRef/Release pairs without leaking or corrupting the atomic
count.

Platform correction: the StoatOS patch in `mfbt/DbgMacro.h` used to hide every
stream-based `mozilla::DebugValue` because libc++ lacked iostreams. Phase 23 has
since provided them, and `nsCOMPtr.h` needs `DebugValue` to compile. The branch
is removed in `toolchain/mozilla/0002-spidermonkey-configure-and-ostream.patch`;
`MOZ_DBG` remains expression-only on StoatOS, so nothing new is linked.

Not built or claimed: `nsID.cpp` (`Parse`/`ToString`, which needs NSS and the
main-thread runtime), `nsThread`/event targets/timers, the component manager
and registry, cycle collector, `nsDebugImpl`, xpcomglue, and
`NS_InitXPCOM`/`NS_InitMinimalXPCOM`. Gecko 142 has no `NS_InitXPCOM2`; the
minimal entry needs `nsThreadManager`, `nsTimerImpl`, the component manager,
the cycle collector, shared thread pools and telemetry, so it remains a later
milestone.


## Phase 45 Gecko synchronization layer (24 November 2026)

`cargo xtask xpcom-core --tcg --mem 512` is **47/47**, with four new guest
checks over upstream `mozilla::Mutex` and `mozilla::CondVar`: two-thread mutual
exclusion (4 000 increments), `TryLock` failure/success, condition wake with a
predicate recheck, and a timed wait returning `CVStatus::Timeout`. The new
compiled units are `mozglue/misc/Mutex_posix.cpp`,
`mozglue/misc/ConditionVariable_posix.cpp` and
`mozglue/misc/TimeStamp_posix.cpp`. The harness defines
`HAVE_CLOCK_MONOTONIC=1` and exports Mozilla's
`tools/profiler/public/ProfilerThreadSleep.h` (the disabled-profiler no-op
included by `CondVar.h`); no Mozilla source is patched for this.

This does not add `nsThread`, event queues/targets, timers, the component
manager, Gecko DOM/layout/graphics or media. The pinned checkout is sparse and
contains only `moz.build` files for `dom/`, `layout/`, `gfx/` and `browser/`;
the configured objdir is `MOZ_BUILD_APP=js`. The custom Stoat Browser remains
the only runnable browser, with only a bounded JavaScript DOM shim and no media, so YouTube remains
unsupported. See `FIREFOX_PORT.md` Phase 45 for the full boundary.
