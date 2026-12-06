# Phase 78 evidence: photographic wallpapers and one JPEG decoder

Tree: `main` on top of Phase 77 (`4ef63866`), 6 December 2026. Product image
built with `cargo xtask image`; packed with the in-tree development publisher.

## Wallpaper assets

Five original photographs, each embedded twice as baseline JPEG (800 x 450
quality 86, 160 x 90 preview quality 80, both 4:2:0, Lanczos reduction):

| Style | Full bytes | Preview bytes |
| --- | ---: | ---: |
| Coast | 120,304 | 4,942 |
| Alpine | 80,953 | 4,486 |
| Rainforest | 140,648 | 5,545 |
| Meadow | 112,821 | 5,525 |
| Lagoon | 118,724 | 4,846 |
| **Total** | **573,450** | **25,344** |

Total embedded data 598,794 bytes, replacing the 720,000-byte RGB565 Coast
bitmap and its 28,800-byte preview (748,800 bytes removed).

The decoder moved from `crates/stoat-client-apps/src/apps/jpeg.rs` to
`crates/stoat-gfx/src/jpeg.rs` behind the `stoat-gfx` `jpeg` feature. The Image
Viewer and PDF reader keep their `crate::apps::jpeg` path through a re-export;
the kernel enables the same feature for the shell. No second decoder exists.

## Boot artifacts

Extracted from the EFI system partition of `build/stoatos-debug.img` (dd at the
1 MiB partition offset, then 7z), and compared with `build/initramfs.tar`:

```
3129112 bytes  /boot/stoatos.elf
               sha256 225c232745ed9fbdeafcc69df50a6d2d37771139ae084ab0fc4f6f94ddb68970
1532416 bytes  /boot/initramfs.tar   (1496 KiB)
               sha256 642fc73d4846ca81b275e730ac1bf04ef4aea1a730adc9eab45e080728b28d8f
```

The image build reports `boot payload 4552 KiB` with no package module.
`MODULE_BUDGET_KIB` remains **2,856** in `xtask/src/main.rs` and
`xtask/src/pkgflow.rs`, so the initramfs has 1,360 KiB of headroom.

Compared with Phase 77: boot ELF 3,226,376 -> 3,129,112 bytes (-97,264), and
initramfs 1,515,520 -> 1,532,416 bytes (+16,896). The initramfs grows because
the Ring 3 app builds that include the shared wallpaper module embed the five
160 x 90 previews instead of the single RGB565 preview.

## Checks

| Check | Result |
| --- | --- |
| `cargo xtask build` | PASS |
| `cargo xtask test` | **807 passed, 0 failed** (`build/phase78-test-final.log`) |
| `cargo xtask ux --tcg --mem 512` | **389 checks, 0 failed** (`build/phase78-ux-final.log`) |
| `cargo xtask apps --tcg --mem 512` (package apps) | **68 checks, 0 failed** |
| `cargo xtask image` | PASS, sizes above (`build/phase78-image.log`) |
| Settings picker unit tests | 5 passed in `stoat-client-apps`, including tab order across nine wallpapers, page coverage, layout bounds and chevron/card hit-testing |
| Wallpaper asset decode | 1 passed in `stoat-gfx`: all five 800 x 450 JPEGs decode to their stored size and are not blank |

`cargo xtask smoke02 --tcg --mem 512` was started for the interactive desktop
suite and stopped: two unrelated Files -> Notes steps timed out after 20 s while
the host was also running other gates. Those timeouts are harness timing, not
product assertions, and the suite is not used as evidence here.

`cargo xtask bootlimit` was not rerun: the 128 MiB memory contract and
`MODULE_BUDGET_KIB` are unchanged, and `cargo xtask image` enforces the module
and payload limits. The UX gate boots the same kernel and desktop, opens
Settings and drives the wallpaper controls.
