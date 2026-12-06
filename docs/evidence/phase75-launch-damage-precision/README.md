# Phase 75 follow-up: exact launch damage

This follow-up replaced conservative damage merging with a disjoint region so a
focus change or an exposed strip is repainted exactly where it changed. It also
narrowed taskbar damage, made window and closing-ghost motion extents include the
frame, and aligned the benchmark's launch phase to a fresh sample boundary.

The result is a real improvement in composition and in actual full-screen
frames, and an honest **FAIL** on the sampled and full launch-frame budgets. The
all-frame mean did not improve: under TCG most launch frames were preempted, and
the host's scheduling noise dominates that population.

## What changed

- `crates/stoat-gfx/src/geom.rs`: `Region::add` now **subtracts** existing
  coverage instead of replacing overlaps with their bounding union, so two
  separate repaints stay separate. `MAX_REGION_RECTS` is 64, with the previous
  conservative bounding-box fallback when the cap is reached. New region tests
  assert exact area, disjointness and the fallback.
- `kernel/src/wm/mod.rs`: a changed-focus window queues its focus damage until
  after the springs step, then records the exact visible and disjoint rectangles.
  A same-focus raise still damages immediately. `damage_exposed` subtracts
  closing-ghost extents, and `invalidate_glass_above` skips a frame that is
  already settling or opening this frame.
- `kernel/src/wm/window.rs`: `Window::damage_extent` includes the frame so an
  opening or scaled window cannot overlap lower-window exposed pieces. Ghosts
  gained `motion_extent`, `damage_extent` and `note_motion_extent`.
- `kernel/src/desktop/mod.rs`, `kernel/src/desktop/taskbar.rs`: a window-list
  change no longer damages the whole dock bar. Focus- and title-only changes
  damage the task-button rectangles plus the 240x30 context title; count and id
  changes damage the pill/dock extent. Dense paint-only damage is coalesced into
  one paint region without changing the presented damage or full-screen
  accounting.
- `xtask/src/bench.rs`: the launch phase starts on a fresh
  `desktop: bench frames=` sample boundary after focusing the Terminal, so
  Help's closing ghost is not charged to the launch. The one-second sampling
  rule is unchanged.

The focus-deferral/snap experiment that failed UX C4-C11 was not kept. The
general `Region::coalesce` experiment that produced four full-screen frames was
also removed.

## Exact protocol

Three consecutive runs of

```
CARGO_BUILD_JOBS=4 cargo xtask bench --tcg --mem 128
```

on the final tree. Every frame is retained. No threshold, sampling rule, phase
length or QEMU configuration changed. Raw logs are `run1-*`, `run2-*` and
`run3-*` in this directory.

## Idle

| Run | Frames | Idle all-frame mean | Idle damage | Idle CPU | Terminal steady-state damage |
| --- | ---: | ---: | ---: | ---: | ---: |
| run1 | 18 | 262.3 us | 3,515 px/frame | 3.9% | 2,406 px/frame |
| run2 | 18 | 220.4 us | 3,515 px/frame | 3.6% | 2,406 px/frame |
| run3 | 18 | 232.2 us | 3,515 px/frame | 3.6% | 2,406 px/frame |

Idle damage fell from 3,906.2 to 3,515 px/frame and the Terminal hold stayed at
2,406 px/frame with zero animated paths. Idle CPU, however, is 3.6-3.9% against
Phase 74's 0.8-0.9%; this follow-up does **not** claim an idle-CPU improvement.

## Launch window

| Run | Frames | Sampled | Sampled mean | All-frame mean | Damage mean | Full-screen frames | Sampled full-screen |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| run1 | 152 | 10 (6.6%) | 136.6 us | 30,033.3 us | 326,587.9 px | 0 | 0 |
| run2 | 159 | 10 (6.3%) | 2,095.2 us | 28,145.7 us | 329,344.6 px | 0 | 0 |
| run3 | 150 | 7 (4.7%) | 134.7 us | 29,420.8 us | 160,601.7 px | 0 | 0 |

Paint time fell to 120.5 / 1,956.7 / 117.3 us and present time to 15.2 / 137.6 /
17.4 us. Actual full-screen launch frames are **0 in every run**, down from
19-26. The remaining launch frames are 90-95% TCG-preempted: the sampled
population is only 4.7-6.6% of frames, so the all-frame mean is dominated by
host preemption rather than composition. The 134.7-136.6 us samples in runs 1
and 3 are the composition cost; run2 sampled a 306,636 px frame that cost
12.2 ms.

| Run | p50 | p95 |
| --- | ---: | ---: |
| run1 | 39.9 ms | 43.5 ms |
| run2 | 29.0 ms | 30.1 ms |
| run3 | 32.3 ms | 40.9 ms |

## Threshold verdicts

| Documented threshold | Verdict |
| --- | --- |
| launch-window full-screen frames <= 3 | **PASS**: 0 / 0 / 0 |
| launch p50 <= 38.6 ms | **FAIL** in run1 (39.9 ms); PASS in runs 2-3 |
| launch p95 <= 68.4 ms | **PASS** in all three runs |
| launch-window sampled mean <= 1,043.5 us | **FAIL** in run2 (2,095.2 us); PASS in runs 1 and 3 |
| launch-window full-frame population <= 1,043.5 us | **FAIL** in all runs (28,145.7-30,033.3 us) |

The all-frame mean is not substantially lower than the Phase 75 baseline
(26,045.3-29,020.5 us); it is within that range's upper end. The composition cost
did improve by two orders of magnitude in the clean samples and every full-screen
launch repaint is gone. Those are real, measured changes; the budget failure is
reported as a failure.

## Gates on the final tree

| Gate | Result |
| --- | --- |
| build | **PASS** |
| host | **804 passed, 0 failed** |
| `cargo test -p stoat-gfx` | **109 passed, 0 failed** |
| UX (`ux --tcg --mem 512`) | **389 checks, 0 failed** |
| apps (`apps --tcg --mem 512`) | **68 checks, 0 failed** |
| visual (`visual --tcg --resolution 1280x800`) | **5 checks, 0 failed** |
| boot limit (`bootlimit --tcg`) | **8 checks, 0 failed** |
| adversarial (`adversarial --tcg`) | **PASS** |
| app store (`app-store --tcg --mem 128`) | **46 checks, 0 failed** |
| package flow (`pkgflow --tcg --mem 128`) | **102 checks, 0 failed** |
| browser (`browser --tcg`) | **BLOCKED**: `build/ext/gecko-build/dist/bin/js` is absent |

The product initramfs is **1,480 KiB** against the unchanged **2,856 KiB**
budget. `pkgflow` reports the boot ELF and initramfs byte-identical
(3,231,072 / 1,515,520 bytes) through install, update and removal. Reduced
motion passes G1a/G1b in the UX log. `cargo fmt --all -- --check` still fails on
167 pre-existing diffs; neither changed hunk is in that list, and the failure is
not reported as a pass.

Logs: `build.log`, `host.log`, `ux.log`, `apps.log`, `visual.log`,
`bootlimit.log`, `adversarial.log`, `app-store.log`, `pkgflow.log` and the three
raw run logs in this directory.
