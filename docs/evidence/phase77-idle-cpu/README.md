# Phase 77: idle-CPU attribution and removal of idle work

This pass measured the reported 3.6-3.9% idle CPU against the existing harness,
separated host-emulation stalls from guest work, removed the guest work that was
real, and reran every gate on the final tree.

## Result

Idle CPU on the final tree, measured with the existing harness at 1280x800 and
128 MiB over its fixed six-second post-settle window:

| Run | Tree | Idle CPU |
| --- | --- | --- |
| 1 | pre-fix HEAD + bench counters | 1.3% |
| 2 | pre-fix HEAD + bench counters | 1.0% |
| 1 | final tree | **0.9%** |
| 2 | final tree | **0.9%** |
| 3 | final tree | **1.1%** |

Pre-fix mean 1.15% (range 1.0-1.3). Final mean 0.97% (range 0.9-1.1), against
the 0.8-0.9% Phase 74 baseline. Every run used
`CARGO_BUILD_JOBS=4 cargo xtask bench --tcg --mem 128`, the same QEMU settings,
the product app composition plus only the `bench` counter feature, and the
harness's own six-second window that starts after a full sample interval has
been burned to exclude one-time warm-up.

## The 3.6-3.9% number was not reproducible guest work

`BUSY_US` is wall-clock TSC between the start of a desktop-loop pass and the
point where the shell halts. If the host deschedules the QEMU vCPU thread during
that pass, the guest TSC still advances and the time is charged to the guest.
Phase 74's own evidence contains the control: three runs of the byte-identical
tree and benchmark binary, with identical guest output (`frames=3`,
`damage_px=3515` in every idle second), produced:

| Phase 74 run | Idle frames/s | Idle damage | `busy_us` per idle second | Idle CPU |
| --- | --- | --- | --- | --- |
| 1 | 3 | 3515 px | 33,433-37,733 | 3.3-3.8% |
| 2 | 3 | 3515 px | 8,471-11,405 | 0.8-1.1% |
| 3 | 2-3 | 3515 px | 8,922-13,939 | 0.9-1.4% |

The guest workload is identical in those runs, so the fourfold difference is
host scheduling, not guest code. Phase 75's three runs all landed at 3.6-3.9%
because they ran under the same host contention, and the pre-fix HEAD measured
1.0-1.3% in fresh runs. The 3.6-3.9% figure cannot be attributed to a code path
on that evidence.

There is nevertheless real idle work, and it was measurable directly. The
bench-only counters added in this pass attribute each pass before the halt:

| Counter | Pre-fix (µs per idle second) | Final (mean of 3 runs) |
| --- | --- | --- |
| loop passes | 64/s | 64/s |
| `log::drain` | 620-870 | 719 |
| `xhci::poll` | 90-260 | 97 |
| housekeeping (incl. network) | 2,283-3,304 | 1,454 |
| network poll alone | 1,345-2,015 | 455 |
| `desktop.update` | 2,856-3,458 | 3,175 |
| `wm.update` inside it | 1,825-2,128 | 2,003 |
| total before halt | 9,345-14,588 | 9,812 |

The idle loop runs at ~64 passes per second, not 1000: the remote Terminal's
16 ms tick determines the pass cadence. At that cadence the network stack was
walked on every pass even though no application socket existed, and the window
manager collected its due-tick list into a fresh `Vec` every 16 ms.

## What changed

- `kernel/src/net/mod.rs`: `Network::tick` now returns before walking the
  interface when no application socket exists. DHCP and link state are serviced
  on a one-second timer in that state; the first user socket restores per-pass
  polling, so socket latency is unchanged. This removes the 1.3-2.0 ms/s
  interface walk from an idle desktop.
- `kernel/src/wm/mod.rs`: the due-tick list is a reused `due_scratch` vector
  instead of a `collect()` allocation every pass. Idle allocation rate remains
  zero per frame, and the 16 ms tick no longer allocates at all.
- `kernel/src/bench.rs`, `kernel/src/main.rs`, `kernel/src/process.rs`,
  `kernel/src/desktop/mod.rs`: bench-only pass, log, xHCI, housekeeping,
  network, desktop and window-manager counters. They are compiled out of the
  product (`#[cfg(feature = "bench")]`) and add no product boot bytes.

The desktop loop, timer rate, event-driven wakeups, dirty-region renderer,
motion vocabulary, reduced-motion behavior and visual identity are unchanged.

## Measurement detail

Final-run per-section means over six idle seconds:

| Run | Passes/s | busy µs/s | log | xHCI | house | net | update | wm | idle frames | frame mean | allocs/frame |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | 64.0 | 9,403 | 687 | 108 | 1,320 | 391 | 3,023 | 1,844 | 17 | 212.0 µs | 0.0 |
| 2 | 64.0 | 9,112 | 649 | 78 | 1,309 | 408 | 2,801 | 1,799 | 17 | 210.4 µs | 0.0 |
| 3 | 64.2 | 10,920 | 820 | 106 | 1,733 | 565 | 3,701 | 2,366 | 17 | 250.8 µs | 0.0 |

Launch numbers did not regress: p50 10.5 ms and p95 11.8 ms on the final tree,
versus p50 11.5 / p95 13.5 ms on the pre-fix tree in the same harness. The
all-frame launch mean was 28.4 ms (pre-fix run: 37.6 ms) and full-screen launch
frames remained 0. The 128 MiB low-memory configuration boots throughout.

Raw numbers: `before-run1-bench.log`, `before-run2-bench.log`,
`after/run{1,2,3}-bench.log`, `after/run{1,2,3}-guest.log`,
`after/run{1,2,3}-result.txt`.

## Final-tree gates

| Gate | Result |
| --- | --- |
| build | PASS |
| host | **804/0 across 29 suites** |
| UX | **389/0** |
| apps | **68/0** |
| visual | **5/0** |
| screenshots | **22/0** |
| adversarial | **PASS** (host fuzz, guest sandbox and stress) |
| package flow | **102/0** |
| app-store | **46/0** |
| boot limit | **8/0** at 128 MiB |
| browser | **BLOCKED**, pre-existing: `build/ext/gecko-build/dist/bin/js` missing; reproduced on the parent commit |

The browser gate builds the image, then stops before boot with
`cannot read the SpiderMonkey shell ... (os error 3)`. The artifact is an
external build product, absent from the tree before this change as well; no
product or harness code in this pass touches it. Raw logs and exit codes:
`run-gates.sh`, `gates-status.txt`, `*.log`.

Boot budget is unchanged: boot ELF **3,226,376 bytes**, initramfs **1,515,520
bytes (1,480 KiB, SHA-256 `5ed85af9...`)** against the 2,856 KiB limit, payload
**4,630 KiB**. Package flow confirms the boot ELF and initramfs stay
byte-identical through install, update, removal and reboot. The browser gate's
isolated test image adds the test CA to the initramfs and is 1,481 KiB; it is a
test composition, is still within the same limit, and never boots while the
external shell is absent.

## Closeout verification

`git status` is clean on `main`; HEAD is the single idle-CPU fix commit and its
parent is `035e94af`. No push or remote ref was created. The product kernel
built from this tree contains no bench counter strings (`wm_update_us`,
`loops={loops}`), confirming the instrumentation is compiled out without the
`bench` feature. The commit's source diff is limited to the network idle
short-circuit, the window-manager due-tick scratch, and bench-gated timing
calls in `main.rs`, `process.rs` and `desktop/mod.rs`.

The browser failure was reproduced on both trees in separate checkouts. Both
runs built the browser image and seeded the data disk, then exited 1 at
`scenario06::install_js_helper` with the same repository-relative missing path,
`build/ext/gecko-build/dist/bin/js`; neither log contains
`booting StoatOS in QEMU`. The parent used a throwaway worktree at `035e94af`
under the ignored build directory, with the pinned Limine binary copied in so
it reached the same image-build stage. Full output and the path comparison:
`browser-head-closeout.log`, `browser-parent-closeout.log`,
`closeout-browser.txt`.

A fresh `CARGO_BUILD_JOBS=4 cargo xtask image` on the committed tree exits 0
and builds `build/stoatos-debug.img`. Extracting that image's EFI partition
shows `/boot/stoatos.elf` at **3,226,376 bytes** and `/boot/initramfs.tar` at
**1,515,520 bytes (SHA-256 `5ed85af9...`)**, exactly the recorded sizes; the
build's `build/initramfs.tar` is byte-identical. The limit is unchanged at
`MODULE_BUDGET_KIB = 2856` in both `xtask/src/main.rs` and
`xtask/src/pkgflow.rs`, the same as the parent commit; 1,480 KiB leaves 1,376
KiB of headroom. Sizes and hashes: `closeout-boot-budget.txt`; build output:
`image-closeout.log`.

## Limits

- The idle-CPU metric is wall-clock and therefore still includes any host
  descheduling that happens while a pass is runnable. The 0.9-1.1% final
  readings include that component; the identical-workload Phase 74 comparison
  is the measurement that separates it from guest work.
- The section counters cover the pre-halt shell path; they do not itemise PIT
  interrupt-handler time, which both trees pay at the same 1 kHz rate.
- Browser could not be exercised because its external shell is not present on
  this host.
