# TigerOS 3.1 — Phase 8 Security Audit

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
TigerWeb/TigerMC files, saved worlds, persistent images or physical disks were
modified by the audit commits.

## Findings

Severity follows the Phase 7 brief. A panic is not automatically rated
CRITICAL, and a source-level race is not called deterministic unless it was
actually reproduced against the defective code.

| ID | Severity | Component | Status |
| --- | --- | --- | --- |
| TIG-SEC-001 | HIGH | Address-space teardown / scheduler | FIXED; stress-verified; exact preserved-crash attribution UNCONFIRMED |
| TIG-SEC-002 | HIGH | `mprotect` / cross-CPU TLB | FIXED; source-level regression coverage only |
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
| TIG-SEC-021 | HIGH | Raw `TIGER_SYS_RECVFROM` address write | CONFIRMED USER-BUFFER OVERRUN, FIXED; guest canaries for the old rejection and the 8-byte safe path |
| TIG-SEC-022 | MEDIUM | Shared mapping release during group exit | CONFIRMED LIFETIME DEFECT, FIXED; C suite and concurrent group-exit stress passed |
| TIG-SEC-023 | LOW (latent) | TLB IPI payload/sequence ordering | CONFIRMED MEMORY-ORDERING DEFECT, FIXED; source-level only; production callers use full-address-space shootdown |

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

**Verification.** `TIGEROS_HW_ONLY=q35-smp2-user cargo xtask hardware --tcg --mem 1024`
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
`cargo check -p tiger-kernel --target x86_64-unknown-none` pass. The virtual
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
`TIGER_SYS_RECVFROM` ABI still has no address-capacity argument, so a process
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
The ABI 1.2 `TIGER_SYS_RECVFROM(fd, buffer, length, address)` has no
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

## Attack-surface coverage

| Area | Status | Notes |
| --- | --- | --- |
| Syscall dispatch and user pointers | REVIEWED (bounded) | Existing Rust `syscall-test`, C `badptr`/isolation tests; pointer/range helpers inspect complete ranges before copies. Not an exhaustive per-syscall proof. |
| ELF loading | REVIEWED (bounded) | `tiger-elf` validates headers, bounds, W^X, overlap, entry, TLS and stack size; host tests plus malformed-executable guest tests. Dynamic relocations/symbol resolution not re-audited here. |
| Signals / `sigreturn` | REVIEWED, fixed and fails-first tested | TIG-SEC-004; post-ucontext selectors, RIP/RSP and flags validated. Queued signals/job control remain absent. |
| Page tables / COW / shared memory | PARTIAL | TLB dirty markers added; TIG-SEC-009/010 return last COW frames and enforce the private-file frame quota. Page-table and frame lifetime invariants exercised by SMP memory stress; full walk/overflow audit remains open. |
| Process/thread lifetime | REVIEWED, fixed | TIG-SEC-001/003; slot reuse and join paths stress-tested. |
| Scheduler / SMP | PARTIAL | Global scheduler lock, owner checks, teardown barrier tested. Exact pre-existing corruption attribution blocked. |
| Filesystem / page cache | PARTIAL | Truncate/mmap claim and TIG-SEC-005 hardening; TIG-SEC-011 fixes deferred-read offset delivery; TIG-SEC-013 bounds snapshot capacity; TIG-SEC-015 bounds small decompression budgets. Journal/recovery, rename atomicity and crash consistency not exhaustively audited. |
| AHCI / NVMe | PARTIAL | Read-only capability probes only; TIG-SEC-012 widens `CAP.MQES` arithmetic. DMA buffer and PRP/list lifetime audit remains. |
| USB / xHCI | PARTIAL | Descriptor and report lengths are bounded; stale short-IN bytes are zeroed. No malicious physical device or full event-ring lifetime test. |
| PCI / IOMMU / DMA | PARTIAL / BLOCKED | BAR/IRQ claims and read-only probes exist; TIG-SEC-016/018 bound virtio DMA PFNs and MSI-X table programming; no IOMMU isolation. Do not claim DMA isolation against malicious devices. |
| Network / IPC | PARTIAL | smoltcp-backed stack; DNS parser has mutation tests and bounded lengths. TIG-SEC-014 fixes a descriptor-lifetime leak in `recvmsg`; TIG-SEC-016 bounds legacy virtio-net DMA addressing; TIG-SEC-017 fixes short socket-address buffers and is fails-first tested. TCP state/timing and the remaining `SCM_RIGHTS` matrix still need review. |
| GUI / TigerGlass | PARTIAL | Surface geometry, stride, byte lengths and ownership checks; shared-surface TLB dirty marker added. No redesign; GUI fault attach timeout not resolved. |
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
| `cargo check -p tiger-kernel --target x86_64-unknown-none` after TIG-SEC-014/015 | PASS |
| `cargo xtask test` after TIG-SEC-014/015 | PASS: 560 host tests, 0 failures |
| `cargo test -p tiger-vfs --lib` after TIG-SEC-015 | PASS: 60 tests, 0 failures, including the small-budget regression |
| `cargo xtask ctest --tcg --mem 1024` after TIG-SEC-014/015 | PASS: 63 checks, 0 failures, two boots; `fdpass` includes the null-control regression |
| Pre-fix `fdpass` ctest (null-control guard removed) | Expected FAIL: `fdpass` failed the `MSG_CTRUNC` check; 63 checks, 3 failures |
| Pre-fix targeted tar regression | Expected FAIL: `min > max. min = 4096, max = 2` panic |
| `cargo test -p tiger-vfs --lib` after TIG-SEC-013 | PASS: 59 tests, 0 failures, including the huge-capacity regression |
| `cargo xtask ctest` against pre-fix `sigreturn` | Expected FAIL: 63 checks, 3 failures; child status 139. Evidence: `docs/evidence/sigreturn-regression-pre-fix.txt` |
| `TIGEROS_HW_ONLY=q35-smp2-user cargo xtask hardware --tcg --mem 1024` after TIG-SEC-008 | PASS: focused `q35-smp2-user` 1/1, no kernel fault |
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
| `cargo check -p tiger-kernel --target x86_64-unknown-none` after TIG-SEC-016/017 | PASS |
| `cargo xtask nettest --tcg --mem 1024` after TIG-SEC-016 | PASS: 7 checks, 0 failures; normal virtio-net DMA path |
| Pre-fix `getsockname` capacity probe (TIG-SEC-017) | Expected FAIL: `sockname-capacity ... guard=damaged`, guest `SUMMARY fail=1`; evidence `build/nettest-sockname-prefix.log` |
| `cargo xtask nettest --tcg --mem 1024` after TIG-SEC-017 | PASS: 7 checks, 0 failures; `sockname-capacity ... guard=intact`; evidence `build/nettest-sockname-fixed.log` |
| `cargo fmt --all -- --check` and kernel check after TIG-SEC-018 | PASS |
| `cargo xtask test` after TIG-SEC-016/017/018 | PASS: 560 host tests, 0 failures |
| `cargo xtask ctest --tcg --mem 1024` after TIG-SEC-016/017/018 | PASS: 63 checks, 0 failures, two boots; `fdpass` and Unix-socket tests retained |
| `cargo xtask nettest --tcg --mem 1024` final after TIG-SEC-018 | PASS: 7 checks, 0 failures; `sockname-capacity ... guard=intact`; evidence `build/nettest-final-20261116.log` |
| `TIGEROS_HW_ONLY=q35-smp2-user cargo xtask hardware --tcg --mem 1024` after TIG-SEC-018 | PASS: 1/1 variant, 25 checks, 0 failures, no kernel fault; two CPUs observed |
| `cargo xtask dnstest --tcg --mem 1024` after image repair and DNS fixes | PASS: 29 checks, 0 failures; initramfs 2548 KiB, startup payload 5498 KiB; wrong-id and wrong-question forged responses ignored |
| `cargo xtask nettest --tcg --mem 1024` after TIG-SEC-021 | PASS: 7 checks, 0 failures; ICMP 8-byte destination `guard=intact`, raw old call `result=-22 guard=intact` |
| `cargo test -p tiger-protocol --lib` after ABI 1.15 | PASS: 18 tests, 0 failures; 63-call density/header consistency retained |
| `cargo xtask test` after Phase 8 fixes | PASS: 560 host tests, 0 failures |
| `cargo xtask ctest --tcg --mem 1024` after Phase 8 fixes | PASS: 63 checks, 0 failures, two boots |
| `TIGEROS_HW_ONLY=q35-smp2-user cargo xtask hardware --tcg --mem 1024` after Phase 8 fixes | PASS: 1/1 variant, 25 checks, 0 failures; two CPUs, concurrent group exit |
| `cargo fmt --all -- --check` and kernel check after Phase 8 fixes | PASS |
| MSI-X malformed-table fixture | NOT RUN; source-level bounds only |
| Cross-CPU `mprotect`/unmap/remap race fixture | NOT RUN; TIG-SEC-002 remains timer-driven and TIG-SEC-023 source-only |

Not run in this pass (coverage gap, not a pass): `ux`, `apps`, `sdk`,
`diskfull`, `disk-fault`, `gui-fault`, `bootlimit`, the full SMP matrix,
fault-injection suites, host fuzzers, and all physical-hardware validation.
The focused two-CPU hardware gate was run, but the full six-variant matrix was
not. The new `cargo xtask security` command is intended as the repeatable gate
for the kernel/C/SMP tests above, not as proof that the unrun suites are clean.
The GUI-fault attach-timeout flake was not reproduced or resolved in this pass.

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
still has no deterministic explanation. TigerOS is **not ready** to remove
CPU-0 pinning or to claim general SMP safety. Free host space fell from about
4.2 GiB to 3.9 GiB after the focused builds and guest runs; broad fuzzing and
the remaining full-system suites were still not executed in this pass.
