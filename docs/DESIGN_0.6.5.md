# TigerOS 0.6.5 — memory, logging and concurrency findings

0.6.5 is an investigation release. One experiment (deferred serial output) was
implemented, measured and **reverted** because it broke the validation harness.
Everything else here is measurement and audit. The functional tree is identical
to 0.6.4 (`4712914`).

## 1. `SYS_MEM_ALLOC` — the cause is the loop, not one memset

0.6.4 said the 1.3–1.9 ms came from "zeroing frames under the scheduler lock".
Reading the actual path refines that:

* `process.rs` handles syscall 10 by first-fitting a range in the 64 MiB heap
  window and calling `AddressSpace::map(addr, pages, ..)` while the scheduler
  lock is held.
* `map` walks to the leaf of each page and calls `frames::alloc_zeroed()`.
* `alloc_zeroed` holds the frame allocator lock only for the pop from the free
  set; the 4 KiB `write_bytes` runs **outside** that lock.

So the cost is not one long lock hold inside the allocator. It is, per page,
4 KiB of zeroing plus a three-level page-table walk, all with interrupts
disabled because the whole system call runs under the scheduler lock. One 1 MiB
allocator arena is 256 memsets and 256 walks in a single masked section; a 16 MiB
allocation is 4096 of each. The measured 1.3–1.9 ms is that arithmetic, not a
single slow operation.

Why it was not fixed:

* **Demand-zero paging** would remove the memset from the syscall entirely, but
  TigerOS has no fault-driven page population; that is a new memory subsystem.
* **A pre-zeroed pool** moves the cost but reserves frames the allocator no
  longer reports as free. `exhaust-test` asserts that releasing memory returns
  the free-frame count, so an unaccounted pool would break a real invariant.
* **Releasing the scheduler lock mid-syscall** would let the zeroing run with
  interrupts enabled, but the dispatcher passes `&mut Scheduler` for the whole
  body and no system call currently yields its lock.

Each is a multi-subsystem change. None was shipped unverified.

## 2. Serial logging — implemented, measured, reverted

Confirmed root cause: `log()` writes every byte to COM1 while holding the
`kernel-log` ring lock, inside the system-call gate. At 115200 baud one byte is
about 87 us, so a burst of records is a multi-millisecond masked section.

Implemented design:

* an 8 KiB transmit queue, with `\n` expanded to `\r\n` at enqueue time;
* `serial::try_write_byte`, a single status read plus one port write that returns
  `false` instead of spinning when the transmitter is busy;
* `drain_some`, which writes only while the UART is ready and stops immediately
  otherwise, so no hold waits for the wire;
* a drain in the idle thread and an opportunistic bounded drain in `log()` when
  interrupts were already enabled;
* a synchronous, blocking panic path that flushes the queue first.

**Result: failed.** The desktop suite reported `1 checks, 1 failed` — it timed out
waiting for the `userspace: verified` boot marker, and the serial capture was
truncated to 13.7 KB and 137 records.

Cause: the wire carries about 11.5 KB/s while the boot sequence logs far faster.
The queue therefore overflows almost immediately, and the overflow fallback
writes synchronously to keep every record — now also from interrupt context,
which stalls the guest instead of helping it. Deferring the port does not help
when the producer is permanently faster than the consumer.

Reverted in full: `log.rs`, `serial.rs` and the idle thread are byte-identical to
0.6.4. A correct design needs either counted, lossy dropping (which would break
the harness's marker-based assertions) or a faster transport; neither is
available without changing validation semantics.

## 3. Virtio `Filling` lifecycle — audit

Question from the assignment: can a request abandoned while `Filling` block
recovery forever?

No. A slot can only be left `Filling` if the submitting system call stops
between reserve and publish. That call runs with interrupts disabled and the
kernel is non-preemptive, so no timer tick, process exit or scheduler decision
can interleave inside that window; the copy always completes and publishes or
fails the call. `recover()` therefore sees `Filling` only while a copy is
genuinely in progress, and even then it merely defers this reset — the next
timeout resets. `io_deferred_recoveries` was 0 in every 0.6.4 run.

The residual risk is a *long* memcpy delaying a reset by its duration, not a
permanent block. A dedicated test for reset with many requests in flight still
needs new fault-injection hooks and was not written.

## 4. State of the tree

No functional change from `4712914`. Verified afterwards with the full desktop
suite and the usual gates; see the commit message and `build/0651-*`.
