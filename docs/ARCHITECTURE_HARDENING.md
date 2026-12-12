# StoatOS Architecture Hardening

Status: **in progress**. This is a working ledger, not a claim that the
architectural maturity mission is complete. Every closed item below has a
reproduction or a code-level invariant and a completed check; open items say so
explicitly.

Baseline commit: `f6a0399` (`stoatwin: give every Windows thread its own TEB and
TLS blocks`). Unrelated browser work in the tree is not part of this ledger.

**Current status (12 December 2026):** the ledger is historical. The product
desktop applications now run in Ring 3 (`userspace/`); the installer and
Security Tools remain kernel-hosted trusted services. [STATUS.md](STATUS.md)
owns current capability.

## Priority key

- **P0** correctness or memory safety; blocks general SMP.
- **P1** isolation, maintainability or hardware validation.
- **P2** defence in depth.

## P0 — SMP correctness

### H-001: deferred frames used the wrong shootdown epoch (fixed)

**Finding.** `frames::reclaim_deferred()` completed a shootdown and then called
`drain(tlb_epoch())`. `tlb_epoch()` is the *current global* sequence, not the
sequence of the barrier that just completed. A concurrent publisher can advance
that sequence before its remote NMIs have been acknowledged. The older reclaim
could then drain a frame queued under the newer sequence and return it to the
allocator while another CPU still had a translation for it. That is exactly the
cross-process use-after-free/corruption class the deferred-frame quarantine is
meant to prevent.

**Fix.** `arch::smp::shootdown_epoch()` returns `(acknowledged, completed_sequence)`;
`shootdown()` remains the acknowledgement-only wrapper. Deferred reclamation
drains against the completed sequence, never the global current epoch. A frame
queued by a later publisher is therefore retained until that publisher's own
barrier has completed. See `kernel/src/arch/smp.rs` and
`kernel/src/memory/frames.rs`.

**Evidence.** The 2-, 4- and 8-vCPU user workloads pass, including 2,400
allocate/write/verify/release rounds per boot, cross-CPU COW, and 40 concurrent
process-group teardowns. The full gate result is recorded below. This is a
code-level root cause with stress coverage; no deterministic pre-fix corruption
reproducer exists, so the historical TIG-SEC-002 incident is not retroactively
attributed to this one race.

### H-002: `mremap` moved PTEs without publishing a TLB epoch (fixed)

**Finding.** The move path in `AddressSpace::mremap()` rewrote source and
destination leaves and flushed only the local CPU. It did not call
`mark_tlb_dirty()`. The syscall number is 123, but the post-syscall barrier list
was `15 | 43..=45 | 90..=92 | 111`, so a successful `mremap` did not even take
the synchronous barrier. Other CPUs could retain the old translations until an
unrelated barrier happened. The rollback path after a partial move had the same
gap.

**Fix.** `mark_tlb_dirty()` is published after the destination VMA is reserved
and before the first leaf moves, covering both a successful move and the
rollback path. Syscall 123 is now in the synchronous barrier list, and any
`mremap` attempt is treated as a mapping change because a failed call may still
have installed and rolled back leaves. See `kernel/src/memory/user.rs` and
`kernel/src/process.rs`.

### H-003: failed mapping calls published unvalidated addresses (fixed)

**Finding.** Every `mprotect`, `munmap` or `madvise` call with `length == 4096`
took the single-page post-syscall barrier, even when validation failed. The
barrier published the raw user `rdi`. `INVLPG` treats a non-canonical operand as
a no-op on Intel, but that behaviour is not uniform across x86 implementations,
and a failed call never needs a revocation. A pure `madvise` hint also took the
barrier although it changes no leaf. At minimum this lets an unprivileged
process request gratuitous remote invalidations.

**Fix.** The barrier is now gated on the operation actually changing a mapping:
successful `mprotect`/`munmap`/`mmap`, any `mremap` attempt, and only
`MADV_DONTNEED` for `madvise`. Only a lower-half canonical successful
single-page address is published; anything else takes the full-address-space
flush. `flush_local()` and the NMI handler also reject non-canonical operands
defensively.

**Regression.** `smp-mem-test` now checks that `mprotect`, `munmap` and
`MADV_DONTNEED` reject a non-canonical address and that a pure `MADV_NORMAL`
call returns without fault or hang. The fixture does not count IPIs, so it is a
validation/liveness regression, not proof that the barrier was skipped in the
old build.

### H-004: eight-vCPU coverage (fixed)

The SMP gate previously stopped at four vCPUs although `MAX_CPUS` is 8. A
`q35-smp8-user` variant now boots eight CPUs with eight configured processors,
requires all seven APs to acknowledge a real TLB broadcast, and runs the same
Ring 3, allocator, COW and teardown workloads. The `smp` and `security` gate
lists include it.

### H-005: a preemptible publisher could leak its per-CPU barrier state (fixed)

**Finding.** The eight-vCPU log contained repeated `live TLB barrier after
syscall 15 ... only 0/7 AP(s) acknowledged` warnings, all on CPU 0. They were
not NMI delivery failures. `housekeeping()` runs with maskable interrupts
enabled and calls `shootdown()` to invalidate a dying address space. A timer
could preempt the publisher inside that section, leaving `TLB_ACTIVE[0]` and the
publisher lock owned by the suspended desktop task. A later CPU-0 syscall then
saw the active flag, returned zero acknowledgements, and continued with a
revocation that had not been synchronised. The outer task eventually resumed,
but the inner syscall had already returned to Ring 3.

**Fix.** `shootdown_epoch()` saves the caller's interrupt state, masks maskable
interrupts for the publisher critical section, and restores the exact prior
state with an RAII guard on every return path. NMI remains available for the
remote acknowledgement path; only scheduler preemption is excluded. A gate
check now fails any boot that reports an incomplete TLB barrier, so this class
cannot hide behind an otherwise green matrix again.

**Evidence.** The same eight-vCPU workload went from repeated `live TLB
barrier` warnings to zero after the guard. The final gate adds an explicit
`TLB barrier completion` check and reports `0 incomplete barrier(s)`. The
diagnostic field remains in the warning so a future nested publisher is
immediately visible.

## P0 — panic audit

Status: **re-audited against the current HEAD; complete for the production
kernel and the in-tree crates linked into it**. The prior pass recorded 331
panic-capable sites and classified 0 as reachable. This pass treated that ledger
as an untrusted claim and re-read the highest-risk source paths. It confirms
that no panic macro is directly reachable from an unprivileged syscall,
malformed ABI record, on-disk image or normal device completion, but it does
**not** confirm that every unsafe device arithmetic path was safe: two
device-controlled MMIO window checks were missing and could drive volatile
accesses outside the mapped BAR. Those are fixed below, with a boot regression
and host boundary tests. A third avoidable `expect` in trace waiting was also
removed. The earlier gate hole remains closed: the hardware matrix fails unless
`panic-safety probes PASS ...` is present.

This is a classified result, not a blanket replacement. Fatal boot, scheduler,
lock-ordering and integrity invariants remain fatal, because returning an error
there would hide the loss of a memory-safety property rather than recover from
it. The 0-reachable classification applies to the scanned panic macros; the
separate indexing/arithmetic review is recorded below and is now explicitly
required to include unchecked MMIO offsets used by `unsafe` driver code.

### Scope and method

The inventory covers `kernel/src` plus every in-tree crate linked into the
kernel image: `stoat-protocol`, `stoat-elf`, `stoat-fd`, `stoat-gfx`,
`stoat-input`, `stoat-vfs`, `stoat-pkg` and `stoat-util`. The product build is
`cargo xtask build`; legacy in-kernel browser files behind `legacy-desktop` are
listed separately and are not part of that build.

`tools/panic_inventory.py` strips `#[cfg(test)]` modules and functions, scans
for `unwrap`, `expect`, `panic!`, `unreachable!`, `todo!`, `assert!`,
`assert_eq!`, `assert_ne!` and `debug_assert*!`, and writes
`build/panic_inventory.json`. The ledger below is generated from that JSON, so
the classification is reproducible rather than a one-off reading.

Counts at this HEAD:

| Class | Sites | Meaning |
| --- | ---: | --- |
| Reachable from externally controlled input or ordinary user state | **0** | None found after the re-audit. This counts panic macros only; the two MMIO bounds gaps were repaired as unsafe arithmetic findings, not reclassified as panic sites. |
| Justified fatal invariant | **208** | Boot prerequisites, lock/deadlock detection, scheduler owner checks and explicit API contracts; continuing would violate a memory-safety or lifecycle invariant. One `TRACE_WAIT` `expect` was removed and the new boot bounds assertion was added, keeping the total at 331. |
| Self-test-only | **116** | Boot self-tests in `memory/selftest.rs`, `process/local.rs::selftest`, `drivers::bounds::selftest` and `kernel_thread_selftest`; failure is intentionally fatal and is itself the test result. |
| Excluded from the product build | **7** | Legacy in-kernel browser behind `legacy-desktop`; product StoatBrowser is Ring 3. |
| **Total** | **331** | |

The sizeable number of justified sites is expected in a kernel: allocation and
paging have no recovery context during early boot, and a scheduler or lock
invariant failure is not a recoverable syscall failure. The relevant question
is reachability, recorded per site in the appendix.

The macro scan is backed by a separate indexing/arithmetic review, because a
panic-capable `slice[index]`, `copy_from_slice`, division or shift has no macro
site to count. The review covered syscall decoders and `validate`/`copy_in`
range checks, ELF segment loading and image patching, page-table range
arithmetic (including COW, file-backed, shared mappings and `mremap` overlap),
network and socket control-message lengths, virtio-net/AHCI/NVMe/xHCI queue
indices and report lengths, and VFS/archive/snapshot bounds. User-derived
lengths are checked before allocation, slicing or page-table walking; the
remaining fixed-width decoders use an exact-size copy followed by a fixed
conversion. This is a source review plus negative probing, not a proof: release
builds do not enable overflow checks, and the allocator's own exhaustion path
is intentionally fatal.

### Adversarial re-audit findings (28 November 2026)

**PANIC-01 — NVMe `CAP.DSTRD` reached an unchecked MMIO shift.**
`kernel/src/drivers/nvme.rs` read `DSTRD = (CAP >> 32) & 0xf` and then formed
the tail and head doorbell offsets as `0x1000 + ((qid * 2 + completion) * 4) <<
DSTRD` before `write_volatile(base + offset)`. A controller reporting
`DSTRD=15` produces `0x61000`, far beyond the mapped `0x4000`-byte BAR. The
normal QEMU controller reports `DSTRD=0`, so the existing read test did not
cover it. **Fix:** `drivers::bounds::nvme_doorbell_offset` checks queue id,
shift, multiplication and the final dword against `BAR_BYTES`; `initialize`
rejects a controller whose whole doorbell layout does not fit, and `submit`
revalidates both offsets before any command write. Rejection is
`VfsError::Unsupported`/`Io` with a log line; the controller is not registered.

**PANIC-02 — xHCI capability offsets reached operational/runtime/doorbell
MMIO unchecked.** `kernel/src/drivers/xhci.rs` copied device-provided
`caplength`, `RTSOFF` and `DBOFF` directly into `operational`, `runtime` and
`doorbell`, then wrote `runtime + 0x38`, `doorbell + slot*4` and
`operational + 0x400 + (port-1)*0x10`. A malformed controller can point
`RTSOFF`/`DBOFF` outside `BAR_BYTES=0x4000` or overlap windows. **Fix:**
`drivers::bounds::xhci_layout_ok` requires a dword-aligned 0x40-byte minimum
capability area, a bounded operational window covering every advertised port,
a 0x40-byte runtime window, a doorbell window covering slots 0..=max_slots,
and no pairwise overlap. `probe` rejects the controller before constructing it;
`enable_slot` and `address_device` also reject a completion slot above
`max_slots` before using its doorbell/DCBAA index. The QEMU controller has a
valid 0x40/0x2000/0x3000 layout, so its real path remains exercised.

**PANIC-03 — `TRACE_WAIT` converted a wait-queue error into a panic.**
`kernel/src/process/debug.rs` called
`self.waiters.wait(...).expect("one trace wait per blocked task")`. The queue
is bounded and can return `Full` or `AlreadyWaiting`; neither is a valid reason
to abort the kernel. **Fix:** `Full` returns `EAGAIN`, `AlreadyWaiting` returns
`EBUSY`, and the target/caller state is left unchanged so the tracer observes a
defined failure. The wait-queue error behavior is covered by the existing host
tests in `stoat-util`.

**Regression evidence.** `kernel/src/drivers/bounds.rs` contains pure checked
layout helpers and `selftest()`; `drivers::bounds::selftest` runs during boot
before any driver or user process, logs `driver MMIO bounds: PASS`, and the
hardware gate now fails any variant missing that marker. `stoat-util` includes
the same source under `#[cfg(test)]`, so `cargo test -p stoat-util` runs three
host tests including the hostile `DSTRD=15` and out-of-BAR/overlapping xHCI
windows. The normal NVMe and xHCI paths are still driven by the real QEMU
`q35-nvme-read`, `q35-xhci` and `q35-usb-hid` hardware variants. There is no
stock-QEMU property that injects a hostile `DSTRD` or capability offset; that
limitation is stated below rather than claiming a real hostile-device replay.

### Reachability decisions on the priority surfaces

**Syscall and ABI dispatch (`kernel/src/process.rs`, `process/`).** Every
`space.as_ref().unwrap()` site runs after the syscall gate, which only admits a
user leader with a private address space; kernel tasks cannot invoke the Ring 3
`int 0x80` path. User pointers are validated by `validate`/`copy_in` before a
slice or copy, and fixed-record decoders (`READ_AT` 48 bytes, GUI header 40
bytes, timer 32 bytes, signal context, `msghdr`, iovec, poll and cmsg records)
use an exact copy followed by a fixed-width conversion. The `WAIT4`
`_ => unreachable!()` is guarded by the adjacent predicate that matched
`State::Terminated`. Descriptor-table `retain` is checked in the first pass of
`build_fd_table` while the scheduler lock is held. No dispatch site depends on
an unchecked user length or index.

**Memory management (`kernel/src/memory/`).** `mmap`, `mremap`, `mprotect`,
`munmap`, `madvise`, shared-memory attach/truncate and COW allocation use
checked addition/multiplication before a range reaches a page-table walk.
`load_segment`'s `patch_image` assert is reached only after `load_image` maps
the rounded segment range; `stoat_elf::parse` bounds the file data by the
segment memory size, so a short or overlong segment is rejected with `ENOEXEC`
rather than reaching the assert. `AddressSpace::drop` refuses to free the
active CR3; the scheduler switches away before dropping a space. The remaining
boot allocator/page-table expects run before any user context exists.

**Networking input (`kernel/src/net/`, `process/sockets.rs`, virtio-net).**
DNS and packet parsers are length-checked. `SCM_RIGHTS` bounds the control
length, checks `cmsg_len` for overflow before slicing, caps the number of
descriptors and uses fallible reservation. Iovec count is capped and the total
is checked against `MAX_IO`. Virtio-net validates the used id, written length
and queue size (32..=1024, power of two) before touching an RX buffer.

**Driver/device input (AHCI, NVMe, xHCI, virtio).** AHCI chunks transfers to the
4 KiB DMA window and rejects a zero or oversized sector count. NVMe queue
arithmetic is widened (TIG-SEC-012), the `CAP.DSTRD` doorbell layout is checked
against the mapped BAR (PANIC-01), and the read-only probe exercises the normal
path. xHCI validates every capability-derived offset and window before
programming the controller (PANIC-02), bounds descriptor and HID report
lengths, uses fixed report buffers and zeroes short-IN bytes. Virtio queue/DMA
offsets are computed from the driver's own validated layout; the
`DmaBuffer::ptr` assertion is therefore an API contract, not a device-controlled
index.

**Filesystem and on-disk input (`stoat-vfs`, `stoat-pkg`).** COW metadata uses a
bounded `Cursor` with `checked_add` before every slice; sector count is
restricted to a format range and `block` references are bounded by that count.
Snapshot capacity is checked (TIG-SEC-013). Tar/zlib decompression rejects a
small or zero budget instead of constructing a `clamp` with `min > max`
(TIG-SEC-015). Package/icon parsers validate exact lengths before fixed-width
conversion.

**IPC and GUI.** Named shared memory validates names and sizes; `SCM_RIGHTS`
has its own checked parser. GUI `CreateSpec`/`PresentSpec`/`SurfacePresent`
records have fixed lengths; dimensions, stride, byte length, flags, buffer
index and ownership are validated before any pixel access. Shared surfaces are
installed under the server lock and every `shared.as_ref().unwrap()` follows a
checked `Some` branch under that lock.

**Scheduler and locks.** Remaining `expect`/`panic!` sites are ownership
invariants: a lock that cannot be acquired is reported as a kernel deadlock
rather than silently continuing; a one-time global used before initialisation
has no recoverable context; the `MAX_TASKS == 512` assertion matches the
512-bit waiter mask. None is a silent default or an unchecked unsafe shortcut.

### Historical reachable panic-class defects

The security ledger already records three confirmed device/format reachability
findings that were fixed before this pass. They remain covered by their
regressions and do not produce a current inventory site:

- **TIG-SEC-012** — NVMe `CAP.MQES` 16-bit overflow, fixed; normal controller
  path is covered by the hardware gate, but no malicious-controller fixture
  exists.
- **TIG-SEC-013** — snapshot bank capacity overflow on a device-supplied sector
  count, fixed; host regression mounts a `u64::MAX`-sector fake device.
- **TIG-SEC-015** — tar inflater's `clamp(4096, max_output)` panic on a small
  budget, fixed; host fails-first regression covers 0/1/2-byte limits and a
  two-member archive.

The re-audit found no new *panic-macro* site that a normal syscall or device
completion can reach. It did find three avoidable abort paths in the wider
panic-safety surface: the two unchecked MMIO window computations (PANIC-01/02)
and the trace wait queue `expect` (PANIC-03). PANIC-01/02 could fault on a
hostile capability value; PANIC-03 returned a queue error that should have been
an errno. All three are fixed. The malformed syscall probes and the new boot
bounds self-test are runtime regressions; the host tests exercise the same
bounds helpers with hostile values. There is still no malicious-device QEMU
fixture, so the pre-fix device fault is reconstructed from the arithmetic and
the source path, not replayed by QEMU.

### Runtime panic-safety probes

`userspace/src/syscall_test.rs` now exercises malformed but ABI-shaped inputs
through the real `int 0x80` entry path:

- `mmap` with an overflowing length, W^X and a missing access mode;
- `mremap` with a huge new length and an overlapping fixed destination;
- `mprotect`, `munmap` and `madvise` with a huge page range;
- `sigaltstack` with invalid flags and an invalid old-stack pointer;
- `shm_open`/`shm_truncate` with invalid lengths and descriptors;
- `socket`, `sendmsg` and `epoll_wait` with invalid descriptors/domains;
- `window_create`/`surface_map` with invalid sizes, pointers and handles;
- `system_info`, `read_at`, `write_at`, `read_file` and `write_file` with
  impossible lengths or record sizes.

Every call must return an error and the kernel must remain alive. The new
`panic-safety probes PASS ...` line is asserted by both
`xtask/src/scenario.rs::verify_userspace` and the SMP user-variant hardware
check in `xtask/src/hardware.rs`. The full security matrix repeats it on all
three user-mode variants.

The driver bounds regression is separate and runs even earlier:
`drivers::bounds::selftest` executes during boot and logs
`driver MMIO bounds: PASS`. `xtask/src/hardware.rs` asserts that marker for
every hardware variant, so a helper regression fails the gate rather than relying
on a driver-specific run. The `stoat-util` host test target includes the same
source and runs the hostile-stride and out-of-window cases with
`cargo test -p stoat-util`.

Final 28 November 2026 evidence: the uninterrupted `cargo xtask build` plus
`cargo xtask security --tcg --mem 1024` run passed with 70/70 C checks and 7/7
hardware variants, including `q35-smp2-user`, `q35-smp4-user` and
`q35-smp8-user`. Every variant printed the `driver MMIO bounds self-test`
PASS row, all three user variants printed `userspace panic-safety probes`,
and every hardware summary reported `0 incomplete barrier(s)`. A focused
`STOATOS_HW_ONLY=q35-nvme-read,q35-xhci,q35-usb-hid` run passed 3/3; its
serial logs show `sector0=true`, `repeat_ok=true`, `invalid_lba_rejected=true`,
`unaligned_rejected=true`, and xHCI `caplength=64 rtsoff=0x1000 dboff=0x2000;
capability windows validated; running` with a keyboard and mouse enumerated.

The gate is reproducible on Windows: `xtask test` runs the workspace host tests
without the `xtask` package, then runs the `xtask` unit and `dispatch_guard`
tests from a separate target directory. The old single `cargo test` tried to
relink the running `target/debug/xtask.exe`, which Windows holds open. The C
suite's `abi-info` expectation was also stale (1.20 / `0x3fffffff` while the
production ABI is 1.21 / `0x7fffffff`); it now asserts the current ABI instead
of weakening the check.

### Acceptance criteria

- The reproducible scanner covers the kernel and all in-tree kernel crates; no
  `review` bucket remains.
- Every site carries one of the three classifications above and a proof note.
- No confirmed reachable panic-macro site remains. The re-audit converted
  PANIC-01/02 (unchecked MMIO window arithmetic) and PANIC-03 (trace wait
  queue error) into observable failures, and added the `drivers::bounds` boot
  self-test plus host boundary tests. Historical fixed sites retain their
  documented coverage (TIG-SEC-013/015 host regressions; TIG-SEC-012
  normal-controller hardware path), and the malformed probes guard the audited
  syscall surfaces against regression.
- The malformed-input probes execute in every user-mode SMP variant and fail
  the gate if they do not print the PASS marker. The driver bounds marker is
  asserted in every hardware variant.
- `cargo xtask build`, the full SMP matrix and the security gate pass with no
  `KERNEL EXCEPTION`, `KERNEL PANIC`, double-free or incomplete TLB barrier.

### Residual risks

- This is a source-level and guest-probe audit, not a proof. Dynamically
  generated code, unsafe pointer arithmetic outside the scanned macros, and
  future dependencies can introduce a reachable trap.
- Allocation failure inside the kernel global allocator still aborts. The
  syscall paths that copy user data use fallible reservations where the length
  is attacker-controlled, but a system-wide heap exhaustion is a fatal
  condition, not a per-syscall error.
- There is no malicious NVMe/AHCI/xHCI device fixture and no IOMMU. Stock
  QEMU does not expose a property that injects `CAP.DSTRD` or arbitrary xHCI
  capability offsets, so the hostile values are exercised through the shared
  pure helpers and boot/host tests, not through a hostile emulated device.
  Driver bounds are validated in software; DMA isolation against a hostile
  device is not claimed.
- The legacy in-kernel browser is not part of the product build and was not
  hardened in this slice.
- Debug-only assertions are compiled out of release images; the listed
  reachability conclusions apply to both builds, but a debug image can turn an
  invariant violation into a panic where release would continue with corrupt
  state. The malformed probes are run on the debug build used by the gates.

### Full inventory

Generated from `build/panic_inventory.json`; `reachable` is absent because the
current count is zero. Locations are `path:line`; the source line and the
classifier are both reproducible with `python tools/panic_inventory.py`.

| # | Location | Kind | Class | Proof / reason |
|---:|---|---|---|---|
| 1 | `crates/stoat-elf/src/lib.rs:133` | `unwrap` | justified-invariant | `bytes(data, offset, 2)` returned exactly two bytes before the conversion. |
| 2 | `crates/stoat-elf/src/lib.rs:136` | `unwrap` | justified-invariant | `bytes(data, offset, 4)` returned exactly four bytes before the conversion. |
| 3 | `crates/stoat-elf/src/lib.rs:139` | `unwrap` | justified-invariant | `bytes(data, offset, 8)` returned exactly eight bytes before the conversion. |
| 4 | `crates/stoat-fd/src/lib.rs:283` | `expect` | justified-invariant | The slot was checked `Some` immediately above the take. |
| 5 | `crates/stoat-fd/src/stack.rs:102` | `debug_assert` | justified-invariant | The ELF argument-vector writer checks each vector slot against `strings_start` before advancing; this debug assertion verifies the stack-layout contract, not untrusted input. |
| 6 | `crates/stoat-gfx/src/canvas.rs:147` | `assert` | justified-invariant | `Canvas::new` is an explicit API contract: stride must cover width. Kernel callers pass `Surface`'s own width. |
| 7 | `crates/stoat-gfx/src/canvas.rs:149` | `assert` | justified-invariant | `Canvas::new` requires a buffer matching the stated geometry; `Surface::canvas` supplies it. |
| 8 | `crates/stoat-gfx/src/canvas.rs:252` | `debug_assert` | justified-invariant | The clipping path has already clamped `bx0..bx1` to the buffer; debug-only assertion. |
| 9 | `crates/stoat-protocol/src/abi.rs:709` | `unwrap` | justified-invariant | `AbiInfo::from_bytes` accepts the exact `ABI_INFO_BYTES` array; eight fields occupy bytes 0..64, so every `index * 8..index * 8 + 8` range is in bounds. |
| 10 | `crates/stoat-protocol/src/abi.rs:797` | `unwrap` | justified-invariant | `SandboxInfo::from_bytes` accepts the exact `SANDBOX_INFO_BYTES` array; every word index is a compile-time field index inside that record. |
| 11 | `crates/stoat-protocol/src/abi.rs:841` | `unwrap` | justified-invariant | `RandomInfo::from_bytes` accepts the exact `RANDOM_INFO_BYTES` array; four words occupy the whole record. |
| 12 | `crates/stoat-protocol/src/abi.rs:894` | `unwrap` | justified-invariant | `SpawnSpec::from_bytes` accepts the exact `SPAWN_SPEC_BYTES` array; every word index is a fixed field index inside that record. |
| 13 | `crates/stoat-protocol/src/lib.rs:45` | `unwrap` | justified-invariant | `MemoryInfo::from_bytes` accepts an exact `[u8; MEMORY_INFO_BYTES]` and every index is 0..=3, so all four eight-byte ranges are in bounds. |
| 14 | `crates/stoat-protocol/src/lib.rs:396` | `unwrap` | justified-invariant | `SurfaceInfo::from_bytes` accepts an exact `[u8; SURFACE_INFO_BYTES]`; six fields occupy bytes 8..32 and all indices are 0..=5. |
| 15 | `crates/stoat-protocol/src/lib.rs:398` | `unwrap` | justified-invariant | Same exact `SURFACE_INFO_BYTES` record as line 396; bytes 0..8 hold the address. |
| 16 | `crates/stoat-protocol/src/lib.rs:443` | `unwrap` | justified-invariant | `SurfacePresent::from_bytes` accepts an exact `[u8; SURFACE_PRESENT_BYTES]`; six fields occupy bytes 0..24 and all indices are 0..=5. |
| 17 | `crates/stoat-protocol/src/lib.rs:792` | `assert` | justified-invariant | Compile-time layout guard for the ABI `CreateSpec`; a size change must be an intentional ABI revision, not runtime input. |
| 18 | `crates/stoat-protocol/src/lib.rs:793` | `assert` | justified-invariant | Compile-time layout guard for `PresentSpec`, the exact-size record consumed by the GUI syscall. |
| 19 | `crates/stoat-protocol/src/lib.rs:794` | `assert` | justified-invariant | Compile-time layout guard for `Event`, the fixed-size event ring record. |
| 20 | `crates/stoat-protocol/src/lib.rs:795` | `assert` | justified-invariant | Compile-time layout guard for `DirRecord`, the fixed-size directory ABI record. |
| 21 | `crates/stoat-protocol/src/lib.rs:796` | `assert` | justified-invariant | Compile-time layout guard for `FileInfo`, the fixed-size stat record. |
| 22 | `crates/stoat-protocol/src/lib.rs:797` | `assert` | justified-invariant | Compile-time layout guard for `FileIo`, the exact 48-byte read/write request record. |
| 23 | `crates/stoat-protocol/src/lib.rs:798` | `assert` | justified-invariant | Compile-time layout guard tying `MemoryInfo` to its wire length. |
| 24 | `crates/stoat-util/src/bitmap.rs:39` | `assert` | justified-invariant | `FrameBitmap::new` documents and enforces its allocation precondition: the kernel passes a bitmap sized from the firmware frame count, so a short slice is a boot allocator wiring defect. |
| 25 | `crates/stoat-util/src/bitmap.rs:106` | `debug_assert` | justified-invariant | Padding bits past `frames` stay set in `new`, so a clear bit found by `alloc` always names a valid frame; the debug assertion catches allocator bitmap corruption. |
| 26 | `crates/stoat-util/src/cmdline.rs:139` | `unwrap` | justified-invariant | The match arm guard is `env.is_some()`, and the parser is single-threaded on this value; the unwrap cannot observe `None`. |
| 27 | `crates/stoat-util/src/cmdline.rs:161` | `unwrap` | justified-invariant | The enclosing arm guard is `env.is_some()`; the parser is single-threaded and does not mutate `env` between guard and call. |
| 28 | `crates/stoat-util/src/cmdline.rs:165` | `unwrap` | justified-invariant | The `~` arm is guarded by `env.is_some()` and then calls the environment accessor; no concurrent mutation is possible in this parser. |
| 29 | `crates/stoat-util/src/waitqueue.rs:51` | `unwrap` | justified-invariant | `slot.is_some_and(\|entry\| entry.event == event)` proves the same slot is `Some` for the immediately following `take`; no other code runs between them. |
| 30 | `crates/stoat-vfs/src/cowfs.rs:355` | `unwrap` | justified-invariant | `h` is a fixed 512-byte sector and `n` is one of the fixed header offsets. |
| 31 | `crates/stoat-vfs/src/cowfs.rs:356` | `unwrap` | justified-invariant | Same fixed 512-byte sector and header offsets as line 355. |
| 32 | `crates/stoat-vfs/src/cowfs.rs:412` | `unwrap` | justified-invariant | `Cursor::take(4)` just returned exactly four bytes. |
| 33 | `crates/stoat-vfs/src/cowfs.rs:431` | `unwrap` | justified-invariant | `Cursor::take(2)` just returned exactly two bytes. |
| 34 | `crates/stoat-vfs/src/cowfs.rs:432` | `unwrap` | justified-invariant | `Cursor::take(8)` just returned exactly eight bytes. |
| 35 | `kernel/src/apps/files.rs:1612` | `expect` | justified-invariant | The drag was assigned in the immediately preceding branch; the reference is taken after that assignment. |
| 36 | `kernel/src/apps/mod.rs:288` | `unreachable` | justified-invariant | Product builds launch StoatBrowser in Ring 3; `Wm::open` never calls this fallback without `legacy-desktop`. |
| 37 | `kernel/src/apps/os_installer_live.rs:299` | `expect` | justified-invariant | `job` is checked for `Some` immediately above the borrow. |
| 38 | `kernel/src/apps/terminal/mod.rs:72` | `expect` | justified-invariant | `wrap` starts with one row and appends a fresh row before every wrap, so `last_mut` is always `Some`. |
| 39 | `kernel/src/apps/terminal/mod.rs:82` | `expect` | justified-invariant | `wrap` starts with one row and only takes this path without pushing, so `last_mut` is always `Some`. |
| 40 | `kernel/src/arch/apic.rs:502` | `expect` | justified-invariant | Local APIC MMIO mapping is a boot prerequisite for interrupts. |
| 41 | `kernel/src/arch/cpu.rs:209` | `expect` | justified-invariant | CPU info is published before AP FPU setup; AP startup cannot continue without it. |
| 42 | `kernel/src/arch/cpu.rs:223` | `expect` | justified-invariant | CPU info is installed once during BSP boot. |
| 43 | `kernel/src/arch/gdt.rs:140` | `expect` | justified-invariant | The GDT is installed once during early boot. |
| 44 | `kernel/src/arch/gdt.rs:157` | `expect` | justified-invariant | The kernel code selector exists only after GDT installation. |
| 45 | `kernel/src/arch/gdt.rs:162` | `expect` | justified-invariant | The kernel data selector exists only after GDT installation. |
| 46 | `kernel/src/arch/gdt.rs:166` | `expect` | justified-invariant | The GDT selectors exist only after GDT installation. |
| 47 | `kernel/src/arch/interrupts.rs:61` | `assert` | justified-invariant | IRQ handlers are registered once during boot; a duplicate is a programming error. |
| 48 | `kernel/src/arch/pic.rs:78` | `assert` | justified-invariant | The 8259 PIC only has IRQs 0..=15; callers pass fixed boot-time lines. |
| 49 | `kernel/src/boot/mod.rs:255` | `assert` | justified-invariant | Limine's supported-base-revision check is the first boot handoff invariant; an unsupported revision invalidates every response read below. |
| 50 | `kernel/src/boot/mod.rs:263` | `expect` | justified-invariant | The HHDM offset is required to translate every physical address; there is no alternative direct map in this boot path. |
| 51 | `kernel/src/boot/mod.rs:264` | `expect` | justified-invariant | The firmware memory map is required before the frame allocator can distinguish usable RAM; boot cannot continue without it. |
| 52 | `kernel/src/boot/mod.rs:265` | `expect` | justified-invariant | The kernel load address is required to validate the linked image against Limine's placement; there is no recoverable fallback. |
| 53 | `kernel/src/boot/mod.rs:346` | `expect` | justified-invariant | `BOOT_INFO` is set exactly once by `init` before this return; a missing value means init did not run. |
| 54 | `kernel/src/boot/mod.rs:367` | `expect` | justified-invariant | `info` is documented and used only after `init` published the one-shot BOOT_INFO. |
| 55 | `kernel/src/desktop/mod.rs:466` | `unwrap` | justified-invariant | The expression is inside `if let Some(tooltip) = ...`, so the mapped value is present. |
| 56 | `kernel/src/drivers/dma.rs:61` | `assert` | justified-invariant | Every DMA caller passes an offset computed from its own fixed layout and validates the transfer length. |
| 57 | `kernel/src/drivers/virtio_net.rs:213` | `assert` | justified-invariant | Every offset is computed from the device's fixed layout; queue size is validated to 32..=1024 and power-of-two. |
| 58 | `kernel/src/fs.rs:72` | `expect` | justified-invariant | Root filesystem mount is the first mount; failure means there is no kernel filesystem at all. |
| 59 | `kernel/src/fs.rs:74` | `expect` | justified-invariant | Standard directories are created once on the empty or unpacked root; failure is a fatal boot condition. |
| 60 | `kernel/src/fs.rs:89` | `expect` | justified-invariant | `CowFs::space` is infallible after a successful mount; the mount itself already succeeded. |
| 61 | `kernel/src/fs.rs:90` | `expect` | justified-invariant | The `/home` mount point exists and the filesystem was just mounted; failure would leave boot without its declared storage. |
| 62 | `kernel/src/fs.rs:106` | `expect` | justified-invariant | The `/home` mount was established above; an absent mount is a fatal boot invariant. |
| 63 | `kernel/src/fs.rs:111` | `assert` | justified-invariant | The mount table is published once during boot. |
| 64 | `kernel/src/fs.rs:112` | `assert` | justified-invariant | The storage report is published once during boot. |
| 65 | `kernel/src/fs.rs:114` | `expect` | justified-invariant | `/sys/mounts` is generated only after `MOUNT_TEXT` was set once above. |
| 66 | `kernel/src/fs.rs:122` | `expect` | justified-invariant | `/sys/storage` is generated only after `STORAGE_TEXT` was set once above. |
| 67 | `kernel/src/fs.rs:166` | `expect` | justified-invariant | `/sys` is mounted once at a fixed, existing mount point. |
| 68 | `kernel/src/fs.rs:181` | `assert` | justified-invariant | The VFS global is installed exactly once by `init`. |
| 69 | `kernel/src/fs.rs:191` | `expect` | justified-invariant | The `VFS` global is installed once by `fs::init` before `/sys` or any file syscall is reachable; absence is a boot-wiring defect. |
| 70 | `kernel/src/fs.rs:272` | `debug_assert` | justified-invariant | `begin_exclusive` claimed the page cache, so `truncate` cannot observe a mapping; the debug assertion protects that contract. |
| 71 | `kernel/src/gui.rs:137` | `unwrap` | justified-invariant | `u32_at` is only called with fixed offsets 0..=32 into exact-size 40/112-byte spec buffers. |
| 72 | `kernel/src/gui.rs:140` | `unwrap` | justified-invariant | `u64_at` is only called with fixed offsets 24/32 into an exact-size 40-byte present spec. |
| 73 | `kernel/src/gui/shared.rs:160` | `unwrap` | justified-invariant | `attach` checked `window.shared.is_none()` and installed `Some` under the server lock before this read. |
| 74 | `kernel/src/gui/shared.rs:167` | `unwrap` | justified-invariant | The same checked installation path as line 160; the server lock is held. |
| 75 | `kernel/src/gui/shared.rs:179` | `unwrap` | justified-invariant | The window's shared surface was installed under the server lock; the client slot is the one being attached. |
| 76 | `kernel/src/gui/shared.rs:183` | `unwrap` | justified-invariant | The window's shared surface was installed under the server lock immediately above. |
| 77 | `kernel/src/gui/shared.rs:272` | `unwrap` | justified-invariant | The soft-close path only calls `detach` for a window whose `shared` is `Some`. |
| 78 | `kernel/src/gui/shared.rs:310` | `unwrap` | justified-invariant | The remap path owns the window lock and only replaces an existing shared surface. |
| 79 | `kernel/src/log.rs:253` | `debug_assert` | justified-invariant | The logger reserved at least the record size before queueing; partial queueing is an internal hard invariant. |
| 80 | `kernel/src/main.rs:104` | `assert_eq` | justified-invariant | The breakpoint self-test deliberately executes `int3` and checks the handler count. |
| 81 | `kernel/src/main.rs:178` | `panic` | justified-invariant | The bootloader contract promises a framebuffer; without it there is no display path and the kernel has nowhere to report a desktop failure. |
| 82 | `kernel/src/memory/frames.rs:78` | `expect` | justified-invariant | The firmware memory map is required to contain usable RAM; boot cannot continue without frames. |
| 83 | `kernel/src/memory/frames.rs:93` | `expect` | justified-invariant | No usable region can hold the frame bitmap; frame allocation cannot be initialized. |
| 84 | `kernel/src/memory/frames.rs:125` | `assert` | justified-invariant | The frame allocator is installed once at boot. |
| 85 | `kernel/src/memory/frames.rs:129` | `expect` | justified-invariant | Early boot allocator/paging invariant in kernel/src/memory/frames.rs; no user context or recovery channel exists yet. |
| 86 | `kernel/src/memory/frames.rs:271` | `expect` | justified-invariant | The deferred queue slot was populated under the same lock before this drain. |
| 87 | `kernel/src/memory/heap.rs:132` | `expect` | justified-invariant | The initial kernel heap mapping is required before any allocation. |
| 88 | `kernel/src/memory/layout.rs:41` | `assert` | justified-invariant | The linker-script layout is a boot-time constant; a violated ordering means the image cannot run. |
| 89 | `kernel/src/memory/paging.rs:76` | `expect` | justified-invariant | Initial kernel page tables cannot be allocated; there is no user context to fail. |
| 90 | `kernel/src/memory/paging.rs:101` | `assert` | justified-invariant | The kernel address space is installed once at boot. |
| 91 | `kernel/src/memory/paging.rs:145` | `expect` | justified-invariant | Direct-map large-page mapping is a boot prerequisite. |
| 92 | `kernel/src/memory/paging.rs:153` | `expect` | justified-invariant | Direct-map page mapping is a boot prerequisite. |
| 93 | `kernel/src/memory/paging.rs:166` | `assert_eq` | justified-invariant | Limine's load address must match the linked kernel base; a mismatch is not recoverable. |
| 94 | `kernel/src/memory/paging.rs:175` | `assert` | justified-invariant | Kernel section bounds come from the linker script and must be page-aligned. |
| 95 | `kernel/src/memory/paging.rs:188` | `expect` | justified-invariant | Kernel image mapping is a boot prerequisite. |
| 96 | `kernel/src/memory/paging.rs:203` | `assert` | justified-invariant | The framebuffer must be inside the firmware direct map; otherwise no display path exists. |
| 97 | `kernel/src/memory/paging.rs:221` | `expect` | justified-invariant | Framebuffer mapping is required before the first paint. |
| 98 | `kernel/src/memory/paging.rs:225` | `expect` | justified-invariant | The framebuffer PTE was installed immediately above. |
| 99 | `kernel/src/memory/paging.rs:226` | `assert_eq` | justified-invariant | Early boot allocator/paging invariant in kernel/src/memory/paging.rs; no user context or recovery channel exists yet. |
| 100 | `kernel/src/memory/paging.rs:237` | `expect` | justified-invariant | Early boot allocator/paging invariant in kernel/src/memory/paging.rs; no user context or recovery channel exists yet. |
| 101 | `kernel/src/memory/user.rs:1757` | `assert` | justified-invariant | `load_image` calls this only after mapping the segment's rounded range; `patch_image` returns false only on a loader/parser contract violation. |
| 102 | `kernel/src/memory/user.rs:1950` | `assert_ne` | justified-invariant | The scheduler drops a process's address space only after switching away from it; freeing the active CR3 would immediately fault. |
| 103 | `kernel/src/net/mod.rs:112` | `expect` | justified-invariant | `fill` is taken from an `Option` local exactly once in the transmit attempt. |
| 104 | `kernel/src/net/mod.rs:115` | `expect` | justified-invariant | The closure is invoked on every successful path before this expect; no caller-visible state can skip it. |
| 105 | `kernel/src/net/mod.rs:123` | `expect` | justified-invariant | The scratch fallback invokes the taken closure exactly once. |
| 106 | `kernel/src/net/mod.rs:1294` | `expect` | justified-invariant | `dns_tick` returns early unless `self.dns.pending` was `Some` at entry, and no statement in the body clears it before the resend path; the same `&mut self` borrow proves the field stays present. |
| 107 | `kernel/src/net/mod.rs:1308` | `expect` | justified-invariant | The reply path checks the pending request immediately before taking it. |
| 108 | `kernel/src/process.rs:873` | `expect` | justified-invariant | `load_image` returns a fully constructed `LoadedImage.space`; the previous task space exists for every user leader. |
| 109 | `kernel/src/process.rs:1196` | `unwrap` | justified-invariant | `task` is the current user leader; the syscall gate guarantees a private address space. |
| 110 | `kernel/src/process.rs:1421` | `unwrap` | justified-invariant | The fork child was just constructed with a copied address space. |
| 111 | `kernel/src/process.rs:1457` | `assert` | justified-invariant | The descriptor map's first pass proved every inherited description is live; spawn holds the scheduler lock. |
| 112 | `kernel/src/process.rs:1571` | `expect` | justified-invariant | The selected task is Runnable, and only Runnable tasks without a frame are kernel workers (handled separately). |
| 113 | `kernel/src/process.rs:1610` | `expect` | justified-invariant | The AP switch path selects a runnable user task whose saved frame was installed at creation. |
| 114 | `kernel/src/process.rs:1641` | `expect` | justified-invariant | The AP idle task always has a saved context installed during AP startup. |
| 115 | `kernel/src/process.rs:1780` | `assert_eq` | justified-invariant | The waiter was found in `State::Waiting(pid)` and the status is written under the scheduler lock. |
| 116 | `kernel/src/process.rs:1781` | `expect` | justified-invariant | A blocked user waiter retains its saved trap frame until it is resumed. |
| 117 | `kernel/src/process.rs:1866` | `expect` | justified-invariant | A joining thread is blocked with its saved frame until the join completes. |
| 118 | `kernel/src/process.rs:2016` | `assert` | justified-invariant | Userspace requires NX/NXE; boot cannot safely run Ring 3 without it. |
| 119 | `kernel/src/process.rs:2022` | `assert` | justified-invariant | SMEP is enabled whenever the CPU advertises it; clearing it would weaken isolation. |
| 120 | `kernel/src/process.rs:2023` | `assert` | justified-invariant | SMAP is enabled whenever the CPU advertises it; clearing it would weaken isolation. |
| 121 | `kernel/src/process.rs:2090` | `assert` | justified-invariant | The scheduler global is installed exactly once during boot. |
| 122 | `kernel/src/process.rs:2093` | `expect` | justified-invariant | Startup application ELFs are part of the trusted boot image; a missing bundled binary is a build defect. |
| 123 | `kernel/src/process.rs:2098` | `expect` | justified-invariant | `/etc/startup-apps` is a trusted initramfs file; invalid UTF-8 is a build defect. |
| 124 | `kernel/src/process.rs:2100` | `assert` | justified-invariant | Startup names are restricted to a safe filename alphabet before path construction. |
| 125 | `kernel/src/process.rs:2101` | `panic` | justified-invariant | A startup image listed in the trusted boot configuration must be present; otherwise the desktop cannot start. |
| 126 | `kernel/src/process.rs:2126` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 127 | `kernel/src/process.rs:2146` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 128 | `kernel/src/process.rs:2169` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 129 | `kernel/src/process.rs:2202` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 130 | `kernel/src/process.rs:2205` | `unwrap` | justified-invariant | `pid` was validated as a live leader under the scheduler lock immediately above. |
| 131 | `kernel/src/process.rs:2295` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 132 | `kernel/src/process.rs:2308` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 133 | `kernel/src/process.rs:2364` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 134 | `kernel/src/process.rs:2385` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 135 | `kernel/src/process.rs:2386` | `expect` | justified-invariant | `idle_for(cpu)` always names the AP's installed idle task. |
| 136 | `kernel/src/process.rs:2425` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 137 | `kernel/src/process.rs:2427` | `assert` | justified-invariant | The trap came from a user frame, so a user leader with a saved context is current. |
| 138 | `kernel/src/process.rs:2471` | `expect` | justified-invariant | `leader_index` was checked immediately above before this lookup. |
| 139 | `kernel/src/process.rs:2949` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 140 | `kernel/src/process.rs:2951` | `assert` | justified-invariant | Only the user syscall path reaches this function; task 0 is the kernel idle task. |
| 141 | `kernel/src/process.rs:3116` | `unwrap` | justified-invariant | The syscall gate rejects group tasks without a private space; `READ_FILE` validates the destination before copying. |
| 142 | `kernel/src/process.rs:3210` | `expect` | justified-invariant | The wait-event table is sized to the process table and each blocked task has one event. |
| 143 | `kernel/src/process.rs:3221` | `unwrap` | justified-invariant | The stdin reader is a user leader; its space exists and the output range is validated first. |
| 144 | `kernel/src/process.rs:3231` | `unwrap` | justified-invariant | The stdin copy target is the same validated user space and the byte count was capped by the pipe. |
| 145 | `kernel/src/process.rs:3255` | `unwrap` | justified-invariant | The GUI header copy uses the current user leader's validated address space. |
| 146 | `kernel/src/process.rs:3256` | `unwrap` | justified-invariant | The GUI header is a fixed 40-byte record; bytes 8..12 are always present. |
| 147 | `kernel/src/process.rs:3268` | `unwrap` | justified-invariant | The GUI dispatch receives the current user leader's address space after the header was copied. |
| 148 | `kernel/src/process.rs:3298` | `unwrap` | justified-invariant | The clipboard output range is validated against the caller's space before any copy. |
| 149 | `kernel/src/process.rs:3338` | `unwrap` | justified-invariant | The surface request is an exact 40-byte ABI record and the output range is validated first. |
| 150 | `kernel/src/process.rs:3477` | `unwrap` | justified-invariant | `READ_AT`/`WRITE_AT` require an exact 48-byte request record, copied from the user space. |
| 151 | `kernel/src/process.rs:3478` | `unwrap` | justified-invariant | The request array is exactly 48 bytes and every field index is 0..=5. |
| 152 | `kernel/src/process.rs:3485` | `unwrap` | justified-invariant | The `READ_AT` destination was validated as writable before the copy. |
| 153 | `kernel/src/process.rs:3808` | `unwrap` | justified-invariant | `SANDBOX_INFO` validated the exact 64-byte output range before this copy. |
| 154 | `kernel/src/process.rs:3811` | `unwrap` | justified-invariant | The root buffer was validated for the requested capacity before this bounded copy. |
| 155 | `kernel/src/process.rs:3866` | `unreachable` | justified-invariant | The surrounding predicate matched `State::Terminated`; the other state is unreachable by construction. |
| 156 | `kernel/src/process.rs:4004` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 157 | `kernel/src/process.rs:4005` | `assert_eq` | justified-invariant | `housekeeping` runs only in the desktop task, whose scheduler index is 0. |
| 158 | `kernel/src/process.rs:4018` | `assert` | justified-invariant | Reaping checks that no live user task still owns the retiring address space. |
| 159 | `kernel/src/process.rs:4020` | `expect` | justified-invariant | The task was selected because it has a space; the take is under the scheduler lock. |
| 160 | `kernel/src/process.rs:4057` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 161 | `kernel/src/process.rs:4074` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 162 | `kernel/src/process.rs:4218` | `unwrap` | justified-invariant | `sandbox_text` filters tasks to `space.is_some()` before this borrow. |
| 163 | `kernel/src/process/event.rs:493` | `expect` | justified-invariant | The timer spec is a 32-byte fixed record and all field offsets are 0..=24. |
| 164 | `kernel/src/process/event.rs:570` | `expect` | justified-invariant | The epoll event record is a fixed 12-byte ABI record. |
| 165 | `kernel/src/process/event.rs:571` | `expect` | justified-invariant | Same fixed 12-byte epoll record as line 570. |
| 166 | `kernel/src/process/filelock.rs:81` | `unwrap` | justified-invariant | `REQUEST_BYTES` is 24 and `raw` is that exact fixed array; bytes 4..8 are always present, and the range is validated by the installed size. |
| 167 | `kernel/src/process/filelock.rs:82` | `unwrap` | justified-invariant | Same exact 24-byte lock request as line 81; bytes 0..4 are always present. |
| 168 | `kernel/src/process/filelock.rs:83` | `unwrap` | justified-invariant | Same exact 24-byte lock request as line 81; bytes 8..16 are always present. |
| 169 | `kernel/src/process/filelock.rs:84` | `unwrap` | justified-invariant | Same exact 24-byte lock request as line 81; bytes 16..24 are always present. |
| 170 | `kernel/src/process/ksched.rs:110` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 171 | `kernel/src/process/ksched.rs:118` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 172 | `kernel/src/process/ksched.rs:190` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 173 | `kernel/src/process/ksched.rs:198` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 174 | `kernel/src/process/ksched.rs:207` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 175 | `kernel/src/process/ksched.rs:287` | `expect` | justified-invariant | `FS_STACK_SLOT` is a static boot worker stack installed by `arch::stack::init` before `process::init` starts the filesystem worker; absence is a boot wiring defect. |
| 176 | `kernel/src/process/ksched.rs:409` | `panic` | justified-invariant | Worker slot 0 is an intentional sentinel; `spawn_kernel` uses slots 1..=MAX and never calls this trampoline. |
| 177 | `kernel/src/process/ksched.rs:440` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 178 | `kernel/src/process/ksched.rs:445` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 179 | `kernel/src/process/ksched.rs:460` | `expect` | justified-invariant | The `SCHEDULER` global is installed once by `process::init` before any task can call this path; absence is a boot-wiring defect. |
| 180 | `kernel/src/process/local.rs:372` | `expect` | justified-invariant | The enclosing `while let Some(front) = endpoint.rights.front()` proves the deque is non-empty, and `pop_front` runs before any other mutation of that deque. |
| 181 | `kernel/src/process/posix.rs:261` | `debug_assert` | justified-invariant | `begin_exclusive` claimed the page cache before `truncate`; the debug assertion checks the page-cache contract that no mapping can appear in the exclusive window, not user input. |
| 182 | `kernel/src/process/posix.rs:529` | `expect` | justified-invariant | The `Event` write path rejects `bytes.len() < 8` immediately above; bytes 0..8 are therefore an exact eight-byte slice. |
| 183 | `kernel/src/process/posix.rs:744` | `expect` | justified-invariant | `as_chunks::<FD_MAP_ENTRY_BYTES>()` yields exactly 12-byte pairs; bytes 0..4 are in bounds. |
| 184 | `kernel/src/process/posix.rs:745` | `expect` | justified-invariant | Same exact 12-byte `FD_MAP_ENTRY_BYTES` pair as line 744; bytes 4..12 are in bounds. |
| 185 | `kernel/src/process/sandbox.rs:88` | `debug_assert` | justified-invariant | `TreeSlot` owns exactly one budget and calls `leave` once from `release`/`Drop`; the atomic decrement cannot go below zero unless the RAII ownership invariant is already broken. |
| 186 | `kernel/src/process/sandbox.rs:102` | `expect` | justified-invariant | `commit` consumes the `TreeSlot` and its `Option` is constructed `Some`; the only other take is `Drop`, which cannot run after the consumed commit. |
| 187 | `kernel/src/process/signal.rs:651` | `expect` | justified-invariant | A fixed eight-byte value copy from the validated signal frame. |
| 188 | `kernel/src/process/signal.rs:684` | `expect` | justified-invariant | The signal-frame fields are read from a fixed-size context record. |
| 189 | `kernel/src/process/signal.rs:685` | `expect` | justified-invariant | Same fixed signal context as line 684. |
| 190 | `kernel/src/process/signal.rs:686` | `expect` | justified-invariant | Same fixed signal context as line 684. |
| 191 | `kernel/src/process/sockets.rs:101` | `expect` | justified-invariant | A four-byte slice from `user_bytes` is converted after the exact length was requested. |
| 192 | `kernel/src/process/sockets.rs:150` | `expect` | justified-invariant | A four-byte slice from `user_bytes` is converted after the exact length was requested. |
| 193 | `kernel/src/process/sockets.rs:445` | `expect` | justified-invariant | A 16-byte timeval record was copied from a fixed array; the slice is exactly eight bytes. |
| 194 | `kernel/src/process/sockets.rs:446` | `expect` | justified-invariant | Same fixed 16-byte timeval record as line 445. |
| 195 | `kernel/src/process/sockets.rs:583` | `expect` | justified-invariant | A four-byte capacity field from a fixed record. |
| 196 | `kernel/src/process/sockets.rs:684` | `expect` | justified-invariant | `MSGHDR_BYTES` is 56 and every field offset is at most 40; fixed-size array. |
| 197 | `kernel/src/process/sockets.rs:717` | `expect` | justified-invariant | `IOVEC_BYTES` is 16 and the chunk comes from `as_chunks`, so both eight-byte ranges are in bounds. |
| 198 | `kernel/src/process/sockets.rs:718` | `expect` | justified-invariant | Same exact-size iovec chunk as line 717. |
| 199 | `kernel/src/process/sockets.rs:749` | `expect` | justified-invariant | The cmsg loop requires `offset + CMSG_HEADER_BYTES <= raw.len()` and checks `end` before the slice. |
| 200 | `kernel/src/process/sockets.rs:750` | `expect` | justified-invariant | Same bounded cmsg header as line 749. |
| 201 | `kernel/src/process/sockets.rs:751` | `expect` | justified-invariant | Same bounded cmsg header as line 749. |
| 202 | `kernel/src/process/sockets.rs:1047` | `expect` | justified-invariant | `poll` records are exactly 12 bytes; the fd field is four bytes. |
| 203 | `kernel/src/process/sockets.rs:1048` | `expect` | justified-invariant | Same exact 12-byte poll record as line 1047. |
| 204 | `kernel/src/sync.rs:65` | `panic` | justified-invariant | A spin lock that cannot be acquired within its bounded wait is a kernel deadlock; continuing would corrupt state. |
| 205 | `kernel/src/sync.rs:162` | `panic` | justified-invariant | A mutex held by a task that cannot sleep is a kernel deadlock; the caller must not spin forever. |
| 206 | `kernel/src/sync.rs:165` | `assert` | justified-invariant | `MAX_TASKS` is 512, so every scheduler task index fits the 512-bit waiter mask. |
| 207 | `kernel/src/sync.rs:279` | `panic` | justified-invariant | A one-time kernel global was used before boot initialisation; there is no recoverable context. |
| 208 | `kernel/src/wm/window.rs:107` | `debug_assert` | justified-invariant | `bytes_for(frame)` and `Surface::try_new(region.w, region.h)` derive from the same clamped region; the debug assertion guards that geometry contract, not untrusted input. |
| 209 | `kernel/src/main.rs:118` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/main.rs; the source line is the check, and failure is intentionally fatal. |
| 210 | `kernel/src/memory/selftest.rs:38` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 211 | `kernel/src/memory/selftest.rs:43` | `assert_eq` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 212 | `kernel/src/memory/selftest.rs:44` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 213 | `kernel/src/memory/selftest.rs:45` | `assert_eq` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 214 | `kernel/src/memory/selftest.rs:50` | `assert_eq` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 215 | `kernel/src/memory/selftest.rs:53` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 216 | `kernel/src/memory/selftest.rs:54` | `assert_eq` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 217 | `kernel/src/memory/selftest.rs:61` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 218 | `kernel/src/memory/selftest.rs:67` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 219 | `kernel/src/memory/selftest.rs:71` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 220 | `kernel/src/memory/selftest.rs:84` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 221 | `kernel/src/memory/selftest.rs:85` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 222 | `kernel/src/memory/selftest.rs:86` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 223 | `kernel/src/memory/selftest.rs:90` | `assert_eq` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 224 | `kernel/src/memory/selftest.rs:99` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 225 | `kernel/src/memory/selftest.rs:104` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 226 | `kernel/src/memory/selftest.rs:105` | `assert_eq` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 227 | `kernel/src/memory/selftest.rs:117` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 228 | `kernel/src/memory/selftest.rs:118` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 229 | `kernel/src/memory/selftest.rs:120` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 230 | `kernel/src/memory/selftest.rs:126` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 231 | `kernel/src/memory/selftest.rs:130` | `assert_eq` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 232 | `kernel/src/memory/selftest.rs:133` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 233 | `kernel/src/memory/selftest.rs:135` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 234 | `kernel/src/memory/selftest.rs:136` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 235 | `kernel/src/memory/selftest.rs:137` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 236 | `kernel/src/memory/selftest.rs:138` | `assert_eq` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 237 | `kernel/src/memory/selftest.rs:141` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 238 | `kernel/src/memory/selftest.rs:142` | `assert_eq` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 239 | `kernel/src/memory/selftest.rs:143` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 240 | `kernel/src/memory/selftest.rs:157` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 241 | `kernel/src/memory/selftest.rs:158` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 242 | `kernel/src/memory/selftest.rs:159` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 243 | `kernel/src/memory/selftest.rs:160` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 244 | `kernel/src/memory/selftest.rs:161` | `expect` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 245 | `kernel/src/memory/selftest.rs:162` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 246 | `kernel/src/memory/selftest.rs:164` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 247 | `kernel/src/memory/selftest.rs:169` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 248 | `kernel/src/memory/selftest.rs:170` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 249 | `kernel/src/memory/selftest.rs:171` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 250 | `kernel/src/memory/selftest.rs:175` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 251 | `kernel/src/memory/selftest.rs:178` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 252 | `kernel/src/memory/selftest.rs:207` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 253 | `kernel/src/memory/selftest.rs:214` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 254 | `kernel/src/memory/selftest.rs:222` | `assert_eq` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 255 | `kernel/src/memory/selftest.rs:228` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 256 | `kernel/src/memory/selftest.rs:230` | `assert` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 257 | `kernel/src/memory/selftest.rs:234` | `assert_eq` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 258 | `kernel/src/memory/selftest.rs:235` | `assert_eq` | self-test-only | Boot/architecture self-test assertion in kernel/src/memory/selftest.rs; the source line is the check, and failure is intentionally fatal. |
| 259 | `kernel/src/process.rs:4188` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process.rs; the source line is the check, and failure is intentionally fatal. |
| 260 | `kernel/src/process.rs:4189` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process.rs; the source line is the check, and failure is intentionally fatal. |
| 261 | `kernel/src/process.rs:4190` | `assert` | self-test-only | Boot self-test assertion in kernel/src/process.rs; the source line is the check, and failure is intentionally fatal. |
| 262 | `kernel/src/process.rs:4191` | `assert` | self-test-only | Boot self-test assertion in kernel/src/process.rs; the source line is the check, and failure is intentionally fatal. |
| 263 | `kernel/src/process.rs:4192` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process.rs; the source line is the check, and failure is intentionally fatal. |
| 264 | `kernel/src/process.rs:4193` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process.rs; the source line is the check, and failure is intentionally fatal. |
| 265 | `kernel/src/process.rs:4195` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process.rs; the source line is the check, and failure is intentionally fatal. |
| 266 | `kernel/src/process.rs:4196` | `assert` | self-test-only | Boot self-test assertion in kernel/src/process.rs; the source line is the check, and failure is intentionally fatal. |
| 267 | `kernel/src/process.rs:4198` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process.rs; the source line is the check, and failure is intentionally fatal. |
| 268 | `kernel/src/process.rs:4199` | `assert` | self-test-only | Boot self-test assertion in kernel/src/process.rs; the source line is the check, and failure is intentionally fatal. |
| 269 | `kernel/src/process.rs:4200` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process.rs; the source line is the check, and failure is intentionally fatal. |
| 270 | `kernel/src/process/local.rs:523` | `panic` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 271 | `kernel/src/process/local.rs:526` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 272 | `kernel/src/process/local.rs:529` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 273 | `kernel/src/process/local.rs:531` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 274 | `kernel/src/process/local.rs:532` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 275 | `kernel/src/process/local.rs:533` | `assert_ne` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 276 | `kernel/src/process/local.rs:534` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 277 | `kernel/src/process/local.rs:535` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 278 | `kernel/src/process/local.rs:536` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 279 | `kernel/src/process/local.rs:537` | `assert` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 280 | `kernel/src/process/local.rs:544` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 281 | `kernel/src/process/local.rs:546` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 282 | `kernel/src/process/local.rs:549` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 283 | `kernel/src/process/local.rs:550` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 284 | `kernel/src/process/local.rs:558` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 285 | `kernel/src/process/local.rs:559` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 286 | `kernel/src/process/local.rs:560` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 287 | `kernel/src/process/local.rs:561` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 288 | `kernel/src/process/local.rs:561` | `assert` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 289 | `kernel/src/process/local.rs:563` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 290 | `kernel/src/process/local.rs:563` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 291 | `kernel/src/process/local.rs:567` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 292 | `kernel/src/process/local.rs:568` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 293 | `kernel/src/process/local.rs:570` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 294 | `kernel/src/process/local.rs:571` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 295 | `kernel/src/process/local.rs:572` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 296 | `kernel/src/process/local.rs:573` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 297 | `kernel/src/process/local.rs:574` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 298 | `kernel/src/process/local.rs:576` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 299 | `kernel/src/process/local.rs:581` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 300 | `kernel/src/process/local.rs:582` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 301 | `kernel/src/process/local.rs:583` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 302 | `kernel/src/process/local.rs:584` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 303 | `kernel/src/process/local.rs:585` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 304 | `kernel/src/process/local.rs:586` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 305 | `kernel/src/process/local.rs:587` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 306 | `kernel/src/process/local.rs:588` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 307 | `kernel/src/process/local.rs:589` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 308 | `kernel/src/process/local.rs:590` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 309 | `kernel/src/process/local.rs:591` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 310 | `kernel/src/process/local.rs:593` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 311 | `kernel/src/process/local.rs:594` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 312 | `kernel/src/process/local.rs:595` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 313 | `kernel/src/process/local.rs:597` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 314 | `kernel/src/process/local.rs:603` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 315 | `kernel/src/process/local.rs:604` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 316 | `kernel/src/process/local.rs:605` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 317 | `kernel/src/process/local.rs:606` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 318 | `kernel/src/process/local.rs:607` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 319 | `kernel/src/process/local.rs:609` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 320 | `kernel/src/process/local.rs:613` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 321 | `kernel/src/process/local.rs:615` | `assert_eq` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 322 | `kernel/src/process/local.rs:616` | `expect` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 323 | `kernel/src/process/local.rs:616` | `assert_ne` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 324 | `kernel/src/process/local.rs:619` | `assert` | self-test-only | Boot self-test assertion in kernel/src/process/local.rs; the source line is the check, and failure is intentionally fatal. |
| 325 | `kernel/src/apps/browser/html.rs:403` | `expect` | excluded-from-product | Compiled only behind `legacy-desktop`; product browser is Ring 3. |
| 326 | `kernel/src/apps/browser/html.rs:445` | `expect` | excluded-from-product | Compiled only behind `legacy-desktop`; product browser is Ring 3. |
| 327 | `kernel/src/apps/browser/html.rs:483` | `expect` | excluded-from-product | Compiled only behind `legacy-desktop`; product browser is Ring 3. |
| 328 | `kernel/src/apps/browser/mod.rs:600` | `expect` | excluded-from-product | Compiled only behind `legacy-desktop`; product browser is Ring 3. |
| 329 | `kernel/src/apps/browser/mod.rs:623` | `expect` | excluded-from-product | Compiled only behind `legacy-desktop`; product browser is Ring 3. |
| 330 | `kernel/src/apps/browser/mod.rs:2676` | `expect` | excluded-from-product | Compiled only behind `legacy-desktop`; product browser is Ring 3. |
| 331 | `kernel/src/apps/browser/svg.rs:415` | `unwrap` | excluded-from-product | Compiled only behind `legacy-desktop`; product browser is Ring 3. |
## P1 — privilege isolation

Verified: the product StoatBrowser is a Ring 3 `/bin/stoat-browser.elf`
(`userspace/src/stoat_browser.rs`) using the shared client applications crate.
It is not the legacy in-kernel browser, which is compiled only under
`legacy-desktop`.

Since this ledger started, the product desktop applications have moved to
Ring 3 (`userspace/`); no capability or sandbox rule was weakened or silently
broadened. The installer block-write path and device programming remain
privileged by design.

## P1 — code organization

Not started in this pass. `process.rs`, `files.rs`, `browser/mod.rs` and
`browser/css.rs` remain oversized. The intended sequence is mechanical module
extraction with no behavior change, followed by a separate behavioral change and
a regression gate after each split. Unsafe-block safety comments will be audited
alongside the owning module, not rewritten in bulk.

## P1 — hardware validation

Verified in QEMU TCG at 1, 2, 4 and 8 vCPUs with 1024 MiB for the SMP user
variants. Focused QEMU WHPX runs also pass for `q35-smp2-user` and
`q35-smp8-user`, including the Ring 3 workload, COW, teardown and the TLB
barrier-completion check. The full WHPX matrix has not been run. No
physical-hardware compatibility claim is made. UEFI media and the physical
checklist remain open.

## P2 — defence in depth

Not started in this pass. W^X, NX, SMEP, SMAP and the existing page-table
boundaries are unchanged. ASLR/KASLR, stack canaries, RELRO, guard-page coverage
and runtime mitigation verification remain open.

## Gate record

| Check | Result |
| --- | --- |
| `cargo xtask build` | pass |
| `STOATOS_HW_ONLY=q35-smp2-user,q35-smp4-user cargo xtask hardware --tcg --mem 1024` | 2/2 variants pass |
| `STOATOS_HW_ONLY=q35-smp8-user cargo xtask hardware --tcg --mem 1024` | 1/1 pass; 8 CPUs, 7/7 TLB acknowledgements, workload used 6 CPUs |
| `STOATOS_HW_ONLY=q35-smp2-user cargo xtask hardware --mem 1024` (WHPX) | 1/1 pass; `0 incomplete barrier(s)` |
| `STOATOS_HW_ONLY=q35-smp8-user cargo xtask hardware --mem 1024` (WHPX) | 1/1 pass; `0 incomplete barrier(s)` |
| `cargo xtask smp --tcg --mem 1024` | **7/7 variants pass** |
| `STOATOS_HW_ONLY=q35-smp2-user cargo xtask hardware --tcg --mem 1024` after panic probes | **28/28 checks**; `panic-safety probes PASS` and `0 incomplete barrier(s)` |
| `cargo xtask build` after panic probes | pass |
| `cargo xtask security --tcg --mem 1024` | **PASS: host tests, C suite 70/70, all 7 hardware variants, 0 failures**; user variants report `panic-safety probes PASS` and `0 incomplete barrier(s)` |

Full SMP gate: **7/7 variants passed** (`q35-smp1`, `q35-smp4`, `pc-smp2`,
`q35-ioapic-intx-smp2`, `q35-smp2-user`, `q35-smp4-user`, `q35-smp8-user`).
Every SMP user variant reports no kernel fault, no allocator data error, a
cross-CPU COW result, concurrent process-group teardown and the new
`panic-safety probes PASS` marker. The first run exposed a pre-existing fixture
assumption: the COW parent can migrate while it waits for the child, so a round
was scored as non-cross-CPU even when the child ran on another processor. The
fixture now samples the parent CPU at the COW write (the migration does not
weaken COW correctness); the rerun passed 7/7. This is a passing regression
gate, not a proof that every historical SMP corruption is gone.

Logs:

- `build/panic-security9.log` (host tests + C suite + full seven-variant security gate)
- `build/panic-smp2.log` (seven-variant gate after the panic probes)
- `build/panic-smp4-rerun.log` (focused four-vCPU confirmation)
- `build/panic-hardware-smp2b.log` (focused two-vCPU panic-probe run)
- `build/smp-final2.log` (prior seven-variant gate)
- `build/smp8-diag4.log` (eight-vCPU run with the non-preemptible publisher)
- `build/whpx-smp2-user.log`, `build/whpx-smp8-user.log` (focused WHPX runs)
- `build/smp-epoch-fix-2-4.log`
- `build/smp8-user.log`
- `build/smp-epoch-fix-full.log`
- baseline before the fixes: `build/smp-baseline.log`

## Residual risks

- The historical TIG-SEC-002 corruption has not been reproduced deterministically
  on this HEAD. H-001 is a real unsafe race fixed by inspection; it is not proof
  that every historical corruption had this cause.
- General SMP remains disabled for ordinary applications: they stay pinned to
  CPU 0. Only trusted `/bin/smp-*.elf` acceptance images and their children run
  unpinned. Do not lift that containment until the panic, capability, driver and
  live-revocation gates are closed.
- Live revocation of COW replacement, file-backed mappings, shared-memory
  detachment, mapping destruction during concurrent exit, and deferred
  file-backed completion still need isolated negative controls.
- The global syscall lock, BSP-owned device IRQs and absence of a per-CPU LAPIC
  timer remain scalability limits, not correctness fixes.
- No WHPX or physical-hardware result is implied by the TCG matrix.

## Next actions

1. Keep the seven-variant SMP gate green and add a full WHPX run; record each
   result here rather than inferring it from TCG.
2. Add a deterministic synchronization test for the deferred-frame epoch, not
   only end-to-end stress.
3. Keep `tools/panic_inventory.py` current as code changes; add malicious
   NVMe/AHCI/xHCI fixtures and an IOMMU before making any DMA-isolation claim.
   The current panic audit has no confirmed reachable panic-macro site; the
   NVMe/xHCI MMIO window findings are fixed but still lack a hostile-device
   fixture.
4. Extract `process.rs` in mechanical, gated steps; then `files.rs` and the
   browser modules.
5. Expand WHPX from the focused 2- and 8-vCPU runs to the full matrix; prepare
   UEFI media and a physical checklist; never describe emulator results as
   hardware compatibility.
6. Add ASLR/KASLR, stack canaries, RELRO and guard-page runtime verification
   without weakening the existing NX/W^X/SMEP/SMAP boundaries.
