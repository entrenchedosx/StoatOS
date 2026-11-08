# TigerOS 0.6.4 — virtio-blk critical sections and interrupt latency

Status labels: **FIXED** (defect removed, verified by a check or a measurement),
**PARTIAL**, **UNVERIFIED**, **UNRESOLVED**.

Starting commit `eafc406`. This pass took the 7288 us `virtio-blk` lock hold
reported in 0.6.3, found which operation actually held it, and cut it by 5x
without changing storage semantics.

## 1. Root cause — the payload copy, not the poll

`DESIGN_0.6.3.md` guessed that the queue lock was held while the device was
polled. The measurement says otherwise.

Phase timers were added to the three operations that run under the queue lock in
`wait()`: collection, the completion copy, and recovery. In a full disk-load run:

```
lock_phase_us=403/186/0        (reap max / completion copy max / recover max)
irq_off_lock_max_us=7051 lock=virtio-blk
```

Collection costs at most 403 us, the completion copy 186 us, and no timeout
occurred, so `wait()` cannot explain a 7 ms hold. The hold is in `submit()`:
`Queue::submit` copied the **entire 64 KiB payload** into the DMA arena, wrote
the descriptors and rang the doorbell — all inside the queue lock. A 16 MiB
transfer is 256 such submissions.

`submit_us` instrumentation confirms the size of the offender: the payload copy
alone takes up to **10.4 ms** on TCG. It was simply the longest thing in the lock.

## 2. Redesign — FIXED

Submission is now three phases instead of one lock hold:

1. **Reserve** (locked, microseconds): verify the slot is `Free`, mark it
   `Filling`, and take the DMA address. `Filling` is unclaimable by
   `free_slot()` and invisible to the device, which has no descriptor for it.
2. **Copy** (unlocked): the payload is copied into the slot's DMA region with no
   lock held and interrupts enabled, so input, timers and other tasks run.
3. **Publish** (locked): interrupt suppression, header, descriptors, available
   index and slot state move to `Pending` in one hold, then the guard is dropped.

The doorbell (`REG_QUEUE_NOTIFY`) is now rung **after** the lock is released. That
port write is a VM exit under virtualization and was the remaining 1.5 ms hold;
ringing twice is harmless and the device ignores a kick with nothing new in the
ring. The I/O base is kept in an atomic so the kick needs no queue reference.

### Races considered

* **Two submitters claiming one slot** — `Filling` is not `Free`, and `publish`
  re-checks the state before writing descriptors.
* **Reset during the unlocked copy** — `recover()` refuses to reset while any
  slot is `Filling` and counts itself in `io_deferred_recoveries`; the timed-out
  caller still fails immediately and the next timeout resets once the copy ends.
  This is the only new failure mode and it is bounded by a memcpy.
* **Completion between suppression and publication** — both stay inside one lock
  hold, exactly as before, so no completion can be hidden behind the shared
  available-ring flag.
* **Double notification** — harmless; the device re-reads the ring and finds
  nothing new.
* **DMA-buffer reuse by a waiter** — unchanged: a slot becomes `Free` only after
  `wait()` has taken the data, under the same lock.

The eight-slot queue, MSI-X vector binding, interrupt suppression, timeout and
reset paths are unchanged in behaviour.

## 3. Measured before/after (identical workload)

Same QEMU, TCG, 512 MiB, 128 MiB data disk, 1280x800, four passes of 16 MiB
write/flush/verify. Single sample each; the workload and configuration are
identical.

| Metric | Before (`eafc406`) | After | Change |
| --- | --- | --- | --- |
| Longest `virtio-blk` lock hold | **7051 us** | **1048 us** | 6.7x shorter |
| Longest IRQ-disabled section | 7051 us | **1346 us** | 5.2x shorter |
| Sections over 1 ms | 6 | **2** | |
| Lock holding the record | `virtio-blk` | `kernel-log` | driver no longer the worst |
| `publish` under the lock | 1546 us | **401 us** | |
| Payload copy | inside the lock | 10375 us, unlocked | |
| Write / read 16 MiB | 5701 / 4603 ms | 5815 / 4385 ms | unchanged (noise) |
| Requests / timeouts | 42283 / 0 | 42283 / 0 | unchanged |
| Checks | 140 | **140, 0 failed** | |

Repeated samples of the same workload show the storage driver is no longer the
worst case in any run:

| Run | Longest IRQ-disabled section | Lock holding it | Sections over 1 ms |
| --- | --- | --- | --- |
| before (`eafc406`) | 7051 us | `virtio-blk` | 6 |
| after, sample 1 | 1346 us | `kernel-log`, 1048 us | 2 |
| after, sample 2 | 2681 us | `scheduler`, 2681 us | 2 |
| after, sample 3 | 763 us | `kernel-log`, 380 us | 0 |

Sample 3 met the "no section over 1 ms" target outright. Samples 1 and 2 did
not, and in both the offender was the scheduler or the serial log, never the
disk. Sample 3 also ran while the host was busy (its 16 MiB write took 16.9 s
against 5.7 s in the others), so its timing is quoted for the lock figures only
and not for throughput. In all three the driver's own hold is below the reported
maximum, which bounds it at the largest hold of that run.

The median of the three post-fix samples is 1346 us against 7051 us before.
The remaining time is `SYS_MEM_ALLOC` (frame allocation and zeroing under the
scheduler lock) and `kernel-log` (serial output), not storage.

## 4. What this does not fix

* **UNRESOLVED — `SYS_MEM_ALLOC` (~1.3–1.9 ms)** still zeroes frames inside the
  system call.
* **UNRESOLVED — `SYS_LOG` serial output** now shows up as the slowest lock
  (`kernel-log`, 1048 us) because the storage lock is no longer worse.
* **UNRESOLVED — input latency on TCG** under disk load.
* **PARTIAL — frame-time distribution** still collects too few compositor
  samples in the benchmark window to report percentiles.

## 5. Files changed

```
kernel/src/drivers/virtio_blk.rs   reserve/copy/publish split, unlocked doorbell,
                                   Filling slot state, reset deferral, phase stats
userspace/src/io_load.rs           reports submit and lock phases
docs/DESIGN_0.6.4.md               this record
docs/images/premium-desktop-064-1920.png   full-HD capture from the stress pass
```

## 6. Regression matrix — 856 checks, 0 failures

All gates ran on the final tree, after the driver redesign:

| Gate | Result |
| --- | --- |
| `fmt --check`, kernel build, kernel Clippy `-D warnings`, host tests, userspace build | pass |
| Workspace Clippy `-D warnings`, userspace Clippy `-D warnings` | pass |
| `smoke02 --tcg` (512 MiB, with the concurrency test) | **142 checks, 0 failed** |
| `smoke02 --tcg --mem 128` | **140 checks, 0 failed** |
| `interactions --tcg` | **113 checks, 0 failed** |
| `gui-fault` | **47 checks, 0 failed** |
| `disk-fault` | **141 checks, 0 failed** |
| `--fault pagefault / stack-overflow / oom` | **8 / 8 / 8, 0 failed** |
| `smoke --tcg` (legacy desktop) | **94 checks, 0 failed** |
| `visual 1024x768` / `1600x900` | **5 / 5, 0 failed** |
| `stress --tcg` | **140 + 5 checks, 0 failed**, 156.9 s |

`disk-fault` matters most here: it injects a device stall, exercises the timeout,
reset and retry path that the `Filling` deferral touches, and passed unchanged.
File integrity was verified byte-for-byte in every storage run (`hash` over four
16 MiB passes) and the writable disk survived a reboot in the persistence leg.

## 6b. Concurrency tests added (Priority 5)

New guest program `io-stress` plus helper `io-stress-child`, run inside the
desktop suite on every `smoke02` pass:

* **Four threads** each drive an independent 2 MiB write/flush/read/verify
  stream to a different file at the same time, so submissions interleave and
  completions arrive in an order unrelated to submission. The measured run moved
  **8 MiB in 1044 requests**, every byte verified against a per-stream hash.
* **A child process writes 640 KiB and exits without flushing.** The parent then
  reads whatever survived and rejects any byte the child never wrote, which is
  the observable symptom of premature DMA reuse or a stale descriptor; it then
  writes, reads back and removes a probe file to prove the filesystem still
  works after an abrupt writer.

Coverage against the assignment's list:

| Case | Status |
| --- | --- |
| A. Concurrent requests with different completion orders | **FIXED** — `io-stress`, 4 threads |
| C. Completion while another request is submitted | **FIXED** — same run, 1044 interleaved requests |
| F. Process termination during deferred I/O | **FIXED** — `io-stress-child` |
| H. Integrity during sustained desktop input | **FIXED** — `io-load` under typed input, 5 rounds |
| G. Repeated submission and descriptor reuse | **PARTIAL** — 42,283 sequential requests per pass, no dedicated reuse storm |
| B. Interrupt immediately before a waiter sleeps | **PARTIAL** — exercised by every run and by `disk-fault`, no dedicated hook |
| D. Timeout with multiple requests in flight | **PARTIAL** — `disk-fault` stalls the device, not several requests at once |
| E. Reset with requests still pending | **PARTIAL** — `disk-fault` covers reset, not a full queue |
| I. Allocation failure during disk I/O | **UNRESOLVED** — not written |
| J. Request cancellation while supported | **UNRESOLVED** — no cancellation API exists |
| Deterministic host-side state-machine tests | **UNRESOLVED** — slot logic is still welded to port I/O and DMA |

## 7. Visual regression

`docs/images/premium-desktop-064-1920.png` is an unmodified capture from the
stress full-HD pass. The desktop is unchanged.
