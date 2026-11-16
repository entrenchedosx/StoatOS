# SCM_RIGHTS control-buffer lifetime and decompression limit fixes

Date: 2026-11-16
Baseline: `22ea059` (`Fix COW teardown, file-map quota and device arithmetic`).

This note covers TIG-SEC-014 and TIG-SEC-015. Both regressions were run
against the pre-fix implementation and against the fixed implementation.

## TIG-SEC-014 — null control buffer installed SCM_RIGHTS descriptors

### Defect

`kernel/src/process/sockets.rs::recvmsg()` computed its descriptor capacity
only from `msg_controllen`:

```rust
let capacity = if header.control_len >= netabi::CMSG_HEADER_BYTES as u64 {
    (((header.control_len as usize) - netabi::CMSG_HEADER_BYTES) / 4)
        .min(netabi::MAX_PASS_FDS)
} else { 0 };
```

It then called `local::recvmsg()`, which removes bytes and queued descriptor
references, and installed up to `capacity` descriptors into the receiving
process's descriptor table. `write_rights()` correctly returns early when
`msg_control` is null, but that check happened after installation. The
installed numbers were never copied to userspace, and `lost` was false because
the descriptor fit the computed capacity. The caller therefore received the
data byte with no descriptor number, while the descriptor remained in its
table and kept the open-file description and socket alive.

The same ordering also had a smaller failure mode: the `installed` vector was
reserved *after* `local::recvmsg()`. If that allocation failed, the queued
descriptor references had already left the endpoint and were dropped without
being released or installed.

### Impact

An unprivileged process can pass a null `msg_control` with a non-zero
`msg_controllen` while receiving `SCM_RIGHTS`. Each such receive leaves an
unreachable descriptor installed. Repeated use retains descriptions and can
fill the process descriptor table, so subsequent opens and socket operations
fail with `EMFILE`. Descriptors received from a broker can also outlive the
call that was supposed to discard them. No cross-process privilege escalation
or kernel memory corruption was demonstrated; this is a local resource and
lifetime defect.

### Fix

`control_capacity()` now requires both a non-null control pointer and a
control length large enough for the ancillary header. With a null pointer the
capacity is zero, so every received descriptor is closed and `MSG_CTRUNC` is
reported. The `installed` vector is reserved before `local::recvmsg()`, so an
allocation failure cannot strand queue references. `write_rights()` uses the
same helper, keeping the installation capacity and the serialized capacity
identical.

### Regression

`userland/programs/fdpass.c::test_null_control_discards()` sends one file
descriptor, receives it with `msg_control = NULL` and
`msg_controllen = CMSG_SPACE(sizeof(int))`, requires `MSG_CTRUNC`, and then
requires the process `/sys/files` description count to return to its starting
value.

Pre-fix `cargo xtask ctest --tcg --mem 1024` (only the `control == 0` guard
removed from the new helper) reported:

```
[FAIL] boot 1: fdpass - ctest: FAIL fdpass: status=1
guest: ctest: FAIL fdpass: status=1 ... output=[fdpass: file descriptor received, shared offset=17]
guest console: ... fdpass.c:358: check failed: (message.msg_flags & MSG_CTRUNC) != 0 (errno=11)
TigerOS C test run: FAIL
checks=63 failures=3
```

The failing run was preserved under
`build/ctest-failed-1794847380/`. With the fixed kernel the same command
completed `checks=63 failures=0`, including `[PASS] boot 1: fdpass`, and the
initramfs `fdpass.elf` contains the new test string.

## TIG-SEC-015 — small decompression budget panicked instead of refusing

### Defect

`crates/tiger-vfs/src/tar.rs::inflate_zlib()` chose its initial output buffer
with:

```rust
grow(&mut out, data.len().saturating_mul(2)
    .clamp(4096, max_output.max(1))
    .min(max_output))?;
```

Rust's `clamp(min, max)` panics when `min > max`. The lower bound was always
4096, so any call with `max_output < 4096` panicked. `unpack_with()` computes a
compressed member's limit as the smaller of `member_bytes` and the remaining
total decompression budget. Consequently, a valid archive whose total budget
is nearly exhausted, or any caller using a limit below 4 KiB, could panic the
kernel or host tool before returning `InflateError::TooLarge`.

### Impact

This is a denial-of-service defect in the archive decompressor. It is reached
during initramfs unpacking when compressed members are used, and by host
tooling that unpacks an archive with configured limits. The kernel is built
with `panic = "abort"`. A malicious boot module already controls the boot
image, so no privilege boundary is crossed by that path; an untrusted archive
passed to the unpack API or host tooling is the clearer impact. No memory
disclosure or code execution was demonstrated.

### Fix

`inflate_zlib()` rejects `max_output == 0` with `TooLarge` before allocating,
then uses `max(4096).min(max_output)` for the initial capacity. The lower bound
is only a performance hint, so a small legal budget gets a small buffer and
the existing `HasMoreOutput`/limit checks report `TooLarge` normally. A member
that exceeds its remaining budget is skipped and recorded in
`UnpackStats::damaged`, as before.

### Regression

`tar::tests::small_output_limits_are_refused_without_panicking()` checks a
2-byte output limit, a 1-byte limit, and a zero limit, then unpacks two
compressed members with a three-byte total budget. The first member succeeds;
the second must be reported as `TooLarge` without panicking.

Pre-fix targeted run:

```
thread 'tar::tests::small_output_limits_are_refused_without_panicking'
panicked at crates/tiger-vfs/src/tar.rs:205:49:
min > max. min = 4096, max = 2
test result: FAILED. 0 passed; 1 failed
```

Post-fix `cargo test -p tiger-vfs --lib` reported 60 passed, 0 failed,
including the new regression.

## Verification summary

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo check -p tiger-kernel --target x86_64-unknown-none` | PASS |
| `cargo test -p tiger-vfs --lib` | PASS, 60/60 |
| `cargo xtask test` after the fixes | PASS, 560 host tests, 0 failures |
| `cargo xtask ctest --tcg --mem 1024` with fixes | PASS, 63/63, two boots |
| Pre-fix fdpass ctest | Expected FAIL: `fdpass` `MSG_CTRUNC` check, 3 failures |
| Pre-fix tar targeted test | Expected FAIL: `clamp` panic, `min > max` |

Not run in this cycle: full `cargo xtask security` SMP matrix, physical
hardware, a malicious virtio/AHCI/xHCI device, and an end-to-end initramfs
decompression-budget exhaustion boot. The existing SMP flake documented in
`docs/SECURITY_AUDIT.md` remains unresolved and is not counted as a pass.
