# Path-existence oracle: enumeration, negative result and guard evidence

Task: prove a restricted process cannot tell an **existing but unauthorized**
path from a **nonexistent** path. HEAD before this pass:
`f7233d5d88592e6f92efb623ce3247db27d24137`, tree clean.

## 1. Enumeration from source

`kernel/src/process.rs` resolves every caller-supplied name through
`user_path` (read policy) or `user_mutable_path` (read + write policy). Both
normalise `cwd`-relative input first, then evaluate the sandbox predicate on the
normalised string, and only then return a `String` to the arm, which is the
first point at which any VFS call can happen.

| Arm | Operation | existing, allowed | existing, denied | nonexistent | Same answer for (denied, missing)? |
| --- | --- | --- | --- | --- | --- |
| 6 | `read_file` | bytes | `EACCES` | `EACCES` | **yes** |
| 7 | `write_file` | 0 | `EACCES` | `EACCES` | **yes** |
| 8 | `remove` | 0 | `EACCES` | `EACCES` | **yes** |
| 24 | `READ_DIR` | listing | `EACCES` | `EACCES` | **yes** |
| 25 | `STAT` | record | `EACCES` | `EACCES` | **yes** |
| 26 | `CREATE_DIR` | 0 | `EACCES` | `EACCES` | **yes** |
| 34/35 | `read_at`/`write_at` | bytes / 0 | `EACCES` | `EACCES` | **yes** |
| 36 | `truncate` | 0 | `EACCES` | `EACCES` | **yes** |
| 37 | `rename` | 0 | `EACCES` | `EACCES` | **yes** |
| 58 | `OPEN` (read) | fd | `EACCES` | `EACCES` | **yes** |
| 58 | `OPEN` (write flags) | fd | `EACCES` | `EACCES` | **yes** |
| 63 | `FSTAT` | record | n/a (descriptor, already granted) | `EBADF` | not path-derived |
| 66 | `READDIR` | listing | n/a (descriptor) | `EBADF` | not path-derived |
| 68 | `CHDIR` | 0 | `EACCES` | `EACCES` | **yes** |
| 69 | `GETCWD` | own cwd | n/a | n/a | not a lookup |

The channel list in the task is covered: for every path arm the error code is
the only observable — no descriptor is produced, no attribute record is filled
(the guest passes a `0xaa`-filled buffer and the syscall does not write it), no
directory listing is returned, and error text is numeric only. Paths with
`..`, absolute paths outside the root and the `/sys` deny-list all reduce to the
same `EACCES` because the predicate runs on the normalised string. Timing is
excluded by the task.

## 2. Result: no pre-existing divergence could be reproduced

The property already holds in this tree, because the predicate precedes the VFS
call. This is a **negative result**, not a fix. To show that the new probe is
meaningful, the classic regression was introduced deliberately — `user_path`
returning `Ok(path)` with the sandbox match removed — and the probe caught it
with concrete values.

Pre-fix-style (simulated regression) guest output, same xtask invocation:

```
ff-sandbox: child FAIL oracle-open-read denied-errno=0 missing-errno=2
ff-sandbox: child FAIL oracle-stat denied-errno=0 missing-errno=2
ff-sandbox: child FAIL oracle-chdir denied-errno=20 missing-errno=2
ff-sandbox: child FAIL oracle-read-dir denied-errno=20 missing-errno=2
ff: FAIL ff-sandbox: status=1 ... output=[ff-sandbox: child FAIL outside-read ... wanted=13]
ff-sandbox: probe checks=30 denials=all
ff: SUMMARY pass=11 fail=1
```

The denied-but-existing file was **opened successfully** (`errno=0`) and
`STAT` returned a record, while the nonexistent name gave `ENOENT`; `CHDIR`
and `READ_DIR` gave `ENOTDIR` versus `ENOENT`. That is exactly the oracle.

Restored, the same calls return `EACCES/13` for both inputs:

```
ff: PASS ff-sandbox
ff-sandbox: probe checks=41 denials=all
ff: SUMMARY pass=12 fail=0
exit=0
```

## 3. Probe added

`userland/programs/ff-sandbox.c` adds seven `oracle-*` checks: read `open`,
write `open`, `STAT` (25), `CHDIR`, `READ_DIR` (24), `CREATE_DIR` (26) and
`remove` (8), each against `/tmp/ff-outside.txt` (created by the supervisor,
outside the child's root) and `/tmp/ff-outside-missing.txt` (never created; the
supervisor unlinks it and asserts it is absent). A check passes only when both
errnos are `EACCES`; no attribute buffer is inspected because none is written.

## 4. Structural guard

`xtask/tests/dispatch_guard.rs::path_arms_apply_the_policy_before_touching_filesystem_state`
asserts that arms 6, 7, 8, 24, 25, 26, 36 and 37 all route through
`user_path`/`user_mutable_path`, that `user_path` still contains
`current_sandbox` + `permits_read`, that `user_mutable_path` still contains
`permits_write`, and that in arms 25 and 24 the resolver call precedes
`metadata`/`read_dir` textually.

With the policy match removed:

```
test path_arms_apply_the_policy_before_touching_filesystem_state ... FAILED
panicked at xtask\tests\dispatch_guard.rs:195:5:
user_path() no longer applies the sandbox read policy before returning a path
test result: FAILED. 4 passed; 1 failed
```

Restored: `test result: ok. 5 passed; 0 failed`.

## 5. Limitations

* No genuine pre-existing denial/not-found divergence was found, so the
  "fails-first" transcript in §2 is an **intentional regression**, not a
  shipped vulnerability. The probe would catch such a regression; it does not
  prove a past bug existed.
* `fs_error` maps VFS failures to errno values; a filesystem that returns a
  *different* errno for an absent path in an allowed tree (for example a
  backend distinguishing `ENOENT` from `EACCES` internally) is not covered here,
  because those calls are only reachable inside the caller's own root.
* `FSTAT`/`READDIR` are descriptor-based and therefore not path oracles; a
  broker that hands out descriptors to unauthorized files is a separate
  authorization question.
* The timing channel is explicitly out of scope for this task.
