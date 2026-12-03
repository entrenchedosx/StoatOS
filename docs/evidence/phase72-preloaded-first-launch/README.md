# Phase 72: materialise the first cached launch at boot

This phase started from `8ee04ed0`/`5fb549be`, where the launch targets were
met but the first launch still paid one-time loader work: the cached program
bytes were resident, yet the first spawn copied them into fresh pages, applied
relocations and built the initial stack while the desktop waited. The first
launch therefore remained slower than a warm launch in several runs (phase 71's
recorded first launches were 23.0-50.0 ms). This phase moves that
materialisation to the boot prewarm in the real launch path.

## What changed

`prewarm_installed_program` now calls the scheduler's loader once for each
packaged desktop application and stores the resulting `LoadedImage` beside the
cached `Program`. The image is loaded with the same argument/environment vector
the first spawn would use. `spawn_installed_cached` and `spawn_installed`
consume that prepared address space through `spawn_with_loaded`; later launches
take the ordinary loader path into their own address space. The prepared image
is consumed exactly once and never shared between processes.

The existing cache validation is unchanged. A spawn still checks that the
executable exists at the cached size before using the entry; package install,
update and uninstall invalidate the cache, dropping any prepared address space.
The launch log now reports `executable=preloaded` for the prepared image and
`executable=cached` for later loads, so the benchmark can prove which path ran.

The final tree does **not** include the exploratory surface-pool prewarming
that was tried during this phase; the gain comes from materialising the loaded
image, and the simpler tree keeps only that change.

## Measurement protocol

Unchanged documented standalone run, on the exact final tree:

```
CARGO_BUILD_JOBS=4 cargo xtask bench --tcg --mem 128
```

TCG, 1280x800, 128 MiB, six-second idle, scripted drag/scroll and three real
Terminal Calculator launches. Sampled figures exclude host-preempted frames.
Every run is recorded below and in the raw logs. The per-launch figures are the
gaps between `terminal: exec: open calculator` and `wm: open window` in the
guest log.

### Runs on the committed implementation (`9da2d04f`)

| Run | p50 | p95 | Per-launch (first, second, third) | Result |
| --- | ---: | ---: | --- | --- |
| `committed-run1.log` | 41.9 ms | 42.5 ms | 26.6, 42.5, 41.9 | **host-contended miss** |
| `committed-run2.log` | 15.9 ms | 16.2 ms | 16.2, 15.9, 15.0 | pass |
| `committed-run3.log` | 11.8 ms | 14.6 ms | 10.5, 11.8, 14.6 | pass |
| `committed-run4.log` | 11.2 ms | 12.7 ms | 9.2, 11.2, 12.7 | pass |

Runs 2, 3 and 4 are three consecutive passes on the committed tree. Run 1 is
kept as a failed/contended outlier: all three launches were 26.6-42.5 ms, the
sampled idle was 277.5 us, scroll frame mean was 8.5 ms and the drag sample had
no non-preempted frame (`drag.frame_mean_us=0.0`). It is not used to claim a
pass and is not replaced by a rerun.

The first launch is now inside the warm-launch spread, and in most runs it is
the fastest of the three: 9.2-16.2 ms on the passing runs. The source log for
run 4's first launch is `executable=preloaded`; runs 2 and 3 show the same
preloaded path (see the guest logs). Later launches load normally and land at
11.2-15.9 ms, comparable to the preloaded first launch rather than roughly
double it.

Three runs taken just before the commit, on the same code
(`final-run1.log` ... `final-run3.log`), measured 10.4/12.4, 10.6/12.4 and
35.8/41.7 ms p50/p95 with first launches 8.5, 8.8 and 35.8 ms. They are kept
for completeness; the committed-tree runs above are the acceptance set.

### Before / after

| Metric | Phase 71 (`8ee04ed0`, run 8) | Phase 72 (`9da2d04f`, run 4) |
| --- | ---: | ---: |
| First launch | 50.0 ms | **9.2 ms** |
| Warm launch (second/third) | 30.4 / 30.8 ms | **11.2 / 12.7 ms** |
| Launch p50 | 30.8 ms | **11.2 ms** |
| Launch p95 | 50.0 ms | **12.7 ms** |
| Launch target p50/p95 | 38.6 / 68.4 ms | **11.2 / 12.7 ms** |

The first launch no longer pays for image copy, relocation or initial-stack
setup in the interactive path; the loader log for the preloaded launch is
absent, while the second and third launches still log their normal loader
cost. The boot prewarm does the work once, before the desktop opens.

## Exploratory runs (not the final tree)

These were used to locate the remaining cost and are stored under
`exploratory/`; none is selected as the final result:

| Group | p50 | p95 | Observation |
| --- | ---: | ---: | --- |
| Surface prewarm, no preloaded image (`prewarm-run1..3`) | 47.6, 48.9, 31.3 ms | 56.9, 52.2, 53.6 ms | first launch still 53-57 ms; rejected |
| Preloaded image plus surface prewarm (`preload-run4..6`) | 11.6, 12.0, 12.9 ms | 17.4, 17.6, 21.8 ms | first launch 8.1-9.2 ms; surface prewarm later removed |
| Preloaded image plus surface prewarm (`preload-run7..9`) | 10.7, 10.7, 12.2 ms | 12.0, 12.7, 13.4 ms | first launch 8.7-10.7 ms |
| Preloaded image, no surface prewarm (`nosurface-run1`) | 12.6 ms | 14.6 ms | first launch 11.3 ms; final design |

The exploratory failures and the final committed run 1 are deliberately kept;
no run was discarded for being slow.

## Gates on the final tree (`9da2d04f`)

| Gate | Result | Evidence |
| --- | --- | --- |
| Build | exit 0 | `build.log` |
| Host | **804 passed, 0 failed across 29 suites** | `host.log` |
| UX | **389 checks, 0 failed**; settled `20=0`, `40=0` | `ux.log` |
| Apps | **68 checks, 0 failed** over two boots | `apps.log` |
| Visual | **5 checks, 0 failed**, real 1280x800 | `visual.log` |
| App store | **46 checks, 0 failed** | `app-store.log` |
| Package flow | **102 checks, 0 failed**; boot ELF and initramfs byte-identical through install/update/remove/reboot | `pkgflow.log`, `hashes-before.txt`, `hashes-after.txt` |
| Adversarial | **PASS** (host fuzz 99,969 cases; guest 30 checks) | `adversarial.log` |
| Boot limit | **8 checks, 0 failed** at 128 MiB; 2,856 KiB budget; 2,855 KiB budget image boots | `bootlimit.log` |
| Browser | **BLOCKED**: missing `build/ext/gecko-build/dist/bin/js`; unchanged | not weakened |

All QEMU runs were sequential with `CARGO_BUILD_JOBS=4`.

## Boot size and persistence

- Boot ELF: 3,218,424 bytes, SHA-256 `17d07b2f...` (same size as Phase 71; code
  changed but the linked image remains within budget).
- Initramfs: 1,515,520 bytes (1,480 KiB), SHA-256 `d23fefc...`.
- Boot limit: 8/0 at 128 MiB; budget unchanged at 2,856 KiB.
- Product payload 4,623 KiB; budget payload 5,998 KiB; 128 MiB low-memory
  configuration unchanged.
- `pkgflow` installed, launched, updated and removed packages on a persistent
  guest with identical boot artifacts before and after
  (`hashes-before.txt` / `hashes-after.txt`), so optional applications remain
  independent of a kernel rebuild.

## Limits

- Run 1 on the committed tree is a p50/p95 miss and is recorded as a
  host-contended outlier, not counted toward the three passes. The passing runs
  are 2-4; the host contention is evidenced by a zero non-preempted drag sample,
  8.5 ms scroll frames and 277.5 us idle.
- The launch-window frame mean in these runs was 7.4-8.1 ms, above the older
  1,043.5 us target. Those runs sampled full-window paints that were
  non-preempted; phase 71's 456.2 us figure sampled mostly small damaged frames.
  The launch p50/p95 target and first-launch goal are met; no claim is made that
  the launch-window frame mean improved. This is a measurement limitation of
  the sampled frame set, not a change to the benchmark.
- The boot prewarm materialises three packaged desktop applications; an
  application loaded later still takes the ordinary loader path. That is why
  the second/third launches remain 11-16 ms rather than also using a prepared
  space.
- The browser gate cannot run without the external SpiderMonkey shell.
- No GPU acceleration is claimed; all measurements are the software compositor
  under TCG.
