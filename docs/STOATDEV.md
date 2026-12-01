# StoatDev: the in-OS C toolchain and Stoat Code

StoatDev is a signed StoatOS application package containing the C compiler,
C library, startup objects, headers and documentation. Stoat Code is the
system's native Ring 3 code editor. Together they make the loop

```
Stoat Code -> save -> stoatbuild (Stoatfile) -> cc objects -> link -> run
                                                          -> stoatdbg
```

work on an ordinary installed StoatOS system. The host cross-builds the
compiler binary once; every user program is compiled by TinyCC running inside
the guest.

## Install

The packages are built from the repository with:

```
cargo xtask stoatdev
```

That writes `build/stoatdev/stoatdev-1.0.0.sapp` (and a 1.0.1
update used by the acceptance test), the signed editor package
`stoatcode-1.0.0.sapp`, and leaves an unpacked copy of the
toolchain in `build/stoatdev-package/` for inspection. All are signed with the
publisher trusted by the validation image; a deployment signs with its own
publisher key. The private key is never part of an image, a package or this
repository.

A plain product image carries neither package. Boot an image that stages them,
then install from Apps or the Terminal:

```bash
cargo xtask run --package build/stoatdev/stoatcode-1.0.0.sapp \
                --package build/stoatdev/stoatdev-1.0.0.sapp
```

```
install /usr/share/packages/stoatdev-1.0.0.sapp
install /usr/share/packages/stoatcode-1.0.0.sapp
install /usr/share/packages/stoatdev-1.0.1.sapp --update
uninstall stoatcode
uninstall stoatdev
```

The package installs under:

```
/home/stoat/Applications/stoatdev/
    bin/cc          driver with the SDK search paths
    bin/tcc         TinyCC 0.9.27
    bin/stoatbuild  StoatOS-native project builder (Stoatfile, not GNU Make)
    bin/stoatdbg    Ring 3 instruction-level debugger for a traced child
    include/        StoatOS public headers, including stoat/gui.h
    lib/libc.a      C library and math
    lib/libm.a      math archive (contents are also in libc.a)
    lib/libtcc1.a   TinyCC runtime helpers
    lib/crt1.o crti.o crtn.o
    lib/tcc/include TinyCC's own headers
    share/doc/      this toolchain's notes and the port documentation
```

Installation is a normal StoatPKG transaction: the manifest, archive bounds,
file paths and publisher signature are validated before any file is committed,
and the old installation stays in place until an update is complete. The
compiler, headers and user sources are on the persistent data volume, so they
survive a power cut and reboot without reinstalling.

`cc --version` reports the real embedded compiler version. Compile-only modes
(`-c`, `-E`, `-S`) and an explicit `-nostdlib` are passed through unchanged.
For a final link the driver supplies the package's `crt1.o`/`crti.o`, adds
`-lc -ltcc1` and `crtn.o`, and disables TinyCC's compile-time `/usr/lib`
startup search; that is what lets a relocated toolchain link without writing
to immutable system directories.

## Stoat Code

Open it from Stoat Terminal:

```
open code
```

Stoat Code is installed by `stoatcode` as
`/home/stoat/Applications/stoatcode/bin/stoat-code.elf`, a separate
Ring 3 process launched by the desktop with no extra capabilities. It reuses
StoatOS's monospaced font, surface and event infrastructure. It is not a kernel
app and cannot create windows or edit files on another process's behalf.
Packaging it keeps the 249 KiB editor out of the 128 MiB product initramfs;
`open code` reports that the package is required if it is not installed.

| Action | Key |
| --- | --- |
| New document | Ctrl+N |
| Open `.c`/`.h` | Ctrl+O |
| Save | Ctrl+S |
| Save As | Ctrl+Shift+S |
| Close tab | Ctrl+W |
| Build | Ctrl+B |
| Rebuild (clean, then build) | Ctrl+Shift+B |
| Clean build products | Ctrl+Shift+K |
| Run | Ctrl+R |
| Stop build/program | Ctrl+. |
| Undo / redo | Ctrl+Z / Ctrl+Y |
| Find | Ctrl+F |
| Replace | Ctrl+H |
| Go to line | Ctrl+G |
| Select all | Ctrl+A |
| Copy / cut / paste | Ctrl+C / Ctrl+X / Ctrl+V |
| Discard unsaved changes on close | Ctrl+Q, or close twice |

The editor provides line numbers, tabbed documents, C keyword/string/number/
preprocessor/comment colouring, four-space auto-indent after `{`, mouse
selection, dirty `*` indicators, find/replace, go-to-line, error messages and a
project sidebar. Settings (last project directory) are stored in
`/home/stoat/AppData/stoatcode/settings.conf`.

### Build model

If the active document's directory contains a `Stoatfile`, Build invokes the
installed `stoatbuild` on that project: it compiles each listed source to a
real object in `build/obj/`, then links the objects into the `output` path.
`include`, `cflags`, `ldflags`, `headers` and `runargs` are supported. Header
content and compiler flags are part of the incremental hash, so a changed
header rebuilds conservatively; a failed compile never records a current
object. A `-g` in `cflags` is also passed to the link, because TinyCC strips
executables unless the link is asked for debug symbols; the builder reports
`symbols=N main=yes|no` so a debug target's state is visible. Clean and Rebuild
are explicit actions, not hidden side effects.

A minimal project is:

```
# StoatOS project manifest, not GNU Make
output build/calc
sources main.c add.c
include include
cflags -g
```

Without a Stoatfile, the editor retains the Phase 38 fallback: every `*.c` in
the active document's directory is compiled into one executable named after
that directory. That fallback is convenient for small experiments, not a
substitute for the project builder.

Before building, modified documents are saved. The build runs the installed
`cc` as an ordinary child process with a captured stdout/stderr pipe. Its
diagnostics appear as `file:line: error: text` in the output pane; clicking a
diagnostic opens that file at the line. Run only starts a binary whose last
build succeeded, so a failed build never launches a stale executable. Run
shows the program's stdout/stderr and its real exit status.

If StoatDev is not installed, a build reports `BUILD FAILED no-compiler` and
does not pretend to compile. When the image staged a StoatDev package, the
editor names the exact `install` command; otherwise it points at Apps.
Reinstalling the package restores the loop; user sources are untouched by
install, update and uninstall.

### StoatDbg

`stoatdbg PROGRAM [args...]` starts a child only through `TRACE_SPAWN`; there is
no attach to an unrelated process. It implements `run`, `break NAME|0xADDR`,
`clear NAME|0xADDR`, `continue`, `stepi`, `registers`, `backtrace`,
`memory 0xADDR [len]` and `quit`. Function names come from the ELF `.symtab`;
TinyCC emits symbols but no DWARF, so there are no source-line breakpoints or
local-variable claims. Backtrace is explicitly a frame-pointer walk. Stripped
programs accept address breakpoints only; the debugger says so.

## C graphical SDK

`<stoat/gui.h>` is a small C API over the existing window protocol. It creates
a private ARGB pixel buffer in the user process and presents it in tiles of at
most 256 KiB, so no kernel pointer or GUI-internal structure is exposed.
Closing, close requests and resource release are ordinary system calls.

```c
#include <stoat/gui.h>

int main(void)
{
    tg_window *w = tg_open("Hello", 320, 200);
    if (!w) {
        return 1;
    }
    tg_clear(w, TG_RGB(18, 24, 32));
    tg_text(w, 20, 30, "Hello from C", TG_RGB(245, 185, 80), 3);
    tg_present(w);
    tg_wait(w, 2000);
    tg_close(w);
    return 0;
}
```

Available calls: `tg_open`, `tg_close`, `tg_cancel_close`, `tg_width`,
`tg_height`, `tg_clear`, `tg_pixel`, `tg_fill_rect`, `tg_frame`, `tg_line`,
`tg_text`, `tg_text_width`, `tg_present`, `tg_poll`, `tg_wait`,
`tg_should_close`, `tg_key_name`, `tg_last_error`. Events carry keyboard
(make/break, modifiers, key and character) and mouse (position, buttons, wheel)
data in `tg_event`; see the header for the exact fields. The built-in 5x7 font
is a convenience for examples and tools, not a replacement for StoatOS's
FreeType text path in Rust applications.

A graphical program is an ordinary executable: compile it with `cc`, run it
from Stoat Code or the Terminal, and close its window with the title-bar close
button (the program observes `tg_should_close` or a `TG_EVENT_CLOSE` after
`tg_poll`).

## Limits

* TinyCC 0.9.27 emits static ELF executables for StoatOS; there is no dynamic
  loader, shared-object support or C++.
* The compiler cannot emit static TLS relocations. SDK libc is built without
  `__thread`; `errno` is process-global and pthreads are not part of the
  supported C model. Multi-threaded C programs are not claimed to be safe.
* `tcc -run` (JIT) is disabled deliberately. No writable-executable memory is
  created.
* The 128 MiB Desktop product image does not contain the compiler, SDK or
  editor; all three are installed packages. The development tests use a larger
  validation image (512 MiB guest RAM) because the toolchain payload and its
  build workload do not fit the product boot contract. That configuration is
  labelled as a developer/validation image, not as the 128 MiB product
  requirement.
* C GUI windows use the stable ordinary-client identity 11. The kernel accepts
  that identity even though it is intentionally absent from the launcher list,
  and the window manager labels the window with the C program's own title.
* There is no DWARF consumer, source-line debugger, local-variable inspection,
  GDB protocol or language server. StoatDbg is instruction-level and uses ELF
  function symbols plus address breakpoints; frame-pointer backtraces are
  explicitly limited to unoptimised code that keeps `rbp`.

## Verified acceptance

`cargo xtask stoatforge --tcg` boots one disposable installed-system image
twice with a persistent data disk, installs through the running Terminal,
types real C into Stoat Code, builds with the installed compiler, runs the
result, edits and rebuilds it, builds a two-file project, compiles and launches
a C GUI program, updates the package, hard-powers-off, reopens the project and
rebuilds after boot, then uninstalls and reinstalls the toolchain. Every check
is read from the guest serial log; evidence is written to `build/stoatforge/`.
See `docs/STOATFORGE.md` for the exact result table and remaining limits.
