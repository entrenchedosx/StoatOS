# Native applications and deployment

**Purpose:** document the external Cargo-app path and the deployment boundary for assets and TigerMC.
**Assumes:** the [SDK tutorial](SDK.md) and [ABI contract](ABI.md); use [APPS.md](APPS.md) for `.tapp` packaging
and [STATUS.md](STATUS.md) for current capability status.

TigerOS can build and launch a Rust application from a Cargo package that is not
part of the operating-system workspace. The example
[`examples/native-gallery`](../examples/native-gallery) exercises the complete
path: an independently compiled ELF, a persistent `/home` round trip, and a
window on the real compositor.

## Build and run

```powershell
cargo xtask native --path examples/native-gallery --name native-gallery --run --tcg
```

Without `--run`, the command only builds the app and the image. The separate
steps are visible in the output:

1. `cargo build --manifest-path examples/native-gallery/Cargo.toml --target
   x86_64-unknown-none` runs with a private `target/native` directory and the
   userspace flags (`relocation-model=static`, `code-model=small`,
   frame pointers, release LTO off).
2. The package's `build.rs` applies [`userspace/linker.ld`](../userspace/linker.ld),
   which places the static `ET_EXEC` at `0x00400000` and emits RX, R, RW and
   `PT_TLS` segments.
3. The ELF is copied to `build/apps/<name>.elf` and added to the initramfs as
   `/bin/<name>.elf`. `/etc/startup-apps` lists it.
4. `--run` boots the generated `build/tigeros-native.img` under QEMU, waits for
   the application's `<name> WINDOW` marker, asks QMP for a PNG screenshot, and
   requires `<name> PASS`, successful process exit and address-space reaping. Evidence is written to
   `build/native/`.

## Application contract

An external app is a normal `#![no_std] #![no_main]` TigerOS binary:

```rust
#![no_std]
#![no_main]
use tiger_rt as rt;

rt::entry!(main);

fn main() -> ! {
    rt::print("hello from an external ELF\n");
    rt::exit(0)
}
```

It uses the public `tiger-rt`, `tiger-ui` and `tiger-gfx` crates. The app:

* must link against `userspace/linker.ld` with the low-address userspace code
  model;
* must be a static x86-64 `ET_EXEC` with no dynamic loader, runtime relocations
  or executable stack;
* receives the v1 `int 0x80` ABI, including threads, static initial-exec TLS,
  futexes, filesystem calls and the window protocol;
* has at most 64 threads; the global limit is 512 tasks and 128 process leaders;
* can write only under `/home` and `/tmp`;
* has no Rust `std`, libc or pthreads. The raw ABI includes demand-paged `mmap`, file snapshots, signals and shared memory; `tiger-rt` wraps only a subset, so use raw syscalls where a wrapper is absent.

The app must print its own deployment markers if `cargo xtask native --run` is
used. The convention is `<name> WINDOW ...` once a window has been painted and
`<name> PASS ...` just before a zero exit. The demo uses exactly:

```text
native-gallery WINDOW 640x360 shared
native-gallery PASS fs gui external-build
```

## The native-gallery demo

The demo verifies `VERSION == 1`, writes and reads back
`/home/tiger/native-gallery.txt`, removes it, creates a 640x360 shared-memory
window, paints a TigerUI scene, keeps the window visible for eight seconds and
exits 0. A captured run produced:

```text
process: spawn pid=7 parent=0 native-gallery entry=0x400000 cr3=0x9b4000
user: pid=7 tid=7 native-gallery: native-gallery WINDOW 640x360 shared
user: pid=7 tid=7 native-gallery: native-gallery PASS fs gui external-build
process: exit pid=7 native-gallery status=0 preemptions=2 threads=1
process: reaped pid=7 native-gallery freed_frames=46 ...
external app PASS: screenshot build/native/native-gallery.png
```

The screenshot and result file are local evidence, not committed build output.
The example is not included in the default `cargo xtask image`; only the native
command creates the deployment image.

## Deployment boundary

The kernel treats `/etc/startup-apps` as trusted initramfs configuration and
validates each name as an alphanumeric/`-`/`_` executable basename before loading
`/bin/<name>.elf`. The normal image has no such file. This is a packaging and
launch mechanism, not an on-device installer, package manager, signature check,
update service or permission system. The initramfs is read-only from Ring 3 and
only the image builder writes the list.

## Honest status

The demo path is **WORKING** on QEMU/OVMF with TCG. It proves that an external
package can build against the SDK, run in Ring 3, use TLS-capable runtime code,
write persistent storage and render a compositor window. It does **not** prove
Rust `std` support, a general POSIX environment, dynamic linking, networking,
audio, GPU acceleration or execution on physical hardware. The complete external
Horizon client still needs additional platform work; the 0.4 game-extension
partial component workflow is described below.


## Game assets and the native TigerMC component (0.4 game extension)

An external application can supply a selected read-only resource directory:

```powershell
cargo xtask native --path examples/native-gallery --name native-gallery --assets path/to/pack --run --tcg
```

The pack's relative paths appear under `/share/native-gallery`. Files are sorted
for deterministic packaging. Symlinks, junction aliases, paths outside the selected
pack and paths longer than the filesystem ABI are rejected. Resources are separate
initramfs files, never sections in the kernel or application executable. They are
resident RAM files in this initial deployment path; disk-backed asset streaming and
installation of a complete game resource tree remain future work. The ESP grows
when the selected executable and resource pack exceed its original size.

The TigerMC workflow checks the installed compiler is the validated Rust 1.99.1
(`rustc 1.99.1`, commit `58cf8f9c3`) and uses the committed Cargo lockfiles.
The root `stable` alias stays installed; a changed compiler version is rejected
until explicitly validated and the game build gate updated. It builds `examples/tigermc-native` as `/bin/tigermc.elf` and
packages `build/tigermc-assets/` at `/share/tigermc`. If the default pack is
missing, it runs the host exporter against the supplied prepared resources and
then the Python texture packager (Pillow required; set `TIGEROS_PYTHON` to select
the interpreter). Existing complete exports are reused; partial exports are kept
and a fresh output directory is chosen. `--assets` supplies an explicit pack and
disables automatic preparation. To regenerate after source or resource changes,
run the exporter into a fresh path and run `tools/package_tigermc.py --world
<new-world.bin> --output <new-pack>`; pass that selected pack through `--assets`.
Automatic source fingerprint invalidation of a pre-existing pack is not yet
implemented. Deployment manifests under `build/apps/*-deployment.sha256` record
the exact ELF and asset bytes included. The component is a partial port
using actual Horizon code and exported game world data; it is not the complete
Horizon gameplay client, a Rust `std` implementation or a GPU backend.

```powershell
cargo xtask tigermc                       # install a launcher-driven image
cargo xtask tigermc --run --tcg --mem 1024 # build and run the native integration suite
cargo xtask run --existing-image build/tigeros-tigermc.img --tcg --mem 1024
```

The interactive command boots the exact packaged image. Click the Tiger Desktop
launcher and select TigerMC. This optional launcher entry exists only when
`/bin/tigermc.elf` is installed; the process receives no privileged capabilities.
Rebuilding the normal OS image does not compile the game or package its assets.

The integration suite uses its own fresh writable data image and retains results
in `build/validation/tigermc-<accelerator>-<memory>m[-runN]/`. It sends real emulated
keyboard and pointer events, captures screenshots, asks the component to save and
exit, requires exit status zero and address-space reaping, launches again by a
mouse click on the filtered launcher row, and boots a second VM with the same disk
to verify persistence of the component's native state. This state is explicitly
not a complete Minecraft world save. Run a preserved test image without rebuilding:

```powershell
cargo xtask tigermc --run --existing-image build/tigeros-tigermc.img --tcg --mem 512
```

Build availability alone does not establish gameplay correctness, Minecraft parity,
performance or successful QEMU execution. The current tree was executed with
`cargo xtask tigermc --run --tcg --mem 1024`: **13/13 checks over two boots**, including
QMP keyboard/pointer input, a 121,478-pixel frame change before reboot, a
170,258-pixel change after reboot, exit status 0, address-space reaping, a launcher
relaunch with saved camera state, and `tigermc RELOAD` after a complete VM restart.
See [VALIDATION.md](VALIDATION.md) and the real
[scene screenshot](images/tigermc-native.png) and
[relaunched viewer](images/tigermc-relaunched.png). This is a partial native CPU viewer
over actual Horizon terrain data and textures, not the original gameplay client.
