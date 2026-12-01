# Building and running C programs on StoatOS

StoatOS 0.7 runs ordinary statically linked C programs natively, on the StoatOS
kernel, as Ring 3 processes. They use the descriptor, process and memory calls of
[ABI 1.1](ABI.md) through a small C library in `userland/libc`. Nothing runs on Linux
and nothing is emulated: the C programs are ELF64 files executed by StoatOS's own
loader, and their output is what the guest prints.

What this is not: a complete C library, a POSIX system or a way to run Linux
binaries. The exact limits are in [POSIX_COMPATIBILITY.md](POSIX_COMPATIBILITY.md).

## Host requirements

* Rust (as for the rest of the repository) and QEMU with OVMF.
* LLVM: `clang`, `ld.lld` and `llvm-ar`. Tested with LLVM 22.1.8 on Windows 11. The
  tools are found through `STOATOS_CLANG`, `STOATOS_LLD` and `STOATOS_LLVM_AR`, then `PATH`,
  then `C:\Program Files\LLVM\bin` and the usual Unix locations. No GNU toolchain, `make`
  or host C library is used. A host without LLVM still builds and boots StoatOS; the C
  programs are then simply left out of the image.
* `curl` and `tar` only for ported third-party software (below).

## Commands

```powershell
cargo xtask cbuild    # libc + every program in userland/programs -> build/c/bin/*.elf
cargo xtask cports    # fetch, verify and build ported software (zlib) -> build/c/bin/
cargo xtask ctest     # boot QEMU twice and run all of it inside the guest
cargo xtask run       # the desktop image carries the C demo programs
```

`cargo xtask ctest` accepts the usual `--mem MiB`, `--tcg` and `--release`.

## C++ (0.9)

`*.cpp` files in `userland/programs` are built as C++20 with `-ffreestanding -fno-exceptions -fno-rtti` and linked
against `libcxx.a`, which `cbuild` compiles from the upstream LLVM libc++ sources (19 files, LLVM 22.1.8, the same
commit as the installed clang). Fetch them once, then build as usual:

```powershell
cargo xtask fetch-libcxx   # shallow sparse checkout (libcxx/include, src, vendor, libcxxabi/include) into build/ext, 49 MiB
cargo xtask cbuild
```

Without the checkout, `.cpp` programs are skipped with a message and everything else builds. Because the build is
freestanding, `main` must be declared `extern "C" int main(...)`. The program runtime (`userland/cxx/cxxrt.cpp`) provides
`__cxa_atexit`/`__cxa_finalize`, thread-safe static guards and pure-virtual traps; start-up runs `.init_array` before
`main` and `exit` runs destructors. Limits: no exceptions, no RTTI (`dynamic_cast`, `typeid`), no iostream, locales,
wide characters or `<filesystem>`, and libc++ hardening aborts on a violated precondition. The guest test is `cxxrt`
(see [BROWSER_PORT.md](BROWSER_PORT.md)).

Every image contains the demo programs `c-hello`, `c-args`, `c-cat`, `c-wc`, `c-upper`,
`c-gen`, `c-count`, `c-exitcode` and `c-crash` in `/bin`. In Stoat Terminal:

```text
c-hello
c-args one two
c-gen 9000 | c-count
echo hello | c-upper > /tmp/shout.txt
c-wc < /etc/motd
c-crash null            # exit status 142 (crashed: page fault); the desktop is unaffected
```

The Terminal resolves a name as a path, then `name`, `name.elf`, `/bin/name.elf` and
`/bin/c-name.elf`, waits up to 10 seconds, shows the program's standard output, and
reports its exit status. `|` connects programs through kernel pipes, `<` and `>` redirect
standard input and output, and a Terminal builtin may be the first stage of a pipeline.
Standard error stays on the console (the system log). `run path.elf` starts a program
without waiting for it. The isolated desktop (the default) supports all of this; the
kernel-hosted `--legacy` desktop reports that external programs need the isolated desktop.

## The compile and link recipe

`xtask/src/cbuild.rs` is the single definition. The command lines it runs are:

```text
clang --target=x86_64-unknown-none-elf -ffreestanding -nostdlibinc -fno-stack-protector \
      -fno-pic -fno-pie -mno-red-zone -mcmodel=small -ftls-model=local-exec \
      -fno-asynchronous-unwind-tables -ffunction-sections -fdata-sections -O2 \
      -isystem userland/libc/include -c prog.c -o prog.o

ld.lld -T userland/linker.ld -z max-page-size=4096 -z separate-code -z norelro \
       --no-dynamic-linker --build-id=none --gc-sections -static -s \
       -z stack-size=65536 -o prog.elf build/c/crt0.o prog.o build/c/libc.a
```

Why each choice:

| Choice | Reason |
| --- | --- |
| freestanding, `-nostdlibinc` | the host's headers and libraries must never leak in; only `userland/libc/include` and the compiler's own freestanding headers are used |
| `-mno-red-zone`, SSE2 only | the contract of the target: the context switch saves x87/MMX/XMM, not AVX (see ABI.md) |
| `-fno-pic -mcmodel=small`, `userland/linker.ld` | the loader accepts static `ET_EXEC` images in `0x400000..0x40000000` with page-aligned segments and no relocations |
| `-ftls-model=local-exec` | the loader maps a static TLS block per thread, so `errno` is a true thread-local without a runtime |
| `-z stack-size=N` | becomes `PT_GNU_STACK`, which the loader reads as the main stack size (16-512 KiB, default 64 KiB). A program may ask for more with a `// stoat-stack: <KiB>` comment, which `cbuild` passes on |
| `--gc-sections -s` | smaller images; the loader reads no symbols |

`cbuild` also verifies each linked ELF against the loader's rules (alignment, W^X,
address range, no dynamic sections) so a bad link fails on the host with a reason.

## What happens at run time

1. The loader maps the segments, a 64 KiB stack (or the `PT_GNU_STACK` size) and a TLS
   block, and builds the System V initial stack: `argc`, `argv`, `envp`, auxv.
2. `crt0.S` (`_start`) passes the stack pointer to `__stoat_start`, which sets `environ` and
   calls `exit(main(argc, argv, envp))`.
3. `exit` runs `atexit` handlers, flushes stdio and issues `EXIT` with the low 8 bits.
4. Descriptors 0, 1, 2 are the console unless the parent redirected them. Console output goes
   to the system log, one line per record (`user: pid=7 tid=7 c-hello: ...`).
5. `malloc` obtains page ranges from `ALLOC` and returns them with `FREE`.

## Threads

`#include <pthread.h>` works with no extra flags (there is no `-pthread` and no separate library): the thread layer is
part of `libc.a` and is linked only into programs that use it. It is built on the kernel's own `THREAD_CREATE`,
`THREAD_EXIT`, `THREAD_JOIN` and futex calls (ABI 1.0, see [ABI.md](ABI.md)); `<semaphore.h>` and `<sched.h>` come with it.

```c
#include <pthread.h>
static void *work(void *arg) { return arg; }
int main(void) {
    pthread_t t; void *result;
    pthread_create(&t, NULL, work, (void *)42);
    pthread_join(t, &result);                    /* result == (void *)42 */
}
```

What a program has to know:

| Topic | Behaviour |
| --- | --- |
| Number of threads | at most 16 per process, the main thread included; a 17th `pthread_create` fails with `EAGAIN`. Over a boot, any number of threads can be created: the slot of a thread is reused after it is joined (or, for a detached thread, at the next `pthread_create`) |
| Stack | 64 KiB from the kernel, no guard page (an overflow runs into an unmapped gap and ends the process with a page fault). `pthread_attr_setstacksize` up to 4 MiB is honoured by allocating the stack from the heap; it is committed immediately. `pthread_attr_setstack` and guard sizes do not exist |
| CPU | one: threads interleave on a timer tick and never run in parallel (`sysconf(_SC_NPROCESSORS_ONLN)` is 1). A lock holder can be preempted anywhere, so waiters sleep on futexes instead of spinning |
| Thread-local data | `errno`, `__thread` variables (static TLS, 16 KiB per thread minus the library's 2 KiB for keys) and `pthread_key_*` (128 keys, 4 destructor rounds) |
| Lifetime | the process ends when its **last** thread ends, with status 0, after `atexit` handlers and a stdio flush, even if that is the main thread leaving by `pthread_exit` first. `exit()` from any thread ends all of them at once. A fault in any thread ends the process (status 128 + vector) |
| Cancellation, signals | not available: `pthread_cancel` returns `ENOSYS`; `pthread_setcancelstate` only records the value |
| Timeouts | timed waits take milliseconds from the kernel's timer: expect results up to a few milliseconds late |
| Process-shared objects | not available (`PTHREAD_PROCESS_SHARED` is refused with `ENOTSUP`) |

Thread safety of the C library itself: `malloc` and the stdio streams are thread-safe (one allocator lock; one
recursive lock per stream with `flockfile` and the `_unlocked` functions), so is `exit`/`atexit`, the environment
functions, `rand` (one shared sequence) and `rand_r`. `gmtime`, `localtime`, `asctime`, `ctime`, `strtok` and
`strerror` keep their result in thread-local storage. Not thread-safe, as in POSIX: `getopt`, `setlocale`, `signal`
and `readdir` on one directory stream used by two threads at once.

Threads created with the raw `THREAD_CREATE` call instead of `pthread_create` (the `threads` test does this) work
for code that touches no pthread function, but `pthread_self()` and the lock owner checks treat them as the main
thread. Use one API or the other.

## Adding a program

Put `name.c` in `userland/programs/`. It becomes `/bin/c-name.elf` in the test image
(`cargo xtask ctest`); add its name to `DEMO_PROGRAMS` in `xtask/src/cbuild.rs` to put it in every image.
Programs of this repository are compiled with `-Wall -Wextra -Werror`.

## Ported third-party software

`xtask/src/cports.rs` pins each release by URL and SHA-256. The tarball is downloaded into
`build/ext/`, its hash is compared with the one the project publishes **before** anything is
extracted, and a mismatch deletes it. Sources are never copied into this repository, and no upstream
file is edited: adaptation is done with build flags only, and any change that ever becomes necessary
must be listed in the port's section below.

### zlib 1.4 (zlib license) - WORKING

* Source: `https://zlib.net/zlib-1.4.tar.gz`, SHA-256
  `02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584` (the value on zlib.net).
* Built: the 15 library sources (no assembler variants) plus zlib's own `test/example.c` and
  `test/minigzip.c`, which become `c-zlib-example` and `c-minigzip`.
* Source changes required: **none**. Build flags: `-DHAVE_UNISTD_H=1 -DHAVE_STDARG_H=1 -DHAVE_VSNPRINTF=1`
  and no `-Werror`.
* What it exercises: `malloc`/`free` of large deflate state, stdio, and `gzopen`/`gzread`/`gzwrite`/`gzseek`
  over real descriptors (`open`, `read`, `write`, `lseek`).
* Checked in the guest by `ctest`: the program's own self-test (`zlib-example`: compress, uncompress, gzio,
  dictionaries, `inflateSync`, large inflate), a 300,014-byte file compressed to 4,279 bytes by `minigzip` and
  restored byte for byte, and a compress-then-decompress run connected by file and pipe redirection between
  separate processes.

## Evaluated alternatives

The brief asked whether an existing lightweight C library such as picolibc or newlib could be
ported. This was assessed from their build systems and structure, **not attempted**: both require a
POSIX host toolchain (meson, or autotools with `make` and a GNU compiler driver) that this Windows
host does not provide, both still need a StoatOS system-call layer, and a port would bring a much
larger surface than the first milestone needs. The narrow library here is about 4,000 lines of C and assembly, links
a program such as `c-hello` into 21 KB, and has its limits documented. Reconsidering picolibc once
the set of needed functions is larger (math, wide characters, locale) is a roadmap item.

## Reproducing everything

```powershell
cargo xtask test      # host unit tests (includes the C header / ABI consistency test)
cargo xtask cbuild
cargo xtask ctest --tcg --mem 512
cargo xtask ctest --tcg --mem 128
```

Evidence (serial logs of both boots and a verdict file) is written to `build/ctest/`.
