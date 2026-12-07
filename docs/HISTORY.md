# Historical records

Current documents describe the current tree. This page records what was
deliberately retired and where the surviving historical evidence lives.

## Retired at `164dc24b` (Phase 80, 6 December 2026)

Seventeen superseded snapshots were removed from the working tree to keep one
current account of the system. Their full text remains in git history before
this commit; no code or build path referenced them.

| Retired document | Why | Current owner |
| --- | --- | --- |
| `DESIGN_0.6.md`, `DESIGN_0.6.1.md` … `DESIGN_0.6.6.md` | 0.6-era visual redesign notes, superseded by the shipped token system | [DESKTOP.md](DESKTOP.md), [LIQUID_GLASS.md](LIQUID_GLASS.md) |
| `PERFORMANCE_0.3.md`, `PERFORMANCE_0.7.md`, `PERFORMANCE_2_3.md` | measurements for releases that no longer describe the tree | [PERFORMANCE_BASELINE.md](PERFORMANCE_BASELINE.md), [STOATRENDER.md](STOATRENDER.md) |
| `DESKTOP_0.8.md`, `DESKTOP_2_2.md`, `DESKTOP_2_3.md` | old desktop and developer-experience records | [DESKTOP.md](DESKTOP.md), [ROADMAP.md](ROADMAP.md) |
| `HANDOFF_0.4.md` | 0.4 handoff snapshot | [STATUS.md](STATUS.md) |
| The frosted-glass implementation record | replaced by the current liquid-glass material system | [LIQUID_GLASS.md](LIQUID_GLASS.md) |
| `UX_COHERENCE.md` | wording/layout pass absorbed into the shipped design tokens | [DESKTOP.md](DESKTOP.md) |
| `FULL_CODEBASE_AUDIT.md` | whole-tree audit of an earlier revision | [FEATURE_COMPLETENESS.md](FEATURE_COMPLETENESS.md), [SECURITY_AUDIT.md](SECURITY_AUDIT.md) |

## Surviving historical evidence

These are intentionally kept because current claims cite them.

- [SECURITY_PHASE33.md](SECURITY_PHASE33.md), [SECURITY_PHASE35.md](SECURITY_PHASE35.md),
  [SECURITY_PHASE36.md](SECURITY_PHASE36.md) — security phase evidence and the
  attack-surface tables that later documents reference.
- [GENERAL_PURPOSE_OS.md](GENERAL_PURPOSE_OS.md) — the 3.1 hardware and
  general-purpose assessment that frames the mission.
- [RUNTIME_PHASE2.md](RUNTIME_PHASE2.md), [RUNTIME_PHASE2B.md](RUNTIME_PHASE2B.md) —
  native-runtime phase records for C/C++/Rust support.
- [IDENTITY_MIGRATION.md](IDENTITY_MIGRATION.md) — the identity change record and
  its compatibility exceptions.
- [evidence/](evidence/) — raw serial logs, screenshots, hashes and per-increment
  records, including the wallpaper and Files-thumbnail phases.
- [VALIDATION.md](VALIDATION.md) — current run record with the environment,
  gates and artifact hashes; [STATUS.md](STATUS.md) — current capability matrix.

## Using an old record

An old measurement or design note is provenance, not a present guarantee. When
it conflicts with [STATUS.md](STATUS.md), [ABI.md](ABI.md),
[DESKTOP_READINESS.md](DESKTOP_READINESS.md) or [LIQUID_GLASS.md](LIQUID_GLASS.md),
the current document wins. Re-run the named gate before quoting an old result as
current.
