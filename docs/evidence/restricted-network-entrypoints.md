# Restricted-process network entry points: fails-first evidence

**Scope.** TIG-SEC-051 (`RESOLVE`) and TIG-SEC-052 (`NET_INFO`). Both syscalls
reach the network or reveal network configuration without an `AF_INET`
descriptor, so both must consult the same sandbox predicate as `SOCKET`.

**Harness.** `userland/programs/ff-sandbox.c` starts a restricted child with
`tiger_spawn_sandbox()` and the root `/tmp/ffbox`. The child calls `RESOLVE`
directly and `NET_INFO` directly; the trusted supervisor then calls both itself
to prove the policy confines restricted processes rather than disabling the
interface.

## 1. Fails-first: guards removed

The two guards in `kernel/src/process/sockets.rs` were temporarily changed to
`if false && !network_permitted(s, leader)` and the suite was rebuilt and run:

```
cargo xtask firefox-foundation --tcg --mem 1024
```

Guest output (`build/ff-failfirst.log`, `build/firefox-foundation/serial.log`):

```
ff: PASS ff-ipc
ff: FAIL ff-sandbox: status=1 signal=0 spawn_errno=0 output=[ff-sandbox: child FAIL net-resolve result=0]
ff-sandbox: child FAIL net-resolve result=0
ff-sandbox: child FAIL net-info result=-34
ff-sandbox: probe checks=30 denials=all
ff: SUMMARY pass=11 fail=1
```

Interpretation: with the policy bypassed, a process that holds no socket and no
broker descriptor completed a DNS resolution (`result=0`) and reached the
interface report. `NET_INFO` returned `-34` (`ERANGE`) only because the probe's
256-byte buffer is smaller than the report; it was not denied with `EACCES`,
which is the property under test. The supervisor recorded
`ff: FAIL ff-sandbox` and the process exited 1, so the new assertions are
meaningful.

## 2. Fixed: guards present

The guards were restored to `if !network_permitted(s, leader)` and the identical
command was run (`build/ff-fixed.log`, `build/firefox-foundation/serial.log`):

```
ff: PASS ff-sandbox
ff-sandbox: probe checks=32 denials=all
ff: SUMMARY pass=12 fail=0
exit=0
```

The probe count rose from 30 to 32 because the two new assertions now pass.
`ff-sandbox PASS` requires zero child `FAIL` lines, a zero exit status from the
restricted child, and zero supervisor `require()` failures, which includes the
trusted-path checks (`trusted NET_INFO still works` and `trusted RESOLVE is not
policy-denied`).

## 3. Limitations

* The run uses QEMU TCG (no hardware acceleration) on the host; timing
  measurements vary but the security assertions are boolean.
* The fails-first run demonstrates the bypass at the syscall-visible level, not
  a live exfiltration to a real resolver.
* `NET_INFO` is all-or-nothing. A future broker that needs one field must get a
  scoped ABI rather than a policy relaxation.
