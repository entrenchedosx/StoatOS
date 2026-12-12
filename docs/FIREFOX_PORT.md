# Mozilla on StoatOS: NSPR milestone and SpiderMonkey status

**Started as the 11 November 2026 checkpoint; later phase updates at the end supersede it.** This is an
implementation record, not a browser claim.

**Outcome: NSPR 4.35 is GUEST-VERIFIED on StoatOS. The genuine SpiderMonkey shell is compiled, linked and
GUEST-VERIFIED (26/26), and since Phase 55 the Ring 3 Stoat Browser runs it as an on-disk helper for genuine
inline/external scripts and a bounded DOM. Gecko and the Firefox frontend are NOT STARTED. The custom Stoat
Browser is not Firefox.**

> **Related claims — keep these separate.** This page owns the Mozilla/Firefox implementation record.
> [BROWSER.md](BROWSER.md) is the independent Stoat Browser engine; [BROWSER_PORT.md](BROWSER_PORT.md) is the
> **BLOCKED** Chromium port. NSPR details: [NSPR.md](NSPR.md). NSS freebl cryptography and the missing NSS TLS:
> [NSS.md](NSS.md). Native Rust std: [RUST_NATIVE.md](RUST_NATIVE.md). The canonical claim index is
> [docs/README.md](README.md#browser-and-mozilla-which-document-answers-what).

Starting commit: `964223d`. Current checkpoint commit: `8b979dc` (NSPR port). The official Firefox source and
all host build products live under git-ignored `build/ext/`; they are not part of the repository.

## 1. Guest-verified Mozilla NSPR

NSPR is the first genuine Mozilla runtime executing natively in StoatOS.

| Item | Result |
| --- | --- |
| Official source | NSPR 4.35, `https://archive.mozilla.org/pub/nspr/releases/v4.35/src/nspr-4.35.tar.gz` |
| Source SHA-256 | `7ea3297ea5969b5d25a5dd8d47f2443cda88e9ee746301f6e1e1426f8a6abc8f` |
| Compilation | 71 NSPR objects linked into `build/c/ports/nspr/libnspr4.a` |
| Platform layer | `userland/ports/nspr/_stoat.h`, `_stoat.cfg`, `nsprtest.c` |
| Guest test | `nspr: SUMMARY pass=28 fail=0`, process exit status 0 |
| C gate | 63 checks, 0 failures, at both 128 MiB and 512 MiB; includes `ctest: PASS nspr` |
| Evidence | `build/nspr/serial.log`, `build/ctest-512.log`, `build/ctest-128.log` |

The 28 tests exercise actual NSPR code for threads and joining, mutexes and condition variables, TLS,
monotonic/real time, timers, PRFileDesc file I/O, sockets/TCP, polling, error translation and PR_Malloc. StoatOS
libc gained the interfaces NSPR actually needed: `uname`, `getrlimit`, `select`, `readv`/`writev`, netdb,
`dlfcn` stubs, socket options and errno constants. No Mozilla function was reimplemented as a fake `PR_*` API,
and no syscall returns fake success.

The full C gate remains green after the NSPR integration. The change did not alter the 128 MiB base boot
architecture or link applications into every executable.

## 2. SpiderMonkey source pin (11 November 2026 checkpoint; later updates supersede)

Firefox 52.9.0esr was chosen because its standalone SpiderMonkey is C++ and does **not** require a Rust target.
Modern Firefox/SpiderMonkey requires Rust, which StoatOS does not yet provide.

| Item | Result |
| --- | --- |
| Official archive | `firefox-52.9.0esr.source.tar.xz` |
| Archive SHA-256 | `c01d09658c53c1b3a496e353a24dad03b26b81d3b1d099abc26a06f81c199dd6` |
| Archive size | 214,087,304 bytes (205 MiB) |
| Extracted tree | `build/ext/firefox-52.9.0esr` |
| Extracted size / files | 1.4 GiB / 150,947 files |
| Build interpreter | Python 2.7.18 at `build/ext/Python-2.7.18/python27`, verified |
| SpiderMonkey configure | **not run** |
| SpiderMonkey compilation | **not started** |
| SpiderMonkey guest execution | **not tested** |

The source tree and build products are git-ignored and were not committed. The host has 24 GiB free on `C:`,
enough for the standalone JS tree; this is not the 30+ GiB needed by a full Gecko/Firefox build.

## 3. Host toolchain blocker

Firefox 52's `js/src/configure` is a wrapper around `configure.py`; the bootstrap requires Python 2.7 and then
autoconf 2.13/m4 to generate `js/src/old-configure` from `js/src/old-configure.in`.

* Python 2.7.18 built successfully after forcing `-std=gnu89`; `configure.py` can run.
* m4 1.4.19 failed because its bundled `spawn.h` conflicts with modern glibc's
  `posix_spawn_file_actions_addchdir`.
* m4 1.4.18 then failed in gnulib `c-stack.c` because modern glibc defines `SIGSTKSZ` as a `sysconf()` call,
  which is invalid in `#if`. Patching that host-only guard let the build advance.
* The next failure is gnulib `freadahead.c`: its glibc portability branch aborts with
  `Please port gnulib freadahead.c to your platform`.
* Consequently autoconf 2.13 was not installed and **`js/src/configure` was never executed**. There is no
  `js/src/old-configure`, no `config.data`, no JS object files and no `js` shell.

This is a host-tool bootstrap failure, not evidence that SpiderMonkey compiles for StoatOS. No `__linux__` macro
was defined to bypass a platform check, and no Mozilla test was reported as passed without execution.

## 4. Capability matrix (11 November 2026 checkpoint; later updates supersede)

| Need | State at this checkpoint | Classification |
| --- | --- | --- |
| Genuine NSPR runtime | NSPR 4.35 linked and 28/28 guest checks pass | GUEST-VERIFIED |
| libc interfaces used by NSPR | Implemented and exercised by NSPR | GUEST-VERIFIED |
| C++ exceptions/RTTI/unwinding | Not implemented; libc++ built without them | NOT IMPLEMENTED |
| Dynamic linker, shared objects, dynamic TLS, `dlopen` | In-process ELF64 linker (docs/DYNAMIC_LINKING.md): shared objects, `dlopen`/`dlsym`, TLS GUEST-VERIFIED in `dyntest`; no `PT_INTERP`/PIE. NSPR's own tests have not been re-linked against it yet (NSPR still builds with the old stub) | PARTIAL |
| libm | Only a small subset exists | PARTIAL |
| Wide characters, locale, iconv | Not implemented | NOT IMPLEMENTED |
| SpiderMonkey target configuration | Source present, no target mapping or configure | NOT STARTED |
| SpiderMonkey shell in guest | No binary exists | BLOCKED |
| NSS/TLS and certificate validation | No Mozilla NSS stack | NOT IMPLEMENTED |
| Gecko/XPCOM/widget/compositor | No Gecko source work | NOT STARTED |
| Firefox frontend, tabs, profile, packaging | No Firefox executable or launcher | NOT STARTED |
| 128 MiB base boot and existing OS gates | Preserved; ctest passes at 128 and 512 MiB | GUEST-VERIFIED |

## 5. Next executable steps

1. Finish a working host autoconf 2.13 bootstrap without weakening Mozilla's platform checks. Resolve the gnulib
   `freadahead.c` portability error in the host m4 build (or use a supported pre-generated
   `js/src/old-configure` from a verified source package); then run the first standalone configure.
2. Validate the upstream tree with a host-only interpreter build before cross-compiling. This produces the host
   tools and proves the source itself is buildable.
3. Create a StoatOS compiler wrapper/sysroot using clang `--target=x86_64-unknown-none-elf`, StoatOS libc and
   libc++ headers, `crt0.o`, `libc.a`, `libcxx.a` and `userland/linker.ld`. Add a genuine StoatOS mapping to
   Mozilla's target detection; do not define `__linux__`.
4. Fill the actual libm and C++ runtime gaps reported by the SpiderMonkey compile. Build interpreter-only
   SpiderMonkey first, package the `js` shell as a guest application, and run the required acceptance program in
   QEMU.
5. Only after a genuinely guest-executed JS shell: add the requested objects/arrays/closures/exceptions/GC/
   promises/async/modules tests, then start Gecko and a StoatGlass widget backend.

## 6. Honest classification (11 November 2026 checkpoint; later updates supersede)

| Capability | Classification |
| --- | --- |
| NSPR source compilation | GUEST-VERIFIED |
| NSPR guest runtime/tests | GUEST-VERIFIED |
| Firefox 52.9.0esr source acquisition | COMPLETE (source only) |
| SpiderMonkey compilation | BLOCKED (host autoconf/m4 bootstrap; then target/runtime work) |
| SpiderMonkey guest execution | NOT STARTED |
| Gecko compilation/execution | NOT STARTED |
| Firefox frontend and desktop launcher | NOT STARTED |
| Full Firefox acceptance tests | NOT RUN |

## Phase 2 update (13 November 2026)

See docs/RUNTIME_PHASE2.md for the status of every runtime area. In short: dynamic linking, a real libm, advisory file
locks and the POSIX gaps are guest-verified by `cargo xtask firefox-runtime`; C++ exceptions/unwinding and Rust `std`
are **not implemented** and their exact blockers are listed there; no Mozilla source was compiled in this phase.

## Phase 41 update (23 November 2026): the XPCOM string layer runs

The Phase 1 capability and classification tables above are historical; this
section records the current XPCOM string status. The reset tree at GitHub
`d16b3b3` was audited first. The pinned Gecko checkout
is still `5836a062` (2025-07-08), the SpiderMonkey objdir and configure are
intact, and the full `xpcom/` tree is present. The first authentic XPCOM
milestone is now real rather than source-only: `cargo xtask xpcom-string
--tcg --mem 512` compiles `xpcom/string` (including its Rust bridge C++ unit),
`nsTArray.cpp`, `nsCRTGlue.cpp`, the mfbt/mozalloc/mozglue units the layer
references and the Rust `nsstring` crate for `x86_64-unknown-stoatos`, links
them into a static test ELF, and runs 21 checks in the guest with no failures.
The conversion checks enter the Rust bridge through `NS_ConvertUTF8toUTF16` and
`NS_ConvertASCIItoUTF16`, so the crate is executed, not merely linked.

This closed the "nothing built" state of MOZ-004 and added a second
guest-verified Mozilla Rust component to MOZ-006. It did not create a browser
or libxul, and it did not yet include `nsISupports`; Phase 42 adds that object
foundation. The component manager, registry, threads layer, widget backend and
Gecko runtime remain absent, so phase 6 and 7 rows remain unticked. The honest
next steps are the XPCOM threads layer (`nsThread`, event targets, timers over
NSPR), then the component manager, before any widget or Necko integration.

One libc gap was closed while doing this because real Mozilla code needed it:
`memalign` (mozalloc's `moz_xmemalign`). The harness also gained a tracked XPIDL header
generator that uses Mozilla's own emitter instead of hand-written
declarations.


## Phase 42 update (23 November 2026): the XPCOM object foundation runs

`cargo xtask xpcom-core --tcg --mem 512` builds and executes the genuine
Mozilla object foundation: **43/43 guest checks, 0 failures, `done=true`,
totals matched, no kernel fault**. The new upstream units are
`xpcom/base/nsISupportsImpl.cpp` (the real `NS_TableDrivenQI`),
`xpcom/base/nsCOMPtr.cpp`, and the headers `nsISupportsImpl.h`,
`nsISupportsUtils.h`, `nsCOMPtr.h` and `nsID.h`, linked with the Phase 41
`xpcom/string` closure and Rust `nsstring` bridge. Mozilla's `print_header`
generates the XPIDL headers, including every `xpcom/threads` interface that
`nsThreadUtils.h` includes and the test-only `nsIStoatProbe` interfaces.

The guest verifies the zero-based XPCOM refcount contract, balanced
`AddRef`/`Release`, destruction exactly on the last release, `nsCOMPtr`
scope/forget/swap and null-QI, `RefPtr` raw/copy/forget ownership, table-driven
`QueryInterface` for two interfaces with pointer adjustment to the second base,
the canonical `nsISupports`, `NS_ERROR_NO_INTERFACE` with a cleared
out-parameter, `CallQueryInterface`, inherited `NS_IMPL_ISUPPORTS_INHERITED`,
interface methods over `nsString` and UTF-8 (including an astral character),
and `NS_DECL_THREADSAFE_ISUPPORTS` across a real NSPR worker: the worker's last
`Release` destroys the object on the worker, and four workers perform 4 000
AddRef/Release pairs without leaking or corrupting the atomic count.

One platform defect was fixed rather than worked around. The StoatOS patch in
`mfbt/DbgMacro.h` still hid every stream-based `mozilla::DebugValue` because
libc++ once lacked iostreams; Phase 23 has since provided them, and
`nsCOMPtr.h` needs `DebugValue` to compile. The branch is removed in
`toolchain/mozilla/0002-spidermonkey-configure-and-ostream.patch`. `MOZ_DBG`
remains expression-only on StoatOS, so no new runtime dependency is linked.

This is still not XPCOM. There is no `nsThread`, event-target or timer
implementation, component manager, registry, cycle collector, `nsDebugImpl`,
xpcomglue or Gecko runtime, and `NS_InitXPCOM`/`NS_InitMinimalXPCOM` are not
called. Gecko 142 has no `NS_InitXPCOM2`; `NS_InitMinimalXPCOM` alone requires
`nsThreadManager::Init`, `nsTimerImpl::Startup`, the component manager, the
cycle collector, shared thread pools, telemetry and the background hang
monitor, while `NS_InitXPCOM` additionally needs the Chromium `MessageLoop` and
IPC IO thread, the directory service and NSS. The next achievable upstream
execution milestone is the threads layer, not a fake initializer.

Both XPCOM gates require the pinned `build/ext/gecko-dev` checkout, the
documented `js/src` configure (`build/gecko-configure.sh`) that produces
`build/ext/gecko-build/dist/include`, and Mozilla's build virtualenv for
`ply`. They fail with instructions instead of silently using a cached object
directory.

The test image is 781 680 bytes (`sha256 c4e0bf97...`), boots with 512 MiB, and
reports 6 656 bytes live in a single 65 536-byte arena at exit. It is a
dedicated large-payload image, not the 128 MiB product boot.


## Phase 45 update (24 November 2026): Gecko's synchronization layer runs

`cargo xtask xpcom-core --tcg --mem 512` now executes **47/47 guest checks, 0
failures**. The four new checks exercise Mozilla's own synchronization code, not
a StoatOS approximation:

| Check | Upstream behaviour exercised |
| --- | --- |
| `mozilla-mutex-mutual-exclusion` | Two NSPR workers take `mozilla::Mutex` 2 000 times each; the final counter is exactly 4 000. |
| `mozilla-mutex-trylock` | `TryLock` fails while the current thread owns the mutex and succeeds after `Unlock`. |
| `mozilla-condvar-wake` | A worker sets a predicate under the mutex and `CondVar::Notify`; the main thread waits with `CondVar::Wait` and rechecks the predicate. |
| `mozilla-condvar-timeout` | A 5 ms `CondVar::Wait(TimeDuration)` returns `CVStatus::Timeout` rather than hanging. |

New compiled upstream units are `mozglue/misc/Mutex_posix.cpp`,
`mozglue/misc/ConditionVariable_posix.cpp` and
`mozglue/misc/TimeStamp_posix.cpp`, used through the real
`mozilla/Mutex.h`, `mozilla/CondVar.h` and `mozilla/TimeStamp.h` headers. Two
configure details were required: `HAVE_CLOCK_MONOTONIC=1` (otherwise Gecko
selects the macOS-only `pthread_cond_timedwait_relative_np`), and exporting
`tools/profiler/public/ProfilerThreadSleep.h`, whose disabled-profiler no-op
macro `CondVar.h` includes unconditionally. The exported header comes from the
pinned revision; no Mozilla source file was edited for this milestone.

This is **not** the XPCOM threads layer. There is still no `nsThread`, event
queue, event target, timer implementation, component manager or
`NS_InitMinimalXPCOM`, and no Gecko DOM, HTML parser, layout or graphics. The
next authentic step remains the threading/event layer over this synchronization
foundation, followed by the component manager. A Gecko page still cannot be
loaded or rendered by StoatOS.

### Why Gecko rendering is not possible from this checkout

The pinned tree (`5836a062`, 2025-07-08) is a **sparse** checkout. `js/`,
`xpcom/`, `mfbt/`, `mozglue/`, `intl/`, `memory/`, `config/`, `build/`,
`python/`, `third_party/`, `testing/`, `modules/` and `tools/` have source;
outside those, directories such as `dom/`, `layout/`, `gfx/` and `browser/`
contain only `moz.build` files. The existing objdir
(`build/ext/gecko-build`) was configured with `MOZ_BUILD_APP=js` and contains a
working SpiderMonkey shell, not a Gecko build. A full Gecko build needs those
missing source trees plus widget, networking, font, media and platform
adapters, and far more than the currently free disk. Nothing in this phase
changed that: the custom Stoat Browser remains the only browser, with no
JavaScript or media stack, so YouTube cannot work. See
[BROWSER.md](BROWSER.md) for its exact limits.

### Live YouTube failure, 24 November 2026

A temporary run of the real browser harness navigated the shipped Stoat Browser
to `https://www.youtube.com/` through QEMU user networking. The harness was
restored afterwards; the evidence is retained under `build/validation/`.

| Stage | Observed |
| --- | --- |
| DNS | `net: DNS www.youtube.com -> 142.251.150.4` at 55.354 s |
| TCP/TLS | The browser advanced past the connect/handshake path and wrote the HTTP request; no TLS or certificate error was reported. |
| HTTP response | No response bytes arrived. At 85.280 s the browser reported `browser: failed https://www.youtube.com/: The server took too long to answer` (its 30 s response limit). |
| Error page | The browser then logged `title="This page could not be loaded" nodes=15 items=7`; this is Stoat Browser's own error page, not YouTube. |
| Host control | `curl --resolve www.youtube.com:443:142.251.150.4 https://www.youtube.com/` returned `HTTP/1.1 200 OK`, so the host could reach the same address. |

No YouTube HTML was parsed, no script was executed and no image or media
request was made. The failure is before the JavaScript and media stages. The
screenshot is `build/phase45/youtube-failure.png` (SHA-256
`4cc86869cd147f61d769f4c0e0f3e21e9b4cce3fc46b7dc68754bf3777d68eef`); the
three extracted serial lines are in `build/phase45/youtube-probe.log`.
This evidence does not identify the exact TCP/TLS/HTTP cause of the missing
response; it does establish that the custom browser cannot currently reach the
YouTube document at all, so no custom-engine JavaScript or CSS work could make
YouTube function.

## Phases 54-57 update (27-28 November 2026): the SpiderMonkey embedding boundary

The genuine SpiderMonkey shell is the only executable JavaScript engine in
StoatOS. Phase 54 measured why it cannot enter the initramfs; Phase 55 made it
the Ring 3 browser's on-disk script helper. The size boundary is concrete rather
than an estimate. The Phase 54 measurements are retained below; Phase 56's
measured payload is **5,831 KiB** with a **2,762 KiB** initramfs, leaving
**3,385 KiB** of headroom under the 9,216 KiB boot budget. Both sets are
historical: the product image now carries neither the browser ELF nor a browser
module ([BOOT_MEMORY.md](BOOT_MEMORY.md), Phase 64).

| Quantity | Phase 54 measured value |
| --- | --- |
| Shell binary | `build/ext/gecko-build/dist/bin/js`: 18,079,616 bytes, static x86-64 ELF, stripped, base `0x400000` |
| Shell compressed | 6,809,688 bytes with `gzip -9` (6.49 MiB) |
| Product initramfs | 2,856 KiB packed (browser ELF 1,136 KiB packed) |
| Product boot payload | 5,925 KiB of a 9,216 KiB limit for a 128 MiB guest |
| Free payload headroom | **3,291 KiB** (3.21 MiB) |

Even the best-case deflate member of the initramfs cannot carry a 6.49 MiB
engine into the 3.21 MiB headroom. Raising the product payload limit again would
break the measured 128 MiB boot contract, so it is not the solution.

### Staged plan for genuine execution

1. **On-disk helper package, no initramfs growth.** Install the verified shell as
a package under `/home` (the same COW filesystem that already persists the
profile), then launch it from the browser with `SPAWNV` and the existing pipe
descriptors. Package signatures and per-app capabilities do not exist yet and
are a prerequisite for treating a downloaded engine as trusted system code.
2. **Script execution and a protocol.** Execute inline and external scripts in
the helper, return `console` output and exceptions, and define a bounded
request/response protocol for the document. This proves genuine execution
before any DOM facade is attempted.
3. **DOM and events.** Expose `document`, `window`, elements and nodes, with
`querySelector`/`querySelectorAll`/`getElementById` (Phase 57), creation, removal,
attributes, `classList`, `style`, listeners and keyboard/mouse/form events.
Every mutation must return a layout invalidation to the browser; a static
snapshot is not acceptable. Timers, `requestAnimationFrame`, promises and
modules follow the same event loop.
4. **Measure, then shrink if needed.** Build a reduced interpreter-only shell
(no JIT, minimal Intl) and record its compressed size. If it fits the product
payload, that is an alternative; if not, the on-disk helper is the only path
that preserves the 128 MiB boot contract.

Phase 55 implemented steps 1 and 2 and the first slice of step 3. The browser
verifies the pinned 18,079,616-byte shell at
`/home/stoat/.stoat-browser/js`, generates a driver at
`/home/stoat/.stoat-browser/run.js`, spawns it with `SPAWNV` pipes and applies a
line-protocol DOM/console batch to the live document; class/attribute/text and
created-element mutations trigger real layout and repaint, and a missing helper
produces a clear diagnostic. A bounded shim covers `console`, exception text,
creation/insertion/removal, `textContent`, attributes, `classList`, `style` and
id/tag/class lookup.

Phase 56 adds the persistent event-loop slice on the same boundary. The helper
now stays alive after startup scripts, dispatches parser `DOMContentLoaded` and
`load`, and accepts browser-routed input and clock commands. `document`,
elements and `window` expose `addEventListener`/`removeEventListener`/
`dispatchEvent` with capture/target/bubble ordering, `target`/`currentTarget`,
`once`, `preventDefault` and `stopPropagation`; published guest clicks are
hit-tested from layout and delivered on left-button release, and keydown/keyup
go to the focused node. Native SpiderMonkey promise jobs drain before measured
`setTimeout`/`setInterval` callbacks; `defer` follows classic scripts and
`async` follows deferred scripts, with all external bodies fetched before the
helper launches. Long-running scripts are isolated in the separate helper
process, so the browser frame loop remains responsive. Guest evidence includes
framebuffer-verified click and timer mutations, capture/bubble ordering,
`stopPropagation`, a throwing listener that does not stop later listeners,
and deferred/async DOM mutations.

Phase 57 adds the selector and live-node slice. `querySelector`/
`querySelectorAll`, `matches`, `closest`, `getElementById`,
`getElementsByClassName`/`TagName`, parent/child/sibling/`contains`, `dataset`,
offset and `getBoundingClientRect` queries, a dynamic `style` proxy, `classList`,
attribute/text setters, viewport/scroll properties and an initial-only
`IntersectionObserver` run in the generated driver. Geometry is answered
synchronously from the host layout between protocol batches. Selectors cover
type/id/class, the six attribute operators, descendant and `>` combinators,
comma groups and the common structural pseudos; there are no sibling
combinators (`+`, `~`) or `:has()`. The `/selectors.html` fixture (18 checks)
proves hits, misses, scoping, `matches`/`closest`, a post-mutation
`getBoundingClientRect()` that returns the changed width, and framebuffer
green/orange mutations of queried nodes. kerncode.art's external script now reaches
`js ready` with no uncaught error: `navLinks.querySelectorAll` returns live
nodes, its observer targets are real elements, and its typing interval grows the
subtitle through successive `textContent +=` reads and writes (`len=0,1,2,3`),
raising the sampled accent pixels from 0 to 168. The gate anchors the subtitle
band to the painted hero, because the site centres it with flex and the layout
probe's y sits above the glyphs. The full 50-character line is not sampled; the
check asks for three successive writes and a pixel increase.

This is **not** a Gecko DOM or a complete JavaScript environment: present-driven
`requestAnimationFrame`, Promise `fetch` with streamed bodies and abort, async
XHR, cookies, Web Storage and static ES modules now work (SpiderMonkey's own
`parseModule`/`registerModule`/`moduleLink`/`moduleEvaluate`, with the browser
fetching the graph and resolving specifiers), WebSocket, canvas 2D, WAVE media
and a software WebGL 1 subset now work (all guest-verified), but there is no
IndexedDB, service worker, Web Audio or video codec, no dynamic `import()` or
import maps, no event default actions, no page focus/input/submit lifecycle,
and no sibling-combinator or `:has()` selectors. CORS is enforced on `fetch` and XHR, mixed content is not blocked,
and there is no same-origin/site-isolation model. The helper is an ordinary Ring 3 process with
the browser's zero capabilities, not yet a capability-limited package. The
custom engine still paints inline SVG shapes (Phase 54).

### Why a full Gecko port is still not startable

The pinned `5836a062` checkout is still sparse: `dom/`, `layout/`, `gfx/` and
`browser/` contain only `moz.build` files, and the existing objdir was
configured with `MOZ_BUILD_APP=js`. A real Gecko browser needs those trees plus
widget, Necko, font, media and platform adapters and a `libxul`-scale link; the
18.3 MB SpiderMonkey shell is already larger than the entire free boot payload.
Porting the engine therefore remains a separate, larger programme. The
immediate actionable path is the native browser plus the on-disk SpiderMonkey
helper above, with Gecko requirements tracked in
[FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md).
