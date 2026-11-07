# Native userspace applications

Tiger Terminal, Tiger Files and Tiger Notes are separately linked Rust ELF64
executables: `/bin/tiger-terminal.elf`, `/bin/tiger-files.elf` and
`/bin/tiger-notes.elf`. The desktop launcher starts each as a separate Ring 3
process. The source for their rendering, command editor, text editor and file
browser is shared with the temporary kernel compatibility implementations through
Rust path modules in `crates/tiger-client-apps/src/apps/mod.rs`.

`tiger-client-apps` supplies the application event loop and service facade;
`tiger-ui` supplies private ARGB surfaces, widgets, typography and window IPC;
`tiger-rt` supplies the versioned syscall wrappers and userspace allocator. No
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
up to 1 MiB. Large saves stage a sibling `.tiger-save-PID` file in 64 KiB chunks
and rename it into place after all writes succeed, then sync. The original file
is preserved on staging failure. A killed process can leave a staging file, which
can be removed using Files or Terminal. These application semantics do not claim
power-loss consistency for the filesystem or disk device. Directory listing is
currently bounded by the 64 KiB syscall transfer limit (240 records); oversized
listings return an error rather than silently omitting entries.

Settings, About and Processes retain kernel compatibility implementations.
Application settings are loaded at launch from `/home/tiger/tiger-desktop.conf`;
live theme broadcasts and a cursor-shape protocol are not implemented yet.

Build and exercise the full boot image with the repository `cargo xtask` tooling.
Host checks for the shared application layer can be run separately:

```powershell
cargo test -p tiger-client-apps
cargo check -p tiger-userspace --target x86_64-unknown-none --bin tiger-notes --bin tiger-files --bin tiger-terminal
```

Host tests validate editor close/cancel/discard behavior and clipped dialog
rendering. They do not prove Ring 3 execution or persistence; see the integration
validation document and QEMU logs for those results.
