# Mozilla NSPR on TigerOS

> **Related claims — keep these separate.** This page owns NSPR 4.35. NSS is
> [NSS.md](NSS.md); the broader Mozilla record and matrix are
> [FIREFOX_PORT.md](FIREFOX_PORT.md) and [FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md).
> NSPR running is not a browser; the Tiger Browser is [BROWSER.md](BROWSER.md), and
> the Chromium port is [BROWSER_PORT.md](BROWSER_PORT.md). The canonical claim
> index is [docs/README.md](README.md#browser-and-mozilla-which-document-answers-what).

This document covers **NSPR (Netscape Portable Runtime) 4.35** as a TigerOS
userspace port: where the source comes from, exactly what was changed to make it
build for this platform, which of its APIs have been exercised by a program
running inside the QEMU guest, and what is still missing.

It is deliberately specific about the difference between *source that compiles*,
*code that links for TigerOS*, and *Mozilla code that executes on TigerOS*.
Only the last one is evidence of a platform port.

## 1. Provenance

| Field | Value |
| --- | --- |
| Component | Mozilla NSPR (Netscape Portable Runtime) |
| Version | 4.35 |
| Upstream archive | `https://archive.mozilla.org/pub/nspr/releases/v4.35/src/nspr-4.35.tar.gz` |
| Archive SHA-256 (checked on every build) | `7ea3297ea5969b5d25a5dd8d47f2443cda88e9ee746301f6e1e1426f8a6abc8f` |
| Licence | Mozilla Public License 2.0 (`build/ext/nspr-4.35/nspr/LICENSE`) |
| Extracted tree | `build/ext/nspr-4.35/nspr/` (pristine, never edited) |
| Staged build tree | `build/ext/nspr-4.35/tiger-src/` (patched copy, regenerated on revision change) |
| Port files | `userland/ports/nspr/` (`_tiger.h`, `_tiger.cfg`, `nsprtest.c`, `nsprmoz.c`) |
| Build driver | `xtask/src/nspr.rs` |
| Gate | `cargo xtask nspr --tcg --mem 512` |

The tarball is downloaded once, its SHA-256 verified before extraction, and the
verified tree copied to a separate staging directory. Mozilla's sources are
never edited in place: the pristine tree stays available for comparison, and the
staging tree records which patch revision it holds (`.tiger-patch-revision`).
Changing a patch bumps `PATCH_REVISION`, which discards and re-stages the copy.

`libnspr4.a` is built from **71 translation units** — the module list NSPR
4.35's own `pr/src/*/Makefile.in`, `pr/src/md/unix/objs.mk` and `lib/*/Makefile.in`
select for a pthread Unix port, not a hand-picked API subset. The archive is
about 517 KiB.

## 2. Platform adaptation

NSPR already has a generic Unix implementation plus a pthread thread model; the
TigerOS work is a platform layer and four platform-dispatch edits, not a
reimplementation.

### 2.1 `pr/include/md/_tiger.h` (TigerOS platform header)

Declares what TigerOS actually provides and selects NSPR's generic Unix +
pthreads code paths:

* `_PR_SI_SYSNAME "TIGEROS"`, `_PR_SI_ARCHITECTURE "x86-64"`, `PR_LINKER_ARCH "tiger"`.
* `_MD_DEFAULT_STACK_SIZE 65536`, `_MD_MMAP_FLAGS MAP_PRIVATE`.
* `_PR_HAVE_LARGE_OFF_T`, `_PR_STAT_HAS_ST_ATIM` (the libc `struct stat` carries
  `st_atim`/`st_mtim`/`st_ctim`), `_PR_HAVE_O_APPEND`, `HAVE_FCNTL_FILE_LOCKING`,
  `HAVE_SOCKLEN_T`.
* `_PR_POLL_AVAILABLE` and `_PR_USE_POLL`: `poll()` is the readiness primitive.
  A `select()` wrapper now exists in the libc (over `poll`), but this port still
  keeps NSPR on the poll path, which is the scalable one.
* `_PR_HAVE_CLOCK_MONOTONIC`: the kernel provides `clock_gettime(CLOCK_MONOTONIC)`.
* `_PR_HAVE_INET_NTOP`: IPv4 `inet_ntop`/`inet_pton` live in the libc.
* `HAVE_DLL`/`USE_DLFCN` are **undefined**: there is no `dlopen` path for NSPR's
  linking module here, so `PR_LoadLibrary` reports the documented "not
  implemented" error instead of pretending to load a library.
* `_PR_HAVE_ATOMIC_OPS` with `__sync_*` builtins: the kernel preempts, so these
  are real `lock`-prefixed operations rather than single-CPU assumptions.
* `_PR_PTHREADS` includes NSPR's own `_nspr_pthread.h` data structures (the ones
  its AIX and HP-UX pthread ports use).

### 2.2 `pr/include/md/_tiger.cfg` (processor/OS data model)

LP64 little-endian x86-64 byte/bit/alignment constants, the TigerOS counterpart
of `_linux.cfg`. It does **not** define `__linux__`: TigerOS is its own platform.
`PR_AF_INET6` is defined for source compatibility because NSPR's headers use it,
but the TigerOS socket layer is IPv4-only and no IPv6 address can be created.

### 2.3 Source dispatch patches

| File | Change | Why |
| --- | --- | --- |
| `pr/include/md/prosdep.h` | `#elif defined(TIGER) #include "md/_tiger.h"` before the Linux branch | select the platform header |
| `pr/include/md/_pth.h` | add `TIGER` to the invalid-handle check, the `sigtimedwait` list and the `sched_yield` list | the pthread implementation needs these branches |
| `pr/include/md/_pth.h` | a `TIGER` priority branch with `PT_PRIO_MIN/MAX 0` | TigerOS runs one scheduling policy at one priority; the Linux branch would call `sched_get_priority_min` |
| `pr/src/pthreads/ptio.c` | add `TIGER` to the `fd_set` argument-type platform list and to the `O_NONBLOCK` branch | `ptio.c` chooses these before NSPR's platform header is visible; `select()` itself is not used because `_PR_USE_POLL` is in effect |
| `pr/src/md/unix/uxrng.c` | a `TIGER` branch whose noise source is the real ABI 1.12 `getrandom` syscall | no `/dev/urandom` assumption and no clock-only fallback |

No NSPR algorithm, API signature or data structure was changed.

### 2.4 Build-identification headers

NSPR's makefiles generate `_pl_bld.h` and `_pr_bld.h` in the object directory.
The manual cross-build emits the same small headers (build date, number,
version) so the version modules compile without a make step. The public
`pr/include/prcpucfg.h` is the staged `_tiger.cfg`, exactly as NSPR's configure
step would copy the selected `md/*.cfg`.

## 3. How it is built

```
cargo xtask nspr --tcg --mem 512
```

1. `nspr.rs` fetches and SHA-256-verifies the release tarball, extracts it and
   stages a patched copy.
2. Every module in NSPR's own Unix/pthreads source list is compiled with the
   repository's freestanding Clang target, `-isystem userland/libc/include`,
   and the defines `XP_UNIX TIGER _PR_PTHREADS _NSPR_BUILD_ _PR_POLL_AVAILABLE
   _PR_USE_POLL HAVE_SOCKLEN_T`.
3. `llvm-ar` produces `build/c/ports/nspr/libnspr4.a`.
4. `userland/ports/nspr/nsprtest.c` and `nsprmoz.c` are compiled and linked
   against that archive with a 384 KiB stack bound.
5. A 512 MiB validation image is built with both executables and a
   `/usr/share/tiger/nspr-mozilla.conf` fixture; `c-nsprtest` runs at boot.
6. The harness starts two host fixtures — an HTTP server on `127.0.0.1:8080` and
   a UDP echo server on `127.0.0.1:8091` — and boots QEMU with
   `-netdev user,id=net0` and the legacy virtio-net device. The guest reaches
   both through its own TCP/IP stack as `10.0.2.2`.
7. The run is judged from the guest's own `nspr:` / `nsprmoz:` lines in the
   serial log, plus the host server's request count.

Nothing in the build depends on a host NSPR installation. The host is not used
to run the code; it supplies the network fixtures the guest talks to.

## 4. Execution evidence

`cargo xtask nspr --tcg --mem 512` boots the guest and requires:

* `nspr: SUMMARY pass=N fail=0` — the unit test;
* `nsprmoz: SUMMARY pass=N fail=0` — the integrated application, started by
  `c-nsprtest` through `fork` + `execve` + `waitpid`;
* at least one request reaching the host HTTP server;
* no kernel exception or panic.

Evidence is written to `build/nspr/serial.log` and `build/nspr/result.txt`.
See `docs/VALIDATION.md` for the recorded counts of the current run.

### 4.1 What the unit test exercises

| Area | Calls |
| --- | --- |
| Runtime | `PR_Init`, `PR_Initialized`, `PR_GetVersion`, `PR_GetSystemInfo` (sysname, architecture), `PR_GetPageSize`, `PR_GetNumberOfProcessors` |
| Time | `PR_Now`, `PR_IntervalNow`, `PR_MillisecondsToInterval`, `PR_IntervalToMilliseconds`, `PR_Sleep` |
| Timers | `PR_Poll` with no descriptors and a real timeout, `PR_CreateAlarm`, `PR_SetAlarm`, callback-driven cancellation, `PR_DestroyAlarm` |
| Threads | `PR_CreateThread` (4 concurrent + 40 in reuse rounds), `PR_JoinThread`, `PR_NewThreadPrivateIndex`, `PR_SetThreadPrivate`, `PR_GetThreadPrivate` |
| Synchronisation | `PR_NewLock`, `PR_Lock`, `PR_Unlock`, `PR_NewCondVar`, `PR_WaitCondVar` (signal and timeout), `PR_NotifyCondVar` |
| Files | `PR_Open`, `PR_Write`, `PR_Read`, `PR_Seek`, `PR_Close`, `PR_GetFileInfo`, `PR_Delete` |
| Pipes and readiness | `PR_CreatePipe`, `PR_Write`/`PR_Read`, `PR_Poll` on a readable descriptor, `PR_Seek` rejected on a pipe |
| Errors | `PR_GetError`, `PRErrorCode` mapping for a missing file and a bad seek |
| Memory | `PR_Malloc`/`PR_Free` (200 round trips) |
| TCP | `PR_NewTCPSocket`, `PR_Connect` to the host, `PR_Send`, `PR_Recv`, `PR_Close`; `PR_SockOpt_Nonblocking`, nonblocking `PR_Connect` → `PR_POLL_WRITE` → `PR_ConnectContinue` → `PR_Poll` → `PR_Recv`; refused connection to a closed port; `PR_Bind`, `PR_Listen`, `PR_GetSockName`, listener `PR_Poll`, nonblocking `PR_Accept` with an empty backlog |
| UDP | `PR_NewUDPSocket`, `PR_SendTo`, `PR_RecvFrom`, peer address check |
| DNS | `PR_GetHostByName`, `PR_EnumerateHostEnt` |
| Limits | descriptor exhaustion and recovery, thread exhaustion and recovery |

### 4.2 The integrated application

`userland/ports/nspr/nsprmoz.c` is a single executable that uses several NSPR
subsystems together, the way a browser runtime does at start-up:

1. `PR_Init` and thread-private storage;
2. reads `/usr/share/tiger/nspr-mozilla.conf` with `PR_Open`/`PR_Read`/`PR_GetFileInfo`;
3. starts a worker with `PR_CreateThread`; the worker writes its own file with
   `PR_Write` and publishes the byte count under a lock;
4. waits for it with `PR_WaitCondVar` and a five-second timeout;
5. connects to the configured TCP server with `PR_Connect`, sends an HTTP
   request, receives and validates the response;
6. joins the worker, writes a report with `PR_Open`/`PR_Write`, seeks and reads
   it back, and exits with `PR_ProcessExit`.

The unit test launches it as a separate process through the kernel's real
`fork`/`execve`/`waitpid` path and reports its exit status. The kernel's own log
shows `process: exit … c-nsprmoz status=0`.

## 5. Capability matrix

Statuses follow `docs/FIREFOX_REQUIREMENTS.md`: `GUEST-VERIFIED` means a program
running in the QEMU guest produced the result; `PARTIAL` means a real
implementation with stated limits; `UNSUPPORTED` means NSPR reports a documented
error; `UNVERIFIED` means the code is built but no test covers it.

| NSPR area | API family | Status | Notes |
| --- | --- | --- | --- |
| Runtime init | `PR_Init`, `PR_Initialized`, `PR_GetVersion`, `PR_GetSystemInfo` | GUEST-VERIFIED | sysname `TIGEROS`, architecture `x86-64` |
| Threads | `PR_CreateThread`, `PR_JoinThread`, thread-private index | GUEST-VERIFIED | 64 live threads per process is the kernel limit; NSPR reports it |
| Synchronisation | locks, condition variables, `PR_WaitCondVar` timeouts | GUEST-VERIFIED | ETIMEDOUT is mapped to success by NSPR itself (documented upstream behaviour) |
| Atomics | `PR_AtomicIncrement`/`Decrement`/`Add`/`Set` | GUEST-VERIFIED | exercised by the timer callback and counters |
| Monotonic time | `PR_IntervalNow`, `PR_Now`, `PR_Sleep` | GUEST-VERIFIED | `CLOCK_MONOTONIC` |
| Timers | `PR_CreateAlarm`/`PR_SetAlarm`/`PR_DestroyAlarm` | GUEST-VERIFIED | NSPR's periodic alarm API is the only timer API in 4.35's headers; modern timeout behaviour is `PR_Poll`/`PR_WaitCondVar` intervals, both verified |
| File descriptors | `PR_Open`/`PR_Read`/`PR_Write`/`PR_Seek`/`PR_Close` | GUEST-VERIFIED | 128 descriptors per process |
| Filesystem metadata | `PR_GetFileInfo`, `PR_Delete` | GUEST-VERIFIED | `_PR_STAT_HAS_ST_ATIM` |
| Directories | `PR_OpenDir`/`PR_ReadDir`/`PR_CloseDir` | UNVERIFIED | built, not exercised |
| TCP client | `PR_Connect`/`PR_Send`/`PR_Recv` | GUEST-VERIFIED | through the kernel's virtio-net + TCP stack |
| TCP server | `PR_Bind`/`PR_Listen`/`PR_GetSockName`/`PR_Accept` | PARTIAL | bind/listen/sockname verified; an empty backlog reports `PR_WOULD_BLOCK_ERROR`. The listener-readiness defect is fixed and real host-to-guest accepts are verified by `cargo xtask listentest` (14/14), but NSPR's own fixture still has no inbound host path, so blocking `PR_Accept` is not exercised here; see §5.2 |
| Nonblocking connect | `PR_SockOpt_Nonblocking`, `PR_Poll`, `PR_ConnectContinue` | GUEST-VERIFIED | |
| UDP | `PR_NewUDPSocket`/`PR_SendTo`/`PR_RecvFrom` | GUEST-VERIFIED | round trip through a host echo server |
| DNS | `PR_GetHostByName`/`PR_EnumerateHostEnt` | GUEST-VERIFIED | IPv4 A records only |
| Polling | `PR_Poll` on pipes, sockets, listeners, timeouts | GUEST-VERIFIED | `poll()` underneath |
| Error reporting | `PR_GetError`, `PR_SetError`, NSPR error table | GUEST-VERIFIED | errno → NSPR code mapping |
| Memory | `PR_Malloc`/`PR_Calloc`/`PR_Realloc`/`PR_Free` | PARTIAL | malloc/free exercised; calloc/realloc built but untested |
| Shared memory | `PR_ShmAlloc`/`PR_ShmMap`/`PR_Shmdt` | UNSUPPORTED | TigerOS has no SysV shared-memory segment API; NSPR's `uxshm.c` is compiled in its unsupported form |
| Dynamic loading | `PR_LoadLibrary`/`PR_FindSymbol` | UNSUPPORTED | no `dlopen` path for NSPR; reports the documented error |
| IPv6 | `PR_AF_INET6` addresses | UNSUPPORTED | the kernel socket layer is IPv4-only |
| Process creation | `PR_CreateProcess`/`PR_WaitProcess` | UNVERIFIED | `uxproces.c` is compiled; the guest uses `fork`/`execve` directly |
| Anonymous pipes | `PR_CreatePipe` | GUEST-VERIFIED | |
| Layered I/O | `PR_PushIOLayer` and friends | UNVERIFIED | compiled, not exercised |
| Thread pools | `PR_CreateThreadPool` | UNVERIFIED | compiled, not exercised |
| Logging/tracing | `PR_LOG`, `PR_LogPrint` | UNVERIFIED | compiled |
| Randomness | `PR_GetRandomNoise` | UNVERIFIED | `uxrng.c` uses `getrandom`; not exercised by a test |

### 5.1 What "works" does not mean

* NSPR running does **not** imply NSS, XPCOM, Gecko or Firefox compatibility.
* NSPR's TCP sockets are plain TCP. No TLS, certificate validation or trust
  store is involved; HTTPS belongs to NSS.
* The unit test's timeout checks assert the observable contract (the wait
  returns after the requested interval). NSPR maps `ETIMEDOUT` to `PR_SUCCESS`
  in `PR_WaitCondVar`, by its own design.
* `PR_Accept` on a listener with no inbound connection is verified to time out
  with `PR_IO_TIMEOUT_ERROR`; accepting a real connection needs a host-forwarded
  port, which this fixture does not configure. The kernel itself implements
  `listen`/`accept` (ABI 1.2) and the application platform exercises them.

## 5.2 TigerOS interfaces this port needed

Running genuine NSPR exposed two gaps that were real kernel/libc defects, not
NSPR quirks. Both are now implemented and guest-verified.

1. **`GETSOCKOPT` (ABI 1.19, call 127) with `SO_ERROR`.** NSPR finishes a
   nonblocking connect by polling for writability and then reading
   `getsockopt(SO_ERROR)`. The libc reported `ENOPROTOOPT` and the kernel had no
   such call, so NSPR mapped it to `PR_NOT_IMPLEMENTED_ERROR` and treated every
   completed connect as a failure. The call now reports and clears the socket's
   pending error; every other option reports `EOPNOTSUPP`. See `docs/ABI.md`.
2. **`sendto` on an unbound UDP socket.** POSIX assigns an ephemeral local port
   on the first datagram. The kernel only bound a UDP socket through `bind` or
   `connect`, so `PR_SendTo` on a fresh `PR_NewUDPSocket` returned
   `PR_NOT_CONNECTED_ERROR`. `net::udp_send` now binds the smoltcp socket
   implicitly, which is what the API always promised.

One remaining platform limit is recorded rather than worked around:

* **`PR_SYNC` / `O_SYNC`.** TigerOS's `open` refuses `O_SYNC` (durability is
  `fsync`/`msync`), so NSPR's `PR_SYNC` flag fails as documented. NSPR's other
  open flags map directly.

Phase 31 fixed the listener-readiness defect this section used to record:
`net::ready` no longer reports an idle listener readable, a listener queues up
to four completed connections, and `cargo xtask listentest` drives real inbound
connections through QEMU's forwarded port. NSPR's blocking `PR_Accept` uses that
same path but its own suite still does not establish an inbound connection.

## 6. Failure paths and safety

The NSPR gate deliberately drives resource limits and network failure:

| Case | Expected observable behaviour |
| --- | --- |
| Descriptor exhaustion | `PR_Open` returns `NULL` with an NSPR error code; after closing, opening works again |
| Thread exhaustion | `PR_CreateThread` returns `NULL` with an error after the kernel's 64-thread limit; all created threads join; a new thread works afterwards |
| Connection refused | `PR_Connect` fails with `PR_CONNECT_REFUSED_ERROR`, `PR_CONNECT_RESET_ERROR` or `PR_IO_TIMEOUT_ERROR`, never success |
| Missing file | `PR_Open` fails with `PR_FILE_NOT_FOUND_ERROR` |
| Seek on a pipe | `PR_Seek` fails with a non-zero error |
| Accept with no peer | nonblocking `PR_Accept` fails with `PR_WOULD_BLOCK_ERROR` |
| Timer cancellation | the callback returns `PR_FALSE`; no further notifications arrive |
| Process exit | `PR_ProcessExit` ends the process with status 0; the kernel reaps it |

All of this runs in unprivileged Ring 3. NSPR gets no kernel privilege and no
new capability: its sockets, files and threads go through the same syscalls as
any other application, and the Phase 26/27 sandbox rules (path confinement,
shared-memory naming, `AF_UNIX` path rules) are unchanged.

## 7. Next Mozilla dependency

NSS 3.28.6 is present in the Firefox 52.9esr tree under
`build/ext/firefox-52.9esr/security/nss`, and XPCOM's sources are under
`xpcom/`. Neither was ported in this phase: NSPR is the dependency both need
first, and it is now real. The concrete gaps are recorded in
`docs/FIREFOX_REQUIREMENTS.md` (MOZ-002 and MOZ-004) rather than papered over
with stubs.

For NSS the shortest honest path is: add a `coreconf` TigerOS target, build
`lib/freebl` (portable MPI plus the x86-64 assembly paths), then `lib/nss` and
the softoken PKCS#11 module, and only then a certificate/trust test. NSS also
needs a trust store, hostname verification policy and secure randomness with a
real entropy story; no HTTPS claim is made from NSPR sockets alone.
