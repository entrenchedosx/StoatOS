# Project StoatForge: native development inside StoatOS

> Phase 37–39 record. Gate counts describe the tree at that time; `build/stoatforge/` is not
> retained in this checkout. Current capability is in [STATUS.md](STATUS.md).

Phase 37 turned the existing Ring 3 userspace, persistent `/home` and ELF loader
into a working C development loop that runs entirely on the guest:

```
editor/terminal -> /usr/bin/cc (TinyCC, Ring 3) -> static ELF64 -> exec -> stdout/exit code
```

The host is used only to cross-compile the compiler and SDK once. When `cc`
runs inside StoatOS it lexes, parses, compiles, assembles and links on the
guest; no host compiler is invoked.

## Verified result

Phase 39 extends the installed-system acceptance gate:

```
cargo xtask stoatforge --tcg
```

It builds one disposable validation image and a persistent 128 MiB data disk,
boots it twice at 512 MiB of guest RAM, and performs the whole developer loop
through the guest's own Terminal and windows:

| Boot | Checks | Result |
| --- | --- | --- |
| 1 | 36 | signed StoatDev and Stoat Code installs, `cc --version`, Stoat Code as a Ring 3 window, typed C source saved, in-OS build, run exit 7, edit/rebuild exit 3 and new output, two-file project, Stoatfile object build/link, debug-symbol target, StoatDbg symbol breakpoint/stop/registers/memory/clear/step, real `#PF` crash with vector and address, editor find/goto/drag/duplicate tabs, source-line diagnostics and refused stale run, C GUI compiled/launched with kind 11, unsaved-close refusal/discard, package update |
| 2 | 8 | source persisted through a hard power-off, project reopened and rebuilt, Stoatfile debug project rebuilt, uninstall, no-compiler refusal, reinstall restores build/run |
| Host | 3 | no kernel exception/panic on either boot, compiler spawn was Ring 3 |

Total: 47 checks, 0 failures. (The Phase 38 total was 28; Phase 39 adds the debugger and editor-interaction checks.) Evidence was written to `build/stoatforge/` (serial logs,
the persistent disk and before/after C-GUI screenshots); it is not retained in this checkout. This remains a
compiler-workload configuration; the 128 MiB Desktop boot requirement is
unchanged and the compiler has **not** been measured there. The compiler, SDK
and editor are installed packages, not part of the 128 MiB product
initramfs; `cargo xtask bootlimit --tcg` verifies that budget independently.

The earlier compiler gate, `cargo xtask devflow --tcg`, reported 39/39 and the
C runtime suite 67/67 on their trees. Neither uses a host compiler for guest programs.

## Compiler provenance

| Item | Value |
| --- | --- |
| Project | TinyCC (Tiny C Compiler) 0.9.27, tag `release_0_9_27` |
| Source | `https://github.com/TinyCC/tinycc/archive/refs/tags/release_0_9_27.tar.gz` |
| SHA-256 | `439760025dcb2df0281566bb2b98fead52cb6bafa697f2147d94d2222ef71363` |
| Licence | LGPL-2.1-or-later |
| Guest binary | `bin/cc` (driver) and `bin/tcc` (compiler) in the installed package, compiler about 301 KiB, ET_EXEC |
| Target patches | `userland/ports/tcc/stoatos.patch` (8 changes, all documented in `userland/ports/tcc/README.md`) |
| Added files | `tcc_stoatos.c` (no JIT), `include/stdint.h` |

The port keeps the authentic compiler. It disables only the in-memory JIT and
its backtrace/bounds-check machinery, fixes page/PLT/GOT layout for StoatOS's
ELF contract, marks the target as StoatOS, and defaults executables to static.
`tcc -run` reports that in-memory execution is unavailable rather than faking
it.

## SDK layout

Paths are relative to the installed package root
`/home/stoat/Applications/stoatdev`:

| Path | Contents |
| --- | --- |
| `bin/cc`, `bin/tcc` | the compiler and its driver |
| `include/` | StoatOS public C headers |
| `lib/libc.a` | StoatOS libc + libm for the SDK |
| `lib/libtcc1.a` | TinyCC helper routines |
| `lib/crt1.o`, `crti.o`, `crtn.o` | startup/finalisation objects |
| `lib/libm.a` | empty; libm objects are already in `libc.a` |
| `lib/tcc/include` | TinyCC's own headers |
| `share/doc/` | toolchain, port and acceptance notes |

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
| Static linking against StoatOS libc/libm | works | ET_EXEC, 4 KiB LOAD alignment |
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

Stoat Terminal is the existing shell; this phase did not replace it. It already
provides executable launch with arguments, `cd`, `pwd`, `ls`,
`mkdir`, `cp`, `mv`, `rm`, `cat`, `echo`, `which`, `export`/`env`, `run`,
`stat`, `head`, `tail`, `wc`, `grep`, `hexdump`, redirection and pipelines, and
process exit codes. ELF programs are launched as separate Ring 3 processes.
`open code` starts Stoat Code; `open terminal|files|notes|settings|about|
processes` remains the app launcher.

## Graphical editor

Stoat Code is the native code editor. It is installed as
`/home/stoat/Applications/stoatcode/bin/stoat-code.elf`, a separate
Ring 3 process launched by the desktop (`open code` in the Terminal) with no
extra capabilities. It reuses the existing monospaced text and surface
infrastructure and owns only its own buffers.

Implemented: create/open/edit/save `.c` and `.h`; line numbers; tabs; C syntax
colour runs; four-space auto-indent after `{`; undo/redo; find/replace;
go-to-line; mouse selection and keyboard navigation; dirty indicators; Save As;
project-directory sidebar; persisted last-project setting; explicit save and
open errors; build diagnostics and output/exit status. The shortcuts are
listed in `docs/STOATDEV.md`.

The kernel/Desktop compatibility edition has no second editor: its legacy
`code` host is an honest placeholder that directs the user to the Ring 3 app,
not a mocked editor.

Build compiles every `*.c` in the active document's directory into one ELF
named after the directory. A failed build is never followed by running a stale
binary: Run reports `RUN REFUSED stale`. Diagnostics such as
`main.c:4: error: identifier expected` are shown and clickable.

## Packaging and persistence

StoatDev is a real signed `.sapp` (`stoatdev`, 82 files, 1042 KiB)
built by `cargo xtask stoatdev` and installed through the existing StoatPKG
validation and transaction path. It installs under
`/home/stoat/Applications/stoatdev` with `bin/cc`, `bin/tcc`,
`lib/libc.a`, `libm.a`, `libtcc1.a`, startup objects, public headers and
documentation.

Stoat Code is a second signed `.sapp` (`stoatcode`, 2 files) built
by the same command. It installs the editor under
`/home/stoat/Applications/stoatcode` and the desktop launches that
copy. Packaging the editor keeps it out of the constrained product initramfs;
the acceptance image carries both `.sapp` files under `/usr/share/packages` and
installs them through the running system.

The acceptance run verifies install, `cc --version`, a signed 1.0.1 update,
a hard power cut, rebuild without reinstalling, uninstall and reinstall. User
sources under `/home/stoat/Projects` survive uninstall and the power cut; the
package manager never deletes them. The validation publisher's seed lives only
in the test tooling; no private signing key is shipped in the image or package.

The relocated toolchain initially failed to link with
`tcc: error: file 'crt1.o' not found`: TinyCC searches startup objects only in
its compile-time `/usr/lib`. The `cc` driver now supplies the package's
`crt1.o`/`crti.o` and `-lc -ltcc1 crtn.o` for final links (and passes
compile-only modes through unchanged), which is the conventional compiler-driver
split. This is covered by the 47-check gate.

## Native graphical applications

The SDK now includes `<stoat/gui.h>` and `libc.a` support for a minimal C GUI
API: open/close/cancel-close, private ARGB pixels, clear/pixel/rect/frame/line/
text with a built-in 5x7 face, tiled presents of at most 256 KiB, polling and
timed waiting for keyboard/mouse/close events, and release on close. It exposes
only ordinary system calls; no kernel pointer or GUI-internal structure is in
the interface.

The acceptance run types, compiles and launches a C graphical program inside
StoatOS. The guest log records the real `wm: open window "Stoat C GUI"`, the
window remains visible for its two-second event loop, and a screenshot pair
shows the pixels change while it is open. This is also reusable: the SDK is in
the same `libc.a` that every installed compiler links.

## Debugging and build infrastructure (Phase 39)

* ABI 1.20 adds eight ownership-checked calls (`TRACE_SPAWN`, `TRACE_WAIT`,
  `TRACE_CONTINUE`, `TRACE_STEP`, `TRACE_GETREGS`, `TRACE_READ_MEM`,
  `TRACE_BREAK`, `TRACE_KILL`). There is no attach: only the process that
  spawned a child with `TRACE_SPAWN` may inspect it.
* `stoatdbg` is a Ring 3 instruction-level debugger with `run`, symbol or
  address `break`, `clear`, `continue`, `stepi`, `registers`, frame-pointer
  `backtrace`, `memory` and `quit`. Its function names come from the ELF
  `.symtab`; TinyCC emits no DWARF, so it makes no source-line or
  local-variable claim. Stripped programs accept address breakpoints only.
* Software breakpoints are installed by the kernel on present, user,
  executable pages through the direct map. Page protections and W^X are
  unchanged. Continue from a breakpoint restores the original byte,
  single-steps it and re-arms without an extra stop. `#BP` from Ring 3 is
  delivered through a DPL3 IDT gate.
* A traced child's real `#PF` becomes a `FAULT` stop with its vector, RIP, CR2
  and error code instead of the ordinary signal path. Debugger exit kills its
  traced children; no trace outlives its authority.
* `stoatbuild` implements the explicit StoatOS `Stoatfile` manifest, not GNU
  Make: `output`, `sources`, `include`, `cflags`, `ldflags`, `headers`,
  `runargs`; compile-to-object, separate link, output directories, clean,
  rebuild and content-hash incremental builds. There is no hardcoded
  demonstration command and no claim of Makefile compatibility.
* Stoat Code uses `Stoatfile` when present, falls back to the Phase 38
  directory build otherwise, and exposes Build, Clean and Rebuild. Duplicate
  basenames get project-relative tab labels.
* Compiler errors carry source file and line (`broken.c:6: error: ...`).
  Programs return real exit statuses; crashes retain the kernel's vector, RIP,
  CR2 and error report.
* There is still no DWARF reader, GDB stub, source-level stepping, local
  variable inspection or unrestricted attach.

## Other languages

| Language | Native in StoatOS | Readiness |
| --- | --- | --- |
| C | yes | working pipeline above |
| C++ | no | needs an in-OS C++ compiler or a hosted Clang; the host C++ runtime exists |
| Rust | no | needs rustc/LLVM port and a much larger runtime; host cross-build only |
| Python | no | needs a Python interpreter port; not a native build toolchain |
| Assembly | partial | TinyCC accepts inline asm; no standalone assembler |
| Shell | existing | Stoat Terminal builtins, not a POSIX shell implementation |

## Security

* The compiler runs as an ordinary Ring 3 process with no kernel privileges.
* W^X and loader validation are unchanged; no writable-executable mapping was
  introduced.
* Compiler output is a static ET_EXEC checked by the existing loader
  (page-aligned LOADs, executable entry, PT_GNU_STACK, no foreign OSABI).
* The compiler, SDK and Stoat Code live outside the product image; the kernel
  and Desktop editions are untouched by this payload.
* TinyCC is LGPL-2.1-or-later; the port and patches are in-tree.

## Reproduce

```
cargo xtask stoatdev               # build the signed StoatDev and Stoat Code packages
cargo xtask devflow --tcg
cargo xtask stoatforge --tcg
cargo xtask ctest --tcg --mem 512
```

Evidence is written to `build/devflow/` and `build/stoatforge/`:

* `serial1.log`, `serial2.log` — guest output and kernel process log;
* `screenshots/before-c-gui.png`, `c-gui.png` — the C SDK window;
* the validation image and its persistent `data.img` (test-owned, not a
  product disk) plus `result.txt`.

The compiler test is `userland/programs/devtest.c`; it is started from
`/etc/startup-apps` only in the validation image. The StoatForge scenario drives
QEMU's keyboard and pointer through QMP and reads every assertion from the
guest's serial log; it does not inject source files into `/home`.

## Next milestone

1. A DWARF consumer and source-line breakpoints once the compiler emits usable
   debug locations; today TinyCC provides symbols but no line table.
2. Shared-object/dynamic linking or a larger native toolchain after the static
   C workflow; TLS and pthread support depend on TLS relocations TinyCC 0.9.27
   does not emit.
3. C++ and Python bring-up after the C workflow and editor are complete.
4. Per-file build flags and richer target graphs once projects outgrow the
   current Stoatfile `sources`/`cflags`/`ldflags` model.
