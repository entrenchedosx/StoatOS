# StoatOS 1.2 full-codebase audit

Status: **partial, verified repair checkpoint.** This is not a claim that the
operating system is bug-free or that the whole tree was reviewed. Coverage is
recorded below, file by file and subsystem by subsystem.

* Starting commit: `9376a0a` — *Implement page cache, shared file mappings, fork and AF_UNIX (1.1)*
* Branch: `main` (no branches, worktrees or history rewrites were created)
* Working tree preserved: `horizon-source/` untracked, pre-existing `.gitignore` and
  `kernel/src/desktop/shortcuts.rs` modifications left untouched and uncommitted.

## 1. Inventory

Generated output (`build/`, `target/`), Git internals and `horizon-source/` are excluded
from source auditing. There are no in-tree `.c`, `.cc`, `.h`, `.S` sources: the C
and C++ runtime is fetched and built by `xtask` from the pinned port manifests in
`ports/`, and all assembly is inline `asm!`.

| Tree | Rust files | Rust LOC | Notes |
| --- | --- | --- | --- |
| `kernel/` | 85 | 30,783 | kernel binary, desktop, drivers, VM, processes |
| `crates/` | 73 | 18,285 | portable crates (gfx, vfs, fd, elf, input, ui, rt, game…) |
| `userspace/` | 41 | 2,934 | Ring 3 programs and isolation probes |
| `examples/` | 10 | 14,509 | external/native app examples |
| `xtask/` | 19 | 7,846 | build, image, QEMU and scenario automation |
| `tools/` | 4 | 155 | host exporters |
| **Total** | **232** | **74,512** | |

Coverage in this pass: **9 files read in full, 15 read in substantial part
(≈10% of files, weighted toward the highest-risk kernel paths).** The matrix
below states exactly which. No file is counted as reviewed if only its name was
seen.

## 2. Audit matrix

| Subsystem | Files reviewed | Findings | Fixed | Tested | Remaining |
| --- | --- | --- | --- | --- | --- |
| AF_UNIX sockets | `kernel/src/process/local.rs` (full), `process/sockets.rs` (full) | 4 | 4 | boot self-test + `smoke` (2 boots) | no `poll()`-timeout or multi-process socket probe |
| Page cache | `kernel/src/memory/page_cache.rs` (full), `kernel/src/fs.rs` (cache paths) | 0 confirmed (1 suspected) | 0 | `smoke` boot | truncate/mmap race unproven |
| Physical frames | `kernel/src/memory/frames.rs` (full) | 0 | 0 | boot self-test (`frames: ok`) | no NUMA/hotplug (not supported) |
| Shared surfaces | `kernel/src/memory/shared.rs` (full) | 0 | 0 | `smoke`, GUI paths | no dedicated stress in this pass |
| Shared memory | `kernel/src/memory/shm.rs` (full) | 1 | 1 | build + boot | no OOM fault injection for `shm` |
| Paging / W^X | `kernel/src/memory/paging.rs` (full) | 0 | 0 | boot self-test (`paging`, `protections`) | — |
| User address space | `kernel/src/memory/user.rs` (map/fork/unmap/drop regions) | 0 confirmed (1 suspected) | 0 | `smoke` fork/fault checks | COW stress under pressure not run |
| Descriptors / pipes | `crates/stoat-fd/src/lib.rs` (full) | 0 | 0 | host unit tests | — |
| POSIX file syscalls | `kernel/src/process/posix.rs` (open/read/write/lseek/fstat/readdir/spawnv/pipe/fcntl) | 1 suspected | 0 | `smoke` | `mmap`/`msync`/`fork`/`wait` ends not fully read |
| Process lifecycle | `kernel/src/process.rs` (scheduler teardown, socket reaping, spawn) | 0 | 0 | `smoke` lifecycle checks | fork-failure cleanup not fully traced |
| Networking (IPv4/TCP/UDP/DNS) | `kernel/src/net/mod.rs` (socket ids, wrappers) | 1 suspected (id space) | 0 | `smoke` | packet parsing, retransmit, timeout paths not read |
| Window manager | `kernel/src/wm/mod.rs` (close, grab, drag, resize, paint) | 0 confirmed (1 suspected) | 0 | `smoke` desktop phase | close-during-drag not reproduced |
| Drag payload | `kernel/src/drag.rs` (full) | 0 | 0 | `smoke` | — |
| VFS paths | `crates/stoat-vfs/src/path.rs` | 0 | 0 | host unit tests | — |
| CoW filesystem | `crates/stoat-vfs/src/cowfs.rs` (metadata decode, write path) | 0 | 0 | host unit tests | commit/rollback ordering not fully read |
| virtio-blk | `kernel/src/drivers/virtio_blk.rs` (request/timeout/reset regions) | 0 | 0 | `smoke` boot | DMA/ring audit incomplete |
| C runtime wrappers | `crates/stoat-rt/src/lib.rs` (syscall surface) | 0 | 0 | `xtask users` build | errno/partial-I/O semantics not exhaustively checked |
| Boot | `kernel/src/main.rs`, `kernel/Cargo.toml` | 1 (dead kernel tests) | 0 | `smoke` | — |
| Drivers / arch / boot / desktop / apps / ui | **not reviewed this pass** | — | — | `smoke` exercises them end to end | see §6 |
| Portable crates (gfx, input, ui, elf, game, util) | **not reviewed this pass** | — | — | host unit tests | see §6 |

## 3. Confirmed and fixed

### TOS-1201 — AF_UNIX endpoint table never recycled (High)

* Files: `kernel/src/process/local.rs`
* Root cause: `socket`, `pair` and `connect` used `table.len()` as the slot index
  and `close()` only set `active = false`. The table could therefore never grow
  past `MAX_ENDPOINTS = 64`, after which every `socket(AF_UNIX)`, `socketpair`
  and local `connect` failed with `ENFILE` for the rest of the boot. Closed
  endpoints also kept their receive buffer (up to 64 KiB each).
* Reproduction: 65 sequential `socket(AF_UNIX, SOCK_STREAM, 0)` + `close` cycles;
  the 65th returns `ENFILE`. Cycles 1–64 succeed.
* Fix: ids are now `LOCAL_FLAG | generation << 6 | slot`. `allocate()` reuses an
  inactive slot with a new generation and drops the old buffers; `lookup()`
  rejects an id whose generation does not match, so a descriptor duplicated
  before close cannot alias the socket that reuses the slot.
* Regression test: `process::local::selftest()`, called from `kernel_main`
  before Both boots of `cargo xtask smoke` log
  `selftest: unix sockets: ok (slot reuse, stale ids, EOF, poll, listener teardown)`.
* Commit: `a91566e`

### TOS-1202 — `accept()` leaked the descriptor when the address copy faulted (Medium)

* Files: `kernel/src/process/sockets.rs`
* Root cause: `let fd = open_socket(...)?; write_unix_address(...)?;` — the second
  `?` returned `EFAULT` while the descriptor stayed installed in the process
  table, unreachable by userspace. Repeating the call exhausts `MAX_FDS`.
* Fix: on a failed address copy, close the descriptor and drain the closed-socket
  queue (`close_fd` + `release_sockets`) for both the local and network paths.
* Test: inspected and built; **not** reproducer-tested in QEMU (needs a dedicated
  unmapped-`sockaddr` userspace probe).
* Commit: `a91566e`

### TOS-1203 — a second local `connect()` orphaned the first server endpoint (Medium)

* Files: `kernel/src/process/local.rs`
* Root cause: `connect()` did not check whether the client was already connected.
  Each call allocated a new server end and overwrote the client's `peer`; the
  previous server end stayed active with no path to `accept` or `close`, leaking
  a slot and its buffer permanently.
* Fix: return `EISCONN` when the client already has a peer.
* Regression test: asserted in the boot self-test.
* Commit: `a91566e`

### TOS-1204 — listen sockets reported the wrong poll state (Medium)

* Files: `kernel/src/process/local.rs`
* Root cause: `ready()` treated `peer == None` as hangup and EOF for every
  endpoint, including listeners, and never examined `pending`. `poll()` on a
  listener therefore returned `POLLIN|POLLHUP|POLLERR` with no connection queued
  and could not reliably report a queued one.
* Fix: a listener reports `POLLIN` exactly while `pending` is non-empty, and no
  `POLLHUP`/`POLLERR`.
* Regression test: exact values asserted in the boot self-test.
* Commit: `a91566e`

### TOS-1205 — shared-memory size requests could abort the kernel (Medium)

* Files: `kernel/src/memory/shm.rs`
* Root cause: `vec![None; page_count(size)]` in `create`/`create_anonymous` and
  `Vec::resize` in `truncate` use the infallible allocator path. A userspace
  request for up to 32 MiB of metadata under memory pressure reached the
  allocation-error handler (kernel abort) instead of returning `ENOMEM`.
* Fix: `page_table()` uses `try_reserve_exact`, and growth in `truncate` uses
  `try_reserve` before `resize`; both return `-ENOMEM`.
* Test: built and booted; **no** OOM fault-injection probe targets `shm`, so this
  is verified by construction and normal-operation testing, not by inducing the
  failure.
* Commit: `4a5cb0a`

## 4. Confirmed and open

None at the end of this pass. Every defect confirmed by inspection or by the new
boot self-test was fixed.

## 5. Suspected / needs reproduction

* **S1 — page-cache truncate race.** `open(O_TRUNC)` checks
  `page_cache::mapped()` in the syscall path, then truncates inside the deferred
  filesystem worker. An `mmap` of the same path between the check and the job
  makes `page_cache::truncate()` refuse (its `false` return is ignored) while the
  VFS file is already truncated, so cached reads can return stale bytes beyond
  the new EOF. Needs a concurrent reproducer.
* **S2 — network/local id-space overlap.** Network ids are
  `(generation << 8) | index` with a 24-bit generation. After 2^23 creations on
  one slot the generation sets bit 31, which `local::is_local()` would read as an
  AF_UNIX id. Theoretically reachable, practically far outside a boot.
* **S3 — intermittent window-close-during-drag.** `wm::close()` already cancels
  an external drag and clears a grab owned by the closed window
  (`kernel/src/wm/mod.rs:309`), and the scenario at
  `xtask/src/scenario03.rs:519` exercises Alt+F4 during a title drag. This pass
  ran `smoke` but not `cargo xtask interactions`/`ux`, so the intermittent
  failure was **not** reproduced and no defect was confirmed.
* **S4 — kernel `#[cfg(test)]` modules never run.** `kernel/Cargo.toml` sets
  `test = false` for the binary, so the `#[cfg(test)] mod tests` blocks in
  `kernel/src/apps/about.rs`, `notes.rs`, `desktop/settings.rs`, `net/dns.rs`,
  `ui/glass.rs` and `ui/menu.rs` are not compiled or executed by `cargo xtask
  test`. They give a false coverage signal. Regression checks that must actually
  run belong in boot self-tests, as `local::selftest()` now does.

## 6. Not reviewed (remaining risk)

No implementation was inspected in these areas during this pass; they are
exercised only end to end by `smoke`:

* `kernel/src/arch/**` (GDT, IDT, PIC, PIT, RTC, APIC, serial, entry stubs, stacks)
* `kernel/src/boot/**` (Limine protocol, boot-info validation)
* `kernel/src/drivers/{ps2,framebuffer,virtio_net,vmmouse}.rs` and the remainder of
  `virtio_blk.rs`
* `kernel/src/desktop/**`, `kernel/src/ui/**`, `kernel/src/apps/**` except
  `apps/mod.rs` and `apps/remote.rs` close paths
* `kernel/src/net/{dns,tcp,udp,icmp}` packet parsing, retransmission and timers
* `kernel/src/process/{ksched,signal}.rs`, and `process.rs` beyond the regions read
* `crates/stoat-gfx`, `stoat-input`, `stoat-ui`, `stoat-elf`, `stoat-game`,
  `stoat-util`, `stoat-client-apps`
* `crates/stoat-vfs` beyond `path.rs` and the `cowfs.rs` decode/write region
* `userspace/**`, `examples/**`, `xtask/**` beyond the drag/close scenario
* The C/C++ runtime (sources are fetched by `xtask cbuild`; not in the tree)

## 7. Verification actually run

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy -p stoat-kernel --target x86_64-unknown-none -- -D warnings` | pass |
| `cargo xtask test` (host unit tests, all portable crates + tooling) | pass |
| `cargo xtask build` (dev, `overflow-checks = true`) | pass |
| `cargo xtask build --release` | pass |
| `cargo xtask users` (all Ring 3 binaries) | pass |
| `cargo xtask smoke` (two QEMU boots, 94 checks) | pass, 94/94 |
| Boot self-test: AF_UNIX slot reuse, stale ids, EOF, poll, listener teardown | pass, present in both boots' serial logs |
| `cargo xtask gui-fault` (window attach/destroy fault injection, 47 checks) | pass, 47/47 |
| `cargo xtask interactions`, `ux`, `smoke02` | not run in this pass |
| 128 MiB configuration, OOM/disk/page-fault injection, network suite, C/C++ runtime tests | not run in this pass |

`cargo clippy --workspace --all-targets` is not a supported check here: the
Ring 3 binaries are freestanding `no_std` programs with their own panic handler
and allocator, so host `--all-targets` cannot link them. `cargo xtask users` is
the supported userspace build and it passes.

## 8. Limitations

* One CPU, QEMU only. No physical-hardware, SMP, or crash-consistency claim.
* No fuzzing was run; no unbounded workloads were started. Validation artifacts
  were pruned by the existing retention policy (bounded to ~4 GiB) and no
  `horizon-source/` file was read or modified.
* A clean Clippy run is not evidence of kernel memory safety.
* The repairs above are verified only to the depth stated per bug; TOS-1202 and
  TOS-1205 still lack a dedicated failure-injection reproducer.


# Pass 2 (ABI 1.11 hardening)

Starting commit `34947d0`; fix commits `74a01b0`, `9a5cff2`, `17ba6de`. Not a claim
of full coverage: 26 of 333 inventoried files (225 Rust, 108 C/C++ sources and
headers) were reviewed in whole or in part; 307 are NOT REVIEWED (9 fully, 3
substantially, 14 partially).

## Confirmed and fixed

| ID | Severity | Defect | Test |
| --- | --- | --- | --- |
| S-rax | High | `sigreturn` returned 0 and the epilogue stored it in `rax`, zeroing the interrupted `rax` | `sigtest` canary (fails on old kernel) |
| SIGPIPE | Medium | a syscall that terminated its own task returned to ring 3 and the process ran on | `fdtest` |
| E1 | Medium | epoll registration keyed by fd number: stale interest on fd reuse | `iowait` |
| F4 | High | received SCM_RIGHTS descriptors leaked the queue reference | `fdpass` (fails on old kernel) |
| F2 | Medium | plain read left rights queued: bogus EOF, leak | `fdpass` (fails on old kernel) |
| F3 | Medium | failed recvmsg left descriptors installed | `fdpass` |
| F1 | Medium | descriptor cycles through socket queues never freed | `fdpass` |
| N2 | Medium | MSG_NOSIGNAL / MSG_DONTWAIT ignored | `fdtest` (fails on old kernel) |
| S2 | Low | net socket generation reaches bit 31 (AF_UNIX flag) | host test in `stoat-protocol` |
| S1 | Medium | truncate/remove/rename check-then-act race with mmap | `cachetest` stress (probabilistic) |
| E2 | Medium | eventfd read did not wake a blocked writer | `iowait` (fails on old kernel) |

Also: exec reads the descriptor table before its commit point. 11 confirmed, 11
fixed, 0 known remaining confirmed defects (unreviewed code may hide more).

## Suspects resolved
S1, S2 confirmed and fixed. S3 (close during drag): not reproduced; `interactions`
passed 113/113 three times; no defect confirmed. S4: 25 kernel tests already ran
through `#[path]` inclusion in host crates; the 4 DNS tests did not and now do.

## Known divergences and limits
exec clears pending signals (POSIX preserves them); edge-triggered epoll can miss a
consume-and-refill between two scans; SIGPIPE on pipe-reader close, ENOTCONN vs
EPIPE matrix, process exit while in epoll_wait and epoll create/destroy under memory
pressure have no dedicated new tests.

# Pass 3 (security and hostile-input sweep)

Starting commit `07d69a4`; this pass targeted kernel memory-safety,
check-then-act races, parser arithmetic on untrusted browser input, and sandbox
information exposure. It is still a partial review, not a claim that the tree is
free of defects.

## Confirmed and fixed

| ID | Severity | Defect | Fix and evidence |
| --- | --- | --- | --- |
| P3-1 | High | Repeated `fork` COW reference accounting was wrong: every child incremented leaves that were already COW, while the parent did not increment its own copy. Repeated forks leaked frames and could free a frame still referenced by another address space. | `mark_cow_tree`/`mark_cow_level` now distinguish the parent mapping from the cloned child; only the child takes an extra reference for each cloned leaf. `forktest` adds 24 repeated forks and checks the free-frame delta; `ff-stress` also passes. |
| P3-2 | Medium | `open(O_TRUNC)` checked `page_cache::mapped()` in the syscall path and truncated later in the filesystem worker. An `mmap` between the check and the job left stale cached data past the new EOF. | The filesystem operation now claims the cache path with `begin_exclusive` before truncating, so mapping and truncation cannot interleave. `cachetest` adds an `O_TRUNC`-while-mapped rejection check. |
| P3-3 | High | `SCM_RIGHTS` parsing accepted a hostile `cmsg_len` near `SIZE_MAX`; the wrapped end passed the bounds check and the kernel panicked in a slice. | `parse_rights` uses checked addition and rejects lengths below the header size or past the buffer. `fdpass` sends `cmsg_len = (size_t)-1` and requires `EINVAL`. |
| P3-4 | Medium | `shm_open(O_WRONLY)` opened the object `O_RDWR`, silently granting read access and allowing read-only checks to be bypassed. | `shm_open_call` preserves the requested access mode. `shmtest` verifies that a write-only object refuses reads and `mmap(PROT_READ)`. |
| P3-5 | High | The browser's chunked-response decoder computed `at + size + 2` and `out.len() + size` with attacker-controlled `usize` values. A large chunk size could wrap, pass the bounds test, and panic the kernel. | Both additions are checked, the body end is validated, and output capacity uses `try_reserve`; a host regression feeds `ffffffffffffffff` as a chunk size. |
| P3-6 | Medium | CSS selector parsing decremented its bracket depth on a stray `]`, and declaration parsing did the same on a stray `)`. Specificity accumulation could also overflow `u32` on a selector with tens of thousands of IDs. Hostile stylesheet text could panic the kernel through integer underflow or overflow. | Selector depth rejects an unmatched close; declaration depth uses `saturating_sub`; specificity uses saturating adds. A host regression parses both malformed forms and a 70,000-ID selector. |
| P3-7 | Medium | CSS lengths accepted `NaN`/infinity and values large enough that layout arithmetic could overflow `i32`; text measurement summed advances in `u32` and could panic on a multi-megabyte run. | Lengths are finite and bounded, layout rounds are clamped, and font width/`fit` use saturating arithmetic. Host tests cover non-finite CSS lengths and an overflowing text run. |
| P3-8 | High | Page-controlled URLs could contain CR/LF in the host or path, which were emitted verbatim into the HTTP request line and headers (request/header injection). | URL parsing and relative resolution reject control characters in hosts and request targets; a host regression attempts CR/LF injection through a link and the address bar. |
| P3-9 | Medium | A restricted process could read the full host process table (`PS`) and every graphical application's `GUI_TEXT` status, exposing unrelated process names, memory use and status text. | `PS` and `PROCESS_MESSAGES` now return only the caller's own process/status when a sandbox policy is active. `ff-sandbox` adds `process-info-isolated`, and the guest suite remains green. |

## Test reliability repairs

* `ff-ipc` counted processes while its deliberate crash child was free to exit.
  The child now waits for one byte from the parent; the parent counts the table
  and then releases it, making the three-process assertion deterministic.
* `ff-sandbox` created short-lived threads and expected the kernel's live-thread
  quota to trip. The threads now hold until all creation attempts finish, so the
  limit is reached deterministically before they exit.

## Verification actually run

| Check | Result |
| --- | --- |
| `cargo xtask cbuild` | pass |
| `cargo xtask lint` (formatting, host crates, kernel, legacy desktop, userspace) | pass |
| `cargo xtask test` (host unit tests, including new browser/font regressions) | pass |
| `cargo xtask ctest` (two QEMU boots) | pass, 63 checks, 0 failures |
| `cargo xtask firefox-foundation` | pass, 24 checks, 0 failures |
| `cargo xtask firefox-runtime` | pass, 129 checks, 0 failures |
| `cargo xtask firefox-target` | pass, 13/13 (run before this pass; unchanged target metadata) |

## Remaining security limitations (not fixed here)

* Named `AF_UNIX` and named shared-memory objects remain global namespaces; a
  restricted process that learns a name can open it without a per-handle grant.
* `/sys/sandbox` is a global system-information file and still reports every
  live process's class, root and memory use; it is not filtered by caller.
* There is no syscall filter beyond the sandbox's fixed policy, no per-process
  CPU-time limit, and no native Rust `std` PAL for Gecko.
* No fuzzing or SMP run was performed. The 128 MiB base-boot configuration was
  not rerun in this pass; the QEMU suites above used their existing 512 MiB and
  1024 MiB guest configurations.

# Pass 4 (stack, allocation and request-injection sweep)

Starting commit `f406c8e`. The in-kernel Stoat Browser fetches HTTP itself, so
its HTML/CSS/HTTP parsers are remote attack surface. This pass targeted
unbounded recursion, allocation amplification, response-header injection and
allocation failure on corrupt disk images. It remains a partial review, not a
proof of zero vulnerabilities.

## Confirmed and fixed

| ID | Severity | Defect | Fix and evidence |
| --- | --- | --- | --- |
| P4-1 | High | Nested `@media` at-rules recursed once per nesting level. A hostile stylesheet with thousands of nested blocks exhausted the kernel stack. | `parse_into` takes a depth and stops below `MAX_MEDIA_DEPTH` (8). The regression parses 20,000 nested `@media` blocks. |
| P4-2 | High | Descendant selectors were matched by a recursive function whose depth equalled the selector's compound count. A selector containing thousands of `div ` parts exhausted the stack when matched. | Selectors are capped at 64 compounds (`MAX_SELECTOR_PARTS`) and compounds at 64 parts; matching recursion is therefore bounded. A 20,000-part selector regression parses and lays out without overflow. |
| P4-3 | High | `grid-template-columns: repeat(1, repeat(1, ...))` recursed once per nesting level in `parse_tracks`; a hostile declaration could exhaust the kernel stack. | `parse_tracks` takes a nesting counter and stops below `MAX_TRACK_DEPTH` (8). The 20,000-level regression is bounded. |
| P4-4 | Medium | An 8 MiB stylesheet could expand into millions of declaration strings, selectors and compound parts, exhausting the kernel heap with a single page. | Bounded to 8,192 declarations per sheet, 256 per rule, 1,024 pieces, 256 selectors per rule and 64 parts per compound; `parse_color` rejects over-long hex/RGB input before collecting. Flood regressions cover 20,000 declarations and selectors. |
| P4-5 | High | A response header value containing a bare CR/LF survived `parse_head` (which splits only on CRLF), was stored verbatim in the cookie jar, and was emitted inside a later `Cookie:` request header. A malicious server could inject request headers on subsequent same-host requests. | Header names must be graphic text; header values reject C0 controls except tab; cookie names/values reject controls and separators; `load` validates persisted cookies. Header blocks are capped at 64 KiB and 256 headers, and close-delimited bodies at `MAX_RESPONSE`. Regressions parse a bare-CR `Set-Cookie` and verify it is dropped. |
| P4-6 | Medium | Matching every selector for a 60,000-node page with thousands of rules could run hundreds of millions of comparisons inside the kernel. | `compute_styles` has a 50-million-step match budget; past it, later rules are skipped and the rest of the page still receives base styles. |
| P4-7 | Low | `CowFs::read_file` allocated a corrupt metadata size with an infallible `vec!`; a crafted disk image could abort the kernel on allocation failure. | The size is converted with `usize::try_from` and reserved with `try_reserve_exact`; failure returns `VfsError::NoSpace`. |
| P4-8 | Medium | A remote HTTP page could navigate to `file:///...` through a link, redirect, form action or `<link rel=stylesheet>`, displaying or loading arbitrary local files. | `Browser::may_open` rejects page-initiated `http(s)` to `file` transitions while local pages and the address bar retain `file:` access. A unit test covers both directions. |

## Test improvements

* The browser parser tests already ran through the host `stoat-client-apps`
  target (the kernel binary itself has `test = false`). This pass adds three
  hostile-input tests there: 2,000 mutated/random HTML+CSS+layout pages, 20,000
  nested elements, and 2,000 random URL/HTTP messages plus injected CR/LF.
  `cargo test -p stoat-client-apps apps::browser` runs 37 tests.
* New CSS regressions cover 20,000-level `@media`/`repeat()` nesting, a
  20,000-part selector, declaration and selector floods, and over-long colours.
* HTTP regressions cover bare-CR cookies, header-count/size limits and the
  existing oversized chunk length.
* A temporary host harness (`build/hostfuzz`, Git-ignored) ran 62,000 rounds of
  mutated HTML/CSS/layout, URL/HTTP, DNS, ELF, tar, package, icon, CowFS and
  snapshot input with overflow checks on; no panic.

## Verification actually run

| Check | Result |
| --- | --- |
| `cargo xtask cbuild` | pass |
| `cargo xtask lint` (formatting, host, kernel, legacy desktop, userspace) | pass |
| `cargo xtask test` (all default members) | pass |
| `cargo test -p stoat-client-apps apps::browser` | pass, 37 tests |
| `cargo xtask ctest` (two QEMU boots) | pass, 63 checks, 0 failures |
| Host fuzz harness | 62,000 rounds, no panic |

## Remaining limitations

* Absolute zero vulnerabilities cannot be demonstrated by review and fuzzing;
  this pass found and fixed specific reachable defects, not all possible ones.
* At the time of this audit the browser ran in the kernel's address space and
  had no JavaScript engine; it is now a Ring 3 program with an on-disk
  SpiderMonkey helper. Parser work is bounded but a sufficiently large accepted
  page can still cost noticeable CPU and memory.
* No SMP, KPTI/Meltdown-class isolation, syscall filtering or native Rust `std`
  PAL work was done. Network-stack and TLS internals were not fuzzed here.
* The 128 MiB base-boot configuration was not rerun; CTest used 512 MiB.
* `StoatWeb/` retains its pre-existing uncommitted changes and was not touched.

## Per-file ledger
Inventory method: `*.rs` under kernel, crates, userspace, examples, xtask, tools
(excluding target/build) plus `*.c/*.h/*.cpp` under userland. The earlier count of
232 Rust files differs from 225 here, probably generated files under examples/tools.

| File | Status | Note |
| --- | --- | --- |
| `crates/stoat-client-apps/src/apps/mod.rs` | NOT REVIEWED |  |
| `crates/stoat-client-apps/src/apps/processes.rs` | NOT REVIEWED |  |
| `crates/stoat-client-apps/src/clipboard.rs` | NOT REVIEWED |  |
| `crates/stoat-client-apps/src/desktop/mod.rs` | NOT REVIEWED |  |
| `crates/stoat-client-apps/src/drag.rs` | NOT REVIEWED |  |
| `crates/stoat-client-apps/src/fs.rs` | NOT REVIEWED |  |
| `crates/stoat-client-apps/src/lib.rs` | NOT REVIEWED |  |
| `crates/stoat-client-apps/src/process.rs` | NOT REVIEWED |  |
| `crates/stoat-client-apps/src/runner.rs` | NOT REVIEWED |  |
| `crates/stoat-client-apps/src/sysinfo.rs` | NOT REVIEWED |  |
| `crates/stoat-client-apps/src/time.rs` | NOT REVIEWED |  |
| `crates/stoat-elf/src/lib.rs` | NOT REVIEWED |  |
| `crates/stoat-fd/src/lib.rs` | FULLY REVIEWED | prev pass full; this pass: bind/release/retain ownership, find_socket added |
| `crates/stoat-fd/src/stack.rs` | NOT REVIEWED |  |
| `crates/stoat-game/src/fs.rs` | NOT REVIEWED |  |
| `crates/stoat-game/src/input.rs` | NOT REVIEWED |  |
| `crates/stoat-game/src/lib.rs` | NOT REVIEWED |  |
| `crates/stoat-game/src/time.rs` | NOT REVIEWED |  |
| `crates/stoat-game/src/window.rs` | NOT REVIEWED |  |
| `crates/stoat-gfx/build.rs` | NOT REVIEWED |  |
| `crates/stoat-gfx/src/canvas.rs` | NOT REVIEWED |  |
| `crates/stoat-gfx/src/color.rs` | NOT REVIEWED |  |
| `crates/stoat-gfx/src/font.rs` | NOT REVIEWED |  |
| `crates/stoat-gfx/src/geom.rs` | NOT REVIEWED |  |
| `crates/stoat-gfx/src/glass.rs` | NOT REVIEWED |  |
| `crates/stoat-gfx/src/lib.rs` | NOT REVIEWED |  |
| `crates/stoat-gfx/src/pixel.rs` | NOT REVIEWED |  |
| `crates/stoat-gfx/src/shadow.rs` | NOT REVIEWED |  |
| `crates/stoat-gfx/src/shape.rs` | NOT REVIEWED |  |
| `crates/stoat-gfx/src/trig.rs` | NOT REVIEWED |  |
| `crates/stoat-input/src/event.rs` | NOT REVIEWED |  |
| `crates/stoat-input/src/key.rs` | NOT REVIEWED |  |
| `crates/stoat-input/src/keyboard.rs` | NOT REVIEWED |  |
| `crates/stoat-input/src/keymap.rs` | NOT REVIEWED |  |
| `crates/stoat-input/src/lib.rs` | NOT REVIEWED |  |
| `crates/stoat-input/src/mouse.rs` | NOT REVIEWED |  |
| `crates/stoat-input/src/scancode.rs` | NOT REVIEWED |  |
| `crates/stoat-input/src/vmmouse.rs` | NOT REVIEWED |  |
| `crates/stoat-protocol/src/abi.rs` | PARTIALLY REVIEWED | this pass: net/event constants, MSG flags; found S2 mask |
| `crates/stoat-protocol/src/lib.rs` | NOT REVIEWED |  |
| `crates/stoat-rt/src/allocator.rs` | NOT REVIEWED |  |
| `crates/stoat-rt/src/lib.rs` | PARTIALLY REVIEWED | prev pass: syscall surface |
| `crates/stoat-ui/src/controls.rs` | NOT REVIEWED |  |
| `crates/stoat-ui/src/lib.rs` | NOT REVIEWED |  |
| `crates/stoat-ui/src/ui/mod.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/acpi.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/align.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/assoc.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/bitmap.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/clock.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/cmdline.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/datetime.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/exec.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/fixedstr.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/human.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/kv.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/lib.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/lineedit.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/notices.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/ringlog.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/scroll.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/textbuf.rs` | NOT REVIEWED |  |
| `crates/stoat-util/src/waitqueue.rs` | NOT REVIEWED |  |
| `crates/stoat-vfs/src/cowfs.rs` | PARTIALLY REVIEWED | prev pass: decode and write path |
| `crates/stoat-vfs/src/error.rs` | NOT REVIEWED |  |
| `crates/stoat-vfs/src/fs.rs` | NOT REVIEWED |  |
| `crates/stoat-vfs/src/genfs.rs` | NOT REVIEWED |  |
| `crates/stoat-vfs/src/lib.rs` | NOT REVIEWED |  |
| `crates/stoat-vfs/src/path.rs` | FULLY REVIEWED | prev pass |
| `crates/stoat-vfs/src/ramfs.rs` | NOT REVIEWED |  |
| `crates/stoat-vfs/src/snapshot.rs` | NOT REVIEWED |  |
| `crates/stoat-vfs/src/tar.rs` | NOT REVIEWED |  |
| `crates/stoat-vfs/src/vfs.rs` | NOT REVIEWED |  |
| `examples/native-gallery/build.rs` | NOT REVIEWED |  |
| `examples/native-gallery/src/main.rs` | NOT REVIEWED |  |
| `examples/stoatmc-native/build.rs` | NOT REVIEWED |  |
| `examples/stoatmc-native/src/lib.rs` | NOT REVIEWED |  |
| `examples/stoatmc-native/src/main.rs` | NOT REVIEWED |  |
| `kernel/build.rs` | NOT REVIEWED |  |
| `kernel/src/accounting.rs` | NOT REVIEWED |  |
| `kernel/src/acpi.rs` | NOT REVIEWED |  |
| `kernel/src/apps/about.rs` | NOT REVIEWED |  |
| `kernel/src/apps/files.rs` | NOT REVIEWED |  |
| `kernel/src/apps/mod.rs` | NOT REVIEWED |  |
| `kernel/src/apps/notes.rs` | NOT REVIEWED |  |
| `kernel/src/apps/remote.rs` | NOT REVIEWED |  |
| `kernel/src/apps/settings.rs` | NOT REVIEWED |  |
| `kernel/src/apps/status.rs` | NOT REVIEWED |  |
| `kernel/src/apps/terminal/commands.rs` | NOT REVIEWED |  |
| `kernel/src/apps/terminal/mod.rs` | NOT REVIEWED |  |
| `kernel/src/arch/apic.rs` | NOT REVIEWED |  |
| `kernel/src/arch/cpu.rs` | NOT REVIEWED |  |
| `kernel/src/arch/entry.rs` | NOT REVIEWED |  |
| `kernel/src/arch/gdt.rs` | NOT REVIEWED |  |
| `kernel/src/arch/idt.rs` | NOT REVIEWED |  |
| `kernel/src/arch/interrupts.rs` | NOT REVIEWED |  |
| `kernel/src/arch/mod.rs` | NOT REVIEWED |  |
| `kernel/src/arch/pic.rs` | NOT REVIEWED |  |
| `kernel/src/arch/pit.rs` | NOT REVIEWED |  |
| `kernel/src/arch/rtc.rs` | NOT REVIEWED |  |
| `kernel/src/arch/serial.rs` | NOT REVIEWED |  |
| `kernel/src/arch/stack.rs` | NOT REVIEWED |  |
| `kernel/src/boot/limine.rs` | NOT REVIEWED |  |
| `kernel/src/boot/mod.rs` | NOT REVIEWED |  |
| `kernel/src/clipboard.rs` | NOT REVIEWED |  |
| `kernel/src/desktop/launcher.rs` | NOT REVIEWED |  |
| `kernel/src/desktop/mod.rs` | NOT REVIEWED |  |
| `kernel/src/desktop/settings.rs` | NOT REVIEWED |  |
| `kernel/src/desktop/settings_channel.rs` | NOT REVIEWED |  |
| `kernel/src/desktop/shortcuts.rs` | NOT REVIEWED |  |
| `kernel/src/desktop/taskbar.rs` | NOT REVIEWED |  |
| `kernel/src/desktop/toast.rs` | NOT REVIEWED |  |
| `kernel/src/display.rs` | NOT REVIEWED |  |
| `kernel/src/drag.rs` | FULLY REVIEWED | prev pass |
| `kernel/src/drivers/framebuffer.rs` | NOT REVIEWED |  |
| `kernel/src/drivers/mod.rs` | NOT REVIEWED |  |
| `kernel/src/drivers/ps2.rs` | NOT REVIEWED |  |
| `kernel/src/drivers/virtio_blk.rs` | PARTIALLY REVIEWED | prev pass: request/timeout/reset regions |
| `kernel/src/drivers/virtio_net.rs` | NOT REVIEWED |  |
| `kernel/src/drivers/vmmouse.rs` | NOT REVIEWED |  |
| `kernel/src/fatal.rs` | NOT REVIEWED |  |
| `kernel/src/faults.rs` | NOT REVIEWED |  |
| `kernel/src/fs.rs` | SUBSTANTIALLY REVIEWED | this pass: cache-coherent truncate/remove/rename/write paths; found S1 race |
| `kernel/src/gui.rs` | NOT REVIEWED |  |
| `kernel/src/gui/shared.rs` | NOT REVIEWED |  |
| `kernel/src/input.rs` | NOT REVIEWED |  |
| `kernel/src/latency.rs` | NOT REVIEWED |  |
| `kernel/src/log.rs` | NOT REVIEWED |  |
| `kernel/src/main.rs` | PARTIALLY REVIEWED | prev pass; this pass: run_desktop housekeeping call |
| `kernel/src/memory/frames.rs` | FULLY REVIEWED | prev pass |
| `kernel/src/memory/heap.rs` | NOT REVIEWED |  |
| `kernel/src/memory/layout.rs` | NOT REVIEWED |  |
| `kernel/src/memory/mod.rs` | NOT REVIEWED |  |
| `kernel/src/memory/page_cache.rs` | FULLY REVIEWED | prev pass full; this pass: truncate/retain/evict, exclusive claim added |
| `kernel/src/memory/paging.rs` | FULLY REVIEWED | prev pass |
| `kernel/src/memory/selftest.rs` | NOT REVIEWED |  |
| `kernel/src/memory/shared.rs` | FULLY REVIEWED | prev pass |
| `kernel/src/memory/shm.rs` | FULLY REVIEWED | prev pass |
| `kernel/src/memory/user.rs` | PARTIALLY REVIEWED | prev pass regions; this pass: Drop and retained-mapping paths |
| `kernel/src/net/dns.rs` | PARTIALLY REVIEWED | tests now run on host; codec not re-read |
| `kernel/src/net/mod.rs` | PARTIALLY REVIEWED | socket id/generation only; found S2 aliasing |
| `kernel/src/panic.rs` | NOT REVIEWED |  |
| `kernel/src/panic_screen.rs` | NOT REVIEWED |  |
| `kernel/src/power.rs` | NOT REVIEWED |  |
| `kernel/src/process.rs` | PARTIALLY REVIEWED | this pass: exec_process, load_image, release_sockets, syscall epilogue, switch/deliver, housekeeping, end_group; not the whole file |
| `kernel/src/process/event.rs` | FULLY REVIEWED | this pass: every function; found stale epoll interest, ADD of Shm |
| `kernel/src/process/ksched.rs` | PARTIALLY REVIEWED | this pass: complete_fs_job and Exec outcome |
| `kernel/src/process/local.rs` | SUBSTANTIALLY REVIEWED | this pass: sendmsg/recvmsg/close/queue paths and selftest; found bogus-EOF on queued rights |
| `kernel/src/process/posix.rs` | PARTIALLY REVIEWED | this pass: execve, close/dup, read/write for pipe/event/socket; found missing eventfd wake |
| `kernel/src/process/signal.rs` | PARTIALLY REVIEWED | this pass: send_to, deliver, sigreturn; found sigreturn clobbering rax |
| `kernel/src/process/sockets.rs` | SUBSTANTIALLY REVIEWED | this pass: sendmsg, recvmsg, send/recv, poll, flag handling; found leak, ignored MSG flags |
| `kernel/src/sync.rs` | NOT REVIEWED |  |
| `kernel/src/sysinfo.rs` | NOT REVIEWED |  |
| `kernel/src/time.rs` | NOT REVIEWED |  |
| `kernel/src/ui/cursor.rs` | NOT REVIEWED |  |
| `kernel/src/ui/glass.rs` | NOT REVIEWED |  |
| `kernel/src/ui/icons.rs` | NOT REVIEWED |  |
| `kernel/src/ui/menu.rs` | NOT REVIEWED |  |
| `kernel/src/ui/mod.rs` | NOT REVIEWED |  |
| `kernel/src/ui/theme.rs` | NOT REVIEWED |  |
| `kernel/src/ui/wallpaper.rs` | NOT REVIEWED |  |
| `kernel/src/ui/widgets.rs` | NOT REVIEWED |  |
| `kernel/src/wm/mod.rs` | PARTIALLY REVIEWED | close/grab/drag paths read; S3 exercised by the interactions scenario, not reproduced |
| `kernel/src/wm/window.rs` | NOT REVIEWED |  |
| `tools/stoatmc-export/src/main.rs` | NOT REVIEWED |  |
| `userland/cxx/cxxrt.cpp` | NOT REVIEWED |  |
| `userland/libc/include/arpa/inet.h` | NOT REVIEWED |  |
| `userland/libc/include/assert.h` | NOT REVIEWED |  |
| `userland/libc/include/ctype.h` | NOT REVIEWED |  |
| `userland/libc/include/dirent.h` | NOT REVIEWED |  |
| `userland/libc/include/errno.h` | NOT REVIEWED |  |
| `userland/libc/include/fcntl.h` | NOT REVIEWED |  |
| `userland/libc/include/inttypes.h` | NOT REVIEWED |  |
| `userland/libc/include/limits.h` | NOT REVIEWED |  |
| `userland/libc/include/locale.h` | NOT REVIEWED |  |
| `userland/libc/include/math.h` | NOT REVIEWED |  |
| `userland/libc/include/netdb.h` | NOT REVIEWED |  |
| `userland/libc/include/netinet/in.h` | NOT REVIEWED |  |
| `userland/libc/include/poll.h` | NOT REVIEWED |  |
| `userland/libc/include/pthread.h` | NOT REVIEWED |  |
| `userland/libc/include/sched.h` | NOT REVIEWED |  |
| `userland/libc/include/semaphore.h` | NOT REVIEWED |  |
| `userland/libc/include/setjmp.h` | NOT REVIEWED |  |
| `userland/libc/include/signal.h` | NOT REVIEWED |  |
| `userland/libc/include/spawn.h` | NOT REVIEWED |  |
| `userland/libc/include/stdio.h` | NOT REVIEWED |  |
| `userland/libc/include/stdlib.h` | NOT REVIEWED |  |
| `userland/libc/include/string.h` | NOT REVIEWED |  |
| `userland/libc/include/strings.h` | NOT REVIEWED |  |
| `userland/libc/include/sys/epoll.h` | NOT REVIEWED |  |
| `userland/libc/include/sys/eventfd.h` | NOT REVIEWED |  |
| `userland/libc/include/sys/mman.h` | NOT REVIEWED |  |
| `userland/libc/include/sys/socket.h` | NOT REVIEWED |  |
| `userland/libc/include/sys/stat.h` | NOT REVIEWED |  |
| `userland/libc/include/sys/time.h` | NOT REVIEWED |  |
| `userland/libc/include/sys/types.h` | NOT REVIEWED |  |
| `userland/libc/include/sys/uio.h` | NOT REVIEWED |  |
| `userland/libc/include/sys/un.h` | NOT REVIEWED |  |
| `userland/libc/include/sys/wait.h` | NOT REVIEWED |  |
| `userland/libc/include/stoat/cdefs.h` | NOT REVIEWED |  |
| `userland/libc/include/stoat/syscall.h` | NOT REVIEWED |  |
| `userland/libc/include/stoat/stoat.h` | NOT REVIEWED |  |
| `userland/libc/include/time.h` | NOT REVIEWED |  |
| `userland/libc/include/unistd.h` | NOT REVIEWED |  |
| `userland/libc/include/wchar.h` | NOT REVIEWED |  |
| `userland/libc/src/ctype.c` | NOT REVIEWED |  |
| `userland/libc/src/event.c` | NOT REVIEWED |  |
| `userland/libc/src/format.c` | NOT REVIEWED |  |
| `userland/libc/src/internal.h` | NOT REVIEWED |  |
| `userland/libc/src/lock.c` | NOT REVIEWED |  |
| `userland/libc/src/lock.h` | NOT REVIEWED |  |
| `userland/libc/src/malloc.c` | NOT REVIEWED |  |
| `userland/libc/src/math.c` | NOT REVIEWED |  |
| `userland/libc/src/misc.c` | NOT REVIEWED |  |
| `userland/libc/src/mman.c` | NOT REVIEWED |  |
| `userland/libc/src/pthread.c` | NOT REVIEWED |  |
| `userland/libc/src/semaphore.c` | NOT REVIEWED |  |
| `userland/libc/src/shm.c` | NOT REVIEWED |  |
| `userland/libc/src/signal.c` | NOT REVIEWED |  |
| `userland/libc/src/socket.c` | PARTIALLY REVIEWED | this pass: send/recv/sendmsg wrapper flags |
| `userland/libc/src/start.c` | NOT REVIEWED |  |
| `userland/libc/src/stdio.c` | NOT REVIEWED |  |
| `userland/libc/src/stdlib.c` | NOT REVIEWED |  |
| `userland/libc/src/string.c` | NOT REVIEWED |  |
| `userland/libc/src/sys.c` | NOT REVIEWED |  |
| `userland/libc/src/time.c` | NOT REVIEWED |  |
| `userland/programs/args.c` | NOT REVIEWED |  |
| `userland/programs/badptr.c` | NOT REVIEWED |  |
| `userland/programs/bench.c` | NOT REVIEWED |  |
| `userland/programs/cachetest.c` | NOT REVIEWED |  |
| `userland/programs/cat.c` | NOT REVIEWED |  |
| `userland/programs/check.h` | NOT REVIEWED |  |
| `userland/programs/count.c` | NOT REVIEWED |  |
| `userland/programs/crash.c` | NOT REVIEWED |  |
| `userland/programs/cxxrt.cpp` | NOT REVIEWED |  |
| `userland/programs/execchild.c` | NOT REVIEWED |  |
| `userland/programs/exectest.c` | NOT REVIEWED |  |
| `userland/programs/exitcode.c` | NOT REVIEWED |  |
| `userland/programs/fdleak.c` | NOT REVIEWED |  |
| `userland/programs/fdpass.c` | NOT REVIEWED |  |
| `userland/programs/fdtest.c` | NOT REVIEWED |  |
| `userland/programs/fileio.c` | NOT REVIEWED |  |
| `userland/programs/fmt.c` | NOT REVIEWED |  |
| `userland/programs/forktest.c` | NOT REVIEWED |  |
| `userland/programs/gen.c` | NOT REVIEWED |  |
| `userland/programs/greet.c` | NOT REVIEWED |  |
| `userland/programs/heap.c` | NOT REVIEWED |  |
| `userland/programs/hello.c` | NOT REVIEWED |  |
| `userland/programs/httpget.c` | NOT REVIEWED |  |
| `userland/programs/iowait.c` | NOT REVIEWED |  |
| `userland/programs/ip.c` | NOT REVIEWED |  |
| `userland/programs/isolation.c` | NOT REVIEWED |  |
| `userland/programs/lowmem.c` | NOT REVIEWED |  |
| `userland/programs/misc.c` | NOT REVIEWED |  |
| `userland/programs/mmaptest.c` | NOT REVIEWED |  |
| `userland/programs/nettest.c` | NOT REVIEWED |  |
| `userland/programs/nslookup.c` | NOT REVIEWED |  |
| `userland/programs/persist.c` | NOT REVIEWED |  |
| `userland/programs/ping.c` | NOT REVIEWED |  |
| `userland/programs/printenv.c` | NOT REVIEWED |  |
| `userland/programs/pthread_exit.c` | NOT REVIEWED |  |
| `userland/programs/pthreads.c` | NOT REVIEWED |  |
| `userland/programs/readline.c` | NOT REVIEWED |  |
| `userland/programs/runner.c` | NOT REVIEWED |  |
| `userland/programs/shmtest.c` | NOT REVIEWED |  |
| `userland/programs/sigtest.c` | NOT REVIEWED |  |
| `userland/programs/sleeper.c` | NOT REVIEWED |  |
| `userland/programs/sleeper_small.c` | NOT REVIEWED |  |
| `userland/programs/threads.c` | NOT REVIEWED |  |
| `userland/programs/unixsockettest.c` | NOT REVIEWED |  |
| `userland/programs/upper.c` | NOT REVIEWED |  |
| `userland/programs/vmtest.c` | NOT REVIEWED |  |
| `userland/programs/wc.c` | NOT REVIEWED |  |
| `userspace/build.rs` | NOT REVIEWED |  |
| `userspace/src/cap_test.rs` | NOT REVIEWED |  |
| `userspace/src/dir_page_test.rs` | NOT REVIEWED |  |
| `userspace/src/exhaust_test.rs` | NOT REVIEWED |  |
| `userspace/src/fault_null.rs` | NOT REVIEWED |  |
| `userspace/src/fault_nx.rs` | NOT REVIEWED |  |
| `userspace/src/fault_privileged.rs` | NOT REVIEWED |  |
| `userspace/src/fault_syscall.rs` | NOT REVIEWED |  |
| `userspace/src/fault_test.rs` | NOT REVIEWED |  |
| `userspace/src/fault_write.rs` | NOT REVIEWED |  |
| `userspace/src/fpu_probe.rs` | NOT REVIEWED |  |
| `userspace/src/gui_attach_fault.rs` | NOT REVIEWED |  |
| `userspace/src/gui_bench.rs` | NOT REVIEWED |  |
| `userspace/src/gui_destroy_probe.rs` | NOT REVIEWED |  |
| `userspace/src/gui_flood.rs` | NOT REVIEWED |  |
| `userspace/src/gui_probe.rs` | NOT REVIEWED |  |
| `userspace/src/gui_probe_child.rs` | NOT REVIEWED |  |
| `userspace/src/gui_probe_support.rs` | NOT REVIEWED |  |
| `userspace/src/gui_stress.rs` | NOT REVIEWED |  |
| `userspace/src/gui_stress_child.rs` | NOT REVIEWED |  |
| `userspace/src/hostile.rs` | NOT REVIEWED |  |
| `userspace/src/io_load.rs` | NOT REVIEWED |  |
| `userspace/src/io_stress.rs` | NOT REVIEWED |  |
| `userspace/src/io_stress_child.rs` | NOT REVIEWED |  |
| `userspace/src/memprobe.rs` | NOT REVIEWED |  |
| `userspace/src/platform_demo.rs` | NOT REVIEWED |  |
| `userspace/src/storage_test.rs` | NOT REVIEWED |  |
| `userspace/src/surface_probe.rs` | NOT REVIEWED |  |
| `userspace/src/surface_probe_child.rs` | NOT REVIEWED |  |
| `userspace/src/syscall_test.rs` | NOT REVIEWED |  |
| `userspace/src/tick_probe.rs` | NOT REVIEWED |  |
| `userspace/src/stoat_about.rs` | NOT REVIEWED |  |
| `userspace/src/stoat_files.rs` | NOT REVIEWED |  |
| `userspace/src/stoat_notes.rs` | NOT REVIEWED |  |
| `userspace/src/stoat_processes.rs` | NOT REVIEWED |  |
| `userspace/src/stoat_settings.rs` | NOT REVIEWED |  |
| `userspace/src/stoat_status.rs` | NOT REVIEWED |  |
| `userspace/src/stoat_terminal.rs` | NOT REVIEWED |  |
| `userspace/src/worker.rs` | NOT REVIEWED |  |
| `userspace/src/worker_a.rs` | NOT REVIEWED |  |
| `userspace/src/worker_b.rs` | NOT REVIEWED |  |
| `xtask/src/cbuild.rs` | NOT REVIEWED |  |
| `xtask/src/cports.rs` | NOT REVIEWED |  |
| `xtask/src/ctest.rs` | NOT REVIEWED |  |
| `xtask/src/gui_fault.rs` | NOT REVIEWED |  |
| `xtask/src/image.rs` | NOT REVIEWED |  |
| `xtask/src/limine.rs` | NOT REVIEWED |  |
| `xtask/src/main.rs` | NOT REVIEWED |  |
| `xtask/src/native.rs` | NOT REVIEWED |  |
| `xtask/src/nettest.rs` | NOT REVIEWED |  |
| `xtask/src/prune.rs` | NOT REVIEWED |  |
| `xtask/src/qemu.rs` | NOT REVIEWED |  |
| `xtask/src/scenario.rs` | NOT REVIEWED |  |
| `xtask/src/scenario02.rs` | NOT REVIEWED |  |
| `xtask/src/scenario03.rs` | NOT REVIEWED |  |
| `xtask/src/scenario04.rs` | NOT REVIEWED |  |
| `xtask/src/scenario05.rs` | NOT REVIEWED |  |
| `xtask/src/smoke.rs` | NOT REVIEWED |  |
| `xtask/src/stress.rs` | NOT REVIEWED |  |
| `xtask/src/util.rs` | NOT REVIEWED |  |
