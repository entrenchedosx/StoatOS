# StoatMC source preservation and core portability

> Results from the recorded runs on that tree; no current-tree log is kept in the repository.

> **Where each question is answered.** Source preservation and the core port:
> this page. Compatibility/status matrix: [STOATMC_COMPATIBILITY.md](STOATMC_COMPATIBILITY.md).
> Measured renderer timing: [STOATMC_PERFORMANCE.md](STOATMC_PERFORMANCE.md). Build,
> package and launch: [NATIVE_APPS.md](NATIVE_APPS.md). Current product status:
> [STATUS.md](STATUS.md). This is a partial scene component, not a playable client.

Starting StoatOS commit: `f54bfdd`. `horizon-source/` was an untracked directory in
that repository, with no nested Git repository. Its supplied MIT-licensed
Horizon source targets **Minecraft Java Edition 26.3**, not 1.21.11. The port
does not change that version or claim reference parity with another version.

Before any game source edits, the original source and documentation were
archived as `build/checkpoints/stoatmc-original-20261107.zip`: **5,567 files,
56,373,222 bytes**, SHA-256:

```text
f705fe69b6107746b4f57da959a349ee93dab6d1ec5ccd90a9029d8f91da888f
```

The original archive manifest is
`build/checkpoints/stoatmc-original-manifest.json`. The archive excludes generated
build output and separately supplied resources: `target/`, `.local/`, `dist/`,
`%USERPROFILE%/`, JARs, logs and executable binaries. Those directories and game
assets remain in their original location. No cleanup or replacement was run on
them. The archive is a source checkpoint, not a complete game-data backup.

`ports/stoatmc-source-manifest.json` records SHA-256 hashes for every checkpoint
file in its original and ported states. It also includes new core support files.
`ports/stoatmc-core.patch` is the reviewable source delta for the actual
`horizon-core` crate and the game workspace lockfile. Neither contains game
assets, game JARs or decompiled reference source.

Verify the current core source and its patch:

```powershell
python scripts/check_stoatmc_source.py
python scripts/check_stoatmc_source.py --scope all
python scripts/check_stoatmc_source.py --archive build/checkpoints/stoatmc-original-20261107.zip
```

For a separate untouched source copy, `--state original` verifies its baseline
hashes after placing that copy at `horizon-source/` in a separate checkout. Apply the
patch only to that verified original source with:

```powershell
git apply --check --ignore-space-change ports/stoatmc-core.patch
git apply --ignore-space-change ports/stoatmc-core.patch
```

The patch is already applied in this working tree. Do not apply it twice.
Hashes check exact bytes, including line endings. There was no upstream Git
commit metadata in the supplied game directory; the preserved hashes identify
the supplied source rather than inventing an upstream revision.

## Actual game source changes

The original `horizon-core` default remains `std`. The new
`default-features = false` library build uses `core`, `alloc`, pinned `libm`,
`hashbrown` and `once_cell`; it is not a Rust standard-library implementation.

| Area | Native status | Change |
| --- | --- | --- |
| Java seeded RNG, positional seeds and hash | WORKING build | Original algorithms with core imports |
| Perlin, simplex, octave stacks, normal noise | WORKING build | Original samplers and floating-point operation order |
| Density graph compiler and samplers | WORKING build | Worker-owned `RefCell` cache in freestanding builds; std mutex unchanged |
| Paletted chunk/biome containers | WORKING build | Original encoding and algorithms; per-call scratch replaces the std TLS scratch cache |
| Geometry, voxel collisions and movement | WORKING build | Original code, with immutable lazy tables published using safe `OnceBox` |
| Scheduled block/fluid ticks | WORKING build | Original scheduler using allocation-backed hash maps |
| Core error types, positions, storage, text | WORKING build | Existing APIs use core/alloc equivalents |
| Prepared-files host IO, settings-file IO, global level-key interning | NOT IMPLEMENTED in native feature | Remain available through the unchanged default std feature |
| Rust std, full horizon-world, client gameplay, wgpu | NOT IMPLEMENTED by this change | Require further platform/runtime work |

The freestanding density compiler is worker-owned and is not `Sync`; the
immutable samplers it publishes retain their `Send + Sync` contract. Ordinary
named noises retain shared instance identity, including the original tests
that distinguish Nether compatibility samplers. No RNG tracing/backtrace
support is claimed without std. `rng-trace` explicitly enables std.

`libm` supplies floating-point methods absent from freestanding Rust. Native
transcendental results are not claimed to match every host's std libm in their
last bit. Existing scalar RNG/noise fixtures and native execution evidence
must establish the particular paths used. Host unit tests link the Rust test
runtime; passing them alone does not validate all freestanding math dispatch.
The original density beardifier's large table initializer can require about
54 KiB of stack before other calls; size game thread stacks accordingly.

## Checks performed

```powershell
cargo test --offline --manifest-path horizon-source/Cargo.toml -p horizon-core --lib --no-default-features --target-dir target/stoatmc-core-host
cargo clippy --offline --manifest-path horizon-source/Cargo.toml -p horizon-core --lib --no-default-features --target x86_64-unknown-none --target-dir target/stoatmc-core-native -- -D warnings
```

The freestanding feature host suite passed **123 tests**, with **3 existing
ignored benchmarks**. Native-target Clippy passed with warnings denied. The
default std host suite passed **129 tests**, with **3 ignored benchmarks** and
**5 prepared-files tests failing with Windows `PermissionDenied`**. All five
failures were reproduced against the unchanged original source extracted into
a separate baseline package, so they are not introduced by this portability
change. Raw logs are under `build/portable-core-check/`.

These are compilation and host test results. The native game section of
[VALIDATION.md](VALIDATION.md) records the Ring 3 execution: the component ran
`horizon-core` RNG, scheduled-tick and Perlin code, loaded a real exported world and
textures, rendered through the StoatOS shared-surface protocol, accepted QMP
keyboard/pointer input and exited/reaped cleanly. The same run booted a second VM
and reloaded saved viewer state, for **13/13 checks**. The actual core suite also
passed **123 tests, 3 ignored**, and native-target Clippy passed.

This core portability and component evidence does not establish a playable game.
The complete client, integrated server, full `horizon-world`, mesher, wgpu renderer,
client networking and game audio are not implemented.
