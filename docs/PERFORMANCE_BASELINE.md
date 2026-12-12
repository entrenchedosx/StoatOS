# StoatOS performance baseline — Phases 12–20

This is a measurement record, not a claim that StoatOS is optimized. It describes the
trees measured in Phases 12–20; the path, budgets and counts below are historical.

## Environment

- Host: Windows desktop, repository at the path used at the time (`C:\Users\aawad\Desktop\StoatOS`).
- Emulator: QEMU, **TCG software emulation** (not accelerated, not physical hardware).
- Guest: debug/optimized kernel (opt-level 2), 1024 MiB RAM, 1280x800, 128 MiB data disk.
- Comparison points:
  - Baseline: commit `04c5733`.
  - After: commit `52e469c`.
- Baseline raw log: `build/validation/phase12-perf-baseline.log`.
- After raw log: `build/validation/phase12-perf-after.log`.
- Baseline report: `build/validation/perf/perf.txt` (overwritten by the after run; the logs retain the printed summary).

The `perf` harness executes fixed guest workloads and reports the median of its own samples. It does not control every host scheduler or QEMU transition, so TCG numbers are not hardware performance and are not suitable for a production speed claim.

## Results

| Metric | Baseline `04c5733` | After `52e469c` | Change |
|---|---:|---:|---:|
| Cold boot to desktop, host wall clock (median ms, n=3) | 5494.1 | 5494.7 | +0.0% |
| Cold boot to desktop, guest clock (median ms, n=3) | 1174.7 | 1152.5 | -1.9% |
| Launch Notes (median ms, n=5) | 106.4 | 61.4 | -42.3% |
| Launch Files (median ms, n=5) | 119.5 | 135.3 | +13.2% |
| Launch Calculator (median ms, n=5) | 98.6 | 113.8 | +15.4% |
| Launch Help (median ms, n=5) | 111.6 | 120.4 | +7.9% |
| Launch Settings (median ms, n=5) | 121.1 | 136.4 | +12.6% |
| Launch Processes (median ms, n=5) | 117.4 | 129.4 | +10.2% |
| Install small package (median ms, n=5) | 143.4 | 128.5 | -10.4% |
| Alt+Tab to switcher (host median ms, n=10) | 115.8 | 59.8 | -48.4% |
| Frame composition mean (median us, n=91) | 33211 | 37984 | +14.4% |
| Worst frame per 2 s window (median us, n=91) | 73994 | 84502 | +14.2% |

The Notes and Alt+Tab medians improved, while Files, Calculator, Settings, Processes and frame composition worsened. The sample counts are small, the host was not isolated, and the changes are inconsistent. **The desktop result is inconclusive; no speedup is claimed.**

Memory returned to the allocator when each application exited was unchanged at 536 KiB (Notes), 592 KiB (Files), 372 KiB (Calculator), 360 KiB (Help), 480 KiB (Settings) and 460 KiB (Processes). The change does not alter the frame footprint.

## What changed

Single-page `mprotect`, `munmap` and `MADVISE(DONTNEED)` calls now publish the changed virtual address to the TLB barrier. A remote CPU executes `invlpg` for that page instead of reloading CR3. Ranges, `mmap`/fixed replacement, GUI surface operations, process teardown and deferred-frame reclamation keep the full-address-space barrier.

The new `/sys/cpu` fields `tlb_page_shootdowns`, `tlb_full_shootdowns` and `tlb_remote_targets` make the scope and target count observable. They are counters, not a latency timer; no guest latency claim is derived from them.

The optimization removes one full CR3 reload per acknowledging CPU for a single-page mapping change. That is a reduction in required invalidation work, not evidence that end-to-end desktop latency improved.

## Correctness evidence

- Normal build, focused `q35-smp2-user`: all four modes pass (`phase12-tlb-page-restored.log`).
- Full SMP matrix: 6/6 (`phase12-smp2.log`).
- Full hardware matrix: 14/14 (`phase12-hardware-final2.log`).
- Timer barrier suppressed, page invalidation enabled: all four modes pass (`phase12-tlb-page-timerless-positive.log`). This isolates the page path from the periodic full flush.
- Timer barrier suppressed, page invalidation suppressed: the fixture fails (`phase12-tlb-page-timerless-negative-serial.log`). RW→RO and RW→RX still passed in that disposable build, then RW→NONE reported `TLB FAIL no fault`; the partial pass is recorded rather than hidden.
- All-shootdown negative control from Phase 11: `TLB FAIL no fault` (`phase11-tlb-negative-final-serial.log`).

The page-specific change is only used where the syscall changes exactly one page and the page-table leaf remains in an existing table. `unmap` does not free page-table frames, so a one-page invalidation cannot leave another address covered by a freed intermediate table. StoatOS does not enable PCID. A CPU running a different address space also reloads CR3 when switching to the changed space.

## Phase 13 — direct TLB barrier measurement

Phase 13 added a direct 32-sample `mprotect(4096)` barrier measurement to the
trusted `smp-mem-test` fixture. The measured interval is one completed
single-page syscall, including its post-syscall TLB barrier. The source is
committed at `95cb7df`; the kernel behavior is the same page-scoped code as
`52e469c`.

The benchmark was run with the timer's `take_tlb_dirty` full barrier suppressed
in a disposable build, so periodic full shootdowns could not dominate the
sample. This control is recorded in the raw logs and was not committed.

### Method

- QEMU TCG, 1024 MiB, project default optimized debug profile, two vCPUs for the
  focused `q35-smp2-user` run.
- The fixture first completes all five revocation modes, then stops the
  accessor and samples 32 `MPROTECT RW→RO` barriers with RDTSC.
- The RW restore is outside the measured interval.
- Two independent page-scoped runs and two independent full-address-space runs
  were made with the same binary except for the barrier-scope control.
- Raw serial logs:
  - `build/validation/phase13-bench-page-timerless-1-serial.log`
  - `build/validation/phase13-bench-page-timerless-2-serial.log`
  - `build/validation/phase13-bench-full-timerless-1-serial.log`
  - `build/validation/phase13-bench-full-timerless-2-serial.log`

### Results

| Run | Scope | Min cycles | Median cycles | p95 cycles |
|---|---|---:|---:|---:|
| 1 | page-scoped | 13,838 | 15,577 | 59,829 |
| 2 | page-scoped | 15,207 | 20,128 | 155,974 |
| 1 | full CR3 | 53,687 | 58,793 | 99,382 |
| 2 | full CR3 | 52,503 | 54,353 | 151,404 |

Median of the two per-run medians:

- Page-scoped: **17,852.5 cycles**
- Full CR3: **56,573 cycles**
- Difference: **68.4% lower median** for the measured one-page barrier.

The minima are consistently separated by roughly 70%, but p95 ranges overlap
because timer, scheduling and TCG effects produce long tails. The result is a
credible QEMU-TCG median improvement for this exact benchmark; it is not a
hardware claim and not an end-to-end desktop claim. The full-address-space
control still passes all five revocation cases; only the measured scope changed.

## Limitations

- TCG timings are not representative of physical hardware.
- The app-launch and frame samples come from one baseline and one after campaign; no confidence interval is available.
- No syscall-level or shootdown-latency benchmark exists yet.
- COW replacement, file-backed invalidation, shared-memory detach, fixed replacement and concurrent teardown remain unverified; TIG-SEC-002 is still open.
- Bootlimit, UX, interactions, applications, SDK/native runtimes and hardware-NMI testing were not part of this phase’s completed measurements.

# Phase 14 — profile, console latency, and what the numbers actually support

Phase 14 profiled the running system, optimized the one bottleneck the profile
proved, and **reverted** the optimization the profile suggested but could not
confirm end to end.

## Starting state

- `HEAD` at the start: **`3e633ba`** ("Docs: drag optimisation, final measurements,
  and the maximised title-bar bug"), the commit after `580e55d`.
- The working tree already held unrelated changes that were **kept**: the
  StoatWeb and StoatMC trees, `kernel/src/net/mod.rs` (fallible socket buffers),
  `userland/libc/src/start.c`, `crates/stoat-vfs/src/cowfs.rs`,
  `.cargo/config.toml`, `xtask/src/native.rs` and others. Every image measured
  here therefore contains `3e633ba` **plus those pre-existing edits**.
- Disk: 2.3 GiB free. The repository's bounded cleanup
  (`cargo xtask prune --apply --build-caches`) removed 3.20 GiB of regenerable
  Cargo incremental caches, and completed runs trimmed their disposable images;
  free space was 14 GiB before the measurement campaigns.

## Method

Two existing harnesses were reused; no new host tooling was written.

- `cargo xtask perf --tcg --mem 1024` — guest-clock application launches, boot,
  Alt+Tab, and the desktop's own per-2-second frame statistics. Samples: n=3
  boots, n=5 launches per application, n=10 key presses, n≈108 frame windows.
- `cargo xtask ctest --tcg --mem 1024` — the in-guest `bench.c` microbenchmarks:
  20,000 `getpid` calls, 1,024 pipe round trips, 2×2 MiB file I/O at 4 KiB and
  64 KiB, 100,000 malloc/free pairs, 30 spawns, 30 forks, 200 `SCM_RIGHTS` round
  trips, 2,000 eventfd round trips, 1,000 epoll waits, 100 console lines and
  four 16 KiB console writes plus one 16 KiB ABI 1.0 write.
- New, permanent loader instrumentation: per-stage loader cost in the kernel log
  and in `/sys/spawn` (see below).

All numbers are QEMU TCG on one Windows host with the project's debug
(opt-level 2) kernel. They are not hardware numbers.

## The measurement trap this phase had to survive

The first campaign measured launches at 141–160 ms and a package install at
163 ms. Every campaign after it measured launches at 78–95 ms and the same
install at 680–850 ms — with *and* without the new code. To settle it, the
kernel changes were saved to a patch, the original files restored, rebuilt and
measured again on the same host within the hour:

| Metric | Baseline campaign | Original kernel, re-measured | Optimized kernel, same session |
|---|---:|---:|---:|
| Launch Stoat Notes (median ms) | 141.0 | **77.6** | 79.3 |
| Launch Stoat Files | 152.6 | **94.4** | 33.1 |
| Launch Calculator | 131.9 | **79.2** | 124.7 |
| Launch Stoat Help | 146.0 | **79.3** | 78.4 |
| Launch Settings | 159.6 | **89.3** | 93.8 |
| Launch Processes | 155.7 | **45.8** | 49.1 |
| Install a small package | 162.6 | **709.7** | 682.1 |
| Frame composition mean (µs) | 62402 | **53631** | 60072 |
| Cold boot, guest clock (ms) | 1220.4 | **1277.2** | 1331.3 |

The original kernel reproduces the "improved" launch numbers and the "regressed"
install **without any of the new code**. The launch, install, frame and boot
metrics in this harness are therefore dominated by host/campaign conditions
(host load, page cache, QEMU image placement) and cannot be compared across
campaigns. Evidence logs: `build/validation/phase14-perf-baseline.txt`,
`phase14-perf-ab-baseline.log`, `phase14-perf-final.run3.log`.

**Nothing in this phase is claimed from a cross-campaign comparison.** What
follows is either a same-session A/B or a direct in-guest measurement of the
changed code path.

## What the profile found

### 1. The executable loader's cost was segment staging

The new per-stage profiler reported, for the first launch of Stoat Notes:

```text
loader: load 10973 us (parse 11 space 26 map 1 copy 10866 stack 55 tls 12) 131 frames
loader: load 34918 us (parse 20 space 50 map 1 copy 34735 stack 90 tls 19) 129 frames
loader: load  4125 us (parse 953 space 1548 map 61 copy 397 stack 951 tls 212) 36 frames
```

Parsing, the new address space, the stack and TLS are microsecond-scale. The
copy stage was 10.9–34.7 ms. The cost was not the byte copy: the loader mapped
each segment page with a page-table walk and a **zeroed** frame allocation, and
then walked the same page table again to overwrite that frame with the segment's
contents. Two walks, one zeroing pass and one copy per page.

### 2. A console write was the longest interrupt-off section in the kernel

`bench.c`, in-guest, original kernel, same session as the final build:

Same session, original kernel versus the final build; `µs` windows are maxima of
one run, and the two optimized columns are two builds of the same code family
(they bracket the build-to-build spread):

| Measurement | Original | Optimized (a) | Optimized (b) |
|---|---:|---:|---:|
| One 16 KiB ABI 1.0 console write, total | 100.13 ms | 70.22 ms | 156.59 ms (shared wire; not claimed) |
| **Longest interrupt-off window during it** | **44,678 µs** | **982 µs** | **918 µs** |
| Longest *system call* during it | 44,678 µs | 150 µs | 119 µs |
| Four 16 KiB console writes | 90.74 ms/write | 59.96 ms/write | 62.00 ms/write |
| Longest interrupt-off window during those | 880 µs | 905 µs | 823 µs |
| Longest system call during those | 104 µs | 391 µs | 111 µs |
| 100 console lines (130 bytes each) | 1018.69 µs/line | 398.48 µs/line | 785.44 µs/line (not claimed) |
| Longest interrupt-off window during that burst | 761 µs | 632 µs | 680 µs |
| `spawn + run + wait` of a minimal C program | 5.56 ms | 5.63 ms | 7.71 ms (noise) |
| `syscall getpid` | 0.89 µs | 1.04 µs | noise (0.89–1.22 across runs) |

The **interrupt-off maximum is the invariant result**: 44,678 µs before, 918–982 µs
in every optimized build. It is a direct consequence of the code change (the
system call no longer writes 16 KiB to COM1 with interrupts disabled) and is far
outside the run-to-run spread. The *total* time for a 16 KiB record and the
per-line cost are dominated by the shared emulated UART and by whatever else is
logging during the same session; they are reported above but not claimed.

Every byte was written to COM1 by spinning on the transmitter *inside the
system call*, with interrupts disabled, so the 16 KiB write blocked the whole
machine for 44.7 ms. Short lines paid a smaller version of the same cost: 845 µs
of interrupt-off time for a 130-byte line.

### Candidates measured and left alone

- **Scheduler deadline scan.** `switch` walks every task slot (MAX_TASKS is 512;
  ~30 live after several launches) on every switch and every 1 ms tick. At
  roughly 60 ns per switch on hardware that is about 0.006% of one CPU, and
  replacing it needs new per-task state whose omission would delay a timeout
  indefinitely. Not worth the risk.
- **Double user-buffer validation.** `user_output` validates the buffer and
  `copy_out` validates it again. The redundant pass is one binary search over a
  handful of VMAs — tens of nanoseconds, unmeasurable next to the copy. Left in
  place: it is the syscall's security check.
- **Compositor.** Not re-tuned. It was optimized in `580e55d` and is a separate
  campaign; it is recorded here as the largest remaining launch component.

## What was implemented

### Console and log output no longer wait for the UART (`log.rs`, `arch/serial.rs`)

- Records are queued in a bounded 32 KiB ring, and only bytes the transmitter
  accepts immediately are written (`serial::write_ready`); nothing spins.
  `drain(FLUSH_CHUNK)` moves at most 128 bytes per call, so no interrupt-off
  section is longer than one chunk. It runs at the top of the desktop loop and
  after each log record, which keeps output moving without any single long hold.
- Order is guaranteed by the queue alone: every writer takes bytes from the
  head, so concurrent producers and drainers cannot reorder output, which is
  what allows backpressure in bounded pieces instead of one long lock hold. A
  full queue makes the producer pay for the backlog — the wire is a fixed-rate
  device — but never in a single unbounded section, and a wedged or absent UART
  cannot loop forever.
- ABI 1.0 console writes larger than 192 bytes are no longer logged inside the
  system call. They are validated in the trap (same `EINVAL` on invalid UTF-8),
  deferred to the filesystem worker like the descriptor path already did, and
  logged there as one record per line, with interrupts enabled.
- `log::flush()` finishes the queue before a panic, a reboot or ACPI power-off.
- `log::stats()` (printed at shutdown) reports bytes still queued for the wire.

The total time on the wire did not change: a 16 KiB write still spends ~70 ms
in the emulated UART. What changed is that the time is no longer spent by a
system call with interrupts disabled.

### Loader and queue observability (`/sys/spawn`)

`/sys/spawn` reports the loader's sample count, last and worst total, and the
worst parse / address-space / map / copy / stack / TLS stages plus the largest
image in frames. The kernel log gains one `loader:` line when a new worst case
is set — bounded and rare. This is the instrument that produced the stage split
above, and it stays for the next phase.

## What was implemented, measured and reverted

**The loader's one-pass staging.** A `map_segment` that installed a leaf and
copied the segment through the same page-table walk, a `commit_page` that
skipped `invlpg` for a space that is not in CR3, and a loader that zeroed only
the bytes the segment does not supply were implemented, tested
(`ctest` 63/63, `smoke02` 150/150, `phase14-smoke02-loader.log`) and measured:
the loader's own profiler showed the copy stage shrinking, but the end-to-end
launch metric did not move in the same-session A/B above (77.6 ms original vs
79.3 ms optimized for Notes; Files 94.4 vs 33.1 has a spread larger than any
effect). The launch metric is quantized by the compositor's frame cadence
(~54–60 ms mean frame), so a loader saving of a few milliseconds does not cross
the visible boundary.

Because the change buys no demonstrable end-to-end improvement and it rewrites
the loader's zero-fill path — the security-sensitive part of process creation —
it was **reverted** (`git checkout` of `memory/user.rs`, loader call restored,
rebuilt, re-verified). The profiler and `time::tsc_per_us` remain. This is the
rule for the next phase too: an optimization that cannot be shown to help does
not ship, and the zeroing path is not refactored on faith.

**The per-job log drain in the filesystem worker** was removed after it
measured slower rather than faster: it cost up to 128 bytes of port I/O after
every job, and during a busy session the queue usually has bytes pending. The
desktop loop is the correct drain point.

## Correctness and security

- `cargo xtask ctest --tcg --mem 1024`: **PASS, 63/63** on the final source
  (`build/validation/phase14-final3-chain.log`). This gate covers exec,
  malformed executables, process memory, low memory, many processes, pipes,
  sockets, `SCM_RIGHTS`, signals, pthreads and the benchmarks.
- `cargo xtask smoke02 --tcg --mem 1024`: **PASS, 150/150** on the final source.
- Earlier intermediate builds were gated the same way; the logs are
  `phase14-ctest-*.log` and `phase14-smoke02-*.log`.
- The loader is byte-for-byte the original algorithm (map with a zeroed frame +
  `load_segment` copy); nothing about zeroing, frame accounting or validation
  changed.
- The console queue never drops a record silently: a full queue blocks its
  producer (interrupts enabled) or ends the wait after four stalled chunks, and
  the existing `DROPPED` counter still reports level-filtered records. Panic,
  reboot and power-off flush first.
- TIG-SEC-002 is **unchanged and still open**. Nothing here touches COW
  replacement, file-backed invalidation, shared-memory detach, fixed
  replacement or concurrent teardown, and no synchronization was weakened.
- SMP containment is unchanged: ordinary processes and kernel workers remain
  pinned to CPU 0, and no lock-free or per-CPU queue was introduced.

## Failed experiments (kept as evidence)

- **The first queue implementation made one metric worse.** Relieving a full
  queue in a single blocking write produced an 89 ms interrupt-off section
  during four 16 KiB console writes (868 µs before). Replaced with bounded-chunk
  backpressure before any commit: `build/validation/phase14-ctest-after.log`.
- **The first ABI 1.0 fix was insufficient.** Deferring the write to the worker
  removed 42.5 ms from the system call (427 µs longest call) but left 43.0 ms
  with interrupts off, because the worker formatted a 16 KiB record into the log
  ring while holding the ring lock across the wire. Logging one record per line
  removed that path. Found by re-running the same benchmark, not by inspection.
- **Cross-campaign comparisons were invalid.** Documented above; they were
  caught and replaced with same-session A/B runs.

## What is still slow (measured, not fixed)

1. **Desktop composition**: 54–60 ms mean frame, 142–155 ms worst frame; an
   application waits roughly one frame for the window manager to show it. This
   is now the dominant term in a visible launch and the recommended next target.
2. **Serial throughput**: a 16 KiB console record still costs ~70 ms of wire
   time in the emulated UART. The fix removed the *latency* defect, not the
   bandwidth cost. A real console write of that size is inherently slow at this
   baud rate.
3. **Package install**: 680–710 ms in the current host regime versus 163 ms in
   the opening campaign, unchanged by code — a COWFS flush-per-mutation path
   worth profiling on a fixed host baseline, but not attributable to this phase.
4. `fork` (2.3–3.9 ms) and `fork + execve` (7.6–8.5 ms) — the address-space copy
   dominates and was not touched.

## Known limitations

- All numbers are QEMU TCG. No hardware, WHPX, SMP-user or physical-disk
  measurement was made in this phase.
- The launch/boot/frame/install metrics have a host-dependent regime that this
  phase could not control; they are reported as inconclusive, not as changes.
- The console benchmark is a single 16 KiB write and a 100-line burst per run,
  sampled once per run; the interrupt-off figures were reproduced across five
  builds and are far larger than the run-to-run spread.
- `cargo xtask nettest`, `dnstest`, `smp`, `hardware`, `ux`, `interactions`,
  `apps`, `gui-fault`, disk-fault, disk-full and `bootlimit` were **not** rerun
  in this phase; the documented `bootlimit` failure at 128 MiB is unchanged and
  was not investigated.

# Phase 15 — measuring the compositor properly

Phase 14 ended with a warning: end-to-end launch, install, boot and frame
numbers drift 2–4× between host campaigns, so cross-campaign comparisons are
worthless. Phase 15 therefore did not start with a speedup claim. It started by
splitting the frame itself, in the guest, with the same clock, and only then
changed the code the split pointed at.

Starting `HEAD`: **`f144f4f`** (`5c99474` kernel console work, `f144f4f` docs),
working tree with the same pre-existing unrelated edits as Phase 14.

## Method

All new numbers below are **in-guest**, from counters the guest maintains while
it paints (TSC deltas), not from host wall-clock sampling of log lines. That is
deliberate: it is the only way to attribute a 50–140 ms frame to a stage
without the host's scheduling noise entering the measurement.

New permanent instruments (no behaviour change when nothing is measured):

| Instrument | Reads | Where |
|---|---|---|
| Frame split | paint (into the back buffer) vs present (to video memory) | `/sys/latency`: `frame_paint_mean_us`, `frame_paint_max_us`, `frame_present_mean_us`, `frame_present_max_us`; `desktop: compose:` line gains `paint max`, `present max` |
| Paint groups | backdrop, windows, shell chrome | `/sys/latency`: `paint_backdrop_mean_us`, `paint_windows_mean_us`, `paint_chrome_mean_us`, `paint_other_mean_us`; `desktop: paint:` line |
| Window split | shadow, glass, client content, rim light | `desktop: paint:` line (`windows ... (shadow, glass, content, light)`) |
| Glass split | blur grid, lensed edge records, body write | `desktop: liquid:` line: `stoat_gfx::liquid::liquid_stages()` |

The paint means divide by **frames that painted**, including frames a
preemption cut short — those frames still did the work, and `FRAME_COUNT`
deliberately excludes them. `cargo xtask perf` now copies the last `paint:` and
`liquid:` lines into `perf.txt`, so the attribution travels with the numbers it
explains.

## The frame, attributed

Session: `cargo xtask perf --tcg --mem 1024`, 1024 MiB, 1280x800, ~108 one-second
windows, six application launches and closes, one drag/animation workload.

| Term | Value | Share of frame |
|---|---:|---:|
| Frame mean per window (median) | 53.4 ms | — |
| Frame worst per window (median) | 143.6 ms | — |
| **Present (copy to video memory), worst frame** | **1.345 ms** | **1.2%** |
| Paint (everything drawn), worst frame | 142.5 ms | 98.8% |

Present is not the problem. The framebuffer copy is already row-wise `memcpy`
into video memory with one `sfence` per rectangle; on this machine it is a
rounding error in the frame.

The final run, with the divisor counting every painted frame, reports a coherent
absolute split — the stages add up to the frame:

| Per painted frame | Value |
|---|---:|
| Frame mean (median of one-second windows) | 51.2 ms |
| **Paint, all stages** | **52.6 ms** |
| — windows | 45.9 ms (shadow 3.2, glass 22.3, content 7.5, light 1.6) |
| — shell chrome | 5.5 ms |
| — backdrop | 1.3 ms |

The first publication of these counters divided by `FRAME_COUNT`, which excludes
preempted frames while the paint time still includes them; that inflated the
per-frame figures without changing any share. The divisor is now every frame
that painted.

Inside paint (cumulative sums over the session, shares are what is meaningful):

| Group | Share of paint |
|---|---:|
| Windows (`wm.paint`) | 89% |
| Shell chrome (taskbar, launcher, toasts, switcher, menus, cursor) | 11% |
| Backdrop (wallpaper, desktop icons) | 2.6% |

Inside the window stage:

| Stage | Share of window paint |
|---|---:|
| **Glass (`glass::frost` → `Canvas::liquid`)** | **49%** |
| Client content (`blit_shaped`) | 15% |
| Elevation shadow | 7% |
| Rim light | 4% |

Inside one glass surface (`liquid`), per call, from `liquid_stages()`:

| Pass | Before | After |
|---|---:|---:|
| Blur grid (`build_grid`) | 1.58 ms | 1.50 ms |
| Lens (`sdf` + bilinear backdrop + tint over the bezel band) | 7.21 ms | **6.54 ms** |
| Body write (interior lift + edge records) | 5.16 ms | 4.83 ms |
| **Total** | **13.96 ms** | **12.78 ms** |

Per-surface, the desktop composes ~31 glass surfaces per second, so glass is
roughly 0.40 s of CPU per second of desktop activity — the single largest
recurring cost in the system after application work itself.

### What this rules out

- **Present / framebuffer**: 1.2%, already a row memcpy.
- **The wallpaper and icons**: 2.6%.
- **Damage-rect merging**: `Region` merges rectangles whenever the bounding
  union wastes ≤ 25% over the exact area and collapses to the bounding box past
  `MAX_REGION_RECTS`, so overlapping rects cannot multiply a window's glass work
  by more than a bounded factor.
- **The odd 140 ms frame is not a delayed frame, a scheduler stall or a
  presentation problem.** It is a genuine composition pass that repaints a
  window (plus the 32 px glass margin) at 350–680 thousand damaged pixels; the
  produced frame is on screen 1.3 ms later.

## What was optimized

### Interior fast path in the glass lens sampler (`crates/stoat-gfx/src/liquid.rs`)

The lens band samples the sharp backdrop up to three times per edge pixel
(once per channel when dispersion is non-zero) through `sample()`, which
clamped all four bilinear taps into the readable rectangle on every call. For
the overwhelming majority of edge pixels — anything not within one pixel of the
readable rectangle's border — the taps are already inside, so the four clamps
were dead work on the hottest per-pixel path in the compositor.

The fast path tests the four taps once per pixel and, when they are inside,
performs the identical arithmetic without clamping; the clamped path remains for
the outer band. The pixels produced are **bit-identical** (same taps, same
weights, same `lerp_packed` calls), which is why no visual comparison is needed
to justify it.

Measured with the same per-surface instrument, same session shape:

| | Before | After | Change |
|---|---:|---:|---:|
| Lens per glass surface | 7.21 ms | 6.54 ms | **−9.3%** |
| Whole `liquid` per surface | 13.96 ms | 12.78 ms | **−8.5%** |

Across three consecutive one-second samples the after-run reported lens 6655 /
6598 / 6538 µs against 7083 / 7141 / 7213 µs before — a consistent shift, not a
single sample. End-to-end frame medians moved 53.4 → 49.7 ms mean and 143.6 →
132.9 ms worst in the same pair of runs, which is consistent in direction but
**is not claimed as a frame improvement**: the two runs are separate campaigns
and Phase 14 established that such comparisons cannot carry a claim. The
per-surface numbers above are the claim.

Classification: **VERIFIED IMPROVEMENT, small** (fewer instructions on the same
path, bit-identical output).

## What was investigated and deliberately not changed

- **Loader segment copy (10.9–34.7 ms).** `AddressSpace::load_segment` is
  already a validated range plus per-page `copy_nonoverlapping`; the 47 MB/s it
  reports is x86 `rep movsb` emulated instruction-by-instruction under TCG. On
  hardware this is a bulk copy. Optimizing it here would be optimizing the
  emulator, so no change was made and the Phase 14 loader experiment stays
  reverted.
- **COWFS flush policy.** Installation is ~700 ms in the current host regime
  (163 ms in the opening campaign with the same code). COWFS deliberately
  publishes a prepared tree only after both ordered flushes succeed
  (`cowfs.rs`, `snapshot.rs`), and each package write is a separate transaction.
  Grouping writes would mean new transaction semantics with new recovery
  obligations; the phase's rules forbid introducing those, and removing a flush
  is not a performance optimization. Left exactly as it is; the durable
  improvement here is a *batching* design with its own recovery testing, not a
  quick change.
- **A composed-window layer cache.** This is the obvious next architectural
  step, and the measurements explain why it cannot be bolted on: the window
  content is a translucent client surface (alpha 200/208) over backdrop-sampled
  glass, so the composed pixels are a function of the pixels *behind* the
  window. Every repaint of a window is accompanied by a repaint of the backdrop
  under it, so a cached layer would be invalidated by the very frame that wants
  to use it. The correct design is a per-window cached *glass body* with an
  explicit backdrop epoch maintained by the window manager, which is a change to
  compositor ownership rather than a micro-optimization and is not attempted
  here.
- **Skipping the glass under the title bar.** Tempting (36 rows are overwritten
  by the client surface at opacity 255) but not exact: the title-bar pixels of
  the window surface are themselves translucent — that is what makes the bar
  read as glass — so the body behind them is visible and must stay.
- **Adaptive quality tiers.** Making the compositor drop tiers when frames run
  long would "fix" the numbers by changing the visuals. Not done.

## Correctness

- `ctest`: 63/63, `smoke02`: 150/150 on the final source
  (`build/validation/phase15-final-chain.log`).
- The lens fast path is arithmetic-identical to the clamped path; the clamped
  path still handles the readable rectangle's border, which is the only place
  the two differ in control flow.
- No change to zeroing, validation, flushing, durability, TLB protocols or
  CPU-0 containment. TIG-SEC-002 remains open and untouched.

## Limitations

- All numbers are QEMU TCG. Per-byte and per-pixel work is much more expensive
  there than on hardware, so the *shares* are more transferable than the
  absolute milliseconds.
- The paint-group means are cumulative over a session and include animation and
  drag frames; they answer "what does a painted frame cost", not "what does an
  idle desktop cost".
- `liquid_stages()` timestamps two `rdtsc` reads per surface and is always
  compiled in; its own cost (tens of cycles) is inside the "total" and does not
  affect per-pass shares materially.
- The glass body/backdrop cache, the largest remaining opportunity, is designed
  above but not implemented or measured.

## Phase 16 — a cached glass body per window

Phase 15 established where a composed frame's time goes: of 52.6 ms of paint per
painted frame, window material was 22.3 ms, and within one surface `liquid` cost
12.8 ms (grid 1.4, lens 6.4, write 4.7). The material was recomputed for every
window on every repaint, including repaints that only changed the application's
own pixels.

### What a glass pixel depends on

`liquid` reads the *backdrop* — the pixels under the window, including the
windows below it — plus the window's geometry, its focus blend, and its material
parameters. It does **not** read the window's own surface. That surface is a
translucent client layer (alpha 200/208) blended *over* the material afterwards,
which is why a composed-window cache is wrong: its pixels change whenever the
backdrop does, which is exactly when a repaint happens.

A window's *body* (blur grid + lens + material write) is a different matter. It
is a pure function of (backdrop under the frame ± 32 px, frame, radius, focus).
So each window now keeps that body in its own offscreen surface and blits it
when the application repaints.

### Design

- `wm::window::GlassCache` holds one surface covering the frame plus
  `glass::MARGIN` — the same rectangle the desktop already repaints around
  damage, and nothing more.
- `build_grid` phases its blur cells on *screen* coordinates, so a body rendered
  offscreen would blur different cells and come out a few shades off.
  `LiquidParams::phase` names the offset from the body's own coordinates to the
  screen; `render_body` is given the body's screen origin and the cells land
  exactly where the screen's would. (The first implementation padded the body
  onto a 64-pixel boundary instead; that also worked, but the padding forced a
  wider paint rectangle in the desktop, and the wider rectangle cost ~15 ms per
  frame in backdrop and chrome — measured, then removed.)
- The backdrop is captured with `Canvas::copy_out_rect`, the inverse of
  `blit_opaque`, and the body is rendered by   `glass::render_body`, which is
  `frost` with the readable area and the grid phase named explicitly. Only the
  on-screen part of the backdrop is copied, and the readable area is clamped to
  it, so a window flush against the screen edge samples exactly what the direct
  path samples.
- Rebuild happens only when the *whole body region* lies inside the rectangle
  this paint call refreshed. That is stricter than "the frame is damaged": the
  canvas is a persistent framebuffer, so a pixel that changed this frame but
  sits in another damage region still holds the previous frame there, and
  baking it in would leave a body that looks stale for as long as its epoch
  holds. Because the body covers exactly `frame.outset(MARGIN)` and the desktop
  repaints `damage.outset(MARGIN)`, a damaged frame always satisfies it. A
  window that cannot meet the condition draws directly, exactly as before, so a
  miss costs a few field comparisons.
- `Window::backdrop_epoch` invalidates the body. The window manager bumps it for
  the windows *above* a window whose pixels or chrome changed (their backdrop
  contains it), and for every window on geometry, z-order, open, close, focus,
  wallpaper or icon-layer changes, and while any window is animating. A window
  keeps its own body across its own content updates.
- The body is `frame.outset(32)`-sized and capped at 6 MiB per window; a window
  that cannot get one (too large, or the allocation failed) draws directly and
  is not retried every frame. The surface is owned by the `Window`, so it dies
  with the window: no pointer into a client surface is ever kept, and no other
  application's pixels can be reached through it. `backing_bytes` includes it.
- `GLASS_BODY_CACHE` is a compile-time switch used for the controlled A/B below.
  With it off the compositor renders exactly as it did before.

### Measurement

Five runs of `cargo xtask perf --tcg --mem 1024` on the same machine and
workload, all from this campaign, toggling only `GLASS_BODY_CACHE`:

| stage per painted frame | B1 on | A off | B2 on | B3 on* | B-final on |
|---|---:|---:|---:|---:|---:|
| frame mean, median of 2 s windows | 45.4 ms | 76.2 ms | 44.3 ms | 55.9 ms | **40.0 ms** |
| frame mean, worst window | 146.4 ms | 214.3 ms | 148.8 ms | 150.7 ms | **140.9 ms** |
| worst frame, median | 174.1 ms | 192.9 ms | 168.2 ms | 172.8 ms | **147.1 ms** |
| glass | 2.32 ms | 34.15 ms | 2.27 ms | 2.86 ms | **2.30 ms** |
| content | 9.90 ms | 9.32 ms | 9.89 ms | 8.94 ms | **8.76 ms** |
| shadow | 6.38 ms | 5.88 ms | 5.64 ms | 4.69 ms | **4.66 ms** |
| light | 2.28 ms | 2.33 ms | 2.13 ms | 2.20 ms | **1.90 ms** |
| backdrop | 1.72 ms | 1.97 ms | 1.61 ms | 8.58 ms | **1.46 ms** |
| chrome | 5.64 ms | 9.35 ms | 5.32 ms | 13.09 ms | **4.42 ms** |
| `liquid` per surface | 11.49 ms | 17.79 ms | 11.28 ms | 9.44 ms | **10.24 ms** |
| surfaces rendered | 1997 | 2790 | 2078 | 3153 | 2252 |
| bodies reused | 1848 | 0 | 1879 | 1603 | **1895** |
| pixels reused | 496 M | 0 | 524 M | 412 M | **563 M** |

\* B3 was the 64-pixel-padded body, which needed a wider paint rectangle in the
desktop. It kept the glass saving but cost 7.1 ms of backdrop and 7.7 ms of
chrome per frame, so it was replaced by the phase-passed body; the shipped
design is B-final.

The staged comparison is **A (cache off) against B-final**: the stages the cache
cannot touch stay in one band (content 9.3 → 8.8, shadow 5.9 → 4.7, light
2.3 → 1.9, backdrop 2.0 → 1.5) while glass falls by 31.9 ms per painted frame
and the frame median falls by 36.2 ms. The frame-level gain is at least the
glass saving because the damage a frame accumulates depends on how long the
previous frame took: cheaper frames also repaint less. Chrome's 9.4 → 4.4 ms is
the same coupling seen from the other side.

The two early cache-on runs agree within 2 %, so the workload is stable, and
B-final is faster than both in *every* stage — the ordering is not an artefact
of a lucky glass number. Per-surface `liquid` cost (10.2-11.5 ms) is unchanged
by the cache: a rebuild still costs exactly what it did, there are just far
fewer of them.

### Gates

On the shipped source: `cargo xtask lint` clean, `cargo test --workspace
--exclude stoat-kernel` 26 suites ok (98 in `stoat-gfx`, including the bit-exact
test), `cargo xtask ctest --tcg --mem 1024` 63/63, `cargo xtask smoke02 --tcg
--mem 1024` 150/150, `cargo xtask ux --tcg --mem 1024` 135/135. Evidence is in
`build/validation/phase16-*.log`.

### Rejected

- **Fusing the body write with the client blend.** They do touch the same
  pixels, but `blit_shaped` applies the rounded silhouette and the edge ring
  from the window frame, and the client surface is translucent, so a fused loop
  would have to re-implement both and would change blending order at the title
  bar (opacity 255) and along the edge ring. No measured benefit was
  demonstrated to justify the risk, so the passes stay separate.
- **Damaging less on drag.** The 1.8x drag damage reported in Phase 14 is the
  old extent plus the new one plus both shadows plus the lens margin; each
  term is needed to avoid trails. Not changed without evidence that a term is
  redundant.
- **Shrinking `MARGIN`.** The body margin is what makes the lens sample the same
  pixels; reducing it would change edge pixels.

### Correctness

- `liquid::tests::offscreen_body_is_pixel_identical` renders a body offscreen,
  blits it back, and asserts *bit equality* with rendering straight onto the
  canvas — at four placements including two flush against the buffer edge. This
  is the property the cache depends on, asserted rather than assumed; it caught
  two real bugs during implementation (a row-stride error in `copy_out_rect`, and
  the grid-phase offset).
- Full vs partial repaint is not a new degree of freedom: a body is only built
  when the repaint covered its whole region, and any narrower repaint falls back
  to the direct path — the same pixels the old compositor produced.
- Cache invalidation is conservative by construction: anything that can change
  pixels under a window bumps an epoch, and a body is never reused across an
  epoch. Wallpaper, icons, z-order, geometry, focus, create/close and animation
  are all covered.
- No change to isolation, TLB protocols, frame ownership or CPU-0 containment;
  TIG-SEC-002 remains open.

### Limitations

- Cache-on frames are 40 ms in QEMU TCG, not 16.7 ms. The remaining cost is
  `content` (8.8 ms, blending the translucent client surface), `shadow`
  (4.7 ms), `chrome` (4.4 ms) and `liquid` on the frames that do rebuild.
- A body is retained while a window is minimized (at most 6 MiB per window, freed
  on close) so restoring it is instant.
- The A/B is one pairing of three runs, not a distribution study; QEMU TCG drifts
  between campaigns, which is why only same-campaign pairs are reported.

## Phase 17 — dragging measured, and a staleness hole closed

Phase 16 left the desktop at a 40 ms frame in QEMU TCG with glass at 2.3 ms.
This phase set out to find what a *drag* costs, whether any of it is cache
misses that can be avoided, and whether the shell's own glass can be kept too.

### Dragging, measured for the first time

The perf harness now carries a window in a loop for about a second and reports
the desktop's own frame means for that phase alone
(`cargo xtask perf`, "window drag" lines):

| drag phase | A: invalidate all (Phase 16) | B: invalidate only windows crossed |
|---|---:|---:|
| frame mean, median of 2 s windows | 161.1 ms | 150.7 ms |
| worst frame, median | 295.9 ms | 277.8 ms |
| glass pieces reused in the phase | 982 | 974 |
| glass `liquid` calls, whole session | 3569 | 3891 |

A drag frame is 150-160 ms, roughly four times a settled frame, and the split
says why: paint is ~60 ms of it (windows 49.4, chrome 7.2, backdrop 3.0) and the
rest is presenting the area the window swept. At 6-7 frames per second the
pointer moves the window ~200 px between frames, so every frame repaints and
resents *two* window-sized areas — the one it left and the one it arrived in.
That area is genuinely changed; no cache can avoid it. The damage is not
excessive: it is the union of the old and new extents, which is what must be
repaired to avoid trails.

Making invalidation precise (bumping only the windows whose sampling region the
moved window crossed) changed the drag mean by 6 %, which is inside this
emulator's run-to-run spread, and the cache-reuse count did not move at all: a
crossed window's strip is repainted either way, and the strip is a small part of
a swept-area frame. **The precise rule was implemented, measured, and reverted**;
the blanket rule costs nothing measurable and is one line instead of a region
query. The finding is the useful part: drag cost is dominated by the physics of
the sweep, not by wasted glass, so the way to a smooth drag is a faster frame
(which shrinks the sweep per frame), not a smarter cache.

### A staleness hole in the Phase 16 cache

`WindowAnim::is_identity()` covers scale, rise, geometry, morph and fade — but
not the `lift` spring (drag elevation) or the `focus` spring. Both change the
window's own pixels after a drag release or a focus change. Windows *under* a
settling window kept bodies built from its mid-animation pixels, so their glass
could show a reflection of where the window used to be for the ~200 ms the
springs take to settle. The compositor now treats a window as settling while
either spring moves, and invalidates glass for those frames; a body is rebuilt
from the current scene, and a rebuilt body is bit-identical to the direct
render, so this changes freshness only, never pixels.

### Shell glass: investigated and rejected

The panel and dock run a full `liquid` pass on every repaint that touches them
(`desktop/taskbar.rs`), and chrome is 4.4-7.6 ms per painted frame — the second
largest term after window content. Caching those two bodies was implemented with
the same machinery as the window cache (bounded surface, `copy_out_rect`,
`render_body`, blit, direct fallback, epoch). It was **reverted before
shipping** because its invalidation cannot be made both simple and correct: the
shell's glass samples the canvas *around* it, and that backdrop legitimately
contains window shadows (which reach up under the panel and down under frames)
and any window dragged over the dock. The shell's own content damages the same
rectangles, so a damage-based epoch cannot separate "the dock's clock changed"
from "a window moved under the dock" without tagging every damage source. A
wallpaper-only epoch would have left stale glass over a window dragged onto the
dock — the exact failure the phase forbids. The honest conclusion is that the
shell needs the same treatment as windows (per-surface geometry keys plus a
backdrop epoch that knows which windows overlap it), not a shortcut.

### What this phase did not change

Content blending (8.8-11.6 ms) and shadows (4.7-7.9 ms) were profiled but not
optimised: the inner loops are already span-based and constant-opacity, and the
remaining opportunity is fusing the material write with the content blend, which
risks the compositing order for a gain that has to be measured before it is
believed. Frame pacing, input handling and the security posture are untouched.

## Phase 18 — where a drag frame actually goes, and why the log lied

### The numbers were averaged over the wrong window

The `paint:` stage line reported "us per frame" but divided by every frame since
boot, so a drag frame's cost was diluted by a thousand cheap idle frames. That is
why a 150 ms drag frame could show "windows 49 ms, chrome 7 ms": those were
session means, not that frame's means. `latency::reset_paint()` and
`liquid::reset_stages()` now run after each one-second report, so every line
describes the second it was printed for. The whole drag frame now adds up:

| drag frame (median of 46 one-second windows, QEMU TCG) | |
|---|---:|
| frame | 130.5 ms |
| backdrop (wallpaper + icons) | 9.1 ms |
| windows | 106.6 ms |
| — shadow | 4.8 ms |
| — glass (`liquid` over the swept strips) | 23.6 ms |
| — client content | 17.4 ms |
| — rim light | 4.2 ms |
| — occlusion build | 0.02 ms |
| — dock-bound/ghost/snap-preview draws | 39.4 ms |
| — remaining window-manager overhead | 17.2 ms |
| chrome (dock + panel) | 14.6 ms |
| damaged pixels per painted frame | 550,692 |

A drag repaints and represents the area the window swept — 550k pixels per frame
at 6-8 fps — so the frame is paint-bound by construction. Present is 1.5-2.1 ms
(`present max` in the compose line), not the missing time. There is no hidden
90 ms: the earlier figure was a measurement artefact.

### A record cut in half took the interactions suite down with it

`interactions` aborted at check 31 of 114 with
`copy-a.txt is missing from ["Desktop","Documents","drop","copy-a.txt,"]`, and
the guest had logged `(8 items)` with four names. Root cause: `serial::write_raw`
spun at most `TX_SPIN_LIMIT` polls (200_000 — about a tenth of a second of port
I/O) and then **silently discarded the byte**. A busy transmitter therefore cut
records mid-line, and a cut line that ends on a separator parses as a complete
listing with fewer names.

Fixed in the kernel and in the harness:

- a byte that cannot be sent stays queued and is retried; `drain_blocking`
  advances the queue only on success;
- a record is queued all-or-nothing: if the wire cannot take it, the whole record
  is dropped and counted (`wire_drops`, `wire_lost`, reported in the `log:` line)
  rather than emitted in part;
- the spin limit is 5_000 (about one byte at 115200 baud), which covers a busy
  FIFO without stalling the desktop thread;
- `latest_listing` only parses newline-terminated records, so the line a guest is
  still writing can never be read as a complete listing.

`cargo xtask interactions` went from **31 checks, 1 failed** to **114 checks, 0
failed**. The `log:` line reports zero dropped records and a few dozen bytes
queued for the whole run.

### Work that is now avoided

- `Window::invalidate_glass()` no longer frees the body's surface. It marks the
  body stale and moves its region when the window is still the same size, so a
  drag costs a rebuild rather than an allocation and zeroing of a ~2.8 MB surface
  per window per frame. A resize still reallocates.
- While a pointer grab is live, no body is rebuilt (`SKIP_REBUILD_WHILE_GRABBED`):
  every pointer move invalidates glass, so a body rebuilt now would be discarded
  by the next move. The direct path it falls back to is bit-identical by
  construction.

Controlled A/B on the same harness and scene (46 samples per leg): 133.2 ms →
131.9 ms → 130.5 ms. **The frame-time change is inside this emulator's ±15 %
leg-to-leg spread; it is not a measured speedup.** What changed provably is the
work: no allocation per invalidated body, no material pass per grabbed frame.

### What is left

The drag frame is dominated by pixels that genuinely change: 39 ms of
dock-bound/ghost/snap-preview drawing and 23.6 ms of glass over the swept strips.
The next honest target is the sweep itself — a smaller damaged area per frame —
which only a faster frame or pointer coalescing can produce, not a cache.

Final leg on the committed source (`build/validation/phase18-perf-final.txt`):
drag frame mean median 115.0 ms, p95 134.3 ms, worst 215.5 ms over 46 one-second
windows, with 532,701 damaged pixels per painted frame; session frame median
51.9 ms. Across the three final legs the drag median is 115-133 ms against
157-161 ms for the two pre-change legs, which is the size of the emulator's
leg-to-leg spread, so it is reported as a consistent direction rather than a
precise speedup.

## Phase 19 — what a drag frame actually costs

Same environment as Phase 18 (TCG, 1280x800, 1024 MiB, debug/opt-2 kernel, 128 MiB
disk). Raw evidence in `build/validation/phase19-perf-{a,b,c,d,e,f}.{log,txt}`.

### The paint line now adds up

The Phase 18 `paint:` line left a residue: `windows` (measured by the desktop
around `wm.paint`) was larger than the sum of the stages measured inside it.
Two stages were missing and are now measured, so the parts sum to the whole to
within 0.1 ms on every line:

- `scan` — the window loop outside `Window::paint`: walking the stack and
  allocating a glass body. Measured at **6–10 µs per frame**.
- `setup` — the inside of `Window::paint` the four window stages do not
  describe: the at-rest decision, the visible-piece subtraction, the `Subject`
  setup. Measured at **0.5–2.5 ms per frame**.
- `extra` is now split into the three overlays it covers: a window travelling
  to or from the dock, the picture of a closing window, and the snap preview,
  each with its call count and visible pixels.

The Phase 18 figure of "17.2 ms of remaining window-manager overhead" **does not
exist on this source**. A table that compares one leg's `windows` total with
another leg's sub-stage sums produces such a residue; a single line whose parts
are measured in the same second does not. The window manager's own loop is
microseconds, and everything else is pixels.

New per-frame fields also record how a frame was painted: `rects` (paint calls,
one per damage rectangle) and `damage N rect(s) P px in B px` (the damage, and
its bounding box). Under a real drag the region collapses to **one rectangle per
frame**, so `rects` is 1.0 and the bounding box is the damage.

### The 39 ms "dock-bound/ghost/snap-preview" term is the snap preview

Phase 18 attributed 39.4 ms per drag frame to dock-bound painting, drag ghosts
and the snap preview together. Split apart on the unmodified source (leg A,
46 one-second windows):

| Component | µs/frame |
|---|---:|
| dock-bound windows | 0 |
| closing-window ghosts | 0 |
| snap preview | 40,477 |

It was the preview, at 6–11 draws per second over ~306k visible pixels per
frame. The preview is a half-screen frosted card: `frost_faded` refracts every
pixel of it that the damage covers, at about 130 ns per pixel under TCG, so
40 ms is the honest price of the card while it is up.

### Why the preview was up: the harness was not dragging

The drag phase reported a preview for 45 of its 153 guest seconds, and the newly
logged transitions show why:

```
wm: snap preview Some((Maximize, Rect { x: 0, y: 30, w: 1280, h: 704 }))
wm: snap preview None
... 60 times, once per drag step
```

`Driver::goto` positions a *relative* pointer by parking it at (-4000,-4000),
which the guest clamps to the top-left corner, and travelling from there. In the
middle of a drag that corner is a real pointer position: every step dragged the
window into the corner and back, so the pointer genuinely reached the top edge,
the maximise preview appeared, and the window swept the whole screen before
returning. The measured "drag" was a repeated corner trip.

`Driver::drag_to` now moves a held pointer by its delta, the way a mouse does.
A drag is then a drag: no preview, and the damage is the band the window swept.

### What that correction does to the numbers

This is a change to the **workload**, not to the renderer: the same rendering
code measured under a real drag.

| | corner-park drag (leg A) | real drag (leg F) |
|---|---:|---:|
| drag frame mean, median (µs) | 132,998 (n=46) | 71,605 (n=14) |
| p95 of those window means (µs) | 151,796 | 84,732 |
| worst frame per window, median (µs) | 238,993 | 81,100 |
| damaged pixels per painted frame | 579,280 | 358,947 |
| backdrop (µs/frame) | 10,105 | 1,544 |
| snap preview (µs/frame) | 40,483 | 0 |
| window glass (µs/frame) | 35,775 | 27,312 |
| client content (µs/frame) | 20,351 | 14,570 |
| shell chrome (µs/frame) | 15,803 | 17,792 |

No part of the 133 → 72 ms difference is a rendering speedup. Phase 18's drag
figures (115–133 ms) were measured with the same corner-park trip and should be
read the same way.

### Input latency, measured end to end

Every frame now logs two separate hops, because a fast frame that starts late
still feels slow. Both are on the TSC, never through the serial log:

```
desktop: input: N pointer event(s), M grabbed move(s), K frame(s) presented
  carrying one, pointer->geometry p50 … p95 … max …, geometry->present p50 …
```

- **pointer arrival → window moving**: the interrupt queued the event, the
  desktop took it, the grabbed window's frame changed. p50 **16.8 ms**,
  p95 30.0 ms, worst 29.8 ms (leg F).
- **window moving → pixels on screen**: that frame was painted and copied.
  p50 **62.7 ms**, p95 74.3 ms (leg F).

So input handling is not the bottleneck: the pointer waits ~17 ms to be
honoured and then ~63 ms for the frame that carries it. Motion events are
already coalesced in the input ring (consecutive moves with the same buttons
collapse to the newest position), so a slow frame leaves one obsolete motion
behind, not a backlog; button presses and releases are separate events and are
never folded into a move. No further coalescing was added.

### Experiments that were rejected

1. **One overlay pass and one shell pass per frame** instead of one per damage
   rectangle. Measured 133.0 → **150.3 ms** median (n=45): the per-rectangle
   passes were already clipped to disjoint parts, so a single pass over the
   union covered 28% more preview pixels (392k against 306k per frame) and the
   shell covered a larger box. Reverted.
2. **Precise glass invalidation** — bump only the bodies whose lens region
   overlaps the pixels that changed, instead of every body. 78.9 ms (n=14)
   against 71.6 ms (n=14) under the corrected drag, and 145.2 against 133.0 in
   the old workload: no gain outside this emulator's leg-to-leg spread. The
   coarse invalidation stays.
3. **One pass over the damage's bounding box** when the box is at most 1.5× the
   damage. Removed: it never fired. A drag frame is already one rectangle, and
   the box is only larger than the damage when several disjoint pieces are
   damaged, which is exactly when merging would repaint the screen.

### What a drag frame costs now (leg F)

| Stage | µs/frame |
|---|---:|
| glass (`liquid` over the window bodies) | 27,312 |
| client content | 14,570 |
| shell chrome (dock, panel, toasts, menus, pointer) | 17,792 |
| elevation shadow | 3,782 |
| rim light | 3,596 |
| `Window::paint` setup | 2,490 |
| backdrop | 1,544 |
| occlusion build | 15 |
| window loop (`scan`) | 6 |

The remaining cost is the refraction of the dragged window plus the content and
shell that must be recomposited over it: pixels that genuinely change. Nothing
in this list is drawn twice, and the four window stages now account for the
window pass exactly.

## Phase 20 — where the drag's shell chrome actually goes, and why caching it does not pay

Phase 19 left the drag at 71.6 ms median with `chrome 17.8 ms`, of which nobody
could say how much was the dock, the panel, the icons or the light. Phase 20
split that stage into five timers, fixed the percentile reporting, added a
deliberate snap-preview workload, and then built and measured the shell-layer
cache that the phase brief asked for. The cache was rejected on its numbers.

### Benchmark corrections

1. **p95 could exceed the reported maximum.** `Stats::p95` selected a bucket by
   its *upper* edge, so a straggler in an open bucket reported a percentile
   above the maximum that the same sample set produced. It now clamps the
   bucket's lower edge to the observed maximum, so `p95 <= max` holds for every
   set. Both new legs report p95 equal to max in the phase-20 run.
2. **Chrome is five stages, not one**: `chrome panel`, `chrome dock shadow`,
   `chrome dock glass`, `chrome dock items`, `chrome dock light`, plus
   `overlays`, `drag` and `cursor`. They sum to `chrome`.
3. **A new leg keeps the snap preview up** (drag to the top edge, then jiggle
   the pointer inside the snap zone for ninety steps), reported separately from
   the ordinary drag. The previous harness only *accidentally* triggered the
   preview, while measuring a workload it did not describe.

### The chrome split during a real mid-screen drag (µs/frame, QEMU TCG)

| Sub-stage | µs/frame | Share |
|---|---:|---:|
| dock shadow | 4,607 | 26 % |
| dock glass | 7,208 | 41 % |
| dock items | 3,440 | 20 % |
| dock light | 925 | 5 % |
| panel | 922 | 5 % |
| overlays (toasts, menus) | 6 | — |
| cursor | 53 | — |
| drag preview card | 3 | — |
| **chrome total** | **17,524** | 100 % |

The dock is 90 % of the shell's cost, and it is painted because the dragged
window's elevation shadow reaches into the dock band: the frame damages a
360 k-pixel region, the shadow's lowest rows fall across the top of the dock
band, and the dock therefore refracts that strip — its rim included. The
panel, menus and toasts are essentially free (≈1 ms together).

### The shell layer cache: built, measured, rejected

Design: one kept offscreen surface per shell band (panel, dock), holding the
backdrop copy plus the material — shadow, glass, gloss, separators, buttons —
with a scene key folding the wallpaper, the quality tier, the icon revision and
every window that reaches the band (id, frame, focus, settling, kind, client and
chrome revision). A band is kept whole or not at all: it is rebuilt only when
the repaint's clip contains the whole band, otherwise the band draws directly,
which is what the compositor did before. A repair path damaged an invalid band
at most four times a second so a cold band became warm again.

| Workload (median frame mean per 2 s window) | no layer | layer, eager rebuild | layer, rebuild only on a settled key |
|---|---:|---:|---:|
| real mid-screen drag | **69.5 ms** | 72.2 ms | 81.9 ms |
| chrome during the drag | 16.3 ms | 17.6 ms | 22.5 ms |
| shell hits / rebuilds in the drag phase | — | 3 / 11 | 12 / 2 |

The hit rate went up exactly as designed (12 hits, 2 rebuilds) and the frame got
*slower*, for two reasons that are properties of the workload rather than of the
implementation:

1. The shell is only painted when the shell's band is damaged. When it is not
   damaged it costs nothing at all, so there is nothing for a cache to save. The
   frames where the dock is painted are exactly the frames where a window's
   shadow or a preview reaches it — and on those frames the dock's backdrop has
   usually changed too, so the key misses.
2. When the key misses, the band draws directly, and a rebuild — which must
   cover the whole band to be valid — is two to four times the cost of the strip
   the direct path draws. Two rebuilds in a fourteen-frame phase were enough to
   raise the phase's mean chrome by 6 ms and the median frame by 12 ms.

The layer, its keys, the window and icon revisions, the anchored-canvas helper
and its identity test were all removed again; `ui/shell.rs` no longer exists.

### What did change in the renderer

- **One integer division removed per bezel pixel** (`liquid.rs`): the lens
  profile's `(a << 16) / d` and the shaped blit's edge fade now use
  `scale256(a, recip256(d))`, where `recip256(d) = 2^40 / max(d, 1)` is
  computed once per surface and `scale256(a, m) = ((a << 8) * m) >> 40`.
  The truncation error in `a * 256 / d` is below `a * 256 / 2^40 < 1` for the
  `a <= d <= 255` the two call sites use, so the rounded byte is exactly the
  one the division produced — the result is bit-identical, and the lens and
  shaped-blit inner loops now contain no `div`.
  This is a **structural** reduction: the whole-frame effect is inside the
  leg-to-leg spread (±10 %) and is *not* claimed as a speedup.
- **Dock buttons outside the repaint's clip are no longer laid out**
  (`taskbar.rs`): a cell that does not intersect the damaged area used to have
  its icon, running dot and label measured and drawn against a canvas that
  clipped every pixel away. Measured 3,573 → 3,440 µs/frame, i.e. a small real
  saving rather than a large one; the remaining item cost is inside the cells.

### Snap preview (deliberate workload, QEMU TCG)

| Metric | Value |
|---|---:|
| frame mean per 2 s window, median | 106.7 ms |
| p95 / max of the same set | 107.4 / 107.4 ms |
| worst frame, median | 116.4 ms (max 117.1) |
| preview overlay (`frost_faded` over 1280×704) | 39.4 ms |
| window glass during the leg | 32.4 ms |
| window content during the leg | 16.5 ms |
| shell chrome during the leg | 7.9 ms |

The preview's own material is the single largest item in the leg and it is
rebuilt every frame: the snap animation moves the dragged window under it, so
its sampled backdrop genuinely changes. Reusing it while the pointer is still is
possible and is the next target; it is not done here, because a preview whose
backdrop moved must not draw stale pixels and the lag would be visible.

### Conclusion

The shell chrome is not redundant work. The dock's 11 ms is the refraction of
the strip a dragged window moves across, and the panel's 0.9 ms is drawn only
when the panel is damaged. Caching the shell cannot help, and measured, it hurt.
The remaining drag cost — glass 27.8 ms, content 12.4 ms — is the pixel work
the frame genuinely requires; the next reduction has to come from the lens
arithmetic (a straight-edge specialization that interpolates only the channel
each dispersion tap contributes), not from skipping frames.
