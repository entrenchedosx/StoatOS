# Phase 67 desktop performance evidence

This directory contains raw, re-derivable measurements of the booted StoatOS
desktop. See `docs/PERFORMANCE_DESKTOP_67.md` for analysis and the fix.

## Configuration

- Host: Windows desktop (same host for all six runs, no other QEMU guest).
- Build: project optimized debug profile (`cargo xtask build`), kernel
  `bench` + `paint-bench` counters.
- Emulator: QEMU TCG, no hardware acceleration.
- Guest: 128 MiB RAM, 1280x800, 128 MiB writable data disk.
- Harness: `cargo xtask bench --tcg --mem 128` (`bench` is now 128 MiB by
  default as well).
- Repetitions: three before runs and three after runs.
- Warm-up: 1.1 s after desktop attach, before the 6 s idle sample.
- All QEMU runs were sequential.

## Run order

The same `xtask/src/bench.rs` was used for both sides. For the before series,
`kernel/src/apps/terminal/mod.rs` was temporarily restored from `HEAD`; the
after series used the committed Terminal cache. The worktree was restored
before the after series.

1. `before-run1` — baseline Terminal
2. `before-run2` — baseline Terminal
3. `before-run3` — baseline Terminal
4. `after-run1` — cached wrapped rows and reusable paint buffers
5. `after-run2` — same
6. `after-run3` — same

Each `*-result.txt` is the flat `key=value` report written by the harness. Each
`*-guest.log` is the complete guest serial transcript containing every
one-second `desktop: bench` line and every 16th `terminal: bench paint` line.
The `bench-*.log` files are the harness stdout, including the table it prints
for older committed baselines.

`summary.txt` is generated from the six reports by `summarize.py`; it records
median, min, max and spread for every key. It is a convenience index, not a
replacement for the raw files.

## Result headline

The fixed metric is the Terminal's per-paint allocation count:

- scroll phase: 135 allocations/paint in all three before runs; 14 in all
  three after runs (−89.6%, zero spread);
- launch-window phase: median 75.6 before (72.9–75.6) and 19.1 after
  (17.0–19.1) (−74.7%).

Frame time, input latency, idle CPU, launcher startup and presentation time
were unchanged within the observed host/TCG ranges; the analysis document
lists the individual ranges and does not claim a broad frame-time speedup.
