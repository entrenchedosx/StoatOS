# Frame lifetime, file-mapping quota, deferred I/O and parser arithmetic

Date: 2026-11-16
Baseline before this pass: `502a2c9` (`Sequence-stamp cross-CPU TLB barrier
acknowledgements`).

This note covers TIG-SEC-009 through TIG-SEC-013. It records source-level
findings, the post-fix regressions, and the limits of the verification. It is
not a claim that the pre-fix kernel was run for every new regression.

## TIG-SEC-009 — last COW reference leaked the physical frame

### Defect

`cow_release()` removes a frame's reference count when the count reaches zero
and returns `true`. Both teardown paths used that return value only to adjust
`USER_FRAMES`:

- `AddressSpace::free_pages()` (used by `munmap`, `MADV_DONTNEED`,
  `MAP_FIXED` remapping and rollback) cleared the leaf and called
  `cow_release`, but did not call `frames::free` when it returned `true`.
- `AddressSpace::release_table()` (used by `AddressSpace::drop`) did the same
  during the final walk of a dying address space.

The non-COW branch did return its frame to the allocator. The COW branch left
the physical frame allocated forever after its last PTE was gone. This is a
resource leak, not a stale translation: the code already established that the
reference count was zero, so no live PTE could still name the frame.

### Fix

When `cow_release()` returns `true`, both paths now free the frame after the
leaf has been cleared. `cow_copy()` already used this ordering; the teardown
paths now match it. `USER_FRAMES` is decremented only on that last release.

### Regression

`kernel/src/memory/selftest.rs::cow_teardown()` creates a parent address space,
maps one private data page, forks it, drops the child, then drops the parent.
It compares `frames::stats().free_frames` before and after the whole
operation. Before the fix, the last COW release would have left the data frame
and the inherited signal-trampoline frame allocated, so the exact comparison
would fail.

Observed in the first post-fix C-test boot
(`build/ctest/boot1-serial.log`):

```
INFO  selftest: cow: ok (last fork reference returns its frames)
```

The pre-fix source was not separately reverted and re-run for this test in
this pass; the evidence is the direct reference-count invariant and the
post-fix exact-allocation assertion. The existing `forktest` also passed; it
checks that a live parent's repeated forks return to the parent's frame
baseline, which is a different lifetime boundary.

## TIG-SEC-010 — private file mappings bypassed the sandbox frame quota

### Defect

`process::memory_map()` implements a private regular-file mapping by allocating
a user buffer and deferring `FsOutcome::MapFile`; the filesystem worker reads
the file and `AddressSpace::map_file_contents()` installs private frames. That
function allocated frames directly with `frames::alloc_user_zeroed()` without
calling `within_quota()`.

The sandbox policy documents `frame_limit` as "committed private data frames
allowed, page tables excluded". `map_file_contents()` is exactly such a
commitment. A restricted content process with the default 4 MiB floor could
therefore map up to `page_cache::MAX_FILE_BYTES` (64 MiB) of private file data
and exceed its frame budget. It could repeat mappings until the VM ran out of
frames or was OOM-killed.

There was a second, non-security failure mode: if an allocation in the middle
of the loop failed, `ok_or(...)?` returned immediately. Frames installed by
earlier iterations and the VMA reserved for the whole mapping were left
behind, so a failed `mmap` leaked address space and physical frames.

### Fix

`map_file_contents()` now checks `within_quota()` before each page. On quota
or allocation failure it clears the pages installed so far, restores
`data_frames`, and removes the reserved VMA. The existing `leaf()` failure path
already did the same rollback for its current frame.

### Regression

`kernel/src/memory/selftest.rs::file_mapping_quota()` creates an address space,
sets its quota to `committed_frames() + 1`, and asks for a two-page private file
mapping. The first page is allowed, the second must be refused. The test
requires both an error and an unchanged `committed_frames()` count, covering
the bypass and the mid-loop rollback.

Observed in `build/ctest/boot1-serial.log`:

```
INFO  selftest: cow: ok (file mapping quota and rollback)
```

The pre-fix source was not separately reverted and re-run for this test.

## TIG-SEC-011 — failed copy-out advanced a shared file position

### Defect

`complete_fs_job()` handles a deferred read by setting the description's
`offset = new_offset` before copying the read bytes to userspace. If the
user buffer became invalid after the filesystem call (for example, a sibling
thread unmapped it), `copy_out()` returned `EFAULT`. The syscall correctly
reported `-EFAULT`, but the shared open-file description had already moved.
A retry therefore skipped the bytes that the failed call had read.

### Fix

The copy-out is attempted first. The offset is committed only when delivery
succeeded. A failed delivery leaves the description unchanged and returns
`-EFAULT`.

No focused regression was added: triggering the window requires a second
thread that changes the caller's mapping during the deferred filesystem
operation. The existing C `badptr`, file and fork tests still pass.

## TIG-SEC-012 — NVMe CAP.MQES arithmetic overflow

### Defect

`NvmeDisk::initialize()` read the 16-bit `CAP.MQES` field and evaluated
`mqes + 1 < QSIZE`. A controller reporting `CAP.MQES = 0xffff` makes the
addition overflow. In a debug build this panics the kernel during device
probe; in an optimized build it wraps to zero and the comparison rejects the
queue. The fix uses widened arithmetic so the comparison is defined for every
16-bit capability value.

No malicious NVMe controller is available in the QEMU gate; the normal
controller path is covered by the hardware variant's read-only NVMe probe.

## TIG-SEC-013 — snapshot bank capacity overflow

### Defect

`tiger-vfs`'s `SnapshotFs` derived a bank capacity as
`(bank_sectors - 1) * 512` in `commit()`, `decode_header()` and `space()`.
`BlockDevice::sector_count()` is device/firmware data and may be as large as
`u64::MAX`. The multiplication can overflow: a debug build panics, and an
optimized build wraps the capacity. The snapshot format should refuse an
unrepresentable device rather than make a wrapped size decision.

### Fix

A checked `bank_capacity()` helper returns `None` on underflow or
multiplication overflow. Mount/commit/header validation reject such a device;
`space()` returns `NoSpace` if the checked value is unavailable.

### Regression

`crates/tiger-vfs/src/snapshot.rs::huge_device_capacity_is_refused_without_overflowing()`
mounts a fake block device that reports `u64::MAX` sectors and accepts any
sector read/write. The test expects `VfsError::NoSpace`; the pre-fix
multiplication would panic in the test profile.

## Checks run

- `cargo fmt --all -- --check` — PASS.
- `cargo check -p tiger-kernel --target x86_64-unknown-none` — PASS.
- `cargo test -p tiger-vfs --lib` — PASS: 59 tests, 0 failures, including the
  new huge-capacity regression.
- `cargo xtask ctest --tcg --mem 1024` — PASS: 63 checks, 0 failures, two
  boots. The boot log contains both new memory self-test lines above.
- `cargo xtask security --tcg --mem 1024` — host tests and C suite PASS: 559
  host tests, 63/63 C checks, 0 failures. The same invocation passed `q35-smp1`,
  `q35-smp4`, `pc-smp2` and `q35-ioapic-intx-smp2` with 0 failures before the
  command hit the 295-second tool limit during `q35-smp2-user`.
- Focused `TIGEROS_HW_ONLY=q35-smp2-user cargo xtask hardware --tcg --mem 1024`
  — first rerun **failed**: the guest's `smp-mem-test` reported
  `distinct_cpus=1 mask=2` and the harness timed out waiting for its PASS line.
  An immediate rerun passed 25/25, including the two-distinct-CPU requirement.
  This intermittent result is recorded as an unexplained test failure, not
  counted as a pass for the full matrix and not attributed to these fixes.
- Focused `TIGEROS_HW_ONLY=q35-smp4-user cargo xtask hardware --tcg --mem 1024`
  — PASS: 25/25, no kernel fault.

With the four variants from the interrupted invocation plus the two focused
userspace variants, all six hardware variant configurations passed at least
once after the fixes. That is not the same as one uninterrupted 6/6 run; the
intermittent `smp-mem-test` result above remains a coverage concern.

Not run for these findings: malicious physical NVMe/block-device injection,
a deterministic pre-fix rerun of TIG-SEC-009/010, and a concurrent-thread
reproducer for TIG-SEC-011. These remain coverage gaps, not passes.
