# TigerMC native renderer performance

This page records measured work on the native TigerMC viewer. It is deliberately
separate from the port's compatibility claims: the viewer is still a partial
Horizon-scene inspector, not a playable Minecraft client.

## Configuration

| Item | Value |
| --- | --- |
| Host | Windows 11, QEMU 11.1, OVMF, TCG, one vCPU |
| Guest | TigerOS 0.4 game extension, 1024 MiB |
| Raster | 240x135 rays, presented in a 640x400 shared surface |
| Scene | `build/tigermc-assets` (32x384x32, seed 1337, 14 palette entries) |
| Benchmark | `cargo xtask tigermc --run --tcg --mem 1024 [--release]` |

`BENCH` is printed by the viewer on exit and now includes median and p95 frame
time in addition to the original mean fields.

## Measured result

| Measurement | Baseline (`run4`, debug opt-level 2) | Final (`run7`, release) |
| --- | --- | --- |
| First-boot render mean | 478,701 us | 460,026 us |
| First-boot median frame | 508,977 us (later runs) | 434,834 us |
| First-boot FPS | 2.06 | 2.07 |
| Reboot render mean | 415,066 us | 423,510 us |
| Reboot FPS | 2.36 | 2.24 |
| Surface present mean | 4,226 us | 4,049 us |
| Integration checks | 13/13 | 13/13 |

**No reliable in-guest FPS improvement was demonstrated.** Boot-to-boot variance
in the same TCG configuration is about 15% (`run6` measured 524 ms and 444 ms in
one session; `run5` under concurrent host load measured 605 ms), which is larger
than the difference between these runs. A speculative 8x8x8 occupancy skip was
measured at 605 ms and removed rather than kept on theory.

## What did improve, and how it was verified

The host benchmark runs the same `Scene`/`Camera` code over the packaged assets
with 24 frames on each of four fixed cameras:

```
cargo test --release --manifest-path examples/tigermc-native/Cargo.toml \
  --lib render_benchmark -- --ignored --nocapture
```

| Host measurement | Before | After |
| --- | --- | --- |
| Mean render per 240x135 frame | 2.48 ms | 1.84 ms |
| Average traced cells per ray | 18.7 | 9.9 |
| Rays rejected by the sky probe | 0 | 45,770 of 129,600 |

The exactness gate compares every pixel with the pre-optimisation traversal:

```
cargo test --release --manifest-path examples/tigermc-native/Cargo.toml \
  --lib optimised_traversal -- --ignored --nocapture
```

Result: `EQUIV pixels=129600 differing=0 largest_delta=0` across all four
cameras. The change keeps every visible pixel identical; it removes traversal
work, not visual content.

## Implemented

- **Solidity bitmap.** `Scene` derives one bit per voxel from the original
  paletted sections. The traversal tests a bit instead of dereferencing the
  palette on every step.
- **Exact sky probe.** A ray rising above the highest solid layer can only touch
  voxels in that single layer. The viewer probes the 2D top layer until the ray
  leaves it and otherwise returns the original sky colour without a 3D trace.
  This is the measured 45,770-ray rejection. (A simpler test that ignored the
  starting layer was rejected by the pixel-equivalence gate: it changed 70
  pixels.)
- **Incremental flat index.** The DDA carries the voxel index and adds one
  precomputed stride per step instead of recomputing two multiplications.
- **Explicit bounds and a 160-cell loop.** Replaces the iterator chain and the
  separate step-budget counter in the hot loop.
- **Upscale lookup tables.** The raster-to-window nearest-neighbour map is
  computed once per frame size instead of two integer divisions per output
  pixel per frame.
- **Release profile.** The viewer is built with `opt-level = 3`,
  `codegen-units = 1` and overflow checks off. Fat LTO is not usable: the
  precompiled `core`/`alloc` for this target uses a different code model and
  the linker rejects the conflicting module flag.

## Why the guest number does not move

Under TCG the whole frame is dominated by the per-pixel software DDA. The
45% reduction in traced cells measured natively is inside the guest's run-to-run
noise, and the remaining costs (one ray per pixel, per-ray setup, and QEMU TCG
translation) do not shrink with the traversal changes alone. Reaching 10-20 FPS
at 240x135 requires roughly an order of magnitude fewer rays or a different
visibility algorithm, not micro-optimisation of the existing loop.

## Remaining limits and next steps

- The renderer is still one CPU ray per pixel, at 240x135, with no GPU backend.
- A heightfield/column renderer or a tiled hierarchical occlusion test could cut
  rays substantially but must be validated against the same pixel-equivalence
  gate; a naive heightmap would drop caves and overhangs.
- A deliberately lower internal resolution is the straightforward lever
  (roughly 4x for 120x68), but it changes visual quality and therefore is not
  enabled by default.
- SIMD across four pixels and a multi-core QEMU configuration are untouched;
  the validated guest has one vCPU and TCG only.
- Physical hardware, WHPX and a real GPU path remain unverified.

## Reproduce

```
cargo xtask tigermc --run --tcg --mem 1024 --release   # integration + BENCH
cargo test --release --manifest-path examples/tigermc-native/Cargo.toml \
  --lib -- --include-ignored --nocapture                # host perf + equivalence
```

Evidence for the final run is in `build/validation/tigermc-tcg-1024m-run7/`
(ignored build output, not committed).
