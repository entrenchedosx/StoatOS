# Contributing to StoatOS

Use `cargo xtask doctor` to check host prerequisites. Run `cargo xtask test`
for portable code and the relevant QEMU command listed in `cargo xtask help`
for guest behavior. Keep changes to the syscall numbers, record layout and
storage formats explicit and covered by compatibility tests.

Run `python scripts/check_branding.py` before submitting an identity change. It
scans every live file name and content; the verbatim contents of immutable
records under `docs/evidence/` are exempt, and their names are still audited.
Keep archived screenshots and findings with their original provenance. See
[the migration record](docs/IDENTITY_MIGRATION.md) for compatibility exceptions.
