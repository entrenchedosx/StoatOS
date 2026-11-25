# SCM_RIGHTS: descriptor laundering into a restricted receiver

HEAD before this pass: `c31f3f967a0a90b4f00c57c9a1371457439107e2`, tree clean.

## 1. Path enumeration

1. **Send.** `sockets.rs::sendmsg` parses the control buffer, rejects
   `SCM_CREDENTIALS` with `EOPNOTSUPP` and other types with `EINVAL`, and
   resolves each `SCM_RIGHTS` number against the **sender's** own fd table
   (unknown numbers are `EBADF`). The resulting `DescId`s go to
   `local::sendmsg`, which queue `PendingRights { at, empty, desc }` on the
   peer endpoint. No sandbox check is applied here — the sender already holds
   the descriptor.
2. **Transport.** `local.rs` keeps the queue in `Endpoint.rights` and pops
   entries when the peer has consumed enough bytes (`delivery_due`). On close,
   queued descriptors are released (`drain_rights`), so an unread right cannot
   leak a reference.
3. **Receive/install.** `sockets.rs::recvmsg` calls `local::recvmsg`, which
   hands back the `DescId`s, then installs each with
   `tiger_fd::bind(files, table, desc, false)`. Before this pass nothing
   consulted the **receiver's** policy: a number that was valid in the sender's
   table became valid in the receiver's.
4. **Error path.** Descriptors exceeding the receiver's control buffer were
   already released and reported with `MSG_CTRUNC`; malformed control
   (`control == 0`, too short) yields capacity 0 and therefore the same
   truncation.

Cases:

| Case | Behaviour |
| --- | --- |
| (a) in-root descriptor from a sibling | policy permits it; installed normally |
| (b) out-of-root descriptor from a sibling | **before: installed and readable; after: dropped, `MSG_CTRUNC`, no number** |
| (c) oversized / truncated / zero-length control | released, `MSG_CTRUNC`; a denied descriptor now takes this identical path |
| (d) sender names an unowned/closed number | `EBADF` from the sender's table (`fdpass` covers this) |

## 2. Fails-first

Both processes are restricted to `/tmp/ffbox`. The sender was granted the
supervisor-opened `/tmp/ff-outside.txt` as fd 5 (the ordinary broker-map
grant), the receiver was not. With the policy check disabled:

```
rights-send: n=1 errno=0
ff-sandbox: rights-recv: n=1 errno=0 fd=5 fstat=0 size=14 ctrunc=0
ff-sandbox: FAIL restricted receiver refused outside descriptor (errno=22)
ff: SUMMARY pass=11 fail=1
exit=1
```

The receiver installed fd 5 and `FSTAT` reported the outside file's 14-byte
size; it never had a path grant for that file.

## 3. Fix

`sockets.rs::recvmsg` now checks each received descriptor against
`current_sandbox(s)` before `bind`: a `File`/`Dir` whose path the receiver's
policy does not permit is released uninstalled and sets the same `lost` flag
used for over-capacity batches, so the caller sees `MSG_CTRUNC` and no number.
Pipes, sockets, consoles and shared memory have no path and are unaffected;
trusted receivers (`current_sandbox` is `None`) are unchanged, as is the
deliberate fd-5 broker grant held by the sender.

## 4. Post-fix

```
ff: PASS ff-sandbox
ff-sandbox: rights-recv: n=1 errno=0 fd=-1 fstat=-9 size=0 ctrunc=1
ff: SUMMARY pass=12 fail=0
exit=0
```

`fd=-1` is the "no descriptor installed" value; `fstat=-9` is `EBADF` — the
same answer an invalid number gives — and `ctrunc=1` is the shared truncation
signal. All 45 pre-existing ff-sandbox checks (including the 41 path-oracle
checks) still pass.

## 4a. Positive case in the same invocation

The same sender now sends two descriptors to the same restricted sibling:
`brokered_inside` (`/tmp/ffbox/inside.txt`, inside the receiver's root) and
`brokered_outside`. One xtask run, `probe checks=45`, exit 0:

```
ff-sandbox: rights-report bytes=168 [rights-recv inside: n=1 errno=0 fd=5 fstat=0 size=69 read=31 data=broker-inside ctrunc=0|rights-recv outside: n=1 errno=0 fd=-1 fstat=-9 size=0 read=-1 data=- ctrunc=1|]
ff: PASS ff-sandbox
ff: SUMMARY pass=12 fail=0
```

The in-root descriptor is installed at fd 5, `FSTAT` succeeds, `read` returns
31 bytes beginning `broker-inside`, and `MSG_CTRUNC` is clear. The out-of-root
descriptor from the identical sender/receiver pair is dropped (`fd=-1`,
`fstat=-9`), with only the truncation flag set. The report is flattened to one
line because the runner's output capture is line based and would drop the
second record after an embedded newline.

## 5. Guard

`received_descriptors_are_checked_against_the_receivers_policy` requires
`recvmsg()` to consult `current_sandbox` and `permits_read` before
`tiger_fd::bind`, and to report a denial through `lost = true`. Disabling the
new check in the real code path:

```
test received_descriptors_are_checked_against_the_receivers_policy ... FAILED
panicked at xtask\tests\dispatch_guard.rs:256:10:
recvmsg() installs received descriptors without consulting the receiver's sandbox policy
test result: FAILED. 0 passed; 1 failed
```

Restored: `kernel/src/process/sockets.rs` matches the fixed file's SHA-256
(`sha256sum -c` OK) and the guard passes (`7 passed; 0 failed`).

## 6. Limitations

* Case (a) and case (b) are now both exercised in-guest by the same
  sender/receiver pair in one run; the in-root descriptor is the supervisor's
  broker handle for `/tmp/ffbox/inside.txt`, so its size includes earlier probe
  writes (69 bytes), and the receiver reads only the first 31 bytes.
* A denied descriptor and an over-capacity batch are indistinguishable by
  design; a receiver can still tell "nothing arrived" from "something was
  dropped" through the data byte, which is normal socket semantics.
* Sender-side parsing (`EOPNOTSUPP`/`EINVAL`, `EBADF`) is covered by the
  pre-existing `fdpass` program and was re-read, not re-fuzzed.
* The probe reports through a dedicated pipe, because a sandboxed child's
  inherited stdout is not visible to the runner.
