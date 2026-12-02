# Desktop and userspace integration

The compositor, window manager, launcher, taskbar, shortcuts, cursor and input
paths are kernel components running in the desktop task. The built-in windowed
applications run as isolated Ring 3 processes by default; the original
kernel-hosted versions are kept behind the `legacy-desktop` build (`--legacy`)
as a compatibility mode and are never presented as isolated. The shell paints
each process's window from a validated copy of its private surface and forwards
input and focus to it.

## Processes

Open it from the launcher or enter `open processes` in Terminal. It is a
Ring 3 StoatUI application; see [USER_APPS.md](USER_APPS.md) for its behaviour.
`/bin/stoat-status.elf` is the small worker it can start; the worker publishes text
with `GUI_TEXT` and reads its stdin queue, which is limited to 255 bytes plus a
newline.

## Notifications

Events the user should know about are shown as cards above the taskbar, newest
nearest the taskbar: a graphical process that exits abnormally, an application that
ignores a close request for a second and is stopped, an application that cannot be
launched. Four cards are visible at most, each stays six seconds or until clicked,
and an identical message is folded into one card with a repeat count. Queue policy
is the host-tested `stoat_util::notices` model; the painter is
`kernel/src/desktop/toast.rs`.

## Cross-window file drag and drop

File drags are coordinated by the kernel, not by sharing application pointers.
A source calls `DRAG_BEGIN` with its window, a `STOAT-FILES/1` payload and the
copy/move flag. The kernel validates the source window, operation, 64 KiB bound,
path count (128), path length (2048), absolute-path spelling and absence of
control characters or `.`/`..` components, then owns a copy of the payload. The
window manager captures the pointer, hit-tests the topmost client window and
delivers `DRAG_ENTER`, `DRAG_OVER`, `DRAG_LEAVE`, `DROP` and `DRAG_END` events.
Only the selected destination window may read the payload, through `DRAG_GET`.
No userspace pointer or capability is transferred.

The destination performs the actual VFS operation so its own capability checks
apply again at drop time. Name collisions, self/descendant folder drops, stale
sources, missing destinations and paths outside the writable policy are
rejected. Files reports the per-item result; a multi-file move is not atomic and
a partial move is shown as such. A cut clipboard entry is consumed only after a
complete paste. A source that disappears, Escape, a closed destination or an
invalid target clears the drag and pointer capture.

Files accepts cross-window drops into its folder rows. The desktop accepts
Files payloads over a desktop folder or the desktop background, with a
highlighted valid target and no change to the VFS for an invalid drop. Dragging a
desktop shortcut into Files is not implemented; desktop shortcuts currently
reposition without starting a file transfer. Multiple paths are supported by the
protocol, but only the single-path cross-window paths have QEMU coverage.

## System clipboard

The shell owns one 64 KiB clipboard. Text is stored as UTF-8; file selections use
the same typed `STOAT-FILES/1` line format as drag payloads. Malformed or foreign
file text is rejected instead of being interpreted as a path. The clipboard is
copied into kernel memory, so it remains readable after the source window exits.
File references are revalidated and permission-checked when pasted, and stale cut
metadata is cleared after a successful cut paste. All processes can read the
clipboard; there is one user session and no per-user clipboard isolation.

## Tooltips, hover and cursors

Tooltips are delayed, focus-neutral and painted by the shell or application in a
reusable widget. The card is clamped to the display and disappears on pointer
leave, click, menu opening, target replacement or window destruction. The shell
provides tooltips for desktop application/file icons, taskbar buttons and window
control buttons; Files provides delayed tooltips for its toolbar and sort
headers. Pressed, hovered, focused, selected and disabled states use the shared
StoatUI widgets.

The cursor set contains Arrow, Hand, IBeam, horizontal/vertical/both diagonal
resizes, Move, Drag, Copy, Forbidden and Busy sprites. The window manager chooses
from the window edge/title/button hit-test, the application's control hit-test or
the active drag (valid, copy or forbidden). Drop settling briefly shows Busy.
Cursor changes damage only the old and new cursor rectangles.

## Shell visual language

The shell draws one coherent identity rather than a neutral window manager with
themed controls. The procedural wallpapers in `kernel/src/ui/wallpaper.rs` share
a five-ridge silhouette and 1000-unit design space, interpolated with a raised
cosine so the same artwork stays smooth from a 150px Settings thumbnail to a
full display. Forest, Winter, Midnight and Dunes vary the light: a low sun or
moon with layered glow, horizon haze, a mist bank and five receding ridges.
Midnight adds stars, Forest adds translucent aurora ribbons tinted by the
selected accent, and Coast remains the embedded photographic asset. The
Settings previews are rendered once per card size/accent and cached; changing
the accent updates the shell wallpaper without a restart.

Shell motion lives in `kernel/src/ui/motion.rs` (`OVERLAY_OPEN`, `DOCK_FOLLOW`,
`DOCK_BOUNCE`, `TOOLTIP_DELAY_MS`, `OVERLAY_SHADOW`); window open, close, focus,
minimise and geometry motion stay in `wm/motion.rs` because they are window
state. Menus, tooltips and the launcher share one opening spring instead of
private constants, and all of them honour Reduce animations. The dock's slots
are built into a fixed `1 + MAX_PINS + 16` array on every step and paint, so
pointer motion and damage repaints do not allocate. A small accent mark in the
panel, a real launcher search field with a keyboard hint and empty state, and
the wallpaper descriptor in Settings make the current context and the effect of
a choice visible without adding decorative controls that do nothing.

## Capability status

| Area | Status | Evidence / limit |
| --- | --- | --- |
| Files A → Files B move and Ctrl-copy | WORKING | real pointer drag across two Ring 3 Files windows, VFS checks and reboot persistence |
| Files → Files central clipboard | WORKING | copy, cut and paste across two Files windows; cut consumed only after a complete paste |
| Files → desktop folder drop | PARTIAL | implemented with target highlights and collision checks; no dedicated QEMU scenario |
| Desktop shortcut → Files | NOT IMPLEMENTED | desktop icon drags still only reposition |
| Multi-path cross-window drag | PARTIAL | protocol and implementation support it; driver coverage moves one path at a time |
| Tooltips | PARTIAL | taskbar, desktop icon and window-control show/hide/delay verified; other controls are not pointer-tested in QEMU |
| Cursor variants | PARTIAL | all sprites and hit-test routing implemented; no QEMU assertion of the rendered cursor shape |
| Files sorting | WORKING | Name/Type/Size, ascending/descending; real header clicks verified. Modification time is unavailable in `DirEntry` |
| Files tabs | WORKING | per-tab folder, selection, scroll and back/forward history; Ctrl+T/W/Tab/Shift+Tab/Shift+T and visible +, close and reopen controls are driven by `cargo xtask ux` T2–T9 |
| Files mounted file systems | WORKING | sidebar rows are rebuilt from `/sys/mounts`, show the real path and navigate through the normal VFS; `cargo xtask ux` T0–T1 enters every mount present in the VM. No removable media is attached, and F5 (not hot-plug) refreshes the list |
| Desktop icon positions and New Folder | WORKING | pointer drag, VFS-backed folder and reboot persistence verified |
| Files Trash, restore and Empty Trash | WORKING | Delete moves to `/home/stoat/.Trash`; Ctrl+Z and the Trash page restore without overwriting; permanent deletion and Empty Trash require confirmation; `cargo xtask ux` covers the first and second boot |

## Not yet done

Desktop-shortcut-initiated file transfers, Files thumbnails, modification-time
sorting (the VFS `DirEntry` has no timestamp), removable-media mount/unmount and
pointer-driven QEMU assertions for every cursor shape remain open. The
`ContextMenu` control is used by Files, but other applications still have
limited pointer-driven coverage.

## File associations

Opening a file from Files (Enter or double-click) uses
`stoat_util::assoc` (host-tested): `.elf` runs as a process, known text types
(`txt md log conf toml json rs py ...`) open in Notes, `.zip` opens the Archive
window (list and extract; bounded stored/DEFLATE reader), `.png`/`.jpg`/`.jpeg`/
`.bmp` open the unprivileged Image Viewer, and `.pdf` opens the unprivileged PDF
Reader. `.csv` opens in StoatSheet, the real spreadsheet editor hosted by the
unprivileged Notes process. Known binary types such as `.img` report that no
application is associated. Anything else is decided from the first 512 bytes
(text opens in Notes, binary is declined). Files also creates a stored ZIP from
a selection with `Ctrl+Shift+A` or the context menu. The Terminal's
`image <path>` command uses the same `assoc::is_image_name` predicate, so
opening by path and double-clicking take the same association decision. A real
8x8 PNG, a real 32x24 JPEG, a BMP and a two-page PDF are exercised by `cargo
xtask ux`; the viewer fits by default, uses `+`/`-` to zoom, `1` for 100%, `0`
to reset and Left/Right to move through the folder. JPEG is baseline sequential
only; progressive/arithmetic/CMYK files are refused with an error, and the PDF
reader reports its documented subset limits instead of pretending to render
them. The same UX run saves a CSV from StoatSheet, double-clicks it in Files,
and checks the reopened computed and error values.
smoke02 checks the declined case through the real Files window; `cargo xtask ux`
exercises the complete archive workflow.

## Terminal and Files

| Action | Command or shortcut |
| --- | --- |
| Inspect process state | `ps` |
| Launch a standalone executable | `run /bin/worker-a.elf` |
| Terminate a process | `kill PID` |
| Send a newline-terminated stdin message | `send PID Hello` |
| Open the process adapter | `open processes` |
| Edit the Files location bar | Ctrl+L, or click the location bar |
| New / close / switch Files tab | Ctrl+T / Ctrl+W / Ctrl+Tab or Ctrl+Shift+Tab |
| Reopen the last closed Files tab | Ctrl+Shift+T, or the circular-arrow button in the tab strip |
| Browse a mounted file system | Click its row under File systems; F5 rescans `/sys/mounts` |
| Navigate backward / forward | Alt+Left / Alt+Right |
| Navigate to the parent folder | Alt+Up, or Backspace in the file list |
| Launch an ELF from Files | Select a `.elf` file and press Enter, or double-click |
| Sort Files | Click Name, Type or Size; click the active header again to reverse |
| Move/copy files between Files windows | Drag a selection; hold Ctrl to copy |
| Clipboard | Ctrl+C / Ctrl+X / Ctrl+V, or the context menu |
| Open a picture | Double-click a `.png`/`.bmp`, or `image <path>` in the Terminal |
| Image fit / 100% / zoom | `0` / `1` / `+` and `-` (or the toolbar) |
| Previous / next picture | Left / Right, or PageUp / PageDown |

The location bar supports caret navigation, selection of the entire path, and
clipboard copy/paste. It accepts absolute paths and paths relative to the current
folder. Navigation history retains at most 64 entries per tab. A tab keeps its
own folder, selection, scroll and history; up to eight tabs can be open and the
last sixteen closed tabs can be reopened. The File systems section is read from
the kernel's mount table and omits a point that the unprivileged process cannot
list. Launch and input errors appear in the originating application instead of
silently succeeding.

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

Desktop settings are stored in `/home/stoat/stoat-desktop.conf`, alongside the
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
