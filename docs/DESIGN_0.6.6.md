# TigerOS 0.6.6 — logging lock scope and honest frame statistics

0.6.6 makes two functional changes and records one measured decision not to
change the allocator. Both changes came from measurement, not from a rewrite.

## 1. Logging: the UART no longer runs under the ring lock

### Before

`log()` built a `Sink` that wrote every byte of every record to COM1 while
holding `kernel-log`. A record is one syscall-gate-sized burst of port writes,
so the ring lock — which `dmesg` and every other logger also needs — was held
for the whole serial transfer. In 0.6.4 the kernel's global worst lock was
`kernel-log` at 1048 µs.

### After

* The record is formatted once into a 256-byte stack buffer.
* The buffer is pushed into the ring under `kernel-log`, then the lock is
  released.
* The bytes are written to the wire under a separate `kernel-wire` lock, never
  while holding the ring lock.
* A record too long for the buffer (21 per boot/test run, e.g. the 357-byte
  desktop layout line) re-formats straight into ring and wire under both locks,
  so nothing is truncated. A truncated record is what broke validation during
  development: `layout line lacks title_h`.

### Measured

Counters reported once at shutdown:

| run | records | bytes | dropped | long | max ring hold | max wire hold |
|-----|---------|-------|---------|------|---------------|---------------|
| 45  | 1363    | 125856| 0       | 21   | 137 µs        | 34931 µs      |
| 46  | 1342    | 124701| 0       | 21   | 2075 µs       | 6755 µs       |

The ring hold is now the memcpy into the 64 KiB ring; the wire hold is the
actual UART transfer and reaches tens of milliseconds when a long record meets a
full FIFO. Two conclusions, both measured:

* The lock that other kernel code and `dmesg` contend on is no longer held
  across the UART. The kernel's worst lock during the desktop workload is now
  the compositor (`lock=gui`, 3.1–5.2 ms), not the logger.
* The interrupt-disabled *window* is unchanged, because the whole system call
  runs with interrupts off regardless of which lock is held. Moving the write
  behind another lock cannot shorten it; only writing fewer bytes can. That is
  why the 0.6.5 deferred-queue design stays rejected — the wire (11.5 KB/s) is
  slower than the boot log rate, so any queue that must preserve every record
  degenerates into the same synchronous write.

## 2. Frame statistics: why the histogram was empty

`gui-bench` presents frames as fast as it can. Two separate defects made the
percentiles meaningless:

1. **Damage coalescing.** Sixty back-to-back presents produced
   `compose_paints=4`: the compositor ran once for many presents, so only one
   composition existed to time.
2. **The preemption filter excluded everything.** `note_frame` counted a
   preempted frame and returned without sampling it. On one CPU a benchmark
   client competes with the compositor, so *every* composition was preempted:
   `compose_paints=75..85 composed=0..1 preempted=75..85`. The histogram could
   never fill, and `frame_p50/p95/p99` were reported from 0–1 samples.

Change shipped:

* `gui_bench` paces presents (32 ms) and measures client cost excluding the
  pacing sleeps. Compositions rise from 4 to 75–85 per mode, which is the
  prerequisite for sampling, and `frames_preempted` is reported so the ratio is
  visible instead of being invisible.

That alone does not produce percentiles: the preemption filter still excludes
all of them (`paints=75 composed=1 preempted=75`), because on one CPU the
benchmark client preempts the compositor every time.

**Attempted and reverted:** sampling preempted frames as well, so the histogram
would fill with wall-clock intervals. The change did not pass the desktop
scenario (`12 checks, 1 failed`) and was reverted rather than shipped on top of
a failing suite. The blocker is therefore unchanged and precise: a frame's
wall-clock interval and its compositor CPU time cannot be separated without
per-task CPU accounting in the compose path. Either that accounting is added,
or the metric is explicitly redefined as a wall-clock interval with the
preempted ratio disclosed — a decision that changes what the number means and
deserves its own validated change.

## 3. `SYS_MEM_ALLOC`: measured, deliberately unchanged

The 0.6.5 analysis stands (per-page zeroing and page-table walk under the
scheduler lock). 0.6.6 adds the workload data that was missing:

`slowest_syscalls_us` during the 16 MiB storage workload reports a worst call of
44 µs, with `ALLOC` (syscall 10) at 10 µs. The millisecond-scale `ALLOC`
figures belong to multi-MiB allocations, where the cost is 4 KiB of zeroing per
page. Batching frame reservations would reduce lock acquisitions but not the
memset, which dominates; a pre-zeroed pool still cannot be accounted in a way
that keeps the `exhaust-test` free-frame invariant. Not changed, with the exact
blocker recorded rather than a speculative rewrite.

## 4. Verification

See the commit and `build/0668-*`, `build/0666-*` for the run logs.
