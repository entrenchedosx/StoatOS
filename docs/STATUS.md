# StoatOS status

**Purpose:** the authoritative capability record at the current tree. Feature
documents own implementation detail; [ABI.md](ABI.md) owns the syscall and
feature-bit contract; [VALIDATION.md](VALIDATION.md) owns how runs were executed.
This page answers one question: what does the OS actually do today, and what
proves it.

Current tree: `main`, 12 December 2026. Release **3.1.0**; userspace ABI **1.23**
(latest call: 138 `SET_WALLPAPER`).

## Status vocabulary

| Word | Meaning |
| --- | --- |
| **WORKING** | Implemented and exercised end to end by the named gate. |
| **PARTIAL** | Real implementation with the stated limits. |
| **NOT IMPLEMENTED** | No implementation; no placeholder UI is shipped. |
| **BLOCKED** | Needs a dependency, environment or design decision that is absent. |

Evidence is QEMU 11.1/OVMF with software emulation (TCG) on Windows unless a row
says otherwise. **No physical hardware, GPU, HiDPI or accelerated run is
verified.** "Guest" below means the real image was booted and driven through
emulated input, with the serial log and screenshots retained.

## Current state at a glance

| Area | State | What that means |
| --- | --- | --- |
| Boot and kernel | WORKING | UEFI/Limine boot, own x86-64 kernel, preemptive scheduling, demand paging, COW `fork`, signals subset, SMP acceptance workloads |
| Desktop shell | WORKING | Matte top bar, dock and launcher, one dock slot per pinned application, window focus/drag/resize/snap/minimise/maximise, Alt+Tab, clipboard, cross-window drag and drop, liquid-glass window bodies, reduced motion, light/dark appearance |
| Everyday apps | WORKING | Terminal, Files, Notes, Settings, System Information, Processes, StoatSheet, Image Viewer, PDF Reader, Browser, Apps; Calculator and Help ship as signed packages |
| Files | WORKING | Tabs, multi-select, rename, copy/cut/paste, Trash/restore, ZIP list/extract/create, associations, decoded PNG/JPEG/BMP thumbnails |
| Wallpaper | WORKING | Ten entries: Forest, Winter, Midnight, Dunes (procedural); Coast, Alpine, Rainforest, Meadow, Lagoon (photographic); plus the user's own picture when set |
| Packages | WORKING | Signed `.sapp` install/upgrade/uninstall, dependency metadata, publisher trust, Apps window, SDK build path |
| Networking | WORKING | IPv4, TCP client/listener, UDP, DNS, AF_UNIX, `poll`/`epoll`/`eventfd`; QEMU user-mode network |
| Browser | PARTIAL | Own HTML/CSS engine with a bounded JavaScript DOM, tabs, cookies, HTTPS, PNG/JPEG/GIF and CSS background images; not Firefox or Chromium |
| Windows compatibility | PARTIAL | StoatWin runs a tested Win32/PE subset with per-thread TEB/TLS; not a general Windows runtime |
| Installer | PARTIAL | Writes and verifies a complete image on a blank SATA disk; disposable QEMU disks only |
| Multi-user | NOT IMPLEMENTED | One session; no accounts, file ownership or per-user permissions |
| Physical hardware | BLOCKED | No physical boot has been performed |

## Platform and kernel

| Capability | State | Evidence / limits |
| --- | --- | --- |
| UEFI boot through Limine, higher-half kernel, GDT/TSS/IST/IDT, fatal-error screen | WORKING | boot self-tests and fault runs; no BIOS stage |
| Physical frames, kernel heap growth, boot-memory reclaim, W^X kernel image, guard pages | WORKING | boot self-tests; allocator exhaustion remains fatal |
| Preemptive round-robin scheduling, FPU state, kernel threads | WORKING | timer/preemption gates; only filesystem calls are handed to the worker |
| SMP AP startup, per-CPU state, shootdown quarantine | PARTIAL | acceptance workloads run on up to 8 vCPUs; ordinary apps and kernel workers stay on CPU 0 while the broader investigation is open |
| 128 TiB userspace, VMA table, demand paging, file mappings, shared memory | WORKING | `vmtest`, `mmaptest`, `cachetest`, `shmtest`; 256 VMAs, 16 GiB reservation, 64 MiB page cache |
| `fork` + COW, `execve`, wait/reap, capabilities, filesystem write policy | WORKING | `forktest`, `exectest`, `cap-test`; no `vfork`/`clone`, no multithreaded fork |
| Signals | PARTIAL | SEGV/ILL/FPE/TERM/INT/KILL/USR1-2/CHLD/PIPE, `SA_SIGINFO`, `sigaltstack`; no queued signals, `SIGSTOP`/`SIGCONT`, per-thread masks |
| ACPI discovery, PCI/PCIe, IOAPIC INTx, MSI-X (virtio-blk), USB xHCI HID | WORKING | `cargo xtask hardware`; no ACPI `_PRT`, AML, IOMMU or hot-plug |
| Power: ACPI S5 shut down, 8042 restart | WORKING | smoke and reboot runs |
| AHCI and NVMe | PARTIAL | read-only, polled, one port/namespace; no writes, flush or interrupt completion |
| Audio | PARTIAL | AC'97 output, mixer and mute proven with a generated tone; the browser decodes WAVE PCM; no system player, compressed codecs, capture or HDA/USB audio |

## Desktop shell

| Capability | State | Evidence / limits |
| --- | --- | --- |
| Launcher, search, dock, taskbar, desktop icons, notifications | WORKING | UX and interaction gates; no multiple monitors, HiDPI or GPU |
| Window focus, z-order, drag, resize, snapping, minimise/maximise, Alt+Tab, Alt+F4, Super+D | WORKING | driven through real pointer and keyboard events |
| Clipboard and cross-window file drag and drop | WORKING | text and typed file references; desktop-shortcut → Files drops are not implemented |
| Window glass, quality tiers, reduced motion, light/dark appearance, accent | WORKING | Screenshots and host token tests; the shell's top bar, dock and launcher are opaque, so only window bodies pay for a backdrop blur |
| Settings persistence (wallpaper, accent, clock, pointer speed, glass, icons) | WORKING | survives reboot through `stoat-desktop.conf` |
| Tooltips and cursor shapes | PARTIAL | implemented and partly pointer-tested; no QEMU assertion of every cursor sprite |
| One shared text-input control and log out/session management | NOT IMPLEMENTED | each app edits its own text; the launcher offers Shut down and Restart only |

## Applications

All product apps are isolated Ring 3 processes. The kernel-hosted `legacy-desktop`
build is a compatibility mode and is labelled as not isolated.

| App | State | Limits / evidence |
| --- | --- | --- |
| Terminal | WORKING | Programs, pipes, redirection, variables, `$?`, history, completion, `;`/`&&`/`||` lists, output selection with Ctrl+Shift+C; no job control, globbing or tty line discipline |
| Files | WORKING | Tabs, multi-select, rename, copy/cut/paste, Trash/restore, ZIP list/extract/create, properties, associations, decoded picture thumbnails; no modification-time sort, tab persistence or removable media |
| Notes | WORKING | Selection, undo/redo by word, word wrap (Alt+Z), save/reopen, unsaved-edit guards |
| Settings | WORKING | Appearance, wallpaper picker with paging, clock format, pointer speed, glass tier, reduced motion, desktop icons; only controls with a real effect are shown |
| System Information / Processes | WORKING | Live values parsed from `/sys`; end-process and child input; no invented CPU percentage |
| StoatSheet | WORKING | 200 x 26 grid, formulas (`SUM/AVERAGE/MIN/MAX`, references, arithmetic), CSV open/save, visible error cells; no charts, styling, multi-sheet, undo or XLSX |
| Image Viewer | WORKING | Real PNG, baseline and progressive JPEG and BMP; fit, 100%, zoom, previous/next, Set wallpaper; no GIF/WebP/APNG, EXIF-oriented JPEG or panning |
| PDF Reader | WORKING | Real PDF parse and render: text, paths, JPEG/Flate images, pages, scroll, fit/zoom, explicit errors; bounded subset, no encryption, forms, JavaScript or arbitrary fonts |
| Stoat Browser | PARTIAL | HTML/CSS, flex/grid, custom properties, animations/transitions, inline SVG, forms, cookies, tabs, bookmarks, HTTPS, PNG/JPEG/GIF and CSS background images, bounded JavaScript with DOM/events/fetch/timers/modules/WebSocket, WAVE audio media and a software WebGL 1 subset; no IndexedDB, service workers, video codecs, MSE, full WebGL or complete modern-site compatibility |
| Calculator, Help, About, Code | PARTIAL | Ship as signed packages provisioned on first boot; Calculator and Help have no dedicated final-tree guest gate, and Code is not asserted by an editing gate |
| StoatWin | PARTIAL | Tested Win32/PE subset: windows, GDI text/rect, per-thread TEB/TLS, threads; no CRT, process creation or general Win32 |

## Files, storage and media

| Capability | State | Evidence / limits |
| --- | --- | --- |
| VFS, mount table, initramfs, `/sys`, 32 MiB RAM fs | WORKING | host tests and guest runs |
| Persistent `/home` on Stoat COW FS v2 | WORKING | files, settings and pictures survive shutdown and a new boot |
| virtio-blk (I/O, FLUSH, timeout/reset/retry, MSI-X/INTx) | WORKING | one queue, QEMU only |
| Picture thumbnails in Files | WORKING | 28 x 22 PNG/JPEG/BMP rows through the shared bounded decoder; 48-entry per-window cache, 16 MiB source limit, cached failures |
| Modification-time sorting | NOT IMPLEMENTED | `DirEntry` carries no timestamp |
| Removable-media mount/unmount and hot-plug | NOT IMPLEMENTED | one data volume; no USB mass storage, foreign filesystem reader, VFS unmount or PCI/ACPI hot-plug |
| Host-interoperable filesystem, crash/power-loss guarantees | NOT IMPLEMENTED | native COW format; normal reboot persistence proven, torn-sector guarantees not claimed |
| Music and video playback | NOT IMPLEMENTED | audio output path exists; no decoders or player |
| Screenshot utility | NOT IMPLEMENTED | no in-OS capture or save UI |

## Packages, networking and security

| Capability | State | Evidence / limits |
| --- | --- | --- |
| Signed `.sapp` install/upgrade/uninstall, transactional recovery, dependency metadata | WORKING | `cargo xtask apps`; no per-app capabilities |
| Package catalogue | PARTIAL | Signed repository index and in-image staged packages; no consumer update channel, rollback policy or revocation list |
| SDK: `new-app`, `app-build`, `app-package`, `app-run` | WORKING | external Cargo packages build outside the workspace |
| IPv4, TCP, UDP, DNS, AF_UNIX, `poll`/`epoll`/`eventfd`, `SCM_RIGHTS` | WORKING | `nettest`, `dnstest`, `listentest`, `unixsockettest`; no IPv6, DHCP renewal beyond the boot lease or connection retry policy |
| Sandbox process classes, descriptor policy, path-oracle guard, shared-memory isolation | WORKING | `firefox-foundation`, `shmiso`; frame/thread/tree quotas enforced |
| SMEP/SMAP, NX/W^X, kernel section permissions, stack guards | WORKING | CPUID-gated and guest-checked |
| Package signatures (ECDSA P-256/SHA-256) and publisher trust | WORKING | unsigned, tampered and untrusted packages are refused |
| ASLR/KASLR, stack canaries, RELRO, Secure Boot/measured boot | NOT IMPLEMENTED | PIE image-base bias only; C builds use `-fno-stack-protector -z norelro` |
| Browser origin isolation | PARTIAL | fetch/XHR are CORS-checked and deny by default; there is one content process per document, not per origin, so a compromised helper is not contained per site |
| Firefox/Gecko, Chromium or any third-party browser engine | BLOCKED | prerequisites documented in [FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md) and [BROWSER_PORT.md](BROWSER_PORT.md) |
| Linux binary compatibility | NOT IMPLEMENTED | not a project goal |

## Known limits

- **QEMU only.** No physical-hardware boot, GPU acceleration, HiDPI or multiple
  monitors. Validation is TCG; WHPX is unavailable on the build host.
- **One user.** No accounts, ownership, per-user permissions or multi-session
  login. Recovery and custom partitioning do not exist.
- **Fixed desktop.** 1280 x 800 default; 1024 x 768 also passes the smoke
  scenario. Runtime mode changes and other resolutions are untested.
- **Bounded document and image support.** PDF is a deliberate subset and reads
  baseline JPEG only; the Image Viewer reads baseline and progressive JPEG; PNG
  is 8-bit non-interlaced; BMP is uncompressed 24/32-bit.
- **Bounded web support.** The project browser is not a modern-site guarantee.
  It checks CORS on script requests but does not block mixed content.
- **No crash-consistency claim.** Normal reboot persistence is proven; power-loss
  and torn-sector behaviour is not.
- **Legacy build differs.** `--legacy` runs kernel-hosted apps without isolation;
  it is a compatibility mode, not the product desktop.

Open work is ordered in [ROADMAP.md](ROADMAP.md); the consumer-desktop acceptance
record is [DESKTOP_READINESS.md](DESKTOP_READINESS.md), and the per-feature
inventory is [FEATURE_COMPLETENESS.md](FEATURE_COMPLETENESS.md).

## Verification at this tree

| Gate | Result | Evidence |
| --- | --- | --- |
| `cargo xtask build` | PASS | kernel ELF |
| `cargo xtask test` (host) | **875 passed, 0 failed**, 29 suites | `build/final-tests3.log` |
| `cargo xtask ux --tcg --mem 1024` | **414 checks, 0 failed, 0 blocked**, including the second boot | `build/final-ux.log`, run `debug-tcg-1024m-ux-disk128m-run11` |
| `cargo xtask glasscheck --tcg --mem 1024` | **240 comparisons, 0 mismatches** | `build/glasscheck-final4.log` |
| `cargo xtask apps --tcg --mem 1024` | **68 checks, 0 failed** | `build/final-apps.log` |
| `cargo xtask smoke --tcg --mem 1024` | **101 checks, 0 failed**, legacy desktop | `build/final-smoke.log` |
| `cargo xtask shots --tcg --mem 1024` | **44 checks, 0 failed** | `build/final-shots2.log`, run `debug-tcg-1024m-shots-disk128m-run13` |
| `cargo xtask install-test --tcg --mem 1024` | **55 checks, 0 failed**, including legacy-home migration | `build/final-installer4.log`, run `installer-debug-tcg-1024m-run2-run3-run4-run5-run6` |
| `cargo xtask image` | PASS | `build/final-image.log` |
| `cargo fmt --all -- --check` | PASS | no diff |
| `python scripts/check_branding.py` | **PASS**, 0 findings in 7,427 files | Audits every live file name and content; contents under `docs/evidence/` are exempt as immutable provenance, while those names are still checked |

Boot artifacts from the validated image:

| Artifact | Size |
| --- | --- |
| Boot ELF | 3,137,400 bytes |
| initramfs | 1,585,152 bytes (1,548 KiB) |
| `MODULE_BUDGET_KIB` | 2,856 KiB, unchanged (1,308 KiB headroom) |
| Boot payload | 4,611 KiB |
| Disk image | 66 MiB |

The branding exemption is narrow: retained evidence is not rewritten, and a
deliberate old-name occurrence in a live file still fails the audit.

The UX gate drives the real Pictures folder through Files and asserts the
thumbnail log for PNG, JPEG, BMP and corrupt/unsupported files, then opens those
files in the Image Viewer. It also covers Terminal, Notes, the PDF reader,
StoatSheet, window management and settings across two boots. The serial log and
screenshots are retained in the run directory named above.

Reproduce the current snapshot:

```bash
cargo xtask build
cargo xtask test
cargo xtask image
cargo xtask ux --tcg --mem 1024
cargo xtask apps --tcg --mem 1024
cargo xtask glasscheck --tcg --mem 1024
```

Passing gates prove only the configuration they ran in. Host compilation is not
guest behaviour, and a boot without the named scenario is not evidence for that
scenario. Per-area gates are listed in [VALIDATION.md](VALIDATION.md) and the
feature documents; historical phase narratives remain in git history and
`docs/evidence/`.

## Document ownership

| Claim | Owner |
| --- | --- |
| Syscalls, feature bits, compatibility guarantees | [ABI.md](ABI.md) |
| Kernel and system structure | [ARCHITECTURE.md](ARCHITECTURE.md), [ARCHITECTURE_HARDENING.md](ARCHITECTURE_HARDENING.md) |
| Security model and findings | [SECURITY_AUDIT.md](SECURITY_AUDIT.md), [ADVERSARIAL_SECURITY.md](ADVERSARIAL_SECURITY.md), [SECURITY_PHASE33.md](SECURITY_PHASE33.md) |
| Boot memory and image sizes | [BOOT_MEMORY.md](BOOT_MEMORY.md) |
| Storage, networking, audio | [STORAGE.md](STORAGE.md), [NETWORKING.md](NETWORKING.md), [AUDIO.md](AUDIO.md) |
| Desktop, apps, packages, browser, StoatWin | [DESKTOP.md](DESKTOP.md), [APPS.md](APPS.md), [BROWSER.md](BROWSER.md), [STOATWIN.md](STOATWIN.md) |
| Executed runs and configurations | [VALIDATION.md](VALIDATION.md) |
