# TigerOS Phase 33 — Project Fortress I

**Date:** 21 November 2026

**Baseline HEAD:** `3e1bae3341fdb260847df2ada911f8ff659278a4` (`main`), with the
pre-existing uncommitted NSS/Phase 32 work preserved. The unfinished NSS
certificate database work was not changed semantically, continued or committed
by this phase; already-modified NSS/xtask files were only passed through
`rustfmt` so the repository lint gate could run.

**Scope:** OS security architecture, not application feature work. The phase
prioritises defences that make whole exploitation classes harder, and reports
the remaining gaps rather than claiming a complete security certification.

## Threat model

| Attacker | Capability assumed | Security guarantee targeted | Explicitly not guaranteed |
| --- | --- | --- | --- |
| **A — malicious user application** | Arbitrary Ring 3 code, all public syscalls, its own memory and descriptors | Cannot read/write kernel mappings, cannot execute NX/user memory from Ring 0, cannot forge a capability, cannot exceed its frame/thread/process budget, faults are contained to its process | Cannot stop a kernel bug that independently corrupts memory; no microarchitectural side-channel isolation |
| **B — compromised browser content process** | Controls a restricted process, may fork, use brokered descriptors and its own root | Path, spawn/exec, signal, shared-memory-name and AF_UNIX-name confinement; finite frame/thread quota; fork fan-out is bounded by a shared tree budget; no ambient AF_INET socket creation or system clipboard access, so both require an explicit broker grant; no authority is gained by executable name or PID | A kernel sandbox bug, a passed descriptor with broader rights than intended, or a broker that deliberately grants excess authority |
| **C — malicious file** | A crafted ELF, font, image, package or script given to a legitimate application | ELF loader validation, W^X, font/parser bounds, refusal of malformed images; no unsigned package becomes trusted | Full parser correctness; no package signature verification exists yet |
| **D — network adversary** | Malformed/forged packets, connection sequences, DNS replies, hostile TLS peers | Bounded parsers, DNS transaction/question matching, listener queues, fault containment; TLS/certificate claims remain blocked by the unfinished NSS/TLS work | No authenticated TLS/HTTPS guarantee from Phase 33; no off-path Internet-scale validation |
| **E — malicious package** | A crafted `.tapp`/manifest/payload, or an attempt to overwrite trusted files | Transactional install/rollback and the `/home`+`/tmp` write policy; installed apps receive no capabilities | No publisher signatures, trusted update keys, measured boot or rollback protection |

**Excluded from all guarantees:** an attacker with unrestricted physical access,
firmware or bootloader control, a compromised kernel, a malicious hypervisor, or
an attacker who can already read arbitrary kernel memory. Availability under
arbitrary global resource pressure is also not guaranteed; per-process and
tree limits are not a substitute for a global scheduler policy.

## Attack-surface matrix

| Surface | Entry | Current barrier | Residual risk |
| --- | --- | --- | --- |
| Ring 3 → kernel | `int 0x80` syscall gate, checked user pointers | User/supervisor separation, NX, CR0.WP, SMEP/SMAP, validated copies through HHDM | No seccomp-style syscall allowlist; the sandbox is a policy layer, not a syscall filter |
| User memory | ELF segments, `mmap`, `mprotect`, COW, file mappings | Per-process page tables, W^X, NX, guard pages, sandbox frame quota, TLB barriers on revocation | TIG-SEC-002 remains partially enforced for some live cross-CPU revocation paths |
| Process creation | `SPAWN`, `SPAWNV`, `SANDBOX_SPAWN`, `fork`/`execve` | Sandbox cannot spawn/exec; restricted children inherit policy; CAP checks; tree process budget | Four processes per restricted tree can still each consume the per-process frame quota |
| Filesystem | path lookup, open, create, rename, unlink | Normalisation, `/home`+`/tmp` write policy, sandbox root, descriptor passing for brokered access | No per-file users/permissions; no package signature trust |
| IPC | pipes, AF_UNIX, `SCM_RIGHTS`, shared memory, eventfd/epoll | Descriptor ownership/lifetime, sandbox socket namespace, shared-object namespace | No general handle-rights broker or syscall policy |
| GUI | window handles, shared surfaces, input, clipboard | Kernel-owned handles, ownership checks, shared-surface refcount/flip protocol, NX surfaces; restricted processes cannot read or replace the clipboard | Compositor/client SMP validation remains limited; CPU-0 pinning retained; no broker clipboard grant yet |
| Network | virtio-net, TCP/UDP, DNS, listeners, future TLS | Bounded packet parsing, DNS nonce/question checks, queue limits, fault containment; restricted processes cannot create AF_INET sockets and must use a broker-passed descriptor | No verified TLS/HTTPS path; NSS certificate DB/TLS is unfinished; no per-address broker allowlist |
| Executables/packages | ELF parser, interpreter, `.tapp` install | Loader validation, W^X, transactional installation | No stack canaries in the C toolchain, no package signatures |
| Boot | Limine, kernel image, initramfs | Kernel image section permissions, NX/W^X, 128 MiB product boot guard | No Secure Boot, signed kernel/initramfs, measured boot or rollback protection |

## Findings and changes

### TIG-SEC-047 — SMEP and SMAP were never enabled (HIGH, FIXED)

**Evidence.** Both the BSP setup in `process::init` and the AP setup in
`arch::cpu::init_ap_fpu` programmed CR4 with only OSFXSR/OSXMMEXCPT (and cleared
OSXSAVE/FSGSBASE). CPUID leaf 7 was not read at all. The machine therefore
allowed Ring 0 to execute user pages and to dereference user virtual addresses
without an explicit supervisor-access window, even on CPUs that support the
features.

**Fix.** `arch::cpu` now reads CPUID leaf 7, records SMEP (EBX bit 7) and SMAP
(EBX bit 20), and sets CR4 bits 20/21 only when the CPU reports them. The BSP
calls this before the first userspace image; every AP applies the same CR4
configuration in `init_ap_fpu`. `process::init` fails loudly if a detected
feature did not stick. The boot memory self-test records and asserts the live
CR4 state, and `/sys/cpuinfo` reports `SMEP=on|unsupported` and
`SMAP=on|unsupported` from the actual control register. All existing user-copy
paths already use HHDM aliases (`AddressSpace::copy`, loader patching, page
cache, shared surfaces), so the kernel does not need STAC/CLAC for its normal
copies.

**Verification.**
- `TIGEROS_QEMU_CPU=max cargo xtask firefox-foundation --tcg --mem 1024`:
  **25/25 PASS**, including `kernel-supervisor-protections` and
  `protections: ok (... SMEP=on SMAP=on CR4=0x300020)`.
- The same suite exercises path lookups, user buffer copies, `fork`, signals,
  shared memory, sandbox probes and GUI work with both bits active.
- `cargo xtask ctest --tcg --mem 1024` with the same CPU model: **67/67 PASS**
  (all C programs, malformed ELF probes, crash containment, COW and SMP memory
  checks).
- **Limitation:** no in-guest fault-injection test deliberately attempts a
  Ring 0 read/execute of a user page and recovers from the resulting #PF. The
  CR4/enablement and absence of regressions are guest-verified; the fault
  behaviour itself is architectural and remains **IMPLEMENTED BUT UNVERIFIED**
  as a negative control.

### TIG-SEC-048 — a restricted process could multiply its frame quota by forking (MEDIUM, FIXED)

**Evidence.** The sandbox policy gave every restricted leader a finite
`frame_limit`, but `fork_copy` copied the quota into each child. A content
process could therefore create many descendants and give each one a fresh
allowance, which is the fork-amplification gap documented after Phase 27.

**Fix.** Each restricted policy now owns a shared `TreeBudget` (four live
processes by default). `SANDBOX_SPAWN` reserves the leader slot; `fork` reserves
a child slot before allocating its address space and descriptor table. A
`TreeSlot` guard releases the reservation on every early failure path; the
leader's committed slot is released exactly once when its group ends, before
housekeeping reaps the address space. `/sys/sandbox` exposes the live/limit
counts as an additional column. This is a **process-tree fan-out budget**, not
a shared byte quota: descendants still have individual `frame_limit` values, so
the worst case is four times the per-process committed-frame allowance, not an
unbounded number of allowances.

**Verification.**
- The hostile `ff-sandbox` suite now creates three live children, attempts a
  fourth fork, and requires `EAGAIN`; it also releases children through pipes
  and reaps them. `TIGEROS_QEMU_CPU=max cargo xtask firefox-foundation --tcg
  --mem 1024` passes **25/25**, with the probe reporting **30 checks** and all
  denials intact.
- The existing frame-quota, thread-limit, AF_UNIX namespace, shared-memory
  namespace, `SPAWN`/`SPAWNV` and path-escape probes still pass.
- **Limitation:** a shared byte budget across the whole tree is not yet
  implemented. A four-process tree can still commit up to four independent
  frame quotas.

### TIG-SEC-049 — restricted processes could create raw network sockets (HIGH, FIXED)

**Evidence.** The `SOCKET` system call (73) dispatched every non-`AF_UNIX`
domain to `net::socket` without consulting the caller's sandbox policy. A
restricted content process could therefore call
`socket(AF_INET, SOCK_STREAM, 0)` and obtain a raw IPv4 endpoint, then bind,
listen, connect, send and receive without a broker or an inherited descriptor.
That is an ambient exfiltration, C2 and network-scanning capability for
compromised web content. The new hostile test failed on the old kernel with
`inet-socket result=6 errno=0`: descriptor 6 was successfully created, and the
foundation gate reported three failures.

**Fix.** `Policy` now has an explicit `may_use_network` right, default `false`
for every restricted process. `SOCKET` checks that right before allocating any
kernel socket state and rejects non-`AF_UNIX` families with `EACCES`. `AF_UNIX`
remains available for local IPC. A broker can still hand over a deliberately
authorised socket with `SCM_RIGHTS`; that descriptor remains an explicit
capability rather than a name-based ambient grant. Trusted processes are
unaffected.

**Verification.** The pre-fix failure log is preserved as
`/tmp/ffoundation-prefix-net.log` (and the failed run's evidence directory).
After the fix, `TIGEROS_QEMU_CPU=max cargo xtask firefox-foundation --tcg
--mem 1024` passes **25/25**, and the hostile probe reports
`ff-sandbox: probe checks=30 denials=all` on the combined final probe, including
the `inet-socket` and clipboard denials. The same run still passes
`unix-inside-ipc`, the broker-handle checks and the four-process fork limit.

**Residual limitation.** An inherited or passed socket descriptor retains the
network authority its sender granted; the kernel does not yet provide
per-descriptor address/port rights or a per-sandbox network allowlist. Brokers
must validate the descriptors they pass.

### TIG-SEC-050 — restricted processes could read and replace the system clipboard (HIGH, FIXED)

**Evidence.** GUI syscalls 21 (`CLIP_SET`) and 22 (`CLIP_GET`) had no sandbox
check. A restricted content process could therefore read whatever another
application had copied — passwords, tokens, private text — and replace the
user's clipboard. The new hostile probe failed on the old kernel with
`clipboard-set result=0` and `clipboard-get result=12`; the 12 bytes were the
probe's own prior write, proving both directions were reachable.

**Fix.** `Policy` now has a default-false `may_use_clipboard` right. The GUI
dispatch rejects calls 21 and 22 for a restricted process with `EACCES` before
entering the GUI server. Trusted applications are unchanged. The right exists
so a future broker can grant a deliberate, user-authorized copy or paste path
instead of exposing the global clipboard to content.

**Verification.** The pre-fix failure is preserved at
`/tmp/ffoundation-prefix-clip.log` and in the failed evidence directory. After
the fix, `TIGEROS_QEMU_CPU=max cargo xtask firefox-foundation --tcg --mem 1024`
passes **25/25**; the sandbox probe reports `probe checks=30 denials=all`,
including both clipboard denials. The broker-handle, AF_UNIX, fork-limit and
network-denial probes still pass.

**Residual limitation.** There is no broker clipboard IPC yet, so a restricted
content process cannot currently implement user-initiated copy/paste. That is a
functional gap, not an authority grant; adding the broker path must carry an
explicit user gesture and must not re-expose the global clipboard.

## Existing protections confirmed

These predate Phase 33 and were not reimplemented:

- **User/supervisor separation** with separate CR3s; the kernel half is copied
  from the kernel root and is not user-accessible.
- **NX/NXE**, **CR0.WP**, W^X for user mappings and kernel image sections,
  read-only rodata, non-executable data, and unmapped kernel stack guards.
- **Validated user copies** through HHDM aliases; null, supervisor,
  noncanonical, overflow, read-only-output and unmapped-pointer probes.
- **Page-fault containment**: null/NX/write/guard/invalid-pointer faults kill
  the offending process while the kernel and other processes survive.
- **Sandbox policy**: private root, read-only `/sys` allowlist, no spawn/exec,
  self-only signals, frame/thread quotas, path normalisation, AF_UNIX and
  shared-memory namespace checks, explicit brokered descriptors, and no
  ambient AF_INET socket creation.
- **Capability checks** for kill/power/launch/settings; installed applications
  receive no capabilities.
- **DNS transaction/question validation**, bounded packet parsing and socket
  address-capacity checks.
- **ELF loader validation** and malformed-image rejection; transactional
  package install/rollback.

## Missing or partial protections

| Property | Status | Evidence / reason |
| --- | --- | --- |
| SMEP | ENFORCED AND GUEST-TESTED (configuration) | CPUID-gated CR4.20; `protections` self-test and `/sys/cpuinfo`; no deliberate SMEP #PF negative control |
| SMAP | ENFORCED AND GUEST-TESTED (configuration) | CPUID-gated CR4.21; all 67 C tests and 25 foundation checks pass on `-cpu max`; no STAC/CLAC path yet because copies use HHDM |
| Process-tree fan-out limit | ENFORCED AND GUEST-TESTED | Four-process `TreeBudget`; `ff-sandbox` `tree-fork-limit` |
| Restricted-process raw network sockets | ENFORCED AND GUEST-TESTED | AF_INET creation returns `EACCES`; AF_UNIX IPC remains available; inherited broker descriptors retain their explicit authority |
| Restricted-process clipboard access | ENFORCED AND GUEST-TESTED | `CLIP_SET`/`CLIP_GET` return `EACCES` for restricted processes; trusted applications are unchanged; no broker clipboard grant exists yet |
| Tree-wide byte quota | MISSING | Per-process `frame_limit` only; four descendants can each spend it |
| ASLR | MISSING | PIE image-base bias only; stack, heap, mmap, TLS and interpreter are fixed (`SEC-002` in the compatibility matrix) |
| Kernel ASLR | MISSING | Kernel linked and loaded at a fixed virtual base; no secure early randomization |
| Stack canaries | MISSING | `xtask/src/cbuild.rs` explicitly passes `-fno-stack-protector`; no `__stack_chk_fail`/guard |
| RELRO | MISSING | C links explicitly use `-z norelro`; no runtime RELRO property is claimed |
| Package signatures / trusted update keys | MISSING | `.tapp` installation is transactional but unsigned |
| Secure Boot / measured boot / signed initramfs | MISSING | Limine chain is unmeasured and unsigned by TigerOS |
| Per-process syscall allowlist | MISSING | Sandbox restricts authority, not the syscall table; no seccomp equivalent |
| TIG-SEC-002 cross-CPU revocation | PARTIALLY ENFORCED | Timer-driven and some direct paths have barriers; not all COW/file-backed/concurrent-exit cases are covered |
| Verified TLS/HTTPS | BLOCKED | Phase 32 NSS certificate DB/TLS work is unfinished; no Phase 33 claim is made |

## Verification record

Commands are run on the exact working tree that contains the changes above,
serially where QEMU is involved.

| Command | Result |
| --- | --- |
| `cargo xtask test` | PASS: host crate and doc tests |
| `cargo xtask ctest --tcg --mem 1024` (default CPU) | PASS: 67 checks, 0 failures, two boots |
| `TIGEROS_QEMU_CPU=max cargo xtask ctest --tcg --mem 1024` | PASS: 67 checks, 0 failures, two boots |
| `TIGEROS_QEMU_CPU=max cargo xtask firefox-foundation --tcg --mem 1024` | PASS: 25 checks, 0 failures; SMEP/SMAP on; sandbox 30 probes |
| `cargo xtask security --tcg --mem 1024` | PASS: host tests, ctest 67/67, and 6/6 hardware/SMP/IOAPIC variants, including `q35-smp2-user` and `q35-smp4-user`; no kernel fault |
| `cargo xtask smoke02 --tcg --mem 1024` | PASS: 150/150 |
| `cargo xtask apps --tcg --mem 512` | PASS: 53/53, including install/reboot persistence |
| `cargo xtask bootlimit --tcg` | PASS: 7/7; 128 MiB product boot with 2 605 KiB initramfs |
| `cargo xtask smoke --tcg --mem 512` | 71 checks, 1 failed: the smoke harness's PID parser expects a colon after `started PID <n>`, while the Terminal logs `started PID <n> via ...`. No kernel exception or panic; this is a pre-existing harness parsing mismatch, not a security regression |
| `cargo xtask interactions --tcg --mem 512` | PASS: 114/114 |
| `cargo xtask ux --tcg --mem 512` | PASS: 135/135 |
| `cargo xtask gui-fault --tcg --mem 512` | PASS: 47/47 |
| `cargo xtask firefox-runtime --tcg --mem 1024` | **FAIL: 137/144**. Five SQLite transaction checks and two summary checks fail. The guest reports `SMEP=unsupported SMAP=unsupported`; the failing path is the pre-existing dirty `userland/libc/src/sys.c` SQLite inode work (`fill_stat` gives `fstat` a NULL path, so `st_ino=0` while `stat(path)` hashes the path). It is not a Phase 33 file and was not changed. |
| Not run | `typography`, `notes-text`, `audiotest`, `disk-fault`; the phase did not modify their code paths |

## Remaining critical risks

1. **No ASLR** for user stacks, heaps, mmap regions or PIE libraries beyond the
   image base, and no KASLR. Address-dependent exploits are easier than they
   should be.
2. **No stack canaries or RELRO** in the C toolchain. A stack overflow in a C
   application is not detected by a compiler-inserted guard.
3. **Tree budget is process-count only.** Four descendants can still multiply
   the per-process frame allowance; a shared tree byte counter is the next
   containment step.
4. **SMEP/SMAP have no fault-injection negative control.** The bits are
   CPUID-gated and guest-verified, but the project has not yet demonstrated a
   deliberate kernel user-page access faulting and recovering.
5. **TIG-SEC-002 remains open** for COW replacement, file-backed invalidation,
   shared-memory detachment and concurrent process exit on multiple CPUs.
   Ordinary applications remain pinned to CPU 0.
6. **No package authenticity or boot integrity.** An attacker who can modify
   the disk image can replace userspace and the initramfs.
7. **No verified TLS.** Do not describe TigerOS HTTPS as secure based on this
   phase.

## Highest-priority next security milestone

Implement a **shared per-tree committed-frame budget** (including COW ownership)
and a **compiler/runtime hardening pass** (`-fstack-protector-strong`, a
per-process random `__stack_chk_guard`, `__stack_chk_fail`, and RELRO where the
loader supports it). Then add a controlled SMEP/SMAP fault-injection self-test
and extend TIG-SEC-002 to the COW/file-backed/concurrent-exit cases before
claiming a complete multi-CPU revocation guarantee.
