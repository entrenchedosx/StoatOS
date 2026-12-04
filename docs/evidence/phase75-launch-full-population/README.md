# Phase 75: launch-frame full population

This phase attacked the remaining launch-frame gate on the Phase 74 tree. The
target was the unchanged 1,043.5 us launch-window budget over **both** the
sampled and full frame populations, without increasing the boot budget,
weakening checks, or losing identity, motion, reduced-motion or low-memory
behavior.

The result is an honest **FAIL** on both launch-frame thresholds. Idle damage,
idle CPU and Terminal steady-state damage stayed at their Phase 74 values. Two
small, verified changes remain; the focus-queue experiment that made the
sampled number look better was reverted because it broke the UX gate.

## What changed

Only two files differ from Phase 74:

1. `xtask/src/bench.rs` — the benchmark now waits for the guest's
   `closing window(s) released` line after closing Help, instead of sleeping a
   fixed 350 ms of host time. Under TCG the previous application's close ghost
   could still be drawing when `launch_mark` was taken, charging its frames to
   the launch population. This is a measurement correction, not a product
   speedup.
2. `kernel/src/desktop/mod.rs` — a change to the window list no longer damages
   the whole dock bar. Only the taskbar's computed extent (its pill and title
   area) is damaged; the dock body outside that extent does not depend on the
   window list. This removes a redundant full-bar repaint from every focus
   change. It is a damage-scope fix, not a change to the frame budget.

A focus-deferral/snap experiment reduced actual full-screen frames from 17-20
to 3, but it also failed UX C4-C11 (stale window 8, taskbar focus/close
sequencing), so every window-manager, desktop, window and main change from
that experiment was reverted. `Region::coalesce_one`, `MAX_REGION_RECTS=32` and
a dock-bar-only variant were also tried and reverted when they produced no
measured launch-frame benefit.

## Exact protocol

Three consecutive runs of

```
CARGO_BUILD_JOBS=4 cargo xtask bench --tcg --mem 128
```

on the final tree. Every frame is retained. No threshold, sampling rule, phase
length or QEMU configuration changed. Raw logs are `run1-*`, `run2-*` and
`run3-*` in this directory.

## Measured result

### Idle

| Run | Frames | Sampled | Idle all-frame mean | Idle damage | Idle CPU | Terminal steady-state damage |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| run1 | 17 | 17 | 185.5 us | 3,906.2 px/frame | 0.8% | 2,406 px/frame |
| run2 | 17 | 17 | 221.2 us | 3,906.2 px/frame | 0.8% | 2,406 px/frame |
| run3 | 17 | 17 | 228.3 us | 3,906.2 px/frame | 0.9% | 2,406 px/frame |

These match the Phase 74 idle damage and Terminal steady-state figures exactly,
and idle CPU is at or below its 0.9-3.4% post-fix range. The Terminal's
steady-state `desktop: compose` lines repeatedly report `2406 px/frame` with
zero animated paths. The idle-repaint fix is preserved.

### Launch window

| Run | Frames | Sampled | Sampled mean | All-frame mean | Damage mean | Full-screen frames (actual) | Sampled full-screen |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| run1 | 151 | 85 (56.3%) | 7,053.8 us | 26,045.3 us | 312,303.9 px | 20 | 0 |
| run2 | 153 | 87 (56.9%) | 8,159.4 us | 29,020.5 us | 315,128.0 px | 26 | 2 |
| run3 | 142 | 82 (57.7%) | 7,261.9 us | 27,318.2 us | 304,890.5 px | 19 | 1 |

Launch latency:

| Run | p50 | p95 |
| --- | ---: | ---: |
| run1 | 10.3 ms | 12.0 ms |
| run2 | 10.7 ms | 11.9 ms |
| run3 | 10.8 ms | 11.9 ms |

### Threshold verdicts

| Documented threshold | Verdict |
| --- | --- |
| launch p50 <= 38.6 ms | **PASS** in all three runs |
| launch p95 <= 68.4 ms | **PASS** in all three runs |
| launch-window sampled mean <= 1,043.5 us | **FAIL**: 7,053.8-8,159.4 us in every run |
| launch-window full-frame population <= 1,043.5 us | **FAIL**: 26,045.3-29,020.5 us in every run |

The full population is 25-28 times over budget with 19-26 actual full-screen
frames. The sampled population is 6.8-7.8 times over budget and is now sampled
on over half of every run's frames, so no lucky low-sample result signs off the
gate. This is worse than Phase 74's sampled run1 (615.1 us from 8 sampled
frames) but comparable to its runs 2-3 (7.2-7.5 ms), and the full-frame count
is 19-26 against Phase 74's 17-20. The dock-bar damage reduction removes
roughly the bar's share from each focus repaint, but it does not change the
gate result: the measured launch population is dominated by TCG preemption and
window paint cost, and the budget is below the cost of a single application
frame in this configuration.

This phase does **not** claim a launch-frame speedup. The benchmark correction
makes the population more honest; the product changes in this phase are a
redundant-damage removal, not a frame-budget pass.

## Boot architecture and package independence

The current product initramfs is **1,480 KiB** against the unchanged **2,856
KiB** budget. Optional desktop applications are shipped as signed StoatPKG
packages on the persistent data volume: the app-store run seeded **3,179 KiB
across 4 optional packages**, and the package-flow run installs, updates,
removes and reboots while the boot ELF and initramfs stay byte-identical
(3,222,520 bytes / 1,515,520 bytes). The product initramfs does not contain
Code. The 128 MiB boot passes; the shipped 1,480 KiB image reaches the desktop,
and the gate still proves that a 7,599 KiB experimental initramfs is rejected at
128 MiB for memory-layout reasons. No limit was raised and no functionality was
deleted.

This architecture was already present at HEAD before this phase and is
preserved here; Phase 75 adds no new initramfs content.

## Gates on this final tree

| Gate | Result | Evidence |
| --- | --- | --- |
| Build | **PASS**, exit 0 | `build.log` |
| Host | **PASS**, 804 passed / 0 failed across 29 suites | `host.log` |
| UX | **PASS**, 389 checks / 0 failed | `ux.log` |
| Apps | **PASS**, 68 checks / 0 failed over two boots | `apps.log` |
| Visual | **PASS**, 5 checks / 0 failed at 1280x800 | `visual.log` |
| App store | **PASS**, 46 checks / 0 failed | `app-store.log` |
| Package flow | **PASS**, 102 checks / 0 failed; boot ELF/initramfs byte-identical through install, update, removal and reboot | `pkgflow.log` |
| Boot limit | **PASS**, 8 checks / 0 failed at 128 MiB | `bootlimit.log` |
| Adversarial | **PASS**, host fuzz, guest sandbox and stress suites; no retry needed | `adversarial.log` |
| Browser | **BLOCKED** by the pre-existing missing `build/ext/gecko-build/dist/bin/js` | `browser.log` |

The browser gate was not weakened or replaced. `cargo fmt --all -- --check`
still fails on pre-existing unrelated files (167 diffs). Neither changed hunk
is in the diff list; `xtask/src/bench.rs` does have a pre-existing formatting
difference at line 173, outside this phase's edit. The formatting failure is
not used as a pass.

Identity migration, the shared design system, motion vocabulary, reduced
motion, existing applications and StoatPKG persistence were preserved. No
threshold was changed and no gate check was disabled.

## Reproduce

```
CARGO_BUILD_JOBS=4 cargo xtask build
CARGO_BUILD_JOBS=4 cargo xtask test
CARGO_BUILD_JOBS=4 cargo xtask ux --tcg --mem 512
CARGO_BUILD_JOBS=4 cargo xtask apps --tcg --mem 512
CARGO_BUILD_JOBS=4 cargo xtask visual --tcg --resolution 1280x800
CARGO_BUILD_JOBS=4 cargo xtask app-store --tcg
CARGO_BUILD_JOBS=4 cargo xtask pkgflow --tcg --mem 512
CARGO_BUILD_JOBS=4 cargo xtask bootlimit --tcg
CARGO_BUILD_JOBS=4 cargo xtask adversarial --tcg
CARGO_BUILD_JOBS=4 cargo xtask bench --tcg --mem 128   # three times
```

All QEMU gates were run sequentially with one VM at a time and
`CARGO_BUILD_JOBS=4`.
