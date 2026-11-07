# Native applications and deployment (TigerOS 0.4)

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
   requires `<name> PASS` before the app exits. Evidence is written to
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
* has at most 16 threads; the global limit is 160 tasks and 31 process leaders;
* can write only under `/home` and `/tmp`;
* has no Rust `std`, libc, pthreads, signals, `mmap`, sockets or networking.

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
audio, GPU acceleration or execution on physical hardware. `TigerMC/` is an
existing external Horizon project and is not part of this deployment path.
