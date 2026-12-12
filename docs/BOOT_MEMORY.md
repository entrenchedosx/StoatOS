# Boot memory at 128 MiB

> Chronological record. Each section's sizes and budgets describe the tree at its date; current
> build results are in [VALIDATION.md](VALIDATION.md).

StoatOS must boot with 128 MiB of RAM. Until 2.3.1 the debug test image stopped there **inside the bootloader**:
the serial log showed only `BdsDxe: starting Boot0001` and the kernel never printed a line.

## What was observed (all with QEMU, TCG, UEFI/OVMF, Limine 12.9.6)

* Limine's own diagnostics (`serial: yes`, `verbose: yes`) show the real failure:

  ```
  limine: Loading module `boot():/boot/initramfs.tar`...
  PANIC: High memory allocator: Out of memory
  ```

* The kernel is loaded first and succeeds; the failure is the allocation for the **initramfs module**.
* Release image, 128 MiB, padded with a file so only the initramfs size changes (kernel unchanged, boot ELF 2150 KiB):

  | initramfs | result |
  | --- | --- |
  | 6255 KiB (unpadded) | boots |
  | 7055 KiB | boots |
  | 7135 KiB | boots (before Phase 1) |
  | 7195 KiB | **stops in Limine** (before Phase 1) |
  | 6655 KiB | **stops in Limine** after the Phase 1 kernel growth |
  | 5120 / 4095 / 3839 KiB | **stop in Limine** after the Phase 1 kernel growth |
  | 3584 KiB | boots |
  | 2816 KiB | boots (current budget, 128 MiB; 256 KiB below the last failure) |
  | 7255 KiB | **stops in Limine** |

  The boundary lies between 7135 and 7195 KiB, which is the size of the one free hole the kernel's memory map
  shows between 1 MiB and 8 MiB (`0x100000-0x800000`, 7168 KiB). In the passing 128 MiB release boot the module sits at
  the top of that hole (`0x1e4000-0x800000`) and the kernel at `0x1819000`.
* The same 7278 KiB debug initramfs boots at 132+ MiB guests (138, 144, 160 MiB tried; 135 MiB passes, 132 does not), where
  Limine finds a larger block (`0x17a4000-0x21ed000`, 10 532 KiB). Boot loads at 512 MiB are unaffected.
* Splitting the initramfs into two modules did **not** help (tried, then reverted): the 128 MiB guest has one usable hole
  of about 7 MiB, and the second module did not fit next to the first (debug 3339 KiB + 3939 KiB hung as before).
* Limine's `quiet: yes` was tried and changed nothing. (A `--resolution 640x480` run also hung, but it was not confirmed that the harness applied it, so no conclusion is drawn about resolution.)

**Conclusion (what is proven and what is inferred).** Proven: at 128 MiB Limine fails with an out-of-memory panic in the
module allocator once the initramfs (plus kernel) passes the measured threshold, the same image boots with more RAM, and
reducing the initramfs restores the boot. Inferred, not proven: the exact set of free blocks Limine sees (the kernel can
only show the map *after* the handoff, which is what the log lines below record). Limine's allocator source was not read.

`memory: map ...` DEBUG lines in the kernel log now print the memory map at boot, so a passing run shows where Limine put
the kernel and the modules.

## Phase 24 measurement (18 November 2026)

The product initramfs is **2599 KiB** (kernel 11678 KiB, boot ELF 3234 KiB), up
12 KiB from 2587 KiB after adding the native `execrun` launcher and the exec
code. `cargo xtask bootlimit --tcg` booted it at 128 MiB and also booted the
2816 KiB budget; a 7600 KiB image still fails at 128 MiB and boots at 512 MiB.
The 3403 KiB C-test image and the 3295 KiB apps image remain large validation
fixtures (1024/512 MiB), not product configurations. The budget was not changed.

One fixture now needs 512 MiB: `dnstest` adds a virtio-net NIC and a 16 MiB data
disk, and at 128 MiB Limine reports `PANIC: High memory allocator: Out of memory`
loading the 2611 KiB initramfs (boot payload 5845 KiB). Phase 22's 2598 KiB image
(5820 KiB payload) fitted the same configuration. The product image itself still
boots at 128 MiB (`bootlimit` 7/7), so this is a device-dependent fixture margin,
not a product regression. The 2816/9216 KiB budgets do not model the NIC/disk
hole; recovering about 25 KiB of payload or measuring a network-aware budget is
the follow-up.

## Phase 38 measurement (21 November 2026)

The product initramfs is **2686 KiB** (kernel 12957 KiB, boot ELF 3270 KiB,
boot payload 5957 KiB). Stoat Code is a signed package installed under
`/home/stoat/Applications/stoatcode`, not a product initramfs file:
adding its 289 KiB executable to the product image pushed the budget image over
the measured 128 MiB Limine allocation and `cargo xtask bootlimit --tcg` failed
4/7. With the editor packaged, `bootlimit` is 7/7 again: the 2768 KiB budget
boots at 128 MiB, a 7600 KiB image stops in Limine, the same image boots at
512 MiB, and the damaged-member image still reaches the desktop. The StoatForge
validation image carries the StoatDev and Stoat Code `.sapp` files and runs at
512 MiB; it is not a product configuration.

## Phase 25 measurement (19 November 2026)

The dynamic-loader code grew the kernel boot ELF from 3234 KiB to **3250 KiB** (kernel
11762 KiB). The product initramfs is **2605 KiB** (boot payload 5855 KiB) and still boots at
128 MiB. A padded **2816 KiB** module no longer does: its 6066 KiB payload panics in Limine,
16 KiB past what Phase 24 booted. `MODULE_BUDGET_KIB` was therefore re-measured **down** to
2800 KiB (payload 6050 KiB, the same total that booted before) — a tightened limit, not a
raised one. `cargo xtask bootlimit --tcg` passes 7/7: a 7599 KiB image fails at 128 MiB with
Limine's own allocator panic, the same image boots at 512 MiB, 2800 KiB boots at 128 MiB, and
the damaged-compressed-member image still reaches the desktop.

Large fixtures are unchanged in policy: the C-test image is **3717 KiB** and the apps image
**3300 KiB**; both declare themselves large fixtures and run at 1024/512 MiB. The
`dnstest` NIC/disk fixture now has an explicit minimum: `cargo xtask dnstest` defaults to
512 MiB and refuses `--mem` below 512 with the reason, instead of letting Limine panic and
look like a DNS failure. The 128 MiB product constraint is verified by `bootlimit`, not by
the network fixture.

## StoatRender II measurement (21 November 2026)

At the failure the debug boot ELF was **3266 KiB**, and the old 2800 KiB module
budget's padded image placed a **6065 KiB** payload, beyond the 6050 KiB payload
last verified at 128 MiB. The failure was therefore in the acceptance budget,
not the product: the damaged-member recovery image still reached the desktop at
128 MiB.

After the final fixes the boot ELF is **3270 KiB**, the product initramfs
**2609 KiB** and the payload **5879 KiB**. `MODULE_BUDGET_KIB` was **lowered** to
**2768 KiB**; the tested 2767 KiB budget image is a **6038 KiB** payload, with
the product retaining a 154 KiB margin. `cargo xtask bootlimit --tcg` passes
7/7: 2767 KiB boots at 128 MiB, 7599 KiB fails in Limine and boots at 512 MiB,
and the damaged-member recovery image boots to the desktop at 128 MiB. The perf
image adds a packaged test app and boots at 1024 MiB; it uses the documented
large-fixture path rather than claiming the product module budget fits it.

## Fix

Programs in the initramfs are stored **zlib-compressed** (`/bin/x.elf.z`, any `.elf` of 8 KiB or more). The kernel
(`stoat-vfs::tar::unpack_with`, `miniz_oxide`) inflates each member into the RAM filesystem as it unpacks the archive, so
only one program is ever decompressed at a time and the files in `/bin` are byte-identical to before. Nothing was removed
from any image.

| Debug test image (ctest) | Before | After |
| --- | --- | --- |
| initramfs | 7278 KiB | 3029 KiB |
| kernel boot ELF + initramfs | 9605 KiB | 5380 KiB |
| 128 MiB boot | hangs in Limine | boots, C tests 63/63 |

Cost: inflating the programs at unpack time did not produce a measurable boot-time change. Guest-clock time to "desktop ready" (TCG, debug, 512 MiB, kernel log time stamps from the `interactions` serial logs): 0.79-1.19 s in 8 runs after the change, 0.88-1.06 s in 3 runs before it. Small samples in the same noise range.

## Regression protection

* `cargo xtask image` (every image build) refuses a debug or release image whose initramfs exceeds `MODULE_BUDGET_KIB`
  (2816 KiB; the budget shrinks as the kernel grows, and Phase 21 re-measured it with the 3222 KiB
  boot ELF: 3072 KiB no longer boots at 128 MiB, 2816 KiB does; the product initramfs is about 2.5 MiB) or
  whose kernel plus initramfs exceeds
  `PAYLOAD_BUDGET_KIB` (9216 KiB, measured pass 9285 KiB, fail 9345 KiB). The error lists the largest programs, as packed.
  Images that deliberately ship large fixtures and boot with 512 MiB set `LARGE_PAYLOAD_OK` and skip the check.
* `cargo xtask bootlimit` reproduces the mechanism with Limine's own diagnostics: an initramfs of 7600 KiB must stop at
  128 MiB with `High memory allocator: Out of memory`, the same image must boot at 512 MiB, and an initramfs of exactly the
  budget must boot at 128 MiB. If Limine or OVMF change so the first case boots, the scenario fails and the constants
  should be re-measured.

## Phase 2F measurement (14 November 2026)

The C-test image no longer packs the runtime-only C++/SQLite/dynamic test executables; those remain in the
`firefox-runtime` image, which has a larger memory budget. This reduces the debug ctest initramfs from 3322 KiB to
**3247 KiB** (81 KiB below the 3328 KiB budget) and the release ctest image to **3022 KiB** (306 KiB margin). All 63
guest checks still pass on two boots at both 128 and 512 MiB. `nettest` similarly uses only its guest program and
produces a 2513 KiB initramfs instead of failing the budget at 3354 KiB.

The product image remains 4911 KiB boot payload debug and 4489 KiB release. The debug `legacy-desktop` smoke image is
larger (3593 KiB boot ELF, 6105 KiB payload) and does **not** reach the kernel at 128 MiB, while release 128, debug
256/512 and debug ctest 128 all boot. This is a debug desktop/kernel footprint limit, not a budget-check failure; it
is tracked as **BLOCKED** in `docs/FIREFOX_REQUIREMENTS.md` (BOOT-001). Do not raise the budget to make it boot.

## Audit of the decompression path (2.3.2)

`stoat-vfs::tar::inflate_zlib` / `unpack_with` (called by `kernel/src/fs.rs`) were reviewed and hardened. The kernel no
longer calls `miniz_oxide` itself; the decoder lives in `stoat-vfs`, where it is unit-tested on the host.

| Question | Answer |
| --- | --- |
| Format validation | The member must be exactly one zlib stream: header parsed, deflate data, Adler-32 verified. Bytes after the end of the stream are rejected (`TrailingData`). |
| Size limits | 16 MiB per member (`MAX_MEMBER_BYTES`) and 64 MiB for all members together (`MAX_INFLATED_TOTAL_BYTES`, new). Before this, many members could each expand to 16 MiB and exhaust memory. |
| Decompression bombs | A 4 MiB run of zeros packs into under 8 KiB; it is refused when the limit is below its size and accepted exactly at it (tested), and four 40 KiB members against a 100 KiB total stop after two. |
| Allocation failure | The output buffer grows with `try_reserve_exact`; failure is `OutOfMemory` for that member, not a panic. The decompressor's own state (a few KiB) is an ordinary allocation. A real allocation failure was **not** forced in a test. |
| Integer overflow | Sizes use saturating arithmetic and `min`; the consumed/produced counts reported by the decoder are checked against the buffers; the tar header parser already used `checked_add`. |
| Truncated and corrupt data | Every truncation of a stream (all prefix lengths), a flipped bit, garbage, an empty member and trailing data are rejected (unit tests). |
| Silent program deletion | Before: a damaged member aborted the whole unpack with an error log and every later member silently went missing. Now the member is skipped, nothing is written under either name, `UnpackStats::damaged` lists it and the kernel logs `initramfs member <path> skipped: <reason>`; all other members are unpacked. |
| Kernel panic on bad optional content | `cargo xtask bootlimit` boots (128 MiB) an image with a deliberately damaged `.z` member: it reaches the desktop and the log names the member. A damaged **required** program (for example `/bin/worker-a.elf`) still stops the boot at "loading bundled userspace ELF", after the log line that names the cause; that is intended. |
| Byte-for-byte integrity | `round_trips_many_shapes_byte_for_byte` (random and run-length data, 10 sizes from 0 to 70 000 bytes), and `cargo xtask image` now unpacks every finished initramfs with the kernel's own unpacker and compares **every program and file with its source bytes** before writing the image (the encoder is `flate2`, the decoder `miniz_oxide`). |
| Boot-size protection | Unchanged (`MODULE_BUDGET_KIB`, `PAYLOAD_BUDGET_KIB`, `bootlimit`). |

## Phase 23 measurement (18 November 2026)

* Kernel boot ELF **3234 KiB** (saved-file kernel 11680 KiB), product initramfs **2587 KiB**,
  boot payload **5822 KiB**. The product image is unchanged in size by Phase 23.
* `cargo xtask bootlimit --tcg` passes **7/7**: 2816 KiB boots at 128 MiB, 7600 KiB does not,
  the same image boots at 512 MiB, and a damaged compressed member is skipped while the desktop
  is still reached. `MODULE_BUDGET_KIB` and `PAYLOAD_BUDGET_KIB` are unchanged.
* The C-test image is **3345 KiB** and boots at **1024 MiB**. `xtask/src/ctest.rs` now declares
  `LARGE_PAYLOAD_OK` permanently, with a comment, because that image is a large validation
  fixture (SQLite, NSPR, libpng, the C++/Rust runtimes). This is the scenario's existing
  documented mechanism, not a weakened budget: the 128 MiB product path still enforces 2816 KiB.
  The apps image likewise uses the documented 1024 MiB path.

## Phase 22 measurement (18 November 2026)

* Kernel boot ELF **3210 KiB** in the hardware-gate image and **3222 KiB** in the desktop/C-test
  build (the same size Phase 21 used to re-measure the module budget). Standard desktop image:
  initramfs **2586 KiB**, boot payload **5797 KiB**. The product image is unchanged by Phase 22.
* `cargo xtask bootlimit --tcg --mem 1024` passes **7/7** with this kernel: 7600 KiB stops at 128 MiB,
  the same image boots at 512 MiB, 2816 KiB boots at 128 MiB, and a damaged compressed member is skipped
  with the desktop still reached.
* 256 MiB standard boot: **20/20**; 512 MiB SMP batches; 1024 MiB functional suites. No 128 MiB
  regression was measured beyond the budget above.
* **Pre-existing budget-policy mismatch, not a Phase 22 regression.** The ctest image (**3322 KiB**)
  and the apps image (**3282 KiB**) were above the 2816 KiB module budget that commit `975d8e9`
  re-measured for the 2586 KiB product image. Phase 21's own successful ctest used a **3320 KiB**
  image at **1024 MiB** (63/63) and predates that commit. Phase 23 made the C gate's
  `LARGE_PAYLOAD_OK` declaration permanent rather than editing it in and out for every run; the
  guard constants were still not changed. The 128 MiB product path is unaffected and re-verified
  by `bootlimit` (7/7).
* `PAYLOAD_BUDGET_KIB` (9216 KiB) is now unreachable: with a 3210-3222 KiB kernel and a 2816 KiB
  module budget the largest accepted total is about 6038 KiB, so `MODULE_BUDGET_KIB` always binds first.
  The 9285/9345 measurement predates the kernel growth. It was left at 9216: lowering it would need a
  fresh 128 MiB boundary measurement, and the current value cannot admit a non-booting image.

## Phase 46 (StoatBrowser Turbo): 2704 KiB budget, no headroom

Phase 46 re-measured the boundary because the browser and loader changes grew
both the boot ELF and the initramfs. The final build is a 3302 KiB boot ELF and
a 2703 KiB product initramfs (payload 6006 KiB). A padded 2768 KiB module
(payload 6070 KiB) stopped in Limine with `High memory allocator: Out of
memory` at 128 MiB; the 2704 KiB damaged-member product image (payload 6007 KiB)
booted. `MODULE_BUDGET_KIB` was therefore **lowered** from 2768 to 2704, and
`cargo xtask bootlimit --tcg` passed **7/7**: the budget image starts the kernel,
the 7600 KiB image still fails at 128 MiB and boots at 512 MiB, and the damaged
product image reaches the desktop.

## Phase 47: 2706 KiB budget after the Ring 3 terminal relink

A routine rebuild moved the packed module from 2703.5 to 2706.5 KiB without a
source change to the Ring 3 terminal: relinking its shared crates produced a
3.3 KiB larger compressed `bin/stoat-terminal.elf.z` (278,720 -> 282,086
bytes), and every other member was byte-identical. The image build refused it
against the 2704 KiB Phase 46 budget, before QEMU started.

The boundary was re-measured rather than raised by assertion. At a 2706 KiB
budget, `cargo xtask bootlimit --tcg` passes **7/7**:

* the padded budget image is **2707 KiB** and starts the kernel at 128 MiB;
* the damaged-member product image, which carries the real 2707 KiB module
  (2706.5 KiB packed plus the damaged test member), reaches the desktop at
  128 MiB;
* the 7600 KiB control still fails in Limine's high-memory allocator at 128 MiB
  and boots at 512 MiB, and the damaged member is skipped and named.

`MODULE_BUDGET_KIB` is therefore **2706 KiB**, the packed product module's own
size. The three kilobytes are the whole margin again: any further growth needs
the same measurement.

There is now **zero headroom** in the module budget. Any further initramfs
growth must be paid for by shrinking the kernel or an application; raising this
constant would admit an image that does not boot at 128 MiB. The unused
in-kernel browser is compiled only with the `legacy-desktop` feature; the
product desktop always launches the Ring 3 `stoat-browser`, so that engine is no
longer duplicated in the product kernel.

The Phase 22 note about device-dependent NIC/disk fixture margins still applies:
the 128 MiB product path is the bootlimit image, and a legacy-desktop smoke
fixture with different devices can be tighter than the budget test.

## Phase 48: 2720 KiB budget after browser PNG decoding

Bounded PNG image loading in the Ring 3 `stoat-browser` (fetch, decode, scaled
paint and intrinsic sizing) grew the packed product module from 2706.5 to
2720 KiB. The image build refused it before QEMU started.

The boundary was re-measured, not assumed. `cargo xtask bootlimit --tcg` at a
2720 KiB budget passes **7/7** (`build/bootlimit-2720.log`):

* the padded 2720 KiB module starts the kernel at 128 MiB;
* the damaged-member product image, carrying the real 2720 KiB module, reaches
  the desktop at 128 MiB;
* the 7600 KiB control still fails in Limine's high-memory allocator at 128 MiB
  and boots at 512 MiB.

`MODULE_BUDGET_KIB` is therefore **2720 KiB**, the packed product module's own
size. The zero-headroom rule is unchanged: the next initramfs growth needs the
same measurement or a matching shrink.

## Phase 49: 2762 KiB budget and fat-LTO kernel after modern CSS

Modern CSS layout and paint grew the packed product module from 2720 to
2762 KiB (`stoat-browser.elf` 1000 → 1042 KiB packed). The unchanged
development kernel boot ELF was 3302 KiB, and the resulting 6064 KiB payload no
longer booted at 128 MiB: `cargo xtask bootlimit --tcg` at a 2762 KiB budget
stopped in Limine's high-memory allocator on both the padded 2761 KiB module
and the damaged-member product image (`build/bootlimit-2762.log`). This was a
memory-layout failure, not a damaged image.

The development kernel now uses the release profile's fat LTO (set in
`build_kernel`). Its boot ELF is **3069 KiB**, the product payload is **5831
KiB**, and `cargo xtask bootlimit --tcg` passes **7/7**
(`build/bootlimit-final.log`):

* the padded 2761 KiB module starts the kernel at 128 MiB;
* the damaged-member product image, carrying the real 2762 KiB module, reaches
  the desktop at 128 MiB;
* the 7599 KiB control still fails in Limine at 128 MiB and boots at 512 MiB.

`MODULE_BUDGET_KIB` is therefore **2762 KiB**, the packed product module's own
size. There is still no initramfs headroom; further browser growth needs a
measured shrink or another measured memory-layout improvement.

## Phase 50: 2765 KiB budget after CSS custom properties

CSS custom-property storage and `var()` resolution grew the packed product
module from 2762 to **2765 KiB** (`stoat-browser.elf` 1045 KiB packed). The
development boot ELF stayed at **3069 KiB**, so the payload is **5834 KiB**.
The image builder refused the default 2762 KiB budget before QEMU started; the
limit was re-measured rather than assumed.

`cargo xtask bootlimit --tcg` at a **2765 KiB** budget passes **7/7**
(`build/bootlimit-vars.log`):

* the padded 2765 KiB module starts the kernel at 128 MiB;
* the damaged-member product image, carrying the real 2765 KiB module, reaches
  the desktop at 128 MiB;
* the 7600 KiB control still fails in Limine's high-memory allocator at 128 MiB
  and boots at 512 MiB.

`MODULE_BUDGET_KIB` is therefore **2765 KiB**, the packed product module's own
size. The zero-headroom rule is unchanged: the next initramfs growth needs the
same measurement or a matching shrink.

## Phase 51: 2791 KiB budget after CSS animations

CSS keyframe animations, `:nth-child` matching and matrix-accurate transform
compositing grew the packed product module from 2765 to **2791 KiB**. The
development boot ELF stayed at
**3069 KiB**, so the payload is **5860 KiB**. The image builder refused the
2765 KiB budget before QEMU started, so the limit was re-measured rather than
assumed.

`cargo xtask bootlimit --tcg` at a **2791 KiB** budget passes **7/7**
(`build/bootlimit-anim.log`):

* the padded 2791 KiB module starts the kernel at 128 MiB;
* the damaged-member product image, carrying the real 2791 KiB module, reaches
  the desktop at 128 MiB;
* the 7600 KiB control still fails in Limine's high-memory allocator at 128 MiB
  and boots at 512 MiB.

`MODULE_BUDGET_KIB` is therefore **2791 KiB**, the packed product module's own
size. The zero-headroom rule is unchanged: the next initramfs growth needs the
same measurement or a matching shrink.

## Phase 52: ZIP archives in Files; 2856 KiB budget remains

The archive reader/writer, extraction and Archive window are linked only into
the unprivileged `stoat-files` program. The product initramfs is **2840 KiB**
(boot payload **5998 KiB**) and still fits the existing **2856 KiB**
`MODULE_BUDGET_KIB`, so this pass did not need another budget increase. The UX
image, which also carries the archive fixtures, packs to **2844 KiB**.

Extra seed files are zlib-packed when that is smaller. The `bootlimit` padding
member (`/usr/share/boot-pad.bin`) is deliberately excluded from that packing:
compressing a zero pad changed the padded image back to the product size and
made the 128 MiB control pass. With the pad kept literal,
`cargo xtask bootlimit --tcg` passes **7/7** (`build/desktop-archive-bootlimit2.log`):

* the real padded 7599 KiB control fails in Limine's high-memory allocator at
  128 MiB and boots at 512 MiB;
* the padded 2855 KiB budget image starts the kernel at 128 MiB;
* the damaged-member product image, carrying the real 2840 KiB module, reaches
  the desktop at 128 MiB and skips only the damaged member.

`MODULE_BUDGET_KIB` remains **2856 KiB**. The next initramfs growth needs the
same boot-limit measurement or a matching shrink.

## Phase 53: Files tabs and mount sidebar; the 2856 KiB budget is now exact

The tab strip, closed-tab snapshots and `/sys/mounts` sidebar are linked only
into the unprivileged `stoat-files` program. The product initramfs grew from
2840 KiB to **2856 KiB** (boot payload **6014 KiB**), exactly the existing
`MODULE_BUDGET_KIB`. The UX image, which also carries the archive fixtures, packs
to **2854 KiB**. There is no remaining headroom: the next Files/app growth needs
either a measured budget increase or a compensating shrink.

`cargo xtask bootlimit --tcg` passes **7/7**
(`build/desktop-tabs-bootlimit-final.log`): the padded 7600 KiB control still fails in
Limine's high-memory allocator at 128 MiB, the 2856 KiB budget image starts the
kernel at 128 MiB, and the damaged-member product image reaches the desktop and
names the skipped member.

## Phase 54: Image Viewer; 2754 KiB product / 2788 KiB UX after probe separation

The unprivileged `stoat-image` ELF and the shared PNG/BMP decoder add real
functionality, not a placeholder. The product and everyday-UX images now carry
only the test probes those images actually launch: the six boot self-test
programs plus the five hostile-ELF probes that `syscall-test` spawns, and for
UX also `memprobe` and `gui-bench`. The fault and adversarial images retain the
full probe set; the interaction and browser scenarios use the product set
because they do not launch those probes. This is image composition, not a
privilege change: every retained program is still an ordinary Ring 3 ELF.
The full-probe adversarial test image is **3038 KiB**; it is a test fixture, not
a product or UX image, so the 2856 KiB boot budget does not apply to it.

Measured after the change:

* product initramfs **2754 KiB**, boot payload **5912 KiB**;
* UX image **2788 KiB**, boot payload **5947 KiB**;
* `MODULE_BUDGET_KIB` remains **2856 KiB** (padded budget image **2855 KiB**).

`cargo xtask bootlimit --tcg` passes **7/7**
(`build/image-viewer-bootlimit.log`): the real padded 7599 KiB control still
fails in Limine's high-memory allocator at 128 MiB and boots at 512 MiB, the
2855 KiB budget image starts the kernel at 128 MiB, and the damaged-member
product image reaches the desktop and names the skipped member. The product
image keeps its boot self-test inputs, so `userspace: verified` still runs.

## Phase 55: StoatSheet; product 2809 KiB / UX 2844 KiB

StoatSheet is a 200x26 spreadsheet with a bounded formula evaluator, CSV
reader/writer, picker integration and a real desktop window. Its first
implementation was a separate `stoat-sheet` ELF: 316 KiB of code and 151 KiB
packed, which put the product image at 2906 KiB and required either dropping an
existing application or exceeding the **2856 KiB** boot budget. The final
implementation instead adds the Sheet mode to the already-present Notes ELF and
dispatches on the `sheet:` launch argument. The Notes ELF grew from 352 KiB to
448 KiB (packed growth **55 KiB**), no second copy of the widget/picker runtime
is stored, and StoatSheet retains its own `SHEET = 13` identity and isolated
Ring 3 process. This is one unprivileged executable serving two application
windows, not a privileged kernel screen.

Measured on the final tree:

* product initramfs **2809 KiB**, boot payload **6056 KiB**;
* UX image **2844 KiB**, boot payload **5987 KiB** at the 512 MiB UX allocation;
* `MODULE_BUDGET_KIB` remains **2856 KiB**; the product leaves **47 KiB** and
  the UX image leaves **12 KiB** of headroom.

The boot-limit gate is recorded in `docs/DESKTOP_READINESS.md`; the product keeps
its self-test programs, so `userspace: verified` still runs. No product or UX
probe was removed to make room.

## Phase 56: PDF Reader and baseline JPEG; product 2795 KiB / UX 2838 KiB

PDF Reader is another mode of the same `stoat-image` ELF, selected by the
`pdf:` launch argument. The first build with the full PDF parser, baseline JPEG
decoder and the bundled 11–40 px face candidates packed `stoat-image` to **216 KiB** and
the product initramfs to **2928 KiB**, 72 KiB over the **2856 KiB** budget. The
fix was image composition and compiler/linker size work, not dropping a product
application or a boot self-test:

* one runtime copy: PDF shares `stoat-image`, the shared UI/fonts and the JPEG
decoder; there is no second PDF ELF;
* `opt-level = "z"` and `overflow-checks = false` for the shared application
  crate in the development profile (the release profile already disables
  overflow checks);
* `--icf=all` in the common userspace link flags, folding byte-identical code
  and read-only sections that the static ELFs otherwise duplicate. Rust makes no
  promise that distinct functions have distinct addresses, so this is sound for
  these programs; it reduced the browser's packed size as well as the viewer's;
* the PDF text path keeps the bundled bitmap-face candidates (11–40 px) selected
  by the rendered font size, so zoomed text remains crisp instead of stretching
  a single bitmap.

The intermediate measurement with one text face was product **2755 KiB**; that
showed the size levers worked, after which the full face set was restored. The
final measured tree is:

* `bin/stoat-image.elf.z` **206,881 bytes** packed;
* product initramfs **2795 KiB**, boot payload **5939 KiB**;
* UX image **2838 KiB**, boot payload **5982 KiB**;
* `MODULE_BUDGET_KIB` remains **2856 KiB**; product headroom **60 KiB**, UX
  headroom **18 KiB**.

The product image still contains every application and boot self-test program;
the UX image adds only `memprobe` and `gui-bench`. `cargo xtask ux` is **371
checks, 0 failed** on the final workflow (`build/pdf-ux-final3.log`). The boot-limit
run is recorded in `docs/DESKTOP_READINESS.md`; the PDF/JPEG fixtures are
ordinary files in the read-only home seed and are packed like any other seed
file.

## Phase 57: The signed package catalogue in the Terminal

`install help`, `install NAME`, `search`, `info`, `list --available/--updates` and
`pkg verify|history|clean` resolve packages from a signed repository index and
from the packages already staged in the image. The parser, signature check,
version selection and dependency order are in `stoat-pkg::repository`; the
Terminal only reads the catalogue, so no application or runtime joined the boot
image.

The larger Terminal command table and catalogue module bring the product
initramfs to **2822 KiB** (was 2795 KiB) against `MODULE_BUDGET_KIB` **2856
KiB**: **34 KiB** of headroom. The feature adds no boot module and does not
change the 512 MiB `--package` image, which already carried the packages the
catalogue lists.

## Phase 58: Window lifecycle motion, shared identity and discoverability

The product image is **2837 KiB** against `MODULE_BUDGET_KIB` **2856 KiB**:
**19 KiB** of headroom, payload **5921 KiB**. The lifecycle and identity work
grew the app binaries, so the archive paid for it rather than spending the
remaining budget:

* the stale `Documents/status.txt` was removed (it still described Ring 3 and
  storage as unimplemented);
* directory members are no longer stored explicitly, because the kernel's tar
  unpacker creates every parent through `create_dir_all` before writing a file;
  this removes one 512-byte header per directory;
* seed files at or above 256 bytes are packed with the existing `.z` convention
  when it saves at least 64 bytes, so `Welcome.txt`, the shortcut sheet and the
  third-party notice all inflate to their original paths at boot.

`cargo xtask image` rebuilds and verifies the archive round-trip, including the
compressed seed files. The 128 MiB budget and `MODULE_BUDGET_KIB` are unchanged.

## Phase 59: optional applications reachable from a package, not the boot module

Every desktop application used to have to be in `/bin` for its launcher entry to
work. Code had a single hard-coded exception: if `/bin/stoat-code.elf` was
missing it launched the installed `stoatcode` package. That special case was the
only thing standing between the product image and a general
"application in persistent storage" model, so it is gone. `spawn_app` now
resolves any application whose `AppKind::package_id` names a package through the
ordinary installed-application registry, and reports *"<app> isn't installed.
Install the <app> package from Apps."* when neither source has it.

The architecture this buys:

* the boot image's `/bin` copy is always preferred, so nothing changes for an
  image that carries the application;
* an image may omit it and the same launcher entry, desktop icon and file
  associations keep working, running the signed installed copy in Ring 3 with no
  capabilities;
* adding an application costs persistent disk, not the RAM-loaded module that
  the 128 MiB Limine hole constrains.

Measured on the current tree (`cargo xtask app-store help --tcg --mem 512`,
`build/appstore-gate3.log`):

* shipped product image initramfs **2837 KiB**, boot ELF **3083 KiB**, payload
  **5921 KiB**;
* the same image with Help's ELF omitted: initramfs **2743 KiB**, payload
  **5827 KiB** — **94 KiB** less boot module;
* Help's signed package is **204 KiB** on the data disk (debug build).

The gate's eight checks pass on two boots of the same 128 MiB-class image and
data disk: install from the data disk, launch through the launcher path with no
`/bin` copy, attached window, relaunch after a full restart without
reinstalling, uninstall, and a clean package-named failure afterwards.
`MODULE_BUDGET_KIB` is unchanged at **2856 KiB**; the shipped composition is
unchanged too, so this pass did not spend the budget, it made the budget stop
being the price of every new application.

The remaining step is delivery on a fresh system: the installer medium, not the
boot module, must place the package set on the target's data volume. Nothing in
the launch path blocks that now.

## Phase 60: the optional set leaves the shipped image (2 December 2026)

Phase 59 generalised the launch path but kept the shipped composition intact:
Help, Calculator and About were still in `/bin`, so the boot module paid for
them. They are now packages only.

* `PRODUCT_APPS` no longer lists `stoat-help`, `stoat-calculator` or
  `stoat-about`, so no product or UX image contains their ELFs.
* Every writable volume a build creates is seeded once, on the host, before its
  first boot: `/home/.stoatos/packages/*.sapp` (outside the user's home listing)
  plus the `/home` seed content the kernel copies into a blank volume.
* The kernel's first-boot provisioning pass installs that directory through
  StoatPKG before the desktop starts, then writes
  `/home/.stoatos/desktop-provisioned`. A later boot never reinstalls, so an
  uninstall sticks; a fresh volume provisions again.
* The desktop packages are signed by a publisher deliberately distinct from the
  validation publisher, so an image that trusts only the validation key (the
  Security edition and the package fixtures) does not accept them.
  `STOATOS_PACKAGE_KEY=<publisher.key>` replaces it for a release build.

Measured with `cargo xtask image` (debug, same tree):

| | Phase 59 | Now |
| --- | --- | --- |
| initramfs | 2837 KiB | **2544 KiB** (293 KiB less) |
| boot ELF | 3083 KiB | 3186 KiB (103 KiB more, the provisioning pass) |
| boot payload | 5921 KiB | **5730 KiB** (191 KiB less) |
| packages on the volume | — | 638 KiB total: Help 204, Calculator 204, About 228 |

`MODULE_BUDGET_KIB` remains **2856 KiB** and the 128 MiB boot-limit gate still
passes, so the budget is not what grew.

`cargo xtask app-store` (32 checks) proves the path on a fresh 128 MiB volume
that is never rebuilt: provisioning logs the three installs, Help and Calculator
open with no `/bin` copy and through the ordinary registry, both open again
after a full restart, Help updates 1.0.0 → 1.0.1 from a downloaded package,
uninstalls, and stays uninstalled after a third boot while Calculator still
opens.

## Phase 64: Browser leaves the boot image (3 December 2026)

The largest remaining optional executable was Browser. Its packed initramfs
member was **1,111,871 bytes** (`bin/stoat-browser.elf.z`), keeping the product
initramfs at **2,565 KiB** even after Code and the Help/Calculator/About set were
already disk-backed.

Browser is now a signed Desktop Publisher package in `desktoppkgs::APPS`, just
like the other optional applications. `PRODUCT_APPS` no longer lists it;
`AppKind::Browser::package_id()` makes the existing launcher/icon path resolve
the installed package, and Browser's capability table was already empty. A
fresh writable volume seeds `stoat-browser-1.0.0.sapp`, and the existing
first-boot StoatPKG pass installs it before the desktop starts. The same
provisioning marker prevents later reinstalls, so an uninstall remains removed.

Measured with `cargo xtask image --tcg` on the same tree:

| | Before | After |
| --- | --- | --- |
| product initramfs | 2,565 KiB | **1,478 KiB** |
| initramfs bytes | 2,627,584 | 1,513,984 |
| boot payload | 5,764 KiB | **4,677 KiB** |
| Browser package on disk | — | 2,536 KiB |

`MODULE_BUDGET_KIB` remains **2856 KiB** and the 128 MiB boot-limit gate is
**8/8**, now including a boot of the shipped 1,478 KiB image to the desktop at
128 MiB. The gate's deliberate budget image is padded to exactly 2,856 KiB to
probe the Limine boundary; it is a test fixture, not the shipped image. The
shipped product image is 1,478 KiB.

`cargo xtask app-store --tcg --mem 512` now reports **46 checks, 0 failed** on
three boots of one unchanged 128 MiB data volume: the initramfs contains no
optional executable, first boot installs Browser (and the three existing
packages), and Browser opens with no `/bin` copy on boots 1, 2 and 3. Help still
updates and uninstalls while Browser remains installed. Raw sizes, serials and
screenshots are in `docs/evidence/phase64-browser-package/`.

## Phase 65: upgrading volumes that predate the Browser package (3 December 2026)

Phase 64 moved Browser out of the initramfs, but only *new* data volumes were
seeded with `stoat-browser-1.0.0.sapp`. A volume created by the previous
composition has the desktop provisioning marker and the other three optional
packages, so the first-boot pass correctly does nothing there; its launcher
still had a Browser entry with no package to launch. This phase closes that
upgrade hole without putting Browser back in the initramfs.

The product image now carries the signed Browser package as a **separate,
compressed Limine module on the EFI system partition**:
`/boot/stoat-browser.sapp.z` (1,086 KiB compressed from the 2,536 KiB
`.sapp`). It is not an initramfs member and is not built into the kernel.
Limine loads it from disk beside `initramfs.tar`; the kernel checks the
inflate bound, writes the package to
`/home/.stoatos/packages/stoat-browser-1.0.0.sapp` on persistent `/home`
before bootloader memory is reclaimed, and drops the decompressed buffer.
`provision::browser_upgrade` then parses the package, verifies its publisher
against `/etc/trusted-publishers`, installs it through the ordinary StoatPKG
path, and records `/home/.stoatos/browser-provisioned` only after success.
The marker is independent of `desktop-provisioned`; a failed or interrupted
install leaves it absent and retries next boot, while a successful install or
an already-installed Browser writes it so replay installs nothing and a user
removal is not undone.

Measured by the product-image build inside `cargo xtask upgrade-proof` on the same tree:

| | Phase 64 | Phase 65 |
| --- | ---: | ---: |
| Product initramfs | 1,478 KiB | **1,478 KiB (unchanged)** |
| Product initramfs tar bytes | 1,513,984 | **1,513,984 (unchanged)** |
| Browser in initramfs | absent | **absent** |
| Browser `.sapp` on disk | 2,536 KiB | **2,536 KiB** |
| Browser release module on ESP | — | **1,086 KiB compressed** |
| Kernel boot ELF | 3,199 KiB | 3,207 KiB (upgrade pass and module plumbing) |
| Product boot payload | 4,677 KiB | **5,771 KiB** (kernel + initramfs + module) |
| `MODULE_BUDGET_KIB` | 2,856 KiB | **2,856 KiB, unchanged** |
| Product image | 66 MiB | **66 MiB** |

The boot-limit gate still passes **8/8** at 128 MiB. Its shipped-product boot
now includes the package module and reaches `desktop ready`; the deliberate
over-budget image still fails in Limine with `High memory allocator: Out of
memory`, the 2,856 KiB budget image still boots, and the damaged-member image
still skips the damaged member and reaches the desktop. The payload remains
3,445 KiB below the 9,216 KiB limit.

`cargo xtask upgrade-proof` creates a 128 MiB fixture with the older package
set (Help, Calculator, About; no Browser), Code 1.0.0 already installed, a user
document and desktop settings, then boots the same product image twice at
128 MiB. Before this phase the gate (with
`STOAT_UPGRADE_EXPECT_MISSING=1`) recorded the launcher's
`Browser isn't installed` fallback and no Browser install (**16 checks, 0
failed** as a reproduction of the hole). After this phase the ordinary run
records the staged module, `provision: installed stoat-browser 1.0.0`, a real
Browser window, the application-centre listing, unchanged document/settings
and Code, a second boot with no install, and a byte-identical boot image
(**25 checks, 0 failed**). Raw serials and results are in
`docs/evidence/phase65-browser-upgrade/`.

## Phase 66: package-owned associations without boot-image growth (3 December 2026)

ABI 1.22 adds `LAUNCH_PACKAGE` so Files can start a signed third-party package
by id when that package owns a file association. The package id is not added to
the kernel's `AppKind` table and the package executable is not added to the
initramfs; the only new boot-image bytes are the small kernel call and request
path. The end-to-end proof installs a signed `.probe` package onto a disposable
persistent volume, opens its file through Files, reboots, opens it again, then
removes it and checks the Notes fallback. The kernel and initramfs hashes do not
change across either boot.

| | Phase 65 | Phase 66 |
| --- | ---: | ---: |
| Product initramfs | 1,478 KiB | **1,478 KiB reported; 1,479 KiB packed (1,515,008 bytes)** |
| Product initramfs tar bytes | 1,513,984 | **1,515,008** |
| Kernel boot ELF | 3,207 KiB | **3,207 KiB** |
| Browser release module on ESP | 1,086 KiB | **1,086 KiB** |
| Product boot payload | 5,771 KiB | **5,772 KiB** |
| 2,856 KiB budget-image payload | 7,149 KiB | **7,149 KiB** |
| `MODULE_BUDGET_KIB` | 2,856 KiB | **2,856 KiB, unchanged** |
| Product image | 66 MiB | **66 MiB** |
| Kernel boot ELF SHA-256 | | **`c939a3b2d4397a27a8dc3fde7072780f9be31e9c7d43ff88b3012094ce696237`** |
| Product initramfs SHA-256 | | **`582f32cf3b0f4d8d9db03a7e56f8225f3c8b9ee263ebf72e51f478da71cd7a0d`** |

The first build with the new call was **one 4 KiB page too large** for the
Limine low-memory layout: the 2,856 KiB budget image's 7,153 KiB payload failed
with `High memory allocator: Out of memory`, while the 1,478 KiB product still
booted. The limit was not raised. The serial pending queue was reduced from 32
KiB to 28 KiB; boot writes about 26 KiB, and a full queue already has a bounded
direct-write fallback rather than dropping output. The recovered page restores
the budget image to 7,149 KiB and it boots at 128 MiB.

`cargo xtask bootlimit --tcg` reports **8 checks, 0 failed**: the product image,
the 2,856 KiB budget image and the damaged-member image reach the desktop at
128 MiB, the 7,600 KiB image still fails in Limine, and the same image boots at
512 MiB to show the failure is a memory-layout limit. The shipped product
payload remains 3,444 KiB below the 9,216 KiB payload limit and the module
budget remains 2,856 KiB. Raw output is in
`docs/evidence/phase66-package-launch/bootlimit/`.

## Phase 67: Terminal paint cache, boot budget unchanged (3 December 2026)

Phase 67 changes only the kernel Terminal's paint bookkeeping: cached wrapped
rows and reusable row-reference scratch buffers. It adds no application, font,
asset or package to the boot image and does not change the low-memory
configuration.

| | Phase 66 | Phase 67 |
| --- | ---: | ---: |
| Product initramfs (builder report) | 1,478 KiB | **1,480 KiB** |
| Kernel boot ELF | 3,207 KiB | **3,207 KiB** |
| Browser release module on ESP | 1,086 KiB | **1,086 KiB** |
| Product boot payload | 5,772 KiB | **5,773 KiB** |
| 2,856 KiB budget image | 7,149 KiB payload, boots at 128 MiB | **unchanged; boots at 128 MiB** |
| `MODULE_BUDGET_KIB` | 2,856 KiB | **2,856 KiB, unchanged** |
| Product image | 66 MiB | **66 MiB** |

`cargo xtask bootlimit --tcg` reports **8 checks, 0 failed** on the final tree:
the shipped 1,480 KiB product reaches the desktop at 128 MiB, the 2,855 KiB
budget image boots, the 7,599 KiB image still fails in Limine at 128 MiB and
boots at 512 MiB, and the damaged-member image boots while naming and skipping
the damaged member. The product payload remains 3,443 KiB below the 9,216 KiB
limit. Raw output is in
`docs/evidence/phase67-desktop-performance/gate-bootlimit.log` and
`bootlimit-results.txt`.

## Phase 68: optional applications no longer in the product boot payload (3 December 2026)

The last optional application byte in the ordinary boot payload was the
**1,086 KiB** compressed Browser Limine module. Fresh volumes already carry
Browser as a signed package and install it through StoatPKG; the module existed
only to migrate a volume created before Phase 64. The product image now omits
it. The old-volume migration path remains as an explicit
`cargo xtask image --upgrade-media` artifact, and `cargo xtask upgrade-proof`
still builds and verifies that media.

| | Phase 67 | Phase 68 |
| --- | ---: | ---: |
| Kernel boot ELF | 3,207 KiB | **3,207 KiB (3,284,341 bytes)** |
| Product initramfs | 1,480 KiB | **1,480 KiB (1,515,520 bytes)** |
| Browser release module in the product image | 1,086 KiB | **0 KiB** |
| Product boot payload | 5,773 KiB | **4,687 KiB** |
| 2,856 KiB budget image | 7,149 KiB payload, boots at 128 MiB | **6,062 KiB payload; boots at 128 MiB** |
| `MODULE_BUDGET_KIB` | 2,856 KiB | **2,856 KiB, unchanged** |
| Product image | 66 MiB | **66 MiB** |
| Boot ELF SHA-256 | | **`f181584d4ab4a810a7c4ba5ae0b3bc5be35ba99000ce4c654b26c1c80e0adccc`** |
| Initramfs SHA-256 | | **`c5825ab6c614301f84e00b7051020ee89b41ad2ca07c0859d7ac4f3fc61a3806`** |

The initramfs still contains no Browser, Help, Calculator, About or Code ELF
and no `.sapp` archive. Its measured remaining groups are the core desktop
ELFs (1,304,934 packed bytes), Terminal's C commands (147,129), the boot
self-test probes (26,510), home seed documents (1,061) and the third-party
notice (530). Those are the desktop/shell and startup-test contract, not
optional launcher applications; the measured member list is in
`docs/evidence/phase68-decoupling/initramfs-members.txt`.

The ordinary product build reports **4,687 KiB** payload. The legacy media
still reports **1,086 KiB module / 5,773 KiB payload**, but it is not the
product image and no ordinary gate loads it. `cargo xtask bootlimit --tcg`
reports **8 checks, 0 failed** on the final tree: the shipped 1,480 KiB
product reaches the desktop at 128 MiB, the 2,855 KiB budget image boots, the
7,599 KiB image still fails in Limine at 128 MiB and boots at 512 MiB, and the
damaged-member image boots while naming and skipping the damaged member.

`cargo xtask pkgflow --tcg --mem 128` reports **102 checks, 0 failed** with a
128 MiB persistent volume: Code installs at runtime, launches from the
launcher, appears in the Apps window, opens through its `.c` association,
updates, uninstalls, reinstalls and survives a reboot. The recorded boot ELF
and initramfs hashes are identical before and after the cycle. Raw evidence is
in `docs/evidence/phase68-decoupling/`.

## Current product image (12 December 2026)

The size policy and the budget did not change during the desktop overhaul; the
image grew slightly.

| | Value |
| --- | ---: |
| Product initramfs | **1,548 KiB** (1,585,152 bytes) |
| Kernel boot ELF | **3,063 KiB** (3,137,400 bytes) |
| Boot payload | **4,611 KiB** |
| `MODULE_BUDGET_KIB` | **2,856 KiB, unchanged** |
| Initramfs headroom | **1,308 KiB** |
| Product image | **66 MiB** |

`cargo xtask image` prints these values and proves every packed member still
inflates to its original path and bytes. The last recorded `bootlimit` run was
on the 1,480 KiB image (8 checks, 0 failed); it has not been re-run on this
tree. The budget and the Limine behaviour behind it are unchanged, and the
current image is 1,308 KiB below the budget, so no limit was raised to fit the
overhaul.
