# Project TigerForge: native development inside TigerOS

Phase 37 turned the existing Ring 3 userspace, persistent `/home` and ELF loader
into a working C development loop that runs entirely on the guest:

```
editor/terminal -> /usr/bin/cc (TinyCC, Ring 3) -> static ELF64 -> exec -> stdout/exit code
```

The host is used only to cross-compile the compiler and SDK once. When `cc`
runs inside TigerOS it lexes, parses, compiles, assembles and links on the
guest; no host compiler is invoked.

## Verified result

`cargo xtask devflow --tcg` builds a dedicated large-payload validation image
and boots it twice on a persistent 128 MiB data disk at 512 MiB of RAM:

| Boot | Checks | Result |
| --- | --- | --- |
| 1 | 25 | compile, link, run, stdout, exit 7, invalid C rejected, multi-file, `-c` + link, libm, heap/file/argv, error path |
| 2 | 6 | source survived a hard power-off, edit, recompile, new output, exit 3, old binary retained |
| Host | 8 | no failure lines, no panic, expected evidence |

Total: 39 checks, 0 failures. This is a compiler-workload configuration; the
128 MiB Desktop boot requirement is unchanged and the compiler has **not** been
measured there. The compiler and SDK are not part of the product initramfs.

## Compiler provenance

| Item | Value |
| --- | --- |
| Project | TinyCC (Tiny C Compiler) 0.9.27, tag `release_0_9_27` |
| Source | `https://github.com/TinyCC/tinycc/archive/refs/tags/release_0_9_27.tar.gz` |
| SHA-256 | `439760025dcb2df0281566bb2b98fead52cb6bafa697f2147d94d2222ef71363` |
| Licence | LGPL-2.1-or-later |
| Guest binary | `/usr/bin/cc` and `/usr/bin/tcc`, about 301 KiB, ET_EXEC |
| Target patches | `userland/ports/tcc/tigeros.patch` (7 changes, all documented in `userland/ports/tcc/README.md`) |
| Added files | `tcc_tigeros.c` (no JIT), `include/stdint.h` |

The port keeps the authentic compiler. It disables only the in-memory JIT and
its backtrace/bounds-check machinery, fixes page/PLT/GOT layout for TigerOS's
ELF contract, marks the target as TigerOS, and defaults executables to static.
`tcc -run` reports that in-memory execution is unavailable rather than faking
it.

## SDK layout

| Path | Contents |
| --- | --- |
| `/usr/bin/cc`, `/usr/bin/tcc` | the compiler |
| `/usr/include` | TigerOS public C headers |
| `/usr/lib/libc.a` | TigerOS libc + libm for the SDK |
| `/usr/lib/libtcc1.a` | TinyCC helper routines |
| `/usr/lib/crt1.o`, `crti.o`, `crtn.o` | startup/finalisation objects |
| `/usr/lib/libm.a` | empty; libm objects are already in `libc.a` |
| `/usr/lib/tcc/include` | TinyCC's own headers |
| `/usr/share/doc/tigeros-sdk/README.md` | SDK notes in the image |

The SDK libc is built from `userland/libc` with `__thread` compiled out because
TinyCC 0.9.27 cannot emit `R_X86_64_TPOFF64` static-TLS relocations. This makes
`errno` process-global in compiler output and excludes pthreads; the kernel's
own TLS support is unchanged.

## C capability matrix

| Capability | State | Notes |
| --- | --- | --- |
| Functions, structs, unions, enums, pointers, arrays | works | C99 |
| Preprocessor, conditionals, macros | works | |
| Multiple source files and `-c` objects | works | verified in guest |
| Static linking against TigerOS libc/libm | works | ET_EXEC, 4 KiB LOAD alignment |
| `stdio.h`, `stdlib.h`, `string.h`, `math.h` | works | `sqrt`, `fabs`, `copysign` now have linker symbols |
| Heap allocation | works | `malloc`/`free` verified |
| File I/O, `argv`, exit status, stderr | works | |
| Inline assembly | works | TinyCC GNU-style asm |
| Threads / TLS | missing | deliberate `__thread` exclusion |
| `tcc -run` (JIT) | unavailable | explicit error |
| Shared objects / dynamic loader | missing | static executables only |
| DWARF / debugger integration | partial | `-g` leaves symbols in the file; no DWARF consumer or debugger |
| C++ | missing | TinyCC is a C compiler |

## Terminal and shell

Tiger Terminal is the existing kernel-hosted shell; this phase did not replace
it. It already provides executable launch with arguments, `cd`, `pwd`, `ls`,
`mkdir`, `cp`, `mv`, `rm`, `cat`, `echo`, `which`, `export`/`env`, `run`,
`stat`, `head`, `tail`, `wc`, `grep`, `hexdump`, redirection and pipelines, and
process exit codes. ELF programs are launched as separate Ring 3 processes.

## Graphical editor

Tiger Notes already opens and saves files, has undo/redo, find/replace,
go-to-line, line numbers and selection/cursor handling, and persists files
through the VFS. It remains a kernel-hosted application.

Not delivered in this phase, and not claimed:

* a userspace code editor;
* C syntax highlighting or a code-specific mode;
* a documented proof that Notes is the recommended `.c`/`.h` workflow.

The terminal can create and edit files with `cat > file`, but that is not a
substitute for the requested editor. This is the largest remaining gap in the
developer experience.

## Packaging and persistence

TigerPKG and signed `.tapp` installation already exist (`install`, `uninstall`,
`launch`). The compiler/SDK payload is installed into a dedicated validation
image by `xtask`, **not** into the 128 MiB product initramfs, and not yet
distributed as a TigerDev `.tapp`. Source and binaries under `/home` persist
across reboot, as boot 2 proves; the SDK itself currently comes from the
validation image.

## Native graphical applications

TigerUI and the Rust client-app interface exist, but there is no C binding in
the SDK. No graphical Hello World was compiled from source inside TigerOS, so
no graphical-SDK support is claimed.

## Debugging and build infrastructure

* Compiler errors carry source file and line (`broken.c:6: error: ...`).
* Programs return real exit statuses; crashes are contained and reported by
  the kernel (vector, RIP, CR2, error code).
* `-g` produces a symbol table in the ELF; there is no DWARF reader, no stack
  unwinder for compiled programs, and no GDB-compatible stub.
* A userspace debugger needs a ptrace-like API, breakpoint delivery and
  register access; none of that is exposed today. No kernel-memory debug
  interface was added.

## Other languages

| Language | Native in TigerOS | Readiness |
| --- | --- | --- |
| C | yes | working pipeline above |
| C++ | no | needs an in-OS C++ compiler or a hosted Clang; the host C++ runtime exists |
| Rust | no | needs rustc/LLVM port and a much larger runtime; host cross-build only |
| Python | no | needs a Python interpreter port; not a native build toolchain |
| Assembly | partial | TinyCC accepts inline asm; no standalone assembler |
| Shell | existing | Tiger Terminal builtins, not a POSIX shell implementation |

## Security

* The compiler runs as an ordinary Ring 3 process with no kernel privileges.
* W^X and loader validation are unchanged; no writable-executable mapping was
  introduced.
* Compiler output is a static ET_EXEC checked by the existing loader
  (page-aligned LOADs, executable entry, PT_GNU_STACK, no foreign OSABI).
* The compiler and SDK live outside the product image; the kernel and Desktop
  editions are untouched by this payload.
* TinyCC is LGPL-2.1-or-later; the port and patches are in-tree.

## Reproduce

```
cargo xtask devflow --tcg
```

Evidence is written to `build/devflow/`:

* `boot1-serial.log`, `boot2-serial.log` — guest output and kernel process log;
* the validation image and its persistent `data.img` (test-owned).

The guest test is `userland/programs/devtest.c`; it is started from
`/etc/startup-apps` only in the validation image.

## Next milestone

1. A userspace code editor (or a userspace Notes) with monospaced C editing,
   line numbers, tabs, undo/redo, search and basic syntax highlighting.
2. A signed TigerDev `.tapp` containing compiler, SDK, editor and build tools,
   installed through TigerPKG and verified after reboot on both editions.
3. A C binding for TigerUI windows/events, then a graphical Hello World
   compiled inside TigerOS.
4. A ptrace-like process-control ABI and a userspace debugger with breakpoints
   and register inspection, without exposing kernel memory.
5. C++ and Python bring-up after the C workflow and editor are complete.
