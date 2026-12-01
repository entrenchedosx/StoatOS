# StoatOS identity migration

The starting revision is `c975c83eb4cecf58997fae7568a2adb69c46c83b`. The workspace version is 3.1.0. The local branch already contained three unpublished commits. The migration keeps those commits and the existing syscall ABI.

| Surface | StoatOS conventions and compatibility work |
| --- | --- |
| Cargo and native source | `stoat-*` crate and executable names, `stoat_*` modules and C entry points, `Stoat*` types, and `STOAT_*` constants and build variables. The kernel and userspace stay separate. |
| Desktop and applications | StoatGlass, Stoat Apps, StoatBrowser, StoatCode, StoatSheet, StoatWin, StoatDev and StoatMC. Launcher and window labels use short application names where appropriate. |
| SDK and ports | `stoat/` headers, branded native target triples and SDK artifacts. Audit the ELF interpreter, auxiliary vector, shared object names, C symbols and target-specific patches separately from source names. |
| Data disk | Audit the persistent home, browser profile, desktop settings, pins, package records and package data as separate on-disk interfaces. Check disk headers and the virtio disk selector independently of diagnostic labels. |
| Packages | StoatPKG uses the signed catalogue and publisher trust store. Audit the archive magic, signature domains, catalogue schema, filenames, manifest fields and package IDs before changing any of them. |
| Boot and release | Limine menu and artifact names, EFI volume label, kernel banner, installer, release metadata and local build paths. Preserve prior writable disk images. |
| Repository | The intended GitHub repositories are `entrenchedosx/StoatOS` and `entrenchedosx/StoatPackages`. Both were unresolved during inventory. The existing repositories were accessible. Remote changes require explicit authorization. |
| Provenance | Keep the MIT copyright notice, historical screenshots and validation evidence, the archived port diff, and the vendored Horizon source contents. The source verifier continues to check the recorded checksums. |

The inventory covers tracked filenames, textual identifiers and binary strings. The detailed local inventory is in `build/identity-inventory.txt`. The root OS had no tracked GitHub Actions. The workflows in the vendored Horizon source belong to that upstream project.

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
- StoatInstaller wrote a disposable disk and verified the image byte for byte. Both subsequent boots read the installer marker. The first combined gate's legacy-disk assertion waited for successful output from the built-in `cat`, which logs errors only. The corrected `cargo xtask migration-test --tcg` passed both boots with the migrated clock setting and verified the document's bytes after shutdown.
- StoatForge passed all 47 guest checks at 512 MiB. It exercised signed package install, in-guest compilation and debugging, the C GUI SDK and a reboot of the same writable disk.
- The vendored source verifier checked all 5,569 recorded files. The source and artifact audit passed on the StoatForge image and signed ENT package. Historical disk images and scratch outputs remain separate from those verified artifacts.
