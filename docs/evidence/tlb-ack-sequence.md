# TIG-SEC-008 — TLB acknowledgement evidence

## Pre-fix acknowledgement test

`kernel/src/arch/smp.rs` sampled each AP's monotonic counter before sending an
IPI and accepted any later increase as acknowledgement:

```rust
before[index] = cpu.tlb_acks.load(Ordering::Acquire);
send_ipi(..., VECTOR_SMP_TLB);
// later
cpu.tlb_acks.load(Ordering::Acquire) > before[index]
```

The counter has no association with the page/sequence that was published.
`process::housekeeping()` calls `shootdown(0)` with interrupts enabled and can
be interrupted by the timer's `frames::reclaim_deferred()` shootdown, so a
previous IPI can acknowledge a newer barrier after the snapshot.

## Fix

`shootdown()` now takes a sequence from `TLB_SEQUENCE` and waits for:

```rust
cpu.tlb_seen.load(Ordering::Acquire) >= sequence
```

`on_tlb_ipi()` loads the sequence, performs `invlpg` plus the current-CR3 reload,
then publishes `tlb_seen = sequence` with release ordering. An earlier IPI can
no longer satisfy a later barrier. Frames remain deferred when a barrier times
out.

## Post-fix verification

Date: 2026-11-16

```text
TIGEROS_HW_ONLY=q35-smp2-user cargo xtask hardware --tcg --mem 1024
```

Result: `FOCUSED_RC=0`; `hardware gate: 1/1 variants passed`, including:

- AP startup/IPI acknowledgement
- four Ring 3 threads on multiple CPUs
- 600 concurrent page allocation/release rounds with no data errors
- process-group teardown under concurrent exits (40 child groups)
- `no kernel fault`

The exact preserved `q35-smp2-user` RIP=0x10 failure was not reproduced against
the old acknowledgement code: five consecutive old-code focused boots passed
(`OLD_ACK_RUN_1..5 RC=0`) with no kernel fault. This is therefore recorded as a
confirmed source-level correctness defect and fixed, not as the proven cause of
TIG-SEC-007.
