# StoatRender II: retained backdrop bodies and z-aware invalidation

> Record of this renderer change on the tree at the time. Budget and gate numbers in it are
> historical; current results are in [VALIDATION.md](VALIDATION.md).

This phase makes the existing StoatGlass compositor reuse more of the work it
already retained. It does **not** add a global backdrop texture: two glass
windows at different z-order positions do not necessarily see the same pixels,
so a cache keyed only by geometry would be incorrect.

The reusable unit remains a window's **glass body**: the blurred, tinted and
lensed image of the scene under that window, rendered at the window's real
position. The change is in when that body may be kept, and in which windows a
change is allowed to invalidate.

Evidence is in `build/stoatrender2-*` and
`build/validation/glassmulti/` for the runs quoted below. All numbers are from
QEMU TCG, 1280x800, 1024 MiB, not hardware.

## Starting point

- Starting HEAD: `bd454f7f38d9c75fc61dda6d5b323e7f465c8efe`.
- Previous phase's straight-edge lens sampler in `crates/stoat-gfx/src/liquid.rs`
  is preserved unchanged.
- The existing window body cache lives in `kernel/src/wm/window.rs`; the
  compositor's bottom-to-top paint loop is in `kernel/src/wm/mod.rs`.
- There is still no GPU path, SIMD compositor, tile rasteriser or shared
  multi-surface blur texture.

## Dependency model

The compositor paints the wallpaper, desktop shortcuts, windows bottom-to-top,
the dock and overlays, then the cursor. While it paints a window, the canvas
contains exactly the layers below that window. A window's glass therefore
depends on:

1. the screen rectangle it covers, plus `MARGIN` (32 px) for the lens and blur;
2. the material/focus blend used to render the body;
3. the pixels of every layer **below** it that intersect that rectangle;
4. the screen-space cell phase, which is preserved in the offscreen body.

A window's own client content is composited **over** its glass body and is not
an input to the body. A window **above** another cannot change the lower
window's backdrop. These two facts are what make the invalidation rules below
possible.

## What changed

### 1. A captured window is the only direct-path window during a drag

Before, any live move or resize set `live = true` for **every** window. Every
window then skipped body rebuilding (`SKIP_REBUILD_WHILE_GRABBED`), so a single
dragged window forced all visible glass in the cascade through the full blur
and lens path on every move.

Now the manager passes `live` only to the window named by `Grab::Move` or
`Grab::Resize`. Every other retained body is blitted. This is correct because a
window below the dragged one does not sample it, and the dragged window is
raised to the top when its title is pressed.

### 2. Invalidation follows z-order and actual overlap

`invalidate_glass_above(index, changed)` bumps only windows above `index` whose
glass region intersects `changed` (frame plus the 32 px lens margin). The old
`invalidate_glass()` calls in move, resize and settle paths invalidated every
window, including windows entirely below the change.

Applied to:

- content/frame repaints in `update`;
- geometry animation and focus/lift springs;
- drag moves;
- resize movements;
- maximise, snap and restore placement.

Wallpaper changes, icon visibility, z-order changes, window creation and window
destruction still use the conservative all-window invalidation: those can
change the backdrop under any window.

### 3. A body is retained across a same-size move, not thrown away

`move_window` and edge resizes now call `invalidate_glass` on the moved window
so its retained surface is re-phased to the new frame; the surface allocation is
kept when the size is unchanged. Other windows keep their bodies. This avoids a
full-surface allocation and zero-fill for every drag frame.

### 4. A global retained-body budget

Each body was already capped at 6 MiB. A scene with many windows had no total
cap. `MAX_TOTAL_GLASS_CACHE_BYTES` is now **32 MiB** across all windows. A
window whose body does not fit draws directly and may retry after another
window closes. `/sys/memory` reports `wm_glass_cache_kib` separately from
`wm_backing_kib`.

## Invalidation rules

| Event | Body of changed window | Bodies above | Bodies below |
| --- | --- | --- | --- |
| Client content or title repaint | kept | bumped only if the changed rect intersects their glass region | untouched |
| Window drag / resize | re-phased, then direct while grabbed | bumped if old or new footprint overlaps | untouched |
| Focus spring / lift | key checks focus; lift does not alter the body | bumped if the extent overlaps | untouched |
| Move behind another window | re-phased | bumped if overlap | untouched |
| Lower window minimised | kept (its backdrop is unchanged) | bumped if the old extent overlaps | untouched |
| Desktop icon moves | kept | bumped only where the icon rect intersects their glass region | untouched |
| Z-order change | all invalidated | all invalidated | all invalidated |
| Wallpaper / icons / glass tier | all invalidated | all invalidated | all invalidated |
| Window opens, closes or is destroyed | all invalidated | all invalidated | all invalidated |

The 32 px test is exact for the current material table: `MARGIN` is the largest
`GlassParams::reach()` across tiers and materials (asserted by the existing
`the_repaint_margin_covers_the_reach_of_every_tier_and_material` test). The
margin is applied by the single `glass_depends_on` predicate used for every
invalidation site. The identity between the retained body and a direct render
is asserted pixel-for-pixel by `stoat_gfx::liquid::tests::
offscreen_body_is_pixel_identical`, including flush against the framebuffer
edge where lens clamping and the readable region differ.

## Cache key and lifetime

A body is owned by exactly one `Window`; there is no cross-window entry to
alias. Its key is the exact frame rectangle, the quantised focus value, and a
per-window `backdrop_epoch`. A dimension match alone never reuses a body.
`backdrop_epoch` is bumped by the invalidation rules above; wrapping is defined
(and unreachable in practice).

The body surface is kernel-owned. A client's pixels are never an input to the
body: they are copied into the window's own surface and blended over the body.
Destroying the window drops the surface; the manager's 32 MiB total cap is
recomputed from live windows, so a client crash or exit cannot leave a cache
entry pointing at released client memory. The body is allocated with
`Surface::try_new` and its region arithmetic is checked (`w * h * 4`), so a
hostile frame cannot wrap the size calculation. No `unsafe` was added.

## Overlapping-glass scene

`cargo xtask glassmulti --tcg --mem 1024` boots one desktop, grows a cascade
from one to eight glass windows, and drags the top window through the same
200-step path at each size. It records the guest's two-second window means,
per-stage paint costs, damaged pixels, cumulative retained-body reuse/rebuild
deltas and a PNG after each drag. There are two baseline boots and four
optimized boots. Every run is listed; none was discarded as an outlier.

| Windows | Frame mean p50, baseline | Frame mean p50, optimized | Glass stage, baseline | Glass stage, optimized | Body reuse events, optimized |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 51.6 / 49.0 ms | 52.9 / 51.8 / 52.3 / 56.7 ms | 22.4 / 22.0 ms | 22.8 / 22.5 / 22.8 / 23.7 ms | 4 |
| 2 | 66.7 / 65.1 ms | 70.0 / 66.0 / 64.5 / 75.3 ms | 33.3 / 31.5 ms | 33.2 / 32.2 / 30.5 / 33.4 ms | 0–12 |
| 4 | 111.3 / 104.0 ms | 110.3 / 106.4 / 104.6 / 117.8 ms | 37.6 / 35.6 ms | 32.1 / 33.9 / 33.4 / 34.9 ms | 293–337 |
| 8 | 133.4 / 136.0 ms | 124.5 / 116.6 / 114.8 / 137.5 ms | 47.7 / 47.3 ms | 33.3 / 33.2 / 31.2 / 33.5 ms | 776–981 |

The consistent, attributable result is the **glass-stage cost**, not frame time:

- eight windows: glass stage **31.2–33.5 ms**, versus 47.3 / 47.7 ms, a
  **29–35% reduction in every optimized run**;
- four windows: glass stage **32.1–34.9 ms** versus 35.6 / 37.6 ms, lower in
  every optimized run but by only 2–15%;
- two windows: 30.5–33.4 ms versus 31.5 / 33.3 ms, within run and host spread;
- one window: 22.5–23.7 ms versus 22.0 / 22.4 ms, 1–6% higher and not a
  material regression, but also not a single-window speedup.

Eight-window frame time is **not claimed as a stable win**. The optimized runs
span 114.8–137.5 ms against baseline 133.4 / 136.0 ms. The best run is 6–8%
below baseline, but the last optimized run (137.5 ms) matches the slower
baseline and was slower at every window count, including one window (56.7 ms),
which indicates host drift during that boot. Its p95 was still lower
(153.1 ms versus 238.8 / 257.1 ms), and its worst-frame p95 was 310.7 ms versus
362.6 / 366.8 ms. Treat those as observations from that run, not a guaranteed
frame-rate improvement.

Retained-body reuse rose from 5–9 pieces in the baseline drag phase to 776–981
in the optimized eight-window runs; the last run reused 814 and rebuilt 1. The
four-window phase reused 293–337 pieces. This is the direct evidence that the
repeated work was removed, independent of frame-time noise.

These are **two-second window distributions**, not per-frame p50/p95/p99. A
true per-frame p99 of glass drag was not captured. Cache hits are measured as
the guest's cumulative `glass cache: ... reused ... rebuilt` delta over the
phase, not as a synthetic hit-rate percentage.

### Memory

With eight windows alive, `memprobe` reported:

- `wm_backing_kib=25047`;
- `wm_glass_cache_kib=13785`;
- cap: 32768 KiB.

The material scratch remained bounded by its existing hard caps (the previous
phase measured 332 KiB). No new persistent image, texture or framebuffer was
added. The body cache is heap-backed and is released with the window.

## What is not implemented

- A cross-surface **shared blurred texture**. Two overlapping windows at
  different z-order positions have different composited inputs; the measured
  reuse is of each surface's retained body across frames, not of one window's
  blur output by another window.
- Tile-based rasterisation, sparse strips, SIMD dispatch, multiscale blur,
  GPU command submission or shader execution.
- A per-frame p99, hardware frame times, 60 FPS, or input-to-photon latency on
  physical hardware.
- A resize or scrolling benchmark. The shared code path is exercised by drag,
  open/close, focus, maximise, restore and menu tests, but those workloads are
  not separately timed here.

## Boot-limit result

The 128 MiB failure was a **stale module budget**, not the product image:

- at the failure, the debug boot ELF was 3266 KiB and the old 2800 KiB
  budget's padded module produced a 6065 KiB payload, past the 6050 KiB
  payload last known to boot at 128 MiB; Limine reported its own
  `High memory allocator: Out of memory`;
- the final debug boot ELF is 3270 KiB, the product initramfs 2609 KiB and
  the payload 5879 KiB;
- the 2610 KiB damaged-member recovery image still reached the desktop at
  128 MiB.

`MODULE_BUDGET_KIB` is therefore lowered from 2800 to **2768 KiB** (the tested
2767 KiB budget image is a 6038 KiB payload), not raised. `cargo xtask bootlimit
--tcg` now passes 7/7, including the 2767 KiB budget image and the 128 MiB
damaged-member product image.
`cargo xtask perf` carries a packaged test fixture and boots at 1024 MiB, so it
uses the repository's documented large-fixture path instead of pretending that
fixture fits the 128 MiB product budget.
