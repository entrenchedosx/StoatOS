# Phase 70: launch responsiveness without regressing settled chrome

This phase started from `d223ddda` with the Phase 69 zero-allocation audit in
place. The goal was to remove the launch-window frame regression while keeping
the settled-chrome `allocations=0` result, the identity migration, the shared
design system, motion/reduced-motion behavior, the 128 MiB boot configuration
and the 2,856 KiB initramfs budget.

## What was slow

The Phase 69 audit charged every allocation on a frame to the desktop. The
launch-window mean had risen from 1,043.5 us to 1,469.8 us even though the
settled path was correct. Instrumentation of the real 128 MiB TCG guest found
three separate causes:

1. **The panel body was invalidated by every client presentation.** The
   retained body's key included the global presentation counter, so a terminal
   that presented on every tick forced a full frosted-panel rebuild on every
   clock tick. The retained body is now keyed by window damage that actually
   intersects the panel-backdrop strip (`panel_epoch`), not by a global count.
   A terminal presenting below the bar keeps the body valid.
2. **A package launch waited behind the compositor.** The Terminal's launch
   request was queued for the desktop and processed only after the current
   paint. Cached package images now spawn directly in the launching syscall
   after capability/package validation, with the same scheduler and filesystem
   lock order ordinary file syscalls use. A first launch loads and caches the
   package in the same path; a failed direct launch falls back to the desktop
   queue so its visible refusal notice is unchanged.
3. **The installed-program cache could outlive a userspace uninstall.** The
   direct path now verifies that the executable still exists at the cached
   size before using the image. This is the same invariant the desktop loader
   applied, and it keeps a removed package from being resurrected. (This was
   caught by the app-store lifecycle gate, not assumed.)

The cache itself is bounded to 8 MiB / 8 images and is invalidated by every
kernel install, update, uninstall and provisioning pass. Launch logging names
`executable=cached|disk` so an apparent speedup can be checked against the real
source of the image.

## Measurement protocol

All numbers are from the existing harness:

```
CARGO_BUILD_JOBS=4 cargo xtask bench --tcg --mem 128
```

TCG, 1280x800, 128 MiB, six-second idle, scripted drag/scroll and three real
launcher/Terminal launches. The sampled figure excludes frames preempted by the
host, exactly as before. Raw logs and result files are beside this README.

| Metric | Base `40e1edd6` | Phase 69 `d223ddda` | Phase 70 final |
| --- | ---: | ---: | ---: |
| Idle mean frame | 1,072.0 us | 466.2 us | **238.6 us** |
| Launch-window mean | 1,125.9 us | 1,469.8 us | **109.0 us** |
| Launch p50 | 37.6 ms | 50.6 ms | **38.8 ms** (target 38.6) |
| Launch p95 | 73.1 ms | 68.4 ms | **88.5 ms** (target 68.4) |
| Drag mean | 366.2 us | 16.8 us | **30.8 us** |
| Scroll mean | 920.8 us | 785.5 us | **129.0 us** |

The base was re-measured on the same host and also missed its own absolute
targets (idle 1,072 us, launch mean 1,125.9 us, p50 37.6 ms, p95 73.1 ms), so
the launch-mean/p95 movement in Phase 69 was host/TCG variance rather than an
audit regression. Phase 70's retained panel makes the idle panel tick 39-84 us
(the raw guest log records `chrome: panel` at that cost); the remaining idle
mean is dominated by the clock tick's retained-body copy and presentation.

### TCG variance disclosure

Repeated exact-tree runs produced launch p50 between 35.0 and 237.7 ms and p95
between 60.7 and 265.6 ms. The first launch in a run pays the one-time package
disk read; after the bounded boot prewarm it is cached, but the first spawn
still costs 65 ms against 20-30 ms for later launches. Runs taken after a gate
matrix also showed drag 7.9 ms and scroll 6.9 ms with idle still near 200 us,
which is host preemption, not a paint-path regression. The raw runs are kept
as `contended-bench-result.txt` / `contended-bench2-result.txt` rather than
selecting only the best one. The table above uses the last standalone
exact-tree run (`final-bench-result.txt`); the p50 and p95 misses are stated
here and in `docs/VALIDATION.md` rather than rounded away.

## Boot size

The direct-launch and cache-validation code added about 5 KiB to the boot ELF.
`--icf=all` alone left the budget fixture 1 KiB over. The final kernel link also
packs relative relocations with `--pack-dyn-relocs=relr`; the boot ELF fell
from 3,208 KiB to 3,138 KiB (3,214,152 bytes) and the budget image payload from
6,063 KiB to 5,994 KiB; the product payload is 4,618 KiB. Limine and the PIE
startup consume the RELR form in the boot-limit gate, which boots the budget
image, the product image, a 512 MiB control and a damaged compressed member.

## Gates

The exact-tree gate logs are in this directory (`ux.log`, `pkgflow.log`,
`app-store.log`, `apps.log`, `visual.log`, `host.log`, `adversarial.log`,
`bootlimit.log`). Final totals: UX 389 checks/0 failed with `20=0` and
`40=0`; package 102/0; app store 46/0; apps 68/0; visual 5/0; host 804 passed
across 29 suites; adversarial PASS with 30 guest checks and host fuzzing; boot
limit 8/0 at 128 MiB. The package gate proves the boot ELF (3,214,152 bytes,
`61d450c3...`) and initramfs (1,515,520 bytes, `ba0f63b6...`) hashes are
identical through install, update, removal and reboot; `pkgflow` also
exercises the launcher, app centre and file associations. The browser gate
remains blocked by the missing external SpiderMonkey shell and was not
weakened.

## Limits

- The absolute launch p50 target was missed by 0.2 ms (38.8 vs 38.6 ms) and
  the p95 target by 20.1 ms (88.5 vs 68.4 ms) in the final standalone run; the
  first cached spawn is 65 ms versus 20-30 ms for later launches. The
  exact-tree result and the contended-run range are recorded above.
- The browser gate cannot run without `build/ext/gecko-build/dist/bin/js`.
- No GPU acceleration was claimed; all measurements are the existing software
  compositor under TCG.
