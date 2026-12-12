# Phase 67 — measured desktop hot path

This phase measured the **booted StoatOS desktop** through the existing QEMU
harness, not a host mock, and fixed the largest repeatable per-paint cost the
measurement exposed: the Terminal re-wrapped and copied every visible line on
every paint.

All numbers below are guest-clock numbers from QEMU **TCG software emulation**
on the same Windows host, with the project's optimized debug profile, a
128 MiB guest, 1280x800, and a 128 MiB data disk. They are not hardware
performance and are not extrapolated to hardware.

## Harness

`cargo xtask bench --tcg --mem 128` boots the real product composition plus the
`bench` and `paint-bench` counters, drives idle, a real launcher search, three
Terminal-command launches, a title-bar drag and wheel scrolling over QMP, and
reads the kernel's once-a-second `desktop: bench` lines plus the Terminal's
every-16th-paint `terminal: bench paint` line.

The harness is checked in at `xtask/src/bench.rs`; its default guest memory is
now the product's 128 MiB class. Each run:

1. waits for `desktop ready` and `gui: attached`;
2. burns 1.1 s after the desktop appears so one-time font/retained-body warm-up
   is outside the idle sample;
3. measures 6 s of true idle;
4. opens the launcher with the mouse, searches `help`, presses Enter, and times
   the guest's launcher action to the new Help window;
5. launches Calculator from the Terminal three times;
6. drags Notes by its title bar;
7. scrolls the Terminal with 60 wheel notches.

The report includes frame-time mean and distribution (sampled and all frames),
paint/present split, damaged pixels, full-screen-frame count, allocations per
frame, idle CPU, drag pointer-to-geometry and geometry-to-present latency,
Terminal-command launch latency, launcher startup, and Terminal paint
allocations/layout/draw time.

### Repetition, warm-up and noise

Three consecutive runs were made before the fix and three after it, in the
same host session, with no other QEMU instance. `summary.txt` records every
value; the tables below use the median and the observed min–max range.

Noise was measured, not assumed. The changed allocation count was identical in
all three runs of each side (0% spread). Frame and paint times varied with host
and TCG preemption: for example, `scroll.frame_mean_all_us` before the fix was
7,121.8 / 12,668.0 / 13,111.2 µs, while after it was 6,901.4 / 7,056.6 /
7,272.2 µs. Those ranges overlap the before values and are not used to claim a
frame-time speedup. Terminal draw time also had large outliers (one 4,858 µs
scroll sample before the fix); it is reported rather than hidden.

## Before/after

| Metric | Before (median, range) | After (median, range) | Change |
|---|---:|---:|---:|
| Terminal paint allocations, scroll (per logged paint) | **135.0** (135–135) | **14.0** (14–14) | **−89.6%** |
| Terminal paint allocations, launch window (per logged paint) | **75.6** (72.9–75.6) | **19.1** (17.0–19.1) | **−74.7%** |
| Terminal layout, scroll (µs) | 779.5 (774.8–2,055.5) | 727.0 (673.5–739.5) | −6.7% |
| Terminal layout, launch window (µs) | 1,611.3 (804.0–2,975.6) | 744.7 (618.9–2,644.1) | −53.8% |
| Terminal draw, scroll (µs) | 1,102.5 (984.5–4,858.2) | 2,332.0 (963.2–2,827.2) | not claimed; distributions overlap |
| Terminal draw, launch window (µs) | 624.3 (555.3–1,482.7) | 586.7 (544.3–601.3) | within spread |
| Idle frame mean, all frames (µs) | 1,559.3 (1,451.9–1,576.0) | 1,445.7 (1,440.8–1,491.3) | −7.2% |
| Idle CPU busy (%) | 3.7 (3.6–3.7) | 3.6 (3.6–3.7) | −2.7% |
| Drag frame mean, all frames (µs) | 50,422.2 (49,607.2–50,841.6) | 49,548.5 (48,638.1–49,985.3) | −1.7% |
| Drag frame p95, all frames (µs) | 117,263 (115,975–118,725) | 119,461 (117,159–120,042) | +1.9% |
| Drag pointer→geometry p50 (µs) | 13,389 (13,333–14,500) | 14,600 (13,500–14,900) | +9.0% |
| Drag geometry→present p50 (µs) | 44,750 (44,444–44,889) | 44,600 (44,050–45,350) | −0.3% |
| Scroll frame mean, all frames (µs) | 12,668 (7,121.8–13,111.2) | 7,056.6 (6,901.4–7,272.2) | not claimed; ranges overlap |
| Launch window frame mean, all frames (µs) | 29,135.5 (28,247.0–29,305.5) | 28,518.2 (27,468.2–29,214.7) | −2.1% |
| Launch window frame p95, all frames (µs) | 147,476 (138,466–153,545) | 145,923 (140,078–148,930) | −1.1% |
| Launch window CPU busy (%) | 64.5 (63.5–64.9) | 63.3 (62.9–63.4) | −0.8% |
| Terminal-command launch p50 (ms) | 40.6 (38.0–44.8) | 51.8 (39.4–58.4) | ranges overlap; noisy |
| Launcher startup, Help first launch (ms) | 57.0 (12.4–58.4) | 56.6 (12.4–58.3) | −0.7% |
| Paint, idle (µs) | 752.3 (469.3–963.5) | 863.1 (653.1–984.5) | within spread |
| Present, idle (µs) | 13.4 (12.5–16.1) | 13.3 (12.6–14.3) | within spread |
| Damage, scroll (pixels/frame) | 266,661 (241,832–322,816) | 281,274 (188,329–291,150) | within spread |
| Full-screen frames, scroll | 0 | 0 | unchanged |

The launch/scroll Terminal allocation count is the metric the fix changed and
is deterministic across the six runs. The frame, input, CPU and launcher
metrics stay inside the observed host/TCG ranges; no broad desktop speedup is
claimed. The scroll frame mean happened to be lower in this after campaign,
but the before range extends to 7,121.8 µs, so it is not attributed to the fix.
The Terminal draw median moved in the opposite direction in the scroll phase
while its before and after ranges overlap; this is recorded as unresolved
host/TCG variance, not presented as a draw-time improvement or a proven
regression.

Framebuffer presentation is not a dominant cost: mean `present` time was
12–15 µs in idle/scroll and 1.5–2.6 µs during drag. Idle and scroll reported
**zero** frames with at least half the screen damaged; the compositor is already
using damage regions rather than full-window copies there.

## The fix

`kernel/src/apps/terminal/mod.rs` used to call `wrap()` for every visible
logical line on every paint, clone each visual row into a new `Vec<Span>`, then
copy those rows again into the draw list. It also re-measured every line for
the scrollbar and built the prompt prefix twice.

The Terminal now owns:

* `WrappedLine { cols, rows, starts, line_len }` in a cache parallel to
  `lines`, keyed by the current column count;
* cached row start offsets and logical line length, so selection/find geometry
  does not re-count characters;
* a cached transcript row count for the scrollbar, recalculated only when the
  width or line set changes;
* reusable `visual` and `visible` scratch vectors containing only row
  references and `RowInfo`.

The cache is invalidated when a line is appended, when old lines are drained at
`MAX_LINES`, when the transcript is cleared, and when the terminal width
changes. The prompt is still measured per paint because it changes with typing;
its prefix is now collected once per paint instead of twice. No animation,
feature, setting or visual style was changed.

## Evidence

Raw files are in `docs/evidence/phase67-desktop-performance/`:

* `before-run{1,2,3}-result.txt` and `after-run{1,2,3}-result.txt` — flat
  `key=value` reports;
* `before-run{1,2,3}-guest.log` and `after-run{1,2,3}-guest.log` — full guest
  serial logs, including every `desktop: bench` and `terminal: bench paint`
  sample;
* `bench-before-run*.log` and `bench-after-run*.log` — harness stdout;
* `summary.txt` — medians, ranges and spreads for every key.

The before series was produced with the same `xtask/src/bench.rs` as the after
series; only `kernel/src/apps/terminal/mod.rs` was reverted for the baseline.
The worktree was restored before the after runs.

## Gates and boot budget

See the final gate table in `docs/VALIDATION.md`. The browser gate last recorded
385 checks, 0 failed, 0 blocked (run 121, 10 December 2026) with the external
SpiderMonkey shell present; it was not re-run on this tree.
