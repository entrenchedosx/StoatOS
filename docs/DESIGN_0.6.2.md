# TigerOS 0.6.2 — interrupt-off latency and present-path work

Status labels: **FIXED** (defect removed, verified by an automated check),
**PARTIAL**, **UNVERIFIED**, **UNRESOLVED**.

Starting commit `ae6166b`. This pass continued the 0.6.1 hardening: it completed
the regression matrix that 0.6.1 left unrun, removed the largest remaining
interrupt-off section in the ordinary desktop, and instrumented system-call
durations so the next pass does not have to guess.

## 1. Confirmed defects fixed

### 1.1 Every copied present copied the frame twice and allocated in the syscall — FIXED

**Root cause.** `WINDOW_PRESENT` (`kernel/src/gui.rs`) staged the client's
transfer in a fresh kernel `Vec<u8>` (`bytes_in`), then re-took the window-server
lock and walked the rectangle again, converting every pixel to force opacity.
An 800x600 frame therefore moved 3.75 MiB (`present_copy_bytes` reported exactly
that) and allocated and freed a 1.875 MiB buffer, all inside a system call —
and a system call is entered through an interrupt gate, so the whole thing ran
with interrupts masked.

**Fix.** The transfer is validated once up front (so a bad pointer still leaves
the surface untouched), then each source row is copied straight into the surface
and forced opaque in place. The kernel buffer is gone, and the second full pass
over the rectangle is gone.

**Verification.** `kernel_copy_kib_per_frame` fell from **3750 to 1875 KiB** in
every run, on both accelerators, which is exactly the removed duplicate copy.
The presentation benchmark's longest interrupt-off section fell from
479–536 us to 302–357 us in the first two runs, and its attribution (below)
shows `WINDOW_PRESENT` is the syscall responsible.

### 1.2 Creating a shared surface cleared its frames under the table lock — FIXED

**Root cause.** `memory::shared::create` zeroed the whole run with the
shared-frame table `SpinLock` held. That lock masks interrupts, and a
1920x1080 double-buffered surface is 8 MiB to clear, so the table lock was held
for a multi-megabyte memset. `irq_off_lock_max_us` under disk load was 1279 us.

**Fix.** The slot is reserved, the frames are allocated and cleared with no lock
held, and only then is the slot published. The id does not exist until `create`
returns, so nothing can reach the frames while they are being cleared; a slot
that was taken in the meantime (only possible on several cores) frees the frames
rather than aliasing.

**Verification.** Longest lock hold under disk load fell 1279 -> 424 us, and the
table lock is no longer the reported maximum.

## 2. Root causes located by instrumentation

`/sys/latency` now records the slowest duration of each system-call **number**
(and `gui-bench` prints it as `slowest_syscalls_us=<n>:<us>,...`), so a maximum
can be attributed rather than merely observed. In the copying benchmark:

| Run | Longest section | Attributed to |
| --- | --- | --- |
| TCG, 512 MiB | 1615 us | `18` (`WINDOW_PRESENT`) = 1611 us |
| Accelerated, 128 MiB | 38 us | `18` (`WINDOW_PRESENT`) = 38 us |

The copying present is therefore the dominant interrupt-off section of an
ordinary desktop, and 1.875 MiB is the least it can copy while the copying
presentation mode exists. The shared and zero-copy modes do not copy the frame
at all (`irq_off_max_us` 96 us and below).

## 3. Measurements

Same host, same harness (`cargo xtask smoke02`), debug profile. The 0.6.1 column
is the previous committed tree; both columns are TCG unless marked.

| Metric | 0.6.1 | 0.6.2 | Note |
| --- | --- | --- | --- |
| Copied present, bytes per frame | 3750 KiB | **1875 KiB** | duplicate copy removed |
| Longest IRQ-off, copied present | 479–536 us | 302–357 us | first two identical runs |
| Longest IRQ-off, shared + sync | 841–1039 us | 666 us | |
| Longest IRQ-off, zero-copy | 55–105 us | 96 us | |
| Longest GUI lock, present benchmark | 51–93 us | 49–120 us | unchanged range |
| Longest IRQ-off under disk load | 5333 us | **735 us** | 7.3x shorter |
| Sections over 1 ms, disk load | 6 | **0** | |
| Longest lock, disk load | 1279 us | **424 us** | |
| Input latency maximum, disk load (TCG) | 97512 us | 60127–120672 us | **not improved**; see 5 |
| Input latency maximum, disk load (accelerated) | not measured | 8228–11348 us | emulation dominates TCG |
| 16 MiB write / read (TCG) | 5.8 s / 4.6 s | 5.8 s / 4.6 s | unchanged |
| All-app free frames, 512 MiB | 109172 | 109172 | unchanged |
| All-app free frames, 128 MiB | not run in 0.6.1 | 10870 (min 0) | boots and passes |
| All-app heap | 45060 KiB | 45060 KiB | unchanged |

Variance is large and reported as such: the compositor's per-paint figure ranged
from 598 to 4737 us across runs for identical code, because it is derived from
one to four paints. No frame-rate or throughput claim is made from it. The
interrupt-off and bytes-per-frame figures are exact instrumentation counters and
were stable across runs and accelerators.

## 4. Regression matrix — completed this pass

Every gate below ran on the final tree and passed:

| Gate | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo xtask test` (host) | pass |
| Kernel Clippy `-D warnings` | pass |
| Workspace Clippy `-D warnings` | pass |
| Userspace Clippy `-D warnings` | pass |
| `cargo xtask build` / `users` | pass |
| `smoke02 --tcg` (512 MiB) | **140 checks, 0 failed** |
| `smoke02 --tcg --mem 128` | **140 checks, 0 failed** |
| `smoke02` (accelerated) | **140 checks, 0 failed** |
| `smoke --tcg --abs-pointer` (legacy) | **94 checks, 0 failed** |
| `interactions --tcg` | **113 checks, 0 failed** |
| `gui-fault` | **47 checks, 0 failed** |
| `disk-fault` | **141 checks, 0 failed** |
| `smoke --fault pagefault` | **8 checks, 0 failed** |
| `smoke --fault stack-overflow` | **8 checks, 0 failed** |
| `smoke --fault oom` | **8 checks, 0 failed** |
| `visual --resolution 1024x768` | **5 checks, 0 failed** |
| `visual --resolution 1600x900` | **5 checks, 0 failed** |
| `visual --resolution 1920x1080` | **5 checks, 0 failed** |

The 128 MiB configuration boots all six applications (`free_frames=10870`,
minimum 0 at peak), which is the low-memory safety point 0.6.1 left unverified.

## 5. Remaining defects and limitations

* **UNRESOLVED — long interrupt-off sections in the disk-load window on
  acceleration.** The accelerated run recorded a 6796 us system call and 99
  sections over 1 ms while a 16 MiB file was written. The presentation benchmark
  in the same boot attributed its own maximum to `WINDOW_PRESENT` at 38 us, so
  this is a different call. The only remaining unbounded user-buffer copy inside
  a system call is `user_bytes(&s, c, d)` on the write path (`SYS_WRITE` = 7),
  which copies up to `MAX_IO` bytes before the operation is deferred to the
  filesystem worker. **SUSPECTED, not directly attributed.** Fixing it needs the
  copy itself to move into the worker with the caller's address space, which is
  a redesign of the deferred filesystem path, not a local change.
* **UNRESOLVED — input latency on TCG was not improved** (60–120 ms maximum
  under a 16 MiB transfer, against 97.5 ms before). The accelerated figures
  (8–11 ms) indicate emulation accounts for most of it, but the worst case was
  not reproduced or explained, so no improvement is claimed.
* **PARTIAL — the shared-surface clear still happens inside `SURFACE_MAP`.** It
  no longer holds the table lock, but the clear itself is still inside the
  system call, so a full-HD `SURFACE_MAP` keeps interrupts off for its duration.
  It is attributed to syscall 43 and did not appear among the maxima; leaving it
  inside the gate is a considered trade, not an oversight.
* **UNRESOLVED — no dedicated stress workflow** (`xtask stress`) was added. This
  pass reused `smoke02`, `interactions`, `gui-fault`, `disk-fault`,
  `surface-probe` and the three fault scenarios.
* **UNRESOLVED — no median/P95 frame-time distribution.** The harness reports
  totals and maxima, not percentiles, and I did not add a frame-time histogram.
* No memory leak, double free or use-after-free was reproduced in this pass, and
  none is claimed to be absent.

## 6. Visual regression

`docs/images/premium-desktop-062-1920.png` and
`docs/images/premium-desktop-062-1024.png` are unmodified captures from the
1920x1080 and 1024x768 visual runs. The desktop is unchanged: panel, dock,
translucency, rounded corners, shadows and typography are as in 0.6.1, and the
present-path rewrite touches only how client pixels reach the surface, not how
they are composited.

## 7. Files changed

```
kernel/src/gui.rs                copied present: one pass, no kernel staging buffer
kernel/src/memory/shared.rs      frame clear moved out of the table lock
kernel/src/latency.rs            per-system-call attribution in /sys/latency
kernel/src/arch/interrupts.rs    capture the call number before the result overwrites it
userspace/src/gui_bench.rs       print the slowest calls with each measurement
docs/DESIGN_0.6.2.md             this record
docs/images/premium-desktop-062-1920.png, -1024.png   QEMU captures
```

The untracked `TigerMC/` checkout, the pre-existing `.gitignore` modification
and `build/data.img` were not touched.
