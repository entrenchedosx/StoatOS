# Phase 65: pre-upgrade Browser delivery

This evidence covers one outcome: a data volume created by the previous
release (Browser absent from its StoatPKG store, with a user document, desktop
settings and Code 1.0.0 installed) is upgraded by the shipped image at 128 MiB,
without rebuilding or changing the kernel/initramfs on disk.

## Reproduction before the fix

`upgrade-before/` is the output of:

```text
STOAT_UPGRADE_EXPECT_MISSING=1 cargo xtask upgrade-proof
```

The fixture is created by `image::create_preupgrade_data_volume`: 128 MiB,
Help/Calculator/About staged, no `stoat-browser*.sapp`, Code 1.0.0 installed,
`/home/stoat/Documents/legacy-notes.txt`, and settings with `accent=4`,
`light=true`, `reduce_motion=true`. The volume carries the old
`desktop-provisioned` marker.

`upgrade-before/results.txt` is **16 checks, 0 failed** for the *pre-fix*
behavior: the launcher logs
`cannot launch Browser: Browser isn't installed. Install the Browser package from Apps.`,
no Browser package is installed, and the document, settings and Code survive.
This is the reported hole, captured before the delivery change.

## After the fix

`upgrade-after/` is the output of the ordinary `cargo xtask upgrade-proof` on the
committed tree. It reports **25 checks, 0 failed**:

* the product initramfs is 1,478 KiB and contains no `/bin/stoat-browser.elf`;
* boot 1 stages the signed Browser package from the separate compressed Limine
  module on the ESP and installs it through StoatPKG;
* Browser launches as an isolated process, paints a window, and `apps` lists
  `stoat-browser 1.0.0`;
* the user document, light/reduced-motion settings and Code 1.0.0 are intact;
* boot 2 installs nothing, keeps the Browser launcher/application-centre entry,
  and launches it again;
* the product image and initramfs hashes are byte-identical after the upgrade
  and power cycle.

The serial logs contain `staged release Browser package on persistent storage
(2597836 bytes from a 1112155-byte disk module)` and
`provision: installed stoat-browser 1.0.0 signed by StoatOS Desktop Publisher`.
The second boot contains `browser package already provisioned; nothing to do`.

## Required gates

`gates/` contains the full logs from the sequential run:

| Gate | Result |
| --- | --- |
| `cargo xtask bootlimit` | 8 checks, 0 failed |
| `cargo xtask apps` | 68 checks, 0 failed |
| `cargo xtask pkgflow` | 84 checks, 0 failed |
| `cargo xtask app-store` | 46 checks, 0 failed |
| `cargo xtask visual` | 5 checks, 0 failed |
| `cargo xtask ux` | 389 checks, 0 failed |
| `cargo xtask test` | 804 passed, 0 failed across 29 suites |
| `cargo xtask adversarial` | PASS (host fuzz, guest sandbox and stress suites) |
| Browser gate | BLOCKED externally: missing `build/ext/gecko-build/dist/bin/js`; unchanged |

`host-tests.txt` and `adversarial.txt` are the raw run logs. The Browser gate
was not weakened or skipped.
