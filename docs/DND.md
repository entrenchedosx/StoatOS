# Cross-window drag and drop: the 2.3.2 investigation

The `interactions` scenario failed intermittently in its cross-window section (about 7 of 30 runs
before 2.3.2, and more after the first harness changes). This page records what was found, what
was fixed, and how it is tested.

## How a cross-window drag runs

1. The source Files window (a separate Ring 3 process) sees a pointer move with the button held
   and calls `DRAG_BEGIN`. The kernel (`kernel/src/drag.rs`) now owns the payload.
2. From then on the window manager (`kernel/src/wm/mod.rs`, `handle_drag_pointer`) routes the
   pointer: it hit-tests the topmost window under the pointer, sends `DRAG_ENTER` / `DRAG_OVER` /
   `DRAG_LEAVE` to it, and keeps the pointer captured until release.
3. On release over a window it sends `DROP` to that window and `DRAG_END` to the source.
4. The destination (another process) reads the payload with `DRAG_GET`, performs the move or
   copy on the VFS, and re-lists.

## Diagnostics

Every drag logs `dnd:` lines (bounded: a few per drag):

* `#N begin source=<handle> ... left_down=<bool> pointer=(x, y)`; `LATE` is appended when the
  button was already up when the source began the drag;
* `#N target window=<id> local=... stack=[id@x,y WxH, ...]` when the pointer enters a window,
  with the stacking order bottom to top;
* `#N release at (x, y) target=... source=... stack=[...]`;
* `#N DROP delivered to window <id> at (x, y)`;
* `#N destination <handle> finished handling the drop`;
* `#N DRAG_END to source window <id>: <reason>`;
* `begin refused: a drag is already live` if a drag never ended.

The Files app's own lines (`files: moved ...`, `files: external drop ...`, `files: listed ...`)
give the filesystem result and what each window shows afterwards.

## What the failures were

Hypotheses checked against the logs (`cargo xtask dnd`, 12 rounds, before the fix: 3 failed):

| Candidate cause | Result |
| --- | --- |
| Wrong z-order or the target window not selected | Not the cause. Every failed round shows the right stack, `target window=<destination>`, `DROP delivered` to it. |
| Pointer capture lost or the drag refused | Not the cause. 0 `begin refused` lines. |
| Source drag begun after the button was released | Not observed. Every `begin` had `left_down=true` (24 rounds, paced and flick). The code path that would handle it was written speculatively and then removed again because nothing exercised it; the `LATE` marker stays so that it is recorded if it ever happens. |
| Events arriving late / a test sending the next step too early | Partly: see below. |
| Geometry clamping | The earlier 2.3.1 `drag_window_to` fix is correct; windows end where the test asked. |
| **Stale source listing after the move (a desktop defect)** | **The cause.** |

**Root cause.** The desktop sent `DRAG_END` to the source immediately after queueing `DROP` for the
destination. The destination is another process that performs the rename later. The source
re-listed its folder on a tick after `DRAG_END` (a one-shot "refresh later" flag), and that tick can
run before the destination has renamed the file. In the failing rounds the log shows, for example:

```
61.0917 dnd: #3 DROP delivered to window 3
61.0930 files: listed /home/stoat/dnd-src (10 items): f02.txt, f03.txt, ...   <- source re-lists: still has f02.txt
61.1094 files: moved /home/stoat/dnd-src/f02.txt to /home/stoat/dnd-dst/f02.txt  <- the move happens 16 ms later
```

The file was moved, but the source window kept showing it until something else refreshed it: a
user-visible defect, and the reason the test sometimes saw the old listing. The old code's own
comment named the race and answered it with "refresh on a later turn", i.e. a delay.

**Fix.** The window manager now holds `DRAG_END` until the destination reports it finished the
drop. "Finished" is observed, with no new system call: the client handles events one at a time, so
after the kernel hands it `DROP`, the client's *next* event read (`WINDOW_EVENT`) proves its handler
returned. If a destination never reads again, the source gets `DRAG_END` after 1500 ms and the log
says so; a new drag starting also releases it. The source refreshes immediately on `DRAG_END`; the
deferred-refresh flag is gone.

## Test layout

`interactions` section G used two overlapping windows (the destination at x=600 over the source's
right part). It now places the destination directly right of the source (x = source right edge + 2,
so the windows do not overlap) and checks that, then moves the destination back to x=600 before
the Size-header checks, whose coordinates assume that position. The "source file removed" check
waits for the source window to list a folder without the file; previously it took the first listing
after the drag, which is exactly the stale one.

`cargo xtask dnd` is the permanent regression test: two non-overlapping Files windows,
`STOATOS_DND_ROUNDS` rounds (default 12) alternating a paced drag and a flick (press, move,
release with no pause), every wait on guest state. It writes its result and captures under
`build/validation/`. Passing rounds are a sample, not a guarantee.

## Correction to the 2.3.1 notes

`docs/VALIDATION.md` (2.3.1) said the flake came from the destination window overlapping the source and from the click
raising the source over it, and that moving the destination off the source broke the later Size-header step. The logs
above show the stacking order and target selection were correct in every failed round, so the overlap was not the cause;
the destination can sit directly to the right of the source (it runs off the right edge, which is allowed), and the
Size-header step only needs the window moved back to x=600 first, which the test now does explicitly.
