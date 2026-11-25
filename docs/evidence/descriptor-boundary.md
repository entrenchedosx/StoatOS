# Descriptor boundary: inherited stdio across `SANDBOX_SPAWN`

HEAD before this pass: `6424b2be3735dc2c0fb8f080f02a6ddff34f05f3`, tree clean.

## 1. Enumeration from source

* Path arms: 6 `read_file`, 7 `write_file`, 8 `remove`, 24 `READ_DIR`, 25
  `STAT`, 26 `CREATE_DIR`, 34/35 `read_at`/`write_at`, 36 `truncate`,
  37 `rename` resolve through `user_path`/`user_mutable_path` before any VFS
  call. In `posix.rs`, `sys::OPEN` calls `open()`, which polices the path with
  `user_path` (and the write policy) before `open_object` can create a
  descriptor; `sys::CHDIR` polices before reading metadata.
* Descriptor consumers: `read`, `write`, `lseek`, `fstat`, `readdir`, `fcntl`,
  `close`, `dup`/`dup2`/`dup3`, `poll`, `sendmsg`/`recvmsg` all resolve the
  number through `lookup()` (or the fd table, for close/dup). `lookup()` refuses
  a number that is not in the caller's own table, so a foreign number is
  `EBADF`.
* A restricted process cannot create an out-of-root descriptor: every path arm
  applies the policy, and it cannot `SANDBOX_SPAWN` or `SPAWNV` to make a peer.
  `fork` clones the descriptor table but also clones the policy, so it is not an
  escape.
* The boundary hole was in the *spawn* path, not in a syscall arm:
  `parse_spawn_request` adds descriptors 0-2 from the caller whenever the map
  omits them (`kernel/src/process/posix.rs`, "Descriptors 0-2 are inherited
  unless the map says otherwise"), and `apply_sandbox` installed the policy
  without inspecting them. A file the spawner had on stdout/stdin therefore
  became a descriptor inside the child's root, granted by nobody's map.

## 2. Fails-first: a restricted child read the spawner's redirected stdin

The supervisor opened `/tmp/ff-outside.txt` (outside the child's root) and
`dup2`'d it onto its own stdin immediately before `tiger_spawn_sandbox`, whose
map names only 3, 4 and 5. The child then `FSTAT`s descriptor 0. With the
remediation disabled:

```
ff-sandbox: child FAIL implicit-stdio-not-outside result=0 size=14
ff-sandbox: probe checks=44 denials=all
ff: FAIL ff-sandbox: status=1 ... output=[ff-sandbox: child FAIL implicit-stdio-not-outside ...]
ff: SUMMARY pass=11 fail=1
```

`size=14` is the outside file's content length: the restricted process stat'ed
a file outside its root through a descriptor it was never granted by the map.

## 3. Fix

`apply_sandbox` now inspects descriptors 0-2 of the child after installing the
policy. A `File`/`Dir` object outside the confined root is replaced by a console
object (`ConsoleIn` for 0, `ConsoleOut` for 1/2) and the old description is
released; pipes, sockets, consoles and files inside the root are untouched, and
descriptors named by the spawn map still behave exactly as before. Trusted
callers never enter `apply_sandbox`, so their behaviour is unchanged.

## 4. Post-fix transcripts

```
ff-sandbox: child FAIL descriptor-closed-...   (none; all three pass)
ff: PASS ff-sandbox
ff-sandbox: probe checks=45 denials=all
ff: SUMMARY pass=12 fail=0
exit=0
```

The added checks also cover the "not open at all" case: after the child closes
the brokered outside descriptor, `FSTAT`, `read` and `READDIR` on that number and
on a never-used number (42) both return `EBADF`, so a closed descriptor is
indistinguishable from an invalid one. The explicitly mapped broker descriptor
(fd 5) still reads the outside marker, because passing a descriptor is the
documented capability grant; the fix only removes *implicit* stdio.

## 5. Guard trigger

`descriptor_and_open_arms_gate_before_filesystem_state` asserts the 34/35 batch,
`open()`, `CHDIR`, and every descriptor consumer. With a metadata read inserted
into `open()` before `user_path`:

```
test descriptor_and_open_arms_gate_before_filesystem_state ... FAILED
panicked at xtask\tests\dispatch_guard.rs:230:9:
open() reads filesystem metadata before applying the path policy
test result: FAILED. 0 passed; 1 failed
```

Restored (`kernel/src/process/posix.rs` byte-identical, `git diff` empty):
`test result: ok. 6 passed; 0 failed`.

## 6. Limitations

* The leak needs the **trusted spawner** to hold a file on stdio; a compromised
  restricted process cannot cause it. Severity is therefore medium: it silently
  widened a sandbox with the spawner's file, not a self-service escape.
* Only `File`/`Dir` objects on 0-2 are replaced. A pipe or socket on stdio is
  still inherited, which is intended (console/log plumbing).
* Descriptor consumers check *table membership*, not the path policy at use
  time. That is deliberate: a mapped descriptor is a grant, and re-policing it
  at use would break the broker model the suite exercises at fd 5. Unknown future
  sources of descriptors must go through `build_fd_table`, which is where the
  policy boundary now lives.
* `SCM_RIGHTS` descriptor passing and `dup` of a descriptor that predates a
  policy change were not exercised in-guest; no live process ever changes
  policy today (`apply_sandbox` runs only at spawn), so the second case is
  unreachable in this tree.
