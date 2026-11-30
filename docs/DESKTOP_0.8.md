# Desktop usability work (0.8)

This release does not add a subsystem. It audits what a person actually runs into when they use the
desktop (Terminal, Files, Notes, Processes, the window manager and the keyboard) and fixes the defects
found. Every row below was found by reading the real code paths and by driving the real guest through
emulated PS/2 hardware (`cargo xtask ux`), not from the earlier documentation.

Status words: **FIXED** (changed and exercised in the guest or by a host test, evidence named),
**PARTIAL**, **UNVERIFIED**, **NOT IMPLEMENTED**.

## Audit: what was wrong

| # | Sev | Issue | Reproduction | Root cause | Result |
|---|---|---|---|---|---|
| 1 | P1 | Notes: **Open replaced the document and discarded unsaved edits with no warning** | type text, Ctrl+O, a path, Enter | `open_path` replaced the buffer without looking at `is_modified` | **FIXED**: the first press warns, the second opens (guest check E3) |
| 2 | P1 | Notes: **New, then Save, overwrote the previous file** | open a.txt, Ctrl+N, type, Ctrl+S | `new_document` cleared the file but left the old path in the path box, so Save wrote to it | **FIXED**: New resets the path; saving under another existing name asks first; saving to a folder says so (host tests `a_new_document_forgets_the_old_file_name`, `unsaved_changes_are_not_replaced_by_one_press_of_new`; guest A3/A5) |
| 3 | P1 | Notes: undo removed one **letter** at a time, with only 64 steps | type a sentence, Ctrl+Z | every keystroke pushed a full buffer snapshot | **FIXED**: typing and runs of Backspace/Delete group into word-sized steps (guest A2 `undo: 17 bytes`; 4 host tests) |
| 4 | P1 | Files: **F2 created a folder and Ctrl+N created a file**, while the context menu advertised "Rename F2" and "New folder Ctrl+N" | press F2 on a file | key table disagreed with the menu | **FIXED**: F2 renames, Ctrl+N makes a folder, Ctrl+Shift+N a text file (guest B2-B4; two older tests had encoded the wrong bindings and were corrected) |
| 5 | P1 | Files: copy, paste into the **same folder did nothing** yet reported a green "Pasted 0 item(s)"; a name clash elsewhere failed | Ctrl+C, Ctrl+V in one folder | the paste loop skipped `destination == source`; clashes were errors | **FIXED**: a taken name gets " copy" / " copy 2"; a folder is refused as a paste target inside itself (guest B11); a cut into its own folder says "Already in this folder" (implemented, **not exercised**); guest B5 and B6 cover the copy cases |
| 6 | P2 | Files: no Duplicate, no "New text file" menu entry; the name box accepted only typing at the end | right-click a file | missing features; the naming field was a bare `String` | **FIXED**: Duplicate (Ctrl+D), New text file, and a real editor in the name box (caret, Delete, Home/End, paste, whole name selected so typing replaces); the box offers a free default name (guest B3, B6) |
| 7 | P1 | Terminal: **programs ran synchronously**. The window froze for the program's whole life (10 s limit), there was no way to answer a prompt, no Ctrl+C, and a program's error output was invisible | `c-greet`-style program | `process::exec` read the output pipe in a loop inside the key handler; stderr was left on the serial console | **FIXED**: foreground jobs polled from the event loop; the keyboard feeds the program's standard input; Ctrl+D ends input, Ctrl+C ends the program; stderr joins the output (guest D10, D11) |
| 8 | P1 | Terminal: no variables, no `$?`, no `~`; completion knew only builtins | `echo $HOME` | no expansion in the parser | **FIXED**: `$NAME`, `${NAME}`, `$?`, leading `~`, `export`/`unset`/`env`/`which`, environment passed to programs, Tab completes installed programs (guest D5-D7 and 2 host tests cover variables; program-name completion at D14) |
| 9 | P2 | Terminal: running a `.c` file or a text file gave a bare "spawn failed" | type `/tmp/ux.c` | any file counted as a program | **FIXED**: only ELF files run; source files get an explanation that TigerOS cannot compile C (guest D12) |
| 10 | P1 | Window manager: **Alt+Tab went to the oldest window**, never to a minimised one, with no reverse | open three windows, Alt+Tab | it rotated the stack bottom-to-top | **FIXED**: first press goes to the previous window; Tab again while Alt is held walks the list; Shift reverses (guest C1-C3; that minimised windows are included is implemented but **not exercised**) |
| 11 | P1 | Window manager: no snapping, no Super shortcuts, no show-desktop, **no top-edge resize**, a maximised window could not be dragged back | try them | not implemented | **FIXED**: Super+Left/Right/Up/Down, Super+D, edge snap with an outline, dragging a snapped or maximised window restores it under the pointer, resize from the top edge and both top corners (guest C4-C13) |
| 12 | P2 | Super toggled the launcher **on press**, so no Super chord could exist | n/a | one handler | **FIXED**: a tap toggles on release; chords never open it (guest C7, C8) |
| 13 | P2 | Closing the launcher with Escape left the taskbar button looking pressed and logged nothing | open launcher, Escape | only the toggle path repainted | **FIXED** (guest C8) |
| 14 | P1 | Processes: **End Process killed at once** | select a row, Delete | no confirmation step | **FIXED**: the first press asks, the second ends; selecting another row cancels (smoke02's Processes step now presses twice) |
| 15 | P2 | Notes: Shift+click did not extend, no triple click, no right-click menu, selecting past the edge did not scroll, the path box had no select-all or clipboard | try them | each was never written | **FIXED** except two parts: the menu opens and dismisses (guest A6), double click selects a word, triple click a line and Shift+click extends (A7-A9, by the number of bytes copied); drag auto-scroll and the path box's clipboard keys are **UNVERIFIED** (no test drives them) |
| 16 | P2 | Applications could not post notifications; a failed save or a finished background program was silent | save onto a full disk | no ABI | **FIXED**: ABI 1.3 `NOTIFY` (call 89); used for a failed save, a failed file operation, a program that ends while the Terminal is in the background, and a storage reset (guest D13) |
| 17 | P3 | Pre-existing: the kernel did not pass Clippy `-D warnings` (dead code and four lints in the networking commit) | `cargo clippy -p tiger-kernel` | not run when that commit was made | **FIXED**, no behaviour change |

## What changed, by area

**Window management** (`kernel/src/wm/`, `kernel/src/desktop/mod.rs`). `Edges` gained `top`. A window may be
`Normal`, `Maximized`, `Minimized` and, orthogonally, snapped to the left or right half (`snap`), keeping the
geometry to return to. Dragging a title bar into the left, right or top screen edge shows an outline and snaps or
maximises on release. Pressing the title of a maximised or snapped window does nothing until the pointer has
moved six pixels, then the window returns to its old size under the pointer and the drag continues (the same
"pull" Windows and GNOME use). Alt+Tab keeps a snapshot of the stacking order for as long as Alt is held. Super is
handled by the desktop itself and never reaches an application. When the window under an active grab disappears
the grab and its outline are dropped. Geometry changes are logged as `wm: window N now at (x, y) WxH` so the test
harness can replay them.

**Input and text.** The modifier state a client sees is unchanged (the decoder already tracked held keys). Notes
tracks Shift itself for clicks and clears it, the selection state and any open menu when it loses focus. The
undo model is still the whole-buffer snapshot of `TextHistory`, now with `record_merged`. Files' name box and
location box and Notes' path box have the same keys (caret, Home/End, Delete, select-all, copy, paste); they are
still three separate implementations over `LineEditor` or a `Vec<char>`, **PARTIAL** against the goal of one
shared control (see Remaining).

**Files** (`kernel/src/apps/files.rs`). Bindings and menu agree. `unique_name` derives "name copy.ext". A folder is
refused as the target of a paste into itself. Errors of a delete, paste or duplicate also raise a notification.

**Notes** (`kernel/src/apps/notes.rs`). Data-loss fixes (rows 1 and 2), undo grouping, Shift+click, triple click, drag
auto-scroll, right-click menu (Undo, Redo, Cut, Copy, Paste, Select all, each enabled only when it applies),
Ctrl+Shift+S as Save As, and a save that fails raises a notification.

**Terminal** (`kernel/src/apps/terminal/`, `crates/tiger-client-apps/src/process.rs`). A `Job` owns the pipeline's
descriptors. `start_job` spawns every stage with standard error joined to the output pipe and the first stage's
standard input either a file (`<`) or a pipe the Terminal writes. The event loop polls at 25 ms while a job runs and
530 ms (the caret blink) otherwise. While a program runs, typed lines are echoed locally, sent to it on Enter, and
the program's unfinished last line is shown as the prompt (so `printf("Name? ")` appears before the answer). The
shell is still the same small parser: no `;`, `&&`, globbing or job control, and `2>file` is refused with an
explanation because error output is merged, not separate (`2>&1` is accepted).

**Processes.** Confirmation (row 14).

**Notifications.** ABI 1.3 (see [ABI.md](ABI.md#abi-13-notify)). `App::take_notice` lets an application hand a
notice to whoever dispatches its events, so notices do not have to be threaded through every function.

## Evidence

Everything in the table above marked "guest" is a line the guest wrote to its serial console while the host
injected keys and pointer events through QEMU's QMP. `cargo xtask ux` drives six workflows
(A text editing, B file management, C multitasking, D terminal, E failure recovery, F input stress), powers the
machine off, boots a second machine from the same disk and checks what persisted. Screenshots are kept in
`build/validation/<run>/screenshots/` as evidence but no check is made from pixels alone.
See [VALIDATION.md](VALIDATION.md#desktop-usability-08-9-november-2026) for the run, its counts and the measurements.

## Remaining problems (not fixed in this release)

* **Terminal output cannot be selected or copied** (there is no selection model in the Terminal); only the
  command line can be pasted into. NOT IMPLEMENTED.
* **Notes has no word wrap** (horizontal scroll) and edits whole-file only. NOT IMPLEMENTED.
* **Windows are translucent**, so an overlapping window's text shows faintly through another one (visible in the
  snapped-window screenshot). That is the existing visual design; it hurts legibility. P3, not changed.
* **No shared text-field control.** Files, Notes and the Terminal each own their editing code (rows above made them
  agree, not share). PARTIAL.
* **Alt+Tab has no on-screen switcher**, only the focus change and title-bar highlight. The Files window has no
  breadcrumb bar or type-ahead search.
* **`cp` and `mv` in the Terminal overwrite a destination file** without asking (as POSIX does); the Files
  application never does.
* **No log-out**: there is no session management, so the launcher offers only Shut down and Restart (both real).
* **Dialog focus**: Notes' close dialog and Files' properties card are drawn inside their windows; there are no
  separate modal windows, so "a dialog stays with its parent" holds by construction rather than by a modal-dialog
  protocol.
* **Settings** still has only five controls (accent, wallpaper, clock, desktop icons, pointer speed); all five are
  real and persistent, but keyboard-only operation of the Settings window is limited.
* Timings were measured under TCG emulation only (no WHPX access in this environment); see VALIDATION.md.
