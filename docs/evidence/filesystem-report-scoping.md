# Filesystem report scoping: enumeration and evidence

## 1. Enumeration (from `kernel/src/process.rs` and `process/posix.rs`)

| Syscall | Number | Path/permission gate | Report | Verdict |
| --- | --- | --- | --- | --- |
| `READ_DIR` | 24 | `user_path` (read policy) | names, kind, size inside an allowed directory | safe |
| `STAT` | 25 | `user_path` (read policy) | size, kind, read-only **plus mount capacity and persistence** | **over-disclosure, TIG-SEC-054** |
| `CREATE_DIR` | 26 | `user_mutable_path` (write policy) | none | safe |
| `READ_AT` | 34 | `user_path` | file bytes | safe |
| `WRITE_AT` | 35 | `user_mutable_path` | none | safe |
| `OPEN` | 58 | `user_path` + write policy when `O_WRONLY`/`O_CREAT`/`O_TRUNC` | descriptor | safe |
| `FSTAT` | 63 | descriptor from `OPEN` (or a broker-passed handle) | same record as `STAT` | **same defect, fixed in the shared composer** |
| `READDIR` | 66 | descriptor | names of the opened directory | safe |
| `CHDIR` | 68 | `user_path` (read policy) | none | safe |
| `GETCWD` | 69 | returns the caller's own `cwd`, only ever set through `CHDIR` | own path | safe |
| `LSEEK`, `DUP`, `DUP2` | 62/64/65 | descriptor | own descriptor state | safe |

There are no owner, group, inode or symlink-target fields in
`tiger_vfs::Metadata`, and TigerOS paths have no symbolic links, so those
surfaces do not exist here. `/sys` text is reached only through the same
`user_path` read policy, and `/sys/sandbox`, `/sys/files` and `/sys/kmsg` are
outside the restricted allowlist.

`vfs.space(path)` returns the **mount's** total and used bytes and whether the
mount is a persistent disk. That is whole-filesystem state, and no file-level
grant conveys it.

## 2. Fails-first: STAT reports the mount to the sandboxed child

The restricted child calls syscall 25 on its own `/tmp/ffbox/inside.txt` and
fails if `total`, `used` or `persistent` is non-zero. Pre-fix guest output:

```
ff: FAIL ff-sandbox: status=1 ... [ff-sandbox: child FAIL stat-space-leak total=33554432 used=6664907 persistent=0]
ff-sandbox: child FAIL stat-space-leak total=33554432 used=6664907 persistent=0
ff-sandbox: probe checks=33 denials=all
ff: SUMMARY pass=11 fail=1
```

The child learned the whole 32 MiB mount and its used-byte count from a file it
is allowed to read.

## 3. Fixed: capacity scoped to trusted callers

`file_info(meta, space, report_capacity)` now leaves the capacity fields zero
unless `report_capacity` is true, and both `STAT` and `FSTAT` pass
`sandbox.is_none()`. Size, kind and read-only still come from the file the
caller may already read. The trusted supervisor asserts that `STAT` keeps the
real capacity.

```
ff: PASS ff-sandbox
ff-sandbox: probe checks=34 denials=all
ff: SUMMARY pass=12 fail=0
exit=0
```

## 4. Structural guard trigger

With `let report_capacity = current_sandbox(&s).is_none();` temporarily replaced
by `let report_capacity = true;` in the STAT arm:

```
test every_socket_arm_requires_a_descriptor_or_network_authority ... ok
test process_info_arm_scopes_the_table_to_the_caller ... ok
test sysinfo_arm_scopes_the_display_report_to_trusted_callers ... ok
test filesystem_report_arms_honor_the_path_and_sandbox_policy ... FAILED
panicked ...: STAT composes filesystem capacity without the sandbox scoping used by file_info()
test result: FAILED. 3 passed; 1 failed
```

Restored: `test result: ok. 4 passed; 0 failed`.

## 5. Limitations

* The fails-first run demonstrates the `STAT` path. `FSTAT` shares the same
  composer and is covered by the guard and by code review, but no separate
  pre-fix FSTAT probe was run; do not read this document as a runtime proof for
  `FSTAT`.
* Capacity is now reported as zero rather than a fake value; a caller that
  genuinely needs it must be trusted or receive a scoped broker interface.
* Enumeration covers the ABI exposed by this tree; a new filesystem syscall must
  add its arm and its guard entry.
