# Native userspace applications

The product desktop applications are separately linked Rust ELF64 executables.
The image carries `/bin/stoat-terminal.elf`, `stoat-files`, `stoat-notes`,
`stoat-settings`, `stoat-about`, `stoat-processes`, `stoat-image` and
`stoat-installer`. StoatSheet is an alternate Notes mode (`sheet:`) and PDF
Reader is an alternate Image Viewer mode (`pdf:`), so each pair shares one
executable without merging processes. Browser, Help and Calculator are signed
packages provisioned into a fresh data disk (see [APPS.md](APPS.md)); Code
installs on demand through Apps.
The desktop launcher starts each as a separate Ring 3 process with only the
capabilities listed in [ABI.md](ABI.md). Terminal, Files, Notes, Settings and
About share their rendering and logic with the kernel compatibility
implementations (the `legacy-desktop` build) through Rust path modules in
`crates/stoat-client-apps/src/apps/mod.rs`, so there is one implementation of
each.

`stoat-client-apps` supplies the application event loop and service facade;
`stoat-ui` supplies private ARGB surfaces, widgets, typography and window IPC;
`stoat-rt` supplies the versioned syscall wrappers and userspace allocator. No
application surface maps the physical framebuffer or kernel compositor memory.
Presentation copies bounded rectangles into an owned server surface. Ownership,
dimensions, stride, format and user mappings are validated by the kernel.

The event loop handles resize/focus/key/pointer/close events, title changes and
periodic application timers. It blocks in GUI_WAIT between events. A rejected
close uses WINDOW_CANCEL_CLOSE so the compositor does not mistake a dirty
document dialog for an unresponsive application. Exiting or faulting reclaims
the process's windows, memory and queued events.

Notes retains cursor navigation, mouse selection, copy/cut/paste, undo/redo,
path-based open/save and dirty indication. Closing a dirty document displays
Save, Discard and Cancel, with S, D and Escape shortcuts. Save errors leave the
document open. Files retains history, location editing, navigation, creation,
deletion, metadata and bounded text/binary previews. Its status identifies the
owning mount as persistent disk or volatile RAM. Ctrl+R renames the selection;
Ctrl+A replaces the proposed name. Existing F2 creates a folder, Ctrl+N creates
a file, F5 refreshes, Ctrl+L edits the location, and Enter opens the selection.

Terminal retains command editing/history, completion, scrollback, redirection,
filesystem commands and real process launch/kill/input operations. `mv` uses
filesystem rename, including directories. `df [path]` reports live mount capacity
and persistence through STAT. `sync` explicitly flushes filesystem/device
buffers. CPU, memory, display, boot, clock, mount and kernel-log information comes
from `/sys` through normal userspace file calls. These commands are shell
builtins; `run /path/to/program.elf` starts an independent executable.

Whole-file shell operations are limited to 16 MiB per call chain; Notes accepts
up to 1 MiB. Large saves stage a sibling `.stoat-save-PID` file in 64 KiB chunks
and rename it into place after all writes succeed, then sync. The original file
is preserved on staging failure. A killed process can leave a staging file, which
can be removed using Files or Terminal. These application semantics do not claim
power-loss consistency for the filesystem or disk device. Directory listing is
currently bounded by the 64 KiB syscall transfer limit (240 records); oversized
listings return an error rather than silently omitting entries.

Settings reads the desktop settings through SETTINGS_GET and submits a change
with SETTINGS_SET (it alone holds the `SETTINGS` capability). The desktop applies
it, stores `/home/stoat/stoat-desktop.conf` 500 ms after the last change (and before
any shutdown or reboot), and announces the new revision to every window, which
re-reads the settings and repaints: an accent change reaches already-open
applications without restarting them. Applications that are not allowed to change
settings roll back a refused change locally. A cursor-shape protocol is not
implemented: pointer shapes are chosen by the shell.

About displays only what `/sys` reports (version, build profile and target, boot,
CPU, memory, heap, display, uptime, storage) and does not call into the kernel.

Processes is built from StoatUI controls. It lists every process with PID,
name, scheduler state in words, parent, private memory and context switches,
refreshed every 500 ms; the selection follows the process rather than the row.
Delete or the End Process button ends the selected process; Ctrl+R or the Start
Status Worker button starts `/bin/stoat-status.elf` as its own child and selects
it; a line typed in the field and Enter goes to the selected process's stdin.
Ending or sending to a process that is not its own child is refused by the kernel
unless it was granted `KILL_ANY`, and the message says why. Messages that
graphical processes publish with GUI_TEXT appear below the table. Closing it ends
the workers it started.

Build and exercise the full boot image with the repository `cargo xtask` tooling.
Host checks for the shared application layer can be run separately:

```powershell
cargo test -p stoat-client-apps
cargo check -p stoat-userspace --target x86_64-unknown-none --bin stoat-notes --bin stoat-files --bin stoat-terminal
```

Host tests validate editor close/cancel/discard behavior and clipped dialog
rendering. They do not prove Ring 3 execution or persistence; see the integration
validation document and QEMU logs for those results.
