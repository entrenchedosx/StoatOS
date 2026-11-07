# Tests

TigerOS has no `tests/` crate of its own; testing is layered so each kind of bug is caught
by the cheapest layer that can see it. All commands are run from the repository root.

| Layer | Command | What it covers | Where the tests live |
| --- | --- | --- | --- |
| Host unit tests | `cargo xtask test` | pure logic: geometry, blending, shapes, fonts, shadows, pixel formats, PS/2 and keymap decoding, VFS, tar, text buffer, line editor, command parser, scroll maths, ACPI parsing, GPT/FAT image building | `#[cfg(test)]` modules inside `crates/*` and `xtask/` |
| Boot-time self-tests | runs on every boot | exception handling, frame allocator, page mapper, W^X permissions, guard pages, heap growth and leaks, timer | `kernel/src/memory/selftest.rs`, `kernel/src/main.rs` |
| End-to-end smoke | `cargo xtask smoke` | the real image in QEMU: keyboard/mouse through emulated PS/2, desktop and app behaviour, screenshots, ACPI power-off | `xtask/src/scenario.rs` |
| Fault injection | `cargo xtask smoke --fault pagefault` / `stack-overflow` / `oom` | fatal-error diagnostics, on-screen report, stack guard pages, allocation failure | `kernel/src/faults.rs`, `xtask/src/scenario.rs` |

Useful variants: `--release`, `--tcg` (force software emulation), `--mem <MiB>`.
The smoke test writes `build/smoke-serial.log` (kernel log) and `build/screenshots/*.png`.
It also launches genuine Ring 3 ELF programs, verifies preemption/fairness and
x87/XMM state, checks invalid syscall buffers and contained hostile execution,
then saves Notes, starts a second complete QEMU process with the same data disk,
and compares the reopened document's exact expected length/content hash.
QMP uses private process pipes rather than a TCP socket. Per-configuration
reports, serial logs and screenshots are retained in `build/validation/`.
See `docs/VALIDATION.md` for actual results and limitations.

Why there are no `cargo test` unit tests inside the kernel crate: it is a freestanding
`no_main` binary. Anything worth unit-testing was therefore placed in a portable crate; what
remains is hardware-facing and is covered by the self-tests and the smoke test.
