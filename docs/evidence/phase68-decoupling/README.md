# Phase 68: optional applications decoupled from the product boot image

Date: 3 December 2026. Tree: `667caed5` plus this phase. Host: Windows 11,
QEMU 11.1/OVMF, TCG, 128 MiB guest for the package and upgrade proofs.

## What was still in the boot payload

The product build reported a **1,086 KiB** compressed Browser Limine module
(`/boot/stoat-browser.sapp.z`, 2,536 KiB uncompressed) in every product boot
payload. It existed only to migrate a data volume created before Phase 64,
which has no Browser package in its persistent package store. The ordinary
runtime path did not need it: fresh volumes already carry the signed Browser
package, first-boot provisioning installs it through StoatPKG, and the desktop
launches it from `/home`.

The initramfs itself already had no Browser, Help, Calculator, About or Code
ELF. Its measured members are in `initramfs-members.txt`:

| Member group | Packed bytes | Why it stays |
| --- | ---: | --- |
| Product desktop ELFs (Terminal, Files, Notes, Image, Installer, Settings, Processes, Status) | 1,304,934 | core desktop composition, not optional packages |
| C demo/command ELFs (`c-*`, including `execrun`) | 147,129 | Terminal's out-of-box shell commands and the `run` interface |
| boot self-test probes | 26,510 | product startup self-test contract |
| home seed files | 1,061 | Welcome/shortcut documents |
| third-party notice | 530 | legal notice |
| **initramfs tar total** | **1,480,650** | reported as 1,480 KiB |

No `.sapp` archive is present in the initramfs. The persistent repository
(506 KiB) and the four optional desktop packages live on the writable data
volume, not in the boot image.

## Change

`xtask image` now builds the ordinary product image **without** the Browser
compatibility module. The old-volume migration media is an explicit opt-in:

```
cargo xtask image --upgrade-media   # build/stoatos-upgrade-media.img
```

Only that media adds the 1,086 KiB module. `cargo xtask upgrade-proof` builds
that media for its fixture, so the Phase 65 upgrade path and its 25-check gate
are preserved, but the shipped/booted product image carries no optional
application bytes.

## Measured product build

`cargo xtask image` (see `image.log`):

| | Before this phase | After |
| --- | ---: | ---: |
| Kernel boot ELF | 3,207 KiB | **3,207 KiB** |
| Product initramfs | 1,480 KiB | **1,480 KiB** |
| Browser package module | 1,086 KiB | **0 KiB** |
| Product boot payload | 5,773 KiB | **4,687 KiB** |
| `MODULE_BUDGET_KIB` | 2,856 KiB | **2,856 KiB, unchanged** |
| Product image | 66 MiB | **66 MiB** |

Measured bytes: boot ELF **3,284,341**, initramfs **1,515,520**, image
**69,206,016**. The payload drop is exactly the 1,086 KiB module measured by
the same builder.

## Persistent-guest proof

`cargo xtask pkgflow --tcg --mem 128` booted the shipped product image with a
128 MiB persistent data volume and reported **102 checks, 0 failed**. The
installed Code package was:

* installed at runtime from the persistent signed repository;
* launched from the launcher and listed in the Apps window;
* opened through its signed `.c` file association;
* updated from 1.0.0 to 1.0.1 with its settings intact;
* uninstalled, refused a truncated update without losing the working copy,
  reinstalled, and launched again after a power cycle;
* still discovered by the launcher, Apps window and association path after
  the reboot.

The gate now writes explicit pre/post boot-ELF and initramfs sizes and hashes.
`hashes-before.txt` and `hashes-after.txt` are byte-identical:

```
boot_elf  3284341 bytes  f181584d4ab4a810a7c4ba5ae0b3bc5be35ba99000ce4c654b26c1c80e0adccc
initramfs 1515520 bytes  c5825ab6c614301f84e00b7051020ee89b41ad2ca07c0859d7ac4f3fc61a3806
image     69206016 bytes dddffebef573d99eb8e3990e822c2675344b44afc86b2adfc71c4cf151abd986
```

`cargo xtask app-store --tcg --mem 128` separately reported **46 checks, 0
failed** over three boots of the same volume: Browser, Help and Calculator
were installed through StoatPKG from disk with no `/bin` copy, launched and
painted, Help updated and uninstalled, the removal survived a reboot, and the
other applications still worked.

## Boot limit

`cargo xtask bootlimit --tcg` reports **8 checks, 0 failed** with the unchanged
**2,856 KiB** module budget. The shipped 1,480 KiB product reaches the desktop
at 128 MiB (now with a 4,687 KiB payload), the padded 2,855 KiB budget image
boots, the 7,599 KiB image still fails in Limine and boots at 512 MiB, and the
damaged-member image still boots while naming the skipped member.

## Remaining coupling, stated plainly

* **Legacy-upgrade media only:** `image --upgrade-media` still carries the
  1,086 KiB Browser module. This is not in the ordinary product image or any
  ordinary product gate; it is the one-time disk-to-disk staging input for
  volumes created before Browser became a package. Removing that media would
  remove the old-volume auto-migration path, so it remains explicit.
* **Core desktop and shell ELFs:** the product desktop and C demo commands are
  still initramfs members. They are not optional launcher packages; they are
  the boot image's desktop/shell contract. Their measured packed bytes are in
  the table above.
* **Boot self-test probes:** 26,510 packed bytes remain because the product
  startup self-test launches them. They are not launcher applications.

## Raw evidence

* `image.log`: product build sizes with module 0 KiB.
* `pkgflow.log`, `results.txt`, `hashes-before.txt`, `hashes-after.txt`:
  128 MiB runtime install/launch/update/remove/reboot proof.
* `app-store.log`, `app-store-results.txt`: 128 MiB first-boot package set.
* `bootlimit.log`, `bootlimit-results.txt`: unchanged budget and 8/8.
* `upgrade-proof.log`: legacy media still upgrades the old fixture (25/25).
* `apps.log` (68/68), `visual.log` (5/5), `ux.log` and `ux-results.txt`
  (389/389, two boots), `host.log` (804 passed across 29 suites).
* `adversarial.log`: host fuzz and guest sandbox/stress suite PASS.
* `build.log`: `cargo xtask build` exit 0.
* `browser-blocked.log`: the unchanged browser gate still fails before boot on
  the missing SpiderMonkey shell; it was not weakened.
* `ux-first-fail.log`, `ux-second-fail.log`: the two earlier UX runs that
  failed only the pre-existing settled-chrome allocation audit.
* See the Phase 68 section of `docs/VALIDATION.md` for the full gate table.
