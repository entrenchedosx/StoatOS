# StoatMC native renderer performance

> Measurements from the recorded runs; no current-tree log is kept in the repository.

This page records measured work on the native StoatMC viewer. It is separate from
the port's compatibility claims: the viewer is a partial Horizon-scene inspector,
not a playable Minecraft client.

> **Where each question is answered.** These numbers cover the partial scene viewer
> only. Source preservation: [STOATMC_SOURCE.md](STOATMC_SOURCE.md). Compatibility:
> [STOATMC_COMPATIBILITY.md](STOATMC_COMPATIBILITY.md). Build and launch:
> [NATIVE_APPS.md](NATIVE_APPS.md). Product status: [STATUS.md](STATUS.md).
> Timing is configuration-specific; see the table before quoting a frame rate.

## Headline

The 1-2 FPS experience was **QEMU TCG software emulation**, not guest code
generation. The same release binary on the same image, scene and resolution runs
at **34-47 FPS with the WHPX accelerator** and at **2.4-2.8 FPS under TCG**. WHPX
was available on this host and is now the documented way to play; `--tcg` remains
the portable validation baseline.

| Configuration | Render mean | FPS | Median frame | P95 frame | Present mean |
| --- | ---: | ---: | ---: | ---: | ---: |
| TCG, pre-optimisation (`1f9b43d`) | 478.7 ms | 2.06 | ~509 ms | ~590 ms | 4.2 ms |
| TCG, final | 413.1 ms | 2.38 | 409.5 ms | 447.4 ms | 3.5 ms |
| TCG, final, reboot | 347.5 ms | 2.81 | 345.4 ms | 397.0 ms | 4.3 ms |
| WHPX, final | 25.1 ms | 34.1 | 25.7 ms | 28.4 ms | 0.20 ms |
| WHPX, final, reboot | 17.3 ms | 46.9 | 15.5 ms | 26.2 ms | 0.27 ms |
| Host renderer (native release) | 1.67 ms | — | 1.49 ms | 2.22 ms | — |

All guest runs use 1024 MiB, one vCPU, the packaged 32x384x32 scene, a 240x135
internal ray raster presented in a 640x400 shared surface, and the same four
integration cameras. The host row is the same `Scene`/`Camera` code over the same
assets with host `std` and native compilation.

## Why the 250x host/guest gap existed

- TCG executes every guest instruction through QEMU's translator: 413 ms versus
  25 ms for the identical guest binary under WHPX, an ~16x accelerator effect.
- WHPX is still ~15x slower than the host renderer (25 ms versus 1.67 ms), which
  is ordinary virtualization overhead (VM exits, shadow paging, timer traps).
- The guest binary is a release build (`opt-level = 3`, `codegen-units = 1`,
  overflow checks off) at `x86_64-unknown-none` with the low-address userspace
  code model. Disassembly shows the expected scalar SSE2 loop, bounds checks for
  the dynamic `axis` array indexing, and calls to `libm::floorf`; no unexpected
  helper or panic path dominates.
- Removing those floor calls and hoisting the camera cell improved the host
  renderer from 1.84 ms to 1.67 ms and TCG from 460 ms to 413 ms, but left WHPX
  unchanged (25.09 ms to 25.06 ms). That rules out codegen as the primary cause.

WHPX availability was re-tested in this session: QEMU advertises `whpx`, and the
integration suite boots and completes under it. The earlier "access denied
(0x80070005)" note applied to the older session and is no longer true here.
TCG remains the reproducible baseline because it needs no host virtualization
permissions.

## Implemented in this pass

- **Camera-cell hoisting.** `Camera::render` computes the ray origin cell once per
  frame; `Scene::ray_at` receives it. Previously `libm::floorf` ran three times
  per pixel (97,200 calls per frame).
- **Fast exact floor.** Texture coordinates use an integer-truncation floor with
  a negative correction instead of `libm::floorf` (two calls per hit).
- Previous commit `107d40d` kept: exact top-layer sky probe (45,770 of 129,600
  benchmark rays), per-voxel solidity bitmap, incremental flat index, cached
  upscale LUT, median/P95 BENCH fields.
- With WHPX as the play path, the viewer is responsive: 25 ms median frames at
  640x400 presentation, 168-202 us surface presentation.

Rejected after measurement: the 8x8x8 empty-cell skip (605 ms under TCG, removed),
fat LTO (precompiled `core`/`alloc` code-model conflict with the target).

## Visual equivalence

The reference traversal is retained in the test-only `baseline_ray`. The gate
compares all four benchmark cameras pixel by pixel:

```
cargo test --release --manifest-path examples/stoatmc-native/Cargo.toml \
  --lib -- --include-ignored --nocapture
```

Final result: `EQUIV pixels=129600 differing=0 largest_delta=0`. Scene data,
textures, fog, camera math and save format are unchanged; the WHPX and TCG images
are the same rendering of the same Horizon assets.

## Reproduce

```
# Play (hardware acceleration when available; WHPX on this host)
cargo xtask stoatmc --run --mem 1024 --release

# Portable TCG baseline
cargo xtask stoatmc --run --tcg --mem 1024 --release

# Host renderer + pixel-equivalence gates
cargo test --release --manifest-path examples/stoatmc-native/Cargo.toml \
  --lib -- --include-ignored --nocapture
```

Evidence: `build/validation/stoatmc-auto-1024m-run2/` (WHPX) and
`build/validation/stoatmc-tcg-1024m-run8/` (TCG), both 13/13 checks, ignored
build output. The WHPX run also verifies save/reload, launcher relaunch and
reboot persistence.

## Remaining bottlenecks

- Under TCG the frame is still dominated by software DDA execution; 5+ FPS
  without lowering resolution was not reached (2.4-2.8 FPS measured).
- WHPX at 34-47 FPS is still far from the host's 1.67 ms renderer; page faults,
  VM exits and the shared-surface path account for the gap and were not the
  target of this pass.
- The renderer is one CPU ray per pixel at 240x135 with no GPU backend. A
  validated heightfield/occlusion structure, mesh rasteriser, 4-wide SIMD, or a
  GPU path are the next steps; each must pass the pixel-equivalence gate before
  replacing the reference renderer.
