# Desktop and userspace integration

The original five desktop applications and compositor remain kernel components.
They run in the kernel task while isolated ELF processes run in ring 3. Their
appearance, window controls, launcher, taskbar, shortcuts and PS/2 input paths are
preserved. Tiger Processes adds the first desktop adapter for a userspace app.

## Tiger Processes

Open it from the launcher or enter `open processes` in Tiger Terminal. Its upper
pane displays scheduler metadata; its lower pane displays bounded text received
through the versioned `GUI_TEXT` syscall. `/bin/tiger-status.elf` supplies the
userspace status logic. The kernel copies and validates the message before the
desktop sees it; the desktop never follows a user pointer.

The process table refreshes every 250 ms, invalidating the window when the
snapshot changes. Up/Down and the wheel scroll the table. Ctrl+R launches another
status process. Type a line and press Enter to send it to the first process shown
in the message pane. Input is limited to 255 bytes plus a newline and goes through
the process's bounded stdin queue. Ctrl+A clears the pending line. Closing this
window terminates the processes launched by this window; independently launched
processes retain their own lifetime.

This is a text IPC adapter, not a complete userspace window system. Notes, Files,
Terminal and Settings remain trusted kernel code. Shared pixel surfaces, a general
event protocol, app-owned compositor windows and untrusted GUI rendering are
future work.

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
