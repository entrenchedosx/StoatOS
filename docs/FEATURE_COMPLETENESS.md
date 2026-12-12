# StoatOS feature completeness inventory

Current release: **3.1.0**.

Status vocabulary (same meaning as [README.md](README.md#status-vocabulary)):

* **VERIFIED** — exercised end to end inside the guest (QEMU) by a named gate, and
  the gate's pass/fail is recorded.
* **FUNCTIONAL** — implemented and in use, but not proven end to end by a guest
  gate, or only by host unit tests.
* **PARTIAL** — works for the documented subset and refuses or omits the rest.
* **BROKEN** — reachable, but incorrect, crashing or dead.
* **MISSING** — not implemented.
* **BLOCKED** — cannot be completed in this environment (documented reason).

This page is a work list, not a second source of truth. [STATUS.md](STATUS.md) owns
the status claims and the exact evidence; every row here names the gate that
covers it. Where a row's status changed, the commit and evidence file are named.

Audit basis: `main`, 12 December 2026. Host compilation proves only that the code
builds; only the named guest gates prove behaviour in StoatOS. Physical-hardware
behaviour is unverified everywhere (QEMU/TCG only).

## 1. Kernel core

| Feature | Status | Missing requirements / limits | Priority | Evidence |
| --- | --- | --- | --- | --- |
| Higher-half kernel, GDT/TSS/IST/IDT, exception diagnostics, fatal-error screen | VERIFIED | framebuffer must be 32 bpp XRGB for the on-screen report | — | boot self-test, `cargo xtask smoke --fault` |
| Physical frame allocator, kernel heap growth, boot memory reclaim | VERIFIED | no NUMA/hotplug | — | boot self-test, `cargo xtask smoke02` |
| Own page tables, W^X kernel image, stack guard pages | VERIFIED | — | — | boot self-test |
| Preemptive round-robin scheduling, FPU state | VERIFIED | hardware scheduling latency unmeasured | — | `smoke02` |
| SMP AP startup, per-CPU state, shared run queue, shootdown quarantine | PARTIAL | ordinary apps and kernel workers stay on CPU 0; SMP corruption investigation still open; no per-CPU LAPIC timer, no IOMMU | P2 | `cargo xtask smp` 6/6, `smp-mem-test` |
| Kernel thread pool (six stacks, spawn/sleep/join/reuse) | VERIFIED | only file-system calls are handed off today | — | `cargo xtask firefox-foundation` |
| Timer: PIT tick with TSC fallback; RTC wall clock | FUNCTIONAL | TSC calibration accuracy on real hardware unmeasured; no LAPIC timer | P3 | serial log, host-tested selection |
| Interrupt routing: IOAPIC INTx, PIC fallback, MSI-X (virtio-blk) | PARTIAL | no ACPI `_PRT`, no shared IRQ chains, no other MSI-X user | P3 | `cargo xtask hardware` |
| ACPI discovery (RSDP/RSDT/XSDT/FADT/MADT/MCFG/HPET) | VERIFIED | no AML interpreter, no power management | — | `cargo xtask hardware` |
| Power: ACPI S5 shut down, 8042 restart | VERIFIED | triple-fault restart fallback never exercised | — | `cargo xtask smoke` |
| Process table (512 tasks, 128 leaders, 64 threads/process) | VERIFIED | no credentials or job control | — | `many-processes`, `exhaust-test` |
| `fork` + copy-on-write, `execve`, wait4 semantics, orphan reaping | VERIFIED | no `vfork`/`clone`, no multithreaded fork | — | `forktest`, `exectest`, `proc-lifecycle` |
| Signals (subset: SEGV/ILL/FPE/TERM/INT/KILL/USR1-2/CHLD/PIPE) and `SA_SIGINFO`/`sigaltstack` | PARTIAL | no queued signals, `SIGSTOP`/`SIGCONT`, `sigpending`/`sigsuspend`, per-thread masks; `SA_RESTART` accepted but inert | P2 | `sigtest`, `sigtest-unhandled` |
| Syscall entry, user buffer validation | VERIFIED | global syscall lock | — | `badptr`, `crashes-contained` |
| Fault containment for Ring 3 faults | PARTIAL | faults in kernel-hosted desktop/compositor/drivers, and kernel OOM, are fatal | P2 | `crashes-contained`, `gui-fault` |

## 2. Memory

| Feature | Status | Missing requirements / limits | Priority | Evidence |
| --- | --- | --- | --- | --- |
| 128 TiB userspace layout, VMA table, demand-paged anonymous memory | VERIFIED | 256 VMAs, 16 GiB reservation cap | — | `vmtest`, `mmaptest`, `lowmem` |
| Regular-file page cache and shared file mappings | VERIFIED | 64 MiB cache; path-keyed (no inode identity), so mapped paths refuse rename/unlink/truncate | P2 | `cachetest`, `mmaptest` |
| Named shared memory (`shm_open`/`shm_unlink`/`ftruncate`) | VERIFIED | 16 objects × 32 MiB (a fixed bound, so a restricted process can still exhaust it); cross-root isolation, creator-exit survival, name reuse, fork inheritance and attach/detach accounting proven by `shmiso` (TIG-SEC-058, §9) | — | `shmtest`, `shmiso` |
| `mmap`/`munmap`/`mprotect`/`msync`/`mremap` | VERIFIED | no `MREMAP_DONTUNMAP`, no shared remap | — | `mremaptest`, `vmtest` |
| `madvise` (`DONTNEED` releases pages) | PARTIAL | `MADV_FREE` refused rather than faked; no `MADV_HUGEPAGE`/`WILLNEED` | P3 | `firefox-foundation` |
| Shared-memory window surfaces | VERIFIED (single CPU) | refcount/flip protocol not re-validated with compositor and client on different CPUs; no cross-process surfaces | P2 | `surface-probe` in `smoke02` |
| ASLR/KASLR, stack canaries, RELRO | MISSING | PIE image-base bias only; C builds use `-fno-stack-protector -z norelro` | P3 | STATUS.md Phase 33 table |

## 3. Storage and file systems

| Feature | Status | Missing requirements / limits | Priority | Evidence |
| --- | --- | --- | --- | --- |
| VFS, mount table, RAM fs, initramfs, `/sys` | VERIFIED | RAM fs capped at 32 MiB | — | host tests, `smoke02` |
| Persistent `/home` on Stoat COW FS v2 | VERIFIED | native format; no host-compatible FS | — | `smoke02` (shutdown + reboot) |
| COW FS error handling (rollback, poisoning, corruption fallback) | FUNCTIONAL | host tests only; no hardware fault injection | P3 | host tests |
| Crash/power-loss consistency | MISSING | torn-sector and arbitrary power-loss guarantees not claimed | P3 | — |
| virtio-blk (I/O transport, FLUSH, timeout+reset+retry, MSI-X/INTx) | VERIFIED | one queue; QEMU only | P2 | `cargo xtask disk-fault`, `smoke02` |
| AHCI / NVMe read-only drivers | VERIFIED (read only) | polling completion, no writes/flush/interrupt path, one port/namespace | P2 | `cargo xtask hardware` (27/27 each) |
| Block-device registry and `/sys/block` | VERIFIED | metadata/diagnostics only | — | `cargo xtask hardware` |
| File descriptor table, pipes, redirection | VERIFIED | 128 fds/process, 64 pipes; no tty line discipline | — | `fdtest`, `fileio`, `pipeline` |

## 4. Networking

| Feature | Status | Missing requirements / limits | Priority | Evidence |
| --- | --- | --- | --- | --- |
| IPv4, TCP client/listener, UDP, `poll`-based readiness | VERIFIED | single device, QEMU user-mode network | P2 | `cargo xtask nettest`, `listentest` |
| DNS resolution, `/etc/resolv.conf`-style configuration | VERIFIED | no IPv6, no DHCP client renewal logic beyond boot lease | P2 | `cargo xtask dnstest` |
| AF_UNIX sockets, `socketpair`, `connect`/`accept`/EOF | VERIFIED | no `SCM_CREDENTIALS`; ids are per-boot | — | `unixsockettest`, `fdpass` |
| `sendmsg`/`recvmsg` with `SCM_RIGHTS` | VERIFIED | receiver policy checked since TIG-SEC-057 | — | `cargo xtask firefox-foundation` |
| TLS/HTTPS in Stoat Browser (own rustls stack) | VERIFIED | not Mozilla NSS TLS; no TLS 1.3 for the NSS fixture | P3 | `cargo xtask browser` (172 checks) |
| IPv6, DHCP renew, connection retry policy | MISSING | — | P3 | — |

## 5. POSIX / libc / runtime

| Feature | Status | Missing requirements / limits | Priority | Evidence |
| --- | --- | --- | --- | --- |
| C library (files, pipes, fork/exec, signals, mmap, sockets, pthreads) | PARTIAL | not ISO C or POSIX conformant: no locales, wide-character formatting, C11 threads, full libm, semaphores | P2 | `cargo xtask ctest` |
| `pthread_*`, `sem_*`, thread-safe `malloc`/stdio | VERIFIED (single CPU) | no cancellation, no process-shared objects, not re-validated under SMP | P2 | `pthreads` |
| Dynamic linking (`PT_INTERP`, `DT_NEEDED`, `dlopen` in prelinked programs) | VERIFIED | no `PT_TLS` libraries, no IFUNC/symbol versioning | P3 | `dlphase`, `cargo xtask firefox-runtime` |
| `poll`/`epoll`/`eventfd`/`timerfd` | VERIFIED | level- and edge-triggered; 128 registrations/set | — | `iowait`, `timerfdtest` |
| `select(2)` over `poll` | VERIFIED (this pass) | no `pselect`; epoll and shm descriptors are not selectable (the kernel reports `POLLNVAL` for them) | — | `selecttest` in `cargo xtask ctest`; two POSIX defects fixed — see §10 |
| `select`/`alarm`, `pselect`, `select` with a signal mask | MISSING (`pselect`/`alarm`) | `alarm` has no timer signal to deliver | P3 | POSIX_COMPATIBILITY.md |
| C++20 runtime (libc++, exceptions, RTTI, `std::optional`/`variant`) | VERIFIED | no `<filesystem>`, `random_device`, static linking only | P3 | `cxxrt`, `cargo xtask firefox-runtime` |
| Rust `std` | MISSING | only `stoat-rt`, `stoat-game` and `stoat-ui` | P4 | STOATMC_COMPATIBILITY.md |
| Linux binary compatibility | MISSING | not a goal | — | — |

## 6. Desktop and applications

| Feature | Status | Missing requirements / limits | Priority | Evidence |
| --- | --- | --- | --- | --- |
| StoatGlass window manager (focus, z-order, drag, resize, snap, Alt+Tab, Alt+F4, Super+D) | VERIFIED | no multiple monitors, HiDPI or GPU | P2 | `cargo xtask ux` (414/414, run `debug-tcg-1024m-ux-disk128m-run11`) |
| Compositor, ten wallpapers, taskbar, launcher, desktop icons, cursor shapes | VERIFIED | CPU-only compositor; nine built-in styles (Forest, Winter, Midnight, Dunes procedural; Coast, Alpine, Rainforest, Meadow, Lagoon photographic) plus **Your picture** when a baseline JPEG has been set (ABI 1.23 `SET_WALLPAPER`); PNG/BMP stay view-only as wallpaper; cursor sprite not asserted in QEMU | P3 | `smoke02`, `ux` G8 and the wallpaper picker checks in 414/414 |
| Frosted glass (blurred backdrop), quality tiers | VERIFIED | CPU-only, 70–120 ms per drag frame under TCG | P3 | LIQUID_GLASS.md |
| System clipboard, cross-window file drag and drop | VERIFIED | desktop-shortcut → Files drop unsupported | P3 | `interactions` (116/116) |
| Window open fade / Reduce motion | PARTIAL | 2–4 frames under TCG; no other animations | P4 | `smoke02` |
| Terminal: shell, pipes, redirection, variables, history, completion | VERIFIED | no globbing/job control, no output selection or copy, programs see pipes not a tty | P2 | `ux` guest steps, `smoke02` |
| Files: browse/create/rename/copy/paste/sort/launch, Trash, restore and Empty Trash; per-window tabs; kernel mount listing/navigation; decoded 28x22 PNG/JPEG/BMP thumbnails; ZIP list/extract/create | VERIFIED | no modification-time column or sort (the VFS `DirEntry` has no timestamp); tabs are not persisted and the last tab cannot close; thumbnails decode on first paint, are cached per window (48 surfaces, failures cached, 16 MiB source limit) and are not persisted; no removable-media mount/unmount or hot-plug; archive creation is stored-only with no encryption/ZIP64; desktop-shortcut drops unsupported; `/tmp` items cannot cross into the `/home` Trash | P3 | `interactions` (116/116), `ux` T0–T9, H1–H10 and V0 thumbnail checks in 414/414, `files` and `zip` host tests |
| Image Viewer: decode real PNG, baseline and progressive JPEG and BMP bytes through the user VFS; aspect-correct fit, real zoom, 100% pixel-exact mode, reset-to-fit, previous/next from the Files listing source, filename and decoded dimensions in the title, corrupt/unsupported errors, **Set wallpaper** for a JPEG | VERIFIED | PNG is 8-bit non-interlaced with the browser decoder's bounds; JPEG is 8-bit baseline or progressive SOF0/SOF1/SOF2 (4:4:4/4:2:2/4:2:0, restart markers); BMP is uncompressed 24/32-bit; no arithmetic/CMYK JPEG, GIF/WebP/APNG, EXIF orientation or image panning; no editing or slideshow | P2 | `cargo xtask ux` V0b–V8 and the Set-wallpaper path in 414/414 (run 11) including the launcher entry, a real 32x24 JPEG and a malformed JPEG; `stoat-client-apps` image_viewer **2/2** and the shared JPEG host tests (including progressive colour and greyscale fixtures); framebuffer colour assertions |
| PDF Reader: parse real PDF bytes, render text/paths/JPEG/Flate images, page navigation, scrolling, Fit/100%/zoom with re-render, visible malformed/encrypted/unsupported errors, `.pdf` association and launcher entry | VERIFIED | Bounded PDF subset: no encryption/decryption, forms/annotations, JavaScript, inline images, LZW/ASCII85/RunLength, JPEG 2000/JBIG2, transparency groups, patterns/shadings, page rotation, tagged text or arbitrary fonts; text uses nearest bundled bitmap face; 24 MiB file/128 page/4096 px/2M pixel limits | P1 | `cargo xtask ux` P0–P10 in 414/414 (run 11): real 2-page render, 123,170-px page flip, 823x549→900x600 zoom, 157,648-px zoom change, scroll, malformed/encrypted error windows, composite-font warning, Ring 3 identity; `stoat-client-apps` pdf **3/3** |
| StoatSheet: 200x26 cell grid, text/numbers/formulas, immediate dependent recalculation, rectangular selection, insert/delete row and column, CSV Save/Save As/Open through the native picker, unsaved-close guard, overwrite confirmation and cancellation, `.csv` Files association | VERIFIED | Saved CSV stores displayed results, not formula source; reopening restores values/error text but not formula expressions or red error styling. No charts, styling, multi-sheet, undo, range copy/paste, sorting or XLSX/ODS. Fixed 200x26 grid; `SUM/AVERAGE/MIN/MAX` only | P1 | `cargo xtask ux` W0–W9 in 414/414 (run 11), `stoat-client-apps` sheet tests 7/7, `stoat-util` assoc 5/5; framebuffer formula change and reopen comparison |
| Notes: edit, selection, undo by word, save/reopen, unsaved-edit guards | VERIFIED | no word wrap; drag auto-scroll implemented but **unverified** | P3 | `smoke02`, `ux`, VALIDATION.md |
| Settings: light/dark appearance, accent, ten wallpapers, clock format and pointer speed applied live (mouse and keyboard) and persisted across reboot | VERIFIED | the wallpaper picker has nine built-in styles plus **Your picture** (the tenth card, on page two) only while a picture exists or is selected; the desktop-icon toggle and the glass tier are not asserted in the guest; the gate restores pointer speed to 16/16 before continuing | P1 | `smoke02` (154/154), `ux` G8 and wallpaper-picker checks in 414/414 |
| System Information / Processes | VERIFIED | Processes' pointer clicks covered only by host tests of the control models | P3 | `smoke02` |
| Calculator, Help | FUNCTIONAL | no dedicated guest gate; covered only by the `legacy-desktop` smoke run | P3 | `cargo xtask smoke` |
| Code (editor, Ring 3 `/bin/stoat-code.elf`) | FUNCTIONAL | not exercised by a gate that asserts editing; the kernel-hosted compatibility page intentionally only redirects | P2 | APPS.md, `apps` |
| Notifications (ABI 1.3) | VERIFIED | flood capped at 6 per 10 s; storage-reset notice unverified | — | `badptr`, `ux` D13 |
| Log out / session management, terminal text selection | MISSING | — | P4 | — |
| One shared text-input control for all apps | MISSING | each app edits its own text | P4 | [ROADMAP.md](ROADMAP.md) |

## 7. Hardware and input

| Feature | Status | Missing requirements / limits | Priority | Evidence |
| --- | --- | --- | --- | --- |
| PS/2 keyboard (make/break, modifiers, repeat) and mouse (motion/buttons/wheel) | VERIFIED | US layout only; no keyboard LEDs | P3 | `smoke`, `ux` |
| Absolute pointer (`vmmouse`) | VERIFIED | emulator-specific | — | `smoke --abs-pointer` |
| USB xHCI + HID keyboard/mouse (boot protocol) | VERIFIED | polled completion, no hubs, no report-ID parsing, no xHCI interrupt path | P2 | `cargo xtask hardware` (`q35-usb-hid`, 36/36) |
| Framebuffer formats (32/24/16 bpp) | PARTIAL | only 32 bpp XRGB observed on real devices in QEMU | P3 | host conversion tests |
| AC'97 audio output, mixer, gain/mute | VERIFIED | no WAV/MP3/Ogg decoding, no capture, no HDA/USB/virtio-snd | P3 | `cargo xtask audiotest` (18/18) |
| PCI/PCIe enumeration, resource claims, `/sys/pci` | VERIFIED | no hotplug, no driver-match registry | P3 | `cargo xtask hardware` |
| Physical hardware | BLOCKED | no physical boot performed | — | — |

## 8. Applications platform and compatibility

| Feature | Status | Missing requirements / limits | Priority | Evidence |
| --- | --- | --- | --- | --- |
| StoatPKG `.sapp`: install/upgrade/uninstall, transactional recovery, signatures, dependency metadata, Stoat Apps window | VERIFIED | no per-app capabilities or desktop icons for installed apps | P2 | `cargo xtask apps` (68/68) |
| SDK: `new-app`, `app-build`, `app-package`, `app-run`, native external build | VERIFIED | no on-device installer | P3 | `cargo xtask apps`, `cargo xtask native --run` |
| StoatWin PE/Windows API subset | PARTIAL | per-thread TEB/GS/TLS, `CreateThread`/thread joins, GDI text/rect/brush/select and window fixtures; no CRT, synchronization, process creation or general Win32 | P3 | STOATWIN_COMPATIBILITY.md, `c-stoatwin` |
| Stoat Browser (own engine): HTML/CSS, custom properties and `var()`, CSS length math (`calc`/`min`/`max`/`clamp`), keyframe animations, transitions, `:hover`/`:focus`/`:active`, flex wrapping, positioning, 2D transforms, gradients/radius/shadow/opacity, inline SVG shapes, `overflow` clipping, `::before`/`::after` generated boxes, forms, cookies, tabs, bookmarks, HTTPS, PNG/JPEG/GIF images (including layered, tiled CSS background images), and genuine JavaScript for a bounded DOM/console/event API (on-disk SpiderMonkey helper, inline/external scripts, exceptions, DOM mutations and repaint, capture/bubble listeners, parser load events, real hit-tested click and focused key input, measured timers and native promise jobs, defer/async ordering, element-scoped `querySelector`/`querySelectorAll`, `matches`, `closest`, live node/parent/sibling/geometry APIs, an initial-only `IntersectionObserver`, Promise `fetch` with streamed bodies and abort, async `XMLHttpRequest`, present-driven `requestAnimationFrame`, static ES modules (default/named/renamed/namespace imports, re-exports, live bindings, URL resolution and cycles), cookies and Web Storage across reload) | VERIFIED | JavaScript has WebSocket (guest-verified RFC 6455 client), `<audio>`/`<video>` with WAVE audio playback and a software WebGL 1 subset, but no IndexedDB, service workers, video codecs, MSE, Web Audio or WebGL2/extensions; canvas 2D and the new JS surfaces are helper-gated, so they were not re-run in this pass. There is no dynamic `import()`, import maps or worker modules; no event default actions, page focus/input/submit lifecycle, sibling-combinator (`+`/`~`) or `:has()` selectors; CORS is enforced on fetch/XHR, but mixed content is not blocked; no web fonts; PNG, baseline and progressive JPEG and first-frame GIF (no WebP/APNG/16-bit or interlaced PNG), layered CSS backgrounds with per-layer size, position and repeat (up to eight bitmaps); inline SVG is a static-shape subset (no SVG text/CSS/gradients/`<use>`/filters/external files); no POST guest test; 2D transforms only; one radius per box and one outer shadow; no `@property`; links navigate on pointer-down; mixed px/percent `min`/`max` compares at the viewport width | P2 | `cargo xtask browser` on 8 December 2026: 144 checks, 0 failed, 1 blocked (JavaScript/canvas fixtures blocked by the absent external SpiderMonkey helper, named in the gate output); the guest verified JPEG, GIF, cover and contain backgrounds plus `layout=full`/`layout=preserved`, and run 10 verified `background-repeat: repeat` tiling and `no-repeat`; last recorded run with the helper, before the contain and tiling fixtures were added, was 245/245; host 213/213 (`cargo test -p stoat-client-apps --lib`), including JPEG/GIF dispatch, a palette GIF decode, background-image layout, layered/repeat parsing, a tiled paint, nested overflow-clip intersection and generated-box layout/paint, gfx 109/109; run 13 added `/overflow.html` (nested, positioned and transformed clipping) and `/pseudo.html` (generated boxes, empty content, `content:none`), eight framebuffer checks in all |
| Firefox/Gecko, Chromium, any browser engine | BLOCKED | disk-space and porting prerequisites documented | — | BROWSER_PORT.md |
| SpiderMonkey shell, NSPR, NSS freebl/softoken/cert DB, TLS 1.2 fixture | VERIFIED (validation images) | not in the product image; no public trust store, no TLS 1.3, no Gecko | P4 | `cargo xtask js`, `nss`, `nsstls` |
| StoatMC scene viewer (`horizon-core` component) | PARTIAL | not playable gameplay; no networking/audio/full renderer | P4 | `cargo xtask stoatmc` |
| Text engine: FreeType, HarfBuzz, bidi, shaped Notes | VERIFIED (fixtures) | not in the product image; other apps still use bitmap text | P4 | `cargo xtask typography`, `notes-text` |

## 9. Security boundaries

| Feature | Status | Notes |
| --- | --- | --- |
| Sandbox process classes (`SANDBOX_SPAWN`: private root, `/sys` allowlist, no spawn/exec, frame quota) | VERIFIED | TIG-SEC-041/051–057 hardened; `/sys/sandbox` exposes live state |
| Descriptor policy at creation and installation (`apply_sandbox`, `recvmsg`) | VERIFIED | mapped descriptors are capability grants; path policy is applied when they are created |
| Path oracle (denied vs nonexistent) | VERIFIED | no divergence shipped; guarded by `path_arms_apply_the_policy_before_touching_filesystem_state` |
| Implicit stdio (fds 0–2) at spawn | VERIFIED | out-of-root stdio replaced with consoles (TIG-SEC-056) |
| System report / mount capacity scoping | VERIFIED | TIG-SEC-053/054 |
| Shared-memory isolation across sandbox roots | VERIFIED by `shmiso` (TIG-SEC-058) | Proven in the guest: a restricted process in root B cannot open, unlink or re-create an object owned by the supervisor or by root A (`EACCES`), cannot map a descriptor number it does not hold (`EBADF`), cannot detach an address it never mapped (`EINVAL`), and a `MAP_PRIVATE` copy of a shm descriptor is refused. The supervisor's bytes are unchanged and `/sys/files` returns to its starting object/byte counts. Name policy, `ShmId` generation checks and mapping entitlement therefore hold for these attacks. **Not proven:** absence of other escapes (paths, sockets, deliberate descriptor grants, forged ids), and the 16-object table is still a cross-principal availability bound (a restricted process can fill it). |
| TIG-SEC-002 (revocation completeness) | PARTIAL | COW/file-backed/concurrent-exit revocation not fully covered |
| ASLR / stack canaries / RELRO / Secure Boot | MISSING | see §2 and STATUS.md Phase 33; package signatures are implemented separately (§8) |

## 10. Work completed in this pass

`select(2)` was present in `userland/libc/src/select.c` but had **no guest test**, was
listed as NOT IMPLEMENTED in `docs/STATUS.md` and `docs/POSIX_COMPATIBILITY.md`, and
`docs/NSPR.md` still said the library had no `select` wrapper. The new gate found two
POSIX defects that the poll translation got wrong; both were fixed and the gate now
passes in the guest on the same command:

1. **Error/hangup conditions were dropped from the set that watched them.** A pipe
   whose reader had closed reported `POLLERR`; `select` counted the descriptor as
   ready but marked only `readfds`, so a caller waiting for *write* readiness got a
   return value of 1 with an empty set and spun forever. Pre-fix guest evidence
   (`build/select-hangup-failfirst-serial.log`):
   `selecttest.c:158: check failed: FD_ISSET(pipefd[1], &writes)`.
   Now `POLLHUP`/`POLLERR` mark every set that watched the descriptor, and the
   returned count increments only when a caller-supplied set is actually marked.
2. **A descriptor naming no open file was silently "not ready".** `poll` reports
   `POLLNVAL`; `select` ignored it, so `EBADF` was never returned. Pre-fix guest
   evidence (`build/select-ebadf-failfirst.log`):
   `selecttest.c:179: check failed: select(closed + 1, &reads, NULL, NULL, &immediate) == -1 (errno=0)`
   — `select` returned 0 instead of `-1/EBADF`. Now `POLLNVAL` fails the call with
   `EBADF`, as POSIX requires.

3. **A signal did not interrupt a blocked readiness wait.** The kernel woke the
   task but cleared its blocking state first, so `signal::deliver` did not see an
   interrupted syscall: the restarted `poll` re-armed its timeout and the handler
   ran only after 5 seconds. Pre-fix guest evidence: the child exited after the
   full timeout with `select` returning 0 (`selecttest.c:287`). `deliver` now
   treats a restarted syscall as interrupted, so the wait returns `EINTR`
   immediately. This is a kernel fix and it applies to `poll`/`epoll_wait`, socket
   waits and pipe reads, not only to `select`.

The gate also covers: read/write/both readiness and returned counts, multiple
descriptors, `exceptfds` (no `POLLPRI` source exists, so it stays empty), a bare
timeout behaving as a sleep, a descriptor timeout, `FD_ZERO`/`FD_SET`/`FD_CLR`, the
`nfds` and `timeval` validation, EOF/hangup readiness, and `EINTR` from a signal
delivered to a blocked wait. The `EINTR` check is driven by a parent signalling a
blocked child: StoatOS requires `KILL_ANY` to signal up the process tree, which is
a capability rule, not a `select` limitation.

Limitations: `pselect` remains missing; `select` allocates two 1024-entry arrays on
the stack (about 12 KiB), so a thread needs a stack larger than that; epoll and
shared-memory descriptors are not selectable because the kernel's readiness rule
reports `POLLNVAL` for them (the same answer `poll` gives).

### Shared-memory isolation across sandbox roots (TIG-SEC-058)

The boundary listed as UNVERIFIED above was probed in the guest by the new
`shmiso` gate. It found one real defect and now pins the denial rules:

* **Defect (fixed).** `create_owned`/`create_anonymous` treated any slot with
  `refs == 0` as free, even when the object was still *named*. A named object
  whose creator had exited therefore kept its name only until somebody created
  any other object: the name vanished (`ENOENT` instead of `EACCES`) and the
  displaced object's committed frames and `LIVE_BYTES` were dropped without
  being returned — a permanent frame leak reachable from a restricted process.
  Pre-fix guest evidence: `iso FAIL crossroot-name-survives-foreign-create
  errno=2`. Slot reuse now requires `refs == 0 && unlinked`, and a defensive
  `free_frames` runs on any reused slot that still holds pages.
* **Proven.** Two restricted roots, a supervisor object and a sibling root's
  object: open, unlink and re-create are denied with `EACCES`; the supervisor's
  bytes are never modified; a named object survives its creator's exit; name
  reuse after unlink yields a fresh zeroed object; a `fork` inside a root
  inherits and shares the mapping; `MAP_PRIVATE` on a shm descriptor and an
  unheld descriptor number are refused; detaching an unmapped address is
  refused; 64 attach/detach cycles per root change neither bytes nor object
  count, and the trusted supervisor can still reach both objects and clean up.
  The count check waits (bounded, 2 s) for the kernel's deferred descriptor
  sweep: a closed shared-memory description is released by the same sweep that
  collects closed sockets, events and timers, so `/sys/files` can lag a child's
  exit by a scheduling point. A real leak still fails the gate.
* **Not proven.** That no other isolation escape exists (paths, sockets,
  deliberate descriptor grants by a broker, a forged `ShmId`). Those are
  separate boundaries and are not claimed by this gate. The 16-object table
  remains a cross-principal availability bound.

### Desktop settings controls verified end-to-end (25 November 2026)

The Settings app was already wired to the desktop, but only the accent had a
guest assertion. `smoke02` now drives each appearance control in the isolated
Ring 3 Settings process, asserts the desktop's own answer, and then reboots:

| Control | Guest observation | After the reboot |
| --- | --- | --- |
| Accent (sixth swatch) | `desktop: appearance changed: accent Sky` (existing step) | `settings in force: accent Sky` |
| Wallpaper (third card) | `desktop: appearance changed: accent Sky, wallpaper Midnight` | `wallpaper Midnight` |
| Clock format (switch) | `desktop: clock format 12-hour` | `clock 12-hour` |
| Pointer speed (slider) | `desktop: pointer speed set to 24/16`, then `16/16` from eight Left presses with the slider focused | `pointer speed 16/16` |

The desktop now logs the applied clock format and repeats the wallpaper, pointer
speed and clock format in its boot-time `settings in force` line, so every value
is observed rather than inferred. Not asserted: the desktop-icon toggle and the
glass tier. Two harness determinism problems the gate exposed:

* A pointer-speed change rescales every relative PS/2 report, so afterwards the
  harness's absolute aiming is wrong — a taskbar click aimed at x=611 landed at
  x=916 (exactly 24/16), the Terminal never took focus and the next command went
  to Settings. The gate restores 16/16 from the keyboard before continuing; any
  future step that changes the speed and then clicks must do the same.
* The notification-card screenshot was taken while the toast was still sliding
  in (260 ms of guest time), so the accent bar could still be below the taskbar.
  It settles 500 ms first; this check had failed intermittently before.

Evidence: `cargo xtask smoke02 --tcg --mem 1024` → 154 checks, 0 failed, exit 0.

### Terminal shell lists: `;`, `&&` and `||` (26 November 2026)

A submitted Terminal line may now join commands with `;`, `&&` and `||`. The
splitter in `kernel/src/apps/terminal/list.rs` is quote- and escape-aware and
rejects an empty command between separators (`echo a;; echo b` prints
`parse error: missing command next to ;, && or ||` and runs nothing). Commands
after the first are expanded only when their turn comes, so
`SMOKE02=7; c-exitcode $SMOKE02` exits 7 and `cd /missing; c-exitcode $?`
exits 1. `&&` and `||` use the preceding command's status; a skipped command is
logged and does not run. `Ctrl+C` cancels the commands still pending on the
line, and closing the Terminal drops them.

The splitter lives in the kernel module rather than `stoat-util::cmdline`
because that crate is linked into the Ring 3 GUI apps and the product initramfs
had no size headroom. The kernel grew into the 2706 KiB budget; `cargo xtask
bootlimit --tcg` re-verified the raised limit (7 checks, 0 failed) and the
re-measurement is recorded in [BOOT_MEMORY.md](BOOT_MEMORY.md#phase-47-2706-kib-budget-after-the-ring-3-terminal-relink).

`smoke02` gained twelve checks: both commands of a `;` list run in order, an
`&&` list continues only after success, a failed `&&` command is skipped, `||`
runs after failure, a successful `||` command is skipped, `$?` and an
assignment reach a later command (observed through `c-exitcode`'s exit status,
because the `exec:` log prints the unexpanded text), and a malformed list runs
nothing. Evidence: `cargo xtask smoke02 --tcg --mem 1024` → 166 checks, 0
failed, exit 0.

### Stoat Browser PNG images (26 November 2026)

`<img src>` was the visible placeholder on every real site. The Ring 3 browser
now fetches image subresources with the page's cookies and cache, decodes them
with a new bounded PNG decoder (`kernel/src/apps/browser/image.rs`), writes the
intrinsic size back into the element, and paints the pixels with nearest-neighbour
scaling and per-pixel alpha. Supported input is 8-bit non-interlaced PNG:
greyscale, RGB, palette, greyscale+alpha and RGBA, all five filters and `tRNS`.
The decoder verifies every chunk CRC, bounds chunks, dimensions (4096 per edge),
pixels (2,000,000) and inflated bytes, and refuses corrupt or unsupported data
instead of guessing. A page queues at most 32 images, fetches 2 at a time and
holds at most 16 MiB decoded. CSS width/height still override the intrinsic
size; with one CSS dimension the intrinsic ratio is preserved.

The guest gate serves a 64x48 PNG with four coloured quadrants. It checks that
the browser requested it, that the log says `image ... 64x48 decoded`, and that
all four colours are present in the screenshot, so a placeholder cannot pass.
Two live probes were added for the mission's reference site: over HTTPS the
guest reports `failed https://kerncode.art/: the site's certificate is not valid
for this address` and refuses it; over HTTP it loads the 54 KiB document into
2,174 nodes and an initial 711 display items. After the external stylesheet
settles, the same page is 319 display items at height 10,088 px, so the new
positioning/flex wrapping does change its layout; it is still not a correct
modern render. The verdict is **82 checks, 0 failed, exit 0**. The packed
product module grew to 2762 KiB; the development kernel now uses fat LTO
(boot ELF 3,302 → 3,069 KiB, payload 5,831 KiB), `cargo xtask bootlimit --tcg`
passes **7/7**, and `MODULE_BUDGET_KIB` is 2762 (no headroom).

The remaining blocker is recorded rather than claimed away: the reference site
also needs JavaScript (one external `script.js`), web fonts, opacity/transform
animations and `background-clip:text`; custom properties were missing at this
phase and were added in Phase 50 below. Its HTTPS name is invalid, and none of
that is bypassed. [BROWSER.md](BROWSER.md) tracks the remaining image formats
and the JavaScript/DOM work.

### Stoat Browser CSS custom properties and var() (26 November 2026)

`--name` declarations now participate in the real cascade on `:root`, elements
and matching rules, inherit through nested elements, and are resolved with
recursive `var()` substitution before the existing layout and paint consumers.
The comma fallback is supported, including nested `var()` in the fallback;
cycles, depth/size overruns and an `initial` value are guaranteed-invalid, so a
declaration without a fallback is dropped at computed-value time instead of
producing junk. Property lookup is ordinary specificity and source order, and
values reach the same length, colour, gradient, radius, shadow and opacity paths
as literal values.

Host coverage: **111/111** browser tests and **108/108** gfx tests, including a
framebuffer comparison that asserts every pixel of a var-driven gradient, radius,
shadow, opacity and text page equals its literal equivalent, plus a layout test
for inherited var-driven width, height and margin. Guest coverage: the new
`/vars.html` fixture asserts `:root` inheritance, nested inheritance, fallback,
cycle/`initial`, var-driven gradient endpoints and clipped corner, shadow body
and soft edge, and var-resolved z-index paint order. The full gate is **88
checks, 0 failed, exit 0** (`build/browser-vars.log`, run 23).

`kerncode.art` over HTTP now settles at **422 display items / height 10,088 px**
(`style_ms=26 layout_ms=15`) versus 319 items before `var()`, and 98.6% of the
content viewport's pixels changed. The site's `#0d1117` background covers
513,366 pixels; `#58a6ff` accents, `#8b949e` navigation text, `#f0f6fc` text and
`#30363d` borders now appear where the old render was white. The hero remains
invisible because `.fade-in` starts at `opacity:0` and needs an animation with
`forwards` fill; `background-clip:text`, JavaScript reveals, SVG icons and web
fonts are still absent. HTTPS remains refused for the site's wrong-name
certificate. The packed module is 2,765 KiB (boot ELF 3,069 KiB, payload 5,834
KiB); `cargo xtask bootlimit --tcg` passes **7/7** and `MODULE_BUDGET_KIB` is
2,765 with zero headroom.

### Stoat Browser CSS keyframe animations (27 November 2026)

`@keyframes` (including `-webkit-keyframes`), the `animation` shorthand and its
longhands are parsed and run on the browser's monotonic clock. Durations,
delays, `cubic-bezier()`/`steps()` timing, `infinite` and fractional iteration
counts, `alternate`/`alternate-reverse`, `forwards`/`backwards`/`both` fill and
paused/running state are supported. Supported values interpolate (opacity,
transforms, colours, lengths, margins, padding, border widths, radius, insets,
gap and font size); the rest switch at 50%. `var()` works inside keyframes, and
`:nth-child(an+b)`/`:nth-of-type()` were added for stagger rules such as
kerncode's. Transform layers now apply the matrix's translation, so a
translate-only animation moves pixels.

Render work reuses the cached cascade: a persistent frame buffer restores only
elements that declare an animation and re-samples them, instead of cloning every
computed style per frame. Finite animations stop requesting frames when they
settle; infinite ones stay on a frame clock paced from measured cost. There is
no compositor-only fast path yet: transform/opacity animation still rebuilds the
paint list and layout.

Evidence: host tests **121/121** (browser engine) and **108/108** (gfx); guest
acceptance **95 checks, 0 failed, exit 0** in run 25. The `/anim.html` fixture
asserts grown widths with and without a delay, an opacity raised from zero, a
translated layer at +80 px with an empty origin, an interpolated colour, both
`:nth-child` stagger bars at 50 px, and the settle line. On `kerncode.art` over
HTTP the settled layout stays 422 items / 10,088 px, and the hero badges,
subtitle, description and buttons now paint: 59,202 of 535,992 page pixels
(11.05%) changed against Phase 50, with the `#0d1117` background down 56,758
pixels and `#8b949e` text, `#30363d` borders, `#21262d` panels and the `#d29922`
badge newly visible. The gradient H1 is still hidden by the site's overridden
fade animation and unsupported `background-clip:text`, and JavaScript, web fonts
and SVG remain missing. The packed module is **2791 KiB** (boot ELF 3,069 KiB,
payload 5,860 KiB); `cargo xtask bootlimit --tcg` passes **7/7** and
`MODULE_BUDGET_KIB` is 2791 with zero headroom. HTTPS is still correctly refused
for kerncode's invalid certificate name.

### Stoat Browser CSS transitions, hover/focus and gradient text (27 November 2026)

The custom engine now runs CSS transitions on the same monotonic frame clock as
keyframe animations. The `transition` shorthand and its longhands (property,
duration, delay, timing function) are parsed, `all` expands to the interpolable
property set, and width, height, opacity, colour, background colour, transform,
shadow, border and spacing values interpolate. `:hover` is matched from the
deepest pointer hit box and also matches ancestors; `:focus` and
`:focus-visible` come from real clicks on form fields and `tabindex` elements
and from Tab. The frame clock logs `transitions settled` and stops; a page with
no infinite animation then requests no frames.

The animation cascade now resolves kerncode's hero conflict without merging
animations. `.fade-in` sets `opacity:0` and a transform with an animation, and
the later `.gradient-text` wins the `animation` property on the same element. A
losing reveal rule's opacity and transform are skipped, so the H1 is visible
while `gradient-shift` runs; a lone reveal still starts hidden and animates.
`background-clip:text`/`-webkit-background-clip:text` with
`-webkit-text-fill-color:transparent` paints the gradient through glyph
coverage, not as a filled box and not as invisible text.

Evidence: host tests **127/127** (browser engine) and **108/108** (gfx); guest
acceptance **105 checks, 0 failed, exit 0** in run 26. The `/motion.html`
fixture measures a 1200 ms transition at 103.5 px after 652 ms (60 → 140 px),
with the painted midpoint `#83608b`, the settled `#1e88e5`, a settle line and an
idle no-frame window; reversal returns to 60 px; a clicked `tabindex` element
reaches `:focus` width 120 px and `:focus-visible` height 40 px. On
`kerncode.art` over HTTP the settled layout is 421 items / 10,088 px; the H1
box `(32,192,800,35)` contains **1,638 pixels within 12 of two gradient stops**
and 3,388 non-background pixels. Against run 25, 6,250 of 535,992 page pixels
(1.17%) changed. A real pointer hover on a nav link starts a 150 ms transition
and logs `transitions settled applied=5`. The packed module is **2822 KiB**
(boot ELF 3,069 KiB, payload 5,891 KiB); `cargo xtask bootlimit --tcg` passes
**7/7** and `MODULE_BUDGET_KIB` is 2822 with zero headroom. HTTPS is still
correctly refused for kerncode's invalid certificate name. `:focus-visible`
treats every focus as visible, `:active`, `clamp()`/`min()`/`max()`, JavaScript,
web fonts and SVG remain missing; site results are in
[BROWSER_COMPATIBILITY.md](BROWSER_COMPATIBILITY.md).

### Stoat Browser CSS length math and :active state (27 November 2026)

`calc()`, `min()`, `max()` and `clamp()` now evaluate through a recursive
parser with real units. `Len::Calc` carries an absolute and a percentage
component so `calc(100% - 32px)` resolves at layout against the property's own
basis, and the same path serves every length property plus unitless numbers for
opacity, z-index and flex factors. Nested functions, `+`/`-`/`*`/`/`,
parentheses, unary negatives and spec clamping order are handled; type mixing,
division by zero and malformed functions reject the declaration. `:active` is
now matched from a held left button on the hit element and its ancestors, and
from Enter/Space held on a focused `tabindex` element; release, pointer-leave,
navigation, tab switch and key release clear it, and transitions interpolate it
like the other state pseudo-classes.

Evidence: host tests **130/130** (browser engine, three new math/active tests)
and **108/108** (gfx); guest acceptance **110 checks, 0 failed, exit 0** in run
27. Kerncode's `clamp(2.5rem, 6vw, 4rem)` resolves to **58.08 px** at the 968 px
page width; the H1 box is `(32,207,800,64)` and contains **7,288 pixels within
12 of the three gradient stops** (36 / 3,567 / 3,685) and 13,810 non-background
pixels, so the 32 px fallback is gone and the gradient stays clipped to glyphs.
The settled page is 421 items / 10,137 px (first `style_ms=97 layout_ms=16`, then
4/12). The `/motion.html` `:active` fixture logs a held press at 100.0 px after
200 ms of an 80 → 120 px transition, paints `#8e24aa`, returns to 80 px and
`#ff9800` on release, repeats 120 px while Space is held on the focused
element, clears to 80 px on key release, and leaves no frame requests in the
following 600 ms windows. The packed module is **2831 KiB** (boot ELF 3,069 KiB,
payload 5,900 KiB); `cargo xtask bootlimit --tcg` passes **7/7** and
`MODULE_BUDGET_KIB` is 2831 with zero headroom. HTTPS is still correctly refused
for kerncode's invalid certificate name. A mixed px/percentage argument list
inside `min`/`max`/`clamp` is compared at the viewport width because the deferred
comparison is not represented; `:focus-visible` still treats every focus as
visible; JavaScript, web fonts, SVG, JPEG/WebP and media remain missing.

### Stoat Browser overflow clipping and generated content (8 December 2026)

Blocks now honour `overflow: hidden` and `overflow: clip` (plus the
`overflow-x`/`overflow-y` longhands and the `visible`/`auto`/`scroll`
keywords): every descendant — nested clips, positioned boxes and transformed
layers — is confined to the padding box, and a nested clip intersects its
ancestor's clip instead of replacing it. The display list carries
`ClipStart`/`ClipEnd` markers, so the canvas's existing intersection clip does
the work without a second layout pass; stacking is sorted inside each clip
region so a `z-index` cannot lift a box out of the region that contains it.
`auto`/`scroll` parse and clip but still do not create a scroll container.

`::before`/`::after` rules now generate real document nodes (tag `__pseudo`)
inserted first/last among the originating element's children, so the existing
block, inline, flex and grid layout places them without a second layout engine.
`content` accepts string literals, including `''`, which keeps the declared
size and grows the parent (the clearfix/icon pattern); `none`/`normal` generate
a node whose cascade is forced to `display:none`, so no box or pixel appears.
Generated text is painted by the normal text path and the box paints its own
background, border, colour, width/height, margin and padding. Generation is
idempotent and re-runs when an external stylesheet arrives after the inline
batch, because real pages declare pseudo-elements in external CSS.

Deliberately not supported: `counter()`, `attr()` and `url()` content (the
declaration is dropped rather than approximated), scrolling for `auto`/`scroll`,
and `content` on replaced elements.

Evidence: host **213/213** (eight new tests: pseudo selector/content parsing,
ordered generation, late-external idempotence in the parser and through the
tab's stylesheet path, declared-size layout, nested
clip intersection, positioned/transformed clipping and pseudo backgrounds) and
**109/109** gfx; guest **144 checks, 0 failed, 1 blocked** in run 13
(`build/validation/debug-tcg-1024m-browser-disk128m-run13/`), the single block
being the unchanged missing SpiderMonkey helper. New guest checks, all passing:
`overflow:hidden clips a nested child to the padding box`
(`clip=(8,8,40,20)`, inside `[255,0,68]`, 60 px right and 30 px down
`[238,238,238]`, outside `[255,255,255]`), `overflow:hidden clips a positioned
child at the box edge` (`abs=(68,76,120,20)`, blue inside, white beyond),
`overflow:hidden clips a transformed layer at the box edge`
(`tr=(8,124,20,20)`, `[0,200,83]` at +50/+45, white at +50/+55),
`overflow:clip clips at the box edge too`, `a block ::before box is laid out
above the content and painted` (`before=(8,8,60,14)`, `after=(8,22,40,10)`,
`[0,200,83]` and `[213,0,0]`), `content:'' still creates a box with its
declared size` (`empty-before=(8,38,50,18)`, `[41,98,255]`), `content:none
generates no box and paints nothing` (no probe, `[238,238,238]`), and `an
inline-block ::before paints inside its line box`. The browser package built
for the run is 2580 KiB.

The JS section is unchanged: the pinned helper is still absent at
`build/ext/gecko-build/dist/bin/js` (18,312,192 bytes, SHA-256 pinned), so the
JavaScript, canvas and event fixtures remain blocked and are not claimed.

## 11. Open work queue (priority order)

1. ~~Shared-memory isolation probe across a sandbox boundary~~ — done: `shmiso`
   (TIG-SEC-058). The residual question is availability: a restricted process
   can fill the 16-object table and make creation fail for everyone.
2. ~~Settings end-to-end~~ — done: accent, wallpaper, clock format and pointer
   speed are asserted live and after a reboot in `smoke02`. Residual: the
   desktop-icon toggle and the glass tier still have no guest assertion.
3. ~~Terminal `;`/`&&`/`||` sequencing~~ — done (12 guest checks in `smoke02`).
   Residual: globbing, with a guest step in `ux`/`smoke02`.
4. **Terminal output selection and copy** (a visible control that does not exist).
5. **Signal completeness**: `sigpending`/`sigsuspend`, per-thread masks, then
   `SIGSTOP`/`SIGCONT` job control, each with a guest regression.
6. **AHCI/NVMe interrupt completion and writes** (destructive-test disks only).
7. **SMP policy**: resolve the open corruption investigation before unpinning
   ordinary applications.
8. **Per-app capabilities** and a signed OS update channel.
9. **`pselect`/`alarm`**, `madvise` remainder, dynamic TLS libraries.
10. **Stoat Browser JavaScript and DOM**: the genuine guest-verified
    SpiderMonkey is now an on-disk helper spawned over `SPAWNV`/pipe IPC, with
    inline/external execution, console/exception reporting and live DOM
    mutations (Phase 55), plus a persistent event loop with listeners,
    capture/bubble dispatch, parser load events, real hit-tested click and
    focused keyboard input, measured timers and native promise jobs (Phase 56),
    and element-scoped selectors with live node, geometry, viewport and
    `IntersectionObserver` APIs (Phase 57).
    It is not embedded (18,312,192 bytes, 6.49 MiB compressed, versus 3,385 KiB
    boot-payload headroom). Static ES modules now run through SpiderMonkey's
    own module API, and WebSocket, CORS-checked fetch and WAVE media are live.
    Next: IndexedDB, service workers and dynamic `import()`/import maps; then
    per-origin content processes and a capability-limited helper package. After
    that: web fonts, video codecs and WebP raster decoding. (Inline SVG icons
    landed in Phase 54; keyframe animations and `:nth-child` in Phase 51;
    transitions, hover/focus/active state, gradient text and CSS length math in
    Phases 52–53.)
