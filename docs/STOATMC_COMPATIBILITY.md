# StoatMC source and native compatibility audit

> The pass counts below are from the recorded run on that tree. No current-tree log is kept
> in the repository; [VALIDATION.md](VALIDATION.md) records what was re-run.

> **Where each question is answered.** This page owns compatibility and the
> status matrix. Source preservation and portability: [STOATMC_SOURCE.md](STOATMC_SOURCE.md).
> Measured renderer timing: [STOATMC_PERFORMANCE.md](STOATMC_PERFORMANCE.md). Build
> and launch: [NATIVE_APPS.md](NATIVE_APPS.md). Current product status:
> [STATUS.md](STATUS.md). A compatibility result is not evidence of a playable client.

Audit date: 2026-11-07. Starting StoatOS commit: `f54bfdd`.
Statuses describe evidence, not intended functionality. `WORKING` means a named
check executed successfully; `PARTIAL` means a defined subset; `UNTESTED` means
source inspection only; `NOT IMPLEMENTED` means StoatOS lacks the service.

## Source identity and preservation

`horizon-source/` is an untracked copy of the **Horizon** project, not a StoatOS workspace
member or an independently checked-out Git repository. Its files identify an MIT
Rust implementation of Minecraft Java Edition **26.3**. In particular,
`horizon-source/crates/horizon-core/src/version.rs` pins protocol 777, DataVersion 5023,
resource-pack format 97.1 and data-pack format 121.0. That source target differs
from the requested eventual Java Edition 1.21.11 target. This work preserves the
provided source algorithms and does not claim 1.21.11 equivalence.

Before edits, a source archive and per-file SHA-256 manifest were created under
`build/checkpoints/stoatmc-original-20261107.zip` and
`build/checkpoints/stoatmc-original-manifest.json`. Generated build trees were not
copied into the source archive. The original local resource, distribution and
game-JAR directories remain in place. Do not delete them or use `git clean` on
the untracked game. Do not commit Mojang assets, prepared resources, JARs or
decompiled code. The archive is a local safety checkpoint, not a public asset.

The original `tools/check_public_tree.py::prohibited` classifier accepted all
5,567 paths in that checkpoint (`build/stoatmc-audit/source-classifier.json`).
This checks path rules, not provenance of arbitrary media. The archive contains
original source/parity fixtures plus documentation screenshots, controller icons,
launcher branding and licensed fonts. Optional documentation/benchmark media need
not be imported to version the portable source; retain applicable licenses for
any imported third-party fonts or icons. Prepared Minecraft resources stay local.

## Actual architecture

| Concern | Actual source | Findings |
| --- | --- | --- |
| Client entry | `horizon-source/crates/horizon-client/src/main.rs`, `entry.rs` | Thin executable calls `horizon_client::entry::main`; initializes allocator, logging, crash hooks, args, mods and gameplay. |
| Workspace | `horizon-source/Cargo.toml` | 40+ simulation/client/server/tool crates; launcher and selected server services are separate workspaces. Edition 2024, minimum Rust 1.95. |
| Runtime | Manifests and `entry.rs` | Uses `std` throughout: filesystem, paths, threads, channels, locks, time, networking, environment and process facilities. `no_std` `core`/`alloc` alone cannot build the complete client. |
| Simulation foundations | `horizon-core/src/` | Java RNGs, exact-math helpers, noise, density graph, geometry, packed/paletted block storage, positions and scheduled ticks. Practical first freestanding component. |
| World engine | `horizon-world/src/` | NBT, MCA regions, datafixers, registries, physics, block ticks, redstone, biome/noise/carver/features/structure generation. A large implementation, with local parity fixtures. |
| Gameplay | `horizon-client/src/game.rs`, `game/` | Real player, combat, inventory, entity, integrated-server and multiplayer logic; substantial client, not a standalone engine demo. Feature completeness is not inferred from file count. |
| Renderer | `horizon-client-render/src/gfx.rs`, `gfx/`, WGSL files | wgpu **30.0.1**; Vulkan/Metal/WGSL generally enabled, DX12 on Windows, GLES on non-macOS. Uses GPU pipelines, storage buffers, texture arrays, indirect drawing and compute culling. No existing CPU rasterizer found. A host wgpu software adapter still requires a host graphics API and is not a StoatOS backend. |
| Geometry | `horizon-client-render/src/mesher.rs`, `mesher/` | Actual chunk mesher bakes model geometry, culling, AO, tint and light. `TerrainVertex` is 24 bytes: position, fixed-point UV, texture layer, packed light and color. Entity vertices are separate. |
| Chunk storage | `horizon-client-render/src/chunk.rs` | Arc snapshots/COW sections use `horizon_core::paletted`; build heights and dimensions are explicit. |
| Window and input | `horizon-client-input`; gameplay `ApplicationHandler` | winit **0.30.13**, host clipboard via arboard, optional gilrs/controller and HID output. Existing first-person controls are tied to the window event loop. |
| Audio | `horizon-client-render/src/audio.rs` | cpal **0.16** output behind feature `audio`; own spatial mixer and sound-engine bookkeeping; Symphonia Ogg/Vorbis decoding and streaming worker. |
| Networking | `horizon-client/src/net.rs`, `horizon-protocol/src/connection.rs` | std sockets/network worker, Minecraft protocol 777, socket2, cryptography, HTTPS/session services. Requires NIC/IP/TCP/UDP/DNS/entropy/TLS services. |
| Threading | `horizon-client/src/game/integrated.rs`, render `streaming.rs` | Single player runs an actual integrated server thread; worker threads generate/light/mesh. Uses Arc, Mutex, Condvar, atomics, channels and JoinHandle. |
| Memory/native libraries | `horizon-threads/Cargo.toml` | Mimalloc and patched C `libmimalloc-sys`; OS-specific scheduling/diagnostics. StoatOS allocator is a distinct adapter, not ABI-compatible malloc. |
| Native dependencies | Target-specific manifest sections | Windows APIs/DX12/WGL; Unix libc/rustix, Linux ALSA/udev and optional HID; macOS Objective-C/Metal. These host services do not exist on StoatOS. |
| Resources | `horizon-assets`, client `assets.rs`; `.local/horizon-client/26.3` | Prepared bundle includes `facts.json`, registries, baked-model bindings, behaviors, collision NBT, worldgen/data JSON, `horizon-data.bin`, textures, sounds, language and fonts. Preparation requires the user's Minecraft files/JDK 25; runtime does not require Java. |
| Generation | `horizon-world/src/worldgen/generator.rs` | `GeneratorData::load`, `OverworldGenerator::new`, `worker().generate_proto` produce actual seed-driven chunks. Full generator uses std/fs/serde/Arc/Mutex/TLS and is not yet freestanding. Generation stages and partial features must be named. |
| Saves | `horizon-client/src/save.rs`; `horizon-world/src/region.rs`, `nbt/` | Vanilla 26.3 `level.dat`, saved-data files, player UUID data, per-dimension MCA chunk/entity regions; preserves unknown loaded fields. Native viewer state is not this complete save format. |

Prepared resources exist locally at
`horizon-source/.local/horizon-client/26.3/`. The exact block texture directory is
`assets/minecraft/textures/block/` beneath that root. It must be deployed as
userspace data rather than included in kernel source.

## Original supported-platform evidence

`horizon-source/build-fast2.log` records an optimized Windows build finishing successfully
in 4 min 29 s from the original `Downloads/horizon-main/horizon-main` path. A
93,518,336-byte `horizon-source/target/fast/horizon-client.exe` is present. Preparation
logs report prepared resources and sounds. Those historical files are evidence
of an earlier build, **not verification of a fresh executable build or interactive
runtime in this checkout**. A fresh Windows source check in this checkout passed:

```powershell
$env:CARGO_TARGET_DIR = "$PWD/horizon-source/target"
$env:CARGO_INCREMENTAL = "0"
cargo check --manifest-path horizon-source/Cargo.toml -p horizon-client --offline --locked --no-default-features
```

It finished in 1 min 23 s and checked the actual client/gameplay library, renderer,
protocol and their dependencies. The exact transcript is
`build/stoatmc-audit/original-client-check.log`. This is **WORKING compilation**
for Windows with audio/controllers disabled; it does not establish native StoatOS
execution or interactive Windows gameplay. Full original gameplay runtime remains
`UNTESTED`. The component's native execution is recorded in
[VALIDATION.md](VALIDATION.md): 13/13 checks over two QEMU boots on the 0.4 game
extension tree.

Installed compiler at the start is Rust 1.99.1, Windows MSVC host, with
`x86_64-unknown-none`, rustfmt, Clippy and llvm-tools. `rust-src` and nightly are
not installed. Root `rust-toolchain.toml` originally followed `stable`; a pinned
toolchain is needed for repeatable port builds.

## Compatibility matrix

Classification values: **already supported**, **portable with minor changes**,
**requires platform adapter**, **requires missing OS subsystem**, **temporarily
blocked**, **tested working**. A portability assessment is not a target build.

| Dependency / service | Classification at start | Status | Native route / blocking requirement |
| --- | --- | --- | --- |
| `core`, `alloc`, SSE floating point | already supported | WORKING (0.4 history) | Static Ring 3 executable with StoatOS allocator, aborting panic. Repeat target checks for changed components. |
| `horizon-core` simulation library | portable with minor changes | PARTIAL | Optional std feature and core/alloc/libm imports; preserve default host behaviour and test reference vectors. |
| `horizon-world` complete library | requires platform adapter | PARTIAL | Actual generator can run in host packaging; native full library needs fs/io/TLS/locking and no_std dependency configuration or real std. |
| `horizon-assets`, `horizon-items`, `horizon-client-core`, `horizon-command` | requires platform adapter | UNTESTED | Isolate parsing/data structures from fs/host services; do not remove gameplay definitions. |
| `horizon-client-render` | requires missing OS subsystem | NOT IMPLEMENTED (original renderer) | No wgpu API or GPU backend on StoatOS. Initial CPU backend can consume actual exported source-generated chunks and real textures. Original mesher/shaders remain unported. |
| `horizon-client-input` | requires platform adapter | PARTIAL | Translate native key/button/focus/resize events; winit/arboard are host-only. Pointer lock/relative capture needs explicit kernel support. |
| `horizon-client`, `horizon-client-lib` complete gameplay | temporarily blocked | NOT IMPLEMENTED (complete client) | Depends on std, renderer, threading adapters, filesystem, protocol and broad client dependencies. A terrain viewer does not establish client execution. |
| `horizon-threads` / mimalloc | requires platform adapter | PARTIAL | Use native allocator and scheduler wrappers; no native malloc/C library or original OS-priority calls. |
| `std::thread`, TLS, futex-backed mutex/condvar primitives | requires platform adapter | PARTIAL | Kernel primitives exist, but standard-library implementations, thread-local destructors, channels, stack requirements and error semantics still need ports. |
| `std::fs`, `std::io`, `std::path` | requires platform adapter | PARTIAL | Native path-based bounded IO, offset streaming, directories and persistent `/home`; no general fd/POSIX interface. Adapt runtime or add a StoatOS std `sys` backend. |
| `std::time` | requires platform adapter | PARTIAL | Monotonic clock/sleep primitives exist; std type/platform backend is not installed. Clock accuracy and precision must be separately verified. |
| `std::env`, process args/startup | requires platform adapter | PARTIAL | Existing launch argument only. Define process argument/environment ABI and std startup/shutdown semantics. |
| `std::net`, socket2, getrandom | requires missing OS subsystem | NOT IMPLEMENTED | Network stack, socket ABI, DNS and entropy unavailable. Secure entropy must never be substituted with game RNG. |
| wgpu, winit, naga, ash, native platform APIs | requires missing OS subsystem | NOT IMPLEMENTED | Full graphics API/window backend port; offline shader translation alone provides no device or display backend. |
| cpal, gilrs, hidapi, DualSense | requires missing OS subsystem | NOT IMPLEMENTED | Audio, USB/controller/HID drivers and APIs missing. Feature-disabled compatibility builds must be labelled as such. |
| Serialization/hash/math pure-Rust crates | portable with minor changes | UNTESTED except named component builds | Many offer core/alloc configurations, but exact selected feature sets and floating-point behaviour require target compilation and tests. |
| `ureq`, chrono clock, fs4, rustix, arboard, open | requires platform adapter | NOT IMPLEMENTED (original APIs) | Explicit filesystem/time/clipboard/network/process integration rather than assuming Unix/Windows semantics. |

The following generated manifest inventory lists every external direct runtime
dependency of the supplied `crates/*/Cargo.toml` packages, including optional and
target-specific declarations. It includes server/tool/service crates that are
not required for the first offline native milestone. Versions are declared
constraints, not invented installed versions. Build-only dependencies remain
host tooling; this table does not claim their native execution.

| External direct dependency | Declared constraint(s) | Classification / status | Declaring packages (target filters retained) |
| --- | --- | --- | --- |
| `ab_glyph` | `0.2.32` | portable with minor changes / UNTESTED | `horizon-client`, `horizon-client-lib`, `horizon-client-render`, `horizon-server` |
| `aes` | `0.8.4` | portable with minor changes / UNTESTED | `horizon-protocol` |
| `arboard` | `3.6.1` | requires platform adapter / UNTESTED | `horizon-client-input` |
| `ash` | `0.38` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-hdr (cfg(not(target_os = "macos")))` |
| `axum` | `0.8` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-mod-registry`, `horizon-telemetry-server` |
| `base64` | `0.22` | portable with minor changes / UNTESTED | `horizon-client-render`, `horizon-cosmetics`, `horizon-mod-registry`, `horizon-release-sign`, `horizon-server`, `horizon-server-files` |
| `bytemuck` | `1.24` | portable with minor changes / UNTESTED | `horizon-client`, `horizon-client-lib`, `horizon-client-render`, `horizon-shader-api` |
| `chacha20poly1305` | `0.10` | portable with minor changes / UNTESTED | `horizon-friends` |
| `chrono` | `0.4.42` | requires platform adapter / UNTESTED | `horizon-client`, `horizon-client-lib`, `horizon-client-render`, `horizon-server` |
| `cpal` | `0.16` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-client-render`, `horizon-dualsense (cfg(not(target_os = "ios")))` |
| `crc32fast` | `1` | portable with minor changes / UNTESTED | `horizon-client`, `horizon-client-lib`, `horizon-prepare` |
| `dunce` | `1.0.5` | requires platform adapter / UNTESTED | `horizon-client (cfg(windows))` |
| `flate2` | `1`, `1.1.10` | portable with minor changes / UNTESTED | `horizon-client`, `horizon-client-lib`, `horizon-client-render`, `horizon-protocol`, `horizon-telemetry-server`, `horizon-world` |
| `fs4` | `1.1.0` | requires platform adapter / UNTESTED | `horizon-client`, `horizon-client-lib` |
| `getrandom` | `0.3` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-client-lib`, `horizon-friends`, `horizon-mod-registry`, `horizon-protocol`, `horizon-relay`, `horizon-server`, `horizon-telemetry` |
| `gif` | `0.14` | portable with minor changes / UNTESTED | `horizon-mod-deps` |
| `gilrs` | `0.11` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-client`, `horizon-client-lib` |
| `glam` | `0.30` | portable with minor changes / UNTESTED | `horizon-client`, `horizon-client-lib`, `horizon-client-render`, `horizon-cosmetics` |
| `half` | `2` | portable with minor changes / UNTESTED | `horizon-client-render`, `horizon-shaders` |
| `hashbrown` | `=0.16.1` | portable with minor changes / PARTIAL (core target build) | `horizon-core` |
| `heck` | `0.5` | host tooling; native use UNTESTED | `horizon-mod-api-gen` |
| `hidapi` | `2.6.7` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-dualsense (cfg(not(target_os = "ios")))` |
| `hkdf` | `0.12` | portable with minor changes / UNTESTED | `horizon-friends` |
| `hmac` | `0.12` | portable with minor changes / UNTESTED | `horizon-mod-registry` |
| `http-body-util` | `0.1` | portable with minor changes / UNTESTED | `horizon-mod-registry` |
| `if-addrs` | `0.15` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-friends` |
| `image-webp` | `0.2` | portable with minor changes / UNTESTED | `horizon-client-render` |
| `ipconfig` | `0.3.4` | requires platform adapter / UNTESTED | `horizon-protocol (cfg(windows))` |
| `libc` | `0.2` | requires platform adapter / UNTESTED | `horizon-prepare (cfg(any(target_os = "linux", target_os = "macos")))`, `horizon-server (cfg(unix))`, `horizon-threads (cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android")))` |
| `libloading` | `0.8.9` | requires platform adapter / UNTESTED | `horizon-narrator (cfg(target_os = "linux"))` |
| `libm` | `=0.2.16` | portable with minor changes / PARTIAL (core target build) | `horizon-core`, `horizon-world` |
| `libmimalloc-sys` | `0.1.49` | requires platform adapter / UNTESTED | `horizon-threads` |
| `log` | `0.4` | requires platform adapter / UNTESTED | `horizon-assets`, `horizon-client`, `horizon-client-lib`, `horizon-client-render`, `horizon-dualsense`, `horizon-items`, `horizon-mods`, `horizon-narrator`, `horizon-optifine`, `horizon-protocol`, `horizon-server-files`, `horizon-world` |
| `lz4_flex` | `0.14` | portable with minor changes / UNTESTED | `horizon-client-render`, `horizon-world` |
| `mimalloc` | `0.1.52` | requires platform adapter / UNTESTED | `horizon-threads` |
| `minisign-verify` | `0.3` | portable with minor changes / UNTESTED | `horizon-mods` |
| `miniz_oxide` | `0.8` | portable with minor changes / UNTESTED | `horizon-client`, `horizon-client-lib`, `horizon-client-render` |
| `mio` | `1.2.4` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-client-lib` |
| `mysql` | `28` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-mod-deps` |
| `naga` | `30.0.1` | requires platform adapter / UNTESTED | `horizon-client`, `horizon-client-lib`, `horizon-client-render`, `horizon-shader-api`, `horizon-shaders` |
| `objc2` | `0.6`, `0.6.5` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-client (cfg(target_os = "macos"))`, `horizon-client-lib (cfg(target_os = "macos"))`, `horizon-narrator (cfg(target_os = "macos"))` |
| `objc2-app-kit` | `0.3`, `0.3.2` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-client (cfg(target_os = "macos"))`, `horizon-client-lib (cfg(target_os = "macos"))`, `horizon-narrator (cfg(target_os = "macos"))` |
| `objc2-foundation` | `0.3`, `0.3.2` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-client (cfg(target_os = "macos"))`, `horizon-client-lib (cfg(target_os = "macos"))`, `horizon-narrator (cfg(target_os = "macos"))` |
| `once_cell` | `=1.21.4` | portable with minor changes / PARTIAL (core target build) | `horizon-core` |
| `open` | `5.4.5` | requires platform adapter / UNTESTED | `horizon-client (cfg(windows))`, `horizon-client-lib (cfg(windows))` |
| `p12-keystore` | `0.2` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-server` |
| `png` | `0.18` | requires platform adapter / UNTESTED | `horizon-client`, `horizon-client-input`, `horizon-client-lib`, `horizon-client-render`, `horizon-cosmetics`, `horizon-server`, `horizon-shader-api`, `horizon-shaders` |
| `pollster` | `0.4` | portable with minor changes / UNTESTED | `horizon-client`, `horizon-client-lib`, `horizon-client-render` |
| `postcard` | `=1.1.3` | portable with minor changes / UNTESTED | `horizon-world` |
| `quinn` | `0.11` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-mod-deps` |
| `quote` | `1` | host tooling; native use UNTESTED | `horizon-mod-api-gen` |
| `rcgen` | `0.14` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-server` |
| `redis` | `1` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-mod-deps` |
| `regex` | `1` | portable with minor changes / UNTESTED | `horizon-optifine`, `horizon-polytone`, `horizon-prepare` |
| `ring` | `0.17` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-release-sign` |
| `rusqlite` | `0.37`, `0.41` | requires platform adapter / UNTESTED | `horizon-mod-deps`, `horizon-mod-registry`, `horizon-telemetry-server` |
| `rustix` | `1` | requires platform adapter / UNTESTED | `horizon-client (cfg(unix))`, `horizon-client-lib (cfg(unix))`, `horizon-client-render (cfg(unix))` |
| `rustls` | `0.23` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-server` |
| `rusty-opus` | `1` | requires platform adapter / UNTESTED | `horizon-mod-deps` |
| `ruzstd` | `0.9` | requires platform adapter / UNTESTED | `horizon-telemetry`, `horizon-telemetry-server` |
| `serde` | `1`, `1.0.229` | portable with minor changes / UNTESTED | `horizon-anticheat`, `horizon-assets`, `horizon-bench`, `horizon-chat-filter`, `horizon-client`, `horizon-client-lib`, `horizon-client-render`, `horizon-cosmetics`, `horizon-friends`, `horizon-items`, `horizon-mod-api-gen`, `horizon-mod-registry`, `horizon-mods`, `horizon-port-pack`, `horizon-server`, `horizon-shader-api`, `horizon-telemetry`, `horizon-telemetry-server`, `horizon-world` |
| `serde_json` | `1`, `1.0.151` | portable with minor changes / UNTESTED | `cargo-horizon-mod`, `horizon-assets`, `horizon-bench`, `horizon-bots`, `horizon-chat-filter`, `horizon-client`, `horizon-client-core`, `horizon-client-lib`, `horizon-client-render`, `horizon-cosmetics`, `horizon-friends`, `horizon-items`, `horizon-mcp`, `horizon-mod-api-gen`, `horizon-mod-registry`, `horizon-mods`, `horizon-polytone`, `horizon-port-pack`, `horizon-protocol`, `horizon-relay`, `horizon-server`, `horizon-shader-api`, `horizon-telemetry`, `horizon-telemetry-server`, `horizon-world` |
| `sha1` | `0.10` | portable with minor changes / UNTESTED | `horizon-client`, `horizon-client-lib`, `horizon-client-render`, `horizon-port-pack`, `horizon-prepare`, `horizon-protocol`, `horizon-server` |
| `sha2` | `0.10`, `0.10.9` | portable with minor changes / UNTESTED | `horizon-client`, `horizon-client-lib`, `horizon-client-render`, `horizon-friends`, `horizon-mod-registry`, `horizon-mods`, `horizon-prepare`, `horizon-protocol`, `horizon-server`, `horizon-shader-api`, `horizon-world` |
| `smallvec` | `1` | portable with minor changes / UNTESTED | `horizon-client-render` |
| `snap` | `1` | portable with minor changes / UNTESTED | `horizon-mod-deps` |
| `socket2` | `0.5`, `0.6` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-friends`, `horizon-protocol` |
| `spake2` | `0.4` | portable with minor changes / UNTESTED | `horizon-friends` |
| `symphonia` | `0.5` | requires platform adapter / UNTESTED | `horizon-client-render` |
| `syn` | `2` | host tooling; native use UNTESTED | `horizon-mod-api-gen` |
| `tokio` | `1` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-mod-registry`, `horizon-telemetry-server` |
| `toml` | `1`, `1.1`, `1.1.6` | portable with minor changes / UNTESTED | `horizon-anticheat`, `horizon-chat-filter`, `horizon-client`, `horizon-mod-registry`, `horizon-mods`, `horizon-port-pack`, `horizon-server`, `horizon-shader-api` |
| `toml_edit` | `0.25` | portable with minor changes / UNTESTED | `horizon-server` |
| `tungstenite` | `0.30` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-mod-deps` |
| `unicode-bidi` | `0.3.18` | portable with minor changes / UNTESTED | `horizon-client`, `horizon-client-lib`, `horizon-client-render` |
| `ureq` | `2`, `2.12` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-client`, `horizon-client-lib`, `horizon-client-render`, `horizon-cosmetics`, `horizon-mod-registry`, `horizon-port-pack`, `horizon-server`, `horizon-server-files`, `horizon-telemetry`, `horizon-telemetry-server` |
| `wasmparser` | `0.254` | portable with minor changes / UNTESTED | `horizon-mods` |
| `wayland-backend` | `0.3.10` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-hdr (cfg(target_os = "linux"))` |
| `wayland-client` | `0.31.10` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-hdr (cfg(target_os = "linux"))` |
| `wayland-protocols` | `0.32.8` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-hdr (cfg(target_os = "linux"))` |
| `wgpu` | `30.0.1` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-client`, `horizon-client (cfg(not(target_os = "macos")))`, `horizon-client (cfg(windows))`, `horizon-client-lib`, `horizon-client-lib (cfg(not(target_os = "macos")))`, `horizon-client-lib (cfg(windows))`, `horizon-client-render`, `horizon-client-render (cfg(not(target_os = "macos")))`, `horizon-client-render (cfg(windows))`, `horizon-hdr` |
| `windows` | `0.62.2` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-narrator (cfg(windows))` |
| `windows-sys` | `0.61` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-server (cfg(windows))`, `horizon-threads (cfg(windows))` |
| `winit` | `0.30.13` | requires missing OS subsystem / NOT IMPLEMENTED | `horizon-client`, `horizon-client-input`, `horizon-client-lib`, `horizon-client-render` |
| `xxhash-rust` | `0.8.19` | portable with minor changes / UNTESTED | `horizon-client-lib`, `horizon-world` |
| `yaml-rust2` | `0.13` | portable with minor changes / UNTESTED | `horizon-mod-deps` |
| `zip` | `9.1.3` | requires platform adapter / UNTESTED | `horizon-client`, `horizon-client-lib`, `horizon-client-render`, `horizon-mod-registry`, `horizon-mods`, `horizon-port-pack`, `horizon-prepare`, `horizon-server`, `horizon-shader-api`, `horizon-shaders` |
| `zune-jpeg` | `0.4` | portable with minor changes / UNTESTED | `horizon-client-render` |

## Rust standard-library route

`x86_64-unknown-none` supplies core/alloc, not a StoatOS standard library. Neither
renaming a crate to `std` nor compiling only portable modules implements `std`.
A real std port requires the corresponding compiler/library sources, a pinned
target specification, startup/termination and panic behavior, an allocation and
thread/TLS/locking backend, clocks, fs/io/process/environment facilities and
honest unsupported behavior for absent services. It also needs target builds
and actual execution of real std programs under StoatOS. The installed stable
toolchain has no rust-src or custom StoatOS std build workflow, so full std
support remains **NOT IMPLEMENTED** in this milestone.

A direct compile probe with `rustc build/stoatmc-audit/std-probe.rs --target
x86_64-unknown-none --out-dir build/stoatmc-audit` failed with `E0463: can't find
crate for std`. The diagnostic is retained in
`build/stoatmc-audit/std-probe.log`. This is an expected missing-capability check,
not a native runtime test and not a regression caused by the port.

The practical parallel path is optional no_std support for the real portable
simulation library plus a small native platform adapter. It deliberately does
not change Java random draw order, density/noise formulas or seed-dependent
source generation. Bounded independent terrain packaging avoids claiming a
complete std port or silently deleting the original client paths.

## Actual-data rendering route

`tools/stoatmc-export` is a host packaging utility. It depends on the **actual**
`horizon-core` and `horizon-world` source paths and calls the original
`BlockRegistry::from_facts_json`, `GeneratorData::load`, `OverworldGenerator::new`
and `GeneratorWorker::generate_proto`. It exports seed 1337 and a 2x2 chunk area
by default, retaining every original block state through the entire build range.
It neither generates substitute terrain nor modifies player saves.

```powershell
$env:CARGO_TARGET_DIR = "$PWD/target/stoatmc-export"
cargo run --manifest-path tools/stoatmc-export/Cargo.toml --offline -- `
  horizon-source/.local/horizon-client/26.3 build/stoatmc-export/world.bin 1337 2 0 0
```

The exporter refuses to replace existing output files. `world.json` records
version, seed, origin, extents, original palette properties, stages and measured
**host** generation time. Those times are not native world-generation performance.
`generate_proto` covers biomes/terrain/aquifers/surface/carvers; this exporter does
not run FEATURES decoration, the complete game loop or the original mesher.

`TMCWLD05` is little endian: 8-byte magic; i64 seed; i32 origin x/min-y/z;
u32 width/height/depth/palette-count (44 fixed bytes total). Each palette entry
is original u32 state ID, u32 flags (bit 0 air, bit 1 fluid), u32 UTF-8 name
length, and name bytes. The remaining width*height*depth u32 state IDs are
x-fastest, z-next, y-outer. Sidecar properties retain original descriptors.
This is a finite rendering fixture format, not Minecraft's world save format.

The current native CPU viewer uses this snapshot and supplied textures inside a Ring
3 process. That process also executes the portable `horizon-core` RNG, scheduled-tick
and Perlin code, with the host oracle checked byte-for-byte. QEMU/TCG verification
completed 13/13 checks over two boots, including QMP input, changed pixels, exit and
reaping, launcher relaunch, and saved-state reload after reboot. See
[VALIDATION.md](VALIDATION.md) and `docs/images/stoatmc-native.png`.

This proves actual StoatMC core code, generated world data and supplied assets in a
native StoatOS process. It does **not** prove the original client, integrated server,
full world generation/meshing or wgpu renderer runs on StoatOS; those remain
`NOT IMPLEMENTED`.

## Exporter validation

`cargo build --manifest-path tools/stoatmc-export/Cargo.toml --offline` and
`cargo clippy --manifest-path tools/stoatmc-export/Cargo.toml --offline --locked
-- -D warnings` passed. This compiles the actual complete `horizon-world` library
for the Windows host alongside default-std `horizon-core`. It does not compile
the complete client.

Two independent exports of seed 1337, chunks `(0,0)..(1,1)`, produced identical
1,573,352-byte binaries, SHA-256
`a06db909a2b4345854ec0a5829fc6d04c6b739b3482c51ff8c88c3ceca76827f`.
Both contain 393,216 original block-state IDs and 14 used states. The palette is
badlands terrain including red sand/sandstone and colored terracotta. Suggested
camera position is `(24,70,24)`. Host generation took 43.455 ms and 35.590 ms;
the first resource load took 1,795.177 ms. The binary state-ID FNV hash is
`d716b2c7bf69af8b`.

`core-oracle.bin` holds the little-endian FNV hash `ec45355f7ee37ee6` from 512
original Perlin samples seeded through `LegacyRandom(1337)`; the native component
can require the exact same result from its freestanding source build. This is a
host/native component-equivalence check, **not** a Java oracle comparison or a
complete Minecraft parity claim. Metadata identifies the source and generation
scope so screenshots cannot be mistaken for a complete game port.
