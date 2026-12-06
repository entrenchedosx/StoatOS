# Phase 79 evidence: a user picture as the desktop wallpaper

Tree: `main` on top of Phase 78 (`4016ac7a`), 6 December 2026. Product image
built with `cargo xtask image`; packed with the in-tree development publisher.

## What the boot test drives

The UX gate opens `photo.jpg` from the real Pictures folder through Files, so
the same association path and the same bounded `stoat_gfx::jpeg` decoder are
used. It then clicks the Image Viewer's **Set wallpaper** button. The serial log
shows the whole chain on one boot:

```
viewer: wallpaper set path=/home/stoat/Documents/pictures/photo.jpg revision=…
desktop: wallpaper picture path=/home/stoat/.wallpaper.jpg image=32x24
desktop: appearance changed: … wallpaper Picture
```

The photo is the repository's real 32 x 24 baseline JPEG. The kernel validated
it, copied it to `/home/stoat/.wallpaper.jpg` and queued the same settings text
a built-in style uses, so the desktop decoded the copy rather than reading the
source file on every paint.

Later in the same Settings session, with the picture current, the gate:

1. clicks the left paging chevron and selects Midnight, asserting
   `wallpaper Midnight`;
2. pages back and clicks the fifth card of the second page, asserting
   `wallpaper Picture` and the `image=32x24` decode line again;
3. returns to page one and selects Midnight once more, leaving a built-in style
   in force while the picture remains available to re-select.

The picture entry appears only while `/home/stoat/.wallpaper.jpg` exists or is
selected. Ten entries still fit two pages of five, so the window, card size and
vertical layout are unchanged; the user card is slot five of page two. The picker unit tests keep both orders: 23 Tab stops with nine cards, 24 with
the picture. The live G8 pass selects Midnight, the third card of page one, so
the click-the-third-card path still selects the same built-in style.

## Boot artifacts

Extracted from the EFI system partition of `build/stoatos-debug.img` (dd at the
1 MiB partition offset, then 7z):

```
3129160 bytes  /boot/stoatos.elf
               sha256 4950acf080595d9a041232428f6b68c5a32c22964bf7c40f3f5d2a6bd68af2d8
1534464 bytes  /boot/initramfs.tar   (1498 KiB)
               sha256 b1c1317bbdfb32c8c09435d7f8a14e913b84ebb3e5ec1e904da9004b01ab8bc6
```

The image build reports `boot payload 4554 KiB` with no package module.
`MODULE_BUDGET_KIB` remains **2,856** in `xtask/src/main.rs` and
`xtask/src/pkgflow.rs`, leaving 1,358 KiB of initramfs headroom.

Compared with Phase 78: boot ELF 3,129,112 -> 3,129,160 bytes (+48) and
initramfs 1,532,416 -> 1,534,464 bytes (+2,048). The new code is the syscall
arm, the settings-channel submit, the picker choices and the Ring 3 button; no
image data is added because the picture is a user file.

## Checks

| Check | Result |
| --- | --- |
| `cargo xtask build` | PASS |
| `cargo xtask test` | **813 passed, 0 failed** (`build/phase79-test-final.log`) |
| `cargo xtask ux --tcg --mem 512` | **396 checks, 0 failed** (`build/phase79-ux-final.log`) |
| `cargo xtask apps --tcg --mem 512` (package apps) | **68 checks, 0 failed** (`build/phase79-apps.log`) |
| `cargo xtask image` | PASS, sizes above (`build/phase79-image-final.log`) |
| Wallpaper/picker host tests | `stoat-ui`: Picture is excluded from the nine built-ins and the supplied JPEG decodes to 32 x 24 at a 320 x 180 desktop surface; `stoat-client-apps`: 10-entry tab order/paging/hit-testing, JPEG-only button gating and a 32 x 24 full-size decode |
| Settings persistence | Host round trip proves `wallpaper = Picture` survives the config file and a subsequent built-in style still round-trips |

The `cargo xtask ux` run includes a second boot on the same writable disk; the
settings file ends on Midnight because the gate deliberately reverts, while the
picture file remains. The same boot is also the evidence that the nine built-in
styles, the paging chevrons and the existing card-click gate still pass.

## Limits

- Only baseline JPEG is accepted as a wallpaper; PNG and BMP remain viewable in
  the Image Viewer but the button refuses them with a readable notice.
- There is one picture slot and one fixed path. Choosing a built-in style does
  not delete the picture, and there is no gallery of several user pictures.
- A missing or damaged picture file falls back to Forest at boot and is logged;
  the stored selection is not silently rewritten.
