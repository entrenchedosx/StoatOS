# POSIX and C compatibility table

Source compatibility and binary compatibility are different goals. StoatOS 0.7 targets
**source** compatibility for portable C programs that use a modest subset of C11 and POSIX:
they are recompiled against `userland/libc` and run as native StoatOS processes. **Linux binary
compatibility is not a goal of this release and does not exist**: a Linux executable uses other
system call numbers and conventions, a dynamic loader and glibc, and cannot run unchanged.
A working native C program says nothing about Linux binaries.

Statuses: **WORKING** (implemented and exercised by a test that ran in the guest),
**PARTIAL** (works within the stated limits), **UNVERIFIED** (written but not exercised),
**NOT IMPLEMENTED**. "Guest test" names the program of `cargo xtask ctest` that covers it
(`userland/programs/<name>.c`). Nothing here claims ISO C or POSIX conformance.

## C library

| Area | Status | Notes |
| --- | --- | --- |
| `printf` family (`d i u o x X c s p n %`, flags, width, precision, `hh h l ll z j t L`) | WORKING | guest test `fmt` compares exact output |
| `printf` floating point (`f F e E g G`) | PARTIAL | computed in `long double`: right to about 15 significant digits and normally 17, not guaranteed correctly rounded; no `%a`; precision above 400 is cut |
| `scanf` family (`d i u o x c s [ f e g n p %`, `*`, width, `hh h l ll z j t L`) | PARTIAL | `fmt` covers the common conversions; `%a` and positional arguments are absent |
| `stdio` streams (`fopen fclose fread fwrite fgets fputs fgetc fputc ungetc fseek ftell rewind fflush setvbuf freopen fdopen getline getdelim flockfile getc_unlocked`) | WORKING | `fileio` (including `fdopen` on a pipe, `freopen`, a 16-byte user buffer and unbuffered input); one buffer per stream; thread-safe (per-stream recursive lock, see the threads rows below); stdout is line buffered on the console and fully buffered on a file or pipe; stderr is unbuffered |
| `tmpfile`, `tmpnam`, `fmemopen`, `open_memstream`, `popen`, `ungetwc` and wide-character I/O | NOT IMPLEMENTED | |
| `malloc calloc realloc free aligned_alloc posix_memalign` | WORKING | `heap`: patterns, coalescing, mapped blocks, arena release, alignment to 4096; thread-safe (one lock); the allocator caps one request at about 16 MiB and uses at most 48 arenas, while the kernel's anonymous arena is now 96 TiB and demand-paged |
| `strtol` family, `atoi` family, `abs`, `div`, `qsort` (heapsort, not stable), `bsearch`, `rand` (a 64-bit LCG, one shared sequence) and `rand_r`, `getenv setenv unsetenv putenv` | WORKING | `fmt`, `misc`, `pthreads` (`rand_r`) |
| `strtod strtof atof` | PARTIAL | decimal and `inf`/`nan` only (no hexadecimal floats); `long double` arithmetic, so not guaranteed correctly rounded for every input |
| `string.h`, `strings.h` | WORKING | `misc`; no locale (`strcoll` is `strcmp`) |
| `ctype.h` | WORKING | "C" locale, ASCII |
| `time.h` (`time clock_gettime gmtime mktime timegm strftime asctime ctime nanosleep`) | WORKING | `misc`; **no time zones**, local time is UTC; `strftime` has the common conversions only; `clock()` returns elapsed time since its first call, not CPU time; `strptime` is absent |
| `setjmp.h` | WORKING | `misc`; no signal mask |
| `assert.h`, `errno.h` (thread-local `errno`), `limits.h`, `inttypes.h`, `locale.h` ("C" only) | WORKING | `misc` |
| `math.h`, `<fenv.h>` | WORKING (double, float); `long double` NOT IMPLEMENTED | musl 1.2.5 libm (docs/LIBM.md): all C99 double and float functions, `<fenv.h>` over MXCSR, errors through FP exceptions not errno; guest check `rt-libm` (30 checks). The `long double` variants are declared (so C++ headers compile) but not defined: a program calling one fails to link. |
| `signal.h` | WORKING (subset) | `signal()`, `sigaction()`, `sigprocmask()`, `raise()`, `kill()`, `sigemptyset/sigfillset/sigaddset/sigdelset/sigismember`; process-wide handlers and mask, handler return through a kernel trampoline, `SIGSEGV` repair, `SIGCHLD`, blocked signals, `SIG_IGN`. Guest test `sigtest`. `SA_SIGINFO` delivers `siginfo_t` with the real fault address and a writable `ucontext_t`; `sigaltstack`/`SA_ONSTACK` deliver on a validated per-thread alternate stack, including nested handlers. No queued signals, `SIGSTOP`/`SIGCONT` job control, `sigsetjmp`/`siglongjmp` or `alarm`; `SIGPIPE` is generated on `EPIPE` unless `MSG_NOSIGNAL` is set |
| `wchar.h` | PARTIAL | types and constants only (`wchar_t`, `wint_t`, `mbstate_t`) so libc++ headers compile; no wide functions |
| `wctype.h`, `uchar.h`, `regex.h`, `iconv.h`, `langinfo.h`, `complex.h`, `fenv.h`, `threads.h` | NOT IMPLEMENTED | |
| `getopt` | WORKING | `misc`; no `getopt_long` |

## POSIX interfaces

| Area | Status | Notes |
| --- | --- | --- |
| `open creat close read write lseek dup dup2 pipe` | WORKING | `fileio`, `fdtest`, `badptr` and the runner; descriptors are path based (see ABI.md) |
| `fcntl` (`F_DUPFD F_GETFD F_SETFD F_GETFL F_SETFL`) | PARTIAL | `O_APPEND` and `O_NONBLOCK` can change; `FD_CLOEXEC` is stored and acted on by `execve` (ABI 1.10); no record locks |
| `stat fstat lstat` | PARTIAL | type and size are real; `st_mode` permission bits are synthesised; owners and the three times are zero; `lstat` equals `stat` |
| `mkdir rmdir unlink rename remove truncate access getcwd chdir` | WORKING | `fileio`, `fdtest`; the `/home` and `/tmp` write policy applies (`EACCES` elsewhere); `access(W_OK)` reflects only the file system's read-only flag |
| `opendir readdir rewinddir closedir` | WORKING | `fileio`; `.` and `..` are not listed, entries are in name order, `d_type` is `DT_REG` or `DT_DIR`, `d_ino` is zero |
| `chmod chown umask utime link symlink readlink fchmod` | NOT IMPLEMENTED | `umask` returns 022 and changes nothing; `truncate` by path works |
| `ftruncate` | PARTIAL | resizes a shared-memory object (`shm_open` descriptor); a regular file descriptor is refused with `EINVAL`. Shrinking a mapped object is refused with `EBUSY` |
| `msync`, `fsync`, `fdatasync`, `sync` | PARTIAL | `msync(MS_SYNC)` writes dirty pages of a shared regular-file mapping through the VFS and flushes the filesystem; `fsync` does the same for every dirty cached page of one regular file, and `fdatasync` aliases it. `MS_ASYNC`/`MS_INVALIDATE` are accepted but currently synchronous. `sync` flushes the whole filesystem; `persist` verifies data after a hard stop. No crash-consistency claim. `cachetest` |
| `waitpid(pid > 0, &status, 0)` | WORKING | `crash`, `exitcode`, runner. The status is `exit_code << 8`; a hardware fault with no handler reports 128 + CPU exception vector, a default-fatal signal reports 128 + signal (`SIGKILL` 137, `SIGTERM` 143), as an ordinary exit code |
| `waitpid(-1)`, `wait`, `WNOHANG` | WORKING | `WAIT4` (ABI 1.13) matches any child; `WNOHANG` returns 0; `ff-ipc` reaps a signalled child with `waitpid(-1, WNOHANG)`. `wait()` is `waitpid(-1, status, 0)` |
| process groups, sessions, `WUNTRACED`/`WCONTINUED`, job control | NOT IMPLEMENTED | no `setpgid`, no stopped state |
| `fork` | WORKING | COW child of a single-threaded leader; parent and child return distinct values, private memory is isolated, descriptor offsets are shared, and the child's status is reaped by `waitpid`. No fork from a multithreaded process (`EAGAIN`). `forktest`; the standard `fork`+`execve`+`waitpid` sequence is `exectest` and `orphantest` |
| `execve`, `execv`, `execl`, `execle` | WORKING | ABI 1.10: the image is replaced in place, keeping PID, descriptors (minus `FD_CLOEXEC`), working directory, signal mask and window; argv, environment and an optional working directory come from a `stoat_spawn_spec`. An empty argv is accepted (`argc = 0`); an optional descriptor map is refused with `EINVAL`; `EAGAIN` for a process with more than one live thread. Transactional: a failed call returns the right errno and leaves the old image, memory and descriptors intact. `exectest` covers pipe/eventfd/timerfd/socket inheritance, CLOEXEC, malformed ELF images, raw `EFAULT`/`EINVAL`/`E2BIG`, and repeated exec reclamation |
| `execvp`, `execvpe`, `execlp` | WORKING | POSIX `PATH` search for a name without `/` (default `/bin:/home/stoat/bin`), with `ENOEXEC`/`EACCES`/`ENOENT` precedence; `execvpe` uses the supplied environment. No shebang interpreter and no `fexecve` |
| `system`, `popen` | NOT IMPLEMENTED | return `ENOSYS`; there is no shell binary. Use `fork` + `execve` + `waitpid`, or the native `execrun` launcher |
| `posix_spawn` (+ `adddup2`, `addclose` file actions) | WORKING | runner exercises `stoat_spawnv`, which it wraps; `posix_spawn` itself is PARTIAL (not called in a guest test) |
| `getpid`, `sleep`, `usleep`, `isatty`, `sysconf` | WORKING | `sysconf` knows only a few names; there is no `getppid`, `getuid` or similar (no users) |
| `select` | WORKING | implemented over `poll` in `src/select.c`: read/write/except readiness, a descriptor count, `nfds`/`timeval` validation, `EINTR`, a bare timeout that behaves as a sleep, `POLLHUP`/`POLLERR` marked in every set that watched the descriptor and `EBADF` for a descriptor that names no open file. Guest test `selecttest`. Limits: no `pselect`; epoll and shared-memory descriptors are not selectable (the kernel reports `POLLNVAL` for them, as `poll` does); the two 1024-entry arrays are on the caller's stack (~12 KiB) |
| `pselect`, `alarm` | NOT IMPLEMENTED | no signal-mask-aware wait and no timer signal to deliver |
| `poll` | WORKING | one readiness rule for every descriptor: sockets (IPv4 and AF_UNIX, EOF and `POLLNVAL`), pipes (`POLLIN`/`POLLHUP`/`POLLERR`), console input and output, regular files, directories, event counters and timers. A timeout returns zero ready descriptors after about the requested time (it used to report `ETIMEDOUT` and never expire). Guest tests `unixsockettest`, `iowait` |
| `epoll_create1`, `epoll_ctl`, `epoll_wait` | WORKING | ABI 1.11: level-triggered by default, `EPOLLET` reports only changes, `EPOLLONESHOT` disables after one report; `POLLERR`/`POLLHUP` always reported; a closed descriptor is dropped silently. A set belongs to the process that created it (`EPERM` elsewhere), 128 registrations per set, 64 records per wait. An armed `timerfd` wakes a sleeping wait for a rescan without consuming the caller's timeout. Guest tests `iowait`, `timerfdtest` |
| `eventfd` | WORKING | ABI 1.11: counter and `EFD_SEMAPHORE` modes, `EFD_NONBLOCK`, `EFD_CLOEXEC`, overflow refused with `EAGAIN`; readable and writable through `read`/`write`/`poll`/`epoll`. Guest test `iowait` |
| `timerfd_create`, `timerfd_settime`, `timerfd_gettime` | WORKING | ABI 1.18: monotonic clock only, `TFD_NONBLOCK`, `TFD_CLOEXEC`, relative or absolute (`TFD_TIMER_ABSTIME`) one-shot and periodic timers, accumulating 8-byte expiration reads, blocking read, `POLLIN` readiness. A timer expiry wakes a sleeping `poll`/`epoll_wait` for a rescan without being reported as the caller's timeout. `CLOCK_REALTIME` and `TFD_TIMER_CANCEL_ON_SET` are refused. Guest test `timerfdtest` |
| signals (`signal`, `sigaction`, `sigprocmask`, `raise`, `kill`) | WORKING (subset) | see the `signal.h` row and [ABI.md](ABI.md#abi-16-signals-and-shared-memory); process-wide dispositions and mask, alternate signal stacks, no queued signals or job control. A blocked syscall that is interrupted reports `EINTR` and is not silently restarted (`SA_RESTART` is accepted but has no effect). `SIGPIPE` is generated by writes and sends whose reader is gone |
| `pthread_create join detach exit self equal`, `pthread_attr_*` (detach state, stack size) | WORKING | guest test `pthreads`, `pthread_exit` (runner checks `pthread-exit-main`, `pthread-exit-status`, `pthread-crash-contained`): results of 8 threads, 62 live threads then `EAGAIN`, 81 detached threads through 62 slots, a 410 KB recursion on a 512 KiB stack; at most 64 threads per process, 64 KiB stacks unless asked otherwise, one CPU. The process ends when its last thread ends (status 0, atexit and stdio flush run) |
| `pthread_mutex_*` (normal, recursive, error-checking, `timedlock`), `pthread_cond_*` (`timedwait`, monotonic or realtime clock), `pthread_once`, `pthread_key_*`, `pthread_rwlock_*`, `pthread_barrier_*`, `pthread_spin_*`, `sem_*` | WORKING | `pthreads`: 12,000 contended increments exact (and an unlocked control loses 9,000), bounded queue of 800 items, broadcast and single signals, once under a race, destructors at thread exit, reader/writer exclusion, barrier phases, timed waits; no priority protocols, no robust mutexes, no process-shared objects (`ENOTSUP`), no `rwlock` timed variants, no named semaphores |
| `pthread_cancel`, `pthread_kill`, `pthread_sigmask`, `pthread_atfork`, scheduling attributes, `pthread_setname_np`, `<threads.h>` | NOT IMPLEMENTED | `pthread_cancel` returns `ENOSYS`; `pthread_setcancelstate/type` accept and record values that nothing acts on. Process-wide signals exist (see the `signal.h` row), but there is no per-thread signal mask or `pthread_kill` |
| thread safety of the C library | WORKING | `malloc`/`free`/`realloc`, every stdio stream (`flockfile`, `getc_unlocked`...), `exit`/`atexit`, the environment, `rand`, `rand_r`, `gmtime`/`localtime`/`asctime`/`ctime`, `strtok`, `strerror` (thread-local results; `pthreads` checks `gmtime`, `strtok` and `strerror` across preemption, the other two share `gmtime`'s mechanism but are not separately tested): `pthreads` ran 4 threads through 10,000 allocations with the heap's live count back to its start, 1,120 lines from 4 threads into one stream (flockfile groups intact) and 900 lines from 3 writer threads through a full 4 KiB pipe to a reader thread. `getopt`, `setlocale`, `signal` are not thread-safe |
| `sched_yield`, `sysconf(_SC_NPROCESSORS_ONLN)` | WORKING | `pthreads`; the answer is always 1 |
| `mmap` / `munmap` / `mprotect` / `msync` (`sys/mman.h`) | PARTIAL | a 128 TiB user layout with a 96 TiB arena (ABI 1.5): lazy zero-filled anonymous mappings, `MAP_SHARED|MAP_ANONYMOUS`, `MAP_FIXED` (overlap is `ENOMEM`, never replacement), `PROT_NONE`/read-only/W^X, generated code, partial `munmap` with VMA splitting and merging. ABI 1.7 adds coherent `MAP_SHARED` regular-file mappings backed by a 64 MiB page cache: cross-process shared writes, `read`/`write` coherence, descriptor-close lifetime, EOF zero-fill, `msync`/`fsync`, and `EBUSY` for truncate/rename/unlink while mapped. Private file snapshots are 64 MiB and never write back. ABI 1.17 adds `mremap` for private mappings: in-place grow/shrink, `MREMAP_MAYMOVE` moves that preserve frames and copy-on-write bits, `MREMAP_FIXED` only into free space, and shared mappings refused. `madvise` and `MAP_FIXED` private file mappings remain unimplemented. Guest tests `vmtest`, `mmaptest`, `mremaptest`, `cachetest`, `badptr` |
| C++ (`userland/cxx`, upstream libc++, `*.cpp` in `userland/programs`) | PARTIAL | see [BROWSER_PORT.md](BROWSER_PORT.md): static constructors/destructors, containers, strings, smart pointers, `std::function`, `optional`, `variant`, atomics, `std::mutex`, exceptions/RTTI/unwinding, localized iostream/`sstream`/`iomanip` over the C locale; no `<filesystem>` or `<random>` device, no non-C locales |
| `shm_open`, `shm_unlink`, `ftruncate`, `MAP_SHARED` | WORKING | named kernel objects: 16 objects, 32 MiB each, 63-character names; lazy frames, descriptor and mapping references, unlink lifetime, cross-process visibility, `EBUSY` on shrinking a mapped object; a named object keeps its name after its creator exits until it is unlinked (TIG-SEC-058), and a restricted process may only reach names created under its own sandbox root. Guest tests `shmtest`, `shmiso`; no `/dev/shm` filesystem path, `shm_open` mode bits are ignored (there are no users), no process-shared mutex/condvar |
| `socketpair`, `AF_UNIX` stream sockets | WORKING | `socketpair` writes two connected descriptors; pathname `bind`/`connect`/`listen`/`accept` works, with blocking and nonblocking send/recv, EOF on close/shutdown, poll/epoll readiness and `EPIPE`/`SIGPIPE` for a send whose peer has gone. 64 KiB receive buffers; 64 endpoint slots recycled with generation-tagged ids. No abstract names, `SOCK_DGRAM` or credentials. `unixsockettest`, `fdpass`, `iowait` |
| `sendmsg`, `recvmsg`, `SCM_RIGHTS` | WORKING | ABI 1.10: up to 8 iovecs and 64 KiB per message, up to 32 descriptors per message (64 unread per endpoint). The receiver gets a reference to the same open-file description, so offsets and flags are shared; descriptors arrive with the first byte of their message, or immediately for a byte-less message. `MSG_CTRUNC` when the control buffer or the receiving table is full (excess descriptors are closed); `SOL_SOCKET`/`SCM_RIGHTS` only, everything else `EOPNOTSUPP`. Closing a socket with unread descriptors releases them. Guest test `fdpass` |
| `ioctl`, terminals (`termios`) | NOT IMPLEMENTED | (sockets: see NETWORKING.md) |
| environment passing and `argv` | WORKING | `args` and the runner: up to 256 arguments, 128 variables, 32 KiB |
| standard input on the console | PARTIAL | `readline` + runner: a read blocks until another process delivers input with `SEND_INPUT`; it never reports end of file, and there is no line discipline or echo |
| redirection and pipes between processes | WORKING | runner and the Terminal: 20,000 bytes through a 4 KiB pipe between two processes; a 50,000-byte file as standard input; standard output to a file |

## Processes and the Terminal

| Capability | Status | Notes |
| --- | --- | --- |
| Launch a program by path with arguments, wait, report the exit status | WORKING | Stoat Terminal (`terminal: ran N program(s): exit status ...` in the smoke02 scenario) |
| Working directory per process, inherited by children | WORKING | `fileio`, `args` |
| `|`, `<`, `>`, `>>` in the Terminal | WORKING | pipelines of external programs, plus a builtin as the first stage; no `&&`, `;`, `$VAR`, globbing, job control or scripting |
| `fork`, COW process creation, `execve`, `waitpid` of the child | WORKING | `forktest`, `exectest`, `orphantest`; single-threaded fork/exec only, no job control or shell language |
| job control, a shell language, shebang scripts | NOT IMPLEMENTED | not claimed |

## Linux binary compatibility

NOT IMPLEMENTED, and not a goal of this release. See the roadmap in
[ROADMAP.md](ROADMAP.md): a Linux system-call translation layer would be a separate project with its own
test suite (glibc/musl startup, `clone`, `futex`, `mmap`, signals).

## Phase 2 additions (13 November 2026, ABI 1.14)

| Interface | Status | Evidence / limits |
| --- | --- | --- |
| `dlopen`, `dlsym`, `dlclose`, `dlerror` | WORKING in dynamically linked executables, within the limits of docs/DYNAMIC_LINKING.md | `dyntest`: search path `/lib`, `/usr/lib` only; refcounts; constructors/destructors; 12 rejection cases. In a static executable `dlopen` fails with a message. `RTLD_NEXT`, TLS and IFUNC symbols are refused; `RTLD_LOCAL` behaves as `RTLD_GLOBAL`. |
| `fcntl(F_GETLK/F_SETLK/F_SETLKW)` | WORKING (advisory) | `rt-posix`: conflicts between forked processes, shared readers, range split, release on close and on exit, blocking wait (blocking = libc retry loop, 2-10 ms granularity). Locks are path-keyed (no inode identity) and tied to the acquiring open file description, like open-file-description locks, not to "any close in the process". |
| `flock` | WORKING (advisory) | `rt-posix`: owned by the description, inherited across `fork`, `LOCK_NB`, `LOCK_UN`, conversion. |
| `mkstemp`, `mkdtemp` | WORKING | `rt-posix`: unique, `O_EXCL`, bad template `EINVAL`. File modes are not applied (single implicit user). |
| `pread`, `pwrite` | PARTIAL | `rt-posix`: correct results and offset restored, but **not atomic** with other users of the same descriptor (no positional-I/O syscall). |
| `rename` over an existing file | WORKING | `rt-posix`: target replaced, old name gone. |
| File-backed `mmap`/`msync`/`fsync` vs `read`/`write` across processes | WORKING | `rt-posix`; truncation of a mapped file and rename/unlink of a mapped path are still refused with `EBUSY` (MEM-005). |
| `ftruncate` on regular files, `statvfs`, `fchmod`, `realpath`, `readlink`, `utimes`, `pipe2`, `dup3` | NOT IMPLEMENTED | `ftruncate` still applies to shared-memory descriptors only; use `truncate(path)`. |
| `-fno-math-errno` | build flag | All C and C++ code is now built without `math-errno`; `sqrt(-1)` yields NaN and raises `FE_INVALID` instead of setting `errno`. |
