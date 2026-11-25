# Ambient-disclosure syscalls and the dispatch guard: evidence

**Harness.** `cargo xtask firefox-foundation --tcg --mem 1024` boots the
TigerOS guest and runs `userland/programs/ff-sandbox.c`. A trusted supervisor
starts a restricted child with root `/tmp/ffbox`; the child issues the syscalls
under test, and the supervisor issues the same calls to prove trusted behaviour
is unchanged.

## 1. Classification (read from `kernel/src/process.rs` and `sockets.rs`)

| Syscall | Number | What it returns | Restricted authority | Verdict |
| --- | --- | --- | --- | --- |
| `PROCESS_INFO` | 27 | process table | filtered to the caller's own row | safe; guarded by `process_info_arm_scopes_the_table_to_the_caller` |
| `RANDOM_INFO` | 114 | entropy source/quality/counters | `/sys/random` is on the restricted read allowlist by design | safe; no key material or addresses |
| `SANDBOX_INFO` | 113 | caller's own policy, root, frames, threads | self only | safe |
| `cpu_index` | 118 | logical CPU of the calling thread | own execution context | safe; no other process or configuration data |
| `GETRANDOM` | 110 | CSPRNG bytes | required for any crypto in a renderer | safe |
| `SYSINFO` | 33 | version, uptime, memory **and framebuffer geometry** | version/uptime/memory are allowlisted; framebuffer is not | **LEAK, fixed as TIG-SEC-053** |
| `NET_INFO` | 88 | MAC/IP/gateway/resolver/counters | none | fixed earlier as TIG-SEC-052 |
| `RESOLVE` | 87 | DNS query | none | fixed earlier as TIG-SEC-051 |

## 2. Fails-first: SYSINFO report unfiltered

The child calls syscall 33 and fails if the text contains `Framebuffer:`,
`Channels:` or `write-combined`; the trusted supervisor requires that the string
is present for it. With the pre-fix unconditional composition:

```
ff: FAIL ff-sandbox: status=1 signal=0 spawn_errno=0 output=[ff-sandbox: child FAIL sysinfo-display-leak]
ff-sandbox: child FAIL sysinfo-display-leak
ff-sandbox: probe checks=32 denials=all
ff: SUMMARY pass=11 fail=1
```

This is the restricted child observing real framebuffer geometry and channel
layout through the aggregate call while `/sys/display` is outside its allowlist.

## 3. Fixed: SYSINFO scoped for restricted callers

The arm now appends `display_text()` only when `current_sandbox()` is `None`:

```
ff: PASS ff-sandbox
ff-sandbox: probe checks=33 denials=all
ff: SUMMARY pass=12 fail=0
exit=0
```

The extra probe is `sysinfo-scoped`; the supervisor's `trusted SYSINFO keeps the
display report` check also passed, so trusted tools still see the full report.

## 4. Structural dispatch guard

`xtask/tests/dispatch_guard.rs` reads the real dispatch sources at compile time
(`include_str!`) and fails when a `sockets::call` arm contains neither
`socket_id(` nor `network_permitted(`, apart from a small justified list
(`SOCKETPAIR` is AF_UNIX-only; `SENDMSG`/`RECVMSG`/`POLL` resolve descriptors in
their helpers). It also asserts the SYSINFO and PROCESS_INFO arms keep their
scoping.

Demonstration: the `network_permitted()` call was temporarily removed from the
`NET_INFO` arm.

```
test every_socket_arm_requires_a_descriptor_or_network_authority ... FAILED
panicked at xtask\tests\dispatch_guard.rs:85:5:
socket dispatch arms reach the network or compose network configuration without a descriptor or network_permitted(): ["NET_INFO"].
test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out
```

With the call restored:

```
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

## 5. Limitations

* The guard is textual over the dispatch source; it proves the shape of the code
  (a descriptor lookup or the shared predicate appears in the arm), not that the
  predicate's implementation is correct. The in-guest probes cover behaviour.
* `SYSINFO` is scoped by trusted-versus-restricted, not by field. A future
  caller that legitimately needs one display field should get a scoped ABI.
* `RANDOM_INFO` is treated as safe because `/sys/random` is deliberately on the
  restricted read allowlist; if that policy ever changes, this classification
  must change with it.
