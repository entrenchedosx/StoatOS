# TigerOS 0.6.1 — stability, lifetime and compositor performance

Status labels: **FIXED** (defect removed and verified by an automated check),
**PARTIAL**, **UNVERIFIED**, **UNRESOLVED**.

Starting commit: `1a03e6b`. This is an implementation record for one sustained
pass over the TigerOS 0.6 desktop; it is not a claim that the tree is bug-free.

## 1. Confirmed defects fixed

### 1.1 The compositor redrew every window's chrome on every client frame — FIXED

**Symptom.** Each application frame cost a full window-decorations repaint, so
the cost of a moving/animated client scaled with frame count rather than with
the area that actually changed.

**Root cause.** `Window::render` (`kernel/src/wm/window.rs`) computed
`paint_frame = dirty_frame || dirty_client`. A client repaint therefore redrew
the title-bar gradient (`fill_rounded_rect` over `TITLE_HEIGHT + RADIUS + 2`
rows), the application icon, the title text (including ellipsising it), three
title-button glyphs, and `stroke_rounded_rect` around the whole frame — all of
which are unchanged while only the client area changes.

**Fix.** `paint_frame` is now `dirty_frame` only. The corner mask is still
re-applied when either the frame *or* the client was repainted, because the
client rectangle reaches into the two bottom corner arcs. This is safe because
the client paint is clipped to `client_damage ∩ client_rect()` and is
translated by `client_rect().origin()`, so it can never write to the title bar,
the separator row or the one-pixel border.

**Verification.** `cargo xtask smoke02 --tcg`: 140/140 checks, including
window focus, resize, maximise/minimise, tooltips, drag/drop and the
presentation benchmark. The visual capture is unchanged (§6).

### 1.2 Every drawn icon allocated on the heap — FIXED

**Root cause.** `Grid::polygon` in `kernel/src/ui/icons.rs` built a
`Vec<(i32, i32)>` of mapped vertices for each polygon. Application icons are
drawn in every window title bar, every taskbar button, both dock pins, every
launcher row and every desktop shortcut cell, on every paint — and the mapping
happened even when the shape was clipped out entirely.

**Fix.** The mapped vertices go into a fixed 16-point stack array; polygons
longer than that are not drawn (every icon shape is a triangle or a simple
quad/hexagon, so this is slack, not a tight bound).

### 1.3 Taskbar geometry allocated and sorted on every query — FIXED

**Root cause.** `Taskbar::task_rects` collected the window ids into a `Vec`,
sorted it, and collected the result into a second `Vec`. It is called by
`hit_test` (every pointer motion), by `rect_of` (twice per hover change), by
`dock_launcher` (itself called twice per paint through `pin_rect`) and by
`paint` — so a single pointer event could perform eight heap allocations and
four sorts before anything was drawn.

**Fix.** A `TaskRects` value type holds up to `MAX_TASK_BUTTONS` (16) entries in
a fixed array and sorts a stack copy with `sort_unstable`. The window server
caps an isolated session at eight windows and the compatibility mode has six
applications, so the cap is above both; windows beyond it simply get no button.

### 1.4 Window shadows were blended one checked pixel at a time — FIXED

**Root cause.** `Canvas::draw_shadow` (`crates/tiger-gfx/src/shadow.rs`) called
`Canvas::put` per pixel: a clip `contains` test, two profile bounds checks, a
`Color` temporary for `fade`, and a general-case `blend_over`. For a 1200x760
window the visible shadow ring is roughly 86,000 pixels.

**Fix.** The row range is intersected with the visible area once, rows whose
vertical profile weight is zero are skipped wholesale, and each row writes
through `span_mut` so there is one clip decision and one blend per covered
pixel. The arithmetic is unchanged: `div255(div255(column * weight) * tint)` is
bit-for-bit what `strength_at` followed by `Color::fade` produced.

**Verification.** New host test `span_rendering_matches_the_per_pixel_strength`
recomputes the whole picture with `strength_at` + `blend_over` (including a
clipped, translated sub-canvas and the excluded interior) and asserts the two
pixel buffers are identical.

### 1.5 The idle desktop re-resolved its tooltip on every tick — FIXED

**Root cause.** `Desktop::update` called `refresh_tooltip` on every loop
iteration. The loop wakes on every 1 kHz PIT tick and on every input event, so
while the pointer was stationary over the taskbar or a desktop icon the kernel
formatted a label `String` (`format!("Launch {}", …)`, `format!("{} — {}", …)`)
and re-ran the taskbar hit test a thousand times a second to decide nothing.

**Fix.** `update` now refreshes the tooltip only while a tooltip exists, which is
exactly when the delay can elapse or the described control can disappear (for
example a window closing under the pointer). New candidates are established by
pointer movement, which was already the case.

### 1.6 Surface teardown freed thousands of frames with interrupts disabled — FIXED

**Root cause.** `memory::shared::release` decremented the reference count and,
on the last reference, freed every physical frame of the run *while holding the
shared-frame table `SpinLock`*. `SpinLock::lock` masks interrupts for the whole
guard, so closing a full-screen shared-memory window — 1920x1080x2 buffers is
about 4,000 frames — ran the whole frame-allocator loop with interrupts off. The
same path runs from `gui::owner_exit_with_status`, which is called with the
scheduler lock held.

**Fix.** The run is detached from the table under the lock (slot cleared, so no
other holder can retain or map it) and the frames are returned after the lock is
dropped. The frames cannot be reallocated before they are freed, so this cannot
race another run into the same memory.

**Verification.** `surface-probe` (invalid/foreign/stale handles, wrong-buffer
presents, 40-cycle create/destroy churn, use-after-destroy, a crashing client
and a client killed while mapped) and the six-application open/close scenario
pass in the full suite; `/sys/latency` reports the longest lock hold in §5.

## 2. Memory leaks

**No leak was found or fixed.** This is a negative result and is reported as
one. With all six isolated applications open the kernel reports the same
steady-state as the 0.6 baseline (`gui_surface_kib=15696`,
`wm_backing_kib=8485`, `process_frames_kib=11264`), and the shared-frame table
reports `shared_created`/`shared_freed` balanced after the churn probes. The
graphics resources the redesign introduced (wallpaper cache, corner masks,
shadow profiles, window surfaces) are per-window or per-desktop and are released
by the existing `Drop`/reference-count paths.

## 3. Scheduler and concurrency

Only §1.6 was changed. The compositor's banded lock holds, the sleeping mutex,
the futex path, the filesystem worker and process teardown were read but not
modified; no further defect was demonstrated, so no further change was made.

## 4. Filesystem

**No change.** The storage path (batched contiguous I/O, interrupt-driven
virtio, a sleeping filesystem worker) was not altered. The I/O timings in §5
differ from the 0.6 record but belong to a different run on the same host and
are attributed to environment variance, not to this work.

## 5. Measurements

All numbers are from `cargo xtask smoke02 --tcg` (QEMU TCG, 512 MiB, debug
profile, 1280x800) on the same host. **These are not a controlled A/B
comparison:** the 0.6 baseline figures in `docs/DESIGN_0.6.md` are single
samples from an earlier run, and the compositor figure is derived from only two
to four paints per benchmark repetition. No speedup is claimed from them.

| Metric | 0.6 baseline (run26, 1 sample) | 0.6.1 (run28, median of 3) | Range observed |
| --- | --- | --- | --- |
| Compositor time, copying window | 752 us/paint | 687 us/paint | 653–1885 us |
| Compositor time, shared + sync | 1158 us/paint | 975 us/paint | 807–996 us |
| Compositor time, shared zero-copy | 1207 us/paint | 888 us/paint | 824–929 us |
| Client frame time, copying | 5.2 ms | 4.7 ms | 4.6–4.9 ms |
| Client frame time, shared + sync | 3.0 ms | 2.4 ms | 2.3–2.5 ms |
| Client frame time, zero-copy | 1.5 ms | 1.5 ms | 1.5 ms |
| Longest lock hold, GUI benchmark | not reported | 51–93 us | — |
| Free frames, all six apps | 107118 | 109172 | — |
| Kernel heap, all six apps | 53252 KiB | 45060 KiB | — |
| Window backing store, all six apps | 8485 KiB | 8485 KiB | — |
| Client surfaces, all six apps | 15696 KiB | 15696 KiB | — |
| Input latency maximum, I/O load | 90.791 ms | 97.512 ms | — |
| Longest interrupt-off section, I/O load | 1867 us | 5333 us (syscall) / 1279 us (lock) | — |
| 16 MiB write / read | 20.762 s / 29.163 s | 5.815 s / 4.626 s | — |

The three repetitions of each presentation mode disagree by up to 2.9x within
the same run, which is larger than any difference between the two trees. The
compositor figures therefore cannot support a performance claim. What is
structurally true is that the per-client-frame chrome repaint, the per-icon
allocation and the per-query taskbar allocation no longer happen at all; that is
a property of the code path, not an inference from these timings.

The window-backing and client-surface totals are byte-identical to 0.6 because
neither the surface sizes nor the double buffering changed — §1.2 and §1.3
remove allocator traffic, not retained memory. The heap figure is lower than the
baseline but is a peak-of-session number from a different run and is not claimed
as a regression fix.

## 6. Visual regression comparison

`docs/images/premium-desktop-061.png` is an unmodified capture from
`build/validation/debug-tcg-512m-visual-disk128m-1280x720-run2`, produced by
`cargo xtask visual --tcg --resolution 1280x720` with real pointer input. It
shows the same two Ring 3 windows (Tiger Files over Tiger Terminal) on the
coastline desktop as the 0.6 baseline (`premium-desktop-06.png`). Compared side
by side the two are identical apart from the clock digit: panel, dock, active
indicator, translucency, rounded corners, shadow falloff, wallpaper sampling and
typography are unchanged. The visual run itself passed 5/5 checks
(Terminal, launcher, Files, and the composition filling the requested
framebuffer).

## 7. Regression gates actually run

| Gate | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo xtask test` (host unit tests) | pass, including the new shadow test |
| `cargo clippy -p tiger-kernel --target x86_64-unknown-none -- -D warnings` | pass |
| `cargo clippy --workspace --exclude tiger-userspace --all-targets -- -D warnings` | pass |
| `cargo clippy -p tiger-userspace --target x86_64-unknown-none -- -D warnings` | pass |
| `cargo xtask build` / `cargo xtask users` | pass |
| `cargo xtask smoke02 --tcg` | 140 checks, 0 failed |
| `cargo xtask visual --tcg --resolution 1280x720` | 5 checks, 0 failed |

**Not run in this pass:** `smoke02 --mem 128`, the legacy `smoke`, the
`interactions`, `gui-fault` and `disk-fault` suites, the three `--fault`
scenarios, the 1024x768 / 1600x900 / 1920x1080 visual matrix, and any WHPX or
physical-hardware run. The changes are shared by those paths but the evidence
for them is from the earlier 0.6 record, not from this tree. Treat them as
**UNVERIFIED** for 0.6.1.

## 8. Remaining defects and open items

* **PARTIAL — no dedicated desktop stress suite was written.** The assignment
  asked for new window/graphics/input/filesystem/memory/crash/soak stress
  scenarios. This pass reused the existing `smoke02`, `interactions`,
  `gui-fault`, `disk-fault` and `surface-probe` coverage and added one host unit
  test. A real repeated-open/close graphics stress and a bounded soak remain
  **UNRESOLVED**.
* **UNRESOLVED — no controlled before/after benchmark.** The measurement in §5
  is not an A/B and the variance is too large to conclude anything from it.
* **UNRESOLVED — occasional long interrupt-off sections under disk load.** Run28
  recorded a 5,333 us syscall section and six sections over 1 ms during the
  16 MiB load, and a 97.5 ms maximum input latency. The copied-present syscall
  still does its two copies inside the scheduler-locked call; moving the second
  copy to a worker needs a deferred result path, which is unchanged here.
* **UNRESOLVED — `shared::release` still frees frames under the caller's
  scheduler lock** when the call arrives from `owner_exit_with_status`. Only the
  shared-frame table lock was removed from that window.
* **SUSPECTED, not confirmed — accent/wallpaper change blocks the desktop.** A
  change re-renders the 1280x800 bilinear wallpaper on the desktop thread, which
  can stall input and composition for the duration. Not measured; no fix made.
* **SUSPECTED, not confirmed — per-frame `Vec` churn in the shell loop.**
  `take_damage`, `take_pending`, `take_closed` and the per-window render
  rectangles allocate small vectors each iteration. Measured as cheap when
  empty, so it was left alone rather than refactored without evidence.
* The Files, Notes, Settings, Processes and About applications were not audited
  line by line; they are exercised by the full suite and by the visual run.
* No leak, corruption or crash was reproduced during this pass, and none is
  claimed to be absent.

## 9. Files changed

```
crates/tiger-gfx/src/shadow.rs      span-based shadow rendering + equality test
kernel/src/wm/window.rs             chrome no longer redrawn for client frames
kernel/src/ui/icons.rs              allocation-free icon polygons
kernel/src/desktop/taskbar.rs       fixed-capacity task-button geometry
kernel/src/desktop/mod.rs           tooltip refresh gated on an existing tooltip
kernel/src/memory/shared.rs         frame frees moved out of the table lock
docs/DESIGN_0.6.1.md                this record
docs/images/premium-desktop-061.png QEMU capture from the visual run
```

The untracked `TigerMC/` checkout, the pre-existing `.gitignore` modification
and `build/data.img` were not touched.
