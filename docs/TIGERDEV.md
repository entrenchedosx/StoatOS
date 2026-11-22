# TigerDev: the in-OS C toolchain and Tiger Code

TigerDev is a signed TigerOS application package containing the C compiler,
C library, startup objects, headers and documentation. Tiger Code is the
system's native Ring 3 code editor. Together they make the loop

```
Tiger Code -> save -> installed cc (Ring 3) -> static ELF -> run -> output
```

work on an ordinary installed TigerOS system. The host cross-builds the
compiler binary once; every user program is compiled by TinyCC running inside
the guest.

## Install

The packages are built from the repository with:

```
cargo xtask tigerdev
```

That writes `build/tigerdev/org.tigeros.tigerdev-1.0.0.tapp` (and a 1.0.1
update used by the acceptance test), the signed editor package
`org.tigeros.tigercode-1.0.0.tapp`, and leaves an unpacked copy of the
toolchain in `build/tigerdev-package/` for inspection. All are signed with the
publisher trusted by the validation image; a deployment signs with its own
publisher key. The private key is never part of an image, a package or this
repository.

Inside TigerOS:

```
install /usr/share/packages/org.tigeros.tigerdev-1.0.0.tapp
install /usr/share/packages/org.tigeros.tigercode-1.0.0.tapp
install /usr/share/packages/org.tigeros.tigerdev-1.0.1.tapp --update
uninstall org.tigeros.tigercode
uninstall org.tigeros.tigerdev
```

The package installs under:

```
/home/tiger/Applications/org.tigeros.tigerdev/
    bin/cc          driver with the SDK search paths
    bin/tcc         TinyCC 0.9.27
    include/        TigerOS public headers, including tiger/gui.h
    lib/libc.a      C library and math
    lib/libm.a      math archive (contents are also in libc.a)
    lib/libtcc1.a   TinyCC runtime helpers
    lib/crt1.o crti.o crtn.o
    lib/tcc/include TinyCC's own headers
    share/doc/      this toolchain's notes and the port documentation
```

Installation is a normal TigerPKG transaction: the manifest, archive bounds,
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

## Tiger Code

Open it from Tiger Terminal:

```
open code
```

Tiger Code is installed by `org.tigeros.tigercode` as
`/home/tiger/Applications/org.tigeros.tigercode/bin/tiger-code.elf`, a separate
Ring 3 process launched by the desktop with no extra capabilities. It reuses
TigerOS's monospaced font, surface and event infrastructure. It is not a kernel
app and cannot create windows or edit files on another process's behalf.
Packaging it keeps the 289 KiB editor out of the 128 MiB product initramfs;
`open code` reports that the package is required if it is not installed.

| Action | Key |
| --- | --- |
| New document | Ctrl+N |
| Open `.c`/`.h` | Ctrl+O |
| Save | Ctrl+S |
| Save As | Ctrl+Shift+S |
| Close tab | Ctrl+W |
| Build | Ctrl+B |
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
`/home/tiger/AppData/org.tigeros.tigercode/settings.conf`.

### Build model

Build compiles every `*.c` file in the active document's directory into one
executable named after that directory. For example, saving
`/home/tiger/Projects/calc/main.c` and `add.c` and pressing Ctrl+B produces
`/home/tiger/Projects/calc/calc`. There is no project file, plugin system or
per-file build configuration yet.

Before building, modified documents are saved. The build runs the installed
`cc` as an ordinary child process with a captured stdout/stderr pipe. Its
diagnostics appear as `file:line: error: text` in the output pane; clicking a
diagnostic opens that file at the line. Run only starts a binary whose last
build succeeded, so a failed build never launches a stale executable. Run
shows the program's stdout/stderr and its real exit status.

If TigerDev is not installed, a build reports `BUILD FAILED no-compiler` and
does not pretend to compile. Reinstalling the package restores the loop; user
sources are untouched by install, update and uninstall.

## C graphical SDK

`<tiger/gui.h>` is a small C API over the existing window protocol. It creates
a private ARGB pixel buffer in the user process and presents it in tiles of at
most 256 KiB, so no kernel pointer or GUI-internal structure is exposed.
Closing, close requests and resource release are ordinary system calls.

```c
#include <tiger/gui.h>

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
is a convenience for examples and tools, not a replacement for TigerOS's
FreeType text path in Rust applications.

A graphical program is an ordinary executable: compile it with `cc`, run it
from Tiger Code or the Terminal, and close its window with the title-bar close
button (the program observes `tg_should_close` or a `TG_EVENT_CLOSE` after
`tg_poll`).

## Limits

* TinyCC 0.9.27 emits static ELF executables for TigerOS; there is no dynamic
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
* C GUI windows are attached with the existing `About` window identity (there
  is no dedicated guest-window kind yet), so the focused-window label can read
  "Tiger About" while a C program's own window is active. The window title,
  pixels and events are the program's own; this is a cosmetic identity limit.
* There is no debugger, breakpoint API, DWARF consumer or language server.

## Verified acceptance

`cargo xtask tigerforge --tcg` boots one disposable installed-system image
twice with a persistent data disk, installs through the running Terminal,
types real C into Tiger Code, builds with the installed compiler, runs the
result, edits and rebuilds it, builds a two-file project, compiles and launches
a C GUI program, updates the package, hard-powers-off, reopens the project and
rebuilds after boot, then uninstalls and reinstalls the toolchain. Every check
is read from the guest serial log; evidence is written to `build/tigerforge/`.
See `docs/TIGERFORGE.md` for the exact result table and remaining limits.
