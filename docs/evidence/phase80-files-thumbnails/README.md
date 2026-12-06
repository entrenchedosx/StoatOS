# Phase 80 evidence: decoded picture thumbnails in Files

Tree: `main` on top of Phase 79 (`5e3f094f`), 6 December 2026. Product image
built with `cargo xtask image`; packed with the in-tree development publisher.

## What the boot test drives

The UX gate opens the real Pictures folder through Files. The Files window is
the ordinary Ring 3 `stoat-files` process; the pictures are the same fixtures
used by the Image Viewer workflow: an 8 x 8 PNG, a 4 x 4 BMP, a 32 x 24 JPEG,
and deliberately broken PNG/JPEG files. On first paint of the listing the
serial log shows:

```
files: thumbnail path=/home/stoat/Documents/pictures/alpha.png image=8x8 bytes=91 cache=1
files: thumbnail path=/home/stoat/Documents/pictures/beta.bmp image=4x4 bytes=102 cache=2
files: thumbnail path=/home/stoat/Documents/pictures/broken.png unavailable reason=PNG chunk is too large
files: thumbnail path=/home/stoat/Documents/pictures/photo.jpg image=32x24 bytes=887 cache=4
files: thumbnail path=/home/stoat/Documents/pictures/unsupported.jpg unavailable reason=unsupported image format; PNG, JPEG and BMP are supported
```

A corrupt or unsupported picture is cached as a failure, so it keeps the
generic file glyph and is not re-read on every repaint. The listing remains
usable: the same run then opens `alpha.png`, `beta.bmp` and `photo.jpg` in the
Image Viewer through Files, and asserts the existing corrupt/unsupported error
windows. The three new V0 checks in `results.txt` are:

```
[PASS] V0 Files decodes a thumbnail for a PNG row
[PASS] V0 Files decodes a thumbnail for the JPEG row
[PASS] V0 a corrupt picture keeps the generic glyph and leaves the listing usable
```

## Why this item

`docs/DESKTOP_READINESS.md` lists removable-media mount/unmount and hot-plug
first, then Files thumbnails and modification-time sorting. The tree has one
virtio-blk queue and one data volume, no USB mass-storage driver, no FAT or
other foreign filesystem reader, no VFS unmount and no PCI/ACPI hot-plug. That
item is a multi-subsystem storage project, not one increment. Phase 80 therefore
delivers the thumbnail half of the next item and leaves modification-time
sorting open until `DirEntry` carries a timestamp.

## Implementation

- `Files` prepares only the visible picture rows before painting and replaces
  the generic glyph with a 28 x 22 scaled surface.
- PNG, baseline JPEG and BMP use the Image Viewer's existing bounded
  `decode_image`; the 16 MiB source limit and decoder dimension limits are
  unchanged.
- A per-window cache holds 48 surfaces keyed by path and file size. Decode
  failures are cached too. Only the scaled surface is retained.
- The `thumbnails` feature is on by default in `stoat-client-apps` and declared
  but off in the kernel's shared copy of Files. No ABI call, capability, window
  size, settings key or `MODULE_BUDGET_KIB` changed.

## Boot artifacts

Extracted from the EFI system partition of `build/stoatos-debug.img` (dd at the
1 MiB partition offset, then 7z):

```
3129160 bytes  /boot/stoatos.elf
               sha256 4277675921d5139ccfe2be4c914aa3b20b52313e3df0f1b98a0d7e29f1b8405d
1552896 bytes  /boot/initramfs.tar   (1516 KiB)
               sha256 62b990d4a17901e075c0f4883e4790fd45eb5e731b906f41d177c950e013cad2
```

The image build reports `boot payload 4572 KiB` with no package module and a
66 MiB image. `MODULE_BUDGET_KIB` remains **2,856** in `xtask/src/main.rs` and
`xtask/src/pkgflow.rs`, leaving **1,340 KiB** of initramfs headroom.

Compared with Phase 79: boot ELF 3,129,160 -> 3,129,160 bytes (unchanged) and
initramfs 1,534,464 -> 1,552,896 bytes (+18,432) because the Files executable
now carries the thumbnail decoder path. The wallpaper/picture files and their
settings shape are untouched.

## Checks

| Check | Result |
| --- | --- |
| `cargo xtask build` | PASS |
| `cargo xtask test` | **815 passed, 0 failed** (`build/phase80-test.log`) |
| `cargo xtask ux --tcg --mem 512` | **399 checks, 0 failed** (`build/phase80-ux.log`, run `debug-tcg-512m-ux-disk128m-run72`) |
| `cargo xtask apps --tcg --mem 512` | **68 checks, 0 failed** (`build/phase80-apps.log`) |
| `cargo xtask image` | PASS, sizes above (`build/phase80-image.log`) |
| Thumbnail host tests | `stoat-client-apps`: aspect-preserving scale into the 28 x 22 box from the real 32 x 24 JPEG, and the bounded size-keyed cache/eviction |

The UX run includes the existing second boot and persistence checks. The
serial log and screenshots are in
`build/validation/debug-tcg-512m-ux-disk128m-run72/`; the thumbnail lines are
at serial-log lines 3142-3146.

## Limits

- No modification-time column or sort yet; `DirEntry` still has no timestamp.
- Thumbnails are decoded on first paint and are not persisted across runs.
- The legacy in-kernel Files build does not enable the feature and shows the
  generic glyph; the product desktop uses the Ring 3 executable.
- The cache is per window, so a second Files window decodes its own visible
  rows.
- Removable-media mount/unmount and hot-plug remain unimplemented, as described
  above.
