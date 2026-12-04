# Phase 73: launch-window frame budget and sampled damage

This phase resolves the remaining launch-window item from Phase 72. It does
**not** claim that the 1,043.5 us figure is a genuine full-window rendering
budget: the recorded measurements show that the figure is a
host-preemption-selected statistic, and the current tree only reaches it when
almost every full-window animation frame is removed from the sample. The
per-threshold verdicts and the composition evidence are below; the
implementation itself is the partial client repaint in `4867e7e9`.

## What changed

`AppCtx` now carries a client-local damage rectangle instead of collapsing every
`invalidate_rect` into a full client repaint. `Window::deliver` stores that
rectangle, and `Window::render` clips the application paint and the window
manager's returned damage to it. The Terminal uses it for focus changes and
caret blinks: a focus change now repaints the caret cell, not the whole client
area, and the window manager's focus/material animation is left to the window
frame. Applications that call `invalidate()` still get a full client repaint,
so this does not change their contract.

The bench feature also records, for the sampled (non-preempted) frames, their
maximum and mean damage and how many of them were full-screen. That is
instrumentation only; it does not alter the workload or the documented
protocol.

The Phase 72 preloaded first launch is unchanged: the first launch consumes the
`LoadedImage` materialised during boot, and no additional boot-time copy or
desktop-queue wait was introduced by this phase. The new bench fields add no
render-path work.

## Exact protocol

```
CARGO_BUILD_JOBS=4 cargo xtask bench --tcg --mem 128
```

TCG, 1280x800, 128 MiB, six-second idle, scripted drag/scroll and three real
Terminal Calculator launches. Raw results, guest logs and command logs are
`run1-*`, `run2-*` and `run3-*`. Every run is included, including host
contention. No rerun was selected to remove a slow result.

### Sampled frame metric (the documented figure)

| Run | Frames | Sampled | Preempted | Launch sample mean | p50 | p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| run1 | 156 | 9 | 147 (94.2%) | **631.0 us** | 29.2 ms | 39.3 ms |
| run2 | 148 | 7 | 141 (95.3%) | **122.9 us** | 29.5 ms | 39.8 ms |
| run3 | 160 | 8 | 152 (95.0%) | **88.5 us** | 28.5 ms | 33.4 ms |
| before, Phase 72 C4 (`9da2d04f` code) | 138 | 89 | 49 (35.5%) | 8,053.4 us | 11.2 ms | 12.7 ms |

The per-launch split on the three final runs was:

| Run | First | Second | Third |
| --- | ---: | ---: | ---: |
| run1 | 27.1 ms | 29.2 ms | 39.3 ms |
| run2 | 29.5 ms | 29.3 ms | 39.8 ms |
| run3 | 28.5 ms | 18.7 ms | 33.4 ms |

The first launch remains in the warm-launch range (one run is slightly faster
than the warm launches, two are comparable). The preloaded log line is
`executable=preloaded` on the first launch; later launches are
`executable=cached`.

## Threshold verdict

| Documented threshold | Verdict | Evidence |
| --- | --- | --- |
| launch p50 <= 38.6 ms | **PASS** | 29.2 / 29.5 / 28.5 ms |
| launch p95 <= 68.4 ms | **PASS** | 39.3 / 39.8 / 33.4 ms |
| launch-window sampled mean <= 1,043.5 us | **PASS** | 631.0 / 122.9 / 88.5 us |
| launch-window **full-frame population** <= 1,043.5 us | **FAIL** | all-frame mean 30.1-33.6 ms; 31-39 full-screen frames per run |

The last row is not a new threshold. It is the check the original figure was
being used for: whether the launch path paints small damaged regions instead of
full-window animation frames. It does not. The sampled row passes because the
sampler is defined to exclude preempted frames, and on these runs 94-95% of
launch-window frames were preempted.

### Damage composition proof

The new counters make the two populations explicit:

| Run | All-frame damage mean | Full-screen frames | Largest sampled damage | Sampled full-screen frames | All-frame mean |
| --- | ---: | ---: | ---: | ---: | ---: |
| run1 | 410,460 px | 38 | 6,840 px | 0 | 33,593.5 us |
| run2 | 412,216 px | 31 | 6,840 px | 0 | 30,105.3 us |
| run3 | 399,721 px | 39 | 6,840 px | 0 | 32,658.2 us |
| before C4 | 441,631 px | 60 | n/a | n/a | 30,266.8 us |

The 1,043.5 us target itself came from a run whose all-frame launch mean was
28,026.9 us and whose sampled launch population was only 10 frames
(`docs/evidence/phase69-repaint-accounting/phase69-bench-before.log`). Thus the
documented number is selected from a small non-preempted subset, not measured
over the launch animation frames. On the current tree the sampled frames are
caret-sized (maximum 6,840 px) and contain no full-screen frame, while the run
still paints 31-39 full-screen animation frames. The current all-frame mean
(30.1-33.6 ms) is in the same range as the target run's 28.0 ms.

This is the measurement resolution of the item: **the sampled metric passes,
but it is a different population from the full-window launch frames, and the
full-window frame-time item remains failed.** The partial client repaint is a
real improvement for focus/caret updates; it is not claimed to make window
open/close animations meet 1 ms, and no threshold or sampling rule was changed.

## Gates on the final tree (`4867e7e9`)

| Gate | Result | Evidence |
| --- | --- | --- |
| Build | exit 0 | `build.log` |
| Host | **804 passed, 0 failed across 29 suites** | `host.log` |
| UX | **389 checks, 0 failed**; settled `20=0`, `40=0` | `ux.log` |
| Apps | **68 checks, 0 failed** over two boots | `apps.log` |
| Visual | **5 checks, 0 failed**, real 1280x800 | `visual.log` |
| App store | **46 checks, 0 failed** | `app-store.log` |
| Package flow | **102 checks, 0 failed**; boot ELF and initramfs byte-identical through install/update/remove/reboot | `pkgflow.log`, `hashes-before.txt`, `hashes-after.txt` |
| Adversarial | **PASS** (host fuzz, guest sandbox and stress) | `adversarial.log` |
| Boot limit | **8 checks, 0 failed** at 128 MiB; budget image boots | `bootlimit.log` |
| Browser | **BLOCKED**, pre-existing: missing `build/ext/gecko-build/dist/bin/js` | `browser.log` |

All QEMU runs were sequential with `CARGO_BUILD_JOBS=4`.

## Boot and preservation

- Boot ELF: 3,222,520 bytes, SHA-256
  `87edcf62...`; this is +4,096 bytes over Phase 72, still inside the fixed
  budget.
- Product initramfs: 1,515,520 bytes (1,480 KiB), SHA-256
  `5ed85af9...`; boot payload 4,627 KiB.
- Budget initramfs: 2,855 KiB boots at 128 MiB; budget payload 6,002 KiB. The
  budget remains **2,856 KiB**, not raised.
- `pkgflow` reports boot ELF/initramfs hashes identical before and after
  install, update, removal and reboot, and the installed package set still
  survives a reboot. User data/config paths were not changed.
- The identity migration, shared design system, motion vocabulary and
  reduced-motion paths are untouched. UX includes the launcher, window
  management, reduced-motion/settled checks and both boots at 389/0. No
  application styling or animation token was changed.
- The browser gate is unchanged and unweakened; the missing external
  SpiderMonkey shell is the blocker.

## Limits

- The three final benchmark runs are host-contended: 94-95% of launch frames
  were preempted. Their sampled figures pass, but they do not demonstrate a
  full-window rendering improvement. The before-C4 run had only 35.5%
  preemption and measured 8.05 ms with 60 full-screen frames; that is the
  relevant comparison for the full-window path.
- The partial client damage path still runs the full application paint loop
  clipped to the damage rectangle. It reduces copied pixels and compositor
  damage, not layout or text shaping.
- No GPU acceleration is claimed; all measurements are the software compositor
  under TCG.
- The frame-time item is not recorded as met for the full-window population.
  The recorded composition is the basis for treating the documented sampled
  figure as a separate population, as the mission permits.
