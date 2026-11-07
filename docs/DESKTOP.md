# Desktop and userspace integration

The compositor, window manager, launcher, taskbar, shortcuts, cursor and input
paths are kernel components running in the desktop task. All six applications
(Terminal, Files, Notes, Settings, About, Processes) run as isolated Ring 3
processes by default; the original kernel-hosted versions are kept behind the
`legacy-desktop` build (`--legacy`) as a compatibility mode and are never
presented as isolated. The shell paints each process's window from a validated
copy of its private surface and forwards input and focus to it.

## Tiger Processes

Open it from the launcher or enter `open processes` in Tiger Terminal. It is a
Ring 3 TigerUI application; see [USER_APPS.md](USER_APPS.md) for its behaviour.
`/bin/tiger-status.elf` is the small worker it can start; the worker publishes text
with `GUI_TEXT` and reads its stdin queue, which is limited to 255 bytes plus a
newline.

## Notifications

Events the user should know about are shown as cards above the taskbar, newest
nearest the taskbar: a graphical process that exits abnormally, an application that
ignores a close request for a second and is stopped, an application that cannot be
launched. Four cards are visible at most, each stays six seconds or until clicked,
and an identical message is folded into one card with a repeat count. Queue policy
is the host-tested `tiger_util::notices` model; the painter is
`kernel/src/desktop/toast.rs`.

## Not yet done

Shared pixel surfaces, a general cursor-shape protocol, desktop and application
context menus (the `ContextMenu` control exists and is tested, but nothing opens it
yet) and drag and drop.

## File associations

Opening a file from Tiger Files (Enter or double-click) uses
`tiger_util::assoc` (host-tested): `.elf` runs as a process, known text types
(`txt md log conf toml json rs py ...`) open in Notes, known binary types (`png zip
img ...`) report that no application is associated, and anything else is decided
from the first 512 bytes (text opens in Notes, binary is declined). smoke02 checks
the declined case through the real Files window.

## Terminal and Files

| Action | Command or shortcut |
| --- | --- |
| Inspect process state | `ps` |
| Launch a standalone executable | `run /bin/worker-a.elf` |
| Terminate a process | `kill PID` |
| Send a newline-terminated stdin message | `send PID Hello` |
| Open the process adapter | `open processes` |
| Edit the Files location bar | Ctrl+L, or click the location bar |
| Navigate backward / forward | Alt+Left / Alt+Right |
| Navigate to the parent folder | Alt+Up, or Backspace in the file list |
| Launch an ELF from Files | Select a `.elf` file and press Enter, or double-click |

The location bar supports caret navigation, selection of the entire path, and
clipboard copy/paste. It accepts absolute paths and paths relative to the current
folder. Navigation history retains at most 64 entries. Launch and input errors
appear in the originating application instead of silently succeeding.

## Notes and settings

Notes supports Ctrl+Z undo, Ctrl+Y redo and Ctrl+Shift+Z redo. Each key action is
one edit, including a paste, selection replacement or auto-indented newline. The
history restores cursor and selection and correctly tracks the saved document
across undo/redo. It retains up to 64 snapshots within a 2 MiB snapshot budget;
older history is discarded when either limit is reached. The current buffer and
saved-content reference are additional memory. Opening a different file or
creating a new document resets its history.

Notes still uses the same VFS calls as Files. Documents under the mounted `/home`
therefore use persistent storage; files in volatile mounts retain their mount's
semantics. Save/open logs include a byte count and FNV-1a content hash, allowing
the integration test to compare exact contents after a new VM boot.

Desktop settings are stored in `/home/tiger/tiger-desktop.conf`, alongside the
user's documents. The active storage description appears in About and the
terminal's `about` command. Persistence depends on successfully mounting the
data device; the kernel's storage status reports a missing or failed mount.

## Validation

Portable history tests exercise multiline selection replacement, undo/redo
across a save boundary, edits after undo, no-op navigation and history limits.
The QEMU smoke scenario exercises the original desktop and adds Notes undo/redo,
userspace launch/input, the process adapter and reopening a saved document after
a complete VM restart. See `STATUS.md` for the actual run results; implementing
an interaction alone is not evidence that its end-to-end test passed.
