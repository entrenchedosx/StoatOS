# StoatOS identity migration

> Records the 3.1.0 identity migration. Gate counts and sizes below describe that tree at
> migration time; current results are in [VALIDATION.md](VALIDATION.md).

The starting revision is `c975c83eb4cecf58997fae7568a2adb69c46c83b`. The workspace version is 3.1.0. The local branch already contained three unpublished commits. The migration keeps those commits and the existing syscall ABI.

| Surface | StoatOS conventions and compatibility work |
| --- | --- |
| Cargo and native source | `stoat-kernel`, `stoat-userspace` and the `stoat-` crates `client-apps`, `elf`, `fd`, `game`, `gfx`, `input`, `pkg`, `protocol`, `rt`, `text`, `ui`, `util` and `vfs`. Rust modules and C entry points use `stoat_`, types use `Stoat`, and constants and build variables use `STOAT_`. |
| Desktop and applications | StoatGlass, Stoat Apps, StoatBrowser, StoatCode, StoatSheet, StoatWin, StoatDev and StoatMC. Launcher and window labels use short application names where appropriate. |
| SDK and ports | `stoat/` headers, `x86_64-unknown-stoatos`, branded toolchain archives and `/lib/ld-stoatos.so`. ABI numbers stay fixed, and the loader accepts the previous interpreter name. |
| Data disk | `/home/stoat`, `.stoat-browser`, `.stoatwin`, `.cache/stoatpkg` and `stoat-desktop.conf`. The default home and existing user data move through the persistent filesystem's atomic rename. Disk headers and the virtio disk selector accept their previous identifiers. |
| Packages | `.sapp`, `STOATAPP`, `stoatpkg-index` and the StoatPackages repository. Existing archive and index signatures are verified against the original domain when the legacy reader identifies their format. |
| Boot and release | Limine menu and artifact names, EFI volume label, kernel banner, installer, release metadata and local build paths. Preserve prior writable disk images. |
| Repository | The intended GitHub repositories are `entrenchedosx/StoatOS` and `entrenchedosx/StoatPackages`. Both were unresolved during inventory. The existing repositories were accessible. Remote changes require explicit authorization. |
| Provenance | Keep the MIT copyright notice, historical screenshots and validation evidence, the archived port diff, and the vendored Horizon source contents. The source verifier continues to check the recorded checksums. |

The inventory covers tracked filenames, textual identifiers and binary strings. The first-party branding workflow now runs on pull requests and pushes. The workflows in the vendored Horizon source belong to that upstream project.

## Progress

- Inventory completed for the OS workspace and its vendored source, boot assets, package pipeline and regression entry points.
- Migrated the first-party workspace, executable names, C SDK, toolchain patches, app manifests, build tooling and boot menu. Moved the vendored tree to `horizon-source` byte for byte, including local profile and build directories already in that tree.
- Kept the 3.1.0 workspace version and ABI 1.21. Added legacy readers for disk headers, the ELF interpreter, file-transfer payloads, dock pins, project manifests and signed packages and catalogues.
- Added the StoatGlass appearance, original vector mark and icon treatments. The Settings light switch, wallpaper selection, effects and accent apply through the existing settings channel and persist on a writable home volume.

## Existing disks and packages

StoatOS opens the existing writable disk and uses its filesystem's atomic rename to move the old default home. It then moves the known browser, package cache, Windows state and desktop configuration paths. If a destination exists, migration pauses and writes a storage diagnostic. Both copies stay accessible under `/home`. A retry resumes from the last committed rename. Keep a copy of the original disk when backward boot compatibility with the older kernel matters.

Current packages use `.sapp`, the new archive marker and a new signature domain. The installer still verifies imports in the previous domain against the configured public keys. An installed legacy package retains its signed identity and bytes, including its recorded package ID and display name. A newly signed build from its publisher is required to replace that identity. Existing native applications that request the previous ELF interpreter are routed to the current trusted interpreter. Applications that encode the old home path or call renamed private library symbols may require rebuilding.

The intended public software repositories were unavailable at migration time. Local packages and existing trusted imports work without publishing a repository. The installer still uses a single demonstration account. User-created accounts, downloadable themes and UI scaling are separate work.

## Verification ledger

- The host suite reported 796 passing results. The migration tests cover conflicting destinations, interrupted COW writes and the original signature domain.
- The initial QEMU screenshot tour passed 18 checks at 256 MiB. It verified Ring 3 applications, syscall validation, process isolation and the persistent data mount. The 1280×800 desktop reached its first presented frame at 0.81 s on the guest kernel clock.
- The refreshed 512 MiB tour passed all 22 checks and captured both appearance modes, Browser and Stoat Apps. Visual review prompted the shared light-mode button contrast fix and a change to the tour so it stays below the simultaneous-window limit.
- `cargo xtask install-test --tcg --mem 1024` passed all 55 checks. StoatInstaller wrote a disposable disk and verified the image byte for byte. Both subsequent boots read the installer marker. A separate legacy disk retained its document and clock settings across two boots. The standalone migration gate also passed after the original test was corrected to verify file bytes directly.
- StoatForge passed all 47 guest checks at 512 MiB. It exercised signed package install, in-guest compilation and debugging, the C GUI SDK and a reboot of the same writable disk.
- The vendored source verifier checked all 5,569 recorded files. The source and artifact audit passed on the StoatForge image and signed ENT package. Historical disk images and scratch outputs remain separate from those verified artifacts.
- The package lifecycle passed 68 guest checks, including launcher discovery, signature rejection, Browser downloads of the signed catalogue and a package archive, catalogue replay refusal, a hash-checked upgrade and an installed application surviving reboot. The 128 MiB boot-memory gate passed all seven cases using the original memory limits.
- The cross-window desktop gate passed 116 checks at 512 MiB. It exercised keyboard and pointer focus, file moves and copies, drag cancellation and persistence across reboot.
- The first release build linked a 2,904 KiB initramfs, exceeding the 2,856 KiB limit. Applying the debug build's size optimisation to the shared applications reduced the stripped Terminal from 580 to 480 KiB and Browser from 2,500 to 2,184 KiB. The release image now builds at 66 MiB, with a 2,618 KiB initramfs and 5,651 KiB total boot payload.
- The 128 MiB release guest reached its first desktop frame at 0.539 s on the guest clock. The release image, kernel and decompressed initramfs passed the branding audit. The classic smoke run against this image passed 74 of 78 checks. Its failures covered the accent assertion, two Terminal stdin assertions and discovery of the Processes window.
- StoatWin passed all 50 Windows x64 PE checks, including keyboard and pointer input into its Win32 window fixture.
- The SMP gate passed all seven QEMU variants from one to eight vCPUs. The SMP userspace fixtures have their own image profile. The controller and boot cases use the smaller product image.
- Full Browser validation stopped before boot because its pinned native SpiderMonkey shell was missing from `build/ext/gecko-build/dist/bin/js`. The prior browser results in the validation history predate this migration.

## Release handoff

Use the workspace version for the release and its notes. `cargo xtask image --release` produces `build/stoatos-release.img` and a matching `build/stoatos-release-initramfs.tar`. Audit the image and the archive together to check compressed executable contents, then smoke-test the image in QEMU. The [screenshots](../README.md#what-works) record the guest desktop and installer.

The intended project description is “Independent x86-64 operating system with a Rust kernel and the StoatGlass desktop”. The repository carries the README, contribution guide, security policy and issue templates. The GitHub rename to `entrenchedosx/StoatOS` is done. Package publication through the maintainer signing pipeline is still open.
