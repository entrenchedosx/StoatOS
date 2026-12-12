# StoatOS Project Fortress I — Phase 33 Security Report

> Historical phase record. It describes the tree at the phase date; current capability is in
> [STATUS.md](STATUS.md) and [SECURITY.md](../SECURITY.md).

| Field | Value |
| --- | --- |
| Phase | 33 — Project Fortress I |
| Baseline | `3e1bae3341fdb260847df2ada911f8ff659278a4` (`main`) |
| Hardening commits | `34dd52f`, `041b419`, `0e9dddc` |
| Report date | 21 November 2026 |
| Scope | Kernel exploit mitigations, application isolation, capability boundaries, resource containment, and security regression coverage |
| Detailed test record | This document and `STATUS.md`; command evidence is retained under `build/` |

## 1. Executive summary

Phase 33 hardened four concrete authority boundaries:

1. **TIG-SEC-047 — SMEP and SMAP:** supervisor-mode execution and data access to user pages are now blocked by hardware where the CPU supports the features. The bits are CPUID-gated, applied on the BSP and every AP, and asserted from the live CR4 value.
2. **TIG-SEC-048 — sandbox fork amplification:** restricted processes share a four-process tree budget, so repeated `fork` cannot multiply per-process memory allowances without bound.
3. **TIG-SEC-049 — raw network authority:** restricted content processes can no longer create `AF_INET` sockets. Local `AF_UNIX` IPC and explicitly broker-passed descriptors remain available.
4. **TIG-SEC-050 — system clipboard access:** restricted content processes can no longer read or replace the global clipboard. Trusted applications are unchanged.

Each new isolation control has a hostile guest regression. The network and clipboard probes were observed failing against the previous kernel before their fixes; the tree-budget probe requires the fourth fork to fail. The existing sandbox escape regressions for `SPAWN`, shared-memory names, and `AF_UNIX` names remain green.

Phase 33 does **not** claim complete system security. The largest remaining gaps are ASLR/KASLR, compiler stack canaries and RELRO, package signatures, verified boot, a syscall allowlist, a shared tree-wide byte quota, and full cross-CPU revocation coverage for TIG-SEC-002.

## 2. Scope and assurance model

### In scope

- Supervisor/user memory protection on x86-64.
- Process-tree resource containment.
- Restricted-process filesystem, IPC, network, GUI, and clipboard authority.
- Capability inheritance and process creation boundaries.
- Persistent guest tests for the new controls.
- Preservation of earlier sandbox and memory-safety fixes.

### Out of scope / not claimed

- Resistance to an attacker with physical access, firmware control, a malicious hypervisor, or an already-compromised kernel.
- Microarchitectural side-channel isolation.
- Correctness of every file parser.
- Availability under arbitrary global resource pressure.
- Publisher authentication, Secure Boot, measured boot, or rollback protection.
- A verified TLS/HTTPS stack. The unfinished Phase 32 NSS certificate/TLS work is not claimed here.

### Status legend

| Status | Meaning |
| --- | --- |
| **ENFORCED AND GUEST-TESTED** | The control is implemented and exercised by a Ring 3 guest test or boot assertion. Any narrower interpretation is stated. |
| **IMPLEMENTED BUT UNVERIFIED** | Code exists, but the required negative or fault-injection test has not been completed. |
| **PARTIALLY ENFORCED** | A real control exists, but important cases or rights are not covered. |
| **MISSING** | No enforcement exists. |
| **BLOCKED** | The prerequisite implementation is unfinished or unavailable. |
| **NOT APPLICABLE** | The property does not apply to the current architecture. |

## 3. Threat model

| Attacker | Capability assumed | Guarantee targeted | Not guaranteed |
| --- | --- | --- | --- |
| **A — malicious user application** | Arbitrary Ring 3 code, all public syscalls, its own memory and descriptors | Cannot read, write or execute kernel mappings; invalid pointers are rejected; NX and W^X hold; faults terminate only the offender; frame, thread and tree limits apply | A separate kernel bug that corrupts memory; side-channel isolation |
| **B — compromised browser content process** | Controls a restricted process; may fork; may use its private root and explicitly passed descriptors | Path, spawn/exec, signal, shared-memory-name and AF_UNIX-name confinement; finite frame/thread quota; four-process tree limit; no ambient `AF_INET` creation; no ambient clipboard access | A kernel sandbox bug; a broker that deliberately grants excessive authority; inherited socket/clipboard authority that the kernel does not yet subdivide |
| **C — malicious file** | Crafted ELF, font, image, package or script supplied to a legitimate application | ELF validation, W^X/NX, parser bounds, malformed-image rejection; no unsigned package becomes trusted | Full parser correctness; publisher signatures |
| **D — network adversary** | Malformed packets, forged connection sequences, DNS replies, hostile TLS peers | Bounded parsing, DNS transaction/question checks, listener limits, fault containment | Verified TLS/HTTPS; Internet-scale validation; per-sandbox address policy |
| **E — malicious package** | Crafted package, manifest or payload; attempts to replace trusted files | Transactional install/rollback; `/home` and `/tmp` write policy; installed applications receive no capabilities | Publisher signatures, trusted update keys, measured boot, rollback protection |

## 4. Attack surface and controls

| Surface | Entry | Enforced barrier | Residual gap |
| --- | --- | --- | --- |
| Ring 3 → kernel | `int 0x80` syscall gate; checked user pointers | User/supervisor separation, NX, CR0.WP, SMEP/SMAP, validated HHDM copies | No seccomp-style syscall allowlist |
| User memory | ELF segments, `mmap`, `mprotect`, COW, file mappings | Per-process page tables, W^X, NX, guard pages, sandbox frame quota, TLB barriers | TIG-SEC-002 is not fully closed for every live cross-CPU revocation path |
| Process creation | `SPAWN`, `SPAWNV`, `SANDBOX_SPAWN`, `fork`, `execve` | Restricted callers cannot spawn or exec; children inherit policy; capability checks; four-process tree budget | A tree can still hold four independent per-process frame quotas |
| Filesystem | path lookup, open, create, rename, unlink | Path normalisation; `/home` and `/tmp` write policy; sandbox root; brokered descriptors | No per-file users/owners/modes; no package signature trust |
| IPC | pipes, AF_UNIX, `SCM_RIGHTS`, shared memory, eventfd/epoll | Descriptor ownership/lifetime; sandbox socket and shared-object namespaces | No general handle-rights broker or syscall policy |
| GUI | windows, shared surfaces, input, clipboard | Kernel-owned handles; ownership and surface-lifecycle checks; restricted processes cannot use the clipboard | No broker clipboard grant; compositor/client SMP validation is limited |
| Network | virtio-net, TCP/UDP, DNS, listeners | Bounded packet parsing; DNS checks; queue limits; restricted processes cannot create `AF_INET` sockets | No verified TLS; inherited network descriptors retain sender-granted authority; no per-address policy |
| Executables/packages | ELF loader, interpreter, `.sapp` installation | Loader validation; W^X; transactional install | No stack canaries; no package signatures |
| Boot | Limine, kernel image, initramfs | Kernel section permissions; NX/W^X; 128 MiB product boot guard | No Secure Boot, signed initramfs, measured boot or rollback protection |

## 5. Findings

### TIG-SEC-047 — SMEP and SMAP were never enabled

**Severity:** HIGH

**Status:** FIXED — ENFORCED AND GUEST-TESTED (configuration); fault-injection negative control not implemented

**Root cause.** The BSP and AP CR4 setup did not enable SMEP or SMAP, and CPUID leaf 7 was not read. The kernel therefore allowed Ring 0 to execute user-accessible pages and to dereference user virtual addresses without an explicit supervisor-access window.

**Change.** `arch::cpu` now detects SMEP (CPUID leaf 7, EBX bit 7) and SMAP (EBX bit 20), sets CR4 bits 20/21 only when supported, and applies the same configuration on every AP. `process::init` fails loudly if a detected feature is not set in the live CR4. The boot self-test records the value and `/sys/cpuinfo` reports it. Existing kernel copies of user data use HHDM aliases, so no STAC/CLAC window is required by the normal copy paths.

**Evidence.**

```text
protections: ok (W^X sections, NX, stack guards,
               SMEP=on SMAP=on CR4=0x300020)
[PASS] kernel-supervisor-protections
```

**Limitation.** No guest test deliberately executes or reads a user page from Ring 0 and recovers from the resulting #PF. The hardware configuration and absence of regressions are verified; the fault path is architectural evidence, not a reproduced negative control.

### TIG-SEC-048 — fork multiplied the sandbox frame quota

**Severity:** MEDIUM

**Status:** FIXED — ENFORCED AND GUEST-TESTED

**Root cause.** Every restricted process had a finite `frame_limit`, but `fork_copy` copied that allowance into each child. A content process could create many descendants, each with a fresh quota.

**Change.** Each restricted policy owns a shared `TreeBudget` of four live processes. `SANDBOX_SPAWN` reserves the leader slot; `fork` reserves a child slot before allocating an address space or descriptor table. A RAII `TreeSlot` releases every early-failure reservation. The leader's committed slot is released exactly once when the process group ends. `/sys/sandbox` exposes live and limit counts.

This is a **process-count** budget, not a shared byte quota. A four-process tree can still commit four independent per-process frame allowances.

**Evidence.** `ff-sandbox` holds three live children, requires the fourth fork to fail with `EAGAIN`, releases the children through pipes and reaps them. The combined hostile probe reports **30 checks, denials=all**.

### TIG-SEC-049 — restricted processes could create raw network sockets

**Severity:** HIGH

**Status:** FIXED — ENFORCED AND GUEST-TESTED

**Root cause.** The `SOCKET` syscall dispatched every non-`AF_UNIX` domain to the network stack without consulting the sandbox policy. A restricted content process could create an IPv4 endpoint, then bind, listen, connect, send and receive without a broker or an inherited descriptor.

**Change.** `Policy` now has a default-false `may_use_network` right. `SOCKET` rejects non-`AF_UNIX` families with `EACCES` before allocating kernel socket state. `AF_UNIX` remains available for local IPC. An explicitly passed `SCM_RIGHTS` socket remains an authorised broker descriptor. Trusted processes are unchanged.

**Discriminating evidence.** The new probe failed on the previous kernel with `inet-socket result=6 errno=0`: descriptor 6 had been created successfully. The final probe reports `probe checks=30 denials=all`.

**Limitation.** An inherited socket retains the network authority granted by its sender. Per-descriptor address/port rights and a per-sandbox network allowlist are not implemented; brokers must validate what they pass.

### TIG-SEC-050 — restricted processes could read and replace the system clipboard

**Severity:** HIGH

**Status:** FIXED — ENFORCED AND GUEST-TESTED

**Root cause.** GUI calls 21 (`CLIP_SET`) and 22 (`CLIP_GET`) were unprivileged for every process, including restricted content processes. A compromised renderer could read another application's copied passwords or private text and overwrite the user's clipboard.

**Change.** `Policy` now has a default-false `may_use_clipboard` right. GUI dispatch rejects calls 21 and 22 with `EACCES` before entering the GUI server. Trusted applications are unchanged. The right exists so a future broker can expose a deliberate, user-authorised copy/paste operation without restoring ambient access.

**Discriminating evidence.** The pre-fix probe returned `clipboard-set result=0` and `clipboard-get result=12`; the 12 bytes were the probe's own prior write, proving both directions were reachable. After the fix both calls return `EACCES`, and the 30-check probe passes.

**Limitation.** No broker clipboard path exists yet. Restricted content processes cannot currently implement user-initiated copy/paste; adding it must require an explicit user gesture and must not re-expose the global clipboard.

## 6. Preserved earlier protections

These controls predate Phase 33 and were re-exercised rather than reimplemented:

- **TIG-SEC-041/042/043:** legacy `SPAWN`, shared-memory namespace, and AF_UNIX namespace escapes remain closed. The hostile sandbox probe still passes all denial checks.
- User/supervisor separation with separate CR3s; the kernel half is not user-accessible.
- NX/NXE, CR0.WP, W^X, read-only kernel rodata, non-executable data, and unmapped kernel stack guards.
- Validated HHDM user copies with null, supervisor, noncanonical, overflow, read-only-output and unmapped-pointer checks.
- Fault containment for null, NX, write-to-read-only, guard-page and invalid-pointer faults.
- Sandbox root isolation, read-only `/sys` allowlist, no spawn/exec, self-only signals, frame/thread quotas, AF_UNIX and shared-memory namespace checks.
- Capability checks for kill, power, launch and settings; installed applications receive no capabilities.
- DNS transaction/question validation, bounded packet parsing, ELF loader validation, and transactional package installation.

## 7. Security posture

| Property | Status | Evidence / qualification |
| --- | --- | --- |
| NX/NXE | ENFORCED AND GUEST-TESTED | Existing page-permission tests and fault containment |
| W^X | ENFORCED AND GUEST-TESTED | RWX refused; RW→RX transition supported |
| SMEP | ENFORCED AND GUEST-TESTED (configuration) | CPUID-gated CR4.20; live self-test; no deliberate #PF negative control |
| SMAP | ENFORCED AND GUEST-TESTED (configuration) | CPUID-gated CR4.21; all C tests and foundation probes pass with it active |
| Sandbox process-tree limit | ENFORCED AND GUEST-TESTED | Four-process `TreeBudget`; fourth fork returns `EAGAIN` |
| Restricted raw network sockets | ENFORCED AND GUEST-TESTED | Non-`AF_UNIX` `SOCKET` returns `EACCES`; broker descriptors still work |
| Restricted clipboard access | ENFORCED AND GUEST-TESTED | `CLIP_SET`/`CLIP_GET` return `EACCES`; trusted apps unchanged |
| TIG-SEC-002 cross-CPU revocation | PARTIALLY ENFORCED | Barriers exist; COW/file-backed/concurrent-exit cases remain incomplete |
| Tree-wide byte quota | MISSING | Four processes can each spend their own `frame_limit` |
| ASLR | MISSING | PIE image-base bias only; stack, heap, mmap, TLS and interpreter placement are fixed |
| Kernel ASLR | MISSING | Fixed virtual kernel base; no early secure relocation |
| Stack canaries | MISSING | C builds use `-fno-stack-protector`; no `__stack_chk_guard`/`__stack_chk_fail` |
| RELRO | MISSING | C links use `-z norelro` |
| Per-process syscall allowlist | MISSING | Sandbox restricts authority, not the syscall table |
| Package signatures / trusted update keys | MISSING | `.sapp` installation is transactional but unsigned |
| Secure Boot / measured boot / signed initramfs | MISSING | Limine chain is unsigned and unmeasured |
| Verified TLS/HTTPS | BLOCKED | Phase 32 NSS certificate/TLS work is unfinished |

## 8. Verification

### 8.1 Final hardening gates

These were run after the transport and clipboard policy changes, with the final formatting applied:

| Gate | Result |
| --- | --- |
| `cargo xtask lint` | **PASS** — formatting, host crates, kernel, legacy desktop, userspace |
| `cargo xtask test` | **PASS** — host and documentation tests |
| `STOATOS_QEMU_CPU=max cargo xtask ctest --tcg --mem 1024` | **67/67 PASS**, two boots |
| `STOATOS_QEMU_CPU=max cargo xtask firefox-foundation --tcg --mem 1024` | **25/25 PASS**; `SMEP=on SMAP=on CR4=0x300020`; sandbox probe **30 checks, denials=all** |

### 8.2 Phase baseline matrix

The broader product matrix was run earlier in Phase 33, before the final sandbox-only policy fixes. Those later changes were re-exercised by the final `ctest` and `firefox-foundation` runs above, but the full matrix was not rerun after them.

| Gate | Result |
| --- | --- |
| `cargo xtask security --tcg --mem 1024` | **PASS** — host tests, `ctest` 67/67, **6/6** hardware/SMP/IOAPIC variants |
| `cargo xtask smoke02 --tcg --mem 1024` | **PASS: 150/150** |
| `cargo xtask apps --tcg --mem 512` | **PASS: 53/53**, including install and reboot persistence |
| `cargo xtask interactions --tcg --mem 512` | **PASS: 114/114** |
| `cargo xtask ux --tcg --mem 512` | **PASS: 135/135** |
| `cargo xtask gui-fault --tcg --mem 512` | **PASS: 47/47** |
| `cargo xtask bootlimit --tcg` | **PASS: 7/7** — 128 MiB product boot, 2 605 KiB initramfs |
| `cargo xtask ctest --tcg --mem 1024` (default CPU) | **PASS: 67/67**, two boots |

### 8.3 Known failures and unrun suites

**`firefox-runtime` — 137/144.** Five SQLite transaction checks and two summary checks fail. The run used a CPU without SMEP/SMAP support. The failing path is the pre-existing dirty `userland/libc/src/sys.c` SQLite inode work: `fstat` calls `fill_stat(..., NULL)`, leaving `st_ino` zero while `stat(path)` hashes the path. This is not a Phase 33 file and was not changed. It is recorded as a failure, not a pass.

**`smoke --tcg --mem 512` — 71 checks, 1 failed.** The harness expects a colon after `started PID <n>`, while the Terminal emits `started PID <n> via ...`. No kernel exception or panic occurred. This is a pre-existing harness parsing mismatch.

**Not run:** `typography`, `notes-text`, `audiotest`, and `disk-fault`. Phase 33 did not modify their code paths.

## 9. Residual risk and next milestone

### Highest remaining risks

1. **No ASLR or KASLR.** Address-dependent exploitation is easier than it should be.
2. **No compiler stack canaries or RELRO.** C stack overflows are not caught by a runtime guard.
3. **Tree limit is process-count only.** Four descendants can still multiply the per-process frame allowance.
4. **SMEP/SMAP lack a fault-injection negative control.**
5. **TIG-SEC-002 remains open** for some COW, file-backed, shared-memory and concurrent-exit revocation paths. Ordinary applications remain pinned to CPU 0.
6. **No package authenticity or verified boot.** An attacker who can modify the disk image can replace userspace or the initramfs.
7. **No verified TLS/HTTPS.**
8. **No syscall allowlist or complete broker rights model** for browser content.

### Recommended next milestone

Implement a **shared per-tree committed-frame budget** and a **compiler/runtime hardening pass**:

- shared frame accounting with correct COW ownership;
- `-fstack-protector-strong` with a per-process random `__stack_chk_guard` and `__stack_chk_fail`;
- RELRO where the loader supports it;
- a controlled SMEP/SMAP fault-injection self-test;
- extension of TIG-SEC-002 to COW, file-backed and concurrent-exit cases.

## 10. Change history

| Commit | Change |
| --- | --- |
| `34dd52f` | CPUID-gated SMEP/SMAP, live CR4 verification, shared sandbox process-tree budget, hostile guest regressions, initial Phase 33 report |
| `041b419` | Denied raw network socket creation to restricted processes; fails-first AF_INET regression |
| `0e9dddc` | Denied clipboard reads and writes to restricted processes; fails-first clipboard regression |
