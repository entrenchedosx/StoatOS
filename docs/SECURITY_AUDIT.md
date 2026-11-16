# TigerOS 3.1 — Phase 6 Security Audit

**Status:** active audit, not a claim of completeness. The unexplained SMP
corruption is **not** closed: a concrete teardown race was found and fixed, but
the preserved failure has not been deterministically reproduced against the old
code. Ordinary applications therefore remain pinned to CPU 0.

**Baseline:** local `main` at `491116d2a902975ae3962de3df3470c3e909cfba`
(the Phase 6 brief's reported `d555a58` was not the checked-out commit).
Host free space was 3.9 GiB before and after this pass. No TigerWeb/TigerMC
files, saved worlds, persistent images or physical disks were modified.

## Findings

Severity follows the Phase 6 brief. A panic is not automatically rated
CRITICAL, and a source-level race is not called deterministic unless it was
actually reproduced against the defective code.

| ID | Severity | Component | Status |
| --- | --- | --- | --- |
| TIG-SEC-001 | HIGH | Address-space teardown / scheduler | FIXED; stress-verified; exact preserved-crash attribution UNCONFIRMED |
| TIG-SEC-002 | HIGH | `mprotect` / cross-CPU TLB | FIXED; source-level regression coverage only |
| TIG-SEC-003 | HIGH | Process-group exit / syscall authority | FIXED; stress-verified |
| TIG-SEC-004 | HIGH | `sigreturn` / user context restoration | CONFIRMED VULNERABILITY, FIXED AND REGRESSION-TESTED |
| TIG-SEC-005 | LOW | Page cache truncate/read interleaving | SUSPECTED; fixed defensively; no deterministic reproducer |
| TIG-SEC-006 | LOW | GUI owner cleanup | CONFIRMED CORRECTNESS DEFECT, FIXED (introduced and caught in this pass) |
| TIG-SEC-007 | — | Exact cause of preserved `q35-smp2-user` fault | BLOCKED / UNCONFIRMED |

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
also forces a shootdown for permission changes that free no frame.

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

### TIG-SEC-004 — `sigreturn` accepted a handler-modified noncanonical context

**Classification: CONFIRMED VULNERABILITY.** A `SA_SIGINFO` handler can edit
the writable `ucontext_t` on its stack. The old `sigreturn` validated the
**pre-handler** `saved.frame`, then applied `ucontext` edits to a new frame and
never revalidated the result. A handler could set
`REG_RIP = 0x8000000000000000` (or a noncanonical `RSP`) and the kernel returned
it through `iretq` from Ring 0.

The diagnostic run recorded:

```text
WARN signal: sigreturn restored rip=0x8000000000000000 rsp=0x7fffffffeea0
WARN signal: sigreturn reject saved rip=0x8000000000000000
```

The first line proves the forged value was accepted. The resulting fault was
contained on this run, but a noncanonical RIP/RSP loaded by `iretq` is a
user-triggerable kernel-mode fault and a denial-of-service hazard. The
regression test is the malicious child in `userland/programs/sigtest.c`
(`check_hostile_sigreturn`): it must die in user mode while the parent and
kernel continue.

**Fix.** `sigreturn` now applies the user-visible context first and then
validates the final `cs`, `ss`, `rip`, and `rsp` (including the `USER_END`
canonical boundary) before installing it. `rflags` is still sanitized to
arithmetic/condition flags.

**Verification.** The adversarial pre-fix run accepted the forged RIP; after
the fix `cargo xtask ctest` passed 63/63 checks, including `sigtest`, and the
hostile child exited 134 without a kernel exception.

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
The teardown race above is a real defect on the same path and is consistent
with the evidence, but a deterministic old-code reproduction was not achieved.
The conservative policy remains in force. Do not describe the SMP corruption
investigation as complete.

## Attack-surface coverage

| Area | Status | Notes |
| --- | --- | --- |
| Syscall dispatch and user pointers | REVIEWED (bounded) | Existing Rust `syscall-test`, C `badptr`/isolation tests; pointer/range helpers inspect complete ranges before copies. Not an exhaustive per-syscall proof. |
| ELF loading | REVIEWED (bounded) | `tiger-elf` validates headers, bounds, W^X, overlap, entry, TLS and stack size; host tests plus malformed-executable guest tests. Dynamic relocations/symbol resolution not re-audited here. |
| Signals / `sigreturn` | REVIEWED, fixed | TIG-SEC-004; selectors, final RIP/RSP and flags validated. Queued signals/job control remain absent. |
| Page tables / COW / shared memory | PARTIAL | TLB dirty markers added; page-table and frame lifetime invariants exercised by SMP memory stress. Full walk/overflow audit remains open. |
| Process/thread lifetime | REVIEWED, fixed | TIG-SEC-001/003; slot reuse and join paths stress-tested. |
| Scheduler / SMP | PARTIAL | Global scheduler lock, owner checks, teardown barrier tested. Exact pre-existing corruption attribution blocked. |
| Filesystem / page cache | PARTIAL | Truncate/mmap claim already existed; TIG-SEC-005 hardening. Journal/recovery, rename atomicity and crash consistency not exhaustively audited. |
| AHCI / NVMe | NOT REVIEWED (full) | Read-only capability probes only; DMA buffer and PRP/list lifetime audit remains. |
| USB / xHCI | PARTIAL | Descriptor and report lengths are bounded; stale short-IN bytes are zeroed. No malicious physical device or full event-ring lifetime test. |
| PCI / IOMMU / DMA | PARTIAL / BLOCKED | BAR/IRQ claims and read-only probes exist; no IOMMU isolation. Do not claim DMA isolation against malicious devices. |
| Network / IPC | PARTIAL | smoltcp-backed stack; DNS parser has mutation tests and bounded lengths. Full socket/TCP state and descriptor-passing lifetime audit remains. |
| GUI / TigerGlass | PARTIAL | Surface geometry, stride, byte lengths and ownership checks; shared-surface TLB dirty marker added. No redesign; GUI fault attach timeout not resolved. |
| Boot/firmware | NOT REVIEWED (full) | Limine handoff, ACPI/MADT/MCFG parsing and memory-map bounds are partially checked; no adversarial firmware image campaign. |
| Firefox/SpiderMonkey | NOT REVIEWED | Not rebuilt or modified in this phase; existing validation unchanged. |

## Verification actually run

| Gate | Result |
| --- | --- |
| `cargo xtask build` | PASS |
| `cargo xtask test` | PASS: 558 host tests, 0 failures |
| `cargo xtask security --tcg --mem 1024` | PASS: host tests + C suite 63/63 + SMP matrix 6/6, no kernel fault |
| `cargo xtask ctest --tcg --mem 1024` | PASS twice: 63 checks, 0 failures; two boots |
| `cargo xtask smp --tcg --mem 1024` | PASS 6/6 variants |
| Extra `q35-smp4-user` boots | 4/4 PASS after the fixes |
| Extra `q35-smp2-user` boots | 3/3 PASS after the fixes |
| `q35-smp4` standard (no stress apps) | PASS |
| `cargo xtask smoke --tcg --mem 1024` | PASS: 94 checks, 0 failed; two boots and Notes persistence |
| `cargo xtask smoke02 --tcg --mem 1024` | PASS: 150 checks, 0 failed; isolated apps and reboot persistence |
| `cargo xtask interactions --tcg --mem 1024` | PASS: 114 checks, 0 failed; cross-window operations and reboot |

Not run in this pass (coverage gap, not a pass): `ux`, `apps`, `sdk`,
`nettest`/`dnstest`, `diskfull`, `disk-fault`, `gui-fault`, `bootlimit`,
fault-injection suites, host fuzzers, and all physical-hardware validation. The
new `cargo xtask security` command is intended as the repeatable gate for the
kernel/C/SMP tests above, not as proof that the unrun suites are clean. The
GUI-fault attach-timeout flake was not reproduced or resolved in this pass.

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
adversarial regression test. The process-teardown and remote-TLB defects found
on the SMP path are fixed and stress-tested. The preserved SMP crash still has
no deterministic explanation, so TigerOS is **not ready** to remove CPU-0
pinning or to claim general SMP safety. Disk space is exhausted to 3.9 GiB;
broad fuzzing and the remaining full-system suites are blocked or deferred.
