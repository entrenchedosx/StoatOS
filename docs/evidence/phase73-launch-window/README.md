# Phase 73: launch animation cache and the frame-budget verdict

This is the follow-up to the earlier Phase 73 composition evidence. The
implementation now caches the animated window's glass body and reuses the
retained application surface, instead of rebuilding shadow/frost and the
backdrop copy for every animation frame. The final code tree is `ff92730f`.
The frame-time item is still **FAIL** for the full launch population; the final
runs and the reason are below.

## What changed

- `Window::paint_extent` and `Ghost::extent` now describe only the rectangle an
  animation is actually drawing. The previous union with the final frame kept
  repainting pixels that were either not painted yet (opening) or had already
  been left by the shrinking picture (closing).
- `ensure_glass_cache` allocates a body for an opening window. The first
  animated frame builds the body once at the final geometry; later frames scale
  the retained body and the retained application surface. Animation frames no
  longer copy the backdrop or rebuild the glass material.
- `Ghost` carries that body into a closing animation, so the close path also
  reuses the final material instead of rebuilding frost every frame.
- `Region` no longer merges merely adjacent damage rectangles into a bounding
  box. The old 25% allowance could collapse separate window/panel rectangles
  into one large repaint; overlap is still always merged.
- The bench now counts actual full-screen frames, including preempted frames.
  The old `full_screen_frames` field summed every frame in a one-second sample
  whose *mean* damage crossed half the screen. That is why older reports said
  "31-39 full-screen frames" without the number being a per-frame count. Raw
  old runs are retained with their old field, but the corrected count is used
  here.
- The partial client-repaint work and the additive damage instrumentation from
  `4867e7e9` are preserved, including the Terminal caret-only focus repaint.

The Phase 72 preloaded first launch is unchanged: the first launch consumes the
`LoadedImage` materialised at boot. The animation path does not copy that image
or wait on the desktop queue; the only new work is the one-time body build on
the first animated frame.

## Exact protocol

```
CARGO_BUILD_JOBS=4 cargo xtask bench --tcg --mem 128
```

TCG, 1280x800, 128 MiB, six-second idle, scripted drag/scroll and three real
Terminal Calculator launches. All three retained final runs are under
`final/run{1,2,3}`; their raw command logs, guest logs and result files are
present. No protocol option, threshold or sampling rule was changed. No run was
discarded and no quiet-host rerun was selected.

### Final launch-window runs

| Run | Frames | Sampled | Preempted | Sampled mean | All-frame mean | Sampled paint mean | Damage mean | Full-screen frames (actual) | Sampled full-screen | Sampled max damage |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| run1 | 168 | 10 | 158 (94.0%) | **1,061.5 us** | 30,184.9 us | 1,043.7 us | 383,745.9 px | 26 | 0 | 6,840 px |
| run2 | 169 | 9 | 160 (94.7%) | **825.9 us** | 29,521.2 us | 810.2 us | 456,313.7 px | 26 | 0 | 6,840 px |
| run3 | 152 | 7 | 145 (95.4%) | **492.3 us** | 28,960.8 us | 483.4 us | 354,082.5 px | 22 | 0 | 6,840 px |

The preloaded first launch and the two warm launches (Terminal command to
window open) were:

| Run | First (preloaded) | Second | Third |
| --- | ---: | ---: | ---: |
| run1 | 27.6 ms | 29.2 ms | 30.8 ms |
| run2 | 34.2 ms | 19.5 ms | 12.4 ms |
| run3 | 16.5 ms | 34.7 ms | 30.9 ms |

The first launch remains in the warm-launch spread; run2's first launch is the
slow outlier and is retained. The preloaded log line is
`executable=preloaded`; later launches are `executable=cached`.

### Threshold verdicts

| Documented threshold | Verdict | Evidence |
| --- | --- | --- |
| launch p50 <= 38.6 ms | **PASS** | 29.2 / 19.5 / 30.9 ms |
| launch p95 <= 68.4 ms | **PASS** | 30.8 / 34.2 / 34.7 ms |
| launch-window sampled mean <= 1,043.5 us | **FAIL** | run1 is 1,061.5 us; run2/run3 pass at 825.9/492.3 us |
| launch-window full-frame population <= 1,043.5 us | **FAIL** | all-frame mean 28,960.8-30,184.9 us in every run |

The sampled threshold is not signed off as a pass: one of the three retained
runs exceeds it, and the full population exceeds it by a factor of roughly 28.
The sampled population is only 7-10 frames out of 152-169, with 94-95% of
frames preempted; every sampled frame is at most 6,840 px, and the sampled
full-screen count is zero, while 22-26 actual frames per run have at least half
the screen damaged. The passing sampled values are therefore not a
launch-rendering pass: every actual full-screen frame was preempted and thus
removed from the sampled population.

The remaining dominant cost is **focus/backdrop glass over large windows**, not
the application surface. The animation body is built once (`glass-body: built`
appears once per opening, not per frame), and the cached application surface is
scaled directly; the full-frame damage is still dominated by the focus spring
and the large final window material, and the all-frame wall time is dominated
by TCG host preemption. The cached surface removes repeated frost/shadow work,
but it does not make a moving/scaling window redraw only a caret-sized region.

### Before / after

The pre-cache Phase 72 C4 baseline is retained as
`before-run-c4-result.txt` (old full-frame field semantics):

| Measurement | C4 before | final run1-3 |
| --- | ---: | ---: |
| launch frames | 138 | 152-169 |
| sampled frames | 89 | 7-10 |
| sampled mean | 8,053.4 us | 492.3-1,061.5 us |
| sampled paint mean | 7,660.2 us | 483.4-1,043.7 us |
| all-frame mean | 30,266.8 us | 28,960.8-30,184.9 us |
| damage mean | 441,631.6 px | 354,082.5-456,313.7 px |
| old high-damage-second field | 60 | not comparable |

The sampled paint figures are much lower, but the sampled population changed
from 89 frames to 7-10 because the host was more contended; they are not a
controlled speedup claim. The all-frame mean is effectively unchanged. No GPU
or hardware acceleration is claimed; this is the software compositor under
TCG.

## Gates on the final tree

The final source tree is the tree measured above. The gate logs are under
`final/`.

| Gate | Result | Evidence |
| --- | --- | --- |
| Build | **PASS**, exit 0 | `final/build.log` |
| Host | **PASS**, 804 passed / 0 failed across 29 suites | `final/host.log` |
| UX | **PASS**, 389 checks / 0 failed; settled `20=0`, `40=0` | `final/ux.log` |
| Apps | **PASS**, 68 checks / 0 failed over two boots | `final/apps.log` |
| Visual | **PASS**, 5 checks / 0 failed at 1280x800 | `final/visual.log` |
| App store | **PASS**, 46 checks / 0 failed | `final/app-store.log` |
| Adversarial | **PASS** (host fuzz, guest sandbox and stress) | `final/adversarial.log` |
| Package flow | **PASS**, 102 checks / 0 failed; boot ELF/initramfs byte-identical through install/update/remove/reboot | `final/pkgflow.log`, `final/hashes-*.txt` |
| Boot limit | **PASS**, 8 checks / 0 failed at 128 MiB | `final/bootlimit.log` |
| Browser | **BLOCKED**, pre-existing missing `build/ext/gecko-build/dist/bin/js` | `final/browser.log` |

All QEMU runs were sequential with `CARGO_BUILD_JOBS=4`.

## Boot and preservation

- Boot ELF 3,222,520 bytes, SHA-256
  `e858e632...`; initramfs 1,515,520 bytes (1,480 KiB), SHA-256
  `5ed85af9...`; boot payload 4,626 KiB. Hashes are recorded by `pkgflow`
  and `final/hashes-*.txt`.
- Budget initramfs 2,855 KiB boots at 128 MiB; the budget remains **2,856
  KiB**. It was not raised.
- `pkgflow` proves kernel/initramfs independence: boot ELF and initramfs are
  byte-identical through install, update, removal and reboot, while the
  installed package set and user data survive.
- Identity migration, shared design system, motion vocabulary, reduced-motion
  paths and existing applications were not restyled or removed. UX includes
  the launcher, window management, reduced-motion/settled checks and both
  boots.
- The browser gate is still blocked by the pre-existing missing SpiderMonkey
  shell and was not weakened.

## Limits

- The full launch-frame population still fails 1,043.5 us. The cache improves
  how animation material is produced, but a moving/scaling window still writes
  its current visual rectangle; focus/backdrop changes over a large window also
  repaint that window. The measured all-frame mean is 28.96-30.18 ms and 22-26
  actual frames per run cross the half-screen damage threshold.
- The sampled threshold fails in run1. No rerun was made to remove it.
- Intermediate tree runs (`region1`, `cache1`, `cache2`, `count1`, `extent1`,
  `visible1`, `diag1`) were development iterations on different code, not
  final-tree measurements; none replaced a final run. The old counter defect
  was found during them. The final three consecutive runs above are the
  retained measurement set.
- The software fallback is the only measured path; no hardware acceleration was
  implemented or claimed.
