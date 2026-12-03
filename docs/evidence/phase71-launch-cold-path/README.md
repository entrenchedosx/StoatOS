# Phase 71: launch cold path and reusable window surfaces

This phase started from `f2e8ed08`, whose final standalone benchmark missed the
recorded launch targets: p50 38.8 ms against 38.6 ms and p95 88.5 ms against
68.4 ms. The first cached spawn in a run cost about 65 ms while later launches
cost 20-30 ms, so p95 was dominated by the cold launch. The goal here was to
remove that cost in the implementation without changing the target, the
measurement protocol or the work the system performs.

## What the cold launch actually paid for

Three separate costs were found in the real 128 MiB TCG guest:

1. **A builtin Terminal command scanned installed packages first.** `exec:
   open calculator` is handled by the Terminal process, but `external_plan`
   established whether it was external by enumerating installed packages and
   searching PATH. On the first Terminal command after boot this cost about
   55 ms before the launch syscall; later commands were faster only because the
   filesystem/package metadata was then warm. An unpiped builtin now returns
   from `external_plan` before any PATH or package lookup.
2. **The new process waited for a compositor turn.** The launch syscall
   spawned the child and returned, leaving it behind the desktop's current
   paint and the normal round-robin turn. The spawning syscall now hands the
   CPU to the new leader at its boundary (`s.prefer` + reschedule). A
   successful `Window::create` likewise hands the desktop the CPU so it can
   attach and present the validated window in the launch path instead of a
   later compositor frame.
3. **Every window allocated and cleared new pixel surfaces.** The compositor
   frame surface and the client surface were both freshly allocated and
   zero-filled on every launch. A bounded 6 MiB / 8-entry zeroed surface pool
   now recycles exact-size client and frame surfaces at window close and resize.
   The clear moves to the close path, where no user-visible startup waits for
   it; the next same-size window takes the surface without clearing it again.
   Reuse is restricted to exact dimensions and the pool is held in kernel heap
   memory, so the boot image and boot-time allocation do not grow.

The package image itself was already cached: the launch log says
`executable=cached` for the first launch. No package or filesystem read was
removed to make the number look better.

## Measurement protocol

Exactly the documented standalone run, on the final code:

```
CARGO_BUILD_JOBS=4 cargo xtask bench --tcg --mem 128
```

TCG, 1280x800, 128 MiB, six-second idle, scripted drag/scroll and three real
launcher/Terminal Calculator launches. The sampled figures exclude frames
preempted by the host, as before. Every run on this tree is recorded below and
in the raw logs beside this README; no run is omitted or replaced.

| Run | Launch p50 | Launch p95 | First launch | Later launches |
| --- | ---: | ---: | ---: | ---: |
| `bench-run1.log` | **37.3 ms** | **43.0 ms** | 43.0 ms | 37.3 ms and above |
| `bench-run2.log` | **17.2 ms** | **46.5 ms** | 46.5 ms | 16.8, 17.2 ms |
| `bench-run3.log` | **28.6 ms** | **43.7 ms** | 43.7 ms | 12.3, 28.6 ms |

All three consecutive exact-tree runs hold both targets (p50 <= 38.6 ms, p95
<= 68.4 ms). The first launch is still slower than the best steady launch:
43.0-46.5 ms against 12.3-37.3 ms. It is no longer the 65 ms blocking outlier,
and it is inside the p95 target, but it is not claimed to be identical to a
warm launch. The remaining difference is first-touch page work in the loader's
fresh address space (the image bytes themselves are cached); the adversarial
gate measures the same effect directly: `page_fault_cost first_touch_us=66101
second_pass_us=22287 bytes=8388608`. The pool cannot help the first launch
because no window has been closed yet. This is recorded as a limit rather than
hidden by a quiet-host run.

### Runs on the committed tree (`8ee04ed0`)

The three runs above were taken before the evidence commit. After committing
the implementation, five more standalone runs were taken on the committed
tree; every one is recorded, including the failure:

| Run | Launch p50 | Launch p95 | Per-launch | Result |
| --- | ---: | ---: | --- | --- |
| `committed-run4.log` | 12.2 ms | 23.0 ms | 23.0, 12.2, 11.9 | pass (drag/scroll host-contended) |
| `committed-run5.log` | **42.0 ms** | 46.2 ms | 46.2, 42.0, 35.0 | **p50 miss** |
| `committed-run6.log` | 36.1 ms | 42.6 ms | 42.6, 36.1, 25.3 | pass |
| `committed-run7.log` | 31.3 ms | 32.9 ms | 28.5, 32.9, 31.3 | pass |
| `committed-run8.log` | 30.8 ms | 50.0 ms | 50.0, 30.8, 30.4 | pass |

Runs 6, 7 and 8 are three consecutive passes on the committed tree. Run 5 is
kept as an outlier: all three launches took 35.0-46.2 ms and it missed p50 by
3.4 ms without missing p95. The first
launch ranged from 23.0 to 50.0 ms across the committed runs and was
occasionally as fast as a steady launch (run 4: 23.0 ms first, 12.2/11.9 ms
later; run 7: 28.5 ms first, 32.9/31.3 ms later). It is not consistently equal
to steady state, so no such claim is made.

The committed-tree runs also show host contention outside launch: run 4
recorded drag 10.1 ms and scroll 6.3 ms while its launch was 12.2 ms; run 5
recorded drag 866.5 us. They are retained rather than filtered. The three
consecutive passes' third run (`committed-run8-result.txt`) measured idle
193.1 us, drag 50.1 us, scroll 136.8 us and launch-window mean 456.2 us.

## Before / after

Phase 70 final is the last standalone run before this change; Phase 71 is the
last of the three consecutive committed-tree passes
(`committed-run8-result.txt`). The targets are those already recorded in
`docs/VALIDATION.md`.

| Metric | Phase 70 final (`f2e8ed08`) | Phase 71 committed | Target |
| --- | ---: | ---: | ---: |
| Launch p50 | 38.8 ms | **30.8 ms** | 38.6 ms |
| Launch p95 | 88.5 ms | **50.0 ms** | 68.4 ms |
| First launch | ~65 ms | **50.0 ms** (23.0-50.0 over five committed runs) | within p95 |
| Launch-window mean frame | 109.0 us | **456.2 us** | 1,043.5 us |
| Idle mean frame | 238.6 us | **193.1 us** | 466.2 us |
| Drag mean frame | 30.8 us | **50.1 us** | no target |
| Scroll mean frame | 129.0 us | **136.8 us** | no target |

The launch-window mean is higher than the Phase 70 run while remaining below
its 1,043.5 us target; the all-frame launch mean is ~30.3 ms in both. The three
new runs sampled 10-12 launch frames each, and the close-path surface clear is
included in that window. No claim is made that the launch-window mean improved;
the launch latency and the first-launch cost did.

## Boot size and persistence

The pool lives in kernel heap memory. Boot artifacts changed only by the code
added to the ELF:

- boot ELF 3,218,424 bytes, SHA-256 `76f08090dabcdb3a9c7dded7d17ca178cf078c70db1ad72fa13b1fe775a07e97`
- initramfs 1,515,520 bytes (1,480 KiB), SHA-256 `d23fefc0f7d55b331d1efa542079d2943ffa25c4dc773f2e160c7661b1af6397`
- 2,856 KiB budget unchanged; the 2,855 KiB budget image boots at 128 MiB
- product payload 4,622 KiB; budget payload 5,998 KiB; 128 MiB low-memory boot preserved
The benchmark build's own banner reports a 3,147 KiB boot ELF and a 4,627 KiB
payload, while the boot-limit product fixture reports 3,142 KiB / 4,622 KiB;
both are under the unchanged budget and this is a build-profile difference, not
a second code path. No boot-size limit was raised.

`pkgflow` installed, launched, updated and removed packages on a persistent
guest and reported the boot ELF and initramfs byte-identical throughout
(`hashes-before.txt` / `hashes-after.txt`), so this change does not couple
optional applications back into the kernel image.

## Gates on the final tree

| Gate | Result | Evidence |
| --- | --- | --- |
| Build | exit 0 | `build.log` |
| Host | **804 passed, 0 failed across 29 suites** | `host.log` |
| UX | **389 checks, 0 failed** over two boots; `20=0`, `40=0` settled allocations | `ux.log` |
| Apps | **68 checks, 0 failed** over two boots | `apps.log` |
| Visual | **5 checks, 0 failed**, real 1280x800 composition | `visual.log` |
| App store | **46 checks, 0 failed** | `app-store.log` |
| Package flow | **102 checks, 0 failed**; byte-identical artifacts across install/update/remove/reboot | `pkgflow.log`, `hashes-before.txt`, `hashes-after.txt` |
| Adversarial | **PASS** (host fuzz, guest sandbox/stress, 30 checks) | `adversarial.log` |
| Boot limit | **8 checks, 0 failed** at 128 MiB; 2,856 KiB budget unchanged | `bootlimit.log` |
| Browser | **BLOCKED**: missing `build/ext/gecko-build/dist/bin/js` | unchanged, not weakened |

All QEMU gates and benchmarks were run sequentially with
`CARGO_BUILD_JOBS=4`. No GPU acceleration is claimed; all measurements are the
software compositor under TCG.

## Limits

- The cold first launch remains slower than a warm launch (43.0-46.5 ms versus
  12.3-37.3 ms). It is within p95 and no longer blocks on a package scan or a
  compositor turn, but first-touch loader page work remains.
- The three passes include host-contended runs; they are reported in full,
  including the 37.3 ms p50 in run 1. No run was discarded.
- The browser gate cannot run without the external SpiderMonkey shell.
- Launch-window mean did not improve over Phase 70 and is reported honestly;
  it remains under its recorded target.
