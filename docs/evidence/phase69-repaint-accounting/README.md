# Phase 69: settled-chrome repaint accounting

Date: 3 December 2026. Base commit: `40e1edd6`. All work is local; nothing was
pushed.

## What failed

`cargo xtask ux` exercises a settled desktop and requires the shell to make no
allocations between the `20` and `40` settled-repaint checkpoints (`backdrop +
chrome` from the existing paint audit). On `40e1edd6` the check failed:

```
[FAIL] shell chrome and backdrop settle without allocating - 20 settled repaints=Some(0), 40 settled repaints=Some(20)
365 checks, 1 failed
```

Log: `phase69-ux-preempt-fail.log`. The audit window and thresholds were not
changed, skipped or pre-warmed, and no existing counter was removed.

## Root cause

The audit compared the global heap allocation counter before and after each
paint. That counter is system-wide: when the desktop task was preempted in the
middle of a paint, allocations completed by another task (a Terminal repaint, a
newly launched application, kernel work on its behalf) were charged to the
desktop's backdrop or chrome. The failure was therefore cross-task attribution,
not a shell allocation.

An archived diagnostic from an earlier development tree shows the same global
counter continuing to grow over a longer window (40 repaints: 156 allocations;
60: 156; 80: 158) while the extra charges sat in `windows`/`chrome`, i.e. the
counter kept accumulating other tasks' work. It is kept as
`long-window-80-prefix-3c46a82a.log` and is labelled by its boot line (git
`3c46a82aa3`); it is context, not the base-commit proof.

## The fix

**Task-scoped shell accounting** (`kernel/src/process.rs`,
`kernel/src/memory/heap.rs`, `kernel/src/desktop/mod.rs`):

- A per-CPU `DESKTOP_ACTIVE: [AtomicBool; MAX_CPUS]` is updated on every
  scheduler switch and initialized before scheduling starts. It marks the task
  that runs the desktop paint (task 0 on CPU 0).
- The allocator keeps a separate `desktop_allocations` counter, incremented only
  when `SHELL_AUDIT_ENABLED` is open and `desktop_task_active()` is true. The
  flag is false at rest, so ordinary allocations pay one relaxed load.
- `paint_region` opens the audit around the paint and the per-region breakdown
  reads the task-scoped counter. The global counter is still maintained, and
  the settled log now prints `foreign=` (global minus desktop) so allocations
  from other tasks stay visible rather than being hidden. The gate still reads
  `backdrop + chrome` at the unchanged `20`/`40` checkpoints.

**Allocation-free toast paint** (`kernel/src/desktop/toast.rs`):

- `Toasts` owns one reusable scratch `String` (256-byte capacity). Each paint
  copies the title/message into it and shortens it in place with `fit_in_place`;
  the previous `clone`, `format!("  ×{}", repeats)` and per-string
  `Fonts::ellipsize` allocations are gone. `paint` now takes `&mut self`.
- This removes the only genuine steady-state shell allocation found by the
  audit. An earlier probe with a window open showed only that window's one-time
  allocation, never a backdrop/chrome allocation.

## Long-window proof

| Tree / run | 20 | 40 | 60 | 80 | Source |
| --- | ---: | ---: | ---: | ---: | --- |
| Base `40e1edd6`, gate | 0 | **20** | — | — | `phase69-ux-preempt-fail.log` |
| Final tree, idle probe | 0 | 0 | 0 | 0 | `long-window-80-final.log` |
| Final tree, gate runs 5-7 | 0 | 0 | — | — | `phase69-ux-5.log` ... `phase69-ux-7.log` |

The idle probe booted the final product image headless (`cargo xtask run --tcg
--headless --mem 512 --existing-image build/stoatos-debug.img`) and let the
desktop settle. Its exact lines (boot line git `40e1edd63f dirty`, guest time
13/21/41/61/81 s) are:

```
regions=12 allocations=0 foreign=0 backdrop=0 windows=0 chrome=0 taskbar=0 overlays=0
regions=20 allocations=0 foreign=0 backdrop=0 windows=0 chrome=0 taskbar=0 overlays=0
regions=40 allocations=0 foreign=0 backdrop=0 windows=0 chrome=0 taskbar=0 overlays=0
regions=60 allocations=0 foreign=0 backdrop=0 windows=0 chrome=0 taskbar=0 overlays=0
regions=80 allocations=0 foreign=0 backdrop=0 windows=0 chrome=0 taskbar=0 overlays=0
```

Every category is zero, not only backdrop/chrome. An earlier probe on an
intermediate tree with a window open (`long-window-80-postfix.log`) showed the
same zero backdrop/chrome at 20/40/60/80 and one one-time `windows` allocation
when the window opened, plus `foreign=130..142` from other tasks that the old
audit would have charged to the shell.

`cargo xtask ux --tcg --mem 512` then passed three consecutive full runs on the
final tree, each **389 checks, 0 failed** with `20 settled=Some(0), 40
settled=Some(0)`: `phase69-ux-5.log` through `phase69-ux-7.log`. Earlier
revisions of the fix also passed in `phase69-ux-2.log` ... `phase69-ux-4.log`,
but those predate the last toast/process edits and are kept only as context.
`phase69-ux-1.log` is preserved as an earlier 365-check run with five C11-C13
drag timeouts; its settled check passed, and the drag timeouts disappeared on
the later runs.

## Benchmarks (128 MiB, TCG, 1280x800)

Command: `cargo xtask bench --tcg --mem 128` (debug build, 128 MiB data disk).
Before: `phase69-bench-before.log`, measured on a stashed tree at the same base
commit. After: `phase69-bench-after-final.log`; extracted values in
`phase69-after-128-final.txt`. Sampled frames are frames with no context switch
during paint; all-frame figures include preemption.

| Metric (sampled) | Before | After | Change |
| --- | ---: | ---: | ---: |
| idle frame mean | 944.1 us | 466.2 us | -50.6% |
| idle p95 | 4462 us | 3777 us | -15.4% |
| idle allocations/frame | 0.0 | 0.0 | 0 |
| idle CPU busy | 3.6% | 3.6% | 0 |
| drag frame mean | 19.3 us | 16.8 us | -12.9% |
| drag p95 | 174 us | 151 us | -13.2% |
| scroll frame mean | 829.0 us | 785.5 us | -5.2% |
| scroll p95 | 4208 us | 3862 us | -8.2% |
| launch window mean | 1043.5 us | 1469.8 us | +40.8% |
| launch window p95 | 4080 us | 4061 us | -0.5% |
| launch latency p50 | 38.6 ms | 50.6 ms | +31.1% |
| launch latency p95 | 77.1 ms | 68.4 ms | -11.3% |
| launcher startup | 11.3 ms | 20.0 ms | +77.0% |

All-frame means tell a different, noisier story: idle 1444.6 -> 1475.5 us
(+2.1%), drag 49.7 -> 58.2 ms (+17.1%), scroll 12.9 -> 11.8 ms (-8.1%),
launch window 28.0 -> 29.4 ms (+5.0%). TCG host scheduling dominates these
figures; the idle sampled mean improved by about half in this pair, but the
launch window and launcher startup regressed while launch p95 improved. We do
not claim a launch-speed improvement from this run.

The allocation improvement proven here is the settled audit result above, not
the benchmark allocation column: the measured phases show no toasts, and idle
allocations/frame was already 0.0 before and after. No hardware acceleration is
claimed; all runs are TCG with the software compositor.

## Boot and package flow

The fix is kernel-only; the boot payload is unchanged apart from the code:

| Artifact | Value |
| --- | ---: |
| Boot ELF | 3,284,445 bytes (3,207 KiB) |
| Boot ELF SHA-256 | `6fda802644a62e4c4a4767e7149a590b77bd3374819d87ef29f382885dc605fd` |
| Initramfs | 1,515,520 bytes (1,480 KiB) |
| Initramfs SHA-256 | `c5825ab6c614301f84e00b7051020ee89b41ad2ca07c0859d7ac4f3fc61a3806` |
| `MODULE_BUDGET_KIB` | 2,856 KiB, unchanged |
| Product boot payload | 4,687 KiB |
| 2,856 KiB budget image payload | 6,062 KiB |
| 128 MiB boot of the budget image | PASS |

`cargo xtask pkgflow --tcg --mem 128` reports **102 checks, 0 failed** and
confirms the boot ELF and initramfs are byte-identical from install through
removal (`pkgflow.log`; `artifacts.txt` records the hashes after the final
build). No boot-size limit was raised and no functionality was removed.

## Gates on the final tree

| Gate | Result | Evidence |
| --- | --- | --- |
| Build | exit 0 | `build.log` |
| UX | **389 checks, 0 failed** in each of three consecutive final-tree runs; `20=0`, `40=0` | `phase69-ux-5.log` ... `phase69-ux-7.log` |
| Boot limit | **8 checks, 0 failed** at 128 MiB; budget 2,856 KiB | `bootlimit.log` |
| Package flow | **102 checks, 0 failed**; install/launch/app-centre/association/update/remove/reboot; identical hashes | `pkgflow.log` |
| App store | **46 checks, 0 failed** over three boots | `app-store.log` |
| Apps | **68 checks, 0 failed** over two boots | `apps.log` |
| Visual | **5 checks, 0 failed**, real 1280x800 composition | `visual.log` |
| Host | **804 passed, 0 failed across 29 suites** | `host.log` |
| Adversarial | **PASS**: host fuzz 99,969 cases, guest checks=30 failures=0 | `adversarial.log` |
| Browser | **BLOCKED, external environment** | missing SpiderMonkey shell `build/ext/gecko-build/dist/bin/js` |

All QEMU runs were sequential. Host builds used `CARGO_BUILD_JOBS=4`; no memory
or parallelism limit was raised. The only non-kernel source change in the
commit is `tools/hostfuzz/Cargo.lock`, refreshed by the adversarial gate to the
current workspace versions (`0.4.0` -> `3.1.0`).

## Limits

- Benchmarks are TCG only; no hardware GPU path is involved and none is
  claimed.
- The launch-window sample regressed in the after run; it is reported as
  measured rather than explained away.
- The browser gate remains blocked on an external SpiderMonkey build and was
  not weakened or skipped.
