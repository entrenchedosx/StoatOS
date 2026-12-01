# StoatOS 3.1.0 — Phase 8 Security Audit

**Status:** active audit, not a claim of completeness. The unexplained SMP
corruption is **not** closed: a concrete teardown race and a separate TLB
acknowledgement race were found and fixed, but the preserved failure has not
been deterministically reproduced against the old code. Ordinary applications
therefore remain pinned to CPU 0. A last-COW-reference frame leak, a private
file-mapping sandbox quota bypass, a deferred-I/O offset error and two
device-input arithmetic defects were also found and fixed in this pass. A
further pass found an AF_UNIX `SCM_RIGHTS` descriptor-lifetime leak and a
bounded-decompression panic; both are fixed and regression-tested. The latest
pass found a legacy virtio-net queue-PFN truncation above 4 GiB, unchecked
virtio MSI-X table bounds, and a socket address-length overrun; all are fixed,
with the socket defect fails-first tested. Phase 8 added capacity-aware raw
`RECVFROM`, DNS transaction/question validation with unpredictable query
nonces, deferred thread-resource release while a CPU still owns the task, and
deferred shared-surface release until every sibling has stopped. The preserved
SMP crash remains unexplained.

**Baseline:** Phase 8 started on local `main` at
`d432a52` (Phase 7 source fixes `5695951`; ledger commits `c7b92f6` and
`d432a52`). Host free space was 4.2 GiB before this pass and about 3.9 GiB
after the focused builds and guest runs.
a bounded generated-cache prune brought it to 6.5 GiB before validation. No
StoatWeb/StoatMC files, saved worlds, persistent images or physical disks were
modified by the audit commits.

## Findings

Severity follows the Phase 7 brief. A panic is not automatically rated
CRITICAL, and a source-level race is not called deterministic unless it was
actually reproduced against the defective code.

| ID | Severity | Component | Status |
| --- | --- | --- | --- |
| TIG-SEC-001 | HIGH | Address-space teardown / scheduler | FIXED; stress-verified; exact preserved-crash attribution UNCONFIRMED |
| TIG-SEC-002 | HIGH | `mprotect` / cross-CPU TLB | MITIGATED, NOT FULLY CLOSED: local flush plus deferred `TLB_DIRTY` timer barrier; no live cross-CPU permission-race fixture; CPU-0 containment retained |
| TIG-SEC-003 | HIGH | Process-group exit / syscall authority | FIXED; stress-verified |
| TIG-SEC-004 | MEDIUM | `sigreturn` / user context restoration | CONFIRMED VULNERABILITY, FIXED AND REGRESSION-TESTED (fails on pre-fix kernel) |
| TIG-SEC-005 | LOW | Page cache truncate/read interleaving | SUSPECTED; fixed defensively; no deterministic reproducer |
| TIG-SEC-006 | LOW | GUI owner cleanup | CONFIRMED CORRECTNESS DEFECT, FIXED (introduced and caught in this pass) |
| TIG-SEC-007 | — | Exact cause of preserved `q35-smp2-user` fault | BLOCKED / UNCONFIRMED |
| TIG-SEC-008 | HIGH | Cross-CPU TLB acknowledgement | CONFIRMED CORRECTNESS DEFECT, FIXED; stress-verified; no deterministic pre-fix reproducer |
| TIG-SEC-009 | MEDIUM | Last COW reference / address-space teardown | CONFIRMED RESOURCE-LIFETIME DEFECT, FIXED; boot regression |
| TIG-SEC-010 | MEDIUM | Private file mapping / sandbox frame quota | CONFIRMED QUOTA BYPASS AND ROLLBACK DEFECT, FIXED; boot regression |
| TIG-SEC-011 | LOW | Deferred file read result delivery | CONFIRMED CORRECTNESS DEFECT, FIXED; source-level only |
| TIG-SEC-012 | LOW | NVMe `CAP.MQES` arithmetic | CONFIRMED DEVICE-INPUT OVERFLOW, FIXED; no malicious-controller test |
| TIG-SEC-013 | LOW | Snapshot bank capacity arithmetic | CONFIRMED DEVICE-INPUT OVERFLOW, FIXED; host regression |
| TIG-SEC-014 | MEDIUM | AF_UNIX `SCM_RIGHTS` null control buffer | CONFIRMED DESCRIPTOR-LIFETIME DEFECT, FIXED; fails-first C regression |
| TIG-SEC-015 | LOW | Tar/zlib bounded decompression | CONFIRMED PANIC/DoS, FIXED; fails-first host regression |
| TIG-SEC-016 | HIGH (latent) | Virtio-net legacy queue PFN | CONFIRMED DEFECT, FIXED; normal-path guest regression only |
| TIG-SEC-017 | LOW | Socket address length / caller buffer | CONFIRMED CORRECTNESS AND USER-BUFFER OVERRUN DEFECT, FIXED; fails-first guest regression |
| TIG-SEC-018 | LOW | Virtio MSI-X table bounds | CONFIRMED DEVICE-INPUT MEMORY-SAFETY DEFECT, FIXED; normal-path guest regression only |
| TIG-SEC-019 | MEDIUM | DNS transaction nonce and response matching | CONFIRMED SPOOFING/CACHE-POISONING WEAKNESS, FIXED; host parser tests and guest wrong-question fixture |
| TIG-SEC-020 | HIGH | Thread stack/TLS release vs. CPU ownership | CONFIRMED LIFETIME DEFECT, FIXED; SMP teardown stress passed, no deterministic pre-fix reproducer |
| TIG-SEC-021 | HIGH | Raw `STOAT_SYS_RECVFROM` address write | CONFIRMED USER-BUFFER OVERRUN, FIXED; guest canaries for the old rejection and the 8-byte safe path |
| TIG-SEC-022 | MEDIUM | Shared mapping release during group exit | CONFIRMED LIFETIME DEFECT, FIXED; C suite and concurrent group-exit stress passed |
| TIG-SEC-023 | LOW (latent) | TLB IPI payload/sequence ordering | CONFIRMED MEMORY-ORDERING DEFECT, FIXED; source-level only; production callers use full-address-space shootdown |
| TIG-SEC-024 | HIGH (latent) | TLB request publication / re-entry | CONFIRMED CONCURRENCY DEFECT, FIXED; repeated 6/6 SMP matrix runs; no deterministic pre-fix reproducer |
| TIG-SEC-025 | MEDIUM | `RECVFROM2` source-record prevalidation | CONFIRMED DATAGRAM-LOSS DEFECT, FIXED; fails-first guest regression |
| TIG-SEC-026 | MEDIUM | `fork_copy` partial shared-reference rollback | CONFIRMED LIFETIME DEFECT, FIXED; C suite and reboot persistence |
| TIG-SEC-027 | MEDIUM | GUI surface remap TLB invalidation | CONFIRMED CROSS-CPU DEFECT, FIXED; C suite; no live cross-CPU fixture |
| TIG-SEC-028 | MEDIUM | Kernel worker stack retirement vs. parked state | CONFIRMED LIFETIME DEFECT, FIXED; boot self-test and C suite |
| TIG-SEC-029 | HIGH (latent) | Deferred frame release before TLB barrier | CONFIRMED RECLAMATION ORDERING DEFECT, FIXED; C suite and SMP matrix; no deterministic stale-access reproducer |
| TIG-SEC-047 | HIGH | Kernel SMEP/SMAP configuration | FIXED; CPUID-gated CR4 bits, boot assertion, maximum-CPU guest suite; no deliberate #PF negative control |
| TIG-SEC-048 | MEDIUM | Sandbox frame-quota fork amplification | FIXED; shared four-process tree budget and hostile fourth-fork regression |
| TIG-SEC-049 | HIGH | Restricted-process raw network sockets | CONFIRMED AMBIENT-AUTHORITY DEFECT, FIXED; fails-first guest regression, broker descriptors retained |
| TIG-SEC-050 | HIGH | Restricted-process system clipboard | CONFIRMED CROSS-APPLICATION DATA-ACCESS DEFECT, FIXED; fails-first clipboard probe, trusted apps unchanged |
| TIG-SEC-051 | HIGH | Restricted-process `RESOLVE` / DNS | CONFIRMED AMBIENT-AUTHORITY BYPASS, FIXED; in-guest fails-first regression (30→32 probe checks) |
| TIG-SEC-052 | MEDIUM | Restricted-process `NET_INFO` | CONFIRMED NETWORK-CONFIGURATION DISCLOSURE, FIXED; in-guest fails-first regression, trusted path still works |
| TIG-SEC-053 | MEDIUM | Restricted-process `SYSINFO` (33) framebuffer report | CONFIRMED HARDWARE/DISPLAY DISCLOSURE, FIXED; in-guest fails-first regression, trusted report preserved |
| TIG-SEC-054 | MEDIUM | `STAT`/`FSTAT` mount capacity for restricted processes | CONFIRMED FILESYSTEM-STATE OVER-DISCLOSURE, FIXED; in-guest fails-first `STAT` regression, `FSTAT` shares the composer (guard-only) |
| TIG-SEC-055 | INFO | Denied-path versus nonexistent-path oracle across path syscalls | AUDITED, NO DIVERGENCE REPRODUCED; ordering already uniform, seven-arm in-guest probe and structural guard added |
| TIG-SEC-056 | MEDIUM | Implicit stdio descriptor crossing `SANDBOX_SPAWN` | CONFIRMED DESCRIPTOR-BOUNDARY ESCAPE, FIXED; in-guest fails-first (outside file size 14 via inherited fd 0), out-of-root stdio replaced with a console |
| TIG-SEC-057 | MEDIUM | `SCM_RIGHTS` installed out-of-root descriptors into a restricted receiver | CONFIRMED IPC DESCRIPTOR-LAUNDERING, FIXED; in-guest fails-first (fd 5, size 14), denial reuses the truncated-rights path |
| TIG-SEC-058 | MEDIUM | A foreign create displaced another principal's named shared-memory object | CONFIRMED CROSS-PRINCIPAL NAME DESTRUCTION AND FRAME LEAK, FIXED; in-guest fails-first (ENOENT instead of EACCES in `shmiso`), slot reuse now requires an unlinked object |

TIG-SEC-030 through TIG-SEC-043 are recorded in their respective phase sections;
they are not duplicated in this index.

### TIG-SEC-001 — address space freed while a CPU may still use it

**Evidence and root cause.** Two independent source defects allowed
`housekeeping()` to detach and free an address space while a sibling CPU still
had it installed or was still executing a task in it:

1. `group_alive()` considered a group dead as soon as every task was marked
   `Terminated`, even when a task's `runner` owner was still `Some(cpu)`.
2. `switch()` cleared `old.runner` **before** `load_context(next)` installed
   the next CR3. A concurrent desktop `housekeeping()` pass could therefore
   observe no owner and free the page tables still installed on that CPU.

The preserved failure at
[`docs/evidence/smp2-platform-demo-failure.txt`](evidence/smp2-platform-demo-failure.txt)
shows CPU 0 idle with `RIP=0x10`, `RSP` in `BOOT_STACK`, kernel `CR3`, and
`running_pid=None`, immediately after four `platform-demo` thread exits. That is
consistent with a corrupted idle return context after page-table reuse, but the
old code did **not** deterministically reproduce in five stress boots, so this
document does not claim the preserved RIP is proven to be this race.

**Fix.** `group_alive()` now treats a terminated task with a live `runner` as
alive. `switch()` clears the old owner only after the next CR3 is installed.
`housekeeping()` asserts that no task for the PID still has a runner before
detaching the space. A failed cross-CPU TLB barrier leaks the space rather than
freeing it unsafely.

**Verification.** `smp-exit-test` spawns 40 process groups, each with four
spinning threads, and passed with no kernel fault. Seven additional
`q35-smp4-user`/`q35-smp2-user` boots passed, and the SMP matrix passed 6/6.
This is stress evidence, not a deterministic regression test for the old race.

**Remaining limitation.** `housekeeping()` must still wait for an AP that fails
to switch or acknowledge; the assertion converts that situation into a loud
failure rather than silent page-table reuse.

### TIG-SEC-002 — live `mprotect` left remote TLB entries stale

**Root cause.** `AddressSpace::protect()` changed PTEs and flushed only the
calling CPU. A thread still running on another CPU could retain an executable
or writable translation after a W^X or read-only transition. `clear_shared()`
had the same omission when a shared surface was detached.

**Fix.** Both paths now call `arch::smp::mark_tlb_dirty()`. Deferred data-frame
reclamation already performs a bounded shootdown before reuse; the dirty bit
also forces a shootdown for permission changes that free no frame. TIG-SEC-008
makes the acknowledgement itself sequence-stamped rather than counter-based.

**Limitation.** The current barrier is timer-driven, not synchronous inside
`mprotect`. With ordinary processes pinned to CPU 0 this is contained, but it
is **not** a complete live-mapping SMP guarantee. A future JIT on multiple CPUs
must add a synchronous acknowledgement before returning from the permission
change. No remote-CPU `mprotect` regression test exists yet.

### TIG-SEC-003 — terminated sibling retained syscall authority

**Root cause.** `end_group()` terminated the leader and siblings but left every
sibling's capability mask and app kind intact. A sibling still executing on an
AP could enter the syscall gate after the group was declared dead. The
address-space teardown also made it possible for such a task to run with a
detached or replaced `space`.

**Fix.** `end_group()` clears `caps` and `app_kind` for every task in the group.
The syscall gate rejects a terminated current task or a task whose process
leader no longer has a live address space with `EAGAIN`, and switches away
instead of executing the request. Sibling tasks intentionally have no
`space` of their own; the gate resolves the leader's space rather than
rejecting every thread.

**Verification.** `smp-exit-test` passed with repeated concurrent group exits;
the C process/crash containment tests and the full SMP matrix passed.

**Limitation.** The gate is an authority check, not a full audit of every
kernel worker that can be entered from a dying process. Worker ownership still
needs a dedicated lifetime pass.

### TIG-SEC-004 — `sigreturn` accepted a handler-modified post-restore stack

**Classification: CONFIRMED VULNERABILITY.** A `SA_SIGINFO` handler can edit
the writable `ucontext_t` on its stack. The old `sigreturn` validated the
**pre-handler** `saved.frame` (including its selectors, RIP and RSP), then
applied `ucontext` edits to a new frame and never revalidated the result. The
handler could therefore install a post-restore `RSP` in kernel space (and,
by the same missing final check, change the other iretq-visible fields). On the
pre-fix kernel the forged `RSP` was accepted; `iretq` returned to Ring 3 with a
kernel stack pointer, and the child died with SIGSEGV (status 139).

**Evidence.** The failing-first run is preserved in
[`docs/evidence/sigreturn-regression-pre-fix.txt`](evidence/sigreturn-regression-pre-fix.txt).
With the pre-fix `kernel/src/process/signal.rs`, `cargo xtask ctest` reported
`checks=63 failures=3` and `[FAIL] boot 1: sigtest`; the child `c-sigtest-fork`
exited `status=139`. With the fixed kernel the same test passes 63/63 and the
child exits `134` (SIGILL) after the kernel rejects the forged frame with
`EINVAL`.

**Impact.** This is a user-triggerable kernel/user frame-boundary violation and
a denial-of-service hazard. The test demonstrates the stack-pointer case; the
same pre-fix ordering also skipped validation of handler-modified `CS`, `SS`
and RIP. The fix closes that whole class. No privilege escalation or kernel
memory disclosure was demonstrated in this run.

**Fix.** `sigreturn` now applies the user-visible context first and then
validates the final `cs`, `ss`, `rip`, and `rsp` (including the `USER_END`
canonical boundary) before installing it. `rflags` is still sanitized to
arithmetic/condition flags. The regression is the malicious child in
`userland/programs/sigtest.c` (`check_hostile_sigreturn`); it blocks pending
`SIGUSR2` delivery so the pre-fix path reaches the forged frame instead of
being masked by a second handler.

### TIG-SEC-005 — cache read during a truncate claim

**Status: SUSPECTED, fixed defensively.** `fs::truncate()` changes the VFS
first and applies the page-cache truncation while holding an exclusive cache
claim. A concurrent `page_cache::read()` could observe the old cache size after
the VFS size changed, returning cached bytes beyond the new EOF. The current
single filesystem worker and CPU-0 pinning make this hard to reach, and no
deterministic reproducer was obtained; it is not claimed as a demonstrated
data-exposure vulnerability.

The cache read now declines while `exclusive` is set, so the caller falls back
to the authoritative VFS read. Existing cache/mmap C tests pass.

### TIG-SEC-006 — GUI owner cleanup lost the app kind

During this pass, clearing every group task's `app_kind` before reading the
leader's kind made `owner_exit_with_status` receive `None`. The kind is now
captured before the authority-clear loop. This was a correctness regression
introduced and fixed in the same pass, not a pre-existing security finding.

### TIG-SEC-007 — preserved SMP fault is not fully explained

The exact cause of the preserved `q35-smp2-user` fault remains **UNCONFIRMED**.
The teardown race and the TLB acknowledgement race below are real defects on the
same path and are consistent with the evidence, but a deterministic old-code
reproduction was not achieved. The conservative policy remains in force. Do not
describe the SMP corruption investigation as complete.

### TIG-SEC-008 — a stale TLB IPI could acknowledge a newer barrier

**Classification: CONFIRMED CORRECTNESS DEFECT, HIGH.** Source evidence and the
post-fix gate are in
[`docs/evidence/tlb-ack-sequence.md`](evidence/tlb-ack-sequence.md). The old
`shootdown()` recorded each AP's `tlb_acks` counter before sending an IPI, then
waited for the counter to become greater than that snapshot. The counter is
monotonic and not tied to a sequence. An IPI from an earlier barrier could
increment it after the snapshot and be mistaken for acknowledgement of the new
barrier. `housekeeping()` calls `shootdown(0)` with interrupts enabled and can
be interrupted by the timer's `frames::reclaim_deferred()` shootdown, so two
barriers can overlap on the same CPU; independent callers can also overlap.

A false acknowledgement lets the caller free deferred frames while another CPU
may still have a stale translation, which is the same class of failure as
TIG-SEC-001. The preserved fault has not been tied to this race deterministically,
so the finding is fixed and stress-verified rather than called the proven root
cause of TIG-SEC-007.

**Fix.** `shootdown()` publishes a sequence and waits for each CPU's
`tlb_seen >= sequence`; `on_tlb_ipi()` stores the sequence only after `invlpg`
and the CR3 reload. An old IPI cannot satisfy a new request. A timed-out
barrier still leaves frames deferred; no unsafe reuse is introduced.

**Verification.** `STOATOS_HW_ONLY=q35-smp2-user cargo xtask hardware --tcg --mem 1024`
passed the focused `q35-smp2-user` variant 1/1 after the change, and the full
`cargo xtask smp --tcg --mem 1024` gate passed 6/6. Both included the concurrent
page-allocation and process-group teardown checks with no kernel fault. No deterministic pre-fix sequence-race reproducer exists yet; that remains a
coverage gap.

### TIG-SEC-009 — the last COW reference leaked its physical frame

**Classification: CONFIRMED RESOURCE-LIFETIME DEFECT, MEDIUM.** `cow_release()`
removes a frame's reference entry and returns `true` when the count reaches
zero. Both `free_pages()` (used by `munmap`, `MADV_DONTNEED`, `MAP_FIXED`
replacement and rollback) and `release_table()` (the final address-space walk)
used that return value only to decrement `USER_FRAMES`; neither returned the
frame to the allocator. The non-COW branch did free its frame. A process whose
private page was still COW at its last teardown therefore leaked that physical
page permanently. The PTE had already been cleared and the COW reference count
was zero, so this is a leak rather than a use-after-free.

The fix frees the frame after `cow_release()` reports the last reference, in
both paths. The new boot self-test creates a parent and child, drops both, and
requires `frames::stats().free_frames` to return exactly to its starting value.
Evidence and the post-fix log are in
[`docs/evidence/frame-lifetime-and-parser-fixes.md`](evidence/frame-lifetime-and-parser-fixes.md).
The pre-fix kernel was not separately reverted and re-run for this regression.

### TIG-SEC-010 — private file mappings bypassed the sandbox frame quota

**Classification: CONFIRMED QUOTA BYPASS AND ROLLBACK DEFECT, MEDIUM.** The
private-file `mmap` path loads the file and calls
`AddressSpace::map_file_contents()`. That function committed frames with
`frames::alloc_user_zeroed()` without checking `within_quota()`. The sandbox
policy defines `frame_limit` as committed **private data frames**, page tables
excluded. A restricted process with the default 4 MiB floor could therefore map
up to the 64 MiB private-file limit and exceed its budget; repeating the
mapping could exhaust machine memory despite the confinement policy. The
second defect was failure handling: a mid-loop allocation error returned
immediately, leaving earlier frames and the reserved VMA behind.

The fix checks the quota before every page and rolls back all installed pages,
`data_frames` and the VMA on quota or allocation failure. The boot regression
sets a quota one page above the current commitment, asks for a two-page mapping,
and requires both `E`-class failure and unchanged committed frame accounting.
No privilege escalation or code execution was demonstrated; this is erosion of
a resource-confinement policy.

### TIG-SEC-011 — failed copy-out advanced the shared file position

**Classification: CONFIRMED CORRECTNESS DEFECT, LOW.** A deferred read updated
`description.offset` before `copy_out()`. If the user buffer became invalid
while the filesystem worker held the job, `copy_out()` returned `EFAULT`; the
syscall reported the error but the shared open-file description had already
advanced. A retry skipped the bytes that the failed call had read. The result
is now copied first and the offset is committed only on success. No concurrent
unmap/read regression was added; the existing bad-pointer and file tests pass.

### TIG-SEC-012 — NVMe `CAP.MQES` overflowed before the queue check

**Classification: CONFIRMED DEVICE-INPUT OVERFLOW, LOW.** `mqes + 1 < QSIZE`
used 16-bit arithmetic. A controller reporting `CAP.MQES = 0xffff` panics a
debug kernel during probe; the optimized build wraps to zero and rejects the
queue. The comparison now uses widened arithmetic. The normal controller path
is exercised by the hardware gate's read-only NVMe probe; a malicious
controller was not available for testing.

### TIG-SEC-013 — snapshot bank capacity could overflow

**Classification: CONFIRMED DEVICE-INPUT OVERFLOW, LOW.** `SnapshotFs` computed
`(bank_sectors - 1) * 512` in `commit()`, `decode_header()` and `space()`.
`BlockDevice::sector_count()` is device-supplied and may exceed the range whose
byte capacity fits in `u64`. The multiplication can panic a debug build or wrap
in an optimized build. A checked `bank_capacity()` now refuses such a device;
the host regression mounts a fake `u64::MAX`-sector device and expects
`NoSpace` rather than an overflow. This is a robustness defect, not a
demonstrated data exposure: a wrapped capacity would most likely reject a valid
archive rather than accept an invalid one.

### TIG-SEC-014 — a null control buffer installed received SCM_RIGHTS descriptors

**Classification: CONFIRMED DESCRIPTOR-LIFETIME DEFECT, MEDIUM.**
`process::sockets::recvmsg()` derived its installation capacity only from
`msg_controllen`. It then removed bytes and descriptor references from the
AF_UNIX receive queue and installed up to that capacity in the caller's
open-file table. `write_rights()` returns early when `msg_control` is null, so
those installed descriptor numbers were never written to userspace and
`MSG_CTRUNC` was not set. The caller saw a successful receive with its data but
could not close the descriptor; the open-file description and any socket
behind it stayed alive. Reserving the `installed` vector after consuming the
queue also meant an allocation failure there stranded the queue references.

This is reachable by an unprivileged local process and can fill its descriptor
table (`EMFILE`) or retain broker-provided descriptions past the receive that
should have discarded them. No privilege escalation or kernel memory
corruption was demonstrated. The fix makes a null control pointer yield zero
capacity, closes every received descriptor with `MSG_CTRUNC`, and reserves the
installation vector before consuming the queue. `write_rights()` shares the
same capacity helper.

**Evidence.** `fdpass.c::test_null_control_discards()` fails on the pre-fix
kernel at the `MSG_CTRUNC` assertion (ctest: 63 checks, 3 failures); the fixed
kernel passes 63/63. The pre-fix and post-fix commands and excerpts are in
[`docs/evidence/scm-rights-and-inflate-fixes.md`](evidence/scm-rights-and-inflate-fixes.md).

### TIG-SEC-016 — virtio-net truncated a legacy DMA address before the PFN shift

**Classification: CONFIRMED DEFECT (HIGH if the DMA arena can be allocated
above 4 GiB); FIXED WITH LIMITED VERIFICATION.** **Commit:** `5695951`. The legacy virtio queue
address field is a 32-bit page frame number. `virtio_net` computed it as
`(physical_address as u32) >> 12`: the cast to `u32` happens before the shift,
so a DMA arena at or above 4 GiB wraps. At exactly 4 GiB the programmed PFN is
zero; at 4 GiB plus an offset it aliases a different low physical page. The
device could then DMA receive or transmit data into unrelated kernel memory.
This is a latent memory-corruption defect, not an observed QEMU failure: the
1 GiB test guest never allocates a DMA arena above 4 GiB. A high-memory machine
or a guest with enough pressure to place the arena there would trigger it.

**Fix.** The driver now owns the arena as a `DmaBuffer`, allocates it with
`DmaBuffer::allocate_legacy(..., 1)` (which frees and retries if the extent is
not wholly below 4 GiB), shifts the full `u64` address before narrowing, and
checks the resulting PFN range. The receive/transmit descriptors and the queue
reset path use the same owned arena. A failed device reset leaks the arena
rather than allowing reuse while the device may still DMA.

**Verification.** `cargo fmt --all -- --check` and
`cargo check -p stoat-kernel --target x86_64-unknown-none` pass. The virtual
network gate (`cargo xtask nettest --tcg --mem 1024`, 7 checks) passes with the
new ownership and exercises the normal sub-4-GiB transmit/receive path. No
high-physical-address regression was possible in the available 1 GiB QEMU
configuration, so the >4 GiB trigger remains source-level evidence rather than
a reproduced crash.

### TIG-SEC-017 — socket address copy ignored the caller's capacity

**Classification: CONFIRMED CORRECTNESS AND USER-BUFFER OVERRUN DEFECT, LOW.**
**Commit:** `5695951`.
`process::sockets::write_address()` always copied 16 bytes for an IPv4
`sockaddr_in`. `accept`, `getsockname` and `getpeername` pass a value-result
`socklen_t *`; a caller may provide a smaller buffer. The kernel read the
length only to write the result back and ignored the input capacity, so a
16-byte copy could run past the caller's buffer. The C library's `recvfrom`
wrapper had the same shape: it passed the destination address straight to the
kernel without consulting `*address_length`, then reported the full 16-byte
length. The overrun stays inside the calling process's address space; no
cross-process or kernel-memory write was demonstrated.

**Fix.** `write_address()` now reads the caller's capacity before copying,
requires at least the address family's two bytes, copies
`min(16, capacity)` bytes, and still reports the full 16-byte length as POSIX
requires. The `recvfrom` wrapper receives into a local full-size
`sockaddr_in` and copies only the caller's capacity back. This also avoids
touching the caller's address buffer when no capacity pointer was supplied.

**Evidence and regression.** `nettest` now calls `getsockname` with an 8-byte
address buffer followed by a 16-byte `0xa5` canary. On the pre-fix kernel the
guest reported `FAIL sockname-capacity capacity=16 guard=damaged`,
`SUMMARY fail=1`, and `NETTEST_STATUS=1`; the log is
`build/nettest-sockname-prefix.log`. With the fixed kernel it reports
`PASS sockname-capacity capacity=16 guard=intact`, `SUMMARY fail=0`, and
`NETTEST_STATUS=0` (`build/nettest-sockname-fixed.log`). The raw
`STOAT_SYS_RECVFROM` ABI still has no address-capacity argument, so a process
issuing that syscall directly must supply a full 16-byte destination; the
supported libc wrapper is protected. The missing ABI capacity argument is a
remaining hardening limitation, not a reason to claim the syscall is safe for
arbitrary callers.

### TIG-SEC-018 — virtio MSI-X table bounds were not checked before programming entries

**Classification: CONFIRMED DEVICE-INPUT MEMORY-SAFETY DEFECT, LOW.**
**Commit:** `5695951`. Both
virtio drivers trust device-supplied PCI MSI-X metadata. `virtio_net`
programmed two table entries unconditionally; a function declaring a one-entry
table received writes at `entry + 4`, past the mapped 16-byte entry, which can
fault the kernel or modify adjacent MMIO. `virtio_blk` also added the
untrusted table offset to the BAR base without a checked add, and its
capability walk could read the table-offset register through a wrapped `u8`
offset when the capability sat in the final configuration dword. These are
malicious- or malformed-device reachability defects, not a user-process
privilege boundary.

**Fix.** `virtio_net` rejects tables with fewer than two entries before
programming receive and transmit vectors. Both drivers reject a capability
that cannot supply the required `cap + 4` read and use `checked_add` for the
BAR-plus-offset address. Normal devices and the legacy INTx/polling fallbacks
are unchanged.

**Verification.** The virtual-network gate exercises the normal virtio-net
MSI-X path; the boot disk exercises virtio-blk. No malformed MSI-X table
fixture was available, so the malicious-device path is source-verified only.

### TIG-SEC-019 — predictable DNS nonces and unchecked response question

**Classification: CONFIRMED SPOOFING/CACHE-POISONING WEAKNESS, MEDIUM.**
`kernel/src/net/mod.rs` allocated transaction ids from `next_id = 1` on every
boot and source ports from `40000 + DNS_SEED.fetch_add(1) % 20000`, a fixed
compile-time sequence. `kernel/src/net/dns.rs::parse_response()` checked the
id and header but did not require exactly one question, did not compare the
question name to the outstanding query, and returned the first A record even
when its owner name was unrelated. An attacker able to deliver a forged UDP
datagram from the configured resolver address (for example on the local
segment) could predict both nonce components and poison the cache without
knowing the query contents.

**Fix.** `DnsState::new()` seeds a per-boot SplitMix64 state from the kernel
CSPRNG when ready, falling back to boot timing/address entropy (the fallback is
not claimed to be cryptographic). Every query draws a random id and a random
ephemeral source port; bind collisions are retried eight times. The parser now
requires one question, compares it to the stored query case-insensitively,
parses compressed names with a backward-pointer and jump bound, follows a
bounded CNAME chain, and accepts an A record only when its owner is the
question or the current CNAME target. `classify_for()` ignores wrong ids and
wrong questions so a forged packet cannot end the lookup.

**Verification.** Host DNS tests cover wrong-id, wrong-question, unrelated
answer-owner and CNAME-chain packets. `cargo xtask dnstest --tcg --mem 1024`
passes 29 checks, including a forged response carrying the right id but a
mutated question followed by the real response; the guest receives the real
address. The earlier `dnstest` initramfs oversize blocker was fixed by building
only `dnstest` in `xtask/src/scenario15.rs`; startup payload is now 5498 KiB.

**Remaining risk.** The fallback seed is not a substitute for a ready CSPRNG;
the resolver has no DNSSEC or source-port/ID collision history. No off-path
Internet attacker was simulated.

### TIG-SEC-020 — joined thread resources were unmapped while a CPU still owned the thread

**Classification: CONFIRMED LIFETIME DEFECT, HIGH.**
`Scheduler::release_thread_resources()` immediately removed the target thread's
stack and TLS mappings and cleared its thread-slot bit. A sibling could call
`THREAD_JOIN` on another CPU while the target was marked `Terminated` but still
had `runner = Some(cpu)` (the scheduler explicitly allows that window and
`group_alive()` treats it as alive). The target could therefore still be
executing Ring 3 or its exit path with a mapping that the joiner had just
removed. Slot reuse was separately guarded by `runner.is_none()`, so this was a
live-mapping teardown rather than a table-slot overwrite.

**Fix.** A task now records `release_pending` when a join asks for its
resources while `runner` is set. The owning CPU calls
`release_thread_resources_now()` only after it installs the next CR3 and clears
`runner`; repeated joins observe the pending state and do not double-free. The
thread slot is not marked `released` (and therefore not reusable) until that
point.

**Verification.** `q35-smp2-user` 25/25, including 40 concurrent process-group
exits with Ring 3 workers and the SMP allocation stress, and `ctest` 63/63 on
two boots. There is no deterministic pre-fix reproducer; attribution to the
preserved SMP crash is not claimed.

### TIG-SEC-021 — raw `RECVFROM` wrote an unchecked 16-byte address

**Classification: CONFIRMED USER-BUFFER OVERRUN, HIGH.**
The ABI 1.2 `STOAT_SYS_RECVFROM(fd, buffer, length, address)` has no
`socklen_t` argument. The kernel called `write_address(s, a[3], 0, ...)`, which
treated a null length pointer as a 16-byte capacity and copied the whole
`sockaddr_in` to `a[3]`. The libc wrapper hid this by receiving into a local
full-size object, but a direct syscall caller passing a 2-, 4- or 8-byte object
had the kernel overwrite the bytes after it.

**Fix.** ABI 1.15 adds `RECVFROM2` (119). Its fourth argument points to a
24-byte record: caller `capacity: u32`, output `length: u32`, then 16 address
bytes. The kernel validates the record, rejects capacity below 2 before
consuming the datagram, and writes at most `min(capacity, 16)` address bytes.
The old `RECVFROM` now returns `EINVAL` for a non-null address instead of
writing; a null-address call still receives payload. libc uses the new record
and preserves the old public `recvfrom()` behaviour, including reporting the
full 16-byte address length after a truncated copy.

**Verification.** `nettest` passes the ICMP receive with an 8-byte destination
and an intact guard canary, and a direct old-syscall probe returns `-EINVAL`
with the guard intact. `ctest` 63/63 and the protocol ABI test (63 calls,
header consistency) pass. The old raw entry point is deliberately constrained;
compatibility impact is documented in `docs/ABI.md`.

### TIG-SEC-022 — shared mappings released while a sibling could still run

**Classification: CONFIRMED LIFETIME DEFECT, MEDIUM.**
`Scheduler::end_group_with()` called `AddressSpace::release_all_shared()` as
soon as it marked every group task `Terminated`. A sibling can still have
`runner = Some(cpu)` at that point and may be accessing a shared surface. The
release cleared its PTEs and dropped the shared-object run reference before the
last user stopped.

**Fix.** The early release is removed. The leader's `AddressSpace` remains
until `housekeeping()` observes that every user task in the group has no
runner; its `Drop` then calls `release_all_shared()` / `detach_shared_vmas()`
after the final TLB barrier. Window removal and descriptor closure still happen
at exit time.

**Verification.** `ctest` 63/63 on two boots and the focused `q35-smp2-user`
gate (25/25) pass, including the concurrent group-exit workload. No dedicated
shared-surface SMP fault injector exists; this is a source-level lifetime fix
with stress coverage.

### TIG-SEC-023 — TLB IPI read the page before the sequence

**Classification: CONFIRMED MEMORY-ORDERING DEFECT, LOW (latent).**
`on_tlb_ipi()` loaded `TLB_PAGE` before `TLB_SEQUENCE`, while `shootdown()`
stores the page and then publishes the sequence with release ordering. The
handler could therefore observe a stale page together with a newer sequence
and acknowledge an invalidation it had not performed. Reloading CR3 still
discards non-global user translations, so the production callers (which use
`shootdown(0)`) were not shown to leave a stale user mapping. An
address-specific kernel/global mapping would not be covered by CR3 and was the
latent hazard.

**Fix.** The handler now loads the sequence first (acquire), then the page, so
the release/acquire pair guarantees a matching page for the observed sequence.
The caller-side comment records that address-specific shootdowns are not
supported concurrently with another publication; production paths use the
full-space barrier. A complete per-page queue for concurrent global shootdowns
remains future work.

**Verification.** Source-level only. The focused two-CPU boot exercises the
TLB self-test and the SMP workload without a fault; no cross-CPU `mprotect`
RW→RO/RX/unmap/remap race test was added in this pass.

### TIG-SEC-015 — a small decompression budget panicked in the tar inflater

**Classification: CONFIRMED PANIC/DoS, LOW.** `tar::inflate_zlib()` used
`clamp(4096, max_output.max(1))` for its initial output allocation. Rust panics
when the lower bound exceeds the upper bound, so every call with
`max_output < 4096` panicked instead of reporting `TooLarge`. `unpack_with()`
passes the remaining member/total decompression budget as that limit, so a
valid compressed initramfs member near the total budget could abort the kernel
(`panic = "abort"`) or a host unpack tool. The archive cannot cross a privilege
boundary by itself; the security relevance is the availability failure and the
contradiction of the function's documented bounded-allocation contract.

The fix rejects zero output immediately and uses `max(4096).min(max_output)`
so a small legal budget gets a small buffer. The regression covers 0-, 1- and
2-byte limits and a two-member archive whose remaining total budget is below
the old lower bound. On the pre-fix source the targeted test panicked at
`tar.rs:205:49` with `min > max. min = 4096, max = 2`; after the fix the host
suite passes 60/60.

### TIG-SEC-024 — TLB request publication could pair a sequence with the wrong page

**Classification: CONFIRMED CONCURRENCY DEFECT, HIGH (latent; no reproduced
privilege escalation).** `shootdown()` wrote `TLB_PAGE` and then advanced
`TLB_SEQUENCE`; two publishers could interleave those stores, so an older
shooter could observe an acknowledgement produced for a newer page. The
address-specific path could then release a frame while a target still held a
translation to it. The same entry path could also re-enter from a timer while
the outer publisher held the lock.

**Fix.** `TLB_PAGE`/`TLB_SEQUENCE` are now a seqlock: even values are stable,
odd values mean a publisher is replacing the payload. `on_tlb_ipi()` retries
until it reads a stable `(sequence, page)` pair. `TLB_LOCK` serialises
publishers, and a per-CPU `TLB_ACTIVE` flag makes a nested timer request return
zero acknowledgements instead of spinning on the outer invocation. Every
caller treats fewer than `online - 1` acknowledgements as a failed barrier and
keeps frames deferred.

**Verification.** Source-confirmed. `cargo xtask smp --tcg --mem 1024` passed
6/6 variants on the fixed tree; the two- and four-CPU acceptance workloads ran
their TLB self-test, allocation stress and group-exit stress without a kernel
fault. No deterministic pre-fix interleaving was captured, and the preserved
SMP crash remains unattributed.

### TIG-SEC-025 — `RECVFROM2` consumed a datagram before rejecting a read-only record

**Classification: CONFIRMED DATAGRAM-LOSS DEFECT, MEDIUM.** `recvfrom_call()`
read the caller's capacity and received into a kernel buffer before writing the
source record. A read-only or otherwise unwritable record failed only in the
final `user_output`, after `net::recvfrom` had removed the packet. The caller
got `-EFAULT` and the packet was lost.

**Fix.** The complete `8 + capacity` record range is validated for write before
the receive. A bad record now returns `-EFAULT` without consuming anything.
The capacity is still bounded to `sockaddr_in` and the write is still capped at
the declared capacity.

**Verification.** New `nettest` case `recvfrom2-record-fault` maps a record,
sets its capacity, changes the page to `PROT_READ`, then calls `RECVFROM2`.
With the fix the result is `-EFAULT`, the record is untouched and the queued
echo reply remains available (`untouched=yes reply=yes`). With the
prevalidation temporarily removed, the same image reports
`status=-14 untouched=yes reply=no` and the check fails; evidence is in
`build/validation/phase9-nettest-failsfirst.log`. The fixed rerun passes 8/8
checks.

### TIG-SEC-026 — failed `fork_copy` released the parent's shared references

**Classification: CONFIRMED LIFETIME DEFECT, MEDIUM.** The child VMA list was
cloned before each shared file/object mapping reference was retained. On a
retain failure, `abandon_tables()` freed page tables but the partially cloned
VMA list was left in the child. Dropping the child then called
`detach_shared_vmas()` and released references owned by the parent, potentially
freeing a shared object or cache while the parent still mapped it.

**Fix.** `fork_copy` now tracks exactly the references acquired by this child.
On failure it releases only those references, clears `child.vmas`, then
abandons the child tables, so `Drop` cannot double-release the parent's
references. The ordinary success path is unchanged.

**Verification.** Source-confirmed; `ctest` passes 63/63 on two boots,
including the fork, shared-memory and persistence tests. No deterministic
allocation-failure injector was added for the retain-failure path, so this is
not a fails-first demonstrated fix.

### TIG-SEC-027 — GUI fixed-slot remap could keep a stale surface translation

**Classification: CONFIRMED CROSS-CPU DEFECT, MEDIUM.** `map_shared()` replaced
PTEs at a fixed surface address without invalidating the local TLB, and did not
request a remote barrier. A resize/unmap/remap could therefore leave a CPU
using the previous surface frame through an old translation.

**Fix.** Every replaced leaf is flushed locally when the address space is
active, and the mapping change marks the global TLB dirty epoch. The failure
rollback also clears and flushes the partially installed leaves before marking
the epoch and releasing the run reference.

**Verification.** Source-confirmed; `ctest` 63/63, including `cachetest`,
`shmtest` and the GUI/vm tests. The cross-CPU live remap fixture described in
the Phase 9 brief is not yet implemented, so the remote barrier is covered by
source inspection and the SMP acceptance workload, not by a targeted stale-TLB
observation.

### TIG-SEC-028 — kernel worker stack was reusable before the worker was parked

**Classification: CONFIRMED LIFETIME DEFECT, MEDIUM.** `join_worker()` treated
the worker's `FINISHED` flag as proof that its static stack was free. The
worker sets that flag before entering its permanent kernel sleep, so a new
worker could overwrite the stack while the old task was still executing its
parking sequence. Two simultaneous joiners could also retire the same slot.

**Fix.** Retirement now requires the scheduler to show the task in
`KernelSleep(u64::MAX)` with no CPU runner, and a `compare_exchange` claims the
slot so only one joiner can retire it. A second joiner continues waiting or
times out rather than reusing the stack.

**Verification.** Source-confirmed; the boot self-test reports
`kernel threads: ok (spawn, sleep/wake, exit, join and slot reuse on 6 guarded
stacks)` and `ctest` passes 63/63. No pre-fix reproducer was captured.

### TIG-SEC-029 — deferred frames could be reclaimed before the TLB barrier

**Classification: CONFIRMED RECLAMATION ORDERING DEFECT, HIGH (latent).**
Several paths cleared PTEs and freed private frames before publishing
`TLB_DIRTY` (`unmap_range`, `remap_fixed_anonymous`, `discard`, eager-map
rollback, `cow_copy`, and `AddressSpace::Drop`). `frames::free` queues a frame
with the current epoch, and the timer drains frames whose sequence is below the
epoch.
A timer interrupt between the free and the mark could therefore reuse a frame
while another CPU still had a stale translation to it. `detach_shared_vmas()`
had the same ordering hazard when dropping the last shared-object reference.

**Fix.** Publish the dirty epoch before any path that can return a frame or
release a shared mapping reference, mark at the start of address-space
destruction, and mark centrally in `free_pages` so future callers cannot omit
the barrier. `cow_copy` also flushes the replaced leaf and marks before the
last COW reference can free the old frame. The timer's existing drain still runs
only after a successful full-space shootdown; an unresponsive CPU leaves frames
queued.

**Verification.** Source-confirmed. `ctest` 63/63 and the 6/6 SMP matrix pass
on the fixed tree. There is no deterministic interleaving reproducer that
shows a frame being reused under a stale translation; the conclusion rests on
the ordering in the allocator, timer and teardown paths.

**Phase 9 audit commit.** The implementation and regression changes above are
recorded in local commit `6a99624` on `main` (not pushed). The evidence logs
named in this section are generated under `build/validation/`.

## Attack-surface coverage

| Area | Status | Notes |
| --- | --- | --- |
| Syscall dispatch and user pointers | REVIEWED (bounded) | Existing Rust `syscall-test`, C `badptr`/isolation tests; pointer/range helpers inspect complete ranges before copies. Not an exhaustive per-syscall proof. |
| ELF loading | REVIEWED (bounded) | `stoat-elf` validates headers, bounds, W^X, overlap, entry, TLS and stack size; host tests plus malformed-executable guest tests. Dynamic relocations/symbol resolution not re-audited here. |
| Signals / `sigreturn` | REVIEWED, fixed and fails-first tested | TIG-SEC-004; post-ucontext selectors, RIP/RSP and flags validated. Queued signals/job control remain absent. |
| Page tables / COW / shared memory | PARTIAL | TIG-SEC-009/010 return last COW frames and enforce the private-file frame quota; TIG-SEC-024/027/029 close a TLB publication race, a fixed-surface remap hole and several free-before-barrier windows. Page-table and frame lifetime invariants exercised by SMP memory stress; full walk/overflow audit remains open, and no live cross-CPU stale-translation fixture exists. |
| Process/thread lifetime | REVIEWED, fixed | TIG-SEC-001/003/020/026/028; slot reuse, join and fork-reference rollback paths stress-tested. Multiple concurrent joiners and detached-thread matrices remain incomplete. |
| Scheduler / SMP | PARTIAL | Global scheduler lock, owner checks, teardown barrier tested; TIG-SEC-024 serialises TLB publishers and TIG-SEC-029 orders frame release behind the barrier. Exact pre-existing corruption attribution blocked. |
| IPC / `SCM_RIGHTS` | REVIEWED, fixed | TIG-SEC-057: `recvmsg` now checks each received descriptor against the receiver's current sandbox and drops an out-of-root `File`/`Dir` through the same `MSG_CTRUNC` path as an over-capacity batch; pipes/sockets/console/shared memory are unaffected. Sender-side parse keeps `EOPNOTSUPP`/`EINVAL`/`EBADF`. The legitimate in-root transfer and the out-of-root drop are both confirmed in-guest by the same sibling pair in one run. Malformed-control fuzzing not extended. |
| Shared memory / named objects | REVIEWED, fixed | TIG-SEC-058: `create_owned`/`create_anonymous` reused a still-named object's slot, so a foreign create destroyed another principal's name and leaked its frames; reuse now requires an unlinked object. `shmiso` proves cross-root `SHM_OPEN`/`SHM_UNLINK`/`O_CREAT` denial, creator-exit survival, name reuse, fork inheritance, attach/detach accounting and that a restricted process cannot map a descriptor it does not hold. Not proven: other escapes (paths, sockets, broker grants, forged ids) and the 16-object table as an availability bound. |
| Sandbox / descriptor boundary | REVIEWED, fixed | TIG-SEC-056: a `File`/`Dir` on the spawner's stdio was inherited implicitly by `SANDBOX_SPAWN` and survived `apply_sandbox`; out-of-root stdio is now replaced with a console. Explicit spawn-map descriptors remain capability grants by design, and descriptor consumers gate on table membership via `lookup()`. `SCM_RIGHTS` passing is covered by TIG-SEC-057 and shared-memory descriptors by TIG-SEC-058. |
| Filesystem / page cache | PARTIAL | Truncate/mmap claim and TIG-SEC-005 hardening; TIG-SEC-011 fixes deferred-read offset delivery; TIG-SEC-013 bounds snapshot capacity; TIG-SEC-015 bounds small decompression budgets; TIG-SEC-054 scopes mount capacity out of `STAT`/`FSTAT` for restricted callers; TIG-SEC-055 verifies that a denied path and a nonexistent path are indistinguishable across arms 6/7/8/24/25/26/34–37/58/68 and guards the ordering. Journal/recovery, rename atomicity and crash consistency not exhaustively audited. |
| AHCI / NVMe | PARTIAL | Read-only capability probes only; TIG-SEC-012 widens `CAP.MQES` arithmetic. DMA buffer and PRP/list lifetime audit remains. |
| USB / xHCI | PARTIAL | Descriptor and report lengths are bounded; stale short-IN bytes are zeroed. No malicious physical device or full event-ring lifetime test. |
| PCI / IOMMU / DMA | PARTIAL / BLOCKED | BAR/IRQ claims and read-only probes exist; TIG-SEC-016/018 bound virtio DMA PFNs and MSI-X table programming; no IOMMU isolation. Do not claim DMA isolation against malicious devices. |
| Network / IPC | PARTIAL | smoltcp-backed stack; DNS parser has mutation tests and bounded lengths. TIG-SEC-014 fixes a descriptor-lifetime leak in `recvmsg`; TIG-SEC-016 bounds legacy virtio-net DMA addressing; TIG-SEC-017 fixes short socket-address buffers and is fails-first tested; TIG-SEC-025 prevalidates the `RECVFROM2` source record and is fails-first tested. TCP state/timing and the remaining `SCM_RIGHTS` matrix still need review. |
| GUI / StoatGlass | PARTIAL | Surface geometry, stride, byte lengths and ownership checks; TIG-SEC-027 flushes replaced surface leaves and publishes a global TLB dirty epoch. No redesign; GUI fault attach timeout not resolved. |
| Boot/firmware | NOT REVIEWED (full) | Limine handoff, ACPI/MADT/MCFG parsing and memory-map bounds are partially checked; no adversarial firmware image campaign. |
| Firefox/SpiderMonkey | NOT REVIEWED | Not rebuilt or modified in this phase; existing validation unchanged. |

## Verification actually run

| Gate | Result |
| --- | --- |
| `cargo xtask build` | PASS |
| `cargo xtask test` | PASS: 558 host tests, 0 failures |
| `cargo xtask security --tcg --mem 1024` | PASS: host tests + C suite 63/63 + SMP matrix 6/6, no kernel fault |
| `cargo xtask security --tcg --mem 1024` after TIG-SEC-008 | PASS: 558 host tests, C suite 63/63, SMP matrix 6/6, no kernel fault |
| `cargo xtask security --tcg --mem 1024` after TIG-SEC-009..013 | PASS for host tests and C suite: 559 host tests, 63/63 C checks; `q35-smp1`, `q35-smp4`, `pc-smp2`, `q35-ioapic-intx-smp2` each 0 failures; invocation cut by the 295 s tool limit during `q35-smp2-user` |
| Focused `q35-smp2-user` rerun after the timeout | First rerun FAILED the two-CPU `smp-mem-test` (`distinct_cpus=1 mask=2`) and timed out; immediate rerun PASS 25/25. Unexplained intermittent failure, not counted as a matrix pass. |
| Focused `q35-smp4-user` rerun | PASS: 25/25, no kernel fault |
| `cargo xtask ctest --tcg --mem 1024` after TIG-SEC-008 | PASS: 63 checks, 0 failures, two boots |
| `cargo xtask ctest --tcg --mem 1024` | PASS on fixed kernel: 63 checks, 0 failures; two boots |
| `cargo xtask ctest --tcg --mem 1024` after TIG-SEC-009/010 | PASS: 63 checks, 0 failures; boot log records both new memory self-tests |
| `cargo fmt --all -- --check` after TIG-SEC-014/015 | PASS |
| `cargo check -p stoat-kernel --target x86_64-unknown-none` after TIG-SEC-014/015 | PASS |
| `cargo xtask test` after TIG-SEC-014/015 | PASS: 560 host tests, 0 failures |
| `cargo test -p stoat-vfs --lib` after TIG-SEC-015 | PASS: 60 tests, 0 failures, including the small-budget regression |
| `cargo xtask ctest --tcg --mem 1024` after TIG-SEC-014/015 | PASS: 63 checks, 0 failures, two boots; `fdpass` includes the null-control regression |
| Pre-fix `fdpass` ctest (null-control guard removed) | Expected FAIL: `fdpass` failed the `MSG_CTRUNC` check; 63 checks, 3 failures |
| Pre-fix targeted tar regression | Expected FAIL: `min > max. min = 4096, max = 2` panic |
| `cargo test -p stoat-vfs --lib` after TIG-SEC-013 | PASS: 59 tests, 0 failures, including the huge-capacity regression |
| `cargo xtask ctest` against pre-fix `sigreturn` | Expected FAIL: 63 checks, 3 failures; child status 139. Evidence: `docs/evidence/sigreturn-regression-pre-fix.txt` |
| `STOATOS_HW_ONLY=q35-smp2-user cargo xtask hardware --tcg --mem 1024` after TIG-SEC-008 | PASS: focused `q35-smp2-user` 1/1, no kernel fault |
| `cargo xtask smp --tcg --mem 1024` after TIG-SEC-008 | PASS: full hardware gate 6/6, no kernel fault |
| Pre-fix TIG-SEC-008 comparison | Five focused `q35-smp2-user` boots with the old counter ack: 5/5 PASS, no reproduction; attribution remains unconfirmed |
| `cargo xtask smp --tcg --mem 1024` | PASS 6/6 variants |
| Extra `q35-smp4-user` boots | 4/4 PASS after the fixes |
| Extra `q35-smp2-user` boots | 3/3 PASS after the fixes |
| `q35-smp4` standard (no stress apps) | PASS |
| `cargo xtask smoke --tcg --mem 1024` | PASS: 94 checks, 0 failed; two boots and Notes persistence |
| `cargo xtask smoke02 --tcg --mem 1024` | PASS: 150 checks, 0 failed; isolated apps and reboot persistence |
| `cargo xtask interactions --tcg --mem 1024` | PASS: 114 checks, 0 failed; cross-window operations and reboot |
| `cargo fmt --all -- --check` after TIG-SEC-016/017 | PASS |
| `cargo check -p stoat-kernel --target x86_64-unknown-none` after TIG-SEC-016/017 | PASS |
| `cargo xtask nettest --tcg --mem 1024` after TIG-SEC-016 | PASS: 7 checks, 0 failures; normal virtio-net DMA path |
| Pre-fix `getsockname` capacity probe (TIG-SEC-017) | Expected FAIL: `sockname-capacity ... guard=damaged`, guest `SUMMARY fail=1`; evidence `build/nettest-sockname-prefix.log` |
| `cargo xtask nettest --tcg --mem 1024` after TIG-SEC-017 | PASS: 7 checks, 0 failures; `sockname-capacity ... guard=intact`; evidence `build/nettest-sockname-fixed.log` |
| `cargo fmt --all -- --check` and kernel check after TIG-SEC-018 | PASS |
| `cargo xtask test` after TIG-SEC-016/017/018 | PASS: 560 host tests, 0 failures |
| `cargo xtask ctest --tcg --mem 1024` after TIG-SEC-016/017/018 | PASS: 63 checks, 0 failures, two boots; `fdpass` and Unix-socket tests retained |
| `cargo xtask nettest --tcg --mem 1024` final after TIG-SEC-018 | PASS: 7 checks, 0 failures; `sockname-capacity ... guard=intact`; evidence `build/nettest-final-20261116.log` |
| `STOATOS_HW_ONLY=q35-smp2-user cargo xtask hardware --tcg --mem 1024` after TIG-SEC-018 | PASS: 1/1 variant, 25 checks, 0 failures, no kernel fault; two CPUs observed |
| `cargo xtask dnstest --tcg --mem 1024` after image repair and DNS fixes | PASS: 29 checks, 0 failures; initramfs 2548 KiB, startup payload 5498 KiB; wrong-id and wrong-question forged responses ignored |
| `cargo xtask nettest --tcg --mem 1024` after TIG-SEC-021 | PASS: 7 checks, 0 failures; ICMP 8-byte destination `guard=intact`, raw old call `result=-22 guard=intact` |
| `cargo test -p stoat-protocol --lib` after ABI 1.15 | PASS: 18 tests, 0 failures; 63-call density/header consistency retained |
| `cargo xtask test` after Phase 8 fixes | PASS: 560 host tests, 0 failures |
| `cargo xtask ctest --tcg --mem 1024` after Phase 8 fixes | PASS: 63 checks, 0 failures, two boots |
| `STOATOS_HW_ONLY=q35-smp2-user cargo xtask hardware --tcg --mem 1024` after Phase 8 fixes | PASS: 1/1 variant, 25 checks, 0 failures; two CPUs, concurrent group exit |
| `cargo fmt --all -- --check` and kernel check after Phase 8 fixes | PASS |
| `cargo fmt --all -- --check` and kernel check after Phase 9 fixes | PASS |
| `cargo xtask test` after Phase 9 fixes | PASS: 563 host tests, 0 failures |
| `cargo xtask ctest --tcg --mem 1024` after Phase 9 memory fixes | PASS: 63 checks, 0 failures; two boots; rerun after the final `cow_copy`/`free_pages` ordering edits (`phase9-ctest-final3.log`) |
| `cargo xtask nettest --tcg --mem 1024` after TIG-SEC-025 | PASS: 8 checks, 0 failures; `recvfrom2-record-fault status=-14 untouched=yes reply=yes` |
| Pre-fix `recvfrom2-record-fault` comparison | Expected FAIL: `status=-14 untouched=yes reply=no`, `SUMMARY fail=1`; evidence `build/validation/phase9-nettest-failsfirst.log` |
| SMP baseline runs before edits | 4 consecutive `cargo xtask smp --tcg --mem 1024` runs: 6/6 variants each, no kernel fault |
| `cargo xtask smp --tcg --mem 1024` after TLB/memory fixes | PASS 6/6 on the final full run; evidence `build/validation/phase9-smp-final2.log` |
| First final SMP matrix run | FAILED `q35-smp2-user` before the test workload was lengthened: all four `smp-mem-test` workers ran on CPU 1, guest printed `distinct_cpus=1 mask=2 ... FAIL`, and the harness waited out its PASS timeout; no kernel fault. Evidence `build/validation/phase9-smp2-user-first-failure.log` |
| Focused `q35-smp2-user` after the workload fix | PASS 25/25 twice in a row (`phase9-smp2-user-hardened2.log`, `hardened3.log`), 2400 alloc/free rounds on two distinct CPUs, no data errors; PASS again after the final COW/free ordering edits (`phase9-smp2-user-final-cow.log`) |
| `cargo xtask smp` after the workload fix | PASS 6/6 variants, no kernel fault, repeated three times (`phase9-smp-final2.log`, `phase9-smp-final3.log`, `phase9-smp-final4.log` after the final COW/free ordering edits) |
| MSI-X malformed-table fixture | NOT RUN; source-level bounds only |
| Cross-CPU `mprotect`/unmap/remap race fixture | NOT RUN; TIG-SEC-002 remains timer-driven and TIG-SEC-023 source-only |

Not run in this pass (coverage gap, not a pass): `ux`, `apps`, `sdk`,
`diskfull`, `disk-fault`, `gui-fault`, `bootlimit`, fault-injection suites,
host fuzzers, and all physical-hardware validation. The full six-variant SMP
matrix was run; it had one first-run failure in `smp-mem-test` that was a
test-workload sizing race, not a kernel fault (see below), and then passed 6/6
twice after the workload was lengthened. No live cross-CPU permission-race
fixture, malformed MSI-X fixture or hostile-disk fixture was added. The new
`cargo xtask security` command is intended as the repeatable gate for the
kernel/C/SMP tests above, not as proof that the unrun suites are clean. The
GUI-fault attach-timeout flake was not reproduced or resolved in this pass.

**First-run SMP failure, preserved.** The first final matrix boot of
`q35-smp2-user` printed `smp-mem-test: distinct_cpus=1 mask=2 threads=4
rounds=600 errors=0` followed by `FAIL`. The desktop and all other checks kept
running; there was no kernel exception. The four workers completed 600
alloc/free rounds entirely on CPU 1 because the short workload finished before
the BSP timer redistributed one to CPU 0. The existing `smp-test` CPU-bound
workload already runs for 500 ms for this reason. The acceptance workload now
uses 600 rounds per worker (2400 total), yields once after `START`, and gives
the scheduler a 900 ms window; this changes test duration, not kernel
scheduling or expected pass criteria. Focused `q35-smp2-user` passed twice with
`distinct_cpus=2 mask=3 ... rounds=2400 errors=0`, and the full matrix passed
6/6 twice. Evidence: `build/validation/phase9-smp2-user-first-failure.log`,
`phase9-smp2-user-hardened2.log`, `phase9-smp2-user-hardened3.log`,
`phase9-smp-final2.log`, `phase9-smp-final3.log`.

## Phase 10 — live cross-CPU revocation and SMP diagnostics

### TIG-SEC-030 — AP TLB shootdown could wait for its own acknowledgement

- **Component:** `kernel/src/arch/smp.rs`, `kernel/src/arch/apic.rs`, `kernel/src/arch/interrupts.rs`.
- **Trigger:** an AP performed a post-syscall `mprotect`/`munmap` barrier (or a timer/deferred-frame barrier) while another CPU was issuing a request, or an AP was itself the publisher.
- **Root cause:** `shootdown_after_publish` iterated only `CPUS.iter().skip(1)` (the APs) and never excluded the caller. An AP publisher therefore waited for a TLB acknowledgement from itself. Its fixed-vector IPI could not be delivered while it was spinning with interrupts disabled, so the request timed out. The timer could delay the pending request until another fixed IPI, which made one request’s acknowledgement appear on the following sequence and obscured the deadlock. A competing publisher could also hold the publisher lock while waiting, leaving both CPUs waiting on each other.
- **Reachability:** normal user `mprotect`/`munmap` on a trusted SMP workload, and kernel timer reclamation on any system with more than one CPU. This is an availability/correctness defect, not a demonstrated privilege escalation.
- **Impact:** a multi-second stall or permanent wedge of both CPUs, a missed hardware-gate deadline, and a false sense that a remote mapping had been revoked. It does not itself expose a stale writable mapping once the lock path completes.
- **Severity:** high (SMP liveness).
- **Evidence:** manual QEMU monitor inspection during a failed matrix boot showed both CPUs spinning at the same kernel wait loop with `IF=0`; the serial log reported `TLB PASS` followed by a request still pending on the next sequence. The old matrix completed with a deferred request and occasional timeout. The fixed matrix passed twice, 6/6 variants each (`build/validation/phase10-smp-matrix5.log`, `phase10-smp-matrix6.log`).
- **Fix:** target every other online CPU, including the BSP when an AP publishes; skip the caller; deliver requests with NMI so an `IF=0` target can still invalidate and acknowledge; keep a per-target pending flag; acquire the publisher lock with a bounded `try_lock` retry and hold it until acknowledgements are collected; leave frames and the dirty bit queued if any online CPU does not acknowledge.
- **Regression:** `userspace/src/smp_mem_test.rs` cross-CPU RW→RO fixture, plus the existing allocator/frame stress. The fixture warms a writable translation on the accessor CPU before revocation, so a cold page walk cannot produce a false pass. Trusted `smp-mem-test` workers use their spawn argument as a CPU index for deterministic placement; ordinary processes still inherit the CPU-0 containment pin.
- **Validation strength:** source-confirmed deadlock, guest-reproduced, fixed and matrix-tested. NMI reentrancy with a real hardware NMI and CPU hot-plug/offline acknowledgement are not fault-injected; those remain coverage gaps.
- **Commit:** `3fb6959`.

### TIG-SEC-031 — live mapping changes could report success before remote invalidation

- **Component:** `kernel/src/process.rs` syscall return path; `kernel/src/memory/user.rs` dirty publication; `kernel/src/memory/frames.rs` deferred reclamation.
- **Trigger:** a user thread changes a mapping with `mprotect`, `munmap`, `mmap`, `madvise(DONTNEED)`, or a GUI surface map/unmap on one CPU while another CPU continues to use the old translation.
- **Root cause:** these operations marked `TLB_DIRTY` and flushed only the local CPU. Remote invalidation was left to the next BSP timer `reclaim_deferred`, so a syscall could return success while another CPU still held a writable/present translation. TIG-SEC-024/029 ordered page-table publication and frame deferral but did not make syscall completion synchronous.
- **Impact:** a stale write after `mprotect` could modify a page that should be read-only; a stale present translation could access a frame after unmap/remap. If a frame were reclaimed before the remote flush, the stale user mapping could alias a reused frame. That is a memory-confidentiality/integrity risk. No exploit was constructed.
- **Severity:** high.
- **Fix:** after the scheduler lock is dropped, direct live-mapping syscalls (`15 | 43..=45 | 90..=92 | 111`) issue a synchronous full-CPU shootdown and do not return to Ring 3 until every online CPU acknowledges. If acknowledgement is incomplete, the dirty bit is restored and the frames remain deferred; the syscall warning is emitted rather than claiming a complete revocation. NMI delivery makes the wait possible without a target’s `IF` state. The barrier is deliberately after `s.switch`/guard drop so a competing publisher can service its acknowledgement.
- **Evidence:** focused `q35-smp2-user` passed with the barrier and the cross-CPU fixture (`phase10-tlb-pinned1.log`); full matrix passed 6/6 twice (`phase10-smp-matrix5.log`, `phase10-smp-matrix6.log`). **Fails-first limitation:** with the post-syscall barrier disabled, the fixture still passed because unrelated timer/process shootdowns can flush the accessor after the revocation. No isolated fails-first run was established. The fixture also does not yet cover RW→RX, PROT_NONE, frame replacement, COW, shared detach, or concurrent exit.
- **Regression:** the RW→RO fixture is a meaningful two-CPU guest test and fails on the cold-translation defect it was designed to catch, but it is not a complete proof of every revocation path. **TIG-SEC-002 is not marked resolved.**
- **Remaining risk:** deferred file-backed `mmap` completion, COW, and other paths that reschedule cannot use the post-syscall barrier in their current form; timer/containment still covers them. Shared-memory and direct file mappings were not all exercised under two CPUs.
- **Commit:** `3fb6959`.

### Test correction and evidence boundaries

The first Phase 10 fixture wrote the page only after revocation, so a cold page walk would fault even with no remote shootdown. The fixture now writes once while writable, records the accessor CPU, waits for the main thread’s revocation syscall to return, and only then performs the measured write. It also requires a CPU-distinct accessor and a CPU-stable main publisher for each attempt. These are test corrections, not weakening of the assertion; the first-run failure and the exact serial evidence are retained in `build/validation/phase10-smp-matrix4.log` and `phase10-tlb-failsfirst-final.log`.

The matrix still does not reproducibly explain the original Phase 5 corruption. TIG-SEC-030 explains an SMP stall/deadlock that could previously masquerade as a hung stress test, but no evidence ties it to a corrupted frame or task. The historical corruption therefore remains **unresolved**, not attributed to this fix.

### Phase 10 checks actually run

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo check -p stoat-kernel --target x86_64-unknown-none` | PASS |
| `cargo check -p stoat-kernel --release --target x86_64-unknown-none` | PASS |
| `cargo xtask test` | PASS: 563 host tests, 0 failures |
| `cargo xtask ctest --tcg --mem 1024` | PASS: 63 checks, 0 failures, two boots |
| `cargo xtask nettest --tcg --mem 1024` | PASS: 8 checks, 0 failures |
| `cargo xtask dnstest --tcg --mem 1024` | PASS: 29 checks, 0 failures |
| `STOATOS_HW_ONLY=q35-smp2-user cargo xtask hardware --tcg --mem 1024` | PASS 1/1 with the pinned fixture |
| `cargo xtask smp --tcg --mem 1024` | PASS 6/6 twice after the final edits |

Not run in this pass: MSI-X malformed fixtures, high-memory DMA, disk-fault/disk-full, GUI-fault, bootlimit, smoke/smoke02, UX, applications, SDK/native runtime suites, fault-injection harnesses and physical hardware. Those gaps are not passes.

## Phase 11 — NMI shootdown safety and isolated revocation verification

### TIG-SEC-032 — NMI TLB handler could acknowledge an unrelated interrupt

- **Component:** `kernel/src/arch/smp.rs` (`on_tlb_ipi`, `handle_tlb_request`), `kernel/src/arch/interrupts.rs` (`handle_exception`).
- **Trigger:** an NMI-delivered TLB shootdown arrived while the target CPU was inside a device IRQ handler, or a real hardware NMI arrived while a shootdown was pending.
- **Root cause:** `handle_tlb_ipi` unconditionally executed a local-APIC EOI. A fixed-vector IPI has an in-service entry, but an NMI does not. EOI from the NMI path could therefore retire the device interrupt that was interrupted, causing lost or duplicated completions. The real-NMI path also called `log::warn!` from the NMI IST stack; logging can allocate or take the logger lock while the NMI has interrupted the allocator/logger. The no-slot warning and the timeout diagnostic could also allocate from contexts that must remain bounded.
- **Impact:** lost device interrupts, delayed TLB acknowledgement, or a deadlock/corruption in the NMI/allocator/logging path. No privilege escalation was demonstrated.
- **Severity:** high (interrupt and NMI safety).
- **Fix:** split the fixed-vector handler (`on_tlb_ipi`, which EOIs) from `on_tlb_nmi` (which does not). The real-NMI path now records `NMIS` and `NMI_LAST_RIP` with atomics only; the no-slot case increments `TLB_ORPHAN_IPIS`; timeout diagnostics no longer allocate a `String`/`Vec`. Diagnostics are exposed from `/sys/cpu` in task context. The NMI path takes no scheduler, allocator or logging lock.
- **Regression:** the trusted cross-CPU fixture passes with RW→RO and RW→RX after the change. A direct concurrent device-IRQ/NMI fixture was not built, so the EOI defect is source-confirmed and the fix is guest-stress-tested rather than externally fault-injected.
- **Remaining risk:** QEMU does not exercise real hardware NMI delivery, nested physical NMIs, SMM blocking, or CPU hot-plug. NMI latency was not instrumented. Those are explicitly not claimed as hardware-compatible.
- **Commit:** `d6fb101`.

### TIG-SEC-002 — live revocation status after Phase 11

The trusted `smp-mem-test` fixture was strengthened so it can actually distinguish a missing shootdown from an incidental flush:

- The accessor warms a writable translation, records its CPU, and verifies the warm-up itself did not fault.
- The test waits for unrelated boot-time SMP processes to finish; a context switch to another address space would otherwise flush the accessor for the wrong reason.
- The accessor is not timer-preempted while it performs the cross-CPU check. This exemption is limited to the exact trusted `smp-mem-test` task names; ordinary processes, forks, applications and kernel workers retain normal preemption and CPU-0 containment.
- The accessor and revoker must be CPU-stable and distinct. RW→RO, RW→RX, RW→PROT_NONE and a true present→unmapped transition are checked. The unmapped mode removes the VMA and re-maps a fresh fixed page from the SIGSEGV handler; a lazy `MADV_DONTNEED` access is deliberately not used because the VMA would legitimately demand-page a fresh frame.

**Negative control:** a disposable kernel build made `shootdown` return zero without sending any request. With the same quiet window and accessor residency, the fixture printed `TLB FAIL no fault`, proving it observes a stale writable translation when no remote invalidation occurs. Evidence: `build/validation/phase11-tlb-negative-final-serial.log`; the harness timed out waiting for a PASS, which is the expected negative result. The bypass was removed before commit.

**Positive:** with the real barrier, `TLB PASS cross-CPU RW->RO fault`, `RW->RX fault`, `RW->NONE fault` and `unmapped fault` occurred on the same focused run (`build/validation/phase11-tlb-unmapped-positive2.log`), and the full SMP gate passed 6/6 (`build/validation/phase11-smp-matrix4.log`). The test extension is commit `60faba1`.

**Still open:** the direct permission/removal path is now verified for four transitions, but the fixture does not cover frame replacement, COW, shared-memory detachment, file-backed mapping invalidation, mapping destruction during a concurrent thread exit, or concurrent process exit. Deferred file-backed `mmap` completion and COW paths have not received the same isolated negative control. **TIG-SEC-002 is therefore not fully resolved.**

### Test correction

The earlier Phase 10 fixture passed when the post-syscall barrier was disabled because unrelated timer/process shootdowns flushed the accessor. That was a test-validity defect, not evidence that live revocation was correct. The new warm-up, quiet window, resident-accessor policy and negative control address it. The exact failed negative log and the positive log are retained; no assertion was weakened.

### Phase 11 checks actually run

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo check -p stoat-kernel --target x86_64-unknown-none` | PASS |
| Focused `q35-smp2-user` with real barrier | PASS 1/1; RW→RO, RW→RX, RW→PROT_NONE and true unmap |
| Focused negative control (temporary all-shootdowns-zero build) | EXPECTED FAIL: `TLB FAIL no fault`; harness timed out waiting for PASS |
| `cargo xtask smp --tcg --mem 1024` | PASS 6/6 |
| Focused unmapped/protection fixture | PASS; all four modes printed PASS |
| `cargo xtask hardware --tcg --mem 1024` | PASS 14/14 variants, including 4-vCPU workloads |
| `cargo xtask test` | PASS: 563 host tests, 0 failures |
| `cargo xtask ctest --tcg --mem 1024` | PASS: 63 checks, 0 failures, two boots |
| `cargo xtask nettest --tcg --mem 1024` | PASS: 8 checks, 0 failures |
| `cargo xtask dnstest --tcg --mem 1024` | PASS: 29 checks, 0 failures |
| `cargo xtask gui-fault --tcg --mem 1024` | PASS: 47 checks, 0 failures |
| `cargo xtask disk-fault --tcg --mem 1024` | PASS: 151 checks, 0 failures |
| `cargo xtask diskfull --tcg --mem 1024` | PASS: 30 checks, 0 failures |
| `cargo xtask smoke --tcg --mem 1024` | PASS: 94 checks, 0 failures |
| `cargo xtask smoke02 --tcg --mem 1024` | PASS: 150 checks, 0 failures |

Not run in this pass: bootlimit, UX, interactions, applications, SDK/native runtimes, thread/worker fault injection, MSI-X/DMA malformed fixtures, high-memory DMA, and physical hardware. Those gaps are not passes. The historical SMP corruption remains unattributed. Host space was approximately 15 GiB free after validation-artifact pruning.

## Phase 12 — measured page-scoped invalidation and performance baseline

**No new security defect was confirmed in this phase.** The changes below are
a correctness-preserving reduction in invalidation work plus test and lint
cleanup; they do not close TIG-SEC-002 or attribute the historical SMP
corruption. The measurement record is `docs/PERFORMANCE_BASELINE.md`.

### Scope change

Single-page `mprotect`, `munmap` and `MADVISE(DONTNEED)` calls publish the
changed virtual address to the post-syscall barrier. A remote CPU then executes
`invlpg` for that page instead of reloading CR3. The local and NMI paths make
the same distinction. Multi-page ranges, `mmap`/fixed replacement, GUI surface
operations, process teardown, address-space destruction and deferred-frame
reclamation keep the full-address-space barrier.

This is valid only because the syscall changes one leaf in an existing page
table. `user::free_pages` does not free intermediate page-table frames, so a
one-page invalidation cannot leave other virtual addresses covered by a freed
table. StoatOS does not enable PCID, and a CPU switching to the changed address
space reloads CR3. The full barrier remains the default for any path that can
touch more than the named page or whose page list is not carried to the
post-syscall site.

New `/sys/cpu` counters expose `tlb_page_shootdowns`,
`tlb_full_shootdowns` and `tlb_remote_targets`. They count work; they are not a
latency measurement.

### Verification

- `cargo fmt --all -- --check`: PASS.
- `cargo xtask lint`: PASS (kernel, legacy desktop, userspace and host gates).
- Focused `q35-smp2-user`, normal build: PASS with all four revocation modes.
- Full SMP matrix: PASS 6/6.
- Full hardware matrix: PASS 14/14, including 4-vCPU workloads.
- Timer barrier suppressed, page invalidation enabled: all four revocation
  modes PASS. This prevents the periodic full flush from masking the page path.
- Timer barrier suppressed and page invalidation suppressed: the fixture fails
  at `RW->NONE` with `TLB FAIL no fault`. RW→RO and RW→RX still passed in that
  deliberately disabled build; the partial negative is recorded as partial,
  not as a clean per-mode proof.
- All-shootdown negative control from Phase 11 still fails with
  `TLB FAIL no fault`.

**First-run failure:** the first page-specific negative build passed because
the timer's full shootdown masked the missing operation. The control was
repeated with the timer barrier suppressed; the corrected experiment exposed
the failure above. That was a test-control defect, not a kernel regression.

### Performance

TCG desktop measurements are inconclusive: boot and frame composition were
flat or worse, Notes and Alt+Tab medians improved, and several application
launches regressed. No speedup is claimed. The mechanism is a verified
reduction from a CR3 reload to `invlpg` for one-page changes; latency and
throughput on physical hardware remain unmeasured.

### Still open

TIG-SEC-002 remains open for COW replacement, file-backed invalidation,
deferred completion, shared-memory detachment, fixed replacement and
concurrent thread/process teardown. The historical SMP corruption remains
unattributed. NMI behavior on physical hardware, physical hot-plug, thread
lifetime fault injection, MSI-X/DMA malformed fixtures and high-memory DMA
were not added in this phase.

## Phase 13 — fixed-address replacement and direct TLB measurement

**No new security or kernel-correctness defect was confirmed.** Phase 13 added
one missing revocation case and a reproducible TLB barrier benchmark; it did
not close TIG-SEC-002.

### Fixed-address frame replacement

The trusted SMP fixture now performs a cross-CPU `MAP_FIXED` anonymous
replacement after the accessor has cached and touched the old writable leaf.
The replacement clears the old leaf, so the accessor is expected to fault and
the handler installs a fresh page. The test passes only if the retried store
lands in the new frame and the new page contains the accessor marker. A stale
writable translation would instead write the old frame and leave the new page
zero.

Positive result:

```
TLB PASS cross-CPU fixed replacement
smp-mem-test: PASS
```

Evidence: `build/validation/phase13-final-hardware2.log`.

Disposable negative result: only whole-address-space requests were suppressed,
while the timer barrier was suppressed and the four page-scoped modes stayed
enabled. All four page-scoped modes still passed; fixed replacement then
reported `TLB FAIL no fault`. This proves the new case is discriminating for
its required full barrier. Evidence:
`build/validation/phase13-fixed-negative-serial.log`.

The first attempt to run the new case was a fixture defect, not a kernel
failure: it compared the successful `mmap` return address with zero, then
reported the return value as an mprotect failure. Both checks were corrected
and the case now passes. The failed attempt remains in the raw log history.

### TLB implementation audit

Reviewed for the page-scoped change:

- `mprotect`, `munmap` and `madvise` require page-aligned start and length and
  reject zero length before selecting a barrier address.
- `checked_add`/`checked_mul` reject range overflow in `protect`, `discard`,
  `unmap_range` and fixed remapping.
- A one-page request cannot free an intermediate page-table frame; `free_pages`
  clears leaf entries and allocation of intermediate tables remains owned by
  address-space teardown.
- Whole-address-space requests, ranges, fixed replacement, GUI surfaces,
  process teardown and deferred reclamation still use the full CR3 path.
- StoatOS does not enable PCID; switching address spaces reloads CR3.
- Offline CPUs are skipped by the target loop; online targets must acknowledge
  the exact sequence or the caller treats the barrier as incomplete.
- NMI delivery still does not issue a local-APIC EOI; fixed-vector delivery
  still does.

No narrower invalidation was introduced for COW, file-backed, shared-memory or
teardown paths.

### TIG-SEC-037 — the IOAPIC INTx delivery check fails intermittently under a batch of boots

- **Severity:** MEDIUM (reliability; unresolved). Affected subsystem: IOAPIC
  routing / virtio-blk interrupt delivery on `q35-ioapic-intx-smp2`.
- **Symptom:** `cargo xtask smp` fails the variant with
  `IOAPIC interrupt delivery virtio-blk completion arrived through the programmed
  route` while the route itself is programmed
  (`IOAPIC device route real INTx line programmed through the IOAPIC` passes and
  `IOAPIC vector accounting` passes). 22 of 23 checks pass; the guest is otherwise
  healthy (boots to the desktop, no kernel fault).
- **Trigger conditions:** back-to-back boots of six hardware variants in one
  `cargo xtask smp` batch. The same variant in isolation passes 2/2:
  `STOATOS_HW_ONLY=q35-ioapic-intx-smp2 cargo xtask hardware --tcg --mem 512`
  (23 checks, 0 failures) and the full `hardware` gate at 1024 MiB (14/14).
- **Evidence:** `build/validation/phase21b-smp.log` (first failure) and
  `build/validation/phase21b-smp-rerun.log` (reproduced, same check);
  isolation passes in `build/validation/phase21b-hw-512.log` and
  `build/validation/phase21b-hardware.log`.
- **Impact:** a completion interrupt that is expected through a programmed INTx
  route does not arrive (or is not observed) within the check's window when the
  host has just run several guests. A real driver would see a lost interrupt and
  rely on a timeout; the kernel's device path does have polling fallbacks, which
  is why the rest of the boot is unaffected.
- **What was ruled out:** the memory size (512 MiB solo passes, 512 MiB in batch
  fails), the machine type (the same variant passes in the other scenario), and
  a stale image (the failing run builds its own). The one difference that
  remains is the *sequence* of boots, i.e. host load and the time the guest
  takes to reach the test.
- **Status:** **unresolved.** No fix was attempted, because a fix without a root
  cause would be a guess. The assertion was not weakened and the failure is
  preserved in the log.
- **Recommended next step:** instrument the kernel's INTx completion path with a
  counter of interrupts seen per vector and a "route programmed at T, completion
  polled at T+n" timestamp, then run the `smp` batch until it fails and compare
  the two. Also check whether the first boot after `dnstest` inherits a busy host
  timer.

### TIG-SEC-038 — the 128 MiB initramfs budget no longer described a bootable image

- **Severity:** MEDIUM (build-guard correctness; fixed). Affected subsystem:
  boot memory accounting, `xtask/src/main.rs::MODULE_BUDGET_KIB`.
- **Root cause:** `MODULE_BUDGET_KIB` bounds the one boot module a 128 MiB guest
  loads, but the module shares a hole below 8 MiB with the kernel boot ELF. The
  constant was measured when that ELF was 2150 KiB and carried a comment saying
  to re-measure whenever the kernel grows. Twenty phases later the ELF is
  3222 KiB, so the "safe" budget describes an image that panics in Limine's
  high-memory allocator. `cargo xtask bootlimit` has been failing this one check
  since Phase 13, and the failure was recorded as a "boundary" rather than as a
  stale guard.
- **Impact:** the build accepts an image at the advertised budget that cannot
  boot at 128 MiB. The product image is currently below the real limit, so no
  shipped image is affected today; a future 200 KiB of applications would have
  produced a non-booting "verified" image.
- **Reproduction:** `cargo xtask bootlimit --tcg --mem 1024` with the old
  constant: `[FAIL] initramfs of 3328 KiB (the budget) boots at 128 MiB - PANIC:
  High memory allocator: Out of memory`, while the same harness's 512 MiB control
  and damaged-member cases pass.
- **Fix:** re-measured with the current kernel — 3072 KiB still panics,
  **2816 KiB boots** — and set the budget to 2816 KiB, which leaves 256 KiB of
  measured margin below the last failure and 219 KiB above today's 2597 KiB
  test image. The comment now states the dependency on the kernel ELF size and
  the measurement, and `docs/BOOT_MEMORY.md` carries the new numbers.
- **Verification:** `cargo xtask bootlimit --tcg --mem 1024` passes 7/7 with
  `initramfs of 2816 KiB (the budget) boots at 128 MiB - the kernel started`
  (`build/validation/phase21b-bootlimit-2816.log`). The measurement runs that
  established the boundary are `phase21b-bootlimit-3072.log` (fails) and
  `phase21b-bootlimit-2560.log` / `-2816.log` (pass).
- **Related-variant search:** `PAYLOAD_BUDGET_KIB` (9216 KiB, the kernel plus
  initramfs total) carries the same kind of stale measurement; it is not
  reachable today (the debug image is 5819 KiB) and was left unchanged rather
  than re-measured in this pass, because the module budget is the tighter guard
  and the total was not the failing one.
- **Remaining limitation:** the budget is empirical and kernel-size dependent.
  It is now enforced by the gate that measures it, so a future kernel growth
  fails `bootlimit` instead of shipping.

### TIG-SEC-002 status

Verified now:

- RW→RO
- RW→RX
- RW→PROT_NONE
- Present→unmapped
- Fixed-address frame replacement

Still unverified: COW replacement, file-backed invalidation, lazy/deferred
completion, shared-memory detachment, mapping destruction during thread exit,
mapping destruction during process exit, and reclamation ownership after
those operations. **TIG-SEC-002 remains open.**

### Historical SMP corruption

Still unattributed. No new thread-lifetime or scheduler fault injector was
added. Repeated 6/6 SMP and 14/14 hardware passes do not establish a root
cause.

### Phase 13 verification

- `cargo fmt --all -- --check`: PASS.
- `cargo xtask lint`: PASS, all gates clean.
- Focused `q35-smp2-user`: PASS, five revocation cases.
- Fixed-replacement negative: expected FAIL (`TLB FAIL no fault`).
- Full SMP matrix: PASS 6/6.
- Full hardware matrix: PASS 14/14.
- `cargo xtask test`: PASS, 563 host tests.
- `cargo xtask ctest --tcg --mem 1024`: PASS, 63 checks.
- `cargo xtask nettest --tcg --mem 1024`: PASS.
- `cargo xtask dnstest --tcg --mem 1024`: PASS, 29 checks.
- `cargo xtask smoke02 --tcg --mem 1024`: PASS, 150 checks.
- `cargo xtask gui-fault --tcg --mem 1024`: PASS, 47 checks.
- `cargo xtask disk-fault --tcg --mem 1024`: PASS, 151 checks.
- `cargo xtask diskfull --tcg --mem 1024`: PASS, 30 checks.
- `cargo xtask ux --tcg --mem 1024`: PASS, 135 checks.
- `cargo xtask interactions --tcg --mem 1024`: PASS, 114 checks.
- `cargo xtask apps --tcg --mem 1024`: PASS, 52 checks.
- `cargo xtask bootlimit --tcg --mem 1024`: **FAIL, 1 of 7 checks.** The
  documented 3,327 KiB initramfs at the 128 MiB limit panicked in Limine's
  high-memory allocator. The 512 MiB control and damaged-member checks still
  passed. The kernel boot ELF was not changed in Phase 13, so this is recorded
  as an unresolved boot-memory boundary rather than attributed to the test
  addition. Do not raise `MODULE_BUDGET_KIB` or weaken the assertion to turn
  this into a pass.

Not run in Phase 13: SDK/native runtimes, thread/worker fault injection,
MSI-X/DMA hostile fixtures, physical hardware and physical NMI/hot-plug. Those
gaps are not passes.

## Current SMP safety restriction

Only the exact trusted initramfs paths `/bin/smp-test.elf`,
`/bin/smp-mem-test.elf` and `/bin/smp-exit-test.elf` start unpinned. A child
of an already-unpinned acceptance process may inherit that property (this is
how `smp-exit-child` runs); a user process cannot acquire it by choosing a
filename or a path with a matching basename. Every ordinary user process, its
forks, GUI applications, kernel workers and the filesystem worker remain
pinned to CPU 0. This is an operational containment measure, not a finding
that SMP is safe.

## Readiness assessment

The confirmed `sigreturn` kernel-fault vector is fixed and has a real
adversarial regression test. The process-teardown, remote-TLB, last-COW-frame
and private-file quota defects are fixed and covered at boot; the TLB
acknowledgement defect is stress-tested. Phase 8 closed a direct raw-socket
overrun, a DNS response-matching/nonce weakness, a joined-thread mapping
teardown race and an early shared-surface release. The preserved SMP crash
still has no deterministic explanation. StoatOS is **not ready** to remove
CPU-0 pinning or to claim general SMP safety. Phase 10 fixed an AP TLB
shootdown self-deadlock and added a direct live-mapping barrier. Phase 11 found
and fixed an NMI EOI/logging safety defect, and made the cross-CPU fixture
discriminating with a controlled negative run: RW→RO, RW→RX, RW→PROT_NONE and
true unmap now pass with
the barrier, while disabling all remote shootdowns produces `TLB FAIL no
fault`. That verifies RW→RO, RW→RX, RW→PROT_NONE and true unmap, but not frame
replacement, COW, shared-memory detach, file-backed invalidation or concurrent
exit; TIG-SEC-002 therefore remains **unresolved** overall. The
NMI mechanism has not been validated against physical hardware NMIs or CPU
hot-plug. Phase 12 validated page-scoped invalidation for one-page changes and
made the lint gates clean, but did not close TIG-SEC-002 and did not produce a
reliable performance speedup. Phase 13 added fixed-address replacement
coverage and a direct, timer-isolated TLB barrier benchmark; COW, file-backed,
shared-memory, lazy-completion and concurrent-exit paths remain unresolved.
Free host space was approximately 14 GiB after the final validation campaign;
broad fuzzing and the remaining full-system suites were not executed in this
pass.
## Phase 21 — the audio subsystem, and the hostile client

Phase 20 added one genuinely new attack surface: a sound driver, a kernel mixer
and three syscalls that take a user pointer and two user numbers. This phase
audited that surface adversarially and fixed three real defects in it, then went
looking for the same bug classes elsewhere: that search found a stale boot-memory
guard (TIG-SEC-038, fixed) and an intermittent interrupt-delivery failure
(TIG-SEC-037, reproduced and unresolved). The rest of the tree is where Phase
13–20 put it. The previous audits' open items
(TIG-SEC-002, the historical SMP corruption) are unchanged and are reported as
such below.

Method: read every line of `kernel/src/audio/mod.rs`,
`kernel/src/drivers/ac97.rs`, the three syscall handlers, the DMA allocator and
the host harness; then drive the API from the guest the way a hostile program
would, with guard bytes and a real device attached. The adversarial test lives
in the audio image and runs on every `cargo xtask audiotest`.

### TIG-SEC-033 — a refused `AUDIO_CONTROL` still applied half its request

- **Severity:** MEDIUM. Affected subsystem: audio ABI (`AUDIO_CONTROL`, call
  122), `kernel/src/process.rs::audio_control_call`.
- **Root cause:** the handler validated and *applied* `volume`, then validated
  `mute`. A request with a legal volume and an illegal mute returned `EINVAL`
  after the gain had already changed.
- **Affected code path:** `AUDIO_CONTROL(volume, mute)` with `mute > 1` and
  `volume <= 100`.
- **Trigger conditions:** any Ring 3 process; no capability is required.
- **Impact:** a caller that got an error still changed the system's output gain.
  Error handling that assumes "no change on error" is wrong, and an application
  that retries a rejected control request can move the volume with every retry.
  No memory-safety or privilege consequence.
- **Reproduction (observed before the fix):** `cargo xtask audiotest` with the
  new hostile checks reported `tone: hostile control-atomic FAIL detail=-22` —
  the call returned `EINVAL` and the following `AUDIO_INFO` showed `volume=55`,
  i.e. the rejected request had been half applied. Evidence:
  `build/validation/phase21-hostile-pre.log` with the guest serial log from that
  run.
- **Fix:** validate both arguments before applying either. The whole request is
  refused, or all of it is applied.
- **Regression test:** `tone` (the audio image's program) now runs twelve
  hostile API checks before it plays, including `control-atomic`, which sets a
  legal volume and an illegal mute and then requires `EINVAL` *and* the
  unchanged `volume`/`muted` from a fresh `AUDIO_INFO`. The harness checks both
  the per-call lines and the summary; `cargo xtask audiotest` now runs 18 checks
  instead of 16.
- **Related-variant search:** the multi-argument handlers were read for the same
  ordering. `NOTIFY` (the closest analogue: two buffers plus a global effect)
  validates both strings, both lengths and its rate budget before it posts;
  `MMAP`, `MADVISE` and `MPROTECT` validate the whole range before changing
  anything. No other instance was found — with the caveat that this was a
  reading pass over the handlers, not an exhaustive dataflow analysis.
- **Verification:** 18/18 audio checks pass after the fix
  (`build/validation/phase21-hostile-post.log`).
- **Remaining limitation:** the check proves the observable state is unchanged;
  it does not enumerate every argument added to the call in the future, so the
  rule is also stated in the handler's comment.

### TIG-SEC-034 — a write to a full ring paid for the whole request first

- **Severity:** MEDIUM. Affected subsystem: audio ABI (`AUDIO_WRITE`, call 121),
  `audio_write_call`.
- **Root cause:** the handler fetched and copied the whole user request (up to
  16 KiB, into a fresh heap `Vec`) before asking the mixer how much space it
  had. When the ring was full the call returned `0` after allocating and copying
  16 KiB from the caller's address space, with interrupts disabled for the copy.
- **Affected code path:** any `AUDIO_WRITE` while the 128 KiB ring is full —
  exactly what a caller sees when it produces audio faster than the device
  drains it.
- **Trigger conditions:** any Ring 3 process in a tight loop.
- **Impact:** an unprivileged process can force unbounded allocator traffic,
  unbounded user-memory copies and unbounded interrupt-off time while making
  zero progress. That is a CPU/latency denial of service against the whole
  system, not a memory-safety defect.
- **Reproduction:** source-level; the defect is a cost, not a state change, so
  no guest-visible assertion distinguishes it. The pre-fix path was
  `user_bytes` (`Vec::try_reserve_exact` + `copy_in`) followed by
  `Mixer::push`, which copied `min(len, space) = 0` bytes.
- **Fix:** clamp the request to the ring's free space before touching user
  memory, and return the documented short write (`0`) when there is no room.
  The mixer still re-checks under its lock, so a race between two writers
  remains correct.
- **Regression test:** the short-write contract is exercised by `tone` itself,
  which reports how many times the ring was full, and the audio test still
  requires every written frame to reach the device.
- **Related-variant search:** the file `WRITE`/socket `SEND` paths bound the
  copy by the destination's capacity before allocating; `user_bytes` refuses
  `len > MAX_IO` and returns `ENOMEM` instead of panicking. No other handler
  allocates a full-size buffer before knowing it can accept it.
- **Verification:** 18/18 audio checks pass; the tone is still written with one
  wait.
- **Remaining limitation:** the fix bounds the work per call, not the number of
  calls; a process can still spend its whole timeslice in the syscall. That is
  the scheduler's problem and is not specific to audio.

### TIG-SEC-035 — the mixer's ring copy ran a division per byte with interrupts off

- **Severity:** LOW. Affected subsystem: audio mixer, `Mixer::push`/`Mixer::pop`
  in `kernel/src/audio/mod.rs`.
- **Root cause:** both copies walked the ring a byte at a time and computed
  `(index + offset) % RING_BYTES` for every byte, inside a `SpinLock` that
  disables interrupts.
- **Impact:** the interrupt-off section on a user-triggered path was far longer
  than the work required — a latency and jitter cost for timers, input and the
  network, on the same class of path the project already fixed once in the
  logger.
- **Fix:** two slice copies with one wrap calculation. Same semantics, same
  bounds, no allocation.
- **Regression test:** covered by the audio test, which still records a
  continuous tone with no gap: a wrapped copy that dropped or duplicated bytes
  would show as an amplitude or zero-crossing failure.
- **Remaining limitation:** no A/B timing was recorded for this change. The
  claim is structural (two `memcpy`s instead of thousands of divisions), not a
  measured speedup.

### TIG-SEC-036 — nothing gates the audio device (documented, not changed)

- **Severity:** LOW, accepted by design for now. Affected subsystem: audio
  policy.
- **Description:** `AUDIO_WRITE` and `AUDIO_CONTROL` require no capability.
  Every process can write the shared stream and change the system gain or mute,
  and the panel reflects whatever the last writer set.
- **Why it was not changed:** audio is a shared output device, exactly like the
  system clipboard, and the panel itself is the intended controller. Adding an
  `AUDIO` capability would require granting it in every image manifest and would
  break `tone` and the panel in the images that did not get it. The capability
  set (`KILL_ANY`, `POWER`, `SETTINGS`, `LAUNCH`) is deliberately small.
- **Impact if abused:** a background process can mute the machine or drive the
  volume notification. Nuisance-level denial of service; no cross-process data
  access, no memory-safety consequence.
- **Recommendation:** if StoatOS ever runs mutually untrusted tenants, add an
  `AUDIO` capability and grant it to the panel and to installed applications
  through the existing `capabilities` manifest field.

### Verified, no defect found

- **User-pointer validation.** `AUDIO_INFO` with a length other than 32, a null
  pointer, or an unmapped pointer is refused (`EINVAL`/`EFAULT`) and the
  caller's buffer is untouched (guard bytes checked). `AUDIO_WRITE` with a zero
  length, a length that is not a whole frame, a length above 16 KiB, an unmapped
  user address (`0x1000`) and a kernel address (`0xffff_8000_0000_0000`) is
  refused with `EFAULT`/`EINVAL` and no kernel fault. All of these are in the
  hostile program and run on every audio test.
- **DMA bounds.** `DmaBuffer::allocate_legacy` refuses a run that crosses 4 GiB
  and frees what it allocated, so the driver's `chunk_physical` cannot truncate
  a real address. The descriptor list and every chunk lie inside the owned arena
  (`ptr()` asserts the offset), and the arena is sized from the same constants
  as the descriptors.
- **Device-controlled inputs.** The only values the engine supplies are the
  current index and the status word; the index is masked to the 32 descriptors
  and the status bits are handled or write-one-cleared. No device-supplied
  length reaches a copy.
- **Lock order.** The driver takes `DEVICE` and then the mixer; no path takes
  the mixer and then `DEVICE`. The panel, `/sys/audio` and the syscalls take one
  at a time. `SpinLock` disables interrupts while held, so the timer cannot
  deadlock against a user path.
- **Clipboard.** The store is a kernel-owned `String`; `get` returns a copy, so a
  destroyed process cannot leave a dangling reference, and file selections are
  re-validated on decode (`valid_transfer_path`, count and byte limits).
- **Packages.** `valid_package_path` rejects absolute paths, empty or
  leading-dot components, non-alphanumeric characters and depth beyond
  `MAX_DEPTH`; `valid_id` rejects `..` and constrains the id to a safe alphabet.
  Traversal out of the install root is not reachable from a package.
- **Serial logger.** Records are all-or-nothing (`Pending::fits` before the first
  byte), a stuck transmitter is given up on after four bounded drains with the
  loss accounted in `WIRE_DROPS`/`WIRE_LOST`, and the long-record path takes
  `RING` then `WIRE` in the same order as `log`. No spin with interrupts
  disabled is unbounded: every loop is bounded by a byte budget or the drop
  counter.

### TIG-SEC-002 status

Unchanged. This phase did not add a COW replacement case to the cross-CPU
fixture: its revocation cases run through `mprotect`/`munmap`/`MAP_FIXED` on one
process's page with a worker parked on another CPU, while COW needs a forked
address space and a write that replaces the leaf in one of two page tables under
the same coordination. That is a new fixture, not a new case, and it was not
written in this pass. **TIG-SEC-002 remains open** for COW replacement,
file-backed invalidation, lazy completion, shared-memory detachment and
concurrent thread/process teardown. The verified list is unchanged from Phase
13: RW→RO, RW→RX, RW→PROT_NONE, true unmap and fixed address replacement.

### Historical SMP corruption status

Unchanged and still unattributed. No new scheduler instrumentation was added,
and the audio work does not touch scheduling, task lifetime or frame
reclamation.

### Limits of this phase

The audit concentrated on the one subsystem Phase 20 added. Networking/TLS,
packages, the clipboard and the logger were re-read for the bug classes found
here and for the invariants above, but were not re-fuzzed. Physical hardware
audio, device hot-plug, IOMMU-less DMA abuse by a hostile *device* (as opposed
to a hostile guest program) and the remaining TLB paths were not tested.
StoatOS is still not production-ready.

## Phase 22 — interrupt delivery, cross-CPU COW and containment

Phase 22 went after the two open problems (TIG-SEC-037, TIG-SEC-002) and the
containment rule that makes the SMP acceptance image special. It fixed a real
self-test defect that had been read as a hardware delivery failure, built a
genuine cross-CPU COW fixture with a negative control, and found one new
containment defect while building it (TIG-SEC-039). The historical SMP
corruption remains unattributed. The Phase 21 audio fixes are unchanged.

### TIG-SEC-037 — the INTx check could not distinguish delivery from reaping (FIXED)

- **Severity:** MEDIUM (reliability; fixed). Affected subsystem: virtio-blk
  boot self-test, `kernel/src/drivers/virtio_blk.rs`.
- **Root cause:** `one_completion()` issued a read through `read_sectors()` and
  then waited for `COMPLETED_IN_IRQ` to move. It also required the *interrupt
  handler* to have reaped that read. The boot-time caller cannot sleep, so
  `wait()` busy-polls the used ring; when it collects the completion first, the
  handler enters, reads the device ISR and finds nothing left to reap, so
  `COMPLETED_IN_IRQ` does not move even though the interrupt was delivered.
  The check then repeated the same racy predicate for all 32 fallback IOAPIC
  routes and for the PIC fallback, and finally downgraded the driver to
  polling. Which side reaps first depends on host scheduling, which is why the
  failure tracked a batch of boots rather than a memory size or a machine type.
- **What this does and does not prove:** the predicate is defective regardless
  of which side won: it tests "the handler reaped the request", not "the
  interrupt arrived". The failing Phase 21 serial log was overwritten by the
  later passing isolation run before instrumentation was added, so the exact
  winning side in those two failing boots is inferred from the code path, not
  recorded. The corrected check removes the race and has since passed every
  batch run (the result table below).
- **Fix:** the verification now submits one read directly and waits only on
  `COMPLETED_IN_IRQ`, without reading the used ring; the request is collected
  afterwards so its slot and DMA buffer are never abandoned. A `VERIFY_POLLED`
  counter records any completion the ordinary wait path reaps while verification
  is active, and the success line reports it (`polled_during_verify=0`). A
  successful fallback route now logs `completion interrupt verified through an
  IOAPIC route candidate`, so a working candidate is no longer scored as a
  failure by the hardware harness. The 75 ms window, the route set, the
  registered handler and the harness assertion are unchanged.
- **Evidence:** `build/validation/phase21b-smp.log` and `-smp-rerun.log` (the
  original two failures), `build/validation/phase22-smp-a.log` and
  `phase22-smp-b.log` (6/6 each on the fixed tree),
  `build/validation/hardware/q35-ioapic-intx-smp2/serial.log`
  (`completion interrupt verified (1 so far, polled_during_verify=0)`,
  23/23 checks).

### TIG-SEC-039 — the trusted-SMP placement hook trusted a user-controlled name (FIXED)

- **Severity:** MEDIUM (CPU-0 containment bypass). Affected subsystem:
  `THREAD_CREATE` placement and, after this phase, `FORK` placement.
- **Root cause:** the acceptance workload's threads were placed on a chosen CPU
  when the *task name* was `smp-mem-test`. The name is derived from the
  executable's basename, so an ordinary process can run a binary called
  `smp-mem-test.elf` (the trusted ELF itself is in `/bin`, and a user-owned file
  with that basename works too). Such a process is still created with
  `pinned_cpu = Some(0)`, but the name check placed its threads on CPU 1 and
  above, bypassing the containment policy that keeps unaudited application
  execution on CPU 0.
- **Impact:** user code reaches the scheduler, mapping and driver-adjacent
  paths on secondary CPUs. No memory corruption was demonstrated; the policy
  exists because the historical SMP fault is unexplained, so this is a real
  erosion of the current safety position, not a theoretical style issue.
- **Fix:** both placement hooks now also require `pinned_cpu.is_none()`, the
  property only the kernel's own `spawn_path` grants to the three exact trusted
  paths (`/bin/smp-test.elf`, `/bin/smp-mem-test.elf`,
  `/bin/smp-exit-test.elf`). An ordinary process, whatever its name, keeps the
  CPU-0 pin for itself and its threads. The new fork placement used by the COW
  fixture is gated identically.
- **Verification:** source-confirmed; the acceptance workload still runs on two
  and four CPUs (26/26 on `q35-smp2-user` and `q35-smp4-user`). No exploit
  program was written for the pre-fix behaviour.

### TIG-SEC-002 — a real cross-CPU COW fixture (COW replacement now verified)

**Design.** `smp-mem-test` runs the fixture after its four allocator threads
have joined, so the process is again a single-threaded leader and `fork` is
accepted. Each of eight rounds creates fresh pipes, forks, and has the parent
and child write the same inherited page. The child is placed on the processor
other than the forking one by the trusted test hook; it reports its own CPU and
its observations over a pipe (a static in the child would land in its private
COW copy, which is the guarantee under test). Assertions: the child sees its
own `0x5a` before and after the parent writes `0xc3`; the parent's bytes and the
untouched pattern bytes survive; the child exits 0; at least one round is
genuinely cross-CPU or the fixture reports failure rather than a pass.

**Positive result.** `q35-smp2-user` 26/26: `COW PASS rounds=8 cross_cpu=8
failures=0 parent_cpu=1 child_cpu=0`. Both sides' writes faulted and copied on
different processors, and neither copy observed the other.

**Negative control.** In a disposable kernel, `mark_cow_tree` was changed to
leave both sides writable while keeping the COW bookkeeping bit (so teardown
remained balanced). The child's first stack write then landed in the parent's
stack: the parent printed `userspace panic` and exited 101, the fixture never
reported PASS and the variant failed. The correct kernel passed the same test.
This shows the protection is load-bearing; the page-level assertion is
preempted by the stack corruption, so the negative control does not produce a
clean `COW FAIL` line. The change was reverted before commit
(`kernel/src/memory/user.rs` has no diff).

**Frame lifetime.** The fixture repeats eight forks and relies on the absence of
corruption and the kernel's reap accounting (`free_before`/`free_after` are
equal in the COW children's reap lines); those lines are informational under
concurrent allocation, so the exact allocator accounting remains the boot COW
selftest (TIG-SEC-009). Userspace has no reliable free-frame read, which is a
gap rather than a claimed measurement.

**Still open:** file-backed invalidation, shared-memory detachment, lazy
completion, concurrent thread/process teardown and frame reclamation under
load. **TIG-SEC-002 is not closed.**

### Boot memory and payload budget

- Kernel boot ELF: **3210 KiB** in the hardware-gate image and **3222 KiB** in
  the desktop/C-test build (the same as Phase 21's measurement). Standard
  desktop image: initramfs 2586 KiB, payload 5797 KiB. 256 MiB boot 20/20;
  512 MiB SMP batches; 1024 MiB functional suites.
- `cargo xtask bootlimit --tcg --mem 1024`: **7/7** — 7600 KiB stops at 128 MiB
  with Limine's own `High memory allocator: Out of memory`, the same image
  boots at 512 MiB, the 2816 KiB budget boots at 128 MiB, and a damaged
  compressed member is skipped with the desktop still reached.
- The ctest image is **3322 KiB** (Phase 21's was 3320 KiB) and the apps image
  **3282 KiB**, both above the 2816 KiB module budget re-measured in commit
  `975d8e9` for the 2586 KiB product image. `cargo xtask ctest` therefore stops
  at image build. The C gate runs at 1024 MiB, where the 128 MiB limit does not
  apply, and Phase 21's successful ctest (3320 KiB, 63/63 at 1024 MiB) predates
  that budget commit. For validation at 1024 MiB the existing large-payload
  override was set in a disposable edit and reverted; ctest passed 63/63 and
  the apps suite 52/52. The guard constants were not changed. This is a
  pre-existing budget-policy mismatch, not a Phase 22 regression; the standard
  desktop image is unaffected.
- `PAYLOAD_BUDGET_KIB` (9216) is now redundant: with a 3210–3222 KiB kernel and
  a 2816 KiB module budget the largest accepted total is about 6038 KiB, so the
  module guard always binds first. Its 9285/9345 KiB measurement predates the
  kernel growth. It was **not** changed: no boot demonstration justifies a new
  total limit and the current value never admits a non-booting 128 MiB image.
  The binding guard is the re-measured module budget.

### Audio after the Phase 21 fixes

- `cargo xtask audiotest --tcg --mem 512`: **19/19**. The new check pins the
  full-ring path: the tone's `waits=1` proves a write observed a full mixer
  ring, and no write reported an error. Together with the twelve hostile
  checks, this covers the TIG-SEC-034 clamp and the writer's starvation path.
- Concurrent audio writers were not tested. The ABI is one shared stream and
  `Mixer` serialises writers under an interrupts-off lock; a threaded fixture
  would interleave into the recording used for the continuity and frequency
  checks, so it needs its own image. This remains a gap.
- The Phase 21 ring-copy change is still a structural claim (two slice copies
  instead of a division per byte), not a measured speedup.

### Historical SMP corruption

Still unattributed. No new scheduler or lifetime injector was written; the
TIG-SEC-039 fix removes a user-reachable route to the APs but does not explain
the preserved fault. Repeated batches are not evidence of a root cause.

### Phase 25: dynamic ELF exec attack surface (TIG-SEC-040)

Dynamic execution adds three user-controlled decode paths: an executable's `ET_DYN` program
headers, its `PT_INTERP` string, and a script's `#!` line. The controls below are enforced in
`crates/stoat-elf` and `resolve_program`; the guest evidence is the `dynamic-elf` gate
(`c-dlphase`) plus the Phase 24 `malformed-images` test, which was extended by the same parser.

- **Interpreter trust.** `PT_INTERP` is accepted only when the string is exactly
  `/lib/ld-stoatos.so`. The kernel never follows an executable-supplied path: it reads that
  fixed path from the read-only system tree. Relative paths, `/tmp`, `/home`, `..`/empty
  components, control characters, backslashes and paths over 200 bytes are `ENOEXEC`. `/lib` is
  not writable by user processes, so a user cannot replace the interpreter.
- **No unrelocated `ET_DYN`.** An `ET_DYN` file without `PT_DYNAMIC` is refused. The Phase 24
  malformed-image suite flips only `e_type` to `ET_DYN`; before this check that image was
  accepted at a random bias and executed at absolute addresses. It now reports `ENOEXEC` and
  the 12/12 rejection count holds.
- **Relocation validation.** Static PIE `RELATIVE` entries must be 8-byte aligned, inside a
  writable LOAD and symbol-index zero; `DT_REL`, `DT_RELR`, text relocations, `JMPREL` and
  non-24-byte `RELAENT` are refused. The interpreter applies the same rules to libraries and
  rejects unsupported types by name rather than guessing an address.
- **Mapping rules unchanged.** No W+X segment, page-congruent offsets, non-overlapping page
  ranges, kernel-space addresses refused, image size and program-header counts bounded,
  overflow-checked `vaddr + memsz`; an interpreter must be an `ET_EXEC` inside
  `0x40000000..0x48000000`, page aligned, with no interpreter of its own.
- **Shebang limits.** 256-byte header window, 200-byte path, one 128-byte argument with no
  control bytes, depth 4, per-path loop detection (`ELOOP`). The interpreter is resolved
  through the same policy as any executable, so a script cannot name a privileged path.
- **Transactional failure.** Both the executable and the interpreter are parsed and mapped in a
  fresh address space before the commit point; a failed `execve` leaves argv, TLS/`%fs`,
  descriptors and memory untouched. `dlphase` asserts this after an `ENOEXEC` failure and
  re-reads an open descriptor.
- **Process lifetime.** `wait4` now treats a `waited` terminated slot as not-a-child, so a
  second `waitpid` returns `ECHILD` instead of blocking forever (found by `dlphase`'s
  `wnohang-before-exit`/`double-reap-refused` checks). No PID is reused while its slot exists.
- **Not covered.** A concurrent filesystem change between `resolve_program`'s read and
  `load_image` is not locked against (the bytes are the ones read); `PT_TLS` libraries and
  IFUNC are refused, not supported; no general SMP or physical-hardware run was performed.

### Phase 26: execution and child-lifecycle audit (TIG-SEC-041, TIG-LOGIC-001..004)

The Phase 25 execution path was audited end to end: `fork` → `execve`/`SPAWNV`/legacy `SPAWN` →
interpreter/loader → exit → `wait4`/legacy `WAIT` → slot reuse. The new regressions live in
`userland/programs/procphase.c` (gate `proc-lifecycle` in `cargo xtask ctest`) and in the
`ff-sandbox` restricted-process probe (`cargo xtask firefox-foundation`).

**TIG-SEC-041 — a restricted content process could create an unrestricted peer (HIGH, FIXED).**
`EXECVE`, `SPAWNV` and `SANDBOX_SPAWN` each refuse a caller whose task carries a sandbox policy,
but the legacy `SPAWN` call (9) never checked it. The call resolves and starts any executable the
caller can *name*; the policy allows naming files inside the content root, so a content process
could name an application the broker had installed there (or a script plus its interpreter) and
receive a child with no policy at all: the child could read outside the root, signal the
supervisor, and spawn further unrestricted processes. The fix refuses case 9 with `EPERM` before
the path is parsed, matching the other three creation paths. The regression seeds a copy of the
probe binary in the root and requires the raw trap to return `-1`.
Fails-first: with the guard removed, the pre-fix run reports
`ff-sandbox: child FAIL legacy-spawn result=23` (a PID), and the created copy runs as an
unrestricted supervisor that spawns further copies (23 → 79 → 81 → 83 → 85).
Variant search: all four creation paths (`SPAWN`, `SPAWNV`, `EXECVE`, `SANDBOX_SPAWN`) now refuse;
`fork` inherits the policy by design (`spawn` copies the parent's sandbox when it creates the
child), so it is not an escape; no other syscall creates a process.

**TIG-LOGIC-001 — `wait(-1)` with no children returned 0 or slept forever (MEDIUM, FIXED).**
`wait4_call` rejected only a *specific* PID with no matching child. For `pid <= 0` it treated an
empty child set as "nothing finished yet", so `WNOHANG` returned 0 instead of `-1/ECHILD`, and a
blocking call slept on `ANY_CHILD`, an event nothing could raise after the last child was reaped.
POSIX requires `ECHILD` in both forms. The fix is a single predicate: if no child of the caller
exists that has not been collected, the call fails with `ECHILD` before the scan.
Fails-first (`procphase`, pre-fix): `FAIL no-child-echild: waitpid=0 errno=0`, and the same after
a reap (`echild-after-reap`). Variants: a specific reaped PID and a never-existing PID were
already `ECHILD`; the blocking form now fails immediately instead of hanging; `wait4` restart after
a signal re-enters the same check.

**TIG-LOGIC-002 — SIGCHLD ignored left every child a zombie (MEDIUM, FIXED).**
`queue_child_exit` returns early when the parent's `SIGCHLD` disposition is `SIG_IGN`, and nothing
marked the dying child collected. A terminated slot with a live parent is reusable only when
`waited`, so each ignored-SIGCHLD child held a task entry until the parent exited; a long-running
launcher that ignores SIGCHLD could exhaust the 512-entry task table even though POSIX promises
automatic reaping. The fix marks the child `waited` in `end_group_with` when the parent ignores
SIGCHLD *and* is not blocked in a wait (a blocked waiter keeps the normal wake-and-collect path,
so no status can be lost).
Regression: `procphase` forks 32 children with `sa_handler = SIG_IGN`, lets them exit, then requires
`waitpid(child, WNOHANG) == -1/ECHILD` for each and `waitpid(-1, WNOHANG) == -1/ECHILD`.
Fails-first observed indirectly in the same boot: an earlier 140-child probe left the zombies and
the following `process-memory`/`many-processes` checks could no longer spawn (`plain=-1`,
`refused=0`); the fixed image passes all three. Variants: `SIG_DFL` must still leave a collectable
zombie (covered by every other wait test), `SA_NOCLDWAIT` is not implemented and is not claimed.

**TIG-LOGIC-003 — legacy `SPAWN` dropped a shebang interpreter's argv (LOW, FIXED).**
`resolve_program` returned `program.argv = [interp, script, ...]` for a script, but
`FsOutcome::Spawn` carried only the image and interpreter; the worker then used
`SpawnOptions::plain(name)`. A script launched with syscall 9 therefore started `tsh` with
`argc == 1` and no script. `FsOutcome::Spawn` now carries the argv and the worker applies it.
Fails-first: `procphase` reports `FAIL legacy-spawn-shebang: pid=229 observed=2` (tsh: "no script
given") and now observes exit 3. Variants: `SPAWNV`, `EXECVE` and `SANDBOX_SPAWN` already applied
`program.argv`; a plain ELF through syscall 9 keeps `argv[0] = path` as documented.

**TIG-LOGIC-004 — `wait4` consumed the child before writing the status (LOW, FIXED, not reproduced).**
The success path set `tasks[index].waited = true` before `write_wait_status`; if `copy_out` failed
(a concurrent `munmap`/`mprotect` of the status page after the up-front `validate`), the call
returned `EFAULT` but the status was gone and every retry reported `ECHILD`. The write now happens
first and the child is marked collected only after it succeeds. No deterministic in-guest trigger
exists on the single-CPU configuration (a second thread cannot run inside the syscall), so this is
reported as inspection-verified, not reproduced; the existing wait tests cover the unchanged
success path.

**Not changed.** The scheduler still pins ordinary applications to CPU 0 and TIG-SEC-002 remains
open: cross-CPU COW revocation, file-backed mapping revocation and concurrent teardown were not
independently verified in this phase. No claim of general SMP safety is made.

## Phase 27 — sandbox namespace boundaries and child-exit ordering (19 November 2026)

Phase 27 started from TIG-SEC-041: the Phase 26 escape was not one bad branch but an instance of a
class, so every syscall in `process::syscall` was compared with the restricted-process policy. The
audit looked for names, paths or identifiers that cross the boundary without the policy being
consulted, and for exit paths that decide a child's fate after waking someone. Two namespace
bypasses and one ordering defect were reproduced and fixed; one further write-path check is
recorded as defense-in-depth with no reproduced bypass.

**TIG-SEC-042 — a restricted process could open and unlink any named shared-memory object (HIGH, FIXED).**
`SHM_OPEN`/`SHM_UNLINK` looked a name up in one global table; `Object` had no notion of who created
it and neither call consulted the caller's sandbox. A confined content process that guessed (or
observed) a broker's name could map the object, read or overwrite another principal's data, and
unlink the name, which is a denial of service against the broker. Fails-first evidence, with only
the new ownership comparisons disabled and the tree otherwise identical: the confined probe printed
`child FAIL shm-open-outside result=6 errno=0 wanted=13` (a descriptor), `child FAIL shm-open-outside
read the broker's data`, `child FAIL shm-unlink-outside result=0 errno=0 wanted=13`, and the
supervisor's post-probe check printed `FAIL broker shm name survived the probe (errno=2)` because
the name was gone.
The fix gives each named object an owner: `create_owned` stores the creating leader's sandbox root
(`None` for a trusted creator); `open_checked` and `unlink_checked` compare the requester's root and
return `EACCES` on any other owner. A trusted process still sees every name, and a descriptor passed
over `SCM_RIGHTS` remains the supported cross-boundary path. Ownership is by root, so processes
confined to the same tree can still share names by design. Regression: `ff-sandbox`
`shm-open-outside`, `shm-unlink-outside` (both `EACCES`) and `shm-own-object` (create, map,
roundtrip and unlink inside the root); the supervisor re-opens and reads the broker object after
the probe. Variants: `SHM_OPEN` with and without `O_CREAT`, the `O_CREAT`-on-existing fallback,
`SHM_UNLINK`, and `MAP_SHARED` mapping all pass through the same check; `SHM_TRUNCATE` takes a
descriptor and is reachable only after the ownership check; anonymous objects have no name.

**TIG-SEC-043 — AF_UNIX `BIND`/`CONNECT` ignored the sandbox path policy (HIGH, FIXED).**
The socket calls read a `sun_path` and handed the exact string to the local socket table. File
paths had been held to `permits_read`/`permits_write` since the sandbox was introduced, but the
socket namespace was not: a confined process could connect to a broker endpoint outside its root
and read or inject trusted traffic, and it could bind a name a trusted client would connect to,
impersonating a service. Fails-first evidence from the same run: `child FAIL unix-connect-outside
result=0 errno=0 wanted=13` and `child FAIL unix-bind-outside result=0 errno=0 wanted=13`.
The fix adds `sandbox_socket_path`: for a restricted caller it normalises the name against the
caller's working directory and applies `permits_write` for `BIND` or `permits_read` for `CONNECT`,
returning `EACCES`; a trusted caller keeps the historical exact-string address. Normalisation also
closes `..` and duplicate-slash spellings of an outside name. Regression: `unix-connect-outside`,
`unix-bind-outside`, and the positive `unix-inside-ipc` (bind, connect and a byte transfer inside
the root); variants: `SOCKETPAIR` has no name, abstract-namespace addresses are not implemented,
and `send`/`recv` operate on a descriptor that was already authorised.

**TIG-SEC-044 — a write-open now checks the write policy explicitly (INFO, defense-in-depth, no bypass reproduced).**
`open()` held write-opens to `user_may_modify` (`/home`, `/tmp`) while the read policy had already
been applied by `user_path`. With today's policy a read grant is `root` plus a read-only `/sys`
allowlist, and `user_may_modify` refuses `/sys`, so the combination already refused every
write-open outside the root; no bypass was found or claimed. The explicit `permits_write` check
keeps the invariant true if a read-only grant is ever added, because a read grant must not become
writable through an open flag. `ff-sandbox` already probes `outside-write`; it passes with and
without the new check today and is therefore a guard, not a discriminating reproduction.

**TIG-LOGIC-005 — `SIGCHLD = SIG_IGN` auto-reaped a child its parent was blocked waiting for (MEDIUM, FIXED).**
`end_group_with` woke waiters first and only then decided whether the parent ignores `SIGCHLD`.
Waking sets the parent `Runnable`, so the old test (`ignores && !matches!(state, Waiting(_))`) saw
an ignoring parent as uninterested even when it was blocked in `WAIT4` for that very child, marked
the child collected, and the parent re-executed into `ECHILD` with the exit status discarded. The
pre-fix boot printed `procphase: FAIL sigchld-unrelated-autoreap: slow=264/-1/0 quick=265/-1/-1
errno=10` after pid 264 exited with status 5, i.e. the blocking wait returned `-1` and the child's
status buffer was untouched. The fix computes the parent and `autoreap` before either wake loop,
and treats a wait as aimed at this child only for `pid`, `ANY_CHILD` or `WAIT4_EVENT_BASE + pid`,
so a parent blocked on a sibling still auto-reaps the unrelated child. Regression: `blocking-wait`,
`sigchld-unrelated-autoreap`, `double-wait-echild`, and `concurrent-wait` (two threads race for one
child: exactly one winner with the POSIX status, one `ECHILD`, and the loser's buffer untouched).
Variant search: `SIG_DFL` still leaves a collectable zombie; `SA_NOCLDWAIT` is not implemented and
is not claimed. The first `concurrent-wait` failure (`first=230/0/10752 second=-1/10/-1`) was a
test-side comparison against the raw status; 10752 is `42 << 8`, and the check now uses
`WIFEXITED`/`WEXITSTATUS`. It is recorded as a test correction, not a kernel defect. `wait4`
atomicity itself needs no new lock: the scheduler lock already covers the scan, the status write
and the `waited` mark; the new tests verify the property rather than a new protocol.

**Hardening (no finding).** `FsOutcome::SandboxSpawn` now kills the freshly created child with
`end_group(-12)` if `apply_sandbox` fails. Both calls run under the scheduler lock and the failure
is unreachable today, but leaving an unrestricted child alive on an error path is exactly the
shape that produced TIG-SEC-041, so the path now fails closed. No guest test can inject the
failure without a new kernel fault hook; this is inspection-verified only.

### Verified, no defect found

* `AUDIO_CONTROL` remains reachable by a restricted process. The audio device is a world resource
  and the mixer's own bounds checks are unchanged; this is a policy difference, not a namespace
  bypass.
* `fork` inherits the sandbox policy, including its frame quota. A tree of N children can commit
  N times the per-process limit before the global frame reserve stops it. Changing that would
  break the documented `fork-inherits-policy` behaviour required by `ff-sandbox`, so it is
  recorded as a remaining limitation bounded by `MAX_PROCESSES` and the 512-frame user reserve,
  not as a fixed vulnerability.
* Shared-memory ownership is matched by sandbox root string. Two different restricted processes
  confined to the same root are the same principal for this purpose, which is the intended
  broker model.
* The `wait4` scan, status copy-out and collected mark already run under the global scheduler lock.
  The Phase 27 tests exercise the resulting atomicity; no new lock protocol was introduced.

### Phase 27 verification

`cargo check -p stoat-kernel --target x86_64-unknown-none`, `cargo fmt --all -- --check`, the host
workspace tests and `cargo xtask lint` pass. Guest gates on the final tree:

| Gate | Result |
| --- | --- |
| `ctest --tcg --mem 1024` | 67/67 |
| `firefox-foundation --tcg --mem 1024` | 24/24 checks; `ff-sandbox` 26 probes |
| `firefox-runtime --tcg --mem 1024` | 144/144 |
| `smoke02 --tcg --mem 1024` | 150/150 |
| `apps --tcg --mem 1024` | 53/53 |
| `interactions --tcg --mem 1024` | 114/114 |
| `ux --tcg --mem 1024` | 135/135 |
| `gui-fault --tcg --mem 1024` | 47/47 |
| `hardware --tcg --mem 1024` | 14/14 variants |
| `smp --tcg --mem 1024` | 6/6 variants |
| `bootlimit` | 7/7 |

Two foundation runs before the final one failed only `ff-jit`'s `MADV_DONTNEED` free-frame check
(`after >= before + 56`, with the global counter falling by 2 while the process still held the 64
pages). The same check failed in retained 12-13 November runs, long before this phase, and the
code it exercises was not modified; a rerun on the same tree passes (`247133 -> 247197`). It is a
pre-existing timing/accounting flake in a single-CPU guest with other boot work allocating, and it
is reported rather than hidden. `ff-sandbox` passed 26/26 in every one of those runs.

TIG-SEC-002 remains open; cross-CPU COW revocation, file-backed mapping revocation and concurrent
teardown are still not independently verified, and no general SMP or physical-hardware claim is
made. The CPU-0 containment, filesystem durability and Liquid Glass desktop are unchanged.

### Phase 28 font-input boundary

Fonts are now parsed in a normal Ring 3 process, not in the kernel. `fontdemo` bounds each font
file to 16 MiB, caps the face list at eight, decodes UTF-8 into a fixed codepoint array, checks
FreeType/HarfBuzz return codes, and frees every buffer, cache bitmap, HarfBuzz font and face. The
glyph cache is capped at 512 entries and 2 MiB and rejects a single bitmap larger than the budget.
`FT_New_Memory_Face` rejects a 100-byte truncation, a 64-byte prefix and all 48 deterministic
table/outline mutations; every attempted load returns and frees its face. The kernel's GUI present
path remains a bounds-checked `copy_in` of already-validated geometry; no font bytes reach it.

The feature-gated `stoat-notes-text` integration uses the same Ring 3 boundary: the C bridge owns
FreeType/HarfBuzz objects, reads font bytes through the VFS, caps its glyph cache at 512 entries and
2 MiB, and allocates backing pages through normal syscalls. The kernel's Notes code receives only a
finished ARGB canvas through the existing GUI surface path. No font bytes are parsed in Ring 0.

This is deterministic negative coverage, not a coverage-guided fuzzer. A sanitizer host fuzz run
of FreeType/HarfBuzz is still recommended before exposing arbitrary downloaded fonts. The only
kernel text changes in this phase are diagnostic: `spawn_path` now reports the loader's real error
instead of `executable not found`, the startup-app panic includes that error, and a parse failure
logs the image length, magic and parser error. The userspace linker now page-aligns the writable
LOAD segment; that is an ELF-layout fix, not a relaxation of the loader's checks. No syscall, policy
or memory-management change was made, and TIG-SEC-002 remains open.

### Phase 29 shared engine boundary

Phase 29 moves the text stack into one native userspace archive (`libstoattext.a`)
linked only into Ring 3 programs. ICU 58's bidi subset (`ubidi`, `ubidiln`,
`ubidi_props`, `ubidiwrt`, `uchar`, `utf_impl`, `cmemory`, `utrie2`) is compiled
from the Firefox 52.9esr tree; no network, file-system or privileged service is
added. Font bytes still travel only through the consumer's VFS reads, and the
kernel receives a finished ARGB canvas through the existing GUI surface copy.

The native suite (`cargo xtask text-suite`) re-asserts the font-input boundary:
strict UTF-8 with U+FFFD substitution, a 51/51 malformed-input corpus
(truncations, 64-byte prefixes and deterministic table/outline mutations) that
must return without crashing, null font/text arguments refused, bounded face
and cache state, and four full create/shape/destroy cycles. The shaped Notes
gate adds two hostile-adjacent checks: an Arabic paragraph that must not leave
missing glyphs, and a document read through the VFS. The installable package
was built and structurally validated but not installed, so package extraction
is not covered by a guest test.

The linker audit also fixed a latent loader-contract defect: `userspace/linker.ld`
emitted no `PT_GNU_STACK`, so the requested 512 KiB stack was silently the
loader's 64 KiB default and a 500 KiB shaping scratch buffer overflowed it. The
script now declares the segment and the scratch buffer moved to the heap. This is a reliability fix, not a privilege change; the loader still enforces its
W^X and page-alignment checks, and TIG-SEC-002 remains open.

### Phase 33 — Project Fortress I (21 November 2026)

Phase 33 started at `3e1bae3` with the unfinished Phase 32 NSS work preserved.
The authoritative threat model, attack-surface matrix, evidence table and
limitations are in [SECURITY_PHASE33.md](SECURITY_PHASE33.md).

Four findings were fixed and regression-tested:

- **TIG-SEC-047 (HIGH):** SMEP and SMAP were absent from the BSP and AP CR4
  setup. CPUID leaf 7 now gates CR4 bits 20/21, every AP applies them, and the
  live value is asserted (`SMEP=on SMAP=on CR4=0x300020`). No deliberate #PF
  fault-injection negative control exists.
- **TIG-SEC-048 (MEDIUM):** a restricted process could multiply its frame quota
  by forking. A shared four-process `TreeBudget` now bounds the tree; the fourth
  fork returns `EAGAIN`. This is a process-count limit, not a byte quota.
- **TIG-SEC-049 (HIGH):** non-`AF_UNIX` socket creation was unprivileged.
  Restricted processes now receive `EACCES`; `AF_UNIX` IPC and explicitly
  passed broker descriptors remain usable. Inherited sockets retain the
  authority their sender granted.
- **TIG-SEC-050 (HIGH):** the global clipboard was readable and writable by
  restricted content processes. `CLIP_SET`/`CLIP_GET` now return `EACCES` for
  those processes; trusted applications are unchanged and no broker clipboard
  path exists yet.

The earlier sandbox escape regressions for `SPAWN`, shared-memory names and
AF_UNIX names remain green. The combined hostile sandbox probe reports **30
checks, denials=all**. Final focused gates are `lint`, host tests, `ctest`
67/67 on the maximum-CPU model, and `firefox-foundation` 25/25.

Remaining high-priority gaps are ASLR/KASLR, compiler stack canaries and RELRO,
Secure Boot/measured boot, a syscall allowlist, a shared tree byte quota, and
complete TIG-SEC-002 cross-CPU revocation coverage. Publisher package
signatures were added after this phase; see [PACKAGE_TRUST.md](PACKAGE_TRUST.md).
The unfinished NSS certificate/TLS work is **not** claimed as a Phase 33 result.

### TIG-SEC-051 — restricted processes could resolve names without network authority

**Classification: CONFIRMED AMBIENT-AUTHORITY BYPASS, HIGH.** TIG-SEC-049
gated non-`AF_UNIX` socket creation on `Policy::may_use_network`, but the
`RESOLVE` syscall (`kernel/src/process/sockets.rs`) reaches the network without
a descriptor: it builds a UDP DNS query in kernel state and sends it to the
configured resolver. A restricted content process holds
`may_use_network = false` yet could call `RESOLVE` directly, so it retained an
ambient egress channel (data exfiltration through chosen query names, and
network probing) and could also use the resolver to block or time out. This
was a second entry point to the authority TIG-SEC-049 intended to remove, not
a new privilege boundary.

**Fix.** `Policy::permits_network()` is now the single predicate for ambient
network authority. `SOCKET` and `RESOLVE` both consult it through
`network_permitted()` in `sockets.rs`; a restricted process receives `EACCES`
before any name buffer is read or any packet is built. Trusted processes are
unchanged, and descriptors a broker passes with `SCM_RIGHTS` remain the
supported, explicit way for a content process to use the network.

**Verification.** The in-guest Firefox foundation suite (`ff-sandbox.c`) now
contains the restricted probe and the trusted-path control. With the guard
removed the restricted child completed a resolution (`net-resolve result=0`)
and the suite failed (`ff: SUMMARY pass=11 fail=1`); with the guard present the
same suite passes (`probe checks=32 denials=all`, `pass=12 fail=0`). The full
transcript is in [evidence/restricted-network-entrypoints.md](evidence/restricted-network-entrypoints.md).
The repository-wide `cargo fmt --all -- --check` gate already failed on
untouched files and was not used as evidence.

**Limitation.** The fails-first run shows the syscall reached the resolver from
restricted context; it did not exfiltrate to a real off-host resolver.

### TIG-SEC-052 — restricted processes could read the interface configuration

**Classification: CONFIRMED NETWORK-CONFIGURATION DISCLOSURE, MEDIUM.**
`NET_INFO` (`kernel/src/process/sockets.rs`) returns `net::config_text()`: the
interface state, MAC address, IPv4 address and prefix, netmask, gateway,
resolver and counters. It needs no descriptor and, unlike `SOCKET` and
`RESOLVE`, it consulted no sandbox policy. A restricted content process could
therefore map the host network and use stable identifiers (MAC, addresses) for
fingerprinting and targeting, despite holding no network authority.

**Fix.** `NET_INFO` now returns `EACCES` through the same `network_permitted()`
predicate before composing any text. Trusted processes are unchanged, and the
trusted supervisor in the regression suite asserts that `NET_INFO` still
returns `state=...` and that `RESOLVE` is not policy-denied for a trusted
caller.

**Coverage check.** Every dispatch entry that can reach the network was
enumerated from `process.rs`: sockets dispatch `73..=88`, plus
`102/104/105/119/127`. Only `SOCKET`, `RESOLVE` and `NET_INFO` act without a
descriptor; all three now consult `network_permitted()`. `SENDTO`, `CONNECT`,
`ACCEPT`, `POLL`, `GETSOCKNAME`, `GETPEERNAME`, `SENDMSG`, `RECVMSG` and
`RECVFROM2` require a descriptor from `socket_id()`, so a restricted process
reaches them only through an explicitly brokered handle.

### TIG-SEC-053 — restricted processes could read the framebuffer report

**Classification: CONFIRMED HARDWARE/DISPLAY DISCLOSURE, MEDIUM.** `SYSINFO`
(33, `kernel/src/process.rs`) concatenated the version line, uptime, memory
report and `sysinfo::display_text()`. The first three correspond to `/sys`
entries the restricted read allowlist deliberately grants (`/sys/version`,
`/sys/uptime`, `/sys/meminfo`), but the display report contains framebuffer
width, height, bit depth, pitch, colour-channel shifts and the mapped
framebuffer size. No `/sys/display` entry is on that allowlist, so the aggregate
call was a wider authority than the documented confinement model: a content
process could fingerprint the host display and memory layout without opening a
file.

**Fix.** The arm now composes only the allowlisted part for a restricted
caller and appends `display_text()` only when `current_sandbox()` is `None`. The
in-guest supervisor asserts the trusted caller still receives `Framebuffer:`.
This scopes the return to the fields each caller needs rather than relaxing the
policy or adding a parallel flag.

**Evidence.** Pre-fix the restricted child reported
`FAIL sysinfo-display-leak` (`probe checks=32`, `ff: SUMMARY pass=11 fail=1`).
Post-fix the same suite reports `ff: PASS ff-sandbox`, `probe checks=33`,
`pass=12 fail=0`, `exit=0`. Transcripts:
[evidence/ambient-disclosure-and-dispatch-guard.md](evidence/ambient-disclosure-and-dispatch-guard.md).

**Related calls classified safe (with evidence).** `PROCESS_INFO` (27) filters
the table to the caller's own row for restricted processes; `RANDOM_INFO` (114)
reports only the same generator status that `/sys/random` deliberately exposes
to restricted readers; `SANDBOX_INFO` (113) reports only the caller's own policy
and accounting; `cpu_index` (118) returns the caller's own logical CPU;
`GETRANDOM` (110) is the CSPRNG every renderer needs. None returns another
process's state, a secret, or configuration outside the allowlist.

### Structural dispatch guard

`xtask/tests/dispatch_guard.rs` reads the real `sockets.rs`/`process.rs` sources
with `include_str!` and fails when a `sockets::call` arm contains neither
`socket_id(` nor `network_permitted(`, except a justified list (`SOCKETPAIR` is
AF_UNIX-only; `SENDMSG`/`RECVMSG`/`POLL` resolve descriptors in their helpers).
It also asserts the SYSINFO and PROCESS_INFO arms keep their scoping. The guard
was shown to trigger: with the `NET_INFO` predicate call temporarily removed it
reported `["NET_INFO"]` and failed `2 passed; 1 failed`; restored it passes
`3 passed; 0 failed`. It runs on the host (`cargo test -p xtask --test
dispatch_guard`), so it is part of the normal test surface.

### TIG-SEC-054 — `STAT`/`FSTAT` reported the mount to a restricted process

**Classification: CONFIRMED FILESYSTEM-STATE OVER-DISCLOSURE, MEDIUM.** The
40-byte record returned by `STAT` (25) and `FSTAT` (63) contains the file's
size, kind and read-only bit — all derivable from a path or descriptor the
caller already holds — and also `space.total_bytes`, `space.used_bytes` and
`space.persistent` from `Vfs::space(path)`, which selects the **mount** and
reports its whole capacity, used bytes and whether it is a persistent disk.
Path mediation correctly decided which paths a restricted content process could
name, but the filesystem-wide figures were never part of that grant. A renderer
could therefore measure host storage size, free space and backing-store class
from a file inside its own root.

**Coverage.** Every filesystem/path-reporting syscall reachable in this tree was
enumerated from `process.rs`/`posix.rs`: `READ_DIR` (24), `STAT` (25),
`CREATE_DIR` (26), `READ_AT` (34), `WRITE_AT` (35), `OPEN` (58), `FSTAT` (63),
`READDIR` (66), `CHDIR` (68), `GETCWD` (69), `LSEEK`/`DUP`/`DUP2` (62/64/65).
All path-taking calls already apply `user_path` (read policy) or
`user_mutable_path` (write policy); descriptor-taking calls require a handle.
`Metadata` carries no owner, group, inode or symlink target, and the tree has no
symbolic links, so those surfaces do not exist. `GETCWD` returns only the
caller's own cwd, which can only be set through the path-mediated `CHDIR`.
`/sys` text is read through the same path policy, and the sensitive generators
are outside the restricted allowlist.

**Fix.** `posix::file_info` takes `report_capacity`; `STAT` passes
`current_sandbox().is_none()` and `FSTAT` passes `sandbox.is_none()`. Restricted
callers receive size/kind/read-only with capacity fields zeroed; trusted
callers and normal filesystem use are unchanged, and the shared composer keeps
one implementation for both calls.

**Evidence.** Pre-fix the restricted child got
`FAIL stat-space-leak total=33554432 used=6664907` (`probe checks=33`,
`ff: SUMMARY pass=11 fail=1`). Post-fix: `ff: PASS ff-sandbox`,
`probe checks=34`, `pass=12 fail=0`, `exit=0`. The trusted supervisor check
`trusted STAT keeps filesystem capacity` passed. Transcripts:
[evidence/filesystem-report-scoping.md](evidence/filesystem-report-scoping.md).

**Limitation.** The runtime fails-first proof covers `STAT`; `FSTAT` shares the
same composer and is enforced by the structural guard, but no separate pre-fix
`FSTAT` probe was executed.

### TIG-SEC-055 — denied-path vs nonexistent-path oracle (audit, no divergence)

**Classification: AUDITED, NO DIVERGENCE REPRODUCED (informational).** Every
path arm resolves through `user_path`/`user_mutable_path`, which normalise
first and then evaluate the sandbox predicate on the string; no VFS call can
happen before that. For a restricted caller an existing-but-unauthorized path
and a nonexistent path therefore both return `EACCES`, produce no descriptor,
write no attribute record and return no listing. Arms 6, 7, 8, 24, 25, 26,
34–37, 58 (read and write) and 68 were enumerated; 63/66 are
descriptor-based and 69 returns only the caller's own cwd.

**Evidence.** The in-guest probe adds seven `oracle-*` checks covering read
`open`, write `open`, `STAT`, `CHDIR`, `READ_DIR`, `CREATE_DIR` and `remove`,
comparing a supervisor-created file outside the root with a name that never
exists. Because no shipped bug exists, the fails-first transcript was produced
by deliberately removing the predicate from `user_path`: the probe then
reported `oracle-open-read denied-errno=0 missing-errno=2`,
`oracle-stat 0/2`, `oracle-chdir 20/2`, `oracle-read-dir 20/2` and failed the
suite (`probe checks=30`, `pass=11 fail=1`). With the predicate restored the
same checks pass (`probe checks=41`, `pass=12 fail=0`, exit 0). The structural
guard fails with `user_path() no longer applies the sandbox read policy before
returning a path` when the predicate is removed and passes (`5 passed`)
otherwise. Transcripts: [evidence/path-existence-oracle.md](evidence/path-existence-oracle.md).

**Limitation.** The regression transcript is intentional, not a past
vulnerability; the probe demonstrates detection, not that a bug shipped. The
timing channel is out of scope, and a broker passing an unauthorized descriptor
remains a separate authorization question.

### TIG-SEC-056 — implicit stdio crossed the sandbox boundary

**Classification: CONFIRMED DESCRIPTOR-BOUNDARY ESCAPE, MEDIUM, FIXED.**
`parse_spawn_request` adds descriptors 0-2 from the spawning process whenever
the spawn map omits them, so a redirect the spawner had on stdin/stdout/stderr
became a descriptor inside the restricted child. `apply_sandbox` installed the
policy without inspecting that table, and no descriptor consumer re-checks the
path, so `FSTAT`/`read`/`READDIR` served the outside file's metadata and bytes.

**Evidence.** The supervisor redirected its stdin to `/tmp/ff-outside.txt`
(outside the child root) just before `SANDBOX_SPAWN`, with a map naming only
fds 3-5. Pre-fix the child's `FSTAT(0)` returned `size=14`
(`child FAIL implicit-stdio-not-outside result=0 size=14`, `probe checks=44`,
`pass=11 fail=1`). Post-fix `apply_sandbox` replaces an out-of-root `File`/`Dir`
on 0-2 with a console and releases the old description:
`PASS ff-sandbox`, `probe checks=45`, `pass=12 fail=0`, exit 0. The same probe
confirms that a closed descriptor and a never-used number both give `EBADF`.
Transcripts: [evidence/descriptor-boundary.md](evidence/descriptor-boundary.md).

**Guard.** `descriptor_and_open_arms_gate_before_filesystem_state` covers arms
34/35, `open()`, `CHDIR`, and `lookup()` in `fstat`/`readdir`/`read`/`write`/
`lseek`; inserting a metadata read before `user_path` in `open()` fails it with
`open() reads filesystem metadata before applying the path policy`.

**Limitation.** The leak requires the trusted spawner to hold a file on stdio;
a compromised restricted process cannot cause it. Pipes and sockets on stdio
are still inherited. Descriptors named by the spawn map remain grants, so
consumers intentionally do not re-apply the path policy at use time.
`SCM_RIGHTS` was not exercised.

### TIG-SEC-057 — SCM_RIGHTS laundered a broker grant into a restricted sibling

**Classification: CONFIRMED IPC DESCRIPTOR-LAUNDERING, MEDIUM, FIXED.**
`sockets.rs::recvmsg` installed every `SCM_RIGHTS` descriptor with
`stoat_fd::bind` without consulting the receiver's sandbox policy. A restricted
process holding an authorised outside descriptor (the ordinary spawn-map
broker grant) could send it to a second restricted process confined to the same
root; the receiver then `FSTAT`ed and read a file it had no path grant for.

**Evidence.** Sender and receiver are both restricted to `/tmp/ffbox`; only the
sender holds `/tmp/ff-outside.txt` as fd 5. Pre-fix, with the check disabled:
`rights-recv: n=1 errno=0 fd=5 fstat=0 size=14 ctrunc=0`
(`ff: SUMMARY pass=11 fail=1`, exit 1). Post-fix:
`rights-recv: n=1 errno=0 fd=-1 fstat=-9 size=0 ctrunc=1`,
`PASS ff-sandbox`, `pass=12 fail=0`, exit 0 — no descriptor, `EBADF` as for an
invalid number, and the same `MSG_CTRUNC` an over-capacity batch produces.
Transcripts: [evidence/scm-rights-boundary.md](evidence/scm-rights-boundary.md).

**Guard.** `received_descriptors_are_checked_against_the_receivers_policy`
requires `current_sandbox` + `permits_read` before `stoat_fd::bind` and the
`lost` truncation path; removing the check fails it with
`recvmsg() installs received descriptors without consulting the receiver's sandbox policy`.

**Limitation.** Case (a) is now evidenced in-guest: the same sender/receiver
pair passes an in-root handle (`fd=5`, `fstat=0`, `read=31`, `ctrunc=0`) and has
its out-of-root handle dropped (`fd=-1`, `fstat=-9`, `ctrunc=1`) in one run.
Denial and overflow remain deliberately indistinguishable; sender-side parsing
was re-read and relies on the existing `fdpass` coverage rather than new
fuzzing.

**Next actionable task.** Audit named shared memory across the sandbox
boundary: confirm `SHM_OPEN`/`SHM_UNLINK` name policy cannot be used by a
restricted process to attach an object created under a different root, that the
`ShmId` in an fd description cannot be confused with another owner's object,
and add an in-guest probe where a restricted sibling maps a supervisor-created
object it was not granted. **Done as TIG-SEC-058 below.**

### TIG-SEC-058 — a foreign create displaced another principal's named object

**Classification: CONFIRMED CROSS-PRINCIPAL NAME DESTRUCTION AND FRAME LEAK,
MEDIUM, FIXED.**
`shm::create_owned` and `create_anonymous` chose the first slot whose `refs`
was zero as free, without checking `unlinked`. A *named* object whose last
descriptor and mapping had gone away (creator exit, or `close` plus `munmap`)
correctly keeps its name and stays in the table with `refs == 0`; the next
create anywhere in the system then overwrote that slot. Three effects:

1. the name disappeared, so a later `SHM_OPEN` returned `ENOENT` instead of
   `EACCES` and the object looked as if it had never existed;
2. the displaced object's page table was dropped without `frames::free`, so
   every committed frame and its `LIVE_BYTES` accounting were lost for the rest
   of the boot;
3. any principal could destroy another principal's named object — a restricted
   process only needs to create an object of its own.

**Evidence.** The new `shmiso` gate in `cargo xtask ctest` runs a trusted
supervisor and two restricted children in different roots (`/tmp/shmiso-a`,
`/tmp/shmiso-b`). The supervisor creates `/shmiso-sup`; sandbox A creates
`/shmiso-a` and exits without unlinking it; sandbox B probes it, sees `EACCES`,
then creates its own object and probes again. Pre-fix the second probe returned
`ENOENT`:

```
shmiso: root=/tmp/shmiso-b read=223 passed=7 status=1
iso FAIL crossroot-name-survives-foreign-create errno=2
```

(`ctest: FAIL shmiso`, exit 1). Post-fix the same probe is `EACCES`, the
trusted supervisor can still open `/shmiso-a` and read `A`, and `/sys/files`
reports the same `shm_objects`/`shm_bytes` as before the test ran.

**Fix.** Slot reuse now requires `refs == 0 && unlinked`; a named object stays
in the table until `SHM_UNLINK`. A defensive `free_frames` runs on any slot
about to be reused that still holds pages, so a slot can never be the place a
segment's memory is silently lost.

**Guard.** `shmiso` (`crossroot-name-survives-foreign-create`, plus the closing
`shm_objects`/`shm_bytes` equality). Reverting the reuse rule fails the gate with
`errno=2` at that check.

**What the gate proves.** Cross-root `SHM_OPEN`/`SHM_UNLINK`/`O_CREAT` denial for
both a supervisor-owned and another root's object; a named object surviving its
creator's exit; name reuse after unlink producing a fresh zeroed object; a
`fork` inside a root inheriting the mapping; `MAP_PRIVATE` of a shm descriptor
and a descriptor number the process does not hold being refused; detaching an
unmapped address being refused; 64 attach/detach cycles per root without
leaking objects or bytes; and the trusted supervisor still reaching both
objects.

**Not proven / tracked.** That no other escape exists (paths, sockets,
descriptor grants, a forged `ShmId`); a broker deliberately passing a
descriptor is the supported grant and is not a denial. The 16-object table is a
fixed bound: a restricted process can still create objects and make creation
fail for others, which is a documented availability limit and not claimed safe
against denial of service here.

**Next actionable task.** Settings end-to-end (wallpaper, shortcuts, clock
format, pointer speed share the accent path but have no guest assertion).
