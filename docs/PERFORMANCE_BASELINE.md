# TigerOS performance baseline — Phases 12–13

This is a measurement record, not a claim that TigerOS is optimized.

## Environment

- Host: Windows desktop, repository at `C:\Users\aawad\Desktop\TigerOS`.
- Emulator: QEMU, **TCG software emulation** (not accelerated, not physical hardware).
- Guest: debug/optimized kernel, 1024 MiB RAM, 1280x800, 128 MiB data disk.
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

The page-specific change is only used where the syscall changes exactly one page and the page-table leaf remains in an existing table. `unmap` does not free page-table frames, so a one-page invalidation cannot leave another address covered by a freed intermediate table. TigerOS does not enable PCID. A CPU running a different address space also reloads CR3 when switching to the changed space.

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
