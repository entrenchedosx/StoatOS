# Phase 74: partial client damage and the idle-repaint fix

This phase fixes a compositor defect found while profiling the animated-window
path. On every client presentation, `RemoteApp::on_event` discarded the
kernel's additive damage rectangle and called `ctx.invalidate()`, forcing a full
client repaint. A Terminal caret blink was therefore a full-window copy. The
fix consumes the reported damage and calls `ctx.invalidate_rect(damage)`; a
title-only revision still dirties the frame through the existing title
comparison. The tree also gains per-stage timing around the animated window's
shadow, glass/body, content and light passes so future animation work is
attributed rather than guessed.

The change is in `kernel/src/apps/remote.rs` and `kernel/src/wm/window.rs`. No
identity, design-system, motion, application, package or boot-budget behavior
was changed.

## What changed

- `RemoteApp` now asks `crate::gui::take_damage(handle)` when the client
  revision changes and passes the rectangle to `ctx.invalidate_rect`.
- `Window::render` falls back to its stored `client_damage` rectangle because
  `on_event` consumed the additive damage. That stored rectangle is the
  intersection of the reported damage with the client area.
- A presentation with no pixel damage (for example a title change) does not
  trigger a pixel repaint; `Window::deliver` still detects the title change and
  dirties the frame.
- `paint_surface` records `PAINT_WINDOW_SHADOW`, `PAINT_WINDOW_GLASS`,
  `PAINT_WINDOW_CONTENT` and `PAINT_WINDOW_LIGHT` using the same TSC clock as
  the existing paint counters. The instrumentation is included in both the
  before and after benchmark runs below.

## Protocol

```
CARGO_BUILD_JOBS=4 cargo xtask bench --tcg --mem 128
```

TCG, debug build, 1280x800, 128 MiB, six-second idle, scripted drag and scroll,
three real Terminal Calculator launches. No threshold, sampling rule, phase
duration or memory limit was changed. Every retained run is listed; no run was
discarded and no quiet-host run was selected.

The immediate before run is `before-diagnostic-host.log`: the same tree with
the same stage instrumentation but without the partial-damage fix. Its guest
log was overwritten when the first after run reused `build/bench`; the raw
Phase 73 guest log is retained at
`docs/evidence/phase73-launch-window/final/run1-guest.log` and shows the same
pre-fix full-client repaint. The after runs are `bench-run{1,2,3}` with their
host logs, result files and guest logs.

## Measured result

### Idle

The idle phase runs with the Terminal already open, so it measures the defect
directly. Values are infinite-window means over all presented frames.

| Run | Frames | Sampled | Idle all-frame mean | Idle damage | Idle CPU | Terminal steady-state damage |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| before (diagnostic) | 18 | 6 | 6,513.1 us | 170,620 px/frame | 5.6% | 225,213 px/frame |
| after run1 | 18 | 18 | 265.1 us | 3,515.0 px/frame | 3.4% | 2,406 px/frame |
| after run2 | 17 | 17 | 195.1 us | 3,906.2 px/frame | 0.9% | 2,406 px/frame |
| after run3 | 16 | 16 | 453.6 us | 3,746.6 px/frame | 1.1% | 2,406 px/frame |

The Terminal steady-state figure is the guest log's repeated
`desktop: compose` line during the idle phase. Before the fix it reported
`damage 1 rect(s) 225213 px in 225213 px` with `paths animated 0`; after the
fix it reports `2406 px/frame` with the same zero animated paths. The reduction
is **98.9%** in steady-state pixels and **97.7-97.9%** in the benchmark's idle
damage mean. Idle all-frame mean fell **93.0-97.0%**, and idle CPU fell from
5.6% to 0.9-3.4%. Phase 73's three pre-fix runs measured idle CPU at 5.4-5.6%,
so this is not a comparison against an unrelated baseline.

The damage values are not host-timing estimates: they are the kernel's counted
damage pixels. The CPU and frame-time reductions are measured under TCG and are
reported as guest-clock measurements, not hardware expectations.

### Launch window

Launch-frame behavior is unchanged in kind. The full-population frame cost is
still dominated by TCG host preemption and large window/focus damage.

| Run | Frames | Sampled | Sampled mean | All-frame mean | Damage mean | Full-screen frames (actual) | Sampled full-screen |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| run1 | 142 | 8 (5.6%) | 615.1 us | 30,103.8 us | 369,739.9 px | 17 | 0 |
| run2 | 129 | 71 (55.0%) | 7,514.1 us | 28,424.3 us | 83,238.0 px | 19 | 1 |
| run3 | 137 | 80 (58.4%) | 7,213.8 us | 28,490.5 us | 329,486.9 px | 20 | 0 |

Launch latency:

| Run | p50 | p95 |
| --- | ---: | ---: |
| run1 | 43.7 ms | 43.8 ms |
| run2 | 10.8 ms | 12.3 ms |
| run3 | 12.0 ms | 13.2 ms |

### Threshold verdicts

| Documented threshold | Verdict |
| --- | --- |
| launch p50 <= 38.6 ms | **PASS** in all three runs |
| launch p95 <= 68.4 ms | **PASS** in all three runs |
| launch-window sampled mean <= 1,043.5 us | **FAIL**: run2 is 7,514.1 us and run3 is 7,213.8 us; run1 passes at 615.1 us |
| launch-window full-frame population <= 1,043.5 us | **FAIL**: all-frame mean is 28,424.3-30,103.8 us in every run |

The sampled threshold is not signed off. Run1's 615.1 us comes from only 8
sampled frames out of 142, with 94.4% of frames preempted; runs 2 and 3 sample
most frames and expose the real 7.2-7.5 ms cost. The full population remains
roughly 27-29 times over budget, with 17-20 actual full-screen frames per run.
The idle-repaint fix is a separate, measured improvement and does not make the
launch-frame target pass.

## Gates on this tree

| Gate | Result | Evidence |
| --- | --- | --- |
| Build | **PASS**, exit 0 | `build.log` |
| Host | **PASS**, 804 passed / 0 failed across 29 suites | `host.log` |
| UX | **PASS**, 389 checks / 0 failed | `ux.log` |
| Apps | **PASS**, 68 checks / 0 failed over two boots | `apps.log` |
| Visual | **PASS**, 5 checks / 0 failed at 1280x800 | `visual.log` |
| App store | **PASS**, 46 checks / 0 failed | `app-store.log` |
| Package flow | **PASS**, 102 checks / 0 failed; boot ELF/initramfs byte-identical through install, update, removal and reboot | `pkgflow.log`, `hashes-*.txt` |
| Boot limit | **PASS**, 8 checks / 0 failed at 128 MiB | `bootlimit.log` |
| Adversarial | **FAIL then PASS on retry**: first run 30 checks / 3 failures, retry 30 / 0 | `adversarial-first-failure.log`, `adversarial-retry.log` |
| Browser | **BLOCKED**, pre-existing missing `build/ext/gecko-build/dist/bin/js` | `browser.log` |
| Rustfmt | **FAIL on pre-existing unrelated files**; neither changed file appears in the diff list | `fmt-status.txt` |

The first adversarial run failed `ff-jit` at its global free-frame accounting
check (`after >= before + 56`, after its bounded one-second wait). The same
check is documented as host-timing-sensitive in `docs/VALIDATION.md`; the
retry passed all 30 checks. Both runs are retained. No test, assertion or wait
was changed, and the failure was not discarded.

The browser gate is still blocked by the missing SpiderMonkey shell and was
not weakened. All QEMU runs were sequential with `CARGO_BUILD_JOBS=4`.

## Boot and preservation

- Boot ELF 3,222,520 bytes, SHA-256
  `0cf7ccd63f0cf735ec8c6389729d004263a1a4abb4c22e8cbabd408305b6adc4`.
  The hash changes from the prior tree because kernel code changed; the size
  did not.
- Initramfs 1,515,520 bytes (1,480 KiB), SHA-256
  `5ed85af94d961aa6b3302b266ba3b813f8253539933b4b6b8e300ba2eec90f88`;
  unchanged from Phase 73.
- Product boot payload 4,626 KiB. Budget initramfs 2,855 KiB against the
  unchanged 2,856 KiB budget, and it boots at 128 MiB. The budget was not
  raised.
- `pkgflow` proves kernel/initramfs independence: the boot ELF and initramfs
  are byte-identical before and after install, update, removal and reboot,
  while the package set and user data persist.
- UX, apps, visual and app-store gates cover the launcher, window management,
  package integration, persistence and the existing application workflows.
  No identity, design-system, motion or reduced-motion behavior was changed.

## Limits

- The launch-window full-frame budget still fails. This phase removes a
  full-client repaint outside animation; it does not make a large animated
  window repaint only its changing pixels.
- The before guest log from the immediate diagnostic run was overwritten by
  the after benchmark. The host log and its printed result are retained; the
  pre-fix guest behavior is also documented by the retained Phase 73 guest log.
- `cargo fmt --all -- --check` fails on pre-existing formatting drift in
  unrelated files. The two changed files are not among the reported diffs.
- This is the software compositor under TCG. No hardware acceleration is
  implemented or claimed.
