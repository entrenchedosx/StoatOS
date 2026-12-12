# StoatRender: straight-edge glass fast path

> Record of this renderer change on the tree at the time. Budget and gate numbers in it are
> historical; current results are in [VALIDATION.md](VALIDATION.md).

**Status:** IMPLEMENTED, GUEST-MEASURED, BIT-IDENTICAL. This is the first
StoatRender change to the real StoatGlass compositor. It does not claim the full
StoatRender programme, GPU acceleration or a new scene graph.

Starting `HEAD` for this work was `7cafc73` (`main`), a historical revision. The product remains a
CPU-only renderer: QEMU supplies a linear framebuffer, StoatOS has no shader
loader, command submission, GPU fence or display engine behind a 3D API, and no
shader is executed. No GPU path was added.

## What the compositor already had

The StoatGlass renderer is not a blank slate. Before this change it already had:

- a retained `Surface` per window and persistent window geometry in
  `kernel/src/wm/`;
- rectangular damage `Region`s with a 32 px material margin, and occlusion
  culling for windows above each surface (`kernel/src/wm/occlusion.rs`);
- a per-window glass-body cache whose key is the backdrop epoch, frame, focus
  and material, with the offscreen render asserted bit-identical to the direct
  path;
- a CPU material pipeline: a 4/8-pixel blur grid, separable box blur,
  luminance-adaptive tint, a signed-distance rounded silhouette, a refractive
  bezel with optional dispersion, lighting and precomputed window shadows;
- a damage-driven desktop loop that sleeps in `wait_for_interrupt` when nothing
  changed.

The main cost was measured in Phase 15-20 and is reported in
[PERFORMANCE_BASELINE.md](PERFORMANCE_BASELINE.md): the lens family of `liquid`
is the largest single recurring material cost. The per-window body cache
already removes it for settled, unchanged windows. During a drag the cache is
deliberately bypassed because every pointer move changes the backdrop, so the
lens is the live hot path that matters.

## What changed

Only `crates/stoat-gfx/src/liquid.rs` changed.

### Straight-edge lens sampling

Every bezel pixel computes a signed distance and an outward normal. At a
straight edge that normal is exactly one axis (`nx == 0` or `ny == 0`). The
original `sample()` then performs a four-tap bilinear sample even though the
sample's other coordinate is a pixel centre: two taps have weight zero and the
remaining vertical/horizontal interpolation returns zero weight.

The new `sample_horizontal` and `sample_vertical` evaluate exactly the same
result with the two live taps and one `lerp_packed`. They keep the same clamped
fallback outside the readable rectangle, including at buffer and damage edges.
Corners still use the general four-tap sampler.

This is a substitution, not an approximation: the generic and specialised
samplers are asserted equal at pixel centres across valid and out-of-range
positions in `axis_samples_are_the_general_sampler_at_pixel_centres`. The
offscreen-body pixel-identity test still passes unchanged.

No material parameter, grid resolution, blur radius, tint, dispersion, corner
radius or blend order changed. No visual output changed.

### Rejected during measurement

- **Cell-grouped body write.** Hoisting the grid index out of `fill_interior`
  was measured in the same harness. The first optimized leg's body write rose
  from 6.31 to 7.39 ms per surface, so the loop was reverted before the final
  build. It is not present in this commit.
- **Scratch-buffer zeroing removal.** Reusing the already-sized `GlassScratch`
  buffers without clearing them did not produce a robust grid saving across the
  paired legs. It was removed from the final patch rather than kept as an
  unproven memory micro-optimization.

## Measurement method

The comparison uses the existing real-guest harness:

```text
cargo xtask perf --tcg --mem 1024
```

This boots the product desktop, opens and closes six applications, drags a
window for 400 real pointer steps, holds the snap preview up, and reports the
desktop's own TSC-based stage counters. It is QEMU 11.1/OVMF on Windows 11,
TCG software emulation, 1280x800, 1024 MiB, debug/opt-level-2 kernel. These are
not hardware numbers.

Two baseline legs and one final optimized leg were run in the same period; the
original files were restored from `HEAD` for the second baseline and the patch
put back immediately afterwards. The paired legs exist because the repository's
own Phase 14-20 notes establish that frame medians drift between host
campaigns.

Evidence is under `build/stoatrender/`:

- `perf-before.txt` and `session-before.log` - baseline, first leg;
- `perf-baseline2.txt` and `session-baseline2.log` - baseline, paired second leg;
- `perf-after-lens.txt` and `session-after-lens.log` - final optimized leg;
- `perf-after-grouped.txt` - rejected grouped-write experiment;
- `perf-after-clean.log` - intermediate scratch experiment, not the final tree.

### Results per `liquid` surface

Medians over every one-second `desktop: liquid:` window in each session
(112, 119 and 124 windows). The surface mix is the same harness sequence; a
single final second is not used because the final snap-preview scene differs
between legs.

| Per surface | Baseline 1 | Baseline 2 | Final | Final vs base 1 / base 2 |
| --- | ---: | ---: | ---: | ---: |
| Blur grid | 1,024 us | 994 us | 1,006 us | -2% / +1% |
| **Lens** | **4,636 us** | **5,034 us** | **4,119 us** | **-11% / -18%** |
| Body write | 3,227 us | 3,392 us | 3,580 us | +11% / +6% |
| **Whole `liquid`** | **9,063 us** | **9,371 us** | **8,665 us** | **-4% / -8%** |

The lens is the code that changed and it is lower than both baseline legs.
The body-write loop did not change; its run-to-run movement is host variance,
not a claimed improvement. The whole-material reduction is therefore smaller
than the lens saving and is reported as a range, not a precise percentage.

### Drag workload

The harness reports the desktop's mean frame over the drag phase, not a
selected frame.

| Drag phase | Baseline 1 | Baseline 2 | Final |
| --- | ---: | ---: | ---: |
| Frame mean, median of 14 two-second windows | 67,951 us | 72,677 us | 67,136 us |
| Window glass | 25,968 us/frame | 28,051 us/frame | 25,882 us/frame |
| Damaged pixels, mean | 361,256/frame | 348,851/frame | 355,051/frame |

The final drag glass is flat against baseline 1 and 7.7% below baseline 2. The
final frame is 1.2% below baseline 1 and 7.6% below baseline 2. **The drag
frame gain is not separable from host variance** and is not claimed as a fixed
speedup. What is claimed is the per-surface lens reduction, measured on the
same code path and over the whole session.

The retained per-window body cache continued to work in the final leg: the
guest reported **1,862 pieces reused / 519 M pixels reused / 321 rebuilds** by
the end of the session. The drag phase reports zero reuses because the existing
`SKIP_REBUILD_WHILE_GRABBED` rule deliberately draws the live path while a grab
is active; this change speeds that live path instead of changing the cache
policy.

Session-wide frame-composition medians were 46.26/46.53 ms before and 42.25 ms
after. That is directionally consistent, but other stages also moved between
legs, so it is context, not attribution.

### Frame pacing, idle and memory

The perf harness reports per-two-second window distributions, not a true
per-frame p99; it is therefore reported as p50/p95 of the phase windows:

| Drag phase | Baseline 1 | Baseline 2 | Final |
| --- | ---: | ---: | ---: |
| Phase-window mean, p50 | 67,951 us | 72,677 us | 67,136 us |
| Phase-window mean, p95 | 73,989 us | 76,885 us | 73,164 us |
| Worst frame in a window, median | 75,771 us | 84,196 us | 80,902 us |
| Worst frame in a window, p95 | 90,382 us | 94,311 us | 167,846 us |

The final leg's worst-frame p95 contains a single large host hitch; it is not a
lens result and is shown rather than excluded. The mean-frame p95 is lower than
both baselines.

A real per-frame p99 for this exact glass-drag workload was **not measured**.
`smoke02` runs `gui-bench` and reads the kernel's per-frame histogram, but that
is an 800x600 opaque-client presentation workload, not StoatGlass, and most of
its frames were preempted by the harness. It is not presented as a glass p99.

Idle was measured by `cargo xtask liquid`, which leaves the desktop untouched
for seven seconds. It composed **19 frames in 7 s, 32,893 us of composition per
second (3.3% of one guest CPU-second)** while the clock and Terminal caret were
the only repaint sources. This is a CPU-time proxy measured by the guest, not a
wall-power or hardware-idle claim.

Glass scratch peak remained **332 KiB** in every perf leg. The change adds no
allocation, cache or persistent pixel buffer. The per-window body-cache memory
is unchanged.

## Regression gates

Final-tree runs are stored under `build/stoatrender/gates/`. A gate not run
would be listed as not run, never as passing.

| Gate | Result |
| --- | --- |
| `cargo fmt --all -- --check` | **PASS** |
| `cargo xtask lint` | **PASS** |
| `cargo xtask test` | **PASS, 608 tests / 24 suites, 0 failed** (the new sampler test is one of them) |
| `cargo xtask ctest --tcg --mem 1024` | **PASS, 67/67** over two boots |
| `cargo xtask liquid --tcg --mem 1024` | **PASS, 33/33**, including the seven-second idle gate |
| `cargo xtask smoke02 --tcg --mem 1024` | **PASS, 150/150** |
| `cargo xtask bootlimit` | **FAIL, 7 checks / 1 failed**. The 2,799 KiB padded budget image stops with `PANIC: High memory allocator: Out of memory`. The product initramfs is 2,793 KiB. This is the existing failure caused by the unrelated dirty kernel networking work (boot ELF 3,266 KiB), not by this renderer change; it is recorded, not hidden |

Visual check: the final `liquid` run captured the desktop, overlapping glass
windows and a glass menu over the wallpaper. I inspected
`l02-desktop-dock-and-bar.png`, `l09-overlapping-windows.png` and
`l16b-glass-menu-over-rocks.png` from the run's screenshot directory. Backdrop
blur, rounded transparencies, dock/menu materials, shadows and crisp text are
present; no stale-body or trail artefact was visible in those still frames.
This is a visual check of still captures, not proof of every animation.

Evidence: `build/stoatrender/gates/` and
`build/validation/debug-tcg-1024m-liquid-disk128m/`.

## Security and correctness

- The two specialised samplers clamp to `readable` exactly as the general
  sampler did. The host test exercises negative and beyond-edge positions, so a
  fast path cannot read outside the compositor's validated backdrop region.
- No `unsafe`, no new shared memory, no client-controlled dimensions, no new
  allocation and no change to surface ownership or epoch validation.
- CPU-0 containment and the unresolved TIG-SEC-002 work are untouched. No SMP
  renderer or worker pool was introduced.
- The only arithmetic difference is the removal of two zero-weighted bilinear
  taps; the remaining taps and weights are identical, which the tests assert.

## What is still not done

StoatRender is not complete. The following are explicitly **not implemented**
and must not be inferred from this change:

- tile-based or sparse-strip rasterisation;
- SIMD composition or runtime CPU feature dispatch;
- a shared, multi-surface backdrop cache or multiscale blur;
- GPU shader execution, command submission or a render graph;
- a full 1080p/60 FPS claim, hardware frame times or input-to-photon latency on
  physical hardware;
- a fixed -11%/-18% whole-frame speedup. The measured, attributable result is
  the per-surface lens reduction; frame-level results overlap host spread.

The next highest-value renderer work is a shared backdrop representation keyed
by the actual z-order input and material, so overlapping glass does not rebuild
the same blur independently. That needs its own cache-key and stale-pixel tests;
it was not attempted here.
