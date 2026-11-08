# TigerOS 0.6.3 — system-call attribution, frame metrics and stress

Status labels: **FIXED** (defect removed, verified by a check), **PARTIAL**,
**UNVERIFIED**, **UNRESOLVED**.

Starting commit `6e61eda`. This pass answered the open question of 0.6.2 — what
the 6796 us "system call" under disk load actually was — and it was not what the
last report guessed.

## 1. Root cause of the 6.8 ms system call — FIXED (it was the measurement)

`process::syscall` calls `s.switch(frame, false)` for every deferred or sleeping
call. The interrupt handler timed the call around that function, so the recorded
duration was *kernel work plus the entire time the task sat switched out*, and
the wait was counted as time with interrupts masked. Every filesystem call, every
`sleep`, every futex wait inflated the figure.

**Evidence.** The rewritten timer stops at the switch. In the same accelerated
workload the previous 6796 us disappeared and the interval's maximum became
5449 us attributed to `SYS_LOG` (1) — a call that had never been a suspect — with
`SURFACE_PRESENT` (44) at 223 us and `write_at` (35) at 58 us. The write-path copy
theory in `DESIGN_0.6.2.md` is therefore **disproved**: `SYS_WRITE_AT`'s 64 KiB
copy costs tens of microseconds, not milliseconds.

What the fix changes:

* `latency::note_span(section, started, ended)` records an explicit end.
* `latency::note_syscall(number, started, ended, pid, argument)`.
* `process::syscall(frame, started, number)` captures `ended` **before**
  `s.switch`, and passes the caller's pid and the fourth argument, which the
  dispatcher knows and a global would lose once another task ran.

## 2. Attribution — FIXED

`/sys/latency` now reports, per call number, the longest duration together with
the pid and the length argument of the call that set it, plus how many calls of
that number exceeded 250 us and which numbers did so most often. Bounded static
arrays; no allocation, no lock, no printing on the hot path.

```
slowest_syscalls_us=35:1715:pid65:arg0,10:1527:pid65:arg0,44:761:pid7:arg0,1:536:pid65:arg0
slow_syscalls_over_250us_total=104
lock=virtio-blk
```

## 3. What the instrumentation found — real, not fixed

These are the actual interrupt-off costs in the disk-load window (TCG, final
tree). Each is masked time from a different source, and none of them is the
copy path.

| Source | Longest seen | Cause |
| --- | --- | --- |
| `virtio-blk` spin lock | **7288 us** | the queue lock is held across device polling; each status read is port I/O, which under virtualization is a VM exit |
| `SYS_WRITE_AT` (35) | 1715 us | 64 KiB validation and copy inside the gate |
| `SYS_MEM_ALLOC` (10) | 1527 us | frame allocation and zeroing inside the gate |
| `SYS_LOG` (1) | 536–5449 us | serial port I/O per byte, synchronous, inside the gate |
| `SURFACE_PRESENT` (44) | 761 us | shared-buffer retire copy |

**UNRESOLVED.** The largest single item is the `virtio-blk` lock, and it is the
one that most deserves the next pass: the queue guard must not be held while the
device is polled. Moving the poll out of the guard changes driver concurrency and
the timeout/reset path, which `disk-fault` exercises, so it was not attempted
without the time to verify it.

**UNRESOLVED.** `SYS_LOG` writing COM1 synchronously costs up to 5.4 ms under
WHPX. Deferring the serial write to the idle thread was rejected as a fix: it
moves the port I/O behind the same interrupt mask rather than shortening it, and
would delay the log lines the validation harness reads.

## 4. Frame-time metrics — PARTIAL

The desktop frame loop now times each frame from taking the damage list to the
pixels being in the framebuffer (`latency::note_frame`), into a 64-bucket
histogram, reported as `frames`, `frame_mean_us`, `frame_p50_us`, `frame_p95_us`,
`frame_p99_us`, `frame_max_us`.

A frame sample is **discarded if a context switch happened during it**
(`process::context_switches()` compared before and after). Without that, the
distribution was meaningless: every sample read exactly 16000 us, one timer
quantum — the desktop had simply been preempted mid-frame, which is the same
class of error as §1 and was caught by looking at the first results.

After the correction the benchmark window contains only 0–1 compositor frames per
mode (e.g. `frames=1 frame_p50_us=750 frame_max_us=570`), which is too few for a
percentile to mean anything. **No p50/P95 is claimed.** The instrumentation is in
place and correct; the benchmark needs to drive sustained damage before the
distribution is reportable.

## 5. `cargo xtask stress` — FIXED

New command:

```
cargo xtask stress [--mem <MiB>] [--tcg]
```

Two real guest runs, one QEMU at a time so no writable disk is shared:

1. the graphical suite — 16 MiB sustained I/O with continuous typing, window
   switching and pointer motion; memory, process-table and surface exhaustion and
   recovery; client flooding; clipboard and drag paths;
2. a 1920x1080 visual pass — the largest surface allocation and teardown the
   desktop performs.

Verified: `[stress] PASS: both steps completed in 158.8s`, with 140/140 checks in
step 1 and 5/5 in step 2.

This is deliberately a composition of existing, unweakened scenarios rather than
a new scripted guest. Coverage it does **not** add — process termination during
deferred I/O, rapid move/resize churn, a multi-minute idle soak — is
**UNRESOLVED**.

## 6. Measurements, final tree

| Metric | Result |
| --- | --- |
| `smoke02 --tcg` (512 MiB) | **140 checks, 0 failed** |
| `smoke02 --tcg --mem 128` | **140 checks, 0 failed** |
| `smoke02` (accelerated) | **140 checks, 0 failed** |
| `stress --tcg` | **PASS** (140 + 5 checks) |
| `interactions --tcg` | **113 checks, 0 failed** |
| `gui-fault` | **47 checks, 0 failed** |
| `disk-fault` | **141 checks, 0 failed** |
| `--fault pagefault / stack-overflow / oom` | **8 / 8 / 8 checks, 0 failed** |
| Copied present, bytes per frame | 1875 KiB (unchanged from 0.6.2) |
| `WINDOW_PRESENT` longest | 37–119 us zero-copy, 310–339 us copied |
| Longest IRQ-off, disk load | 7288 us (`virtio-blk` lock), `sections_over_1ms=6` |
| Input latency, disk load (TCG) | 100–103 ms maximum, 154 events |
| Storage throughput | 16 MiB written/read, 42283 requests, unchanged |

The long disk-load figures reproduce 0.6.2's worst TCG run (5333 us / 6 sections)
rather than its best (735 us / 0). Run-to-run spread on this host is large enough
that only the per-source attribution, not the single worst number, is comparable.

## 7. Visual regression

`docs/images/premium-desktop-063-1920.png` is an unmodified capture from the
stress full-HD pass. The desktop is unchanged: panel, dock, translucency, rounded
corners, shadows and typography as in 0.6.2.

## 8. Files changed

```
kernel/src/latency.rs            span-based timing, per-call pid/arg, slow-call
                                 counts, frame histogram, preemption flag
kernel/src/process.rs            syscall takes started/number, notes before the
                                 switch, context-switch counter
kernel/src/arch/interrupts.rs    dispatch passes the call identity through
kernel/src/main.rs               frames timed with the TSC and sampled only when
                                 uninterrupted
userspace/src/io_load.rs         reports the attribution and lock name
userspace/src/gui_bench.rs       reports the frame distribution
xtask/src/stress.rs              new stress orchestrator
xtask/src/main.rs                registers `stress`
xtask/src/scenario02.rs          evidence line carries attribution
docs/DESIGN_0.6.3.md             this record
docs/images/premium-desktop-063-1920.png
```

`TigerMC/`, the pre-existing `.gitignore` change and `build/data.img` were not
touched.
