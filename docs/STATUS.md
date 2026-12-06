# StoatOS status

**Purpose:** the canonical capability and verification matrix. **Assumes:** the
README quick start and the vocabulary in the
[documentation map](README.md#status-vocabulary); this page owns status claims,
while implementation details stay in the linked feature documents.

Current release: **3.1.0**. Current ABI and feature bits: [ABI.md](ABI.md)
(ABI 1.23). Do not infer the
current ABI from historical prose in this page or the README.

Statuses: **WORKING**, **PARTIAL**, **UNTESTED**, **NOT IMPLEMENTED**; **MISSING**
and **BLOCKED** carry their documented meanings in the map. The Phase 33
security table's **ENFORCED**, **PARTIALLY ENFORCED**, **NOT SHIPPED** and
**VALIDATED, NOT GUEST-INSTALLED** labels are defined there too. Evidence qualifiers
(**HOST-VERIFIED**, **BOOT-VERIFIED**, **GUEST-VERIFIED**, **VISUALLY VERIFIED**,
**TCG-ONLY**, **HARDWARE UNVERIFIED**) are defined there and are not separate
feature statuses.

"Verified" below means a host unit test, a boot-time self-test, or the automated
QEMU smoke test (`cargo xtask smoke`), which drives the *emulated* PS/2 hardware
and inspects the serial log and screenshots. Current userspace/persistence tests
run on QEMU 11.1 with OVMF on Windows using TCG. The 0.4 thread/TLS/native runs
are debug builds at 128 and 512 MiB, with the native game extension at 1024 MiB;
release numbers elsewhere are historical 0.3 evidence. The automatic accelerator
run falls back to TCG because WHPX access is denied (0x80070005) in this session;
current changes are **not verified on WHPX or physical hardware**.
[VALIDATION.md](VALIDATION.md) records the exact configurations and evidence.

## Adversarial security and fault resilience (28 November 2026)

The living dossier is [ADVERSARIAL_SECURITY.md](ADVERSARIAL_SECURITY.md). This
pass added a real kernel sandbox around page JavaScript, a deterministic
hostile-input gate, and a regression for an SVG browser hang found by fuzzing.

| Control | Status | Result / qualification |
| --- | --- | --- |
| Browser content process | WORKING, GUEST-VERIFIED | Page JavaScript runs in `/home/stoat/.stoat-browser` through `SANDBOX_SPAWN` (read-only `/sys` and random-device allowlist); `ff-sandbox`/`ff-stress` 25/25 and the Ring 3 browser gate cover the real launch path |
| Content-process network, DNS, clipboard, window, spawn/exec | ENFORCED AND GUEST-TESTED | Kernel policy checks each syscall; `ff-sandbox` proves denial and the browser scenario proves `snarf('/bin/stoat-browser.elf')` is refused |
| Content-process frame/thread/tree quotas | ENFORCED AND GUEST-TESTED | 4–64 MiB frame budget, 8 threads, 4-process tree; fork inherits the policy and budget |
| SpiderMonkey protocol bounds | HOST-VERIFIED | 512 KiB line / 2 MiB buffer / 1.5 MiB driver / 4,000 nodes / 16 canvas arguments; 20,000-line hostile parser test |
| SVG path hostile-input hang | FIXED, HOST-REGRESSION | `M0 0 Z.` loop fixed with a parser-progress guard; 256 KiB path-data and 100,000-point caps; permanent unit test and corpus file |
| Deterministic hostile-input fuzzing | WORKING, HOST-VERIFIED | `tools/hostfuzz`: 20,000 rounds / 99,969 cases in 13.7 s, no panic (28 Nov 2026) |
| Random-device startup path | ENFORCED AND GUEST-TESTED | Content processes may read `/dev/urandom`/`/dev/random` (kernel CSPRNG, writes denied); the first policy denied it and stalled SpiderMonkey startup, now covered by `random-device-readable`/`random-write` and the browser gate |
| Coverage-guided libFuzzer targets | PRESENT, COMPILES; RUN BLOCKED | `fuzz/` targets for HTML/layout/SVG, PNG, JS protocol and ELF/tar/package typecheck; this host has stable Rust only, no `cargo-fuzz`, and the MSVC link lacks libFuzzer's entry point |
| Browser origin isolation / CORS | MISSING | One content process per document, not per origin; scripted `fetch`/XHR can read another origin's response (TIG-ADV-005) |
| Content-root disk quota | MISSING | Frame/thread quotas are enforced; a compromised helper can fill its own directory (TIG-ADV-006) |
| Miri / ASan / UBSan / malicious-device fixture | BLOCKED / NOT IMPLEMENTED | Freestanding ABI and missing host toolchains; parser evidence is host fuzzing plus guest assertions, not sanitizer or device-fault coverage |
| Full Ring 3 browser gate | PARTIAL, GUEST-VERIFIED | Content-process sandbox checks pass; later ES-module assertions time out (20 s) on this host; the same failures are visible in `build/browser-modules1.log` and were not root-caused in this pass. The gate is not claimed green. |

## Phase 33 Project Fortress I (21 November 2026)

The authoritative threat model, attack-surface matrix, findings and test
limitations are in [SECURITY_PHASE33.md](SECURITY_PHASE33.md). Phase 33 starts
at `3e1bae3`, preserves the Phase 32 NSS work: softoken/PKCS#11, the SQLite
certificate database, X.509 verification and a controlled NSS TLS/HTTPS
fixture. It does not claim production TLS, a public trust store or Gecko.

| Control | Status | Result / qualification |
| --- | --- | --- |
| SMEP / SMAP | ENFORCED AND GUEST-TESTED (configuration) | CPUID-gated CR4 bits on BSP and APs; live check `SMEP=on SMAP=on CR4=0x300020`; no deliberate #PF fault-injection control |
| Sandbox process-tree budget | ENFORCED AND GUEST-TESTED | Shared four-process `TreeBudget`; fourth fork returns `EAGAIN`; `/sys/sandbox` reports live/limit |
| Restricted network sockets | ENFORCED AND GUEST-TESTED | Non-`AF_UNIX` `SOCKET` returns `EACCES`; broker-passed descriptors remain usable |
| Restricted clipboard | ENFORCED AND GUEST-TESTED | `CLIP_SET`/`CLIP_GET` return `EACCES`; trusted applications unchanged |
| Kernel memory isolation | ENFORCED AND GUEST-TESTED | NX/W^X/CR0.WP, kernel section permissions, stack guards, validated HHDM copies and fault containment |
| ASLR / KASLR | MISSING | PIE image-base bias only; fixed stack, heap, mmap, TLS and kernel layout |
| Stack canaries / RELRO | MISSING | C builds use `-fno-stack-protector` and `-z norelro` |
| Tree-wide byte quota | MISSING | The four-process cap bounds fan-out, but each process keeps its own frame allowance |
| Package signatures | WORKING | ECDSA P-256/SHA-256 signatures against trusted publisher keys; unsigned and tampered packages are refused. See [APPS.md](APPS.md) and [PACKAGE_TRUST.md](PACKAGE_TRUST.md) |
| Secure Boot / measured boot | MISSING | No signed kernel/initramfs or measured boot chain |
| TIG-SEC-002 | PARTIALLY ENFORCED | Existing barriers remain; COW/file-backed/concurrent-exit revocation is not fully covered |
| Verified TLS/HTTPS | PARTIAL, GUEST-VERIFIED (controlled fixture) | NSS 3.28.6 softoken + SQLite cert DB + libssl handshake with a local test CA; TLS 1.2 only, strong-entropy boot required. No public trust store, TLS 1.3 or Gecko |

Final hardening gates: `cargo xtask lint` and `cargo xtask test` pass;
`ctest --tcg --mem 1024` is **67/67** with `STOATOS_QEMU_CPU=max`;
`firefox-foundation` is **25/25**, and its hostile sandbox probe reports **30
checks, denials=all**. The broader matrix (`security` 6/6 variants, `smoke02`
150/150, `apps` 53/53, `interactions` 114/114, `ux` 135/135, `gui-fault` 47/47,
`bootlimit` 7/7) was run earlier in the phase, before the final sandbox-only
network and clipboard fixes.

Known failures are recorded, not hidden: `firefox-runtime` is **144/144**
after the Phase 32 path-derived inode fix (`fstat` now agrees with `stat`). The
legacy-desktop `smoke` run now passes **97 checks, 0 failed**, including both
boots and Notes persistence.

## Phase 31 Mozilla NSS cryptography (20 November 2026)

| Capability | Status | Evidence / limits |
| --- | --- | --- |
| TCP listener readiness and accept queue | WORKING, GUEST-VERIFIED | An idle listener no longer reports `POLLIN`; a listener owns four sockets on its port and queues four completed connections. `cargo xtask listentest --tcg --mem 512` (14/14) drives real host-to-guest connections through QEMU's forwarded port: idle poll 0, nonblocking `EAGAIN`, blocking accept, four pending, the fifth dropped on overflow, and a further accept after overflow |
| Authentic Mozilla NSS freebl | WORKING, GUEST-VERIFIED | NSS 3.28.6 from the SHA-256-pinned Firefox 52.9.0esr source: 21 freebl + 3 nssutil objects, 380/127 KiB, linked with NSPR 4.35. `cargo xtask nss --tcg --mem 512`: 33 checks, `fail=0` (SHA-256/384/512 FIPS vectors, HMAC RFC 4231, AES SP 800-38A, RSA PKCS#1 verify plus tampered/wrong-digest/truncated rejection, DRBG output) |
| Platform RNG and wall clock | WORKING, GUEST-VERIFIED | NSS's `RNG_SystemRNG` reads the kernel CSPRNG via `getrandom`; `RANDOM_INFO` reports **weak, 256 bits, no RDRAND** on QEMU's default CPU and **strong, 4352 bits, 64 RDRAND words** with `STOATOS_QEMU_CPU=max`. RTC wall clock is plausible (2026-11-20 UTC). TLS must not be enabled on a weak boot without an explicit policy |
| NSS softoken, certificate DB and X.509 (Phase 32) | WORKING, GUEST-VERIFIED | `pkcs11` 24/24, `nssinit` 11/11, `nssdb` 9/9 and `certverify` 34/34. Mozilla softoken/PKCS#11, SQLite `cert9.db`/`key4.db`, trust flags, CA→intermediate→leaf validation, SAN hostname, expired/not-yet-valid/untrusted/tampered/missing-chain rejection and persisted-DB reopen |
| NSS TLS and HTTPS (Phase 32) | PARTIAL, GUEST-VERIFIED (controlled fixture) | `STOATOS_QEMU_CPU=max cargo xtask nsstls --tcg --mem 1024` passes 34 checks: verified TLS 1.2 (`TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256`), real HTTP/1.1 GET and Content-Length-framed response, repeated rejection of expired/not-yet-valid/wrong-name/untrusted/interrupted handshakes, rejection of an abrupt post-handshake truncation, clean shutdown. RFC/Gecko/public-web claims remain out of scope |
| Product image | UNCHANGED | 128 MiB bootlimit 7/7; product initramfs 2 605 KiB, payload 5 867 KiB. NSS is a separate validation image and is not in the product boot |

## Audio (3.x)

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| AC'97 output driver (PCI probe, codec unmute, 32-descriptor bus-master ring, tick refill, idle stop) | WORKING, GUEST-VERIFIED | `cargo xtask audiotest --tcg --mem 512` (18/18): codec `0x83847600` found and unmuted, engine started, 48 000 frames played with one wait, 47 975 frames of continuous tone in the recording with no gap of 5 ms, rms 4019, 437.5 Hz measured for 440 Hz; twelve hostile API calls (bad lengths, null/unmapped/kernel pointers, out-of-range control values) all refused with the device state and the caller's buffer unchanged. QEMU `AC97` + `-audiodev wav` only; physical hardware untested (see [AUDIO.md](AUDIO.md)) |
| System mixer, 64 KiB ring, software gain and mute | WORKING, GUEST-VERIFIED | ABI 1.16 calls 120-122; `tone` plays a 440 Hz tone that the emulator's WAV output records (see the row above); the ring holds 32 768 frames (682 ms) and the engine window 16 384 (341 ms) |
| Panel output indicator and click-to-step volume | WORKING (visual, only where a codec exists) | `TaskbarHit::Volume`; not drawn at all on images without audio, so every other panel is unchanged |
| Native players and further formats | NOT IMPLEMENTED | one Ring 3 player (`tone`); no WAV/MP3/Ogg decoding, no capture, no HDA/USB/virtio-snd, no resampling |

## Phase 29 system-wide text engine (20 November 2026)

| Capability | Status | Evidence / limits |
| --- | --- | --- |
| Shared userspace text library | WORKING, GUEST-VERIFIED | `libstoattext.a` (286 KiB, 11 objects) behind `userland/text/stoat_text.h`: engines, multi-face fallback, shaping, drawing, caret/hit/visual mapping and a bounded cache. `crates/stoat-text` is the safe Rust wrapper. No IPC service, no kernel font parser |
| Unicode bidi (UAX #9) | WORKING, GUEST-VERIFIED | ICU 58.2 `ubidi`/`ubidiln` + `ubidiwrt` compiled from the Firefox 52.9esr tree; `text-suite`: RTL base, L2 visual order, mixed paragraph (4 runs, levels 0–2), digits, LTR tail |
| Per-cluster font fallback | WORKING, GUEST-VERIFIED | Two faces; `fallback-arabic`, `fallback-mixed-script`, `font-absence`; shaped Notes reports `faces=2 fallback=1 missing=0` |
| Layout correctness | WORKING, GUEST-VERIFIED | `caret-roundtrip`, `caret-ends`, `visual-map`, `grapheme-cluster`, `ligature-cluster` over shaped clusters; Notes places glyphs in visual cells |
| Native engine suite | PASS | `cargo xtask text-suite --tcg --mem 512`: **25/25**, including 51/51 malformed font inputs and null-argument/lifecycle checks |
| Shaped Notes | PASS | `cargo xtask notes-text --tcg --mem 1024`: **14/14**; 67 glyphs in the first row, bidi row `base=1 max_level=2 runs=5 glyphs=59 clusters=57 missing=0`, ink on 75 rows; initramfs 3,757 KiB, ELF 1,466,328 bytes |
| Installable package | VALIDATED, NOT GUEST-INSTALLED | `cargo xtask text-package`: `stoat.notes.text-1.0.0.sapp`, 1,941 KiB, 4 files (ELF + fonts under `share/`) |
| Release size guard | PASS, MEASURED | `app-sizes --release`: `stoat-terminal` 385 KiB (release guard now 400 KiB); next largest app 289 KiB. The measurement is recorded, not hidden by a blanket increase |
| Second desktop-app integration | NOT IMPLEMENTED | Only the C demo and shaped Notes use the archive; Help and the product apps remain on their existing bitmap paths |
| Product image | NOT SHIPPED | The 128 MiB boot and 2,800 KiB module budget are unchanged; shaped Notes remains a separate fixture/package |

## Phase 28 native typography (19 November 2026)

| Capability | Status | Evidence / limits |
| --- | --- | --- |
| Real FreeType 2.7.1 | WORKING, GUEST-VERIFIED | Built from the Firefox 52.9esr tree (TrueType, CFF/OpenType, SFNT, autofit, smooth/raster1; no Type 1, BDF, PCF or WOFF/gzip). `fontdemo` loads Inter and Noto Naskh faces, maps code points, rasterizes 13–72 px grayscale glyphs and reads unscaled/hinted metrics. 14 archive objects |
| Real HarfBuzz 1.4.1 | WORKING, GUEST-VERIFIED | Built with `HAVE_OT`, `HAVE_FALLBACK`, `HAVE_UCDN`, `HAVE_FREETYPE`; UCDN files SHA-256 verified; `HB_NO_MT`. `hb_ft` bridge plus `hb_ot_font_set_funcs`. 35 archive objects incl. UCDN |
| Native Unicode text in a StoatGlass window | WORKING, GUEST-VERIFIED | **Stoat Type** C app presents a 960×600 ARGB client surface through GUI syscall 18; QEMU framebuffer inspected. Latin, connected Arabic, harakat, right-aligned run and a 72 px lam-alef `rlig` pair are visible |
| Complex-script shaping | WORKING, GUEST-VERIFIED | Noto Naskh `init`/`medi`/`fina`; `لا` produces two `.rlig` glyphs (checked against `-rlig`); `مُ` has a zero-advance damma with a non-zero GPOS offset; Inter `AV` kerns; `q` + U+0301 positions a mark; `!?` + `dlig` becomes U+203D |
| Glyph cache | WORKING, GUEST-VERIFIED | 512-entry / 2 MiB LRU; final run 892 hits, 259 misses, 0 evictions, 36,162 bytes. Allocation failure is a miss; bitmaps are freed before faces |
| Font discovery | PARTIAL | Scans `/usr/share/fonts/stoat` (8 faces, 16 MiB each), filename family/style, per-line coverage selection and a missing-glyph check. No fontconfig, aliases, weight matching or per-cluster fallback |
| Malformed-font handling | WORKING, GUEST-VERIFIED | Truncated/64-byte faces fail; 48 deterministic table/outline mutations load/rasterize/free without a crash. Userspace only; kernel font attack surface unchanged |
| Full text layout | NOT IMPLEMENTED | No bidi paragraph reordering, line breaking, grapheme clusters, justification or mixed-direction runs. HarfBuzz shapes an RTL run; it is not a bidi engine |
| Integration into Notes / other Rust apps | WORKING, GUEST-VERIFIED (feature-gated) | `stoat-notes-text` is the same Notes app with `shaped-notes`: `crates/stoat-text` wraps a C FreeType/HarfBuzz bridge, loads JetBrains Mono through the VFS, shapes each row at 13 px and composites into the Notes canvas. `cargo xtask notes-text --tcg --mem 1024` passes **11/11** (67 shaped glyphs, 27 rasterised, ink on 51 rows, Notes raised above the Terminal before capture). The 1,351,640-byte binary is a separate 1024 MiB fixture, not the product image; other Rust apps and product Notes still use the `fontdue` bitmap path |

The graphical gates are `cargo xtask typography --tcg --mem 1024` (**26/26**: 18
guest invariants plus eight harness checks) and `cargo xtask notes-text --tcg --mem
1024` (**11/11**: engine, VFS document, shaped/rasterised glyphs, Notes raised
above the Terminal, client-area text and 51 text rows). Evidence is written to
`build/typography/` and `build/notes-text/`. Both are separate 1024 MiB fixtures;
the 128 MiB product image, its 2,800 KiB module budget and its font bitmap tables
are unchanged, and product Notes remains bitmap-only. ICU, full bidi/layout,
per-cluster fallback and Gecko's graphics/font adapters remain missing, so no
Firefox/Gecko execution is claimed. Details and limitations are in
[TYPOGRAPHY.md](TYPOGRAPHY.md).

## Phase 2 native runtime (13 November 2026)

See [RUNTIME_PHASE2.md](RUNTIME_PHASE2.md): dynamic linking (in-process loader), libm (musl), advisory file locks (ABI 1.14), `mkstemp`/`pread` and friends, C++ exceptions/RTTI/unwinding, localized libc++ streams and Rust `std` are **WORKING** and guest-verified by `cargo xtask firefox-runtime` (144 checks after Phase 23, including the libpng port). The genuine Mozilla SpiderMonkey shell is linked and **GUEST-VERIFIED** by `cargo xtask js` (26/26 checks, real WebAssembly execution/memory/trap, two launches with Baseline/Ion enabled). Firefox/Gecko is not ported.

## Phase 23 native platform expansion (18 November 2026)

| Capability | Status | Evidence / limits |
| --- | --- | --- |
| ABI 1.17 `MREMAP` (call 123, feature bit 26) | WORKING, GUEST-VERIFIED | Private mappings only: in-place grow/shrink, `MREMAP_MAYMOVE` moves that preserve frames and COW bits, `MREMAP_FIXED` only into free space, rollback on failure; shared mappings refused. libc `mremap`; `mremaptest` in `ctest`. No `MREMAP_DONTUNMAP`, no shared remap |
| ABI 1.18 `timerfd` (calls 124-126, feature bit 27) | WORKING, GUEST-VERIFIED | Monotonic one-shot/periodic timers as real open-file descriptions, `TFD_NONBLOCK`/`TFD_CLOEXEC`, relative or absolute (`TFD_TIMER_ABSTIME`) deadlines, accumulating `u64` expiration reads, blocking read, `POLLIN`/`epoll`. `timerfdtest` proves a re-armed timer wakes a sleeping `epoll_wait` (62 ms wait, result 1) rather than its 500 ms timeout. `CLOCK_REALTIME` and `TFD_TIMER_CANCEL_ON_SET` refused |
| Readiness wake for timers | WORKING, GUEST-VERIFIED | The scheduler advances timers each turn and wakes `poll`/`epoll_wait`/blocking timer readers when at least one expires; the wait rescans without treating the wake as its own timeout. Verified by `timerfdtest` and `iowait` |
| Genuine libpng 1.6.26+apng from the Firefox 52.9.0esr tree | WORKING, GUEST-VERIFIED | Compiled unmodified from `build/ext/firefox-52.9.0esr/media/libpng` against StoatOS zlib; `c-rt-png.elf` writes, re-reads and validates a PNG, pixel-exact, and refuses truncated/corrupt data. 8 `png-*` checks in `cargo xtask firefox-runtime` (144/144). Provenance and limits in `userland/ports/libpng/README.md` |
| Native C regression gate | PASS | `cargo xtask ctest --tcg --mem 1024`: **66/66** checks, two boots, including the new `dynamic-elf` gate (21 `dlphase` checks). The 3717 KiB C-test initramfs is a declared large fixture at 1024 MiB; the 128 MiB product budget is re-verified by `bootlimit` after being re-measured to 2800 KiB |
| Executable PIE, `PT_INTERP` and shebang scripts | WORKING, GUEST-VERIFIED | `ET_DYN` static PIE with a kernel-chosen bias and kernel-applied validated `RELATIVE` relocations; a real `/lib/ld-stoatos.so` interpreter loads `DT_NEEDED`, binds the executable first and enters `AT_ENTRY`; library constructors/destructors run; `#!` scripts execute through the native `c-tsh`. `dlphase` exercises all of it through `execve`, plus child crash/SIGKILL reaping, `WNOHANG`, double-reap `ECHILD` and failed-exec rollback. Limits: no `dlopen` in a prelinked process, no `PT_TLS` libraries, no IFUNC/symbol versioning; image-base randomization only (not full ASLR) |
| Desktop and scheduler regression | PASS | `cargo xtask smoke02 --tcg --mem 1024`: 150 checks, 0 failed across two boots, including GUI benchmark, IPC, persistence and resource exhaustion |

The earlier `mremap`-missing note in the phase-1 text and the `timerfd`-missing note in the Firefox matrix are superseded by these rows. Threading, `pthread_detach`, dynamic linking, SQLite, NSPR and SpiderMonkey were already present and are not re-claimed here.

## General-purpose OS foundations (15 November 2026)

The 3.1 hardware phase adds real firmware and bus discovery rather than another
QEMU-specific probe. See [GENERAL_PURPOSE_OS.md](GENERAL_PURPOSE_OS.md) for the
full matrix and [VALIDATION.md](VALIDATION.md) for the evidence.

| Area | Status | Evidence / limits |
| --- | --- | --- |
| ACPI RSDP/RSDT/XSDT/FADT/MADT/MCFG/HPET discovery | GUEST-VERIFIED + HOST-TESTED | `cargo xtask hardware --tcg --mem 512` on q35 and pc; malformed/truncated host tests; no AML or power management |
| PCI/PCIe enumeration | GUEST-VERIFIED | ECAM on q35, CF8/CFC on pc; vendor/device/class/BAR/MSI-X data and `/sys/pci`; bridges are implemented but not populated in the current variants |
| IOAPIC routing | GUEST-VERIFIED | vectors `0x60..=0x7f`, redirection entries, mask/unmask, GSI translation, cleanup and accounting; q35 INTx variants prove a real virtio-blk completion through GSI 23/vector `0x60`; pc fallback verifies the PIC path. The boot check now waits on the interrupt counter alone and collects the request afterwards, so delivery is not scored by whether the handler or the boot-time poller reaped first (`polled_during_verify=0`); 23/23 on `q35-ioapic-intx-smp2` in three runs | single BSP; no ACPI `_PRT`; test-only PCI INTx selection |
| CPU topology and AP startup | GUEST-VERIFIED | MADT reports 1/2/4 CPUs; on `q35-smp4-user` all 3 secondaries start and four Ring 3 threads run on all four CPUs (`distinct_cpus=4`). The same test passes on 2 vCPUs, and the 1-vCPU baseline still boots | physical firmware unverified |
| Read-only installer planning | GUEST-VERIFIED | `/sys/install`, `/sys/acpi`, `/sys/pci`; GPT/ESP fixture; `destructive_install=disabled`; no write path |
| Desktop system information | GUEST-VERIFIED (visual) | System tab shows kernel/revision, uptime, firmware, interrupts, network, RAM, PCI, storage and CPUs; System Information reads `/sys/block` through `block_summary()` and displays the live count/read-only/total bytes (`02-08-about.png` in the smoke02 run81 evidence); scrolling reaches longer rows | CPU usage unavailable and shown as not measured; AHCI/NVMe units are not present in the ordinary desktop fixture |
| USB HID keyboard and mouse | GUEST-VERIFIED | `q35-usb-hid` and `q35-usb-hid-fs` pass 36/36: genuine xHCI EP0 control transfers, device/configuration/HID descriptor reads, boot keyboard and mouse reports, Terminal typing, StoatGlass focus/click/wheel and disconnect/reconnect; the test image disables PS/2 | boot protocol only; no hubs, report-ID parsing or xHCI interrupt path |
| USB system information | GUEST-VERIFIED | System Information calls `usb_summary()` and shows `xHCI ready, 2 HID device(s): keyboard ready, mouse ready`; `/sys/usb` reports controller BDF, ports, slots, vendor/product, interface/class, endpoint, driver and status; retained screenshot `build/validation/hardware/q35-usb-hid/desktop-usb.png` was inspected | the row is one summary line; per-device detail is in `/sys/usb` |
| AHCI/NVMe reliability | PARTIAL | read-only drivers still pass 27/27 each with repeated reads, invalid/unaligned rejection and GPT/ESP discovery; failed commands return errors rather than fabricated data | no controller timeout-injection fixture; interrupt completion, writes and flush remain absent |
| PCI resource ownership | GUEST-VERIFIED | exclusive device/BAR `Claim`, conflict rejection, ownership report and probe rollback; virtio-blk claims its function and I/O BAR | no hotplug and no generic driver-match registry |
| Physical hardware | BLOCKED | no physical boot was performed |

## Phase 2F stabilization (14 November 2026)

The validation image builder now honors `CARGO_TARGET_DIR`, so a smoke run cannot silently boot a kernel from an older build; the previously reported Terminal trailing-space failure was caused by that stale image and the unweakened assertion passes on corrected release 128/512 MiB and debug 256/512 MiB images. The full supported regression matrix is green except the debug `legacy-desktop` image at 128 MiB, which does not reach the kernel; release 128 and debug C tests at 128 pass. Removing runtime-only C++/SQLite/dynamic test binaries from the C-gate image raises its debug initramfs margin from 6 KiB to 81 KiB (3247/3328), and nettest now boots a 2513 KiB image instead of failing the budget. SpiderMonkey remains **GUEST-VERIFIED** at 26/26; NSS now has guest-verified PKCS#11, certificate validation and a controlled TLS 1.2 fixture, while Gecko, Necko and Firefox remain **NOT IMPLEMENTED**.

## Boot and kernel

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| UEFI boot via Limine v12.9.6 (base revision 6) | WORKING | boots in QEMU/OVMF every run; Limine and its EFI binary are pinned by SHA-256 |
| BIOS (legacy) boot | NOT IMPLEMENTED | the image contains no BIOS stage; kernel itself is firmware-agnostic |
| Higher-half kernel, own stack with guard page | WORKING | self-test; stack-overflow fault test hits the guard page |
| Boot-info validation | WORKING | missing HHDM/memmap/kernel address panic with a message |
| GDT, TSS, IST stacks, IDT | WORKING | breakpoint round trip at boot; #DF on IST proven by the stack-overflow test |
| CPU exception diagnostics | WORKING | page-fault and double-fault tests check text and on-screen report |
| Fatal-error screen + serial report + backtrace | WORKING | screenshot-verified in all three `--fault` runs; framebuffer must be 32 bpp XRGB, else serial only |
| Panic and allocation-failure handlers | WORKING | `--fault oom` exhausts memory: the allocator logs the request, `alloc` panics, the fatal screen is drawn without allocating |
| Kernel panic-site audit | GUEST-VERIFIED (probes), HOST-VERIFIED (inventory) | `tools/panic_inventory.py` inventories 331 production sites across the kernel and linked in-tree crates: 0 reachable panic macros, 208 justified fatal invariants, 116 boot self-tests, 7 legacy-browser exclusions. The adversarial re-audit fixed three avoidable abort paths: NVMe `CAP.DSTRD` and xHCI capability-offset MMIO windows now go through checked `drivers::bounds` helpers, and `TRACE_WAIT` returns `EAGAIN`/`EBUSY` instead of `expect`ing. `drivers::bounds::selftest` runs at boot and logs `driver MMIO bounds: PASS`; every hardware variant asserts it, and `stoat-util` host tests exercise hostile stride/out-of-BAR/overlap values. `syscall-test` exercises malformed mmap/mremap/mprotect/munmap/madvise/sigaltstack/shm/socket/GUI/ABI inputs through `int 0x80`; the `panic-safety probes PASS` marker is asserted by the scenario and SMP hardware gates. Final `cargo xtask security --tcg --mem 1024` run: host tests pass, 70/70 C checks, 7/7 hardware variants including q35-smp8-user, and 0 incomplete TLB barriers. No blanket panic replacement and no silent-error conversion. Residual: allocator exhaustion is still fatal, no malicious-device fixture or IOMMU, and stock QEMU cannot inject hostile `DSTRD`/capability offsets, so those values are covered by the shared boot/host checks rather than a hostile emulated device. |
| Serial logging, in-memory log ring (`dmesg`) | WORKING | |
| Timer: PIT 1 kHz tick, uptime | WORKING | QEMU/TCG on Windows delivered only ~10 % of the ticks while the VM idled (measured: 6,724 after 69 s). The PIT stays the clock while it keeps up; if it lags by more than 10 % + 100 ms the TSC (calibrated against PIT channel 2) becomes the clock. Host-tested selection logic; effect seen in the serial log; accuracy of the calibration on real hardware is untested |
| RTC wall clock (UTC) | WORKING | read once at boot, advanced by uptime; shown in the taskbar |
| Local APIC virtual wire for PIC interrupts | WORKING | required for any legacy IRQ on Limine base revision 5+ |
| IOAPIC identification | WORKING | `arch::apic::init_ioapics` maps and reads each MADT IOAPIC ID/address/GSI base/redirection count; local APIC ID is used as the destination | one IOAPIC exercised on QEMU |
| IOAPIC routing, LAPIC timer | PARTIAL | IOAPIC INTx routing works on q35 and is guest-verified end to end; test-only swizzle/GSI selection is forced in the `ioapic-intx-test` image; pc restores the PIC fallback | LAPIC timer is **NOT IMPLEMENTED**; no ACPI `_PRT`, no shared IRQ chains, no production device route beyond virtio-blk |
| MSI-X | PARTIAL | used by virtio-blk only: the table entry is programmed by hand (vector `0x50` to the boot CPU's local APIC, acknowledged there). Verified on QEMU q35 by a boot self-test and by 42,000+ interrupts under load; no MSI, no other device, no real hardware |
| Synchronisation primitives | PARTIAL | IRQ-disabling spin lock, Once, fixed child-exit wait queue, a sleeping mutex (`KMutex`) and user futex wait/wake (at most 64 waiters per process); `stoat-rt` adds futex-backed Mutex and Condvar. No priority handling or POSIX semaphores |
| Preemptive multitasking | WORKING | four-tick round-robin scheduling of desktop, processes and sibling threads, with a one-shot hint to the task a `fork` created or an exit just woke; timer counts, TLS values and comparable service checked. A `fork` + `wait` pair costs two ticks plus switch latency (measured under TCG: 18-20 ms, see [VALIDATION.md](VALIDATION.md)); hardware latency is unmeasured |
| Kernel threads | PARTIAL | the desktop plus two more: an idle thread (halts the CPU) and the filesystem worker. A thread marks itself asleep with interrupts off and yields through a kernel-only vector, so a wake-up from an interrupt cannot be lost; timed sleeps are woken on the tick. No general thread-creation API for drivers, 256 KiB worker stack without a guard page. User system calls still run to completion on one shared stack; only file system calls are handed to the worker |
| SMP | GUEST-VERIFIED (acceptance workloads), PARTIAL (general policy) | Limine-MP AP startup; per-CPU current/idle tasks, TSS/IST stacks and FPU setup; shared SMP run queue with owner/pinning; BSP timer broadcast reschedule IPIs; four real Ring 3 threads ran on all 4 CPUs; `smp-mem-test` completed 600 four-page allocate/write/verify/release rounds with `errors=0` on 4 and 2 CPUs; `cargo xtask smp` passes 7/7, including an eight-vCPU boot with all seven APs acknowledging a TLB broadcast. Single-vCPU fallback passes. Only the exact trusted `/bin/smp-*.elf` acceptance images (and children of an already-unpinned acceptance process) run unpinned; ordinary command-line and window-owning apps, their forks and kernel workers stay on CPU 0 while the broader SMP corruption investigation remains open. Frames freed once APs are online wait in a 16,384-entry quarantine until a timer-driven sequence-stamped shootdown is acknowledged by every online CPU; reclamation now drains against the sequence of the barrier it completed, not a newer concurrent publisher's epoch, and the publisher critical section is non-preemptible so a suspended desktop task cannot leak its per-CPU barrier state to another task. Limits: global syscall lock, COW/file-backed/shared-memory live revocation remains incomplete, BSP-owned device IRQs, no per-CPU LAPIC timer and no IOMMU. See `ARCHITECTURE_HARDENING.md` and `SECURITY_AUDIT.md` |

## Memory

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| Physical frame allocator | WORKING | 2048-frame stress, contiguous 2 MiB, zeroing, double-free detection (self-test + host tests) |
| Own page tables, direct map, W^X kernel image | WORKING | self-test checks section permissions |
| Write-combining framebuffer mapping (PAT) | WORKING | mapping set up at boot; performance benefit not measured |
| Stack guard pages | WORKING | self-test + overflow fault test |
| 128 TiB userspace and VMA table | WORKING | the whole canonical lower half; non-overlapping image, stack, TLS and mmap windows; at most 256 VMAs and a 16 GiB reservation; overflow-checked ranges; `vmtest` (high addresses, boundaries, partial unmap, split/merge) |
| Demand-paged anonymous memory | WORKING | `MMAP` records a VMA and commits a zero-filled frame on the first access; untouched pages cost nothing; OOM at commit kills only the faulting process (137); frames return on unmap and teardown. `vmtest`, `mmaptest`, `lowmem` |
| Unified regular-file page cache (ABI 1.7) | WORKING | path-keyed, 64 MiB / 16,384 frames; shared mappings install one cache copy, clean unmapped files are evictable, dirty or mapped files are retained; `/sys/pagecache` reports hits, misses and writebacks. Ordinary reads bypass the cache; cached `read`, descriptor `write` and `WRITE_FILE` are coherent with mappings. No inode identity, so mapped paths cannot be renamed/removed/truncated (`EBUSY`). `cachetest`, `forktest` |
| File-backed mappings | WORKING | `MAP_SHARED` regular files now map cache frames across processes, survive descriptor close, support offsets/beyond-EOF zero fill, and write back via `msync`/`fsync`. `MAP_PRIVATE` is a 64 MiB eager snapshot that never writes back. Writable shared mappings require a writable descriptor; read-only mappings cannot be made writable. `mmaptest`, `cachetest` |
| Named shared memory | WORKING, GUEST-VERIFIED | `shm_open`/`shm_unlink`/`ftruncate` + `MAP_SHARED`: 16 objects, 32 MiB each, lazy shared frames, descriptor and mapping references, unlink lifetime; two guest processes exchange data and 10,000 atomic increments (`shmtest`). Cross-sandbox-root isolation is guest-verified by `shmiso` (TIG-SEC-058) |
| POSIX signals | WORKING (subset) | `SIGSEGV`, `SIGILL`, `SIGFPE`, `SIGTERM`, `SIGINT`, `SIGKILL`, `SIGUSR1/2`, `SIGCHLD`, `SIGPIPE`; process-wide handlers and blocked mask, handler return trampoline, `SIGSEGV` repair, parent sees `SIGCHLD`, `SIGPIPE` generated by writes and sends whose reader is gone (status 141 by default, `EPIPE` when ignored), a blocked system call interrupted by a delivered signal reports `EINTR` instead of restarting silently. `SA_SIGINFO` delivers `siginfo_t` with the real CR2 fault address and a writable `ucontext_t` whose register edits are applied on return; `sigaltstack`/`SA_ONSTACK` run handlers on a validated alternate stack with nested restoration (guest `sigtest`). No queued signals, `SIGSTOP`/`SIGCONT` job control, `sigpending`/`sigsuspend`, per-thread masks; `SA_RESTART` is accepted but has no effect. `sigtest`, `sigtest-unhandled`, `fdtest` |
| Event-driven I/O (ABI 1.11) | WORKING | `poll` answers for every descriptor kind (sockets, pipes, console, files, directories, event counters) through one readiness function, and reports a timeout as zero ready descriptors after about the requested time; `eventfd` counters (counter and `EFD_SEMAPHORE` modes, overflow refused); `epoll_create1`/`epoll_ctl`/`epoll_wait` with level-triggered, `EPOLLET` and `EPOLLONESHOT` entries, 128 registrations per set, 64 records per wait, and a set bound to the process that created it. Waits are interruptible and woken by another process's I/O. `iowait`, `unixsockettest` |
| Kernel heap with growth | WORKING | self-test grows 16 → 36 MiB and checks for leaks |
| Reclaiming bootloader memory | WORKING | everything Limine marks reclaimable is returned to the allocator once boot data has been copied: about 50 MiB of a 128 MiB machine (128 MiB, Terminal + Files + Notes + About open: 145 free frames before; 12,767 after the reclaim; 11,413 in the final tree, see PERFORMANCE_0.3.md). Bootloader memory above the allocator's range (top of RAM on bigger machines) and memory below 1 MiB stay withheld |
| Operation with little RAM | WORKING | the full smoke02 scenario (six isolated apps, threads/TLS selftest, Notes save and reopen, clipboard, process termination, file operations, 16 MiB I/O under load, hostile clients, persistence across a reboot) passes at 128 and 512 MiB in the 0.4 debug build (140 of 140 each). The historical 0.3 release run passed 138 checks at 128 MiB. 124 MiB and below do not boot (nothing reaches the kernel; cause not investigated) |

## Userspace and process lifecycle

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| Ring 3 entry/return, TSS privilege stack, int80 ABI v1 | WORKING | standalone Rust ELF programs enter with CS 0x23, call syscalls, sleep/wait and exit |
| Private address spaces and kernel isolation | WORKING | distinct CR3s; supervisor/null/read-only/NX fault probes terminate offenders while desktop survives |
| ELF64 loader | PARTIAL | bounded static x86-64 ET_EXEC, W^X/BSS, validated PT_TLS initial-exec template; host tests; no dynamic linking or runtime relocations |
| User buffer validation | WORKING | null, supervisor, noncanonical, overflow, unmapped/cross-page, read-only output and freed-pointer probes |
| Preemptive context and FPU state | WORKING | two 350 ms CPU-bound workers without yield/sleep during load; repeated timer switches preserve different x87/XMM15 sentinels |
| Sleep, child wait and wake-up | WORKING | atomic fixed-capacity wait queue; live child wait and delayed wait after memory reaping; no guard held across transfer |
| Exit, kill, PID and metadata | PARTIAL | 512 task slots (desktop, two kernel threads, 128 process leaders, up to 64 threads per process), monotonic PID/TID; thread join releases its stack and TLS; process status retained until collected; no credentials/job control. `many-processes` starts 125+ sleepers and reaps them |
| `fork` and copy-on-write (ABI 1.8) | WORKING | single-threaded leader gets a COW copy of private page tables and VMA records, inherited descriptors/open-file offsets, cwd, static TLS, signal dispositions and mask; pending signals and capabilities/window identity are cleared. Child returns 0, parent gets the PID, shared mappings stay shared, child status is reaped. `forktest`; no `vfork`, `clone` or multithreaded fork. With `execve` (ABI 1.10) the standard `fork`+`exec`+`waitpid` sequence works end to end (`exectest`, `orphantest`, and the native `execrun` launcher used by the Terminal). `smp-mem-test` adds eight cross-CPU rounds: parent and child on different CPUs write the same inherited page and neither observes the other's bytes (26/26; `COW PASS rounds=8 cross_cpu=8`). A disposable negative control that kept the page writable made the child's stack write corrupt the parent, which panicked |
| Memory allocation/free and cleanup | WORKING | private zeroed pages, first-fit reuse, 128 reuse cycles; exact free-frame accounting on inactive-space destruction |
| Native Rust runtime | PARTIAL | stoat-rt wrappers, entry/panic, Pages, threads, TLS startup, futex, Mutex/Condvar, time and filesystem helpers; not std/libc or a general heap allocator |
| Standard input/output | PARTIAL | ABI 1.0: stdout serial/dmesg; 256-byte nonblocking stdin routed by terminal/process adapter. ABI 1.1 adds descriptors 0-2 with redirection and pipes (below); no tty, no line discipline, console input never reports end of file |
| Graphical IPC (surface protocol v1) | WORKING | all product desktop apps are Ring 3 clients: process-owned windows, 64-event bounded queues, focus/resize/close/overflow events, handle ownership; smoke02 (150 checks) and the hostile `gui-probe`/`gui-flood` clients. Pixels travel by validated copied tiles (the fallback) or through shared buffers (next row) |
| Shared-memory window surfaces | WORKING (single-CPU validated) | two buffers in one contiguous run mapped user RW+NX; flip protocol (compositor reads only the front buffer, client draws only the back one), banded compositor read with restart on flip, reference-counted frames freed after window destroy, process exit, kill or crash, kernel-copy-free present. `surface-probe` (hostile client: invalid/foreign/stale handles, malformed and overflowing requests, wrong-buffer presents, kernel calls given pointers into a surface, quota, 40-cycle churn, NX execute, use after destroy, crash and exit while mapped) passes in smoke02; the product apps use it by default. Measured effect in [PERFORMANCE_0.3.md](PERFORMANCE_0.3.md). Limits: the refcount/flip protocol was designed and tested on one CPU and is not yet re-validated with compositor and client on different CPUs; memory per window is unchanged (two buffers either way), no shared surfaces between processes, resize shows the carried-over old pixels until the client redraws, no GPU or dmabuf-style import |
| Process capabilities | WORKING | kill/power/launch/settings refused with `-1` for unprivileged processes; input only to own children; `cap-test` from Ring 3 |
| Filesystem write policy | WORKING | userspace can only modify `/home` and `/tmp` (`-13` elsewhere, `..` resolved first); `cap-test` and host tests. No users or per-file permissions |
| Resource exhaustion | WORKING | a 1.25 GiB lazy reservation commits only touched pages; the 128-process-leader table and the window/surface budget fail with errors and recover; physical OOM is exercised by `lowmem`; frames return (`exhaust-test`, `many-processes`, `lowmem`; TCG 512/128 MiB, see VALIDATION.md) |
| Fault containment | PARTIAL | tested supervisor/null/text/NX/SYSCALL/CLI faults and a crash with an open window; faults in the kernel-hosted desktop, compositor or drivers, and kernel allocation exhaustion, remain fatal |
| Extended CPU state | PARTIAL | per-thread IA32_FS_BASE and FS-relative TLS work; FSGSBASE remains disabled for userspace and AVX/XSAVE are unavailable |

## C programs and the POSIX-style runtime (0.7)

Evidence: `cargo xtask ctest` (guest-side `ctest: PASS` lines, two boots on one data disk), host unit tests,
and the smoke02 Terminal steps. Details and limits: [C_PROGRAMS.md](C_PROGRAMS.md),
[POSIX_COMPATIBILITY.md](POSIX_COMPATIBILITY.md), [ABI.md](ABI.md#abi-11-additions).

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| ABI 1.1 (calls 57-72, `ABI_INFO`) | WORKING | all of 0-56 unchanged; `abi-info` guest check; C header and Rust numbers compared by a host test |
| File descriptor table (open, close, read, write, lseek, fstat, dup, dup2, fcntl, readdir) | WORKING | 128 per process, 1024 shared descriptions, 64 pipes, shared positions across `dup`/inheritance, lowest-number reuse, `EBADF` on stale or out-of-range numbers (host tests in `stoat-fd`; `fdtest`, `fileio`, `badptr` in the guest). Files are identified by path (no inode handle) |
| Concurrent use of one descriptor from several threads | WORKING | `threads`: shared read position and `O_APPEND` writes from two threads, no block read twice or lost, no record torn |
| Descriptor cleanup on exit, crash and kill | WORKING | `descriptor-cleanup-exit/-crash/-kill`: `/sys/files` counts return to the starting values |
| Pipes (blocking, non-blocking, EOF, `EPIPE`) | WORKING | 4 KiB buffer, 64 per system; 20,000 bytes between two processes, a 50,000-byte file through a pipe, redirection to a file. Readiness through `poll`/`epoll`, and through libc `select` since the POSIX `select` completion below |
| `SPAWNV` with argv, environment, working directory and descriptor map | WORKING | `arguments-environment-cwd`, `cwd-inherited`, `spawn-failures`, `badptr` (malformed requests) |
| System V initial stack, `PT_GNU_STACK` size, `fs:0` thread pointer | WORKING | `args`, `misc` (`&errno` needs `fs:0`), host tests of the layout builder and the ELF parser |
| Per-process working directory | WORKING | `fileio`, `args` |
| Wall-clock and monotonic `CLOCK_GETTIME` | WORKING | `misc`; wall time is the RTC read once at boot plus uptime |
| C library (`userland/libc`) | PARTIAL | WORKING for what POSIX_COMPATIBILITY.md lists as such; not ISO C or POSIX conformant: no real libm (only `trunc`/`floor`/`ceil`/`round`), wide characters (types only), locales, C11 `<threads.h>`, or the full signal set/semantics. Adds `fork`, the full `exec` family (`execve`/`execv`/`execvp`/`execvpe`/`execl`/`execlp`/`execle`, with bounded vectors and `PATH` search), `msync`, `fsync`, `fdatasync`, `socketpair`, `sendmsg`/`recvmsg` with `SCM_RIGHTS`, `eventfd`, `epoll_create1`/`epoll_ctl`/`epoll_wait` and the AF_UNIX, `sys/uio.h`, `sys/epoll.h` and `sys/eventfd.h` headers |
| POSIX threads for C (`pthread_*`, `sem_*`, thread-safe `malloc` and stdio) | WORKING (single-CPU validated) | `pthreads` and `pthread_exit` in the guest (see POSIX_COMPATIBILITY.md and C_PROGRAMS.md): up to 64 threads per process, 64 KiB stacks (larger on request), mutexes (three kinds, timed), condition variables (timed), once, keys, rwlocks, barriers, spin locks, semaphores. Scheduler can place these threads on any online CPU, but the C runtime and multi-threaded libc paths have not been re-validated under SMP. No cancellation or process-shared objects |
| Reuse of finished thread slots and task-table entries | WORKING | found by the `pthreads` test: a join that blocked never released the exiting thread's slot, and entries of finished threads were never reused, so a boot could create only about 150 threads; both fixed in `kernel/src/process.rs` (see ABI.md). The test now creates several hundred threads in one boot |
| clang/lld build (`cargo xtask cbuild`) | WORKING | warning-free under `-Wall -Wextra -Werror`; every ELF is checked against the loader rules |
| C programs in QEMU (hello, arguments, file I/O, heap, formatting, descriptors, hostile pointers, processes) | WORKING | `cargo xtask ctest`: see VALIDATION.md for the counts |
| Crash containment for C programs (null, kernel address, divide, invalid opcode, text write, stack overflow, `abort`, privileged instruction) | WORKING | `crashes-contained`: statuses 142, 142, 128, 134, 142, 142, 134, 141; later processes start normally |
| Malformed executables | WORKING | `malformed-executables`: 117 damaged copies of a real ELF; the kernel refused most and ended the rest, then kept running |
| Process isolation | WORKING | `process-isolation`: two processes map their heap at the same virtual address and each keeps its own bytes while the other runs |
| Low-memory behaviour | WORKING | `lowmem`: hog processes take all but the kernel's 512-frame reserve; allocation fails with `ENOMEM`, kernel services and the desktop keep working, spawn fails cleanly, everything is returned |
| Persistence of C-written files across a hard stop | WORKING | `persistence-written` (boot 1) then `persistence-verified-after-restart` (boot 2): 300,018 bytes verified byte for byte |
| Third-party C software (zlib 1.4 library, `example`, `minigzip`) | WORKING | unmodified source, SHA-256 verified; `zlib-example`, `minigzip-files`, `minigzip-streams` |
| Terminal: run programs with arguments, wait, exit status, `|`, `<`, `>`, `>>`, builtin as first pipeline stage | WORKING | smoke02 steps drive the real Terminal with emulated keys. At most 10 s per command; no job control, `&&`, `;`, variables or globbing |
| Terminal in the kernel-hosted `--legacy` desktop | NOT IMPLEMENTED | reports that external programs need the isolated desktop |
| `pthread_cancel`, C11 `<threads.h>`, per-thread signal masks, dynamic linking, alternate signal stacks, `SIGSTOP`/`SIGCONT` job control, `sigpending`/`sigsuspend` | NOT IMPLEMENTED | sockets arrived in ABI 1.2, anonymous `mmap` in ABI 1.4, demand paging/file mappings in ABI 1.5, signals/shared memory in ABI 1.6, page cache/shared file mappings in ABI 1.7, `fork` in ABI 1.8, AF_UNIX in ABI 1.9, `execve`/`SCM_RIGHTS` in ABI 1.10 and `eventfd`/`epoll` in ABI 1.11 |
| Linux binary compatibility | NOT IMPLEMENTED | not a goal of this release |

## Native runtime for a browser port (0.9)

The 0.9 goal was a native Chromium. **The browser itself is BLOCKED and nothing of it exists** (no source was fetched: the
documented requirement is 100 GB of free disk, this machine has 47-61 GB). What was added are the foundations, each
checked in the guest by `cargo xtask ctest`. The capability matrix, blockers and continuation plan are in
[BROWSER_PORT.md](BROWSER_PORT.md).

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| C++20 with the upstream LLVM libc++ (22.1.8, same commit as the installed clang) | WORKING | `cargo xtask fetch-libcxx` then `cbuild`; `cxxrt`/`rt-cxx` guest tests (containers, strings, smart pointers, `std::function`, `optional`, `variant`, exceptions/RTTI, atomics, mutex, virtual dispatch, TLS), plus a real classic C locale and `std::ostringstream`/`setprecision` verified by `cargo xtask firefox-runtime` (136 checks, seven stream checks). No `<filesystem>`, `random_device` or non-C locales; static linking only |
| Static constructors and destructors, function-local statics, pure-virtual traps | WORKING | `cxxrt`, `cxxrt-static-destructor-at-exit` |
| `mmap`/`munmap`/`mprotect`/`msync`, lazy reservations, file mappings and `MAP_FIXED` | WORKING | ABI 1.5/1.7; 128 TiB layout, demand paging, W^X, partial unmap, VMA split/merge, coherent shared writable file mappings with writeback; `vmtest`, `mmaptest`, `cachetest`, crash modes `guard`, `readonly`, `nx`, `unmapped` (contained page faults, status 142) |
| POSIX signals and names shared memory | WORKING (subset) | ABI 1.6; `sigtest`, `sigtest-unhandled`, `shmtest`; `SA_SIGINFO`/`ucontext_t` with the real CR2 fault address, and validated `sigaltstack`/`SA_ONSTACK` with nested restoration; no queued signals or process-shared synchronization |
| `madvise`, `mremap`, mapping more than 64 MiB from one file call, inode-stable mapping after rename/unlink | NOT IMPLEMENTED | shared regular-file mappings now work (ABI 1.7); the cache and a single mapping are capped at 64 MiB, and mapped paths return `EBUSY` for truncate/rename/unlink |
| TLS/HTTPS, certificate store, secure randomness | PARTIAL (NSS validation fixture; not a product browser) | NSS 3.28.6 softoken, SQLite trust DB and libssl run in Ring 3; `nsstls` completes a verified TLS 1.2 exchange in a 1024 MiB fixture and rejects expired, not-yet-valid, wrong-name, untrusted and interrupted handshakes plus abrupt post-handshake truncation. `httpget` remains plain HTTP; the product browser uses its own rustls stack |
| Chromium, Firefox or any browser engine; installation under `/apps/chromium/` | BLOCKED | see BROWSER_PORT.md |

## Native platform (0.4, including the game extension)

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| User threads | WORKING | THREAD_CREATE/EXIT/JOIN/GETTID; up to 64 threads per process and 512 tasks globally; leader/sibling share CR3, heap, windows, capabilities and stdin while each has a private trap frame, stack, TLS and FPU state. `platform-demo` runs two four-thread waves; join releases the stack and TLS and the second wave reuses the slots; slot exhaustion returns `-12` |
| Thread-safe TLS | WORKING | PT_TLS parser plus per-thread 16 KiB TLS slots at 0x68000000; scheduler switches FS base; `platform-demo` checks four distinct values across preemption, condvar wake and join. No dynamic TLS, TLS destructors or FSGSBASE |
| Futexes and user synchronisation | WORKING | FUTEX_WAIT/WAKE on aligned process-local words, 64-waiter cap, timed wait returns `-110`; `stoat-rt::sync::Mutex`/`Condvar` and a 4-thread contended aggregate pass. No signals or priority inheritance |
| External app build and deployment | WORKING | `examples/native-gallery` is a standalone Cargo package outside the workspace; `cargo xtask native --run` builds it with the userspace code model/linker script, packages it and optional `/share/<name>` assets with `/etc/startup-apps`, boots QEMU, verifies its filesystem and GUI markers, and saves a screenshot. No package signing or on-device installer |
| Game services | PARTIAL | `stoat-game` supplies shared-buffer `GameWindow`, full/damage presentation, decoded input edges, fixed-step `FrameClock`, and bounded asset/save I/O. The StoatMC component uses these APIs; pointer lock, raw relative motion, fullscreen and GPU APIs do not exist |
| Clock and memory diagnostics | WORKING | syscalls 52/53 provide calibrated elapsed microseconds and a process-local committed-memory snapshot; `platform-demo` exercises 1024 monotonic samples, 4-MiB allocations, empty-arena reclamation and hostile output pointers in both 512- and 128-MiB smoke02 runs |
| StoatMC source component | PARTIAL | the actual `horizon-core` source builds `no_std` with `default-features = false`; a Ring 3 viewer executes its Java RNG, scheduled ticks, Perlin worker, real generated world and supplied textures. QEMU/TCG: 13/13 over two boots, including keyboard/pointer input, 121,478/170,258 changed pixels, exit/reap, launcher relaunch and post-reboot state reload. See [STOATMC_SOURCE.md](STOATMC_SOURCE.md) |
| StoatMC complete gameplay | NOT IMPLEMENTED | the original client, integrated server, full `horizon-world`, mesher, wgpu renderer, networking, audio and complete Minecraft loop are not running on StoatOS. A scene viewer is not a playable-game claim |
| Rust `std` | NOT IMPLEMENTED | no std, libc, pthread, general `String`/`Vec` runtime, std I/O, filesystem or networking; only `stoat-rt`, `stoat-game` and the small StoatUI stack. **Do not claim otherwise**; the concrete target-spec/PAL prerequisites are listed in [STOATMC_COMPATIBILITY.md](STOATMC_COMPATIBILITY.md#rust-standard-library-route) |

## Input

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| PS/2 keyboard: make/break, shift, ctrl, alt, caps/num lock, repeat, backspace, enter | WORKING | decoder unit tests; typing verified end to end in the smoke test |
| Typed characters (US layout) | WORKING | other layouts not supported |
| PS/2 mouse: motion, buttons, drag, wheel | WORKING | decoder tests; click/drag/resize verified end to end (wheel scrolling verified on the terminal). Relative only: under QEMU it works only while QEMU holds a mouse grab, and the guest and host pointers drift apart when the grab slips |
| Absolute pointer (QEMU/VMware `vmmouse` over the backdoor port) | WORKING | detected at boot; the pointer is the host cursor's position, needs no grab and cannot drift. Report decoding and position mapping have host tests; `smoke02` (140/140) and `smoke` (94/94) pass driving every click, drag, resize and wheel step with absolute events (`--abs-pointer`), and `smoke` still passes 94/94 on the relative path (`vmport=off`). Not seen on screen by eye; real hardware and other emulators untested |
| Pointer lock, raw relative motion, fullscreen | NOT IMPLEMENTED | game input uses delivered client coordinates and button/key edges; the absolute QEMU pointer is clamped to the desktop |
| Keyboard LEDs | NOT IMPLEMENTED | |
| USB input, absolute pointing devices | NOT IMPLEMENTED | PS/2 only; xHCI controller/ports/slot/Address Device foundation exists but HID transfers are not started |
| Real PS/2 hardware / laptop touchpads | UNTESTED | |

## Graphics and desktop

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| Framebuffer discovery and pixel formats (32/24/16 bpp, any channel order) | PARTIAL | conversion unit-tested; only 32 bpp XRGB seen on a device (QEMU) |
| Back buffer, dirty-rectangle presentation, clipping, alpha | WORKING | unit tests + screenshots |
| Anti-aliased shapes, gradients, shadows, bitmap text | WORKING | unit tests + screenshots |
| Resolution | PARTIAL | 1280x800 by default; `--resolution 1024x768` also passes the complete smoke02 scenario (geometry comes from the shell's own log, not constants). Other modes, scaling and runtime mode changes are untested |
| Wallpaper, branding, taskbar, launcher, shortcuts, cursor | WORKING | screenshots; clicks on all of them verified |
| Clock and uptime labelled in the taskbar | WORKING | UTC from the RTC |
| Window manager: focus, z-order, drag, resize, minimise, maximise, close | WORKING | each verified by the smoke test through the log |
| Cross-window file drag and drop | PARTIAL | two Files windows perform a real move and Ctrl-copy across overlapping frames; validation includes Escape, invalid targets and a destination window closing during the drag. One path at a time in QEMU; desktop-shortcut → Files is not implemented |
| System-wide clipboard | WORKING | central 64 KiB kernel copy with typed file references; Notes→Terminal text transfer in smoke02 and copy/cut/paste across two Files windows in the 113-check interaction run; source exit cannot leave a dangling pointer |
| Tooltips and hover feedback | PARTIAL | delayed, clipped, focus-neutral show/hide verified for taskbar buttons, desktop icons and window controls; Files toolbar tooltips exist but are not pointer-tested in QEMU |
| Cursor shapes | PARTIAL | Arrow, Hand, IBeam, H/V/diagonal resize, Move, Drag, Copy, No and Busy sprites and hit-test routing; no QEMU assertion of the rendered cursor image |
| Window clipping / repainting correctness | WORKING | damage tracking property-tested; overlapping windows verified visually |
| Multiple monitors, HiDPI scaling, GPU acceleration | NOT IMPLEMENTED | |
| Frosted glass (blurred, tinted copy of the scene behind windows, dock, panel, launcher, menus, tooltips, notifications) | WORKING | CPU rendering with a 4 or 8 px grid blur; host-tested for seams and bounds; real screenshots at 512 and 128 MiB in [LIQUID_GLASS.md](LIQUID_GLASS.md). Quality tiers Full/Balanced/Lite chosen from RAM or in Settings. No GPU. A drag frame takes about 70-120 ms under TCG; hardware speed is unmeasured |
| Window open fade, Reduce motion setting | PARTIAL | time-based 160 ms fade; under TCG it paints 2-4 frames and finishes in 160-340 ms (not smooth in emulation); no other animations |
| Light theme | NOT IMPLEMENTED | dark palette only |

## Desktop applications

The product applications run as isolated Ring 3 processes by default. `--legacy`
builds the original kernel-hosted versions as a compatibility mode,
regression-tested separately (`cargo xtask smoke`, 97 checks); that mode is not
isolated and is labelled so in System Information.

| App | Status | Notes |
| --- | --- | --- |
| Terminal | WORKING | commands/history/completion/scrollback; programs run in the foreground with live output and keyboard input (Ctrl+D ends input, Ctrl+C ends the program), pipes, `<`, `>`, `>>`, `$NAME`/`$?`/`~`, `export`/`env`/`which`; error output is merged into the output. No selection or copy of output, no `;`/`&&`/globbing/job control, no tty (a program sees pipes). See [DESKTOP_0.8.md](DESKTOP_0.8.md) |
| Files | WORKING | browse/preview/create/rename/open, Ctrl+L path editing, Alt back/forward/Up/Home and ELF launch; Duplicate, New text file, a pasted name that is taken is renamed instead of overwritten; cross-window move/Ctrl-copy and copy/cut/paste; Name/Type/Size sorting; picture rows paint decoded PNG/JPEG/BMP thumbnails from a 48-entry per-window cache; Delete moves to a persistent Trash with Ctrl+Z restore, per-item restore and confirmed permanent deletion/Empty Trash. F2 renames, Ctrl+N makes a folder, Ctrl+Shift+N a file (as the menu says). Per-window tabs preserve each tab's folder, selected row, scroll and history (Ctrl+T/W/Tab/Shift+Tab/Shift+T plus visible +, close and reopen controls); the File systems sidebar is built from `/sys/mounts` and navigates through the same VFS as Ctrl+L. `.zip` opens a bounded Archive window with list/extract; Ctrl+Shift+A creates a stored ZIP from the selection. Creation is stored-only and there is no encryption/ZIP64. Desktop-shortcut drops into Files remain unsupported; no modification-time sorting, tab persistence, removable-media mount/unmount or hot-plug; the last tab is closed with the window |
| Notes | WORKING | typing, selection, clipboard, auto-indent, scrolling; save, Save As (Ctrl+Shift+S), undo/redo grouped by word, exact reopen after a complete restart; opening or creating over unsaved edits, and saving over another file, need a second press; right-click menu. double click, triple click and Shift+click verified in the guest; drag auto-scroll is implemented but **UNVERIFIED**; no word wrap |
| Settings | WORKING | Ring 3; a real mouse click on a swatch changes the desktop accent through SETTINGS_SET, other open apps adopt it, and it survives a complete reboot (smoke02). Wallpaper, shortcuts, clock format and pointer speed use the same path; the wallpaper strip now also lists a user picture installed from the Image Viewer, and the UX gate drives that whole path |
| System Information | WORKING | Ring 3; every value parsed from `/sys` text (host-tested parsers); renders with real data in smoke02 |
| Processes | WORKING | Ring 3 StoatUI app: table with selection, End Process (Delete or button; the first press asks, the second ends), status worker (Ctrl+R), send-input; keyboard start and end of a child verified in smoke02. Pointer clicks on its buttons and rows are covered only by host tests of the control models |

## Desktop usability (0.8)

Details, the audit table and the remaining problems: [DESKTOP_0.8.md](DESKTOP_0.8.md). "Guest" means a line the
running guest wrote to its serial console while the host injected real PS/2 key and pointer events
(`cargo xtask ux`).

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| Alt+Tab to the previously used window, Alt held walks the list, Alt+Shift+Tab reverses | WORKING | guest C1-C3; minimised windows are included in the walk but that is not exercised |
| Window snapping: Super+Left/Right/Up/Down, drag to the left, right or top screen edge with an outline, drag a snapped or maximised window to restore it | WORKING | guest C4-C11 (frames checked against the replayed geometry) |
| Super+D show desktop; a tap of Super opens the launcher on release | WORKING | guest C7, C8 |
| Resize from the top edge and top corners; double-click the title bar | WORKING | guest C12, C13 |
| Alt+F4 closes the focused window and focus passes to a remaining one | WORKING | guest C14 |
| Terminal foreground programs: live output, keyboard to standard input, Ctrl+D, Ctrl+C, stderr merged | WORKING | guest D10, D11, D13; one process at a time per Terminal; a program that closes its standard output early but keeps running blocks the Terminal until it exits |
| Terminal variables, `$?`, `~`, `export`/`env`/`which`, Tab completion of programs | WORKING | variables, `$?` and program-name completion verified in the guest (D5-D7, D14); `~` and `${NAME}` by host tests only; `env` and `which` are not exercised by any test |
| Notes: unsaved-edit protection on Open and New, no accidental overwrite on Save | WORKING | guest E2, E3, A3-A5; host tests |
| Notes: undo by word, redo, right-click menu | WORKING | guest A2, A6; host tests |
| Files: Duplicate, renamed paste, F2/Ctrl+N bindings, name editor, invalid and clashing names refused with a message | WORKING | guest B2-B7, E4, E5 |
| Files: real per-window tabs keep independent folder, selection, scroll and back/forward history; open/switch/close/reopen work by keyboard and by the visible controls | WORKING | guest T2-T9; at most 8 open and 16 closed tabs are retained; tabs are not persisted across a window close or reboot; the last tab is closed with the window |
| Files: File systems sidebar from `/sys/mounts`; readable label + real path; click enters through the normal VFS | WORKING | guest T0-T1 enters root, `/home` and `/sys`; unlistable points are omitted; no removable media is attached in the VM; F5 rescans, with no hot-plug or unmount action |
| Application notifications (ABI 1.3 `NOTIFY`) | WORKING | guest D13 (a background program finishing); hostile arguments in the C test `badptr`; a flood is capped at 6 per 10 s kernel-wide |
| Notification on storage reset | UNVERIFIED | added next to the existing reset path; the disk-fault run exercises the path but nothing asserts the notice |
| One shared text-input control for all apps | NOT IMPLEMENTED | each app edits its own text (see DESKTOP_0.8.md) |
| Terminal text selection and copy | NOT IMPLEMENTED | |
| Log out / session management | NOT IMPLEMENTED | the launcher offers Shut down and Restart only |

## File systems and storage

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| VFS with mount table | WORKING | host tests; Files reads the user-facing `/sys/mounts` view and only lists points it can actually read |
| RAM file system | WORKING | volatile root and /tmp; persistent /home mounted separately; 32 MiB RAM fs cap |
| initramfs (Limine module, ustar) | WORKING | original assets plus the built-in independently compiled ELF programs (including the product desktop apps); an optional `/etc/startup-apps` list can deploy additional `/bin/*.elf` programs |
| `/sys` generated file system | WORKING | `cat /sys/...` verified |
| virtio-blk | PARTIAL | transitional PCI I/O transport, up to eight 4 KiB requests and FLUSH in flight; completion by MSI-X, or verified legacy INTx through the IOAPIC/PIC fallback; 10 s timeout then device reset, queue rebuild and one retry (`cargo xtask disk-fault`); exclusive PCI/BAR claims and `DmaBuffer`; statistics in `/sys/storage`; QEMU only, one queue (see STORAGE.md) |
| Common block-device registry | WORKING | `kernel/src/drivers/block.rs`; `/sys/block`; one overflow/aligned/capacity validator and read-inspection path used by virtio-blk, AHCI and NVMe | metadata/diagnostics only; no arbitrary block interface or foreign-filesystem mount |
| AHCI read-only driver | WORKING (guest-verified, polling) | q35 ICH9 port reset, ATA IDENTIFY, command list/FIS/PRDT, READ DMA EXT; disposable fixture verifies sectors 0/34, repeated reads, invalid/unaligned rejection and GPT/ESP (`q35-ahci-read`, 27/27) | one SATA port, 512-byte logical sectors, 4Kn rejected, polling completion, no writes/interrupt/mount |
| NVMe read-only driver | WORKING (guest-verified, polling) | controller enable, admin/I-O queues, Identify Controller/Namespace, PRP1 READ; disposable fixture verifies sectors 0/34, repeated reads, invalid/unaligned rejection and GPT/ESP (`q35-nvme-read`, 27/27) | one namespace, 512-byte LBAs, physical sector unknown (`0`), no PRP lists, writes, flush, format or firmware operations |
| AHCI/NVMe interrupt completion | NOT IMPLEMENTED | both drivers use bounded polling; virtio-blk remains the verified interrupt storage path | no queue interrupt binding |
| xHCI controller foundation | GUEST-VERIFIED | `kernel/src/drivers/xhci.rs`; reset, command/event rings, ERST/DCBAAP, port resets, Enable Slot/Address Device and the full control-transfer/HID path; `q35-xhci` passes 25/25 and `q35-usb-hid` passes 36/36 | polled completion; no xHCI interrupt/MSI path, hubs or report-protocol parsing |
| Persistent home | WORKING | Stoat COW FS v2 mounted at /home on a blank data disk (v1 snapshot images still mount, unconverted); a Notes document, a six MiB file (byte-for-byte hash) and desktop settings survive a complete shutdown/new VM boot on the same disk (smoke02) |
| Persistent filesystem errors | PARTIAL | host tests: write/flush failure rollback, poisoning, corruption fallback, unknown media refusal, full volume and remount/deletion; no hardware failure injection |
| Host-compatible filesystem | NOT IMPLEMENTED | the data format is a documented native COW format (v2), not FAT32; the 4 MiB limit applies only to legacy v1 snapshot images |
| Crash/power-loss consistency | NOT IMPLEMENTED | normal reboot persistence proven; torn-sector/arbitrary power-loss guarantees not claimed |

## Power

| Feature | Status | Evidence / limits |
| --- | --- | --- |
| Shut down (ACPI S5) | WORKING | smoke test: the VM powers off; uses the FADT and the DSDT `_S5_` object found by byte-pattern scan |
| Restart | WORKING | smoke `--reboot`: the 8042 reset pulse resets the machine (QEMU exits under `-no-reboot`); the triple-fault fallback has never been exercised |

## Not implemented (by design, for now)

SMP, ACPI beyond power-off, hardware graphics drivers,
a general kernel-thread API (only the filesystem worker can block), IOAPIC routing,
some POSIX signals (and so `pthread_cancel`), job control (`SIGSTOP`/`SIGCONT`), per-thread signal masks, `sigpending`/`sigsuspend`, `pselect`,
`pthread_kill`, `waitpid(-1)`, `exec` from a multithreaded process, process-shared synchronization, shared
surfaces between processes, desktop-shortcut-initiated file drags, modification-time sorting, per-user
permissions, a host-compatible data filesystem and crash-consistency guarantees.
See [ROADMAP.md](ROADMAP.md).


## Hardening pass 2 note
ABI 1.11 features are WORKING with eleven defects repaired after audit (see
`FULL_CODEBASE_AUDIT.md`, Pass 2). Audit coverage is partial; edge-triggered epoll
has a documented limitation and exec clears pending signals.


## Firefox and Mozilla port (2.0)

No Firefox/Gecko browser exists. NSPR 4.35 is guest-verified; the modern
SpiderMonkey shell links and executes JavaScript under its recorded test
configuration (26/26 guest checks, including WebAssembly memory and traps); the
genuine XPCOM string layer (`nsString`/`nsAutoString`, UTF-8↔UTF-16 conversion,
`nsTextFormatter`, `nsTArray` and the Rust `nsstring` bridge) and the XPCOM
object foundation (`nsISupports`, table-driven `QueryInterface`, `nsCOMPtr`,
`RefPtr`, inherited and thread-safe refcounting across NSPR threads) build for
`x86_64-unknown-stoatos` and pass 21/21 and 43/43 guest checks respectively;
NSS freebl cryptography, softoken/PKCS#11, the SQLite certificate database,
X.509 validation and a controlled NSS TLS 1.2 handshake run in the guest. The
XPCOM threads layer, component manager, registry and Gecko/Necko remain
absent, and the NSS release is a legacy compatibility target, not a production
security claim. The separate Stoat Browser is not Firefox. See
[FIREFOX_PORT.md](FIREFOX_PORT.md), [NSS.md](NSS.md) and
[FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md).

## Stoat Browser (own engine, genuine JavaScript subset)

WORKING AND GUEST-VERIFIED: desktop icon launch, HTTP/1.1, HTML/CSS (flex, grid,
tables, media queries, custom properties and `var()`), forms, cookies, tabs,
bookmarks, profile persistence across reboot, inline SVG shapes, PNG image
loading, and genuine page JavaScript with a persistent event loop for a bounded
DOM/console API (`cargo xtask browser`, 210 checks). The 18,312,192-byte
SpiderMonkey shell is read from the writable data disk, SHA-256 checked, and
spawned per document over pipes; inline/external scripts run in order, console
output and uncaught exceptions are reported, and DOM mutations repaint the live
page. The helper now exposes capture/bubble event listeners, parser
`DOMContentLoaded`/`load`, real hit-tested click and focused keyboard input,
measured `setTimeout`/`setInterval`, and native promise microtasks; `defer` and
`async` external scripts are ordered honestly, and the helper remains alive
after `READY`. Element-scoped `querySelector`/`querySelectorAll`, `matches`,
`closest`, live node/parent/sibling/`contains` APIs, `dataset`, geometry queries,
viewport/scroll properties and an initial-only `IntersectionObserver` now join
id/tag/class lookup. kerncode.art's external script reaches `js ready` with no
uncaught error: `navLinks.querySelectorAll` returns live nodes and its typing
interval mutates and repaints the hero subtitle. The shell does not enter the
initramfs. Present-driven `requestAnimationFrame`, Promise `fetch` with streamed
bodies and `AbortController`, async `XMLHttpRequest`, `document.cookie` (with
`HttpOnly` hidden), and host-backed `localStorage`/`sessionStorage` now work and
survive a document reload; `https://example.com/` completed a real fetch in
403 ms.
**NOT IMPLEMENTED:** ES modules, WebSocket, IndexedDB, service workers,
canvas/WebGL, media, event default actions, page focus/input/submit events and
sibling-combinator (`+`/`~`)/`:has()` selectors; JPEG/GIF/WebP raster images,
external SVG documents and CSS background images. Script network access has no
CORS or mixed-content enforcement yet.
See [BROWSER.md](BROWSER.md). This is not Firefox, Chromium, Gecko or WebKit.

HTTPS in Stoat Browser is its own rustls stack, **not** Mozilla NSS TLS:
WORKING AND GUEST-VERIFIED (`cargo xtask browser`, 88 checks including a real
internet site and refusal of three bad certificates). `GETRANDOM` (ABI 1.12) is
WORKING AND GUEST-VERIFIED; on QEMU default CPUs it is timing-jitter seeded.
Firefox/Gecko remains NOT IMPLEMENTED and the Chromium port is BLOCKED; see
[BROWSER_PORT.md](BROWSER_PORT.md).


## Application platform (2.1)
WORKING AND GUEST-VERIFIED (`cargo xtask apps`, 68 checks): `.sapp` packages, transactional install/upgrade/uninstall with recovery, Apps window, install from Files, Terminal `apps/install/uninstall/launch`, installed apps in the launcher and across reboot, and the SDK commands `new-app`, `app-build`, `app-package`, `app-run`. Package signatures, dependency metadata and optional package icons are working. The Terminal also resolves packages by name from a signed repository index and the packages staged in the image (`install help`, `install NAME`, `search`, `info`, `update`, `upgrade`, `list --available/--updates`, `pkg verify/history/clean`). Browser downloads the published catalogue and missing package archives inside StoatOS; the Terminal applies them only after the catalogue signature, the complete archive hash and the publisher verify. A catalogue older than the active one is refused. NOT IMPLEMENTED: per-app capabilities. See APPS.md and PACKAGES.md.


## Firefox foundation (StoatOS 3.0 phase 1, ABI 1.13)

WORKING AND GUEST-VERIFIED (`cargo xtask firefox-foundation --tcg --mem 1024`, 24 checks, 0 failures;
guest `ff: SUMMARY pass=11 fail=0`):

* A general kernel-thread pool: six static 64 KiB stacks with registered guard pages, spawn, sleep/wake,
  exit, join and slot reuse. The filesystem worker runs on one, and a boot self-test proves the rest.
* JIT-compatible memory: a W^X path (RW → `mprotect(RX)` → execute → RW → RX), `EACCES` for simultaneous
  write+execute, isolated `SIGSEGV` on a write to RX, and `MADVISE`/`MADV_DONTNEED` releasing committed
  pages while keeping the reservation. `MADV_FREE` is refused rather than faked. No RWX anywhere.
* Kernel-enforced process classes: `SANDBOX_SPAWN` creates a restricted process with a private root under
  `/home` or `/tmp`, a small read-only `/sys` allowlist, no spawn/exec, signals only to itself, a per-process
  frame quota and an 8-thread limit. `fork` inherits the policy; brokered descriptors still work; `/sys/sandbox`
  exposes kernel state for verification. 18 hostile escape attempts are denied in the guest.
* POSIX wait semantics: `WAIT4` supports a specific or any child, `WNOHANG`, `ECHILD`, and a real POSIX wait
  status (`WIFSIGNALED`/`WTERMSIG`), with the ending signal recorded separately from the historical exit code.
  libc `wait`/`waitpid` use it.
* Entropy reporting: `RANDOM_INFO` and `/sys/random` distinguish ready from strong; jitter-only boots are
  labelled weak instead of claiming cryptographic strength, and disk/network interrupt timing is stirred in.
* Multi-process IPC verification: descriptor passing, shared memory, eventfd/epoll, backpressure, crash EOF
  and reclamation, and 45-process/180-thread churn waves with kernel process counts checked against reality.

Fixed while bringing the suite up: sandbox root validation, flaky process counting under the boot workload,
probe output routing and the spawn refusal order, `/sys/selftest` read ordering, and the existing C tests'
wait-status expectations (now written with POSIX `WIFSIGNALED`/`WTERMSIG`; `exit(134)` is no longer confused
with a SIGABRT death). Evidence and the full failure list are in `docs/VALIDATION.md`.

**Not done in phase 1:** SMP, IOAPIC/LAPIC timer routing, preemptible syscalls outside the filesystem worker,
a syscall allowlist or handle-rights broker for a real Fission sandbox, `mremap`, and full Gecko integration.
The compiler, runtime and standalone SpiderMonkey milestones of phase 2 are now in place; Firefox is not ported and does not run.

## Phase 26 execution-lifecycle audit (19 November 2026)

Phase 25's `fork`/`execve`/loader/reaping code was audited for actual behaviour, not re-described.
Five defects were reproduced from the pre-fix source, fixed, and given guest regressions; the
per-finding root causes and pre-fix observations are in [SECURITY_AUDIT.md](SECURITY_AUDIT.md).

| Finding | Status | Evidence |
| --- | --- | --- |
| TIG-SEC-041: restricted content process could create an unrestricted peer through legacy `SPAWN` (9) | FIXED, GUEST-VERIFIED | `ff-sandbox` `legacy-spawn`: pre-fix the confined probe received a PID for a copy of itself seeded in its root (`FAIL legacy-spawn result=23`; the copies then spawned 79/81/83/85) and ran without a policy; now the raw trap returns -1 |
| TIG-LOGIC-001: `wait(-1)` with no children returned 0 or slept forever | FIXED, GUEST-VERIFIED | `proc-lifecycle` `no-child-echild`/`echild-after-reap`: pre-fix `waitpid=0 errno=0`; now `-1/ECHILD`, and the blocking form fails immediately instead of waiting on an event nothing raises |
| TIG-LOGIC-002: `SIGCHLD = SIG_IGN` retained every child as a zombie | FIXED, GUEST-VERIFIED | `proc-lifecycle` `sigchld-ignored-autoreap`: 32 children, every `waitpid(child, WNOHANG)` and `waitpid(-1, WNOHANG)` is `-1/ECHILD`; the pre-fix boot's 140-child probe filled the table and broke the following `process-memory` (`plain=-1`) and `many-processes` checks |
| TIG-LOGIC-003: legacy `SPAWN` dropped a shebang interpreter's argv | FIXED, GUEST-VERIFIED | `proc-lifecycle` `legacy-spawn-shebang`: pre-fix exit 2 ("tsh: no script given"), now exit 3 |
| TIG-LOGIC-004: `wait4` marked the child collected before the status reached user memory | FIXED, INSPECTION ONLY | status write now precedes `waited = true`; no deterministic single-CPU trigger exists, so no guest test claims a reproduction |

`c-procphase` is a new program; `proc-lifecycle` is a new `ctest` gate. `ff-sandbox` gained the
`legacy-spawn` denial, and `cargo xtask firefox-foundation` keeps its 24 checks. On the final tree:
`cargo xtask lint` PASS, host workspace tests PASS (26 test binaries), `ctest --tcg --mem 1024`
**67/67**, `firefox-foundation --tcg --mem 1024` **24/24**, `firefox-runtime --tcg --mem 1024`
**144/144**, `smoke02 --tcg --mem 1024` **150/150**, `apps --tcg --mem 1024` **53/53**, and
`bootlimit` **7/7** (the 128 MiB product boot still fits).
Gates not rerun in this phase (touched code does not reach them): `audiotest`, `nettest`,
`dnstest`, `interactions`, `ux`, `gui-fault`, `hardware`, `smp`, `disk-fault`; their Phase 25
results stand but are not presented as Phase 26 evidence. TIG-SEC-002 remains open and the CPU-0
containment is unchanged: no general SMP or physical-hardware claim is made.

## Phase 27 sandbox-namespace audit (19 November 2026)

Phase 27 audited every syscall in the dispatch table against the restricted-process policy, then
fixed the two places where a global name namespace bypassed it. Named shared memory and AF_UNIX
pathnames now record or resolve an owner, and child-exit auto-reaping is decided before a parent
waiter is woken. Full root causes, pre-fix observations and variant searches are in
[SECURITY_AUDIT.md](SECURITY_AUDIT.md).

| Finding | Status | Evidence |
| --- | --- | --- |
| TIG-SEC-042: a restricted process could open, read and unlink any named shared-memory object | FIXED, GUEST-VERIFIED | `ff-sandbox` pre-fix (owner checks disabled): `child FAIL shm-open-outside result=6`, `child FAIL shm-open-outside read the broker's data`, `child FAIL shm-unlink-outside result=0`, and the supervisor's name check failed with `errno=2`; now all four are `EACCES` and the broker's name and data survive |
| TIG-SEC-043: AF_UNIX `BIND`/`CONNECT` ignored the sandbox path policy | FIXED, GUEST-VERIFIED | Pre-fix: `child FAIL unix-connect-outside result=0` and `child FAIL unix-bind-outside result=0`; now both are `EACCES`, while `unix-inside-ipc` still binds, connects and transfers data inside the root |
| TIG-SEC-044: a write-open relied on the read policy plus `/home`//`tmp` mutability | HARDENED, NO BYPASS REPRODUCED | The explicit `permits_write` check makes the invariant true if read-only grants are added later; today read and write grants coincide, so `outside-write` is a guard, not a reproduction |
| TIG-LOGIC-005: `SIGCHLD = SIG_IGN` auto-reaped a child a parent was blocked waiting for | FIXED, GUEST-VERIFIED | Pre-fix `procphase: FAIL sigchld-unrelated-autoreap: slow=264/-1/0 quick=265/-1/-1 errno=10` after pid 264 exited 5; now the blocking wait returns the child and its status, and the unrelated child is still auto-reaped |

The first `concurrent-wait` failure (`first=230/0/10752`) was a test-side expectation: 10752 is
the correct POSIX encoding of exit 42, and the check now uses `WIFEXITED`/`WEXITSTATUS`. The
kernel's ownership of `wait4` was not changed; the two-thread test verifies exactly one winner,
one `ECHILD` and an untouched loser buffer under the existing scheduler lock.

`ff-sandbox` gained six probes (26 total): `unix-connect-outside`, `unix-bind-outside`,
`unix-inside-ipc`, `shm-open-outside`, `shm-unlink-outside` and `shm-own-object`; the supervisor
also verifies that the broker's object name and data survive the probe. `procphase` gained
`blocking-wait`, `double-wait-echild`, `concurrent-wait` and `sigchld-unrelated-autoreap`.

Final-tree gates: `cargo xtask lint` clean; host workspace tests pass; `ctest --tcg --mem 1024`
**67/67**; `firefox-foundation --tcg --mem 1024` **24/24** (guest `ff-sandbox` 26 probes);
`firefox-runtime` **144/144**; `smoke02` **150/150**; `apps` **53/53**; `interactions` **114/114**;
`ux` **135/135**; `gui-fault` **47/47**; `hardware` **14/14 variants**; `smp` **6/6 variants**;
`bootlimit` **7/7**. Two earlier foundation runs failed only `ff-jit`'s pre-existing
`MADV_DONTNEED` free-frame check (the same check failed in retained 12-13 November logs before this
phase; a rerun passes), so it is reported as an environment/timing flake, not hidden as a pass.
TIG-SEC-002 remains open and CPU-0 containment is unchanged; no general SMP or physical-hardware
claim is made.

## Phase 30 Mozilla NSPR and packaged Notes (20 November 2026)

Phase 30 moved the Mozilla prerequisite from "compiles" to "executes": authentic NSPR 4.35 now
runs as an unprivileged StoatOS program, and the Phase 29 shaped-Notes `.sapp` was installed,
launched and exercised through the real package manager.

| Milestone | Status | Evidence |
| --- | --- | --- |
| NSPR 4.35 unit test in the guest | GUEST-VERIFIED | `cargo xtask nspr --tcg --mem 512`: `nspr: SUMMARY pass=64 fail=0` — threads (4 concurrent, 40 reused), TLS, locks, condvars with signal and timeout, monotonic time, alarms, files, pipes, poll, TCP client and nonblocking connect, refused connect, listener, UDP round trip, DNS, fd and thread exhaustion |
| Integrated NSPR application | GUEST-VERIFIED | `nsprmoz: SUMMARY pass=18 fail=0`, exit status 0, started by the unit test through `fork` + `execve` + `waitpid`; host HTTP fixture served 3 requests |
| Shaped Notes package installed and launched | GUEST-VERIFIED | `cargo xtask notes-package --tcg --mem 1024`: 29 checks, 0 failures; install, launch by name, package font faces, bidi layout, 139 231 changed framebuffer pixels, edit/undo/redo, save 413 bytes into the package, restart, byte-identical reopen, uninstall; four screenshots |
| ABI 1.19 `GETSOCKOPT` with `SO_ERROR` | IMPLEMENTED, GUEST-VERIFIED | needed by NSPR's nonblocking connect; `kernel/src/process/sockets.rs`, `kernel/src/net/mod.rs`, `userland/libc/src/socket.c`; `cargo test -p stoat-protocol` 18/18 |
| UDP `sendto` on an unbound socket | FIXED, GUEST-VERIFIED | `net::udp_send` assigns the ephemeral port implicitly; `udp-sendto`/`udp-recvfrom`/`udp-peer` pass |
| NSS / XPCOM execution | NSS GUEST-VERIFIED; XPCOM MISSING | NSS 3.28.6 softoken, SQLite certificate DB, X.509 validation and a controlled TLS 1.2 handshake run in Ring 3 (`pkcs11`, `nssinit`, `nssdb`, `certverify`, `nsstls`). XPCOM has no StoatOS build; dependency report in `docs/NSPR.md` §7 and MOZ-002/MOZ-004 |

**First failures and fixes.** Every failure below was a real defect, not a test adjustment:

1. `tcp-connect` failed with `PR_INVALID_ARGUMENT_ERROR` (-5987). NSPR completes a blocking
   connect by polling and then reading `getsockopt(SO_ERROR)`; StoatOS had no `GETSOCKOPT`, the
   libc returned `ENOPROTOOPT`, and NSPR reported an invalid argument. ABI 1.19 adds call 127
   with `SO_ERROR` (report and clear) and feature bit 28.
2. After that call existed, NSPR still failed with `PR_NOT_IMPLEMENTED_ERROR` (-5992): the kernel
   dispatch table sent 127 to the unknown-call arm. Routing it to `sockets::call` fixed both the
   blocking connect and `PR_ConnectContinue`.
3. `PR_SendTo` failed with `PR_NOT_CONNECTED_ERROR` (-5978). POSIX assigns an ephemeral port on
   the first datagram from an unbound UDP socket; the kernel required an explicit `bind`. It now
   binds implicitly, as the API always promised.
4. `tcp-nonblocking-exchange` failed with `sent=74 got=-1` while the host fixture reported three
   requests: NSPR returns `PR_WOULD_BLOCK_ERROR` immediately on a nonblocking descriptor rather
   than waiting out the timeout. The check now polls for readability first, which is what a real
   NSPR application does.

**Remaining gaps, recorded not papered over.** `poll` reports a TCP listener readable even with an
empty backlog (`net::ready` sets `POLLIN` for listeners unconditionally), so no blocking accept is
claimed and a blocking accept loop would spin; the harness verifies a nonblocking accept instead
and the missing primitive is a pending-connection readiness flag. `O_SYNC` is refused by `open`,
so NSPR's `PR_SYNC` fails as documented. `PR_Shm*`, `PR_LoadLibrary`, IPv6 and a shared-library
build remain unsupported. NSPR running is **not** NSS, XPCOM, Gecko or Firefox compatibility.

Final-tree gates: `cargo xtask lint` clean; host tests **609**; `ctest --tcg --mem 1024` **67/67**
(two boots); `firefox-foundation` **24/24**; `firefox-runtime` **144/144**; `typography` **26/26**;
`notes-text` **14/14**; `text-package` **1 941 KiB, 4 files**; `bootlimit` **7/7** (product initramfs
2 605 KiB, payload 5 863 KiB, 128 MiB boot intact); `smoke02` **150/150**; `apps` **53/53**;
`gui-fault` **47/47**; `nettest` 8/8 with the host request received; `dnstest` **29/29**;
`nspr` **64/64** plus `nsprmoz` **18/18**; `notes-package` **29/29**. Two first failures are real
defects and were fixed rather than skipped: `ctest` could not compile the text gate's program
(`stoat_text_test.c` needs the port include path), and the C runner still asserted ABI 1.18 and a
28-check NSPR summary. `interactions`, `ux`, `audiotest`, `hardware`, `smp` and `disk-fault` were
not rerun: this phase changes sockets and a packaged application, which those suites do not cover.

## Phase 41 XPCOM string layer (23 November 2026)

| Milestone | Status | Evidence |
| --- | --- | --- |
| Genuine XPCOM string layer | GUEST-VERIFIED | `cargo xtask xpcom-string --tcg --mem 512`: 21/21 checks, 0 failures, `done=true`, totals matched, no kernel fault. `xpcom/string`, `nsTArray`, `nsCRTGlue`, the mfbt/mozalloc/mozglue units the layer references and the Rust `nsstring` bridge are built for `x86_64-unknown-stoatos`; the static test ELF is 863 208 bytes. |
| XPCOM runtime and component manager (as of Phase 41) | MISSING | No registry, component manager, XPCOM threads, xpcomglue or Gecko runtime. Phase 42 adds the `nsISupports` object foundation below; `NS_ABORT_OOM` is the documented `nsDebug.h` `MOZ_CRASH` contract. |

The NSS/XPCOM row in the Phase 30 table records the state before this milestone.
Final-tree gates: `cargo xtask xpcom-string --tcg --mem 512` **21/21**; `cargo xtask ctest --tcg --mem 512` **67/67** over two boots.


## Phase 42 XPCOM object foundation (23 November 2026)

| Milestone | Status | Evidence |
| --- | --- | --- |
| Genuine `nsISupports` object foundation | GUEST-VERIFIED | `cargo xtask xpcom-core --tcg --mem 512`: 43/43 checks before Phase 45, 0 failures, `done=true`, totals matched, no kernel fault. `NS_TableDrivenQI`, `AddRef`/`Release`, `nsCOMPtr`, `RefPtr`, `CallQueryInterface` and inherited refcounting run in Ring 3. |
| XPIDL interfaces and IIDs | GUEST-VERIFIED | Mozilla's `print_header` generates `nsISupports` plus all 15 `xpcom/threads` headers and the test interfaces; the guest checks the generated IID bytes, canonical `nsISupports`, pointer adjustment to a second interface and `NS_ERROR_NO_INTERFACE`. |
| Thread-safe reference counting | PARTIAL, GUEST-VERIFIED | `NS_DECL_THREADSAFE_ISUPPORTS` object shared with a real NSPR worker: the worker's final `Release` destroys it on that worker; four workers perform 4 000 AddRef/Release pairs. This is not `nsThread` or an event target. |
| Component manager and XPCOM initialization | MISSING | No registry, component manager, cycle collector, `nsThreadManager`, timers, `NS_InitXPCOM` or `NS_InitMinimalXPCOM`. |

Final-tree gates: `cargo xtask xpcom-core --tcg --mem 512` **47/47** after
Phase 45 (43/43 before it); `cargo xtask xpcom-string --tcg --mem 512`
**21/21** after the shared-build refactor; `cargo xtask ctest --tcg --mem 512`
**67/67** over two boots. The test ELF is 787 856 bytes after Phase 45 and
reports live heap bytes in one 65 536-byte arena at exit. It is a dedicated
test image, not the 128 MiB product boot.


## Phase 45 Gecko synchronization layer (24 November 2026)

| Milestone | Status | Evidence |
| --- | --- | --- |
| Upstream `mozilla::Mutex`/`CondVar` | GUEST-VERIFIED | Four new checks in `cargo xtask xpcom-core --tcg --mem 512`: **47/47**, 0 failures. Mutual exclusion across two NSPR threads, TryLock contention, predicate wake, and a 5 ms timed wait returning Timeout. Compiled units: `mozglue/misc/Mutex_posix.cpp`, `ConditionVariable_posix.cpp`, `TimeStamp_posix.cpp`. |
| XPCOM threads/events/component manager | MISSING | No `nsThread`, event queue/target, timers, registry, component manager, `NS_InitXPCOM` or Gecko runtime. |
| Gecko DOM/layout/graphics/media | MISSING | Sparse Gecko checkout contains only `moz.build` under `dom/`, `layout/`, `gfx/` and `browser/`; objdir is `MOZ_BUILD_APP=js`. The custom browser has a bounded JavaScript DOM/console binding but no Gecko DOM/events, media or audio. YouTube is unsupported. |

## Phase 46 StoatBrowser Turbo (24 November 2026)

| Milestone | Status | Evidence |
| --- | --- | --- |
| Concurrent stylesheet loading, keep-alive pool, DNS cache | GUEST-VERIFIED | Six delayed sheets all start within 31-42 ms, use six connections with at most two requests on one, and a warm page reuses cached bytes with **0 new requests** (`build/turbo-visible*.log`) |
| gzip/deflate, conditional cache, coalesced layout | GUEST-VERIFIED | Real pages compress 5.3-5.4x on the wire; warm navigation records 7 cache hits and no requests; the six-sheet page reaches one final layout instead of one layout per sheet |
| Page-load wall time, navigation typing to first render | MEASURED, 3 TCG samples | GitHub median **5.063 s** vs the supplied 20.72 s baseline (**-75.6%**); Wikipedia median **4.983 s** vs 7.44 s (**-33.0%**). The old binary was not rebuilt as a same-session control; the baseline is the number supplied with the Phase 46 request |
| Remaining browser bottleneck | OPEN (PNG images added in Phase 48) | Wikipedia's 7,670-node cascade still takes 0.7-1.3 s under TCG; listeners, timers, promises and guest input now work, but there are no network JavaScript APIs, HTTP/2, Brotli or persistent disk cache. MDN, image-heavy and JavaScript-heavy pages cannot be measured as successful loads |
| 128 MiB product boot contract | GUEST-VERIFIED | `cargo xtask bootlimit --tcg` **7/7**. The in-kernel browser is `legacy-desktop`-only; the product kernel omits it. `MODULE_BUDGET_KIB` was re-measured from 2768 to **2704 KiB**, with zero headroom left |
| Host and guest regression | PASS | 93/93 host tests; `cargo xtask browser --tcg --mem 1024` **59/59** over two boots; final perf mode **24/24** in each of three runs |

Details and raw samples: [BROWSER_PERFORMANCE.md](BROWSER_PERFORMANCE.md),
[BOOT_MEMORY.md](BOOT_MEMORY.md). No push was performed.


## POSIX `select` completion (25 November 2026)

`select(2)` existed in `userland/libc/src/select.c` but had never been executed
by a guest test, and three documents still called it unimplemented. The new
`selecttest` gate in `cargo xtask ctest` executes it and found two POSIX defects
in the poll translation, both fixed in the same commit:

| Defect | Pre-fix guest observation | Fix |
| --- | --- | --- |
| `POLLHUP`/`POLLERR` were dropped from the set that watched the descriptor, so a caller waiting only for write readiness on a pipe with no readers got a count of 1 with an empty set | `selecttest.c:158: check failed: FD_ISSET(pipefd[1], &writes)` | error and hangup mark every caller set that watched the descriptor, and the count increments only for a set that was actually marked |
| `POLLNVAL` was ignored, so a descriptor naming no open file reported "not ready" instead of `EBADF` | `selecttest.c:179: check failed: select(closed + 1, &reads, NULL, NULL, &immediate) == -1 (errno=0)` | `POLLNVAL` fails the call with `EBADF` |
| A signal sent to a process blocked in `poll` did **not** interrupt the call: the wake-up cleared the blocking state before delivery, so the restarted syscall re-armed its timeout and the handler only ran when the timeout expired | `selecttest.c:287: check failed: result == -1 (errno=0)` with the child asleep for the full 5 s timeout | `signal::deliver` treats a restarted syscall (`restart_syscall`) as interrupted, so the wait returns `EINTR` and the handler runs at once — this covers `poll`/`epoll_wait`, socket and pipe waits |

The gate also covers read/write/except readiness and counts, multiple
descriptors, a bare timeout as a sleep, a descriptor timeout, `FD_ZERO`/`FD_SET`/
`FD_CLR`, `nfds`/`timeval` validation, EOF readiness and `EINTR`. Both pre-fix
runs and the post-fix run are kept in `build/ff-select-*.log` and
`build/ctest/`. Limits: no `pselect`; epoll and shared-memory descriptors are not
selectable; about 12 KiB of caller stack per call. The per-feature work list is
[FEATURE_COMPLETENESS.md](FEATURE_COMPLETENESS.md).


## Shared-memory isolation across sandbox roots (25 November 2026)

The boundary that was listed as unverified is now a guest gate, `shmiso`, in
`cargo xtask ctest`. It runs a trusted supervisor and two kernel-restricted
children confined to `/tmp/shmiso-a` and `/tmp/shmiso-b`, and it found one real
defect:

| Defect | Pre-fix guest observation | Fix |
| --- | --- | --- |
| `create_owned`/`create_anonymous` reused any slot with `refs == 0`, including a still-**named** object whose creator had exited. A restricted process creating its own object therefore destroyed another principal's name, and the displaced object's frames and `LIVE_BYTES` were dropped without `frames::free` (a permanent leak) | `iso FAIL crossroot-name-survives-foreign-create errno=2` — the second probe of the other root's object returned `ENOENT` instead of `EACCES`, `ctest: FAIL shmiso`, exit 1 | slot reuse requires `refs == 0 && unlinked`, so a named object stays until `SHM_UNLINK`; a reused slot that still holds pages is freed defensively |

The gate now proves, in the guest: cross-root `SHM_OPEN`/`SHM_UNLINK`/
`O_CREAT` denial for a supervisor object and for another root's object; that the
supervisor's bytes are never written; that a named object survives its
creator's exit; that name reuse after unlink is a fresh zeroed object; that a
`fork` inside a root inherits the mapping; that `MAP_PRIVATE` on a shm
descriptor, an unheld descriptor number and an unmapped `munmap` are refused;
that 64 attach/detach cycles per root leak neither objects nor bytes (checked
through `/sys/files` `shm_objects`/`shm_bytes`); and that the trusted supervisor
can still reach and unlink both objects. The object/byte check waits (bounded,
2 s) for the kernel's deferred descriptor sweep — the same sweep that collects
closed sockets, events and timers — so `/sys/files` may lag a child's exit by a
scheduling point; a real leak still fails the gate. Residual, not claimed: other
isolation escapes (paths, sockets, deliberate broker grants, forged ids) and the
16-object table as a cross-principal availability bound. Details:
[SECURITY_AUDIT.md](SECURITY_AUDIT.md#tig-sec-058--a-foreign-create-displaced-another-principals-named-object),
[FEATURE_COMPLETENESS.md](FEATURE_COMPLETENESS.md).

## Desktop settings controls (25 November 2026)

Every appearance control in the Settings app now has a guest assertion that
traces it from the isolated Ring 3 process to the live desktop and through a
reboot. The accent was already covered; `smoke02` now also clicks the third
wallpaper card, the clock-format switch and the pointer-speed slider, and then
checks the desktop's own log lines and the values it re-applies at boot:

| Control | Live | After reboot |
| --- | --- | --- |
| Accent | `desktop: appearance changed: accent Sky` | `accent Sky` |
| Wallpaper | `desktop: appearance changed: accent Sky, wallpaper Midnight` | `wallpaper Midnight` |
| Clock format | `desktop: clock format 12-hour` | `clock 12-hour` |
| Pointer speed | `desktop: pointer speed set to 24/16`, then `16/16` from the keyboard | `pointer speed 16/16` |

Two pieces of the path were only observable in the log after this change: the
desktop now logs the clock format it applies, and its boot-time
`settings in force` line repeats the wallpaper, pointer speed and clock format.
The desktop-icon toggle and the glass tier are still not asserted.

Two harness problems surfaced while adding the gate, both fixed in
`xtask/src/scenario02.rs`:

* Changing the pointer speed rescales every relative PS/2 report, so the
  harness's absolute pointer aiming afterwards is off by that factor (a taskbar
  click aimed at x=611 landed at x=916, exactly 24/16). The click missed the
  Terminal's taskbar button, the next command was typed into Settings and the
  Processes window never opened. The gate restores 16/16 with eight Left
  presses, which also proves the slider adjusts from the keyboard.
* The crash-notification screenshot could be taken while the toast was still
  sliding in (260 ms of guest time), so the accent-bar pixel probe intermittently
  failed. It now settles 500 ms before the shot.

Evidence: `cargo xtask smoke02 --tcg --mem 1024` → 154 checks, 0 failed, exit 0.
Not proven: real hardware, GPU rendering, or the icon/glass settings. Details:
[FEATURE_COMPLETENESS.md](FEATURE_COMPLETENESS.md).

## Terminal shell lists (26 November 2026)

The Terminal accepts `;`, `&&` and `||` between commands on one line. The
splitter is quote- and escape-aware, and an empty command between separators is
a parse error that runs nothing. Later commands are expanded only when their
turn comes, so an assignment or `$?` from an earlier command reaches them;
`&&`/`||` decide from the preceding status, and `Ctrl+C` cancels the rest of
the line. The splitter sits in `kernel/src/apps/terminal/list.rs` rather than
`stoat-util`, because that crate is linked into the Ring 3 apps and the
initramfs had no headroom.

The added kernel code required re-measuring the 128 MiB boot budget: `cargo
xtask bootlimit --tcg` passed 7/7 and `MODULE_BUDGET_KIB` now records 2706 KiB.
The two `$?`/assignment checks initially matched the `exec:` log line, which
prints the unexpanded text; they now prove expansion through `c-exitcode`'s
exit status instead.

Evidence: `cargo xtask smoke02 --tcg --mem 1024` → 166 checks, 0 failed, exit
0. Not proven: real hardware, or the globbing and job-control parts of a shell,
which remain open. Details:
[FEATURE_COMPLETENESS.md](FEATURE_COMPLETENESS.md).

## Stoat Browser PNG images (26 November 2026)

The Ring 3 browser previously drew a labelled placeholder for every `<img>`.
It now fetches image subresources with the page's cookies and HTTP cache,
decodes bounded PNGs, writes the intrinsic size back into the element and paints
the pixels with nearest-neighbour scaling and per-pixel alpha. The decoder
accepts 8-bit non-interlaced greyscale, RGB, palette, greyscale+alpha and RGBA
PNG with all five filters and `tRNS`; it verifies every chunk CRC and bounds
chunks, dimensions (4096 per edge), pixels (2,000,000) and inflated bytes.
Unsupported input (JPEG/GIF/WebP/SVG, interlaced or 16-bit PNG) keeps the
placeholder. A page queues at most 32 images, fetches 2 at a time and holds at
most 16 MiB decoded.

| Item | Result |
| --- | --- |
| PNG decode host tests | **97/97** `cargo test -p stoat-client-apps --lib --offline`, including exact RGBA pixels, palette `tRNS`, all five filters, and truncated/corrupt/oversized rejection |
| Guest browser acceptance | **65 checks, 0 failed, exit 0**, two boots (`cargo xtask browser --tcg --mem 1024`, `build/browser-image6.log`, run 18) |
| Image evidence | The guest requested `GET /quadrants.png`, logged `browser: image http://10.0.2.2:8081/quadrants.png 64x48 decoded`, and the screenshot contains all four quadrant colours, so a placeholder cannot pass |
| `kerncode.art` HTTPS | Refused in the guest: `browser: failed https://kerncode.art/: the site's certificate is not valid for this address`. The GitHub Pages certificate does not cover the name; bypassing verification is not an option |
| `kerncode.art` HTTP | Document loads: `title="Kern Programming Language" nodes=2174 items=711 links=15 height=8527`. This is a parse/layout result, not a correct modern render: the site needs JavaScript, web fonts and CSS positioning/transforms/animations/flex-wrap/gradients that remain unimplemented |
| 128 MiB product boot contract | Re-measured because the packed module grew from 2706.5 to 2720 KiB: `cargo xtask bootlimit --tcg` **7/7**, `MODULE_BUDGET_KIB` = 2720 (zero headroom) |
| Not implemented | JavaScript/DOM; JPEG/GIF/WebP/SVG/APNG; CSS `background-image`/`url()`; cross-page image cache beyond the HTTP cache |

No browser engine was replaced by this work; Stoat Browser is still the custom
engine, not Firefox or Gecko. The genuine SpiderMonkey shell remains
guest-verified separately (`cargo xtask js`) and is not yet embedded here.
Details and residual limits: [BROWSER.md](BROWSER.md),
[FEATURE_COMPLETENESS.md](FEATURE_COMPLETENESS.md),
[BOOT_MEMORY.md](BOOT_MEMORY.md).

## Stoat Browser modern CSS layout and paint (26 November 2026)

The custom engine now has real implementations of the layout and paint features
that previously collapsed advanced pages. Each is exercised on the host and in
the Ring 3 guest, with framebuffer samples rather than a screenshot review.

| Item | Result |
| --- | --- |
| Host tests | `cargo test -p stoat-gfx --lib` **108/108**; `cargo test -p stoat-client-apps --lib` **104/104**, including new CSS/layout/browser-paint assertions |
| Guest browser acceptance | **82 checks, 0 failed, exit 0**, two boots (`cargo xtask browser --tcg --mem 1024`, `build/browser-final.log`, run 22) |
| Flex wrapping | Two wrapped lines are asserted at y=0/y=40 with 100 px items; `align-content:space-between` moves the second line; grow/shrink/basis are per line |
| Position and stacking | The fixture asserts parent-relative absolute `(70,100)`, relative `(55,90)`, a fixed bottom-right box painted inside the viewport, and z-index paint order |
| Transforms | A 45-degree rotation paints all four quadrants (`#ff00aa`, `#00ffaa`, `#00aaff`, `#ffaa00`), and translate+scale moves the brown box to the asserted painted position |
| Paint | Linear and radial gradient pixels, a clipped radius corner with a solid centre, shadow body and soft edge, 50% opacity over white, and z-order are all asserted |
| `kerncode.art` HTTPS | Still refused: `the site's certificate is not valid for this address`; certificate validation is unchanged |
| `kerncode.art` HTTP | Initial `loaded` layout remains 2,174 nodes / 711 items / height 8,527; after the external stylesheet settles it is **319 items / height 10,088** (`css_ms=0 style_ms=19 layout_ms=13`). The nav is fixed and geometry changes, but at this phase CSS custom properties, animations, web fonts and JavaScript reveals were missing, so the page remained visibly incomplete. Phase 50 below adds custom properties and raises the settled layout to 422 items |
| 128 MiB product boot contract | `MODULE_BUDGET_KIB` = **2762** (packed module 2762 KiB). The development kernel now uses fat LTO (boot ELF 3,302 → 3,069 KiB, payload 5,831 KiB); `cargo xtask bootlimit --tcg` **7/7** (`build/bootlimit-final.log`) |
| Still missing | JavaScript/DOM, animations, web fonts, JPEG/GIF/WebP/SVG, media, canvas/WebGL, HTTP/2; `position:sticky`, floats, independent per-corner radii and multiple/inset shadows (Phase 50 below adds custom properties) |

This is still Stoat Browser's own engine, not Gecko. SpiderMonkey remains a
separate guest-verified shell and is not embedded here. Details:
[BROWSER.md](BROWSER.md), [VALIDATION.md](VALIDATION.md),
[BROWSER_PERFORMANCE.md](BROWSER_PERFORMANCE.md).

## Stoat Browser CSS custom properties and var() (26 November 2026)

The custom engine now stores cascaded custom properties on each computed style,
inherits them through the tree, and substitutes `var()` before the existing
declaration consumers run. This is a real implementation, not string
pass-through: values reach the same length, colour, gradient, radius, shadow and
opacity paths as literals, and a host framebuffer test proves the var-driven page
is pixel-identical to the literal one.

| Item | Result |
| --- | --- |
| Host tests | `cargo test -p stoat-gfx --lib` **108/108**; `cargo test -p stoat-client-apps --lib` **111/111**. New tests cover `:root` inheritance through nested elements, specificity/order, recursive comma fallback, cycles, `initial`, invalid-at-computed-value-time drop, var-driven geometry, and exact framebuffer equality between literal and `var()` paint |
| Guest browser acceptance | **88 checks, 0 failed, exit 0**, two boots (`cargo xtask browser --tcg --mem 1024`, `build/browser-vars.log`, run 23) |
| Custom-property fixture | `:root` and nested inheritance, typed fallback, nested fallback, cycle with fallback, `initial`, var-driven gradient/radius/shadow, and var-resolved z-index all pass pixel and `data-probe` geometry assertions. A stubbed or no-op `var()` cannot pass |
| `kerncode.art` HTTPS | Still refused: `the site's certificate is not valid for this address`; certificate validation is unchanged |
| `kerncode.art` HTTP | Initial layout remains 2,174 nodes / 711 items / height 8,527. Settled layout is now **422 items / height 10,088** (`css_ms=0 style_ms=26 layout_ms=15`), up from 319 items before `var()`. In the content viewport, 98.6% of pixels changed; the `#0d1117` background covers 513,366 pixels and `#58a6ff`, `#8b949e`, `#f0f6fc` and `#30363d` now appear. The hero copy is still hidden by unsupported `opacity:0` + animation, and `background-clip:text`, JavaScript, SVG and web fonts remain missing |
| 128 MiB product boot contract | Re-measured from the artifact: packed module **2765 KiB**, boot ELF **3,069 KiB**, payload **5,834 KiB**; `cargo xtask bootlimit --tcg` **7/7** (`build/bootlimit-vars.log`). `MODULE_BUDGET_KIB` is 2765 with zero headroom; the 7600 KiB control still fails in Limine |
| Still missing | JavaScript/DOM, transitions/animations, web fonts, `background-clip:text`, SVG, JPEG/GIF/WebP, media, canvas/WebGL, HTTP/2; `@property`, `position:sticky`, floats, independent per-corner radii and multiple/inset shadows |

## Stoat Browser CSS keyframe animations (27 November 2026)

The browser now parses `@keyframes` (including the `-webkit-` alias), the
`animation` shorthand and all of its longhands, and runs animations on the
monotonic clock. `animation-name`, duration, delay, timing functions
(`cubic-bezier()`, `steps()` and the keywords), iteration count including
`infinite`, direction, fill mode and play state are honoured. Values interpolate
for opacity, transforms, colours, lengths, margins, padding, border widths,
radius, insets, gap and font size; unsupported properties switch at the halfway
point. The cascade resolves `var()` inside keyframes. `:nth-child(an+b)` and
`:nth-of-type()` now work, which is what gives kerncode's staggered hero its
delays. The layer compositor also adds the matrix's translation now; before
this phase a translate-only transform was dropped at paint time.

Animation frames reuse the cached cascade. Only elements that declare an
animation are restored and re-sampled into a persistent frame buffer, so a
frame does not clone every computed style. The frame clock stops when all
finite animations have settled; infinite animations keep the paced frame
loop. There is still no compositor-only animation path: transform and opacity
frames rebuild the paint list and run layout, paced from the measured cost.

| Item | Result |
| --- | --- |
| Host tests | `cargo test -p stoat-gfx --lib` **108/108**; `cargo test -p stoat-client-apps --lib` **121/121**. New tests pin the 0/50/100% timeline, delay, backwards/forwards fill, easing, infinite alternate, partial keyframe lists, `var()` in keyframes, `:nth-child`, animated width in layout, translated pixels, and animated opacity/translation in the framebuffer |
| Guest browser acceptance | **95 checks, 0 failed, exit 0**, two boots (`cargo xtask browser --tcg --mem 1024`, `build/browser-anim.log`, run 25) |
| Animation fixture | `/anim.html` asserts `grow=(40,0,140,20)` and `delayed=(40,20,140,20)` with pixels painted at +130, a fully opaque fade, `moved` painted at +80 with an empty origin, `tint` reaching `#00aaff`, both `nth-child` bars at 50 px, and the `browser: animations settled applied=` line |
| `kerncode.art` HTTPS | Still refused: `the site's certificate is not valid for this address`; certificate validation is unchanged |
| `kerncode.art` HTTP | Initial layout remains 2,174 nodes / 711 items / height 8,527; settled layout remains **422 items / height 10,088** (`css_ms=0 style_ms=59 layout_ms=30 pending=0`). The style figure is the first animation frame, including frame-buffer allocation, not a cascade-only comparison. Over the same 971x552 crop as Phase 50, **59,202 / 535,992 pixels (11.05%) changed**; the `#0d1117` background falls to 456,608 and `#8b949e` text (2,552), `#30363d` borders (1,009), `#21262d` panels (19,817) and the `#d29922` badge (1,725) now paint. The badges, subtitle, description and download buttons are visible; the gradient H1 is still hidden because `.gradient-text` replaces its fade animation and `background-clip:text` is unsupported |
| 128 MiB product boot contract | Re-measured from the artifact: packed module **2791 KiB**, boot ELF **3,069 KiB**, payload **5,860 KiB**; `cargo xtask bootlimit --tcg` **7/7** (`build/bootlimit-anim.log`). `MODULE_BUDGET_KIB` is 2791 with zero headroom; the 7600 KiB control still fails in Limine |
| Still missing | CSS transitions and hover states, JavaScript/DOM, web fonts, `background-clip:text`, SVG, JPEG/GIF/WebP, media, canvas/WebGL, HTTP/2, `@property`, `position:sticky`, floats, independent per-corner radii, multiple/inset shadows, and a compositor-only animation fast path |

## Stoat Browser CSS transitions, hover/focus and gradient text (27 November 2026)

The custom engine now runs `transition` on the existing animation frame clock,
matches `:hover`, `:focus` and `:focus-visible` from real pointer and focus
state, and paints `background-clip:text` gradients through glyph coverage. The
reveal conflict on kerncode's H1 is resolved by the cascade, not by merging
animations: when a rule declares `opacity:0` plus a transform and its
`animation`/`animation-name` loses to another animation declaration on the same
element, that losing rule's opacity and transform are not applied. A lone reveal
rule still starts hidden and animates.

| Item | Result |
| --- | --- |
| Host tests | `cargo test -p stoat-client-apps --lib --offline` **127/127**; `cargo test -p stoat-gfx --lib --offline` **108/108**. Six new browser tests cover hover/focus selector state, the losing-reveal cascade rule, comma-separated animation groups, transition shorthand and longhands, midpoint interpolation and gradient glyph framebuffer pixels |
| Guest browser acceptance | **105 checks, 0 failed, exit 0**, two boots (`cargo xtask browser --tcg --mem 1024`, `build/browser52.log`, run 26) |
| Transition fixture | `/motion.html` measures width 60 → 140 px at **103.5 px after 652 ms** of a 1200 ms linear transition, painted midpoint `#83608b`; settles at `#1e88e5`; logs `transitions settled applied=3`; a 600 ms idle window has no transition or render lines; moving away reverses to 60 px; a clicked `tabindex` element reaches `:focus` width 120 px and `:focus-visible` height 40 px, painted `#00aaff` |
| Animation cascade | The H1's `.fade-in` starts at `opacity:0`, but `.gradient-text` (later) wins `animation`; the losing reveal's opacity/transform are skipped while `gradient-shift` runs. A single reveal rule with no competing animation is unchanged and host-tested |
| `kerncode.art` HTTPS | Still refused: `the site's certificate is not valid for this address`; certificate validation is unchanged and there is no bypass |
| `kerncode.art` HTTP | Initial layout remains 2,174 nodes / 711 items / height 8,527; settled layout is **421 items / height 10,088** (`style_ms=34 layout_ms=77` first, `style_ms=4 layout_ms=11` after). The gradient H1 paints: heading `(32,192,800,35)`, gradient stop counts `[2,797,839]` (1,638 pixels within 12 of two stops), 3,388 non-background pixels in the box. Against run 25 over the same 971x552 crop, **6,250 / 535,992 pixels (1.17%) changed**; `#d29922` rises 1,725 → 2,421 and `#0d1117` falls 452,774 → 448,609. A real pointer hover on a nav link starts a 150 ms transition and logs `transitions settled applied=5` |
| 128 MiB product boot contract | Re-measured from the artifact: packed module **2822 KiB** (browser ELF 1102 KiB packed), boot ELF **3,069 KiB**, payload **5,891 KiB**; `cargo xtask bootlimit --tcg` **7/7** (`build/bootlimit52.log`). The padded 2821 KiB module starts the kernel at 128 MiB, the damaged-member image carrying the real 2822 KiB module reaches the desktop, the 7599 KiB control still stops in Limine, and `MODULE_BUDGET_KIB` is 2822 with zero headroom |
| Still missing | `:active`, a real `:focus-visible` input-modality heuristic, `clamp()`/`min()`/`max()`, JavaScript/DOM, web fonts, SVG, JPEG/GIF/WebP, media, canvas/WebGL, HTTP/2, `@property`, `position:sticky`, floats, independent per-corner radii, multiple/inset shadows, and a compositor-only animation fast path |

This is still Stoat Browser's own engine, not Gecko. Site-by-site results and
explicit non-claims are in
[BROWSER_COMPATIBILITY.md](BROWSER_COMPATIBILITY.md). Details:
[BROWSER.md](BROWSER.md), [VALIDATION.md](VALIDATION.md),
[BROWSER_PERFORMANCE.md](BROWSER_PERFORMANCE.md).

## Stoat Browser CSS length math and :active state (27 November 2026)

`calc()`, `min()`, `max()` and `clamp()` are now evaluated by a recursive
parser with real unit arithmetic, instead of being dropped. Lengths keep an
absolute and a percentage component through `Len::Calc`, so
`calc(100% - 32px)` reaches layout and resolves against the property's own
basis. The same evaluator serves widths, heights, insets, margins, padding,
borders, gaps, transforms, shadows, font size and line height; unitless
`calc()`/`min()`/`max()`/`clamp()` serves opacity, z-index and flex factors.
Nested functions, parentheses, unary negatives, clamping order and invalid
expressions (type mixing, division by zero) follow the spec, with invalid
declarations rejected rather than producing garbage.

`:active` is tracked from real input: a held left button applies it to the
deepest hit box and its ancestors, and Enter/Space applies it to a focused
`tabindex` element. Release, pointer-leave, navigation, tab switch and the
key-release path clear it, with the same cascade and transition machinery as
`:hover`/`:focus`.

| Item | Result |
| --- | --- |
| Host tests | `cargo test -p stoat-client-apps --lib --offline` **130/130**; `cargo test -p stoat-gfx --lib --offline` **108/108**. Three new tests: math functions and clamping order, math numbers in opacity/flex, and `:active` matching the pressed node plus its ancestors |
| Guest browser acceptance | **110 checks, 0 failed, exit 0**, two boots (`cargo xtask browser --tcg --mem 1024`, `build/browser53.log`, run 27) |
| kerncode H1 | `font-size: clamp(2.5rem, 6vw, 4rem)` resolves to **58.08 px** at the 968 px page width; heading box `(32,207,800,64)`, so the 32 px fallback is gone. **7,288** pixels within 12 of the three gradient stops (36 / 3,567 / 3,685) in an 800x64 box; 13,810 non-background pixels |
| kerncode layout | **421 items / height 10,137** (`style_ms=97 layout_ms=16` first, `style_ms=4 layout_ms=12` after); the first settle evaluates the site's length math |
| `:active` fixture | Held press: width 80 → 120 px, **100.0 px after 200 ms** of a 400 ms transition, painted `#8e24aa`; release returns to 80 px and `#ff9800`; Space held on the focused element returns to 120 px and clears to 80 px; `transitions settled` and two 600 ms idle windows log no frames |
| 128 MiB product boot contract | Re-measured from the artifact: packed module **2831 KiB** (browser ELF 1111 KiB packed), boot ELF **3,069 KiB**, payload **5,900 KiB**; `cargo xtask bootlimit --tcg` **7/7** (`build/bootlimit53.log`). The padded 2831 KiB module starts the kernel at 128 MiB, the damaged-member image carrying the real module reaches the desktop, and the 7600 KiB control still stops in Limine |
| Still missing | JavaScript/DOM, web fonts, SVG, JPEG/GIF/WebP, media, canvas/WebGL, HTTP/2, `@property`, `position:sticky`, floats, independent per-corner radii, multiple/inset shadows, `color-mix()`, a real `:focus-visible` heuristic, and deferred px/percentage comparison inside `min`/`max`/`clamp` |

This is still Stoat Browser's own engine, not Gecko. Details:
[BROWSER.md](BROWSER.md), [VALIDATION.md](VALIDATION.md),
[BROWSER_PERFORMANCE.md](BROWSER_PERFORMANCE.md),
[BROWSER_COMPATIBILITY.md](BROWSER_COMPATIBILITY.md).

## Stoat Browser inline SVG icons (27 November 2026)

The Ring 3 browser now parses and rasterises inline SVG instead of discarding
it. Supported are `<svg>` with `viewBox`, `preserveAspectRatio`, attribute or CSS
sizing and `currentColor`; `<g>`, `<path>` (M/L/H/V/C/S/Q/T/A/Z), `<rect>` with
rounded corners, `<circle>`, `<ellipse>`, `<line>`, `<polyline>` and `<polygon>`;
fill, stroke, stroke width and butt/round linecaps, fill/stroke opacity, element
opacity and transform lists (`preserveAspectRatio` supports default meet and
`none`, not `slice`). Shapes are flattened to polygons and composited
through a new anti-aliased coverage mask in `stoat-gfx`, so strokes and curves
are not jagged or rectangle-filled. This is a static-shape subset: SVG text,
CSS inside SVG, gradients, patterns, filters, clipping/masks, `<use>`, animation
and external `.svg` documents are not implemented.

| Item | Result |
| --- | --- |
| Host tests | `cargo test -p stoat-client-apps --lib --offline` **137/137**; `cargo test -p stoat-gfx --lib --offline` **109/109**. Seven new SVG tests cover viewBox scaling and centring, path and arc flattening, inside/outside fill coverage, `currentColor` and stroke painting, inline attribute sizing and malformed input; `Canvas::fill_mask` has a clipping/coverage test |
| Guest browser acceptance | **115 checks, 0 failed, exit 0**, two boots (`cargo xtask browser --tcg --mem 1024`, `build/browser56.log`, run 29) |
| SVG fixture | `/svg.html` checks the 40x40 check path, the 40x40 circle plus white rect and the 80x40 polygon; geometry is `check=(40,0,40,40) disc=(40,50,40,40) tri=(40,100,80,40)`, the red stroke is present at its sampled vertex, and the blue/green fills and white cut-out are present while the outside corners stay background |
| `kerncode.art` HTTP | Initial layout now **733 items / 21 links / height 8,939** (was 711/15/8,527). Settled layout is **425 items / height 10,137** (`style_ms=38 layout_ms=11 pending=0`). The H1 box is unchanged at `(32,207,800,64)` with font **58.08 px**; run 29 paints **7,541** pixels within 12 of the three gradient stops (36 / 3,440 / 4,065) and 13,810 non-background pixels. The GitHub mark and download glyph, which were absent before, are visible in the screenshot |
| `kerncode.art` HTTPS | Still refused: `the site's certificate is not valid for this address`; certificate validation is unchanged |
| `cargo xtask js` | **26/26 checks, 0 failed, exit 0**, `done=true`, two shell launches (`build/js54.log`). The shell is guest-verified but still not embedded |
| 128 MiB product boot contract | Packed module **2856 KiB** (browser ELF **1136 KiB** packed), boot ELF **3,069 KiB**, payload **5,925 KiB**; budget raised to 2856 with zero headroom; `cargo xtask bootlimit --tcg` **7/7** (`build/bootlimit54.log`) |
| JavaScript embedding constraint | The genuine static SpiderMonkey shell is **18,312,192 bytes** (6.49 MiB gzip -9). The 128 MiB boot payload has **3,291 KiB** free (9,216 limit − 5,925 actual), so it cannot be added to the initramfs. The planned scalable path is a signed, separately installed JS runtime under `/home` launched as a helper over `SPAWNV` pipes with a serialized DOM/event protocol; a reduced interpreter build is the alternative to measure. Full details in [FIREFOX_PORT.md](FIREFOX_PORT.md) |
| Still missing | JavaScript/DOM, web fonts, JPEG/GIF/WebP raster images, external SVG documents and SVG text/CSS/filters/`<use>`/animation, media, canvas/WebGL, HTTP/2, `@property`, `position:sticky`, floats, independent per-corner radii, multiple/inset shadows, `color-mix()`, a real `:focus-visible` heuristic, and deferred px/percentage comparison inside `min`/`max`/`clamp` |

This is still Stoat Browser's own engine, not Gecko. At the Phase 54 checkpoint
JavaScript execution was not faked: the browser still ignored scripts until the
helper/IPC integration. Phase 55 above supersedes that limitation. The SVG work
does not change the certificate policy and no site-specific workaround was added.

## Stoat Browser genuine JavaScript execution (27 November 2026)

The Ring 3 browser no longer ignores `<script>`. It installs no engine in the
initramfs: the 18,312,192-byte genuine SpiderMonkey shell is placed at
`/home/stoat/.stoat-browser/js` on the writable data disk, checked against
SHA-256 `750249a6a08d71c5326e47b96996c33c95ff5dce5944708b67873c4477df75cf`,
and spawned as a separate process with the existing `SPAWNV` descriptor pipes.
The browser writes the generated driver to `/home/stoat/.stoat-js-run.js`,
passes inline and external scripts in document order, and applies the returned
DOM operations to the live document before recomputing cascade, layout and
paint. It is a bounded shim, not a Gecko DOM. Phase 56 adds a persistent event
loop: `addEventListener`/`removeEventListener`/`dispatchEvent`, capture/bubble
dispatch, parser `DOMContentLoaded`/`load`, browser-routed click and keyboard
input, measured `setTimeout`/`setInterval`, and native promise microtasks.
Modules, network APIs, storage, canvas/WebGL, media, event default actions and
element-scoped selectors remain missing.

| Item | Result |
| --- | --- |
| Host tests | `cargo test -p stoat-client-apps --lib --offline js` **3/3**, including protocol `READY`/`WAKE` and driver event/defer assertions; the full browser suite remains green |
| Guest browser acceptance | **152 checks, 0 failed, exit 0** (`cargo xtask browser --tcg --mem 1024`, `build/browser-events9.log`, run 56); superseded by the Phase 57 section below (**172 checks**) |
| Inline and external scripts | `/scripts.html` logs `inline-one` and `external-two` in document order; the helper's first DOM batch is applied after the shell starts |
| Uncaught exception | `throw new Error("fixture-boom")` is surfaced as `fixture-boom` in the browser console without crashing the browser |
| DOM and repaint | A script class change turns the existing 300x60 target green (sampled from the framebuffer); a script-created 120x40 `#js-box` is appended, styled magenta and painted |
| Missing helper | `/degraded.html` with the helper removed through the guest Terminal reports `SpiderMonkey helper is not installed`; the script does not execute and the browser stays responsive |
| Boot size | The helper is **not** in the boot module; payload is **5,831 KiB** (initramfs 2,762 KiB, boot ELF 3,069 KiB), and `cargo xtask bootlimit --tcg` is **7/7**. The measured 128 MiB boot contract is unchanged |
| SpiderMonkey regression | `cargo xtask js --tcg --mem 1024` **26/26**, `done=true`, `exit0=true` |
| Still missing at this checkpoint | `requestAnimationFrame`, ES modules, `fetch`/XHR/WebSocket, localStorage/IndexedDB/service workers, canvas/WebGL, media, event default actions, page focus/input/submit events, element-scoped `querySelector`/`querySelectorAll` (added in Phase 57), same-origin/site isolation and a capability-limited helper package |

At the Phase 56 checkpoint, `kerncode.art`'s external script got past
`document.addEventListener` and registered its listeners, then reported
`navLinks.querySelectorAll is not a function` in its `DOMContentLoaded` handler.
Phase 57 (above) removes that limitation: the script now reaches `js ready` with
no uncaught error and mutates the live page. This is genuine execution through a
protocol boundary, not host forwarding, a fake DOM, or a trimmed engine.

## Stoat Browser element-scoped selectors and live nodes (28 November 2026)

The browser's generated SpiderMonkey driver now exposes real element-scoped
selectors and live node APIs, with every mutation applied to the parsed document
and repainted through the normal cascade and layout. This is the same protocol
boundary, not a second engine, host forwarding or a page-specific path.

| Item | Result |
| --- | --- |
| Guest browser acceptance | **172 checks, 0 failed, exit 0** over two boots (`cargo xtask browser --tcg --mem 1024`, `build/browser-selectors8.log`, run 64) |
| Selector fixture | `/selectors.html` **18/18**: hits and misses through `querySelector`/`querySelectorAll`, `getElementById`, class/tag and attribute queries, descendant and child combinators, `matches`, `closest`, element-scoped queries, a post-mutation `getBoundingClientRect()` returning the changed 220 px width, `classList`/style/attribute/text mutation repainting green, and a real click on a queried node repainting orange |
| Live DOM surface | `children`/`parentElement`/siblings/`contains`, `dataset`, offsets, `getBoundingClientRect`, canvas-free viewport width/height and `scrollX`/`scrollY`/`scrollTo`, plus an initial-only `IntersectionObserver`; geometry is answered synchronously from the live layout |
| kerncode.art | HTTPS refused on its real certificate; HTTP loads 2,174 nodes / 733 items / 21 links / height 8,939 and settles at 425 items / 10,137 px. The external script reaches `js ready` with no uncaught error; typing writes lengths `[0,1,2,3]`, `dom_changed=20`, subtitle accent pixels **0 → 177**; H1 stays at its 58.08 px clamp with 6,805 gradient-stop pixels; nav hover still transitions |
| Host tests | `cargo test -p stoat-client-apps --lib --offline` **140/140**; `cargo test -p stoat-gfx --lib --offline` **109/109** |
| SpiderMonkey regression | `cargo xtask js --tcg --mem 1024` **26/26**, `done=true`, `exit0=true` |
| Boot size | initramfs **2,768 KiB**, boot ELF **3,069 KiB**, payload **5,837 KiB** of 9,216 KiB; `cargo xtask bootlimit --tcg` **7/7**; the helper stays on disk |

Remaining limits: the selector engine has no sibling combinators (`+`, `~`) or
`:has()`, and query results are snapshots rather than live `NodeList` objects.
There is still no `requestAnimationFrame`, ES modules, `fetch`/XHR/WebSocket,
storage, canvas/WebGL, media, event default actions or page focus/input/submit
lifecycle, so modern frameworks remain blocked. On TCG the kerncode typing
effect completed three characters in the 150 s sample because the animated
10,000-pixel page paints only every tens of seconds; the mechanism and live
repaint are proven, not a 60 fps completion.

## Stoat Browser asynchronous web foundation (28 November 2026)

`fetch`, async `XMLHttpRequest`, `document.cookie` (with `HttpOnly` hidden),
host-backed `localStorage`/`sessionStorage`, and present-driven
`requestAnimationFrame` now run through the same SpiderMonkey protocol boundary.
`fetch` returns a real `Response` (`status`, `ok`, headers, `text()`/`json()`/
`arrayBuffer()`), follows redirects, rejects network and certificate failures,
and exposes a chunked body incrementally through `body.getReader()`;
`AbortController` rejects an in-flight request with `AbortError`. rAF is
scheduled by the compositor's present path, one callback per presented frame
with that frame's timestamp, and stops requesting frames when idle. Timers,
native promises, `queueMicrotask` and rAF share one measured clock.

| Item | Result |
| --- | --- |
| Guest browser acceptance | **210 checks, 0 failed, exit 0** over two boots (`cargo xtask browser --tcg --mem 1024`, `build/browser-webapi11.log`, run 74) |
| Async fixture | `/webapi.html`: exact fetch bodies (plain, relative, redirect, chunked, gzip), three stream chunks at cumulative `10,20,31`, `AbortError` and bad-certificate rejection, a valid TLS fetch, XHR status/readyState/progress/body, storage and cookies across an F5 reload, four presented rAF frames with timestamps and cancellation, and promise/microtask/timer ordering |
| Real internet | `https://example.com/` fetch completed in **519 ms** (577 bytes); `https://kerncode.art/` is refused on its certificate and the refusal is never bypassed |
| Deliberate-break proof | Rejections routed to `resolve` made the guest log `abort-rejected=resolved` and the gate fail; localStorage reads forced to miss made both storage-persistence checks fail. Both edits were reverted and the final run is green |
| Host tests | `cargo test -p stoat-client-apps --lib --offline` **143/143**; `cargo test -p stoat-gfx --lib --offline` **109/109** |
| SpiderMonkey regression | `cargo xtask js --tcg --mem 1024` **26/26**, `done=true`, `exit0=true` |
| Boot payload | initramfs **2,774 KiB**, boot ELF **3,085 KiB**, payload **5,859 KiB** of 9,216 KiB; `cargo xtask bootlimit --tcg` **7/7** |

Remaining limits at that point: no ES modules, WebSocket, IndexedDB or service
workers, no canvas/WebGL or media, no CORS or mixed-content enforcement, and
script requests were not yet origin-restricted. ES modules landed next (below).

## Stoat Browser ES modules (28 November 2026)

`<script type="module">` now runs real ES modules inside Stoat Browser's own
engine. The driver fetches the static graph over the browser's HTTP/TLS stack,
resolves every specifier through the host against the importing module's URL,
and hands the unchanged module bodies to SpiderMonkey's `parseModule`,
`registerModule`, `moduleLink` and `moduleEvaluate`. Default, named, renamed and
namespace imports, re-exports, `export *`, live bindings, cycles, inline
modules and `this === undefined` are the engine's semantics, not a shim. Modules
are excluded from classic script order: the module graph runs after the classic
scripts and before `load`.

| Item | Result |
| --- | --- |
| Guest browser acceptance | **245 checks, 0 failed, exit 0** over two boots (`cargo xtask browser --tcg --mem 1024`, `build/browser-modules9.log`, run 83) |
| ES-module fixture | `/modules.html` **35/35**: a 16-file graph with default, named, renamed and namespace imports; re-export and `export *`; live bindings (`live-before=one`, `live-after=two`); `./`, `../`, `/`, full `https://` and a TLS-fetched module; a two-module cycle; an inline module; `module-this-undefined=true` and `module-leak=undefined` |
| Failure visibility | A 404 dependency logs `module load failed: … HTTP 404`; `syntax.js` logs `module load failed: … missing variable name, got '='`; a later module (`module-after-bad=ok`) and a later classic script (`classic-after=1`) still run |
| Dedupe and order | `GET /modules/dep.js count=1`, one `dep-evaluated` line; classic → modules → `load` → later classic |
| Deliberate-break proof | The resolver returning the raw specifier failed all 22 module checks (`build/browser-modules-break.log`, 243 checks / 22 failed, run 81); restored exactly, final run green |
| Host tests | `cargo test -p stoat-client-apps --lib --offline` **144/144**; `cargo test -p stoat-gfx --lib --offline` **109/109** |
| SpiderMonkey regression | `cargo xtask js --tcg --mem 1024` **26/26**, `done=true`, `exit0=true` |
| Boot payload | initramfs **2,774 KiB**, boot ELF **3,085 KiB**, payload **5,859 KiB** of 9,216 KiB; `cargo xtask bootlimit --tcg` **7/7**; the helper stays on disk |

Remaining limits: no WebSocket, IndexedDB or service workers; no dynamic
`import()`, import maps, worker modules or bare-specifier resolution (a bare
specifier is joined as a relative URL); no canvas/WebGL or media. YouTube,
ChatGPT and browser games remain blocked by media, canvas/WebGL and the
remaining APIs, not by modules. Script requests are still not CORS-restricted.
See [BROWSER.md](BROWSER.md) and
[BROWSER_COMPATIBILITY.md](BROWSER_COMPATIBILITY.md).

## Image Viewer and shared file associations (29 November 2026)

`stoat-image` is a real unprivileged Ring 3 application (protocol identity 12,
`ImageViewer`) reached through the existing `stoat_util::assoc` table. Files'
Enter/double-click and the Terminal's `image <path>` command share the
`is_image_name` decision. The viewer reads PNG/BMP bytes through the user VFS,
fits with the source aspect ratio, supports real zoom and pixel-accurate 100%,
navigates the same directory listing Files uses, shows filename and decoded
dimensions in the title, and reports corrupt/unsupported files in-window.
This section records the original PNG/BMP pass; the next PDF section adds
baseline JPEG to the same decoder and association. GIF/WebP/APNG, progressive
JPEG, EXIF orientation and image panning remain unimplemented.

| Item | Result |
| --- | --- |
| UX workflow | `cargo xtask ux --tcg --mem 1024` **263 checks, 0 failed** (`build/image-viewer-ux-final.log`, run 28), including V0–V8: known PNG quadrants sampled from the framebuffer, 100% geometry, BMP pixel, previous/next around a corrupt file, JPEG refusal and terminal-by-path launch |
| Interactions | **116 checks, 0 failed** (`build/image-viewer-interactions2.log`) |
| Browser | **316 checks, 0 failed** (`build/image-viewer-browser.log`) |
| Boot limit | **7/7** (`build/image-viewer-bootlimit.log`); product initramfs **2754 KiB**, UX image **2788 KiB**, 2856 KiB budget unchanged |
| Host tests | `stoat-client-apps` image_viewer **2/2**; `stoat-util` association tests **5/5** |

## StoatSheet and CSV associations (29 November 2026)

StoatSheet is a genuine unprivileged spreadsheet with a 200x26 grid, text,
numbers and formulas (`SUM`, `AVERAGE`, `MIN`, `MAX`, references, arithmetic and
parentheses), immediate dependent recalculation, rectangular selection,
insert/delete row and column, CSV Save/Save As/Open through the native picker,
unsaved-close and overwrite guards, and visible `#REF!`, `#CIRC!`, `#DIV/0!`,
`#VALUE!` and `#ERROR!` cells. It has protocol identity `SHEET = 13` and its own
window, but runs as the Sheet mode of the existing unprivileged Notes ELF
(`sheet:` launch argument); a separate ELF would have added 151 KiB packed and
broken the 2856 KiB boot budget. The shared `stoat_util::assoc` table routes
`.csv` to `Handler::Sheet`, so Files double-click and the launcher agree.

| Item | Result |
| --- | --- |
| UX workflow | `cargo xtask ux` **371 checks, 0 failed** (`build/pdf-ux-final3.log`), including W0–W9: launcher, real cell entry, formula D2 `15`→`24`, all error classes, 95-byte CSV read-back via `c-cat`/`c-count`, overwrite confirmation cancellation with `sheet-keep.csv` intact, Files association reopen and framebuffer value comparison |
| Interactions | **116 checks, 0 failed** (`build/sheet-interactions.log`) |
| Browser | **316 checks, 0 failed** (`build/sheet-browser.log`) |
| Adversarial | **PASS** (`build/sheet-adversarial.log`) |
| Boot limit | **7 checks, 0 failed** (`build/sheet-bootlimit.log`); product initramfs **2809 KiB**, UX image **2844 KiB**, budget **2856 KiB** |
| Host tests | `stoat-client-apps` **187/187** (7 Sheet); `stoat-util` association **5/5**; `cargo test -p stoat-util --lib` |

Limits: CSV saves displayed results, not formula source; reopening restores the
values and error strings but not the formulas or red error styling. No charts,
cell formatting, multi-sheet workbooks, undo, range copy/paste, sorting or
XLSX/ODS. The grid is fixed at 200x26.

## PDF Reader and baseline JPEG (30 November 2026)

PDF Reader is the `pdf:` mode of the existing unprivileged `stoat-image` ELF,
with its own protocol identity `PDF_VIEWER = 14`, window and Ring 3 process. It
parses real PDF bytes through `crate::fs` and renders text, paths and embedded
JPEG/Flate images into a page surface; Fit/100%/zoom each re-render, page
navigation and scrolling are real, and malformed/encrypted/composite-font cases
produce visible, specific messages. The same ELF now decodes baseline
sequential JPEG, and the shared `stoat_util::assoc` table routes `.pdf` to
`Handler::PdfViewer` and `.jpg`/`.jpeg` to `Handler::ImageViewer`; the launcher
has both entries. No kernel capability, privileged read path or second runtime
was added.

| Item | Result |
| --- | --- |
| UX workflow | `cargo xtask ux --tcg --mem 1024` **371 checks, 0 failed** (`build/pdf-ux-final3.log`), including V0b Image Viewer launcher search and V6 real JPEG, and P0–P10 PDF: launcher search, Files association, real 2-page parse, page 1/2 framebuffer mismatch **123,170 px**, zoom surface growth `823x549`→`900x600` and mismatch **157,648 px**, scroll, Home/End, malformed and encrypted error windows, composite-font warning and clean closes |
| Interactions | **116 checks, 0 failed** (`build/pdf-interactions.log`) |
| Browser | **316 checks, 0 failed** (`build/pdf-browser.log`) |
| Adversarial | **PASS** (`build/pdf-adversarial.log`) |
| Boot limit | **7 checks, 0 failed** (`build/pdf-bootlimit-final.log`); product initramfs **2795 KiB**, UX **2838 KiB**, budget **2856 KiB** |
| Host tests | `stoat-client-apps` **192/192** (3 PDF, 2 JPEG); `stoat-util` association **5/5**; `stoat-protocol` **19/19** |

Limits: the PDF reader is a bounded subset, not a full PDF engine. It does not
decrypt files, execute JavaScript/forms/annotations, handle inline images,
LZW/ASCII85/RunLength streams, JPEG 2000/JBIG2, transparency groups, patterns,
shadings, page rotation, tagged text or arbitrary embedded fonts. Text uses the
nearest bundled bitmap face, so metrics can differ from a commercial renderer.
JPEG is baseline only; progressive, arithmetic, CMYK/Adobe-inverted and
EXIF-rotated JPEGs are refused. See `docs/DESKTOP_READINESS.md` for the exact
acceptance evidence and `docs/BOOT_MEMORY.md` for the size work.

## Photographic wallpapers and a paged picker (6 December 2026)

| Item | Result |
| --- | --- |
| Wallpaper collection | WORKING, GUEST-VERIFIED. Nine built-in styles: Forest, Winter, Midnight, Dunes (procedural) and Coast, Alpine, Rainforest, Meadow, Lagoon (photographic). |
| Photographic pipeline | WORKING, GUEST-VERIFIED. Five 800 x 450 baseline JPEGs decoded by the shared `stoat_gfx::jpeg` decoder, the same bounded decoder used by the Image Viewer and PDF reader. Settings renders 160 x 90 previews; the desktop decodes the full image once into its background cache. |
| Picker paging | WORKING, GUEST-VERIFIED. Five cards per page with pointer chevrons; Tab and Left/Right reveal the selected page. The Settings layout is unchanged. UX **389/0**, including the 23-tab order through nine wallpapers. |
| Boot budget | **3,055 KiB** boot ELF, **1,496 KiB** initramfs, **4,552 KiB** payload. `MODULE_BUDGET_KIB` remains **2,856 KiB** (1,360 KiB headroom). Five photographs replace 748,800 bytes of RGB565 and shrink the boot ELF by 97,264 bytes. |

Limitation (closed by Phase 79 below): this pass shipped built-in wallpaper
styles only. The shared decoder, the bounded 2 MP / 16 MiB limits and the
existing full-image path became the basis of the Image Viewer's Set wallpaper
action in the next pass.

## Your own picture as wallpaper (6 December 2026)

| Item | Result |
| --- | --- |
| User wallpaper | WORKING, GUEST-VERIFIED. The Image Viewer's **Set wallpaper** action sends the open baseline JPEG through ABI 1.23 `SET_WALLPAPER` (capability `WALLPAPER`, bit 4). The kernel validates and decodes it with the shared `stoat_gfx::jpeg` decoder, copies it to `/home/stoat/.wallpaper.jpg`, and submits `wallpaper = Picture` through the ordinary settings channel. |
| Desktop render | WORKING, GUEST-VERIFIED. The desktop reads and decodes the copy, logs `wallpaper picture path=… image=WxH`, and redraws. A missing or damaged file falls back to Forest and is logged. |
| Picker entry | WORKING, GUEST-VERIFIED. **Your picture** is the tenth card, slot five of page two, listed only while the picture exists or is selected. Ten entries still fit two pages of five, so the window and vertical layout are unchanged. |
| Revert and persistence | WORKING, GUEST-VERIFIED. Selecting Midnight from page one restores a built-in style without deleting the picture; selecting the picture again re-renders it. `wallpaper = Picture` goes through the existing `stoat-desktop.conf` persistence and is restored at boot. |
| Existing picker gates | PASS. Host tests cover nine built-in styles, both pages and the 23/24-Tab orders without/with a picture; the live UX pass re-selects Midnight, the third card of page one, so the click-the-third-card path still selects the same built-in style. |
| Boot budget | **3,055 KiB** boot ELF (3,129,160 bytes), **1,498 KiB** initramfs (1,534,464 bytes), **4,554 KiB** payload. `MODULE_BUDGET_KIB` remains **2,856 KiB**, 1,358 KiB headroom. |
| Evidence | UX **396 checks, 0 failed** on the final image (including the reboot); host **813/0**; package apps **68/0**; build and image PASS. Details and hashes: `docs/evidence/phase79-user-wallpaper/`. |

Limitation: only baseline JPEG can become wallpaper (PNG and BMP stay
view-only), and there is one fixed picture slot rather than a gallery of
several user pictures.
