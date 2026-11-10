# TigerOS 1.2 full-codebase audit

Status: **partial, verified repair checkpoint.** This is not a claim that the
operating system is bug-free or that the whole tree was reviewed. Coverage is
recorded below, file by file and subsystem by subsystem.

* Starting commit: `9376a0a` — *Implement page cache, shared file mappings, fork and AF_UNIX (1.1)*
* Branch: `main` (no branches, worktrees or history rewrites were created)
* Working tree preserved: `TigerMC/` untracked, pre-existing `.gitignore` and
  `kernel/src/desktop/shortcuts.rs` modifications left untouched and uncommitted.

## 1. Inventory

Generated output (`build/`, `target/`), Git internals and `TigerMC/` are excluded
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
| Descriptors / pipes | `crates/tiger-fd/src/lib.rs` (full) | 0 | 0 | host unit tests | — |
| POSIX file syscalls | `kernel/src/process/posix.rs` (open/read/write/lseek/fstat/readdir/spawnv/pipe/fcntl) | 1 suspected | 0 | `smoke` | `mmap`/`msync`/`fork`/`wait` ends not fully read |
| Process lifecycle | `kernel/src/process.rs` (scheduler teardown, socket reaping, spawn) | 0 | 0 | `smoke` lifecycle checks | fork-failure cleanup not fully traced |
| Networking (IPv4/TCP/UDP/DNS) | `kernel/src/net/mod.rs` (socket ids, wrappers) | 1 suspected (id space) | 0 | `smoke` | packet parsing, retransmit, timeout paths not read |
| Window manager | `kernel/src/wm/mod.rs` (close, grab, drag, resize, paint) | 0 confirmed (1 suspected) | 0 | `smoke` desktop phase | close-during-drag not reproduced |
| Drag payload | `kernel/src/drag.rs` (full) | 0 | 0 | `smoke` | — |
| VFS paths | `crates/tiger-vfs/src/path.rs` | 0 | 0 | host unit tests | — |
| CoW filesystem | `crates/tiger-vfs/src/cowfs.rs` (metadata decode, write path) | 0 | 0 | host unit tests | commit/rollback ordering not fully read |
| virtio-blk | `kernel/src/drivers/virtio_blk.rs` (request/timeout/reset regions) | 0 | 0 | `smoke` boot | DMA/ring audit incomplete |
| C runtime wrappers | `crates/tiger-rt/src/lib.rs` (syscall surface) | 0 | 0 | `xtask users` build | errno/partial-I/O semantics not exhaustively checked |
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
* `crates/tiger-gfx`, `tiger-input`, `tiger-ui`, `tiger-elf`, `tiger-game`,
  `tiger-util`, `tiger-client-apps`
* `crates/tiger-vfs` beyond `path.rs` and the `cowfs.rs` decode/write region
* `userspace/**`, `examples/**`, `xtask/**` beyond the drag/close scenario
* The C/C++ runtime (sources are fetched by `xtask cbuild`; not in the tree)

## 7. Verification actually run

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy -p tiger-kernel --target x86_64-unknown-none -- -D warnings` | pass |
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
  `TigerMC/` file was read or modified.
* A clean Clippy run is not evidence of kernel memory safety.
* The repairs above are verified only to the depth stated per bug; TOS-1202 and
  TOS-1205 still lack a dedicated failure-injection reproducer.
