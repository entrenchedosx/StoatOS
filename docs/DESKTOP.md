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

## Design tokens and motion

`kernel/src/ui/theme.rs` is the single token surface for the shell, the
launcher and every bundled application. `crates/stoat-ui/src/ui/mod.rs` includes
the same source for Ring 3 apps, so changing a colour, radius or timing here
changes both dialects at once:

| Module | Owns |
| --- | --- |
| `theme::palette` | Semantic light/dark roles (`surface`, `surface_sunken`, `text`, `border`, `danger`, `selection`, …) and terminal colours. Never hard-code a surface colour in an app. |
| `theme::Theme` | The user's accent and the derived `accent_hi`, `accent_lo` and `on_accent` colours. |
| `theme::Fonts` | Type roles: `TITLE`, `SECTION`, `LABEL`, `STRONG`, `BODY`, `SMALL`, `CAPTION`, `CODE`. Sizes belong here, not in call sites. |
| `theme::metrics` | The 4-pixel spacing scale (`SPACE_1`…`SPACE_6`), radii (`RADIUS_XS`…`RADIUS_PILL`), shared control/row/menu geometry, page and dialog padding. |
| `theme::surfaces` | The glass material for a role: `WINDOW`, `PANEL`, `DOCK`, `LAUNCHER`, `MENU`, `DIALOG`, `TOOLTIP`, `NOTIFICATION`. |
| `theme::elevation` | Shadow strength levels and the overlay shadow reach that damage must cover. |

Shell components and the bundled Files, Notes, Settings, Help, Terminal,
StoatSheet, Processes and launcher surfaces consume those roles; their private
colour, radius, padding and font-size constants have been deleted. A new app
should start from `surfaces`, `metrics` and `Fonts` rather than inventing a
palette. This is intentionally a token module, not a UI framework.

`kernel/src/ui/motion.rs` is the one motion vocabulary:

| Token | Use |
| --- | --- |
| `OVERLAY_OPEN` | Menus, launcher and tooltips entering or leaving. |
| `DOCK_FOLLOW` / `DOCK_BOUNCE` | Dock magnification and launch acknowledgement. |
| `TOOLTIP_DELAY_MS` | Hover delay before a tooltip is revealed. |
| `TOAST_SLIDE_MS` | Notification card slide. |
| `window::{OPEN, APPEAR, CLOSE, FOCUS, LIFT, MINIMIZE, GEOMETRY, MAXIMIZE, RESTORE}` | Window chrome; consumed by `wm/motion.rs`, which keeps the dedicated `WindowAnim` model and re-exports these as `wm::motion::cfg`. `WINDOW_*_BUDGET_FRAMES` bound the same lifecycle at 60 Hz. |

`enter(reduced)` starts an entering spring and `retarget(spring, target,
reduced)` changes one mid-flight. They are the only supported ways to start or
redirect a token-driven transition, because they are where reduced motion is
honoured.

### Reduced-motion contract

Reduce animations is stored by the existing Settings model and applied through
`Desktop::apply_settings`. Turning it on snaps the live menu, tooltip and
launcher springs, asks the taskbar to snap dock magnification and bounce, and
calls `WindowManager::set_reduce_motion(true)`, which settles every opening,
closing, focusing, lifted, minimised and geometry-animating window and closing
ghost. Turning it off restores normal springs. New motion code must use
`motion::enter`/`motion::retarget` (or the window manager's `WindowAnim`) and
must not advance a frame after the setting changes merely to reach rest.

The window manager selects `MAXIMIZE` or `RESTORE` from the old and new
`WindowState` in `place_with`; the same tokens govern a title-bar double-click,
a Super+Up/Super+Down shortcut, a snap and a taskbar action. Close, minimize and
show-desktop leave a receding glass ghost animated by `CLOSE`/`MINIMIZE`, so the
destination of a disappearing window stays legible. The reduced-motion QEMU
check maximises, restores and minimises a live Settings window and asserts that
no window animation frame ran.

### Identity, empty states and discoverability

Boot, the desktop shell, window chrome, the launcher, the dock and every
bundled application use `theme::chrome`, `theme::syntax`, `palette`, `Fonts`,
`metrics`, `surfaces` and the user's accent. `chrome` owns the window-control
colours and the boot/panic ink; `syntax` owns semantic code colours. A surface
that needs a new colour, radius or type size adds a token here instead of a
private constant.

Empty, loading and error surfaces use `widgets::empty_state` (a raised card, an
accent rule, a short title and one line of guidance) instead of a blank region.
Files, Processes, Help, the Image/PDF viewer, Code's compatibility page and the
external-app placeholder share it. Keyboard focus uses `widgets::focus_ring`,
which draws the two-pixel accent ring at the control's radius.

F1 opens Help filtered to **Desktop shortcuts** from any desktop state; the
desktop context menu contains the same **Keyboard shortcuts** entry, and Help's
shortcut topic names F1. The desktop-menu entry, the F1 route and the visible
focus ring are part of the `cargo xtask ux` gate.

### Responsiveness budgets

The compositor wraps a repaint in the lock-free kernel heap counter. Once every
window and spring is at rest it reports `desktop: paint budget settled` at the
12th, 20th, 40th, 60th and 80th shell-only repaint, split into `backdrop`,
`windows`, `taskbar` and `overlays`; the gate compares the 20th and 40th and
requires **backdrop + chrome** to add no allocations between them on the final
tree. Window glass bodies are built once when a window opens and are reported
under `windows`; they are one-time construction, not per-frame churn. An
earlier `paint warm-up` line is diagnostic. The shared userspace allocator has
the same counter, and the app runner reports `<App> paint budget frames=16` and
`frames=64` after three warm-up paints. The headless `cargo xtask ux` gate
requires backdrop + chrome to stay level, at least three measured applications to
stay inside **96 allocations per redraw** (the filesystem and text editors may
allocate while laying out new content; the gate bounds that cost and catches
regressions), a bounded launcher open-close-open count and the reduced-motion
settled state.

Two shared paint paths were changed to make the zero possible: `draw_text_in`
borrows a label that already fits instead of calling `ellipsize` for an owned
`String` on every control, and the polygon rasteriser keeps its edge, crossing
and row-coverage buffers on the stack (a caller polygon larger than the stack
bound falls back to the heap) instead of allocating per icon. The tray clock
formats into a fixed stack buffer rather than `format!`ing every repaint. Host
tests in `ui::motion` bound every token to a frame budget at 60 Hz, including
an open-close-open cycle, and the window-motion tests check that settling snaps
a live transition.

The dock's slots are built into a fixed `1 + MAX_PINS + 16` array on every step
and paint, so pointer motion and damage repaints do not allocate. A small accent
mark in the panel, a real launcher search field with a keyboard hint and empty
state, and the wallpaper descriptor in Settings make the current context and
the effect of a choice visible without adding decorative controls that do
nothing.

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
