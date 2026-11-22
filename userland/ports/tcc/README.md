# TinyCC 0.9.27 for TigerOS

TigerOS ships a genuine, unmodified-in-spirit TinyCC compiler that runs as an
ordinary Ring 3 program and produces TigerOS ELF64 executables on the guest
machine. Compilation is **not** forwarded to the Windows or Linux host: the
host only cross-compiles the compiler binary itself, which is the documented
bootstrap step.

## Provenance

| Item | Value |
| --- | --- |
| Project | Tiny C Compiler (TinyCC) |
| Version | 0.9.27 (release tag `release_0_9_27`), the last stable source release |
| Source | `https://github.com/TinyCC/tinycc/archive/refs/tags/release_0_9_27.tar.gz` (the project's GitHub mirror of the Savannah release) |
| SHA-256 | `439760025dcb2df0281566bb2b98fead52cb6bafa697f2147d94d2222ef71363` |
| Licence | GNU LGPL 2.1 or later (`COPYING` in the tarball) |
| Upstream authors | Fabrice Bellard and the TinyCC contributors |

`xtask` downloads the tarball into `build/ext/`, refuses to extract it unless
the SHA-256 matches, applies `tigeros.patch`, copies `tcc_tigeros.c`, and
compiles it with the repository's own clang/lld toolchain against the TigerOS C
library. No upstream file is silently edited in the build directory: the patch
is the complete list of changes and is applied with `git apply`.

## The target changes

`tigeros.patch` changes target constants, feature selection, the version banner
and the static-link fixups required by TigerOS's ELF loader:

1. **`x86_64-link.c`: `ELF_PAGE_SIZE` 2 MiB -> 4 KiB.** Upstream lays executable
   segments out on 2 MiB boundaries, which makes every compiled program about
   2.2 MiB and is tuned for its in-memory JIT. TigerOS's loader requires
   4 KiB-congruent, page-aligned LOAD segments and users store their programs
   under `/home`; 4 KiB is the kernel's page size and the format's contract.
2. **`libtcc.c`: use `tcc_tigeros.c` instead of `tccrun.c`.** `tccrun.c` is the
   in-memory compiler/JIT. It needs `<sys/ucontext.h>` and writable-then-executable
   mappings, neither of which TigerOS provides to an ordinary process. The
   TigerOS unit supplies the same library API and reports that in-memory
   execution is unavailable; command-line compilation is unaffected.
3. **`tcc.h`: do not auto-enable backtrace and bounds-check support.** Upstream
   turns both on for a native build; both are parts of `tccrun.c` and its
   `bcheck.o`, and both need the JIT. They are off for this target.
4. **`tcc.c`: executables are static by default.** TigerOS has no dynamic loader
   for compiler output, so `cc prog.c` must produce a static ET_EXEC. `-shared`
   still selects its own output type.
5. **`tcc.c`: the version banner says `TigerOS`, not `Linux`.** It is the target
   the compiler produces images for, and reporting Linux would be misleading.
6. **`tccelf.c`: the RX/RW segment boundary is page-aligned in the file too.**
   Upstream only moves the second segment's virtual address to the next page,
   leaving its file offset unaligned. TigerOS's ELF contract requires every
   PT_LOAD to be page-aligned in both offset and address (and congruent modulo
   the page); Linux tolerates the upstream layout, TigerOS does not.
7. **`tccelf.c`: relocate the PLT for static executables.** A static link still
   creates PLT stubs for calls whose target was undefined when the object was
   loaded (`crt1.o` is loaded before `libc.a`). Upstream calls
   `relocate_plt()` only in the dynamic path, so those stubs keep a
   section-relative GOT displacement and jump into the following stub. The
   static path now relocates the PLT before filling the GOT.
8. **`tccelf.c`: fill every static GOT slot, including offset 0.** `fill_got()`
   used `got_offset == 0` as "no entry", but the first `.got` word is a valid
   slot and PLT/data references can live there. The static path now fills PLT
   and data slots from the symbol table after `relocate_syms()` has given each
   symbol its final address.
The relocated TigerDev package also needs its startup objects found under
`/home`; TinyCC continues to search its compile-time `/usr/lib` for those, so
the `bin/cc` driver supplies the package's `crt1.o`/`crti.o` and `-lc -ltcc1
crtn.o` explicitly on final links. This is a driver concern, not a compiler
patch, and keeps the installed compiler image unchanged.

Two files are added rather than patched:

* `tcc_tigeros.c` provides `tcc_run`, `tcc_relocate`, `tcc_run_free` and the
  static-build `dlopen`/`dlsym` shims; each rejects in-memory execution
  explicitly rather than pretending.
* `include/stdint.h` supplies the fixed-width integer header TigerOS's libc
  headers expect from the compiler. TinyCC bundles `stddef.h`, `stdarg.h`,
  `stdbool.h` and `float.h` but not `stdint.h`.

## What the guest toolchain installs

Paths are relative to `/home/tiger/Applications/org.tigeros.tigerdev`:

| Path | Contents |
| --- | --- |
| `bin/cc`, `bin/tcc` | the compiler (same ELF; TigerOS has no symlinks) |
| `lib/libc.a` | the TigerOS C library and libm, built for this SDK |
| `lib/libtcc1.a` | TinyCC's runtime helpers (`__va_start`, `__va_arg`, `alloca`, 64-bit division) |
| `lib/crt1.o` | TigerOS `_start`/`__tiger_start` entry object |
| `lib/crti.o`, `lib/crtn.o` | empty startup/finalisation objects TinyCC expects |
| `lib/libm.a` | empty archive: libm objects already live in `libc.a` |
| `include/` | public TigerOS C headers |
| `lib/tcc/include` | TinyCC's own `stdarg.h`, `stddef.h`, `stdbool.h`, `float.h`, `varargs.h` |

## Supported C

TinyCC implements C99 with common GNU extensions: functions, multiple source
files, `-c` objects, structs/unions/enums, pointers, arrays, varargs, floating
point, `switch`, `goto`, designated initialisers, inline assembly, and the
preprocessor. Programs link against the real TigerOS libc with `stdio.h`,
`stdlib.h`, `string.h`, `math.h`, file and process calls.

Known limits of this milestone:

* **No threads in compiled programs.** The SDK archive is built with the
  `__thread` storage class compiled out, because TinyCC 0.9.27 has no static-TLS
  relocation support (`R_X86_64_TPOFF64`). `errno` is therefore process-global,
  and `pthread_*` is not a supported part of this SDK. Single-threaded C is
  unaffected.
* **No in-memory execution** (`tcc -run`): rejected by design (see above).
* **No `-shared` output.** TigerOS's loader is for executables; the kernel's
  dynamic-linking work is separate from this compiler.
* **No debugger integration.** `-g` leaves a symbol table in the ELF, but there
  is no DWARF consumer, unwinder or GDB stub. Error locations refer to source
  lines.
* **64 KiB default main stack** for compiled programs unless the program is
  linked with an image that requests `PT_GNU_STACK`; TinyCC 0.9.27 has no
  `-z stack-size`. Recursion depth is therefore bounded by the kernel default.
* **No C++.** TinyCC does not implement C++.

## Verified workflow

`cargo xtask devflow` builds a dedicated validation image, boots it twice on a
persistent data disk, and runs `c-devtest` in the guest. The first boot writes
`/home/tiger/Projects/hello/hello.c`, compiles it with `/usr/bin/cc`, runs the
new ELF as a separate Ring 3 process, checks its stdout and exit status, tests a
syntax error, multi-file and `-c`/link builds, heap/file/argv use and a libm
call. The second boot modifies the source, recompiles and checks the new
behaviour, proving the editor → compile → run → reboot cycle on the guest's own
storage.
