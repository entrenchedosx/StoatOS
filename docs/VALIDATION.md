# Executed validation - 6 November 2026

These are actual local runs, not proposed tests. QEMU 11.1 with bundled OVMF
executed the built x86-64 images on Windows. Automated keyboard/mouse input
entered through emulated PS/2 devices; QMP used anonymous child pipes.

## Completed matrix

| Command | Actual backend | Boots | Checks | Result |
| --- | --- | --- | --- | --- |
| cargo xtask smoke --tcg | TCG, debug, 512 MiB | 2 | 94 | all pass |
| cargo xtask smoke --release --tcg --mem 128 | TCG, release, 128 MiB | 2 | 94 | all pass |
| cargo xtask smoke | TCG fallback, debug, 512 MiB | 2 | 94 | all pass |
| cargo xtask smoke --tcg --reboot | TCG, debug, 512 MiB | 2 | 94 | all pass |
| cargo xtask smoke --tcg --fault pagefault | TCG, debug, 512 MiB | 1 | 8 | all pass |
| cargo xtask smoke --tcg --fault stack-overflow | TCG, debug, 512 MiB | 1 | 8 | all pass |
| cargo xtask smoke --tcg --fault oom | TCG, debug, 512 MiB | 1 | 8 | all pass |

This matrix totals **400 checks across 11 complete QEMU boots**, with no
failed checks. The auto-accelerator command attempted WHPX, which was denied
with 0x80070005, then successfully used TCG. This is not current WHPX validation.

A final post-lint normal debug TCG smoke repeated all **94 checks over two more
complete boots**, again passing. Total executed matrix plus final verification:
**494 checks across 13 QEMU boots**. Both final normal boot images were rebuilt;
neither has a fault-injection feature enabled. Each is 69,206,016 bytes.

Host cargo test completed **205 tests**: ELF 8, graphics 60, input 28, utility
68, VFS 33, xtask 8. All passed. Strict Clippy also passed for host default
members/all targets and for the freestanding kernel:

```text
cargo clippy --all-targets -- -D warnings
cargo clippy --package tiger-kernel --target x86_64-unknown-none -- -D warnings
```

The host filesystem produces benign Cargo incremental-cache hardlink warnings;
no Rust source lint is suppressed to obtain these results.

## What the integration checks establish

* Separate low-address Rust ELF programs execute at CS 0x23 with distinct CR3s.
* Two workers busy-loop for 350 ms without requesting yield/sleep, each receiving
  29 timer preemptions in the representative debug run. Both preserve distinct
  x87 and XMM15 sentinels, finish, sleep, wake and exit successfully.
* The assertion ELF exercises ABI calls, PID, stdout, invalid/null/supervisor/
  noncanonical/overflow/cross-page pointers, read-only output, allocation/free,
  128 reuse/zeroing cycles, filesystem write/read/delete, sleep and child wait.
  A delayed WAIT still obtains status after its child's memory was reaped.
* Null read, supervisor read, text write and NX heap execution cause contained
  page faults. Disabled SYSCALL causes #UD; CLI at CPL3 causes #GP. Their parent
  receives the expected exit statuses while the desktop continues.
* Reaping returns exactly the recorded number of user/page-table frames.
* Original desktop typing, completion, redirection, mouse wheel, launcher,
  dragging/resizing/minimise/maximise/close, Files operations, Notes and Settings
  continue working. Notes undo/redo is checked through injected shortcuts.
* Terminal launches a new status ELF, sends stdin, the ELF publishes its echoed
  text through GUI_TEXT, the Processes window renders it, and kill terminates it.
* Notes writes a 71-byte document to persistent /home, the complete VM shuts
  down, a separate QEMU instance mounts the same disk and reopens the document.
  Both byte count and expected content fingerprint match. The second boot
  receives no instruction to recreate the saved document.
* Existing deliberate kernel page-fault, guard-stack overflow and OOM tests
  still render the real fatal screen with the expected report/backtrace.

Representative actual serial lines:

```text
process: ring3: entered pid=1 worker-a cs=0x23
process: ring3: entered pid=2 worker-b cs=0x23
user: pid=3 syscall-test: isolation probes PASS null write NX syscall privileged
selftest: preemption fairness: worker-a=29 worker-b=29
notes: saved /home/tiger/scratch.txt (71 bytes) hash=0x339978b64231ffe
```

After the complete second boot:

```text
notes: opened /home/tiger/scratch.txt (71 bytes) hash=0x339978b64231ffe
```

The screenshot also shows the reopened text beginning with TIGER. The
fingerprint is test evidence, not a claim of cryptographic collision resistance.

![Userspace process IPC in the desktop](images/processes.png)
![Notes document reopened after a complete reboot](images/persisted-notes.png)

## Reproducing and locating evidence

```text
cargo xtask doctor
cargo xtask test
cargo xtask users
cargo xtask image
cargo xtask image --release
cargo xtask data-image
cargo xtask run --tcg
cargo xtask smoke --tcg
```

Boot images are build/tigeros-debug.img and build/tigeros-release.img. Normal
run uses build/data.img, created only if absent. A different persistent disk
can be supplied with --data-image PATH. Smoke always uses its own test disk.

The full host transcript is build/validation/host-tests.log. Each matrix
configuration has results.txt, serial.log, applicable reboot-serial.log,
screenshots and the data image under build/validation/CONFIGURATION/. The
convenient build/screenshots and smoke logs are the latest run; archived
configuration evidence preserves earlier results. Only the named screenshots
in a result row are evidence for that scenario.

Final build transcript: build/validation/final-build.log. Image and ELF
fingerprints: build/validation/final-SHA256SUMS.txt. Final boot image SHA-256:

| Image | SHA-256 |
| --- | --- |
| tigeros-debug.img | 0b1d1ee6d31ef0e0c11789a891de9d54af20300d2b1c37d133bc86cf2de92326 |
| tigeros-release.img | 357c4b361498fe57110466ba6584be14aad856e85cd8770341ef364a8227a2db |

Userspace ELFs are under target/userspace/x86_64-unknown-none/debug/ and release/.
xtask packages all ten under /bin/*.elf inside each boot image's initramfs.
Release apps use ordinary optimized linking with LTO disabled to avoid a
precompiled-core code-model mismatch; kernel release fat LTO remains enabled.

## Checkpoint and limitations

The repository started clean at 0fc31b5. Source changes remain in the working
tree: the environment denies writing .git/index.lock, so staging/committing was
attempted but could not succeed. No commit or remote publication is claimed.
scripts/commit-verified.ps1 creates two logical commits from a normal shell
with Git write access. Exported source/documentation patches preserve the
checkpoint without changing repository metadata.

python scripts/package.py creates build/TigerOS-development.zip containing
the complete source snapshot, normal debug/release images, all ten native ELFs
in both profiles, the known smoke fixture's persistent disk, real evidence and
SHA-256 checksums. It includes new untracked source files in the patches and
reverse-checks the patches against the current tree. It does not package an
arbitrary normal-run user disk or modify Git metadata.

This remains an early single-CPU system: the original apps/compositor are
kernel components; graphical IPC is bounded text, not full window-server IPC.
stdin is nonblocking and stdout is logged. No permissions/TLS/dynamic linking,
arbitrary blocking kernel threads, general kernel-OOM containment, SMP or
physical hardware verification. Data format is native snapshot v1 with a
4 MiB archive cap. Interrupt-disabled synchronous I/O can delay responsiveness.
Normal reboot persistence is proven; arbitrary power-loss/crash consistency is
not claimed. See STATUS.md for more per-feature limits.
