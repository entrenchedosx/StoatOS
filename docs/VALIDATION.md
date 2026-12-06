# Executed validation

**Purpose:** the chronological evidence record for runs that actually happened,
with configuration and evidence paths. **What it is not:** a promise that every
configuration or the current tree was covered. A passing entry proves only the
named run; [STATUS.md](STATUS.md) owns the resulting capability claim.

These are actual local runs on the committed source, not proposed tests. QEMU
11.1.0 with OVMF executed the built x86-64 images on Windows 11. Keyboard and mouse
input entered through emulated PS/2 devices over QMP. **The hardware accelerator
(WHPX) was not available, so every run is software emulation (TCG)**; nothing here
validates acceleration or physical hardware. Phase 33's focused hardening gates
and known failures are recorded in
[SECURITY_PHASE33.md](SECURITY_PHASE33.md); they are not duplicated here.

Use [docs/README.md](README.md) for the claim-to-document index. When a feature
document cites “guest-verified”, this file (or the suite named there) is the
evidence trail.

Entries dated before the StoatOS migration describe runs from the project's
prior identity. Some command and component names now follow the current source.
See [IDENTITY_MIGRATION.md](IDENTITY_MIGRATION.md) for the new guest runs.

## Design system, motion and paint budgets (2 December 2026)

QEMU 11.1/OVMF, TCG, Windows 11. This pass promotes the shell-only visual
vocabulary to the OS design system: `kernel/src/ui/theme.rs` owns semantic
colours, the accent theme, type roles, the spacing/radius scale, elevation and
glass surfaces; `kernel/src/ui/motion.rs` owns the overlay, tooltip, dock and
window timings. The launcher, Files, Notes, Settings, Help, Terminal, Processes
and StoatSheet consume those roles, and their private colour, padding, radius
and font-size constants were deleted. Reduced motion is driven by the existing
Settings switch and settles overlays, tooltips, dock magnification/bounce and
window chrome immediately. No new dependency, framework crate or allocator
was introduced.

| Run | Result |
| --- | --- |
| `cargo xtask build` | PASS |
| `cargo xtask test` | All host suites passed, **0 failed**; xtask 46, dispatch guard 7 (`build/design-test2.log`) |
| `cargo xtask ux --tcg --mem 512` | **380 checks, 0 failed** over two boots; launcher open-close-open bounded at 2 opens/2 closes; reduced motion settles live overlays, dock and window chrome (`build/design-ux9.log`, `build/validation/debug-tcg-512m-ux-disk128m-run13/`) |
| shell paint budget | 20th and 40th settled shell-only repaints both **0** allocations for backdrop + chrome (window glass bodies are one-time construction, reported separately); app `paint budget` audit measures **9** app instances over 48 redraws, worst **Terminal 82 allocations/redraw** against the **96** ceiling |
| `cargo xtask apps --tcg --mem 512` | **68 checks, 0 failed** (`build/design-apps-final2.log`) |
| `cargo xtask visual --tcg --resolution 1280x800` | **5 checks, 0 failed** (`build/design-visual-final2.log`) |
| `cargo xtask image` | product initramfs **2836 KiB** of the **2856 KiB** budget (20 KiB headroom); boot payload **5919 KiB** (`build/design-image-final.log`) |
| `python scripts/check_branding.py` | **0 findings** across 6,877 files (`build/design-branding-final.log`) |
| `rustfmt --check` on all changed Rust files | **PASS** (`build/design-rustfmt-final.log`) |

Captures inspected: the boot desktop with Terminal, Files, Notes, Settings and
the reduced-motion settled launcher. They show the shared accent, glass,
radii, type hierarchy and dock language across the shell and bundled apps, and
the settled launcher state with Reduce animations enabled. The host motion
tests bound every token at 60 Hz, including an open-close-open cycle; the
window tests cover settling a live transition. No acceleration or physical
hardware was exercised. That run left 20 KiB of headroom. The later Phase 58
packaging is the current artifact: **2,837 KiB**, **19 KiB headroom**, and a
**5,921 KiB** payload; future work must keep the token/motion modules lean.

## Shell identity, motion and responsiveness pass (2 December 2026)

QEMU 11.1/OVMF, TCG, Windows 11. This pass rebuilds the procedural wallpaper
renderer (shared five-ridge silhouette, raised-cosine interpolation, sun/moon
glow, haze, stars, accent-tinted aurora), centralises shell motion tokens in
`kernel/src/ui/motion.rs`, replaces the dock's per-frame slot vectors with a
fixed array, caches Settings wallpaper thumbnails, and polishes the panel,
launcher and Settings hierarchy. It changes presentation and allocation
behaviour only; window and application behaviour is unchanged.

| Run | Result |
| --- | --- |
| `cargo xtask build` | PASS |
| `cargo xtask test` | All host suites passed, **0 failed**; xtask 46, dispatch guard 7 |
| `cargo xtask ux --tcg --mem 512` | **371 checks, 0 failed** over two boots; launcher search/launch, Settings keyboard flow, multitasking, files, images, PDF, sheets and persistence (`build/visual-ux.log`, `build/validation/debug-tcg-512m-ux-disk128m-run5/`) |
| `cargo xtask apps --tcg --mem 512` | **68 checks, 0 failed**, including install/update/uninstall, launcher discovery and dock-pin persistence (`build/visual-apps.log`, `build/validation/apps/`) |
| `cargo xtask visual --tcg --resolution 1280x800` | **5 checks, 0 failed**; real Files/Terminal composition (`build/validation/debug-tcg-512m-visual-disk128m-1280x800/screenshots/premium-desktop.png`) |
| `cargo xtask image` | product initramfs **2829 KiB** of the **2856 KiB** budget; boot payload **5908 KiB** (`build/final-shell-image.log`) |
| `python scripts/check_branding.py` | **0 findings** across 6,877 files (`build/final-shell-branding.log`) |
| `rustfmt --check` on the changed Rust files | PASS (the repository-wide check still names pre-existing `glass_lab.rs` formatting; it was not mass-formatted) |

Captures inspected: the boot desktop, Settings keyboard page, multitasking,
StoatSheet and the final real composition. They show the layered landscape,
accent panel mark, procedural wallpaper cards and consistent light/dark
toggles. The launcher's new search field was exercised through the UX search
path but is not itself in a reviewed capture; its new no-results empty state is
not covered by a test. No acceleration, physical hardware, sustained frame
rate or per-frame allocation counter was measured. The new dock array removes
one known allocation site; it is not a benchmark claim.

## Security tool suite (2 December 2026)

`cargo xtask secsuite` builds fifteen genuine security tools against the StoatOS
C library, signs each as its own `.sapp`, generates the signed repository index
and runs a two-boot guest scenario. Source pins, licences, adaptations and limits
are in [SECURITY_SUITE.md](SECURITY_SUITE.md).

| Run | Result |
| --- | --- |
| `cargo xtask secsuite --tcg --mem 512` | **114 checks, 0 failed** over two boots. `install help` reported the fifteen-package catalogue and all fifteen installed from the signed index; an altered copy of a package in Downloads was refused because its checksum no longer matched; `ssdeep -V` printed 2.13 and hashed the 8 KiB fixture; `foremost` carved the embedded PNG and its audit said `png:= 1`; `pngcheck` accepted a valid PNG and named the `IDAT` CRC error in a corrupted one; `argon2` derived an Argon2i hash from a piped password; `XORSearch` found the XOR-obfuscated marker; `xxhsum` printed the pinned XXH64 `c955cf3287bca7e4`; `jhead -nofinfo` read `Camera make  : StoatOS`; `rhash --brief --skip-ok -c` printed `Everything OK`; `dump-pe` reported `Sec Name: .text`; `cstool x64 4831c0c3` decoded `xor rax, rax`; `passwdqc` rejected `hunter2` with its classes-for-length reason and accepted `correct horse battery staple`; `stoat-pcap` read the HTTP request, DNS question and TLS SNI from a classic pcap, flagged a bad IPv4 checksum and a truncated record with exit status 2; `brssl verify` validated the leaf against its CA and rejected a leaf signed by a different CA; `stoat-hash` reproduced the pinned SHA-256 `c03905fc…` and SHA-512 `a12ac6bd…`, generated a manifest for a real file, printed `OK` for the intact file, then after replacement printed `FAILED (expected …, got …)` and exited 1; the same rejection still appeared after reboot; `stoat-fuzz --seed-number 42 --strategy crc` produced two byte-identical mutants, `stoat-hash --compare` printed `MATCH`, and `pngcheck` rejected the mutant with `CRC error in chunk IDAT`; `pkg verify` reported 15 verified, 0 refused, 15 installed; after rebooting, all fifteen were still installed, the new tools ran again, and all fifteen uninstalled cleanly |
| `cargo test -p stoat-pkg` | **33 passed, 0 failed** |
| `cargo test -p xtask --bin xtask` | **46 passed, 0 failed** |
| `cargo xtask image` | initramfs **2823 KiB** of the **2856 KiB** budget; the packages are staged only in the validation image, so the product image carries no tool payload |

Evidence: `build/validation/secsuite/serial1.log`, `serial2.log` and
`screenshots/`; the passing run's console output is `build/secsuite-15d.log`.
No screenshots were viewed. The suite caught five earlier porting defects:
Clang mangles `main` on a freestanding C++ target; `foremost` needs `realpath`
to fill the buffer for a directory it is about to create; the allocator's 16 MiB
per-request cap was below `foremost`'s 100 MiB read buffer, so it crashed on an
unchecked allocation; `jhead` needed both `mktemp` and the BSD `sys/param.h`
surface; and Capstone's `cs_open` needs `CAPSTONE_USE_SYS_DYN_MEM` or it reports
a memory-setup failure instead of a decoder. The first cstool run also exposed
that the CLI pads mnemonics with alignment spaces, so the acceptance check now
matches `rax, rax` rather than an assumed single space. The new integrity pass
exposed a harness detail: the Terminal logs only the first stdout line, so the
mismatch line now carries `FAILED (expected …, got …)` itself before the
warning on stderr.

## Package catalogue in the Terminal (30 November 2026)

`stoat-pkg::repository` reads a signed, versioned repository index; the Terminal
resolves packages by name against that index and the `.sapp` files staged in the
image. Checked at three levels.

| Run | Result |
| --- | --- |
| `cargo test -p stoat-pkg` | **33 passed, 0 failed**, including 10 index tests: signature verification, a changed entry, an unsigned index, a foreign key, strict fields and unsafe file names, newest-version selection, dependency order, cycles and search |
| `cargo test -p xtask --bin xtask` | **45 passed, 0 failed** |
| `cargo xtask pkg-index` | A 6-entry index generated and read back through the guest's verifier; a damaged fixture (`tampered.sapp`) was reported and left out |
| `cargo xtask image` | product initramfs **2823 KiB** of the **2856 KiB** budget |
| `cargo xtask smoke --tcg --mem 512` | **99 checks, 0 failed** over two boots, including `install help` and `pkg verify` typed into the guest Terminal (`build/validation/…/smoke.log`) |

The smoke pass also fixed a race in the launcher-PID check: the kernel can write
`process: exec pid=` in the same log batch as `terminal: started PID`, so the
second expectation now searches from the mark taken before the command.

**Not implemented:** in-OS package download. `pkg update` verifies the index the
system already has and says so; it does not fetch a new one, so a package the
index lists but the system lacks is shown as `download` and `install` names the
versions that are present instead.

## 3.1.0 polish pass (30 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11. Version metadata was aligned to 3.1.0 and the
documentation was cleaned up; neither changed runtime behaviour. These runs
confirm the current tree.

| Run | Result |
| --- | --- |
| `cargo xtask test` | All host suites passed, **0 failed**; xtask 45, dispatch guard 7 |
| `cargo xtask smoke --tcg --mem 512` | **97 checks, 0 failed** over two boots, including Notes persistence (`build/polish-smoke.log`) |
| `cargo xtask bootlimit --tcg` | **7/7**; product module **2,795 KiB**, damaged-member image 2,796 KiB, padded limit 2,856 KiB (`build/polish-bootlimit.log`) |
| `cargo xtask image` | initramfs **2,795 KiB**, boot payload **5,939 KiB**, image 66 MiB (`build/polish-image.log`) |
| `python build/check_docs.py` | 86 Markdown files, **0 broken links** |

The legacy smoke image now uses the product program set; its previous full
probe set was 2,985 KiB and exceeded the 2,856 KiB boot budget before QEMU
started. The launcher-PID parser and the `about` completion expectation were
fixed in the same pass, which is why this run reports 97 checks instead of 94.

## Stoat Browser ES modules (28 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, 1024 MiB guest, 128 MiB writable data disk,
1280x800 display. The 18,312,192-byte SpiderMonkey shell remains on the data
disk and the browser verifies its pinned SHA-256 before each spawn. Module
bodies are fetched by the browser over its own HTTP/TLS stack; no host browser,
proxy or fake body is involved, and certificate validation was not relaxed.

| Run | Result |
| --- | --- |
| `cargo xtask browser --tcg --mem 1024` | **PASS, 245 checks, 0 failed, exit 0** over two boots; `build/browser-modules9.log`, run 83, `build/validation/debug-tcg-1024m-browser-disk128m-run83/` |
| `cargo test -p stoat-client-apps --lib --offline` | **144/144** (`build/host-modules-client.log`) |
| `cargo test -p stoat-gfx --lib --offline` | **109/109** (`build/host-modules-gfx.log`) |
| `cargo xtask js --tcg --mem 1024` | **26/26**, `done=true`, `exit0=true` (`build/js-modules.log`) |
| `cargo xtask bootlimit --tcg` | **7/7** (`build/bootlimit-modules.log`) |
| Boot payload | initramfs **2,774 KiB**, boot ELF **3,085 KiB**, payload **5,859 KiB** of the 9,216 KiB budget; the shell stays on disk |

Guest evidence from `/modules.html` (35 checks):

* A 16-file static graph served over the guest's virtio-net path loads through
  `<script type="module">`; the fixture's first classic script runs before the
  modules, the modules finish before `load`, and a later classic script still
  runs.
* Default, named, `as`-renamed and namespace imports print their exact values;
  `export { x as y }`, `export { x as default }` and `export * from` re-exports
  resolve; an imported binding observes the exporting module's later write
  (`live-before=one`, `live-after=two`).
* `./`, `../`, `/modules/...`, a full `https://…/modules/full.js` URL and a
  TLS-fetched `https://…/modules/https.js` all resolve against the importing
  module's URL; the host saw `TLS8443 GET /modules/https.js`.
* A two-module cycle links and evaluates without hanging, printing
  `cycle-values=a-ok,b-ok` and both bodies' order lines.
* An inline module runs in module scope (`module-this-undefined=true`) and
  leaks nothing (`module-leak=undefined`).
* `GET /modules/dep.js count=1` and a single `dep-evaluated=` line prove one
  fetch and one evaluation for a URL imported by several modules.
* A missing dependency produces `module load failed:
  http://10.0.2.2:8081/modules/missing.js: HTTP 404`, and `syntax.js` produces
  `module load failed: …: missing variable name, got '='`; a later module
  script (`module-after-bad=ok`) and a later classic script
  (`classic-after=1`) still run.

Deliberate regression, observed and then reverted exactly:

| Injected regression | Observed failure |
| --- | --- |
| `__moduleResolve` returned the raw specifier instead of the host's resolved URL | All 22 module-specific checks failed: every `browser: js console:` module assertion timed out and both visible-error checks failed; `build/browser-modules-break.log`, **243 checks, 22 failed**, run 81. The line was restored and run 83 is green |

Not supported or not measured: dynamic `import()`, import maps, bare-specifier
resolution (a bare specifier is joined as a relative URL), worker modules,
WebSocket, IndexedDB, service workers, canvas/WebGL and media. CORS and
mixed-content enforcement remain absent. The older sections below record their
own runs and are not re-dated by this one.

## Stoat Browser asynchronous web foundation (28 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, 1024 MiB guest, 128 MiB writable data disk,
1280x800 display. The 18,312,192-byte SpiderMonkey shell remains on the data
disk and the browser verifies its pinned SHA-256 before each spawn. Certificate
validation was not relaxed and no host forwarding or fake response is involved.

| Run | Result |
| --- | --- |
| `cargo xtask browser --tcg --mem 1024` | **PASS, 210 checks, 0 failed, exit 0** over two boots; `build/browser-webapi11.log`, run 74, `build/validation/debug-tcg-1024m-browser-disk128m-run74/` |
| `cargo test -p stoat-client-apps --lib --offline` | **143/143** (`build/host-webapi-client.log`) |
| `cargo test -p stoat-gfx --lib --offline` | **109/109** (`build/host-webapi-gfx.log`) |
| `cargo xtask js --tcg --mem 1024` | **26/26**, `done=true`, `exit0=true` (`build/js-webapi.log`) |
| `cargo xtask bootlimit --tcg` | **7/7** (`build/bootlimit-webapi.log`) |
| Boot payload | initramfs **2,774 KiB**, boot ELF **3,085 KiB**, payload **5,859 KiB** of the 9,216 KiB budget; the shell stays on disk |

Guest evidence from run 74:

* `fetch` returned exact bodies for plain, relative, redirected, chunked and
gzip resources, with `status=200` and the served `Content-Type`; the external
`https://example.com/` fetch completed in **519 ms** for 577 bytes.
* The streaming body arrived as **three chunks with cumulative counts
`10,20,31`** and the concatenated text matched `chunk-one|chunk-two|chunk-three`.
* An aborted request rejected with `AbortError`; a request to the expired
certificate rejected with `TypeError` and the message "the site's certificate
has expired"; the valid HTTPS fetch returned 200 and its exact body.
* Async XHR reached `readyState=4`, `status=200`, reported progress and returned
the exact body.
* localStorage, sessionStorage and cookies all survived an F5 reload that
started a fresh document shell (`storage-persist=ok`, `storage-local=ok`).
* `requestAnimationFrame` ran **four callbacks on presented frames** with
monotonic timestamps (`ts=3244, 3284, 6735, 6778`), moved the painted box
between frames, honoured `cancelAnimationFrame`, and stopped requesting frames
after the final callback; a promise and `queueMicrotask` ran before a
`setTimeout` macrotask, and `setInterval`/`clearInterval` worked.
* `kerncode.art` over HTTPS was refused on its certificate; over HTTP it loaded
2,174 nodes / **733 items / 21 links / height 8,939**, settled at **425 items /
10,137 px**, kept its 58.08 px clamped H1 with **6,789 gradient-stop pixels**
(1,529 / 3,757 / 1,503), grew the subtitle through `[0,1,2,3]`, and still
transitioned on a real nav hover.

Deliberate regressions, observed and then reverted exactly:

| Injected regression | Observed failure |
| --- | --- |
| `__failFetch` resolved instead of rejecting | Guest logged `abort-rejected=resolved`; driver reported `[FAIL] async web assertion - timed out ... abort-rejected=AbortError` (`build/browser-deliberate.log`, `build/failures/1795876586-browserjsconsoleabortrej.log`) |
| localStorage reads forced to miss (`self.storage.get(...).filter(|_| false)`) | `[FAIL] localStorage, sessionStorage and cookies survive the reload` and `[FAIL] the reloaded page reads the persisted JSON value` (`build/failures/1795876612-browserjsconsolestoragep.log`, `build/failures/1795876632-browserjsconsolestoragel.log`) |

Both edits were restored and the final run above is green. The deliberate-break
run itself exited 127 host-side with an out-of-memory allocation after both
targeted failures were recorded, before the remaining checks; that crash is a
host resource limit, not a guest result.

Not supported or not measured: ES modules, WebSocket, IndexedDB, service
workers, canvas/WebGL, media, CORS/mixed-content enforcement, request bodies
beyond a string, and same-origin/site isolation. Web fonts, JPEG/GIF/WebP,
external SVG documents, HTTP/2 and the CSS gaps recorded in Phase 54 remain.

## Stoat Browser element-scoped selectors and live nodes (28 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, final tree for the selector/live-node pass. The
browser is the Ring 3 process; the 18,312,192-byte SpiderMonkey shell remains on
the writable data disk and the browser verifies its pinned SHA-256 before each
spawn.

| Run | Result |
| --- | --- |
| `cargo xtask browser --tcg --mem 1024` | **PASS, 172 checks, 0 failed, exit 0** over two boots; `build/browser-selectors8.log`, run 64, screenshots in `build/validation/debug-tcg-1024m-browser-disk128m-run64/screenshots` |
| Product boot size from the same build | initramfs **2,768 KiB**, boot ELF **3,069 KiB**, payload **5,837 KiB** of the 9,216 KiB budget; the helper is not in the initramfs |
| `cargo test -p stoat-client-apps --lib --offline` | **140/140** (`build/host-selectors2-client.log`) |
| `cargo test -p stoat-gfx --lib --offline` | **109/109** (`build/host-selectors2-gfx.log`) |
| `cargo xtask js --tcg --mem 1024` | **26/26**, `done=true`, `exit0=true` (`build/js-selectors2.log`) |
| `cargo xtask bootlimit --tcg` | **7/7** (`build/bootlimit-selectors2.log`) |

Guest selector evidence from run 64:

* The `/selectors.html` fixture passes 18 checks. Its guest console proves a
  hit (`query-count=1`, `query-id=querybox`), a miss (`query-miss=true`), an
  attribute query (`query-attr=1:querybox`), descendant and child combinators
  (`query-desc=querybox`, `query-child=querybox`), `matches` and `closest`
  (`query-matches=true`, `query-closest=outer`), class/tag lookups
  (`query-classname=1`, `query-tag=4`), `forEach` over the result
  (`query-each=querybox`) and an element-scoped query on `#outer`
  (`query-scoped=querybox`). A `getBoundingClientRect()` issued immediately
  after setting `width:220px` reads back **220**, so a query in the same batch
  as a style change forces a fresh layout instead of describing the previous
  frame. Mutating queried live nodes with `classList` and
  `style` paints the queried box green at `(20,20,180,50)`; a real guest click
  on the queried button runs its listener (`query-click=querybtn`) and repaints
  the same box orange.
* `https://kerncode.art/` is refused cleanly with `the site's certificate is not
  valid for this address` (its GitHub Pages certificate does not cover the
  name); no bypass exists. `http://kerncode.art/` loads 2,174 nodes, 733 initial
  items, 21 links at height 8,939 and settles at 425 items / 10,137 px.
* The site's external `script.js` reaches `browser: js ready` with no uncaught
  error. `navLinks.querySelectorAll` therefore returns live nodes, its
  `IntersectionObserver` targets are real elements, and its typing interval
  reads back each write: the guest logs `js text` lengths `[0,1,2,3]` with 20
  `dom_changed=true` batches. The subtitle sample changes from **0** accent
  pixels before the effect to **177** after it. The H1 keeps its `clamp()`
  size (58.08 px, box `(32,207,800,64)`, gradient stop counts
  `[1584, 3819, 1402]`, 6,805 total), and a real nav hover still logs a
  transition (`link=(843, 179)`).
* The typing effect completed three characters, not the full 47, in the 150 s
  window: TCG repaints this animated 10,000-pixel page only every tens of
  seconds. The check therefore asserts three successive live writes plus the
  framebuffer change, not the emulator's frame rate.
* External addresses are typed by the harness at a human cadence (100 ms
  between keys). In run 62 a 20-key injection at 30 ms intervals landed while
  the 18 MB helper was being read and hashed, the PS/2 path lost its last three
  keys, and the browser navigated to the truncated `https://kerncode.a/`. No
  site-specific browser case was added; the harness simply stopped outrunning
  the emulated keyboard during a busy startup window.

## Stoat Browser persistent event loop and guest input (27 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, final tree for the event-loop pass. The helper is the
genuine 18,312,192-byte SpiderMonkey shell on the writable data disk (SHA-256
verified by the browser), not an initramfs member.

| Run | Result |
| --- | --- |
| `cargo xtask browser --tcg --mem 1024` | **PASS, 152 checks, 0 failed, exit 0**; `build/browser-events9.log`, run 56, screenshots in `build/validation/debug-tcg-1024m-browser-disk128m-run56/screenshots` |
| Product boot size from the same build | initramfs **2,762 KiB**, boot ELF **3,069 KiB**, payload **5,831 KiB** of the 9,216 KiB budget; helper remains on disk |
| `cargo xtask js --tcg --mem 1024` | **26/26**, `done=true`, `exit0=true` (`build/js-events.log`) |
| `cargo test -p stoat-client-apps --lib --offline` | **140/140** (`build/host-events-client.log`), including protocol `READY`/`WAKE` and event/defer driver assertions |
| `cargo test -p stoat-gfx --lib --offline` | **109/109** (`build/host-events-gfx.log`) |
| `cargo xtask bootlimit --tcg` | **7/7**, including the damaged-member 128 MiB boot (`build/bootlimit-events.log`) |

Guest event-loop evidence from run 56:

* The interactive fixture's real click at the painted `clickbox` produced
  `js console: click-fired target=clickbox`. The sampled centre pixel was
  `(238,238,238)` before the click and `(0,200,83)` after it; the green box
  covers 8,321 pixels in `x=205..384, y=171..220`. Capture, target and bubble
  listeners logged in the order `capture=93700`, `target=93808`,
  `prevented=93914`, `bubble=94007`; `stopPropagation` from the throwing
  target suppressed its ancestor bubble while the later same-target listener
  still painted cyan (6,468 pixels at `x=205..384, y=301..340`).
* The timer was scheduled at guest 49.39 s and logged `timer-fired` at
  51.99 s, about **2.56 s** later. The promise log line precedes the timer log
  line (indices **85,392 < 91,907**). The timer box changed from `(238,238,238)`
  to `(255,152,0)` at its centre and covers 6,763 orange pixels in
  `x=205..384, y=241..280`. The screenshots are
  `b04n-events-before.ppm`, `b04n-events-click.ppm` and
  `b04n-events-timer.ppm`.
* Deferred and async external scripts ran after the inline script
  (`defer_at=85493`, `async_at=85704`) and changed their probes from 90x20 to
  140x24 and 150x30.
* kerncode's external script is fetched (11,643 bytes), reaches the helper's
  persistent event loop, and logs `js error: navLinks.querySelectorAll is not a
  function [listener DOMContentLoaded@0]`; there is no scripted DOM mutation.
  The styled page still settles at 425 items and 10,137 px, and the hero H1
  paints 6,846 gradient-stop pixels at its 58.08 px clamp size. (Phase 57 above
  supersedes this: the script now reaches `js ready` with no uncaught error.)

## Project Coherence: naming, wording and Settings (22 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, local `main`, starting at `10f7063` plus other work already in the tree. The
change set and the findings are in [UX_COHERENCE.md](UX_COHERENCE.md); before and after screens are in
`docs/evidence/ux-before/` and `docs/evidence/ux-after/`. Build memory note: the first attempts to compile the
kernel died with `rustc-LLVM ERROR: out of memory` because another program held 46 GB of the host's virtual memory;
the runs below were made after it was closed.

| Run | Result |
| --- | --- |
| `cargo test` (default members) | **634 passed, 0 failed**, including the new tests for `human::count`, `VfsError::reason`, legacy dock pin names and the Settings tab order, arrow keys and hit areas |
| `cargo xtask shots` (512 MiB) | **17/17**, before and after the change; 12 screens captured each time |
| `cargo xtask ux` (512 MiB, two boots) | **141/141** on the final tree. A first run of the new text found 4 failures, all expectations that named the old wording (D12, D13, E4, E5); they were updated and the run repeated. The new workflow G (Settings by keyboard, System Information details) passes |
| `cargo xtask smoke02` (512 MiB) | **150/150** |
| `cargo xtask interactions` (512 MiB) | **114/114** |
| `cargo xtask apps` (512 MiB) | **57/57** (install, run, update, remove through the Apps window) |
| `cargo xtask stoatforge` (512 MiB) | **exit 0, 47 checks passed, none failed**: edit, build, run, a failing build is reported and does not run a stale executable, uninstall and reinstall of the developer tools |
| `cargo xtask bootlimit` | **6/7**. The padded 2767 KiB image fails in Limine (`High memory allocator: Out of memory`); the product-sized image with a damaged member and both oversize checks pass. Boot ELF 3302 KiB + 2767 KiB = 6069 KiB, above the 6050 KiB that BOOT_MEMORY.md records as the largest payload that booted; the baseline's 3298 KiB ELF gives 6065 KiB, which that document records as failing. **Not run on a pre-change build**, so this is arithmetic, not a comparison |
| `cargo xtask smoke02 --mem 128` | **Does not reach the desktop** ("desktop ready" never logged; Limine prints nothing). Run twice with this change and once with this change's files stashed (HEAD plus the other uncommitted work): **the same failure in all three**, so it is not caused by this change. The payload is 5988 KiB with it, 5990 KiB without |
| `cargo xtask lint` | **Fails before reaching clippy**: `cargo fmt --check` reports differences in `process/*`, `stoatwin.rs`, `tcc.rs`, `glass_lab.rs` and others this change did not author. `cargo clippy --no-deps` on `stoat-util`, `stoat-vfs`, `stoat-ui` and `stoat-client-apps`: 28 errors, all in `stoat_code.rs`, none in files changed here (one lint raised by new code was fixed). Workspace clippy stops earlier in `stoat-gfx` (2 precedence lints). Not run: kernel and userspace clippy |

Second part (package ids, placeholder icons, first-run files), same environment:

| Run | Result |
| --- | --- |
| `cargo test` | all host tests pass |
| `cargo xtask apps` | **57/57** with the plain ids |
| `cargo xtask stoatforge` | **exit 0, 47 passed, none failed** |
| `cargo xtask ux` | **141/141** |
| `cargo xtask diskfull` | **30/30** |
| `cargo xtask perf` | exit 0 (report in `build/validation/perf/perf.txt`) |
| `cargo xtask security-edition` | **33/33** after one fix: the first run failed because typing "installer" in the launcher no longer found the disk installer |
| `cargo xtask install-test` | **50/50** |
| `cargo xtask shots` | **17/17** (Code now has its own icon) |
| `cargo xtask sdk` | **Does not start**: the image build stops with `initramfs 3323 KiB (limit 2768)` because the fixture packages are larger than the product budget. The failure is in the size guard before any guest boots; it was not run against a pre-change build, so whether it predates this work is not established |

Guest-clock figures logged by `ux` (TCG, not hardware): application launch to first window, 7 launches, mean 31 ms,
worst 115 ms (the first Terminal); first output of an interactive program 6-33 ms.

Not re-run: Security edition, StoatWin, the live disk installer, `liquid`, `glasscheck`, `dnd`, `browser`.
The Terminal, Files, Apps, Settings, System Information, Processes and Notes windows were exercised by the runs above;
Security Tools and the disk installer text changed but were only compiled.

## Phase 32 NSS PKCS#11, certificates and controlled TLS (21 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, local `main`. Every result is a Ring 3 guest
execution of the SHA-256-pinned NSS 3.28.6 Firefox 52.9.0esr tree, not a host
build. Evidence is under `build/nssstack/`.

| Run | Result |
| --- | --- |
| `cargo xtask pkcs11 --tcg --mem 512` | **PASS, 24 checks**. Authentic softoken `NSC_*` entry points, slot/token discovery, 161 mechanisms, session, SHA-256, random, RSA public-key verification with tampered/altered rejection, invalid-slot handling and reinitialization |
| `cargo xtask nssinit --tcg --mem 512` | **PASS, 11 checks**. NSS 3.28.6, internal softoken slot/token, SHA-256/SHA-1 through `PK11_HashBuf` against FIPS vectors, clean shutdown |
| `cargo xtask nssdb --tcg --mem 512` | **PASS, 9 checks**. SQLite `cert9.db`/`key4.db` creation, default DB and key slot, reopen and shutdown |
| `cargo xtask certverify --tcg --mem 1024` | **PASS, 34 checks**. Test CA trust, CA→intermediate→leaf, SAN hostname, wrong hostname, expired, not-yet-valid, untrusted CA, tampered signature, missing intermediate, DB reopen. Also proves `fstat`/`dup` path inodes agree with `stat` and that `cert9.db` and `key4.db` differ |
| `STOATOS_QEMU_CPU=max cargo xtask nsstls --tcg --mem 1024` | **PASS, 34 checks**. Kernel reports `strong=1 quality_bits=4352 rdrand_words=64`; NSS negotiates TLS 1.2 `TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256`; HTTP/1.1 response has 417 body bytes/500 total; expired (-8181), not-yet-valid (-8181), wrong-hostname (-12276), untrusted (-8179) and interrupted (-5961) handshakes are rejected on two attempts each; an abrupt post-handshake close is rejected as truncation; shutdown succeeds |
| `cargo xtask nsstls --tcg --mem 1024` (default CPU) | **EXPECTED FAIL-CLOSED, 1 check**. `ready=1 strong=0 quality_bits=256 rdrand_words=0`; no handshake is attempted |
| `cargo xtask firefox-runtime --tcg --mem 1024` | **PASS, 144/144**. The inode/path fix removes the former seven `fstat` failures |
| `cargo xtask ctest --tcg --mem 1024` | **PASS, 67/67** over two boots, including `fdtest`, SQLite, persistence and NSPR |
| `cargo xtask lint` | **PASS**, host/kernel/userspace gates clean |

The NSS TLS test uses the host rustls fixtures in `tests/fixtures/tls`; both
test CAs are installed only in the disposable validation image. No public HTTPS
endpoint, production trust store, TLS 1.3, Gecko or Necko claim follows from
this run.

## Phase 29 shared text engine (20 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, local `main` plus the Phase 29 worktree. The
engine is Ring 3 only; no kernel text or font parser was added. Evidence lives
under `build/text-suite/`, `build/notes-text/`, `build/text-package/` and
`build/app-sizes.log`.

| Run | Result |
| --- | --- |
| `cargo xtask text-suite --tcg --mem 512` | **PASS, 25/25**. `tt: SUMMARY checks=25 fail=0`: two faces (JetBrains Mono, Noto Naskh), FreeType 2.7.1/HarfBuzz 1.4.1/ICU 58.2, strict UTF-8, RTL base and L2 visual order, mixed paragraph 4 runs levels 0–2, Arabic digits retain LTR level, caret round-trip, visual mapping, per-cluster fallback, missing-face flagging, combining-mark cluster, ligature cluster, cache hits/eviction, 51/51 malformed inputs, null-argument refusal and four create/shape/destroy cycles |
| `cargo xtask notes-text --tcg --mem 1024` | **PASS, 14/14**. First row 67 glyphs/67 clusters/1 run/0 missing; Arabic paragraph `base=1 max_level=2 runs=5 glyphs=59 clusters=57 missing=0`; 75 rows with text ink; 1,493 light editor pixels in the client area; fixture initramfs 3,757 KiB; ELF 1,466,328 bytes |
| `cargo xtask text-package` | **PASS**. `build/text-package/stoat.notes.text-1.0.0.sapp`, 1,941 KiB, 4 files (1,466,328-byte executable, fonts under `share/`). Built and structurally validated; **not installed or launched in a guest** |
| `cargo xtask app-sizes --release` | **PASS after measurement**. Fat-LTO stripped sizes: `stoat-terminal` 385 KiB (guard 400 KiB after recording the measurement), `stoat-files` 289, `stoat-notes` 285, `stoat-settings` 248, `stoat-browser` 1,941. The guard still enforces the per-app isolation intent; the Terminal was 5 KiB over its old 380 KiB ceiling, not linking another app |

The first Notes run failed one check because the startup Terminal attached after
the title-bar click and took focus back; the gate now retries the raise and
passed. The earlier two engine expectation failures (`bidi-first-cluster`,
`ligature-cluster`) were fixed in the test source before this run. No bidi or
shaping library is home-made: ICU supplies levels/order and HarfBuzz supplies
glyphs. This is not a claim of full Unicode compliance: UAX #14 line breaking,
full ICU collation/locale data and a per-user font service remain absent.

## 3.1 Phase 5 SMP startup and IPI gate (15 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, local `main`. This is guest evidence, not a
physical-hardware claim. The full hardware matrix passed **12/12 variants**; the
multi-vCPU runs now require actual AP startup instead of accepting a firmware CPU
count.

| Variant | Result | SMP evidence |
| --- | --- | --- |
| `q35-smp4` | **PASS, 21 checks** | 4 MADT CPUs, 3 secondary processors online, 3 targeted ping IPIs acknowledged, 3 TLB-shootdown IPIs acknowledged (`build/validation/hardware/q35-smp4/`) |
| `q35-smp1` | **PASS, 20 checks** | single-CPU fallback: zero secondaries released; scheduler and desktop unchanged |
| `pc-smp2` | **PASS, 20 checks** | legacy PCI plus 1 secondary online and acknowledging both IPI types |
| `q35-ioapic-intx-smp2` | **PASS, 23 checks** | both CPUs online; the verified virtio-blk IOAPIC INTx route remains BSP-owned |
| `q35-gpt-target` | **PASS, 23 checks** | 1 secondary online with the read-only GPT/ESP fixture |
| `q35-ahci-read` / `q35-nvme-read` | **PASS, 28 checks each** | read-only storage unchanged |
| `q35-xhci` / `q35-usb-hid` / `q35-usb-hid-fs` | **PASS, 26/37/37 checks** | Phase 4 USB input and disconnect/reconnect preserved |
| `q35-ioapic-intx` / `pc-intx-fallback` | **PASS, 22/21 checks** | IOAPIC and PIC fallback paths preserved |

Representative guest log:

```text
INFO  smp: BSP apic_id=0; 4 processor(s) detected, 1 online
INFO  smp: AP cpu=1 apic_id=1 online at 0 ms
INFO  smp: AP cpu=2 apic_id=2 online at 0 ms
INFO  smp: AP cpu=3 apic_id=3 online at 0 ms
INFO  smp: 3 secondary processor(s) online
INFO  smp: cpu=1 IPI acknowledged (pings=1)
INFO  smp: TLB shootdown test: 3 secondary CPU(s) acknowledged
INFO  smp: AP startup gate: 3 secondary CPU(s) online, 3 IPI acknowledgement(s)
```

The gate proves real AP kernel execution, per-CPU TSS/IST setup, BSP page-table
handover and targeted IPI delivery. It does **not** prove multicore user-thread
scheduling: the scheduler still has one current task and one run queue and
never enters Ring 3 on an AP. Cross-CPU TLB shootdown is delivered and
acknowledged but is not yet called from every user mapping change because no AP
maps a user address space.

Regression snapshot for the same tree:

| Run | Result |
| --- | --- |
| `cargo xtask lint` | **PASS**, all host/kernel/userspace gates |
| `cargo test --workspace --exclude stoat-kernel` | **PASS, 560 tests** |
| `cargo xtask smoke --tcg --mem 512` | **PASS, 94/94**; two boots, preemption, x87/XMM isolation |
| `cargo xtask smoke --release --tcg --mem 128` | **PASS, 94/94**; the release image still fits the 128 MiB budget after per-CPU stack sizing |
| `cargo xtask smoke02 --tcg --mem 512` | **PASS, 150/150**; graphical isolates, resource exhaustion and persistence reboot |
| `cargo xtask hardware --tcg --mem 512` | **PASS, 12/12 variants**; q35-smp4 21 checks, q35-smp1 20 |
| `nosmp` single-CPU diagnostic boot | **PASS** | same 4-vCPU q35 image with `cmdline: nosmp`: 3 APs parked in `cli; hlt`, `kernel: boot complete` reached; hardware checks intentionally expect APs and therefore report the parked mode as a mismatch |

The final full-matrix invocation recorded one failure in `pc-intx-fallback`:
the PIIX fallback marker was absent from that boot. The complete first-run log
and `result.txt` were retained, and the same variant passed immediately on a
focused rerun (`build/validation/hardware/pc-intx-fallback/`). This is recorded
as an intermittent timing flake, not hidden by a passing full-matrix summary.

`cargo xtask ctest`, `apps`, `ux`, `interactions`, `disk-fault`, `gui-fault`,
`bootlimit` and the release 128 MiB matrix were not rerun after this scheduler
unchanged AP milestone. The known debug 128 MiB legacy-desktop boot failure
remains a documented blocker; it was not fixed here.

## 3.1 firmware, PCI and read-only installer gate (15 November 2026)

This run exercised the real built StoatOS image on QEMU 11.1/OVMF with TCG on
Windows 11. It is **guest evidence**, not physical-hardware validation.

| Check | Result | Evidence |
| --- | --- | --- |
| `cargo test -p stoat-util acpi::` | PASS, 9 tests | RSDP v1/v2 checksums, SDT lengths/checksums, MADT entry bounds, MCFG ranges, HPET fields |
| `cargo test -p stoat-util disk::` | PASS, 3 tests | valid GPT/ESP, malformed header/entry/count rejection, MBR bounds |
| `cargo xtask hardware --tcg --mem 512` | PASS, 4/4 variants | `build/validation/hardware/summary.txt` |
| `q35-smp1` | PASS, 13 checks | ACPI/Pci discovery, ECAM, 1 MADT CPU, sysfs, installer plan, no fault |
| `q35-smp4` | PASS, 13 checks | 4 enabled CPUs reported by MADT; only one is online by design |
| `pc-smp2` | PASS, 13 checks | legacy CF8/CFC fallback; 2 MADT CPUs |
| `q35-gpt-target` | PASS, 15 checks | valid GPT with one ESP; read-only plan; destructive install disabled |

Actual guest log excerpts:

```text
INFO  acpi: ACPI rev 2 XSDT: 6 table(s), 4 enabled CPU(s), 1 IOAPIC(s), 1 ECAM range(s), HPET true
INFO  pci: ECAM segment 0 buses 0-255 at 0xe0000000; probing bus 0 and bridge secondary buses
INFO  pci: 0000:00:02.0 vendor=1af4 device=1001 class=0100 name=storage ...
INFO  pci: discovered 8 device(s) on 1 bus(es); ECAM segment 0 0-255 at 0xe0000000
INFO  ioapic: 1 IOAPIC(s) identified; redirection remains disabled
INFO  installer: partition_table=gpt partitions=1 esp_partitions=1 destructive=disabled read_only=true
INFO  sysfs: /sys/acpi: ... bytes readable
INFO  sysfs: /sys/pci: ... bytes readable
INFO  sysfs: /sys/install: ... bytes readable
```

Regression snapshot for the same tree:

| Run | Result |
| --- | --- |
| `cargo test` | **558 passed, 0 failed** (host and workspace tests) |
| `cargo xtask smoke --mem 512` | **94/94**, including the second boot and ACPI power-off |
| `cargo xtask smoke --release --mem 128` | **94/94**, release image with the legacy desktop |
| `cargo xtask smoke02 --mem 512` | **150/150**, including isolated apps, resource exhaustion and persistence |
| `cargo xtask ctest --mem 512` | **63/63**, two boots |
| `cargo xtask apps --mem 512` | **52/52**, install/update/recovery and persistence |
| `cargo xtask ux --mem 512` | **118/119**; the one failure was the documented intermittent `userspace: verified` boot self-test (worker preemption samples 17/8) on the persistence reboot, not a hardware path |
| `cargo xtask lint` | PASS |
| `cargo xtask build` / `--release` | PASS |

The `pc-smp2` run logged `no ACPI MCFG ECAM range; using legacy CF8/CFC for bus 0`
and still enumerated eight devices. The `q35-gpt-target` data image is a
disposable fixture generated by `xtask/src/hardware.rs`; it is not a physical
disk and the kernel only reads it. No WHPX, SMP execution, IOAPIC routing,
physical hardware, AHCI/NVMe, USB or installation write was tested.

## ABI 1.10/1.11: exec, descriptor passing, SIGPIPE and event-driven I/O (10 November 2026)

QEMU 11.1.0 with OVMF, TCG, Windows 11, `main`. The suite gained four guest
programs and two kernel subsystems; every check below ran inside the guest.

| Check | Result | What it established |
| --- | --- | --- |
| `execve` (`exectest` + `execchild`) | PASS | a forked child replaces its image with a different program; `argv[0]=[execchild]`, `argv[1]=[second]`, `env=[42]`; descriptor 3 (the pipe payload) survives and reads `hello`; descriptor 5 marked `FD_CLOEXEC` is gone (`cloexec=closed`); the child exits 7 and the parent reaps 7; a missing path returns `ENOENT` and a non-ELF returns `ENOEXEC` while the caller keeps running; the parent's own standard output is still valid afterwards |
| `fdpass` | PASS | SCM_RIGHTS file, socket and cross-process passing; the received file shares the sender's offset (`lseek` 17); a received socket writes through to the kept end; an invalid descriptor is `EBADF`; `SCM_CREDENTIALS` is `EOPNOTSUPP`; the `/sys/files` open-description count is unchanged after eight send-close-without-read cycles |
| `iowait` | PASS | eventfd accumulate/read-and-reset (7), semaphore mode (1 per read), overflow refused with `EAGAIN`, `poll` readiness; level-triggered epoll for pipe, socket and counter (two ready at once), edge-triggered reporting each change once, closed descriptor forgotten; `EEXIST`, `EBADF`, `EINVAL`; a 40 ms `epoll_wait` and a 40 ms `poll` both return zero after about 40 ms; a wait woken by a forked child's write |
| `fdtest` | PASS | with `SIGPIPE` ignored a broken-pipe write returns `EPIPE`; a child with the default disposition ends with status 141 |
| `sigtest`, `sigtest-unhandled` | PASS | unchanged behaviour with `SIGPIPE` generation and `EINTR` added |
| ABI consistency | PASS | runner expects ABI 1.11 and feature mask `0x1fffff`; the C header test covers calls 0-109 |

Defects this work found and fixed (each was reproduced before the fix):

| Defect | Cause | Fix |
| --- | --- | --- |
| `signal()` could fail with `EFAULT` (reproduced in `iowait` as `SIG_ERR`, errno 14) | the C wrapper used the four-argument trap, but `SIGACTION` reads `r8` as the optional previous-action pointer, and `r8` was whatever the compiler left there | `userland/libc/src/signal.c` uses the six-argument trap with an explicit zero |
| `poll(timeout)` returned `ETIMEDOUT` and could block forever | a timeout was treated as a socket error, and a `NetWait` task was never woken by its deadline | `poll` reports zero ready descriptors on timeout; `Scheduler::switch` wakes `NetWait` tasks whose deadline passed |
| sending on a socket whose peer had closed returned `ENOTCONN` | the endpoint forgot that a peer had existed | a `disconnected` flag makes it `EPIPE` (and `SIGPIPE`) |
| `write()`/`read()` on a socket descriptor returned `EBADF` | only `send`/`recv` were wired to sockets | `posix::read`/`write` route sockets to the socket layer |
| descriptor passing could leak references when a socket closed with unread descriptors | endpoint teardown dropped its queue without releasing the descriptions | `local::close` returns the queued descriptions and the scheduler releases them |

The three new guest programs initially failed on their own bugs (a blocking read
on a blocking eventfd, reading a write-only descriptor, `_exit` without a stdio
flush); those are test defects, not kernel defects, and are listed in the commit
history only because the failures were part of the run.

### Runs and measurements

| Run | Result | Evidence |
| --- | --- | --- |
| `cargo xtask ctest --mem 512` | **PASS**, 61 checks, 0 failures, two boots | `build/ctest-512.log` |
| `cargo xtask ctest --mem 128` | **PASS**, 61 checks, 0 failures, two boots | `build/ctest-128.log` |
| `cargo xtask ctest --release --mem 512` | **PASS**, 61 checks, 0 failures | `build/ctest-release-512.log` |
| `cargo xtask smoke02 --mem 128` | **150/150** | `build/smoke02-128.log` |
| `cargo xtask interactions --mem 128` | **113/113** | `build/interactions-128.log` |
| `cargo xtask smoke --mem 512` (legacy desktop) | **94/94** | `build/smoke-legacy.log` |
| `cargo xtask test` | PASS, 395 host tests | run in this session |
| `cargo clippy -p stoat-kernel --target x86_64-unknown-none -- -D warnings` | PASS | run in this session |
| `cargo fmt --all -- --check` | PASS | run in this session |

`bench` measures the new primitives inside the guest. Every number is one sample
of a loop under TCG (no WHPX), so treat them as orders of magnitude, not
benchmarks; the clock is the PIT, which TCG under-delivers, and every value
therefore includes scheduler tick latency rather than the primitive alone.

| Operation | 128 MiB | 512 MiB |
| --- | --- | --- |
| `spawn` + run + wait of a minimal program | 15.40 ms | 15.18 ms |
| `fork` + `exit` + `wait` | 20.23 ms | 18.72 ms |
| `fork` + `execve` + `wait` | 28.41 ms | 24.42 ms |
| `sendmsg`+`recvmsg` with `SCM_RIGHTS` | 1.35 us | 1.25 us |
| `eventfd` write + read | 0.35 us | 0.34 us |
| `epoll_wait` wake + collect | 0.58 us | 0.59 us |

Not rerun for this change: `ux`, `gui-fault`, `disk-fault`, `nettest`, `visual` and
the injected-fault smoke variants. They exercised subsystems (window management,
fault injection, the network stack, screenshots) that this change does not touch,
but they were last run on the 1.1 tree, so they are not evidence about 1.11.

The process-creation numbers are dominated by waiting for the scheduler, not by
the work: a `fork` plus a `wait` needs two task switches, and under TCG a switch
waits for a PIT tick that arrives late. Waking a `wait`er now also sets the
scheduler's next-task hint, which took `spawn` + wait from 61.1 ms to 15.4 ms and
`fork` + `exit` + `wait` from 31.1 ms to 20.2 ms at 128 MiB between two otherwise
identical runs (single samples, same emulator, minutes apart, so read this as
"the hint removes two round-robin waits", not as a precise factor).

## StoatOS 1.1 page cache, mappings, fork and Unix sockets (10 November 2026)

QEMU 11.1.0 with OVMF, software emulation (TCG, no WHPX), Windows 11. The tree
is `main` based on `6ed2976`; the 1.1 changes are committed separately after this
validation. Logs are git-ignored under `build/vm16/`.

| Suite | Result | Evidence |
| --- | --- | --- |
| `cargo xtask ctest --mem 128` | **PASS**, 58 checks, 0 failures, two boots | `build/vm16/ctest-final-128b.log` |
| `cargo xtask ctest --mem 512` | **PASS**, 58 checks, 0 failures, two boots | `build/vm16/ctest-final-512b.log` |
| `cachetest` | PASS | shared writes across processes, descriptor `read`/`write` coherence, `msync`/`fsync`, private isolation, descriptor-close lifetime, beyond-EOF zero fill, `EBUSY` truncate/unlink, read-only shared protection |
| `forktest` | PASS | parent/child distinct returns, COW global/heap isolation, shared descriptor offset, child exit status 7 reaped |
| `unixsockettest` | PASS | `socketpair` both directions, `poll`, named bind/connect/accept, shutdown EOF |
| ABI consistency | PASS | runner expects ABI 1.9 and feature mask `0x3ffff`; the C header test covers calls 0-102 |
| Host unit tests | PASS, 395 tests | `cargo xtask test` (`build/vm16/gate-test.log`) |
| Kernel target check | PASS | `cargo check -p stoat-kernel --target x86_64-unknown-none` (`build/vm16/gate-kernel.log`) |
| Clippy (`-D warnings`) | PASS | host portable crates, kernel target and userspace target (`build/vm16/gate-clippy-*.log`) |
| C/C++ build | PASS | `cargo xtask cbuild`, all test ELFs including the three new programs |
| Formatting | PASS | `cargo fmt --all -- --check` (`build/vm16/gate-fmt.log`) |
| `smoke02` 128 / 512 MiB | **150/150** each | `build/vm16/final-smoke02-128.log`, `final-smoke02-512.log` |
| `smoke` (legacy desktop) | **94/94** | `build/vm16/final-smoke-legacy.log` |
| `interactions` | **113/113** | `build/vm16/final-interactions.log` |
| `ux` | **135/135** | `build/vm16/final-ux.log` |
| `gui-fault` / `disk-fault` | **47/47** / **151/151** | `build/vm16/final-gui-fault.log`, `final-disk-fault.log` |
| `nettest --mem 128` | **7/7** | `build/vm16/final-nettest-128.log` |
| `visual` | **5/5** | `build/vm16/final-visual.log` |
| `smoke --fault pagefault / stack-overflow / oom` | **8/8** each | `build/vm16/final-fault-*.log` |
| `ctest --release --mem 512` | **58 checks**, 0 failures | `build/vm16/final-ctest-release-512.log` |

Both memory configurations booted the same data disk, ran the complete C harness,
and passed the post-restart persistence and `abi-info` checks. The 512 MiB log
contains `StoatOS C test run: PASS`, `checks=58 failures=0`, `memory=512 MiB`;
the 128 MiB log contains the same result. The release build produced the same
58-check result. Validation artifacts occupied 5.68 GiB; `build/` was 8.8 GiB,
`target/` 3.5 GiB and the drive had 27 GiB free after the matrix.

The desktop, UX/interaction, GUI-fault, disk-fault, network, visual and fault
matrices were rerun on this tree. The earlier intermittent
window-close-during-drag report did not reproduce in this run (the 113-check
interaction suite passed), but one clean run is not proof that the underlying
timing issue is fixed. WHPX/KVM and physical hardware were still unavailable, so
all runs are TCG.

## StoatOS 1.0 final verification (10 November 2026)

QEMU 11.1.0 with OVMF, software emulation (TCG, no WHPX), Windows 11. Logs:
`build/vm16/matrix4/` and `build/vm16/interactions-rerun/` (git-ignored). The
tested tree is the 1.0 tree committed from `a1ed92b`; see `git log`.

| Suite | Result |
| --- | --- |
| `ctest` 512 MiB / 128 MiB / 512 MiB release | **55/55** each, 0 failures (new `vmtest`, `sigtest`, `sigtest-unhandled`, `shmtest`) |
| `smoke --tcg` (legacy desktop) | **94/94** |
| `smoke02` 512 MiB / 128 MiB | **150/150** each |
| `ux` 512 MiB / 128 MiB | **135/135** each |
| `interactions` | first run **74 checks, 2 failed** at closing a window during a drag, followed by a command timeout; an immediate rerun on the unchanged tree passed **113/113**. The cause of the first-run timeout was not isolated, so it is recorded as intermittent |
| `gui-fault` / `disk-fault` | **47/47** / **151/151** |
| `nettest --mem 128` | **7/7** |
| `visual` | **5/5** |
| `smoke --fault pagefault` / `stack-overflow` / `oom` | **8/8** each; each ends on the fatal-error screen |
| `cargo fmt --all -- --check` | clean |
| clippy, `-D warnings` | host default-members, userspace target, and kernel debug/release/legacy-desktop all clean |
| `cargo xtask test` (host unit tests) | **395 passed, 0 failed** |

Representative guest measurements from this run: minimal C process 39 frames
(156 KiB), spawn+run+wait 4.74 ms, `getpid` 1.37 µs/call, pipe round trip
20.17 MB/s, RAM-file read/write 222.11/110.09 MB/s at 64 KiB calls, pthread
create+join 5661 µs, and malloc+free 699.69 ns/pair. `vmtest` passes its 256 MiB
lazy-reservation and file-mapping checks; `lowmem` drove free frames to 512 with
one OOM kill and recovered to 116221 frames. These are single TCG runs, not a
controlled before/after benchmark.

## 0.9 native runtime for a browser port (9 November 2026)

QEMU 11.1 with OVMF, software emulation (TCG, no WHPX), debug build unless noted. Logs: `build/port-matrix/` (git-ignored).
Tree: commit `2d100e6` plus the uncommitted 0.9 work (libc++ build, C++ runtime, ABI 1.4 `mmap`/`munmap`/`mprotect`).
**No browser ran; this section records only the runtime foundations** ([BROWSER_PORT.md](BROWSER_PORT.md)).

| Suite | Result |
| --- | --- |
| `ctest` 512 MiB / 128 MiB / 512 MiB release | 51 checks, 0 failures each (new: `mmaptest`, `cxxrt`, `cxxrt-static-destructor-at-exit`, extended crash cases `guard`, `readonly`, `nx`, `unmapped`) |
| `smoke --tcg` (legacy desktop) | 94 checks, 0 failed |
| `ux` 512 MiB / 128 MiB | 135 checks, 0 failed each |
| `smoke02` 512 MiB / 128 MiB | 150 checks, 0 failed each |
| `interactions`, `gui-fault`, `disk-fault` | 113, 47, 151 checks, 0 failed |
| `smoke --fault pagefault / stack-overflow / oom` | 8 checks each, 0 failed |
| `visual` | 5 checks, 0 failed |
| `nettest --mem 128` | **first run failed 2 of 7**: the guest's DNS lookup of `example.com` timed out (errno 110) while ICMP and HTTP passed; the host resolved the name normally a minute later. A rerun of the same tree passed 7 of 7 (DNS answered `172.66.147.243`). I attribute the first failure to the host resolver behind QEMU's user network, but I did not prove that cause |
| `cargo xtask test` (host unit tests) | 395 passed, 0 failed |
| `cargo fmt --check`, clippy (all configurations) | clean |

Not established: any behaviour on physical hardware or with acceleration; C++ exceptions and RTTI (not supported); `mmap` beyond
anonymous private memory; anything about TLS, which does not exist.

## StoatGlass (9 November 2026)

QEMU 11.1 with OVMF, software emulation (TCG, no WHPX), debug build unless noted. Logs: `build/glass-matrix-final/`. The
matrix ran on commit `3758f3f` plus the uncommitted glass work; the only change afterwards was to the screenshot-tour
scenario `xtask/src/scenario05.rs` (it never touches the guest) and the screenshots under `docs/images/`.

| Gate | Result |
| --- | --- |
| `cargo xtask ux --tcg --mem 512` / `--mem 128` | **135/135** / **135/135** |
| `cargo xtask smoke02 --tcg --mem 512` / `--mem 128` | **150/150** / **150/150** |
| `cargo xtask smoke --tcg` (legacy desktop) | **94/94** |
| `cargo xtask interactions --tcg` | **113/113** |
| `cargo xtask ctest --tcg --mem 512` / `--mem 128` / `--mem 512 --release` | **48/48** each |
| `cargo xtask gui-fault --tcg` / `disk-fault --tcg` | **47/47** / **151/151** |
| `cargo xtask smoke --tcg --fault pagefault` / `stack-overflow` / `oom` | **8/8** each |
| `cargo xtask visual --tcg` | **5/5** |
| `cargo xtask nettest --tcg --mem 128` | **7/7** |
| `cargo xtask shots --tcg --mem 512` and `--mem 128` (new, screenshot tour, no pixel assertions) | ran, 17 checks each |
| `cargo fmt --all -- --check`; Clippy `-D warnings` (host workspace, kernel in three configurations, userspace) | clean |
| `cargo xtask test` | **393 passed, 0 failed** (381 before: 7 glass-algorithm tests, 2 kernel-material tests, 3 settings tests) |

Failure found on the way: the first full matrix stopped at the legacy `smoke` check "taskbar is dark": with the panel on
Frosted glass the top-right panel pixel over the bright sky was lighter than the test's threshold. The panel is now the Dense
material (it carries small text over any wallpaper), the test is unchanged, and the matrix was restarted from the beginning
on the final tree (the first partial run is not counted).

What the visual evidence is: screenshots in `docs/images/stoatglass-*.png`, which I opened and inspected (blur, tint, corners,
rim, shadows, icons, ghosting, legibility). What I did not verify: any hardware or WHPX behaviour, the Lite tier beyond one
screenshot, input latency with glass on, idle CPU use, and every window size and position (the screenshots are the 1280x800
tour). Known oddity seen in the 128 MiB About page: "78 MiB used of 65 MiB usable", which predates this work (frames used
counted against a smaller usable total); it is not fixed.

## Desktop usability (0.8, 9 November 2026)

QEMU 11.1 with OVMF, software emulation (TCG, no WHPX in this session), debug build unless noted. Keys and pointer
events go in through emulated PS/2 devices over QMP; the checks read what the guest itself printed on its serial
console, and the second boot of each suite reads files off the persistent disk. Logs are in
`build/ux08-matrix-final/`. The tree is commit `5a16ebe` plus the uncommitted 0.8 work (committed afterwards in the
commits named in the final report). The matrix started on the final guest-side tree; two things changed while it
ran, both disclosed below: `userland/programs/badptr.c` (a C test, see "Failures found on the way") and the
`xtask` scenario text (the test harness only, never the guest).

### What was run

| Gate | Result |
| --- | --- |
| `cargo xtask ux --tcg --mem 512` (new; 2 boots, one disk) | **135/135** on the final harness; also 135/135 before the chord-delivery change to the harness |
| `cargo xtask ux --tcg --mem 128` | **135/135** on the final harness (twice); see the failure notes below for the first matrix attempt (118 checks, 3 failed) |
| `cargo xtask smoke02 --tcg --mem 512` / `--mem 128` | **150/150** / **150/150** |
| `cargo xtask smoke --tcg` (legacy kernel-hosted desktop) | **94/94** |
| `cargo xtask interactions --tcg` | **113/113** (first attempt 77 with 3 failures, a real defect, see below) |
| `cargo xtask ctest --tcg --mem 512` / `--mem 128` / `--mem 512 --release` | **48/48** each (the first attempt failed `badptr`, see below) |
| `cargo xtask gui-fault --tcg` / `disk-fault --tcg` | **47/47** / **151/151** |
| `cargo xtask smoke --tcg --fault pagefault` / `stack-overflow` / `oom` | **8/8** each |
| `cargo xtask visual --tcg` | **5/5** |
| `cargo xtask nettest --tcg --mem 128` (networking preserved) | **7/7** |
| `cargo fmt --all -- --check`; Clippy `-D warnings`: host workspace (including `xtask`, all targets), the kernel (default, `legacy-desktop`, `fault-test-gui-attach`), the userspace package | clean |
| `cargo xtask test` (host unit tests) | **381 passed, 0 failed** (370 before; 11 new: command-line expansion, undo grouping, the Notes data-safety behaviours) |
| release kernel and userspace | built as part of `ctest --release` |

The Rust 1.99 Clippy this session ran had **fourteen** findings in the networking commit `5a16ebe` that were present
before any 0.8 change (four unused items and ten lints in `virtio_net.rs`, `net/mod.rs` and `process/sockets.rs`); they were fixed
(no behaviour change) so that the kernel gate passes.

### Failures found on the way (all fixed, listed so the table above is not read as a clean first run)

* **`interactions` 77 checks, 3 failed.** My top-edge snap fired when the pointer entered the *panel* above the work
  area, so the older test that drags a Files window to the top-left maximised it. Real defect in the new feature; the
  trigger is now the physical screen edge. Rerun 113/113.
* **`ctest` `badptr` failed** (three checks) because the test asserted that syscall 89 is unknown, and 89 is now
  `NOTIFY`. The test now uses 90 for "unknown" and checks `NOTIFY` with an empty title, over-long title and message, a
  control byte, bytes that are not UTF-8, kernel pointers in either argument, and one valid notice. The first corrected
  edition did not compile (shell escaping mangled two string literals), which the first `ctest-512` entry in
  `summary.txt` records; `ctest` was re-run at 512 MiB, 128 MiB and release afterwards.
* **`ux --mem 512` and `--mem 128` failed once each in the first full matrix**: a wrong expectation of mine for the
  trailing space of a logged command (D14), and at 128 MiB a Super+D chord that the guest saw as Super tapped,
  then `d` typed into the launcher. The guest's own log shows the order; the cause is believed to be the harness
  mixing QEMU's `send-key` (whose key release waits on a timer) with `input-send-event` (immediate) while Super is
  held. That cause is **UNVERIFIED** (I did not reproduce the reordering in isolation). The harness now sends every key of a
  held-modifier chord through `input-send-event`. Since then the 128 MiB suite has passed four times in a row and the 512 MiB suite twice.

### Workflow evidence (`cargo xtask ux`)

Each line is a check in the run; the guest log line it reads is in `scenario04.rs`.

| Workflow | What the guest did and reported |
| --- | --- |
| **D Terminal** | ran `c-hello` by name, as `hello`, and as `/bin/c-hello.elf`; `c-args one 'two words'` saw argc=3; `export`, `printenv`, `$UX` and `$?` (status 7; `~` is covered by host tests only); `c-hello > file` then `c-cat file`; `c-gen 9000 \| c-count`; **interactive `c-greet`**: the Terminal showed the prompt, the typed `Ada` was sent as 4 bytes to the program's standard input, the program answered `Hello, Ada! Welcome to StoatOS.`, Ctrl+D ended its input with status 0, and a second run was ended by Ctrl+C with status 137; a `.c` file was explained instead of run; an unknown command named `/bin`; a program that ended while the Terminal was in the background raised a notification and ones that ended in front did not; Tab completed `c-hel` to `c-hello` |
| **A Notes** | typed two lines, undo removed the last *word* (22 to 17 bytes), redo restored it; copy and paste, Save As through Ctrl+Shift+S, the saved bytes matched a host-computed hash; with unsaved text, Alt+F4 and Open each warned and kept the text, Escape cancelled the close, Discard closed; the saved file reopened with the same hash; a right-click menu opened and Escape dismissed it; double click selected a 5-byte word, triple click an 11-byte line, Shift+click a 16-byte two-line span |
| **B Files** | Ctrl+N made a folder, Ctrl+Shift+N a text file, F2 renamed it, copy and paste into the same folder made `ux-b copy.txt`, Ctrl+D made `ux-b copy 2.txt`, the first Delete only asked and the second deleted; renaming onto an existing name and a name with `/` were refused with messages; Ctrl+D duplicated a folder; pasting a folder into itself was refused; Enter opened a folder, Backspace and Alt+Home went up and home; after a power cycle the second boot listed the same names and opened the same Notes document byte for byte, and `c-cat` read back the file a C program had written |
| **C Multitasking** | Alt+Tab went to the previously used window, Alt held with two Tab presses to the third, Alt+Shift+Tab moved focus; Super+Left snapped to the exact left half, Super+Right restored, again snapped to the exact right half, Super+Up maximised, Super+Down restored; Super+D hid all windows and again restored them; tapping Super opened the launcher and Escape closed it; dragging a title bar to the left edge snapped, dragging the snapped window away restored its size, dragging to the top edge maximised; the top edge resized the window by the dragged amount; double-clicking the title bar maximised and restored; Alt+F4 closed the focused window and focus moved to a remaining one |
| **E Failure recovery** | unknown command, `.c` file, close and open with unsaved text, a name clash and an invalid name in Files each produced a named message in the guest log and the desktop stayed responsive (`input still reaches the Terminal afterwards`) |
| **F Input stress** | a command typed while Alt+Tab switched windows twice arrived complete (`echo stress-0123456789-abcdefghijklmnopqrstuvwxyz`), a desktop menu opened and a click elsewhere dismissed it, and typing still worked |

### Performance (TCG, guest clock; relative figures only)

Read back from the log by `ux`; none of these is a hardware number and none is a frame-rate claim.

| Measure | Value (512 MiB final-tree run) |
| --- | --- |
| Application launch to first window (5 launches: 2 Terminal, 2 Notes, 1 Files) | mean 83 ms, worst 260 ms (the first Terminal; the others 11-55 ms) |
| Terminal: first output of a started program / reply after a typed line | first output of 13 started programs: mean 42 ms, max 92 ms; one typed-line round trip: 26 ms |
| Compositor, one 800x600 client, 120 paced full-window frames, copy / shared-sync / zero-copy | compose per paint 607 / 924 / 908 us; client time per frame 1.8 / 1.3 / 0.7 ms; longest interrupts-off section 595 / 944 / 379 us (none over 1 ms) |

The Terminal now polls a running program every 25 ms (it blinks the caret every 530 ms otherwise), so the reply time
above is dominated by that interval. Not measured: input-to-photon latency, drag and resize smoothness, file-manager
navigation latency, clipboard latency, idle CPU and idle memory (**UNVERIFIED**; no instrument for them exists in
this tree and none was added). The Terminal's idle behaviour is unchanged by construction (same 530 ms tick, no job
means no polling).

### Not verified

* Everything above is TCG on one Windows host; no WHPX, no real hardware, no second emulator.
* Notification on a storage reset is added but no test asserts the card.
* Minimised windows inside Alt+Tab, a cut pasted into its own folder ("Already in this folder") and a Terminal job
  closed by closing its window are implemented and not driven by any test.

## C threads verification (pthread layer, 9 November 2026)

All runs are QEMU 11.1 with OVMF, software emulation (TCG), debug build unless noted, one data disk each; logs are in
`build/pthreads-matrix/`. They ran on the working tree on top of commit `a5175a2` with the pthread changes **not yet
committed**: `kernel/src/process.rs`, `userland/libc/**` (new `pthread.c`, `semaphore.c`, `lock.c`, `thread.S`, headers
`pthread.h sched.h semaphore.h`; thread-safe `malloc`, stdio and the other changed sources), `userland/programs/pthreads.c`,
`pthread_exit.c`, `runner.c`, `xtask/src/ctest.rs` and the documents. A header edit (removing unused `_POSIX_*` feature
macros) happened while the matrix ran, so `cargo xtask ctest --tcg --mem 512` and `--mem 128` were repeated at the end on the
final tree (`final-ctest-*.log`); nothing but documents changed after that.

| Command | Result |
| --- | --- |
| `cargo xtask ctest --tcg --mem 512` (two boots, one disk, hard stop between) | **48/48** (44 before; the four new guest checks are `pthreads`, `pthread-exit-main`, `pthread-exit-status`, `pthread-crash-contained`); repeated on the final tree, **48/48** |
| `cargo xtask ctest --tcg --mem 128` | **48/48** (also repeated on the final tree) |
| `cargo xtask ctest --tcg --mem 512 --release` | **48/48** |
| `cargo xtask smoke02 --tcg --mem 512` / `--mem 128` | **150/150** each |
| `cargo xtask smoke --tcg` (legacy desktop) | **94/94** |
| `cargo xtask interactions --tcg` | **113/113** |
| `cargo xtask gui-fault --tcg` / `disk-fault --tcg` | **47/47** / **151/151** |
| `cargo xtask smoke --tcg --fault pagefault` / `stack-overflow` / `oom` | **8/8** each |
| `cargo xtask visual --tcg` | **5/5** |
| `cargo fmt --all -- --check`; clippy `-D warnings` for the host workspace, the kernel (also with `legacy-desktop`) and the userspace package | clean |
| `cargo xtask test` | 370 passed, 0 failed (unchanged: the thread layer is C code in the guest and the kernel change is inside `kernel/`, neither host-testable; the guest tests are the evidence) |

What the guest checks established (`ctest: PASS` lines come from the guest's own runner; `pthreads` prints a line per sub-test):

| Check | What it proves |
| --- | --- |
| `pthreads`: create/join, `pthread_exit` | eight threads return their values; `errno` set in one thread is invisible to the others; a thread cannot join itself (`EDEADLK`); a `pthread_exit` value reaches the joiner |
| `pthreads`: limit, detached | 14 threads at once (16 per process with the main thread and the test's watchdog), the next `pthread_create` fails with `EAGAIN`, and the slots come back for three more rounds; 45 detached threads run through those 14 slots; `pthread_detach` works on a running and on an already finished thread |
| `pthreads`: mutex | 12,000 increments under one mutex are exact while the CPU is given up inside the critical section; the same loop without the lock lost 9,000 of them (the control that shows the test can fail); normal, error-checking and recursive types, `trylock`, `timedlock` (gave up after 63 ms of 60), `EPERM` for a foreign unlock |
| `pthreads`: condition variables | 800 items through a 4-slot queue with two producers and two consumers, none lost, per-producer order kept; one broadcast releases six waiters; three signals release exactly three; a 60 ms timed wait returns `ETIMEDOUT` after 62-64 ms with the mutex held again; a passed deadline returns at once |
| `pthreads`: once, keys, rwlock, barrier, spin lock, semaphores | the initialiser runs once for eight racing threads and nobody sees it half done; per-thread values and destructors at exit, bounded re-arming, a full table of 128 keys, clean reuse of a deleted key; writers exclusive and readers sharing; 25 barrier phases with one serial thread each; 6,000 spin-locked increments; 300 items through three producer and three consumer threads, `sem_timedwait` timeout |
| `pthreads`: malloc and stdio | four threads make 10,000 allocations (growth, 150-210 KB mapped blocks) with patterns checked on free, and the heap's live-byte count returns to its starting value; four threads write 1,120 lines into one stream, every line whole and in order and every `flockfile` group contiguous; three writer threads push 900 lines through a full 4 KiB pipe to a reader thread, all whole |
| `pthreads`: library state, stacks | `gmtime`, `strtok` and `strerror` results survive other threads running in between; 42 KB of recursion on the default 64 KiB stack and 410 KB on a 512 KiB stack from the heap; a detached big-stack thread's memory is returned |
| `pthread-exit-main` | the main thread calls `pthread_exit` first; the process lives until both workers finish, then exits 0 with the `atexit` handler run and an unterminated last line flushed |
| `pthread-exit-status` | `exit(7)` from a worker ends the whole process with status 7 while the main thread waits in `pthread_join` and another thread sleeps forever |
| `pthread-crash-contained` | a null dereference in a worker ends the process with status 142 (page fault), the kernel survives and later processes run |

### Defects the runs and the review found

* **Kernel, found by the first `pthreads` run (its 7th `pthread_create` of the detached wave failed with `EAGAIN`), fixed:**
  a `THREAD_JOIN` that had to wait never released the exiting thread's stack, TLS and slot (only a join after the exit
  did), so the slots of threads joined while still running stayed taken; and the task-table entries of finished threads
  were never reused, so a whole boot could create only about 150 threads. Both fixed in `kernel/src/process.rs`; the
  `pthreads` process now creates 380 threads in one boot (401 threads in all, against a 160-entry table).
* **Library, found by reading the code while making stdio thread-safe, fixed:** unbuffered input streams shared one static
  byte buffer; `posix_memalign` could return a stale `errno` as its error.
* **Not found by any run, stated so that it is not mistaken for coverage:** the machine has one CPU, so interleavings come
  from timer preemption and explicit `sched_yield` calls, never from two cores. Memory-ordering problems that need real
  parallelism, and every property on WHPX or hardware, are not tested.

## StoatOS 0.7 verification (C programs, descriptors, pipes, spawn; 8-9 November 2026)

All runs are QEMU 11.1 with OVMF, software emulation (TCG), debug build, one data disk each; evidence is in
`build/matrix2/*.log` and the directories named in each log. The matrix below ran on the working tree that became commit
`94cd9ea` (kernel, crates and library) and the C test programs of `cd6f34d` minus the `threads` check; nothing in `kernel/`,
`crates/` or `userland/libc/src` changed after it. Only the `ctest` rows say otherwise where noted.

| Command | Result |
| --- | --- |
| `cargo xtask ctest --tcg --mem 512` (two boots, one disk, hard stop between) | **43/43** at commit `94cd9ea` (boot 1: 33 guest PASS lines, `SUMMARY pass=33 fail=0`; boot 2: 2); **44/44** after the `threads` check was added (34 guest PASS lines) |
| `cargo xtask ctest --tcg --mem 512 --release` (LTO kernel and userspace) | **44/44** |
| `cargo xtask ctest --tcg --mem 128` | **43/43** at `94cd9ea` (the `threads` check was added afterwards and was not run at 128 MiB) |
| `cargo xtask smoke02 --tcg --mem 512` (two boots, adds eight Terminal-runs-C-programs steps) | **150/150** |
| `cargo xtask smoke02 --tcg --mem 128` | **150/150** |
| `cargo xtask smoke --tcg` (legacy desktop) | **94/94** |
| `cargo xtask interactions --tcg` | **113/113** |
| `cargo xtask gui-fault --tcg` | **47/47** |
| `cargo xtask disk-fault --tcg` | **151/151** |
| `cargo xtask smoke --tcg --fault pagefault` / `stack-overflow` / `oom` | **8/8**, **8/8**, **8/8** |
| `cargo xtask visual --tcg` | **5/5** |
| `cargo fmt --all -- --check`; clippy `-D warnings` for the host workspace, the kernel (also with `legacy-desktop`) and the userspace package | clean |
| `cargo xtask build --release`, `cargo xtask users --release` | built |
| Host unit tests (`cargo xtask test`) | 370 passed, 0 failed (303 before 0.7: 26 in `stoat-fd`, the ABI and C-header consistency tests, ELF stack size, command-line pipes, exec status text, RamFs in-place I/O and others) |

### What the guest-side C suite established

`ctest: PASS <name>` lines are printed by the guest's own runner process after it ran the programs and inspected
their output and exit statuses; the host reads the serial log and decides nothing.

| Guest check | What it proves |
| --- | --- |
| `abi-info` | `ABI_INFO` reports 1.1 and the eight feature bits |
| `hello-console`, `hello-output` | a C program started by `SPAWNV` printed `Hello from C on StoatOS!` on the console (serial log, process name `c-hello`) and through a pipe, byte for byte |
| `arguments-environment-cwd`, `cwd-inherited` | five arguments (including an empty one and one with a space), two environment variables and the working directory arrived in `main`; defaults when none are given |
| `exit-status` | 0, 1, 42, 255 come back exactly; 256 and 300 wrap to 0 and 44 (the low 8 bits) |
| `fileio` | create, write, close, reopen, read, `lseek` in all directions, `fstat`/`stat`, `O_APPEND`, `O_EXCL`, `O_TRUNC`, gap zero-fill, two independent handles and a shared `dup` position, `dup2`, 100,000-byte stdio round trip, `fseek`/`ftell`/`ungetc`, `r+` and `a`, `getline`, `fdopen` on a pipe, `freopen`, user buffers, directories (`opendir`, sorted names, `rewinddir`, `rmdir` of a non-empty one), `chdir`/`getcwd`, `rename`, `truncate`, `unlink` |
| `heap` | patterns in 600 blocks, hole reuse, coalescing back to the original live count, `calloc` zeroing of reused memory, overflow and huge requests fail with `ENOMEM`, `realloc` growth and shrink across the mapping threshold, 3 MiB mapped block released to the kernel, `aligned_alloc` to 4096, arena release |
| `fmt` | exact output of `printf` for integers, strings, characters, pointers, floating point (including rounding ties, carries, `inf`/`nan`, subnormal-adjacent and 1e308), truncation, `%n`; `sscanf` forms; `strtol`/`strtod` edge cases |
| `misc` | string and memory functions (overlapping `memmove` both ways), ctype, `qsort` of 3,000 elements, `bsearch`, environment, calendar arithmetic (1969, 2000-02-29, normalisation), `strftime`, clocks (monotonic advances by about 30 ms across `usleep(30000)`, wall clock is a real date), `setjmp`/`longjmp`, `getopt`, thread-local `errno` and `&errno` |
| `fdtest` | `EBADF` for 12 invalid or out-of-range cases, closing twice, number reuse, the 64-descriptor limit and recovery, access modes, 20 permission, path and flag failures, `fcntl` flags, pipe ends, EOF and `EPIPE` |
| `badptr` | 76 hostile kernel calls: null, kernel-half, unmapped and read-only pointers, wrapping and huge lengths, malformed spawn requests; every one returns its exact error and the process then keeps running |
| `threads` | two kernel threads of one process read 400 blocks through one shared descriptor (each block seen exactly once, both threads taking part) and append 300 records through one `O_APPEND` descriptor (all whole, none lost or duplicated): concurrent descriptor access, including the busy-description retry path |
| `crashes-contained`, `kernel-survives-crashes` | null write, kernel-address read, divide by zero, invalid opcode, write to text, stack overflow, `abort`, `hlt`: statuses 142, 142, 128, 134, 142, 142, 134, 141; the next process starts normally |
| `process-isolation` | two processes at the same virtual address (`0x60000010`) each keep their own bytes while running at once |
| `descriptor-cleanup-exit/-crash/-kill` | `/sys/files` descriptor and pipe counts return to the starting values after a program that leaked 38 open files and 4 pipes exits, crashes (142) or is killed (137) |
| `pipeline`, `stdin-pipe`, `stdin-file-large`, `stdout-to-file`, `console-stdin` | 20,000 bytes `gen` to `count` through a 4 KiB pipe; text into `upper`; a 50,000-byte file in and an upper-cased copy back, compared byte by byte; 123,456 bytes redirected to a file; console input delivered to a blocked child |
| `spawn-failures`, `malformed-executables` | not found, directory, text file, bad working directory, 299 arguments; 117 damaged copies of a real ELF (truncations and single-byte changes): 88 refused at spawn, 29 started and ended on their own, the kernel kept running |
| `lowmem` | 7 hog processes at 512 MiB (1 at 128 MiB) take memory down to the 512-frame reserve; allocation fails with `ENOMEM`, files, pipes and a new `c-hello` fail or work as documented, and killing the hogs returns the memory |
| `many-processes` | 20 in sequence, then until the table refuses (an error, not a crash), then recovery |
| `benchmarks` | see [PERFORMANCE_0.7.md](PERFORMANCE_0.7.md) |
| `zlib-example`, `minigzip-files`, `minigzip-streams` | zlib 1.4 (unmodified, SHA-256 verified) passes its own self-test and compresses 300,014 bytes to 4,279 and back identically, and the same through stdin/stdout redirection between two processes |
| `persistence-written` (boot 1), `persistence-verified-after-restart` (boot 2) | a 300,018-byte file written from C and `fsync`ed survives a hard QEMU stop and is read back byte for byte on the next boot |

The desktop scenario (`smoke02`, `disk-fault`) additionally drives the real Terminal with emulated keystrokes through
`c-hello`, `c-exitcode 7`, `c-crash null` (exit status 142, page fault), `c-args one two`, `c-gen 9000 | c-count > file`,
`echo ... | c-upper`, `c-wc < /etc/motd`, and checks the Terminal still answers afterwards.

### Defects the runs found (and what was wrong)

* **Real bugs, fixed:** `printf("%.3f", 0.0005)` printed `0.000` (a rounding carry out of zero generated digits, and exact
  ties at the first digit); the aligned-mapping path of `malloc` leaked 4,080 bytes of accounting per call; SPAWNV with a
  missing working directory reported `ENOTDIR` instead of `ENOENT`; `RamFs` copied the whole file on every partial
  read, write, truncate and append (found by the benchmark, fixed, 10-17x faster).
* **Test or harness mistakes, fixed:** wrong expected byte counts, `CHECK_FAILS` used on a pointer-returning call, a `strncpy`
  expectation, a division the compiler folded away (`1 / volatile 0` is now inline assembly), a low-memory test that stopped
  at the 64 MiB per-process window instead of real exhaustion (now hog processes) and then at 609 free frames, where a
  spawn legitimately succeeds (now it also consumes loose pages down to the reserve), and the QMP key driver being unable to
  type `|`, `<` and `"`.

## StoatOS 0.5 desktop interaction verification (8 November 2026)

The new `cargo xtask interactions --tcg` driver boots twice on one writable disk,
drives real PS/2-compatible mouse and keyboard events, and checks both live state
and the serial log. It completed **113 checks, 0 failed**:

| Area | Result |
| --- | --- |
| Cross-window Files move | PASS: pointer drag from Files A into Files B moved `xwin-move.txt`; source row disappeared and the destination listed the file |
| Cross-window Ctrl-copy | PASS: `xwin-copy.txt` appeared in the destination while the source remained |
| Central file clipboard | PASS: copy then paste and cut then paste across two Files windows produced `xwin-clip.txt` and `xwin-cut.txt`; the cut was consumed only after the complete paste |
| Reboot persistence | PASS: all four cross-window files were listed after a complete shutdown/new VM boot on the same disk |
| Drag cancellation/failure paths | PASS: Escape did not move the source; empty-space drop was rejected; closing a window during a drag released the pointer grab |
| Tooltips | PASS: window-control, taskbar and desktop-icon tooltips appeared after the delay, disappeared on leave, and were captured to screenshots |
| Files sorting | PASS: real clicks on the Size header produced `files: sort size ascending` and then `... descending` |
| Power and clean stop | PASS: userspace power request reached the kernel; both VMs stopped cleanly |

The final evidence is `build/validation/debug-tcg-512m-interactions-disk128m-run14/`:
`results.txt`, both `serial.log`/`reboot-serial.log`, the writable `data.img`, and
screenshots including `03-04a-desktop-tooltip.png`,
`03-07-cross-window-move.png`, `03-08-cross-window-clipboard.png` and
`03-09-sort-size.png`. This suite is distinct from the older 91-check baseline and
the six-application smoke02 suite.

### Verified suite matrix (current tree)

| Command | Result |
| --- | --- |
| `cargo xtask interactions --tcg` (two boots) | **113/113** |
| `cargo xtask smoke02 --tcg --mem 128` (two boots) | **140/140** |
| `cargo xtask smoke02 --tcg --mem 512` (two boots) | **140/140** |
| `cargo xtask smoke --tcg` (legacy desktop; two boots) | **94/94** |
| `cargo xtask smoke --tcg --fault pagefault` | **8/8** |
| `cargo xtask smoke --tcg --fault stack-overflow` | **8/8** |
| `cargo xtask smoke --tcg --fault oom` | **8/8** |
| `cargo xtask gui-fault --tcg` | **47/47** |
| `cargo xtask disk-fault --tcg` (two boots) | **141/141** |
| `cargo test --workspace --exclude stoat-kernel` | **332/332** |
| `cargo fmt --all -- --check` / all three Clippy configurations | **PASS** |

Evidence directories: `debug-tcg-512m-interactions-disk128m-run14`,
`debug-tcg-128m-desktop02-disk128m-run8`,
`debug-tcg-512m-desktop02-disk128m-run24`,
`debug-tcg-512m-legacy-desktop-disk128m-run18`,
`debug-tcg-512m-pagefault-disk128m-run9`,
`debug-tcg-512m-stack-overflow-disk128m-run9`,
`debug-tcg-512m-oom-disk128m-run9`,
`debug-tcg-512m-gui-fault-disk128m-run13` and
`debug-tcg-512m-disk-fault-disk128m-run9`.

### Measured limits and latency

These are measurements from the 512 MiB smoke02 run, not claims about the new
drag/clipboard path specifically. With all six isolated applications open the
memory profile reported `free_frames=109454 min_free_frames=96321 heap_kib=45060`
(`process_frames_kib=11048 gui_surface_kib=15696 wm_backing_kib=8485`). The GUI
benchmark reported 3.8–5.5 ms client frame time for copying windows, 1.5–2.0 ms
for shared windows, 0.55–1.02 ms compositor time, and a maximum IRQ-off section of
1,781 µs during the 16 MiB I/O test. That test wrote 16 MiB in 18.8 s and read it
back in 24.5 s; input latency peaked at 24.1 ms and 5/5 typed commands ran while
the write was in flight. These numbers are single-host TCG observations.

No dedicated pointer-to-hover, tooltip-open, drag-preview-frame or clipboard
transfer latency was instrumented. Cursor image correctness is also not asserted
by the QEMU driver, so neither is claimed as a measured performance result.

## StoatOS 0.4 verification (threads, TLS, external apps)

Run on 7 November 2026 from the 0.4 working tree that is committed with this file.
QEMU 11.1/OVMF on Windows 11, one vCPU, TCG only. Source-tree formatting and all
Clippy configurations pass; `cargo xtask test` reports **306 passed, 0 failed**.
The host suite includes ten `stoat-elf` tests, including PT_TLS bounds and
alignment cases.

| Command | Result |
| --- | --- |
| `cargo xtask smoke --tcg` (legacy desktop; two boots) | **94/94** |
| `cargo xtask smoke02 --tcg --mem 512` (six apps; two boots) | **140/140** |
| `cargo xtask smoke02 --tcg --mem 128` (six apps; two boots) | **140/140** |
| `cargo xtask smoke --fault pagefault` | **8/8** |
| `cargo xtask smoke --fault stack-overflow` | **8/8** |
| `cargo xtask smoke --fault oom` | **8/8** |
| `cargo xtask gui-fault` | **47/47** |
| `cargo xtask disk-fault` (stall, reset, retry; two boots) | **141/141** |
| `cargo xtask native --path examples/native-gallery --name native-gallery --run --tcg` | **PASS** |

The boot selftest now requires `platform-demo` to exit 0 with released frames;
its serial output recorded eight thread entries over two waves, TLS bases
`0x68000040`..`0x68040040`, thread exits, and
`platform-demo PASS threads=8 tls=8 mutex condvar futex-timeout join-reuse fs`.
The external app loaded independently as PID 7, completed its `/home` roundtrip,
reported `native-gallery WINDOW 640x360 shared`, was captured to PNG, and exited 0
with `native-gallery PASS fs gui external-build`.

Evidence is retained under `build/validation/debug-tcg-512m-legacy-desktop-disk128m-run16/`,
`build/validation/debug-tcg-512m-desktop02-disk128m-run21/`,
`build/validation/debug-tcg-128m-desktop02-disk128m-run5/`,
`build/validation/debug-tcg-512m-gui-fault-disk128m-run9/`,
`build/validation/debug-tcg-512m-disk-fault-disk128m-run5/`, the three
`debug-tcg-512m-<fault>-disk128m-run7/` directories, and `build/native/`.
Raw transcript copies are in `build/audit/final-*.log` (ignored build output).

Defects found by these runs and fixed in 0.4:

| Found by | Defect | Fix |
| --- | --- | --- |
| second-wave thread demo | PID/TID allocation let a sibling receive the leader's TID after enough spawns | leaders and threads now consume one monotonic TID space; the second wave checks uniqueness |
| smoke02 cap-test | killing an already terminated child returned success while its status placeholder still owned an address space | KILL checks terminated state first and returns `-2` consistently |
| host `stoat-elf` test | malformed `filesz > memsz` expected `Truncated` rather than `TooLarge` | test now distinguishes the two validation failures |
| Clippy | two new FS-base MSR reads lacked safety comments | documented the privileged diagnostic reads |

Not run on this 0.4 tree: release mode, 256 MiB, alternate resolutions, WHPX/KVM,
physical hardware, long-duration soak, or crash/power-loss consistency. The
128 MiB result is a debug TCG result. Do not infer Rust `std` or dynamic-linking
support from the external app: it is a `no_std` StoatOS ELF using the v1 ABI.

## StoatOS 0.4 game-platform extension

Run on 7 November 2026 on the working tree containing the external app runtime,
`stoat-game`, and the StoatMC component. QEMU 11.1/OVMF, one vCPU, TCG, debug
builds; no WHPX, release or physical-hardware inference is made.

Gates: `cargo fmt --all -- --check`, the native example/tool formatting checks,
the workspace/kernel/userspace/native-example/tool Clippy configurations,
`cargo xtask test` (**318 passed, 0 failed**), the freestanding Horizon core suite
(**123 passed, 3 ignored**), native-target Horizon Clippy, and both source
preservation scopes (**76 core files / 5569 all files, 0 failures**).

| Command | Result |
| --- | --- |
| `cargo xtask smoke02 --tcg --mem 512` (six apps; two boots) | **140/140** |
| `cargo xtask smoke02 --tcg --mem 128` (six apps; two boots) | **140/140** |
| `cargo xtask smoke --tcg` (legacy desktop; two boots) | **94/94** |
| `cargo xtask smoke --fault pagefault` / `stack-overflow` / `oom` | **8/8 each** |
| `cargo xtask gui-fault --tcg` | **47/47** |
| `cargo xtask disk-fault --tcg` (stall, reset, retry; two boots) | **141/141** |
| `cargo xtask native --path examples/native-gallery --name native-gallery --run --tcg` | **PASS**, screenshot and exit/reap evidence |
| `cargo xtask stoatmc --run --tcg --mem 1024` (two boots) | **13/13** |

The new `platform-demo` probes recorded:

```text
platform-demo clock PASS samples=1024 elapsed_us=650 minimum_delta_us=1
platform-demo memory PASS arenas before=1048576 peak=5242880 after=2097152 large=4194304 reclaimed
platform-demo mutex-wake-chain PASS waiters=4
platform-demo PASS threads=8 tls=8 mutex condvar futex-timeout join-reuse fs
```

The StoatMC evidence is retained in
`build/validation/stoatmc-tcg-1024m-run4/` (serial logs, results and screenshots),
with the image SHA-256
`ff28026a373f34444865d6ab73e34041b83711a60ab225e3f131cb3cf0ac6b17`. The
current component run recorded `stoatmc CORE`, `MEMORY`, `SCENE`, `WINDOW`,
`INPUT`/`INPUT-FRAME`, `PASS`, exit status 0, address-space reaping, a launcher
click that restored saved camera state, and a second VM boot with `stoatmc RELOAD`.
The before/after screenshots differ by 121,478 pixels on the first boot and
170,258 after reboot. The archived QEMU run sampled 3,908 and 3,521 distinct colours
before and after relaunch.

Two independent host exports of seed 1337, chunks `(0,0)..(1,1)`, are byte-identical
1,573,352-byte files with SHA-256
`a06db909a2b4345854ec0a5829fc6d04c6b739b3482c51ff8c88c3ceca76827f`; the texture
pack SHA-256 is `fa2c7eff67198e228071e491ba2ca0552036daf8d994e2f0047f4ce9cdc81869`.
These are component evidence, not a complete-client or Minecraft-parity claim.

New evidence paths for the suites are
`build/validation/debug-tcg-512m-desktop02-disk128m-run22/`,
`build/validation/debug-tcg-128m-desktop02-disk128m-run6/`,
`build/validation/debug-tcg-512m-legacy-desktop-disk128m-run17/`,
`build/validation/debug-tcg-512m-pagefault-disk128m-run8/`,
`build/validation/debug-tcg-512m-stack-overflow-disk128m-run8/`,
`build/validation/debug-tcg-512m-oom-disk128m-run8/`,
`build/validation/debug-tcg-512m-gui-fault-disk128m-run10/`,
`build/validation/debug-tcg-512m-disk-fault-disk128m-run7/`,
`build/native/`, and `build/validation/stoatmc-tcg-1024m-run4/`. Raw transcript
copies are in `build/audit/*-new.log` and `build/audit/stoatmc-current.log`.

The current tree still does not implement Rust `std`, libc, dynamic linking,
networking, audio, GPU acceleration, pointer lock, complete StoatMC gameplay or
physical-hardware support. The 128 MiB result is a debug TCG result. An earlier
StoatMC attempt (`stoatmc-tcg-1024m-run2`) used a binary that predated the
`INPUT-FRAME` marker and correctly failed the pixel-difference check; it is not
used as passing evidence.

## StoatOS 0.3 verification (interrupt-driven storage, memory floor, shared surfaces)

Run from the tree that carries this file; logs are in `build/claude/f03/` and
`build/claude/a03/` (ignored by git). Same machine and caveats as above: QEMU 11.1,
OVMF, q35, one vCPU, software-emulated host accelerator fallback, no real hardware.
Measured before/after figures are in [PERFORMANCE_0.3.md](PERFORMANCE_0.3.md).

Quality gates: `cargo fmt --all -- --check`, `cargo clippy --workspace --exclude
stoat-userspace --all-targets -D warnings`, the same for `stoat-kernel` (also with
`--features fault-test-disk`) and `stoat-userspace` on `x86_64-unknown-none`: all
pass. `cargo xtask test`: **303 host tests passed, 0 failed** (17 test binaries).

| Command | Result |
| --- | --- |
| `cargo xtask smoke` (kernel-hosted desktop, reboot persistence) | 94 of 94 |
| `cargo xtask smoke02` (six isolated apps, reboot persistence), 256 MiB | 138 of 138 |
| `cargo xtask smoke02 --mem 128` (debug) | 138 of 138 |
| `cargo xtask smoke02 --release --mem 128` | 138 of 138 |
| `cargo xtask gui-fault` | 47 of 47 |
| `cargo xtask disk-fault` (device stalled after 500 writes: timeout, reset, retry) | 139 of 139 |
| `cargo xtask smoke --fault pagefault` / `stack-overflow` / `oom` | 8 of 8 each |
| `cargo xtask smoke02 --mem 124`, `120`, `112`, `104`, `96`, `64` | the kernel never starts (the serial log ends after the firmware's boot line); sizes between 124 and 128 were not tried |

A 512 MiB debug run of the final scenario
(138 of 138) preceded the last formatting commit; every other row above ran on the
final kernel.

New scenarios in smoke02 (138 checks, up from 119): the 16 MiB x 4 file load with
typing, window switching and pointer motion (5 of 5 commands ran, disk requests
completed by interrupt, no timeout), the hostile shared-surface client, and the
presentation benchmark (three runs). `disk-fault` additionally requires exactly one
injected timeout. Not run on that 0.4 tree: a long-duration soak (the longest run is
the scenario itself, about 5 minutes of guest time), a block-device failure test other
than the injected stall, and a dedicated stress of the interrupt/sleep race beyond the
42,000 interrupts of the load test.

Defects found by running the tests during this work:

| Found by | Defect | Fix |
| --- | --- | --- |
| first interrupt-driven run | the disk's interrupt line was unmasked before the PIC was initialised, and `pic::init` masks every line | enabled after the PIC and local APIC are set up |
| second run | still zero interrupts: on q35 legacy INTx is routed only through the IOAPIC | MSI-X to the local APIC, INTx kept as the fallback, boot self-test that reports which one works |
| same runs | with no interrupt the 10 ms re-check woke only at scheduling quanta: one 16 MiB pass took 107 s | 150 us spin first, expired timed sleeps woken on every tick |
| smoke02 | the harness matched the first half of a log line and parsed empty fields | `wait_after` waits for the end of the line |
| first surface probe | leak check compared free frames, which the growing kernel heap legitimately lowers | compare the kernel's own shared-run and shared-frame counters |

## State at the start of this session

The 0.2 work of the previous agent was imported unchanged as a checkpoint
(commits `4e58920`, `d782f1f`). Its own historical counts (205 host tests, 494 checks)
were not relied on. Measured on that exact tree:

* `cargo xtask test`: 234 host tests passed.
* `cargo xtask smoke02`: **62 of 65 checks passed** and the persistence boot never ran.
  All three failures were one test-harness race (typing began while the GUI probe's
  windows were still closing, so the first key was lost: `run` reached the Terminal
  as `un`). Fixing that exposed a real defect behind it (below).
* `cargo fmt --check` and `cargo clippy -D warnings` did not pass.

## Defects found and fixed by running the tests

| Found by | Defect | Fix |
| --- | --- | --- |
| smoke02 storage phase | virtio-blk completion wait was a 2,000,000-iteration spin, which expires in tens of milliseconds under emulation. The first slow host flush poisoned the disk permanently (`mkdir` failed) | wall-clock deadline from a TSC calibrated against PIT channel 2 (10 s hang bound); per-request latency counters in `/sys/storage` |
| 128 MiB runs | trivial userspace ELFs carried ~760 KiB of debug info each; the initramfs reached ~30 MiB (release) and 128 MiB images stopped booting | userspace is built without debug info (initramfs ~4.9 MiB) |
| intermittent flood-check timeout | the serial log showed no new line for 60 s real time while the guest slept 6 s. The PIT delivered about 10 % of its ticks while the VM idled (`only 5 of ~51 due ticks arrived`; 6,724 ticks after 69 s), so guest uptime, sleeps and timeouts ran ~10x slow | the calibrated TSC becomes the clock once the PIT is seen lagging more than 10 % + 100 ms; the flood client waits on observable kernel state instead of a sleep |
| first TSC correction | stepwise catch-up produced clock jumps of seconds; a jump between the two presses of a double-click made the legacy scenario fail about one run in four | replaced by a latch to the TSC (smooth), host-tested for monotonicity and step size |
| smoke02 / exhaust-test | a process slot is reusable only after the desktop's housekeeping reaps the killed child; the test assumed instantly | the test waits for the slot |
| 128 MiB, six apps | window creation failed with `-12` and the app exited silently | an app that dies before creating a window now raises an "Application could not start" notification |

## Quality gates (0.4 historical)

```text
cargo fmt --all -- --check                                        passes
cargo clippy --workspace --exclude stoat-userspace --all-targets -- -D warnings   passes
cargo clippy -p stoat-kernel --target x86_64-unknown-none -- -D warnings           passes
cargo clippy -p stoat-userspace --target x86_64-unknown-none -- -D warnings        passes
cargo clippy -p stoat-kernel --target x86_64-unknown-none \
  --features fault-test-gui-attach -- -D warnings                                 passes
cargo xtask test                                                  298 tests pass, 0 fail
```

## QEMU matrix (0.4 historical; superseded by the 0.5 matrix above)

Each row is one invocation of `cargo xtask <command>`; "Boots" counts complete QEMU
boots (the persistence scenarios boot twice).

| Command | Backend | Boots | Checks | Result |
| --- | --- | --- | --- | --- |
| `cargo xtask smoke` (kernel-hosted desktop), 6 consecutive runs | TCG, debug, 512 MiB | 2 each | 94 each | all pass |
| `cargo xtask smoke --reboot` | TCG, debug, 512 MiB | 2 | 94 | all pass |
| `cargo xtask smoke --release --mem 128` | TCG, release, 128 MiB | 2 | 94 | all pass |
| `cargo xtask smoke02` (isolated apps), 3 consecutive runs | TCG, debug, 512 MiB | 2 each | 113 each | all pass |
| `cargo xtask smoke02 --release --mem 256` | TCG, release, 256 MiB | 2 | 113 | all pass |
| `cargo xtask smoke02 --resolution 1024x768` | TCG, debug, 512 MiB | 2 | 113 | all pass |
| `cargo xtask smoke --fault pagefault` / `stack-overflow` / `oom` | TCG, debug, 512 MiB | 1 each | 8 each | all pass |
| `cargo xtask gui-fault` (GUI failure injection), 2 runs | TCG, debug, 512 MiB | 1 each | 47 each | all pass |
| `cargo xtask smoke02 --mem 128` | TCG, debug, 128 MiB | 1 | 80 | **2 fail** (see below) |

The matrix above ran on commit `6a85625`. The last commit (`f640b0c`) changed only
text in Stoat Settings and Stoat About and the About window's default height; after
it `smoke02` (113/113), `smoke` (94/94), the fmt/clippy gates and the 279 host tests
were run again and pass, but the release, resolution, reboot, 128 MiB and fault rows
were not repeated on that exact commit.

Excluding the 128 MiB limit run, that is **21 invocations, 29 complete QEMU boots and
1,341 checks with no failure** (8 legacy runs x 94, 5 smoke02 runs x 113, 3 fault
runs x 8). The 128 MiB run stopped at the Settings window; its two failed checks are
"window created" and the dependent "scenario completed"; the serial log shows
`Application could not start: Stoat Settings exited with status 101` (a userspace
allocation failure) with the desktop still running.

Reading the results:

* **The historical 0.4 matrix recorded 128 MiB as a limit, not a pass.** With
  Terminal, Files, Notes, About and Settings open, the kernel heap and free frames
  ran out (a failed 3.4 MB surface allocation with 1,728 free frames was logged) and
  a later application could not create its window. The failure was clean (an error,
  a notification, the desktop kept running). The current 0.5 rerun above passes the
  complete six-application scenario at both 128 and 512 MiB; 124 MiB and below still
  do not boot.
* Every run is software emulation on one host. The intermittent failures found
  earlier (above) were ones where timing mattered; the final matrix repeats the
  scenarios to show they are stable, not to prove they cannot flake.

## GUI failure-injection suite

`cargo xtask gui-fault` builds the test-only `fault-test-gui-attach` kernel (it
is not part of a normal image), arms the one-shot native-window attach fault
through the kernel-side chord, and runs three Ring 3 probes. The recorded run
had **47 checks, 0 failed** in one boot; raw evidence is in
`build/validation/debug-tcg-512m-gui-fault-disk128m-run3/`.

```text
WARN  wm: test-only window attach fault armed; the next attachment will fail
WARN  wm: test-only injected failure: native window attachment refused
INFO  gui: destroy pid=14 handle=2 bytes_remaining=1337600
WARN  gui: attach failed pid=14 handle=2; released the client surface
user: pid=14 gui-attach-fault: presentation rejected with EBADF after attach failure
user: pid=14 gui-attach-fault: surface reclaimed, quotas at baseline
INFO  gui: attached pid=14 handle=3 window=2 kind=5
user: pid=14 gui-attach-fault PASS request failed surface released quota baseline recovery attached
```

The refused handle is destroyed exactly once and never appears in a
`gui: attached` record. Destroying a live handle produced
`gui: destroy pid=15 handle=4`, `wm: close window 3 "GUI destroy probe"` and
`wm: focus window 1` while `pid=15` was still running; the same process then
attached `window=4` and exited with status 0. The stress probe reported
`gui-stress PASS churn attach-churn overflow evicted=94 kill-during-ipc
quotas-baseline`; every `GUI stress` window was closed again and the child
killed during painting exited with status 137. The run contains no kernel panic
or exception.

The existing suites were rerun on this tree: `cargo xtask smoke` 94/94 and
`cargo xtask smoke02` 140/140 checks passed, each with its second persistence
boot. The dedicated cross-window driver adds the 113-check interaction run.

## What the integration checks establish

Everything in the original list (preemption with distinct x87/XMM state, hostile ELF
probes, contained faults, reaped frames, desktop interaction, Notes persistence over
a complete reboot, fatal-error screens) still holds in the legacy `smoke` runs, and
`smoke02` additionally establishes, with all six applications as Ring 3 ELFs:

* Terminal, Files, Notes, Settings, About and Processes each render from a
  separate ELF with its own CR3; Notes and Terminal run at the same time; killing
  Notes does not disturb the others and relaunching it reopens the saved document.
* Typing, saving, selection, clipboard transfer between processes (Notes to Terminal
  through a real file), drag/resize/minimise/restore of process-owned windows.
* A six MiB file is written through the real virtio path, synced, read back
  byte-for-byte, then verified again after a complete VM restart on the same disk.
* A real mouse click in the isolated Settings app changes the accent, the desktop
  repaints, the change reaches already-open applications, and the accent is still
  in force after a complete reboot.
* Capability denial, system-file write protection, hostile and malformed window
  requests, queue overflow, memory/process-table/surface exhaustion and recovery,
  crash notification (log and pixel check), and Files declining to open a known
  binary type in the text editor. Details in [GUI_SECURITY.md](GUI_SECURITY.md).
* A real pointer drag moves a file from one isolated Files process to another,
  Ctrl-drag copies it, and the central clipboard copies/cuts files across the two
  windows. Escape, an invalid empty-space drop and closing a window during a drag
  leave no dangling grab; the four cross-window files survive a complete reboot.
* Delayed tooltips appear and disappear for taskbar, desktop-shortcut and
  window-control targets, and real header clicks sort Files by size in both
  directions. Foreground screenshots are saved for each stage.

Representative serial evidence from the 0.4 final tree:

```text
selftest: timer: ok, but only 5 of ~51 due ticks arrived (host timer coalescing); uptime is corrected from the TSC
user: pid=22 cap-test: cap-test PASS capabilities, file-write policy and parent/child control
desktop: notice: Application stopped: Stoat Processes exited with status 134.
user: pid=25 exhaust-test: exhaust-test PASS memory, process table and window surfaces recover after exhaustion
desktop: appearance changed: accent Sky
user: pid=21 storage-test: storage-test six MiB integrity PASS bytes=6291456 hash=0xb18c45c6ce6a0685
```

## Not established

* Anything on WHPX/KVM/HVF or physical hardware, USB, GPUs or real PS/2 devices.
* Crash consistency of the filesystem. The fault tests inject failures only at
  simulated write-request boundaries.
* Stoat Processes and Stoat Settings controls other than the ones named above are
  covered by host tests of the control models, not by pointer-driven QEMU checks.
* Modification-time sorting: the VFS `DirEntry` exposes only name, kind and size.
* Desktop-shortcut → Files drag: desktop icons still reposition and do not start a
  cross-window file transfer. Files → desktop-folder drops are implemented but not
  in the automated interaction driver.
* Multi-file cross-window drag is implemented and protocol-tested, but the QEMU
  driver moves one path per gesture.
* Cursor sprites and hit-test routing compile, but the interaction driver does not
  assert the rendered cursor image. Drag-preview and clipboard transfer latency are
  not separately instrumented; the existing GUI/input measurements are not a
  substitute for those measurements.
* Behaviour under sustained load or long uptime; the longest run is minutes.

## Reproducing and locating evidence

```text
cargo xtask doctor
cargo xtask test
cargo xtask smoke02            # isolated applications, two boots
cargo xtask interactions       # 113-check cross-window/desktop interaction suite, two boots
cargo xtask smoke              # kernel-hosted compatibility desktop, two boots
cargo xtask smoke --fault pagefault|stack-overflow|oom
cargo xtask gui-fault            # GUI failure injection, one boot
cargo xtask smoke02 --release --mem 256
cargo xtask smoke02 --resolution 1024x768
```

Each run writes `results.txt`, `serial.log`, screenshots and its own data disk under
`build/validation/<configuration>[-runN]/` (ignored by git). `build/claude/` holds the
raw transcripts of the runs listed above, including the failing ones. A timed-out
wait now reports how long it waited and the last log lines it saw.

Validation output is retained with `cargo xtask prune`. It is a dry run by
default; `--apply` performs the displayed plan. Each configuration keeps its
newest successful and newest failed (or interrupted) run's data disk; a global
4 GiB budget (`STOATOS_RETAIN_GIB`) then compacts the oldest remaining
`data*.img` and raw `.ppm` files. `results.txt`, serial logs and PNG screenshots
are never removed. A `.prune-pin` file protects a run from all pruning. Smoke and
native test runs invoke the same bounded cleanup automatically after writing
their evidence, so repeated suites cannot grow `build/` without limit. The
command refuses to run while QEMU is running or the harness lock
`build/.validation-running` exists, and it never follows a symlink or junction
outside a recognized `build/validation` run directory. `--build-caches` extends
the plan to Cargo incremental caches (also a dry run unless `--apply` is given).

To debug a userspace fault with symbols, build with
`CARGO_PROFILE_DEV_DEBUG=line-tables-only` and resolve the reported `rip` with
`addr2line` against `target/userspace/x86_64-unknown-none/debug/<program>`.

## Repository state

Work is committed in logical steps on `main` with the code matching what was
tested; see `git log`. `scripts/package.py` and `scripts/commit-verified.ps1` are the
previous agent's helpers; the commit script is superseded by these commits.


## Pass 2 matrix (tree `17ba6de`, QEMU TCG, logs in `build/p2/`)

| Check | Result |
| --- | --- |
| fmt; Clippy kernel default, `legacy-desktop`, `fault-test-gui-attach` | clean |
| `cargo xtask test` | 399 passed, 0 failed |
| debug and release build, cbuild | pass |
| `ctest` 512 / 128 / release 512 | 61/61 each |
| `smoke` legacy | 94/94 |
| `smoke02` 512 / 128 | 150/150 each |
| `ux` 512 / 128 | 135/135 each |
| `interactions` x3 | 113/113 each |
| `gui-fault` / `disk-fault` | 47/47 / 151/151 |
| `smoke --fault pagefault / stack-overflow / oom` | 8/8 each |
| `visual` / `nettest` | 5/5 / 7/7 |

Initial failures during the pass (kept in `build/`): `fdtest` SIGPIPE status, `sigtest`
spawn (rax clobber), and each new test failing against the old kernel as described
in the audit. The matrix ran once on the final tree with no failures; the
`interactions` repeat is 3 runs, not a proof the S3 flake is gone.


## 2.0 Firefox port
No Firefox/Gecko browser tests were run: no Firefox port existed at that checkpoint, and the independent Stoat Browser had not yet been added. Only host measurements were taken (see [FIREFOX_PORT.md](FIREFOX_PORT.md)). Kernel and userland are unchanged, so the pass-2 matrix above still describes the tree at that revision.


## Browser and app-isolation pass (tree at the commit that added Stoat Browser)
All suites passed on one clean run: fmt, clippy, 425 host tests, ctest 512/128/release 512 (61/61), smoke legacy, smoke02 512/128, ux 512/128, interactions, browser at 512 and 1024 MiB (46/46 each, with reboot), gui-fault, disk-fault, page-fault/stack/OOM injection, visual, nettest (7/7). Earlier runs in this pass failed (128 MiB boot stall from a 13 MB payload because every app executable linked every app; the GUI probe used app kind 6 as invalid); the logs are in build/p3 and build/p4. Boot payload: 8054 KiB before the browser, 12917 KiB with it before the fix; each app now links only its own code (notes 1.4 MB to 0.23 MB) and xtask refuses an over-size app executable.


## HTTPS pass
`cargo xtask browser --tcg`: 59/59 (valid chain, TLS link and redirect, example.com, expired/wrong-name/unknown-issuer refused with no request reaching the server, plus the earlier 46 checks and reboot persistence). ux at 128 MiB 135/135 with the larger browser binary (boot payload 7089 KiB; the build now fails above 8192 KiB). ctest 128 MiB 62/62 including randtest. Host: 6 TLS handshake tests against a real rustls server, RFC 8439 ChaCha20 vector.


## 2.1 application platform pass
On the final tree: fmt, clippy, 438 host tests (incl. 7 stoat-pkg tests with failure injection), ctest 512 (63/63), smoke legacy, smoke02 512/128, ux 512/128, browser 512/1024, apps (43/43 incl. reboot), gui-fault, disk-fault, page-fault/stack/OOM, visual, nettest all passed. First-run failures kept in build/p6: clippy (3 lints, fixed), ctest 128 and release-512 `lowmem` (0 hog processes), and interactions `closing a window during a drag` (the old S3 suspect). On rerun interactions passed 3/3 and ctest 128 passed 2/2; the root cause of those intermittent first-run failures is NOT established. A found-and-fixed platform bug: the Ring 3 `create_dir_all` could never create directories under /home.

## 2.3.1 stability recovery

Supported lint gates (`cargo xtask lint` runs all of them):

```text
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings                                         # host crates and xtask (default members)
cargo clippy -p stoat-kernel --target x86_64-unknown-none -- -D warnings          # kernel
cargo clippy -p stoat-kernel --target x86_64-unknown-none --features legacy-desktop -- -D warnings
cargo clippy -p stoat-userspace --target x86_64-unknown-none -- -D warnings       # userspace
```

`cargo clippy --workspace` is **not supported**: it compiles the freestanding kernel for the host, where the `std`
feature that xtask enables on `sha2` is unified into the kernel's dependency graph and fails with `duplicate lang item
panic_impl`. The kernel built for its own target has no `std` (`cargo tree -p stoat-kernel --target x86_64-unknown-none
-e features -i sha2`). The command passed in 0.4 and stopped being valid when the kernel gained the `stoat-pkg`
dependency.

128 MiB boot failure: see [BOOT_MEMORY.md](BOOT_MEMORY.md). `cargo xtask bootlimit` reproduces and guards it.

Matrix on the final tree (logs in `build/p12/`): lint, host tests (`cargo xtask test`), debug and release builds, cbuild,
bootlimit 4/4, ctest 63/63 in all of debug 512 x3, debug 128 x3, release 512 x2, release 128 x2, smoke legacy 94,
smoke02 150 (512 and 128), ux 135 (512 and 128), browser 59 (512 and 1024), productivity 80, apps 52, sdk 48,
diskfull 30, gui-fault 47, disk-fault 151, page-fault/stack/OOM injection 8 each, visual 5, nettest 7.

Known intermittent results (not hidden):

* `interactions`: 113/113 in most runs, but fails intermittently in the cross-window drag stage (Files window B at
  x=600 overlaps the source window, which is raised by the click on its row; the guest also sometimes lags the harness).
  History in `build/validation`: about 7 failures in 30 recorded runs before 2.3.1, 2 of 6 and 2 of 6 in two repeat series
  today. The harness now waits for a dragged window to reach its new position (`Driver::drag_window_to`). The flake
  remains; moving window B off the source breaks the later Size-header step, which needs it at x=600.
* Boot self-test `userspace: verified` occasionally never prints (worker-a is preempted only once in its 350 ms because
  the host stalled the guest timer). Seen before 2.3.1 as well (`ux` run 9). The scenario then fails at boot.
* `nettest` depends on the host's DNS (one lookup of example.com); one run failed with a timeout and passed on re-run.

Host free space is checked before every QEMU run (`STOATOS_MIN_FREE_GIB`, default 1.5 GiB) and passing runs delete
their own raw guest disks.

## 2.3.2 reliability

Details: [DND.md](DND.md) (cross-window drag), [BOOT_SELFTEST.md](BOOT_SELFTEST.md) (`userspace: verified`),
[NETWORKING.md](NETWORKING.md) (DNS fixture), [BOOT_MEMORY.md](BOOT_MEMORY.md) (decompression audit).
New commands: `cargo xtask dnd` (`STOATOS_DND_ROUNDS`), `bootstress` (`STOATOS_BOOTS`, `STOATOS_BOOT_DATA_MIB`),
`dnstest`. Every harness timeout now keeps the serial log under `build/failures/` (newest 24) and reports the guest clock.

Matrix on the final tree (logs in `build/p13/`, `summary.txt`): fmt, lint, 527 host tests, debug and release builds,
cbuild, bootlimit, ctest 63/63 (debug 512, debug 128 x2, release 512, release 128), smoke 94, smoke02 150 (512 and 128),
ux 135 (512 and 128), interactions 114, dnd 27, browser-512 59, productivity 80, apps 52, sdk 48, diskfull 30,
gui-fault 47, disk-fault 151, page-fault / stack / OOM injection 8 each, visual 5, dnstest 27, nettest 7.
Stress (bounded samples, not guarantees): 20 cold boots at 128 MiB and 10 at 512 MiB all verified; 30 dnd rounds
(45 checks) passed; interactions 4 further runs, 114/114 each.

First-run failure, kept: `browser-1024` failed once ("the browser has a window"). Cause: a harness race (the check read
the window list before the window manager logged the window); the check now waits for the window. Rerun with the
fixed harness: 59/59. After the matrix, xtask-only edits were made (browser wait, `bootlimit` damaged-member check) and
only `lint`, `xtask test`, `bootlimit` (7/7) and `browser --mem 1024` were rerun.

Not verified: the coarse-host-timer stall end to end (not reproducible on demand); a real allocation failure in the
decompressor; a forged DNS reply from another source; the guest on real hardware.

StoatMC: commit 2840d47 had added `incremental = false` and `debug = false` for dependencies to the dev profile of
`horizon-source/Cargo.toml`. `horizon-source/docs/build-times.md` measures dev incremental builds, so that change slowed a workflow the
project tracks, and dependency line tables are what its backtraces rely on. It only affected build settings (not
output, profiles or saves). It is reverted; world saves are untouched. If `horizon-source/target` grows again, `cargo clean`
or a local `CARGO_INCREMENTAL=0` achieves the same without changing the project.

## Firefox foundation suite (Phase 1, ABI 1.13, 12 November 2026)

Command: `cargo xtask firefox-foundation --tcg --mem 1024` (debug kernel profile, QEMU TCG, 1024 MiB guest,
five test programs). Result: **PASS, 24 host checks, 0 failures**; guest summary
`ff: SUMMARY pass=11 fail=0`. Evidence: `build/firefox-foundation/{result.txt,measurements.txt,serial.log}`.

The suite is not a claim that Firefox runs. It exercises the kernel services a native multiprocess browser needs:

| Check | What it verifies |
| --- | --- |
| `kernel-kernel-threads` | The boot self-test result in `/sys/selftest`: spawn, sleep/wake, exit, join, slot reuse, guard-page registration for the kernel-thread pool. |
| `kernel-no-fatal` | `/sys/kmsg` has no `KERNEL EXCEPTION` or `KERNEL PANIC` line during the run. |
| `sys/sandbox`, `sys/random`, `sys/meminfo`, `sys/files`, `sys/selftest` | The `/sys` surfaces the suite reads are present and carry their expected fields. |
| `ff-jit` | W^X: RW mapping → `mprotect(RX)` → execute; simultaneous RWX refused with `EACCES`, mapping still runs; RX→RW→RX patching works; a write to RX dies with `SIGSEGV` in the child only; `MADV_DONTNEED` releases committed pages, re-zeroes on touch, rejects unaligned spans, and returns `EOPNOTSUPP` for `MADV_FREE`. |
| `ff-ipc` | Two independent child processes: 20 structured round trips, shared-memory counter, eventfd woken through `epoll`, a descriptor passed with `SCM_RIGHTS` and read by the parent, a crash child that reaches EOF and is reaped by `waitpid(-1, WNOHANG)` with `WTERMSIG=SIGKILL`, nonblocking backpressure (`EAGAIN` after 64 KiB, bytes intact), and description/frame/process counters returning to baseline. |
| `ff-sandbox` | A kernel-restricted process: `SANDBOX_INFO` reports class 1 and the root; inside reads/writes succeed; 18 escape attempts are denied (outside/secret reads, `..`, `sub/..`, outside write, `/sys/kmsg`, `chdir("/")`, killing the parent, `execv`, `SPAWNV`, `SANDBOX_SPAWN`, sysfs allowlist still readable); brokered descriptors work across the root boundary; `fork` inherits the policy; a memory hog is killed by the quota, not allowed to exhaust the machine; the 8-thread limit is enforced; `/sys/sandbox` clears after the children exit. |
| `ff-stress` | 40 fork/COW cycles with parent/child isolation; 15 waves × 3 processes × 4 threads (45 processes, 180 threads), each wave's kernel process count equals the live children and returns to baseline; 4 MiB socket transfer; 1 MiB shared mapping visible across processes plus eventfd/epoll; 8 MiB anonymous first-touch vs second pass; munmap cost; 10 × 20 ms sleeps; process/description/frame counters reclaimed. |

Measurements (QEMU TCG, debug kernel, 1024 MiB; **not real-hardware performance**):

| Metric | Samples | min | median | max |
| --- | --- | --- | --- | --- |
| fork + COW, parent half | 40 | 351 µs | 448 µs | 6.6 ms |
| spawn (load ELF + enter Ring 3) | 45 | 505 µs | 1.52 ms | 18.1 ms |
| `pthread_create` | 4 | 276 µs | 360 µs | 1.78 ms |
| `nanosleep(20 ms)` error | 10 | 0.51 ms | 3.15 ms | 7.07 ms |

Single-run measurements without a median: UNIX socket throughput 97.0 MiB/s (4 MiB, 41.2 ms), shared-memory
notify latency 10.2 ms (1 MiB fill by a child, epoll wake), 8 MiB anonymous first touch 33.1 ms vs second pass
20.9 ms, munmap of 2048 pages 0.76 ms. A previous run of the same suite gave fork 394 µs, spawn 1.43 ms,
thread 309 µs and sleep error 3.86 ms medians, so expect roughly 10-20% run-to-run variation. These are
one-sample-per-metric numbers from a TCG guest and should not be read as hardware expectations.

Failures found and fixed while bringing the suite up (evidence kept under `build/firefox-foundation-failed-*`):

1. Sandbox root validation rejected every absolute path (`"/tmp/x".split('/')` produced an empty first component).
2. Boot-workload processes made a global process count flaky; counting now uses exact process names and ignores
   reaped leaders awaiting slot reuse.
3. `ff-jit`'s `MADV_DONTNEED` check compared two global free-frame samples taken milliseconds apart while other boot
   applications allocated; it now waits (bounded) for the released frames.
4. `ff-sandbox`'s probe wrote to the console instead of the supervisor's pipe; it now `dup2`s the channel to stdout.
   A restricted `SPAWNV` also reported path-policy `EACCES` before the capability refusal; the kernel now checks the
   sandbox class first and returns `EPERM` for every spawn attempt.
5. `/sys/selftest` is filled by the kernel-thread self-test, which runs concurrently with startup applications;
   `ff-runner` now waits (bounded) for the `kernel-threads` line instead of assuming boot order.
6. Host expectations used `sys-sandbox` while the guest reports `sys/sandbox`; the harness now matches the guest.

### Regression matrix on the final Phase 1 tree (12 November 2026)

Every run below was on the tree containing ABI 1.13, the sandbox, `MADVISE`, the kernel-thread pool and the
POSIX wait-status change. Logs are in `build/*.log` and the retained validation directories.

| Gate | Result |
| --- | --- |
| `cargo xtask lint` | clean |
| `cargo xtask test` | 531 host tests pass |
| `cargo xtask build` / `--release` | both kernels build |
| `cargo xtask cbuild` | C library and all programs build |
| `cargo xtask ctest --tcg --mem 512` / `--mem 128` | 63/63 each |
| `cargo xtask ctest --release --tcg --mem 512` / `--mem 128` | 63/63 each |
| `cargo xtask firefox-foundation --tcg --mem 1024` | PASS, 24/24 (run twice) |
| `cargo xtask smoke --tcg` | 94 checks |
| `cargo xtask smoke02 --tcg --mem 512` | 150 checks including the persistence reboot |
| `cargo xtask ux --tcg` | 135 checks |
| `cargo xtask interactions --tcg` | 114 checks |
| `cargo xtask apps --tcg` | 52 checks |
| `cargo xtask sdk --tcg` | 48 checks |
| `cargo xtask browser --tcg` | 59 checks |
| `cargo xtask nettest --tcg` | 7 checks |
| `cargo xtask diskfull` | 30 checks |
| `cargo xtask gui-fault --tcg` | 47 checks |
| `cargo xtask disk-fault --tcg` | 151 checks |
| `cargo xtask visual --tcg` | 5 checks |
| `cargo xtask smoke --fault pagefault / stack-overflow / oom` | 8 checks each |
| `cargo xtask bootlimit` | 7 checks, after re-measuring the budget (below) |

Not run this pass: `bootstress` (20 cold boots), `dnstest`, `dnd`, `stress`, `perf`, `stoatmc`, `nspr --run`,
`shots`, and the ported-program suites other than ctest. Their last recorded results remain in the earlier
matrix above; this pass makes no new claim about them.

`bootlimit` found a real cost of Phase 1. Before the phase, 7135 KiB initramfs booted at 128 MiB and 7195 KiB
stopped. With the Phase 1 kernel, 6655, 5120, 4095 and 3839 KiB all stop inside Limine's high-memory allocator,
while 3584 KiB boots. The declared budget is therefore lowered to 3328 KiB (512 KiB below the last failure), and
`docs/BOOT_MEMORY.md` records the new measurements. The product image's initramfs is about 2.5 MiB and 128 MiB
boots still pass, but the reduced headroom is unexplained in detail and is a Phase 2 investigation item (the
static guarded kernel-thread stacks and sandbox state enlarged the boot image; the exact Limine placement effect
was not isolated).

## Firefox runtime suite (Phase 2, ABI 1.14, 13 November 2026)

Command: `cargo xtask firefox-runtime --mem 1024` (debug kernel, QEMU auto accelerator, 1024 MiB). Final result:
**PASS, 95 guest checks, 99 harness rows, 0 failures**; programs `dyntest` (38), `rt-libm` (30), `rt-posix` (27). Evidence:
`build/firefox-runtime/{result.txt,guest-lines.txt,serial.log}`. Preserved first-run failures: three runs where the whole
`rt-libm` program timed out (the compiler had turned the `|x| >= 0.5` branch of `asin` into `jmp .`, because `sqrt`
lowered to a call to itself; fixed with `-fno-math-errno` and by making `cbuild` rebuild when its own flags change) and
one run with `libm-rounding-modes` failing, split into isolated checks afterwards. Suite regression gates for this phase are
recorded in the section below as they were run.

### Phase 2 regression matrix (13 November 2026, tree with the Phase 2 changes, QEMU 11.1 on Windows)

All commands exactly as run; every one exited 0 on the final tree unless a first-run failure is listed.

| Gate | Result |
| --- | --- |
| `cargo xtask lint` | clean (rustfmt, clippy `-D warnings` for host crates, kernel, userspace). First two runs failed on formatting, a clippy `cloned_ref_to_slice_refs` and a doc-list indentation in `filelock.rs`; fixed. |
| `cargo xtask test` | pass |
| `cargo xtask ctest --mem 512` / `--mem 128` / `--release --mem 512` | 63 checks, 0 failures each. **First run of 512 and 128 failed** two checks (`abi-info`, `arguments-environment-cwd`): `runner.c` hard-codes the ABI minor and it had moved 13 → 14; the test was updated, nothing else changed. |
| `cargo xtask firefox-foundation --tcg --mem 1024` | 24 checks, 0 failures, run twice. **First run failed `ff-stress`** ("kernel reports every wave child"): a timing race that predates this phase (a wave child can exit before the parent counts them). Fixed by gating the children on a pipe; two consecutive passes afterwards. |
| `cargo xtask firefox-runtime` (auto accelerator, and `--tcg`) | 95 guest checks, 99 harness rows, 0 failures, both configurations; also passed inside the matrix run. |
| `cargo xtask nspr --run` | NSPR 4.35 `pass=28 fail=0`, rebuilt against the new libc (`-fno-math-errno`, new headers). The NSPR guest test still uses the old `dlfcn` probe path; it was not re-linked against the new loader. |
| `smoke`, `smoke02`, `ux`, `interactions`, `apps`, `sdk`, `browser`, `diskfull`, `nettest`, `gui-fault`, `disk-fault` | pass |
| `smoke --tcg --fault pagefault` / `stack-overflow` / `oom` | pass |
| `cargo xtask bootlimit` | 7 checks, 0 failures: a 3328 KiB initramfs (the budget) still boots at 128 MiB. |

Not run: `perf`, `dnd`, `bootstress`, `stress`, `visual`, `shots`; there is no separate "productivity" command in this
tree. A mistyped `run --headless --fault pagefault` entry in the first batch was stopped by hand and re-run correctly
as `smoke --tcg --fault pagefault`. Nothing was verified on WHPX or real hardware.

Boot payload (product image): kernel 9819 KiB (boot ELF 2395 KiB), initramfs 2474 KiB, boot payload 4869 KiB. The
unexplained Limine headroom regression recorded in docs/BOOT_MEMORY.md was **not investigated** in this phase; no
applications or libraries were added to the initramfs (shared libraries are only in the test image), and the existing
budget scenario still passes.

## Phase 2E: real SpiderMonkey execution (14 November 2026)

Host: Windows 11, QEMU 11.1, OVMF, automatic accelerator falling back to TCG (WHPX unavailable). The SpiderMonkey
shell is a genuine 23 MB stripped static x86-64 ELF linked at image base `0x400000`; the object directory contains
270 target objects (93 under `js/src`). It is kept in a dedicated 66 MiB test image; the base 128 MiB initramfs does
not contain it.

| Gate | Result | Evidence |
| --- | --- | --- |
| `cargo xtask js --release --mem 1024 --data-mib 128` | **PASS**, 22 checks, 0 failures, two sequential shell launches exit 0 | `build/js-final3.log`, `build/js-shell/serial.log`, `build/js-shell/result.txt` |
| JavaScript checks | 11 per launch: arithmetic, strings, objects, arrays, functions/closures, exceptions, GC, typed arrays, promises/microtasks, hot loop, WebAssembly | `JS-PASS` lines in the serial log |
| JIT | Shell creates its JIT runtime and both launches use `--baseline-eager --ion-eager`; no per-function optimization-status probe is exposed, so this is JIT-enabled execution, not introspection | same |
| WebAssembly | a real module is instantiated and its exported function returns 42 | same |
| `cargo xtask firefox-runtime --mem 1024` | **PASS**, 136 checks, 0 failures; includes the seven classic-C-locale stream checks and Rust `std`/SQLite/NSPR integration | `build/firefox-runtime-phase2e5.log` |
| `cargo xtask ctest --mem 512` | **PASS**, 63 checks, 0 failures, two boots; debug initramfs 3322 KiB (budget 3328) after keeping `js-runner` out of base images | `build/ctest-phase2e2.log` |
| `cargo xtask ctest --release --mem 128` | **PASS**, 63 checks, 0 failures, two boots; release initramfs 3096 KiB, boot payload 5298 KiB | `build/ctest-phase2e-release128.log` |
| `cargo xtask firefox-target` | **PASS**, 19 target checks, 0 skipped; fails if the linked shell is absent | `build/firefox-target-phase2e.log` |
| `cargo xtask lint` / `cargo fmt --all -- --check` / `cargo xtask test` | clean / clean / pass | `build/lint-phase2e-final.log`, `build/fmt-phase2e-final.log`, `build/test-phase2e.log` |

### First failures preserved

* The shell initially opened `/js/smoke.js` with an empty path (`EINVAL`). The cause was libc's single-slot `ungetc`:
  Mozilla's three-byte UTF-8 BOM probe pushes three bytes back, but only the last survived. `stdio.c` now has a bounded
  LIFO pushback stack. Before that fix the lexer received `" Genuine SpiderMonkey..."` because `/` and `*` were lost,
  producing `SyntaxError` at 1:10 instead of a file error. Failed runs are retained as `build/js-run*.log`.
* `wcsrtombs` returned the correct count for a sizing call but advanced the caller's source pointer, so the following
  conversion produced an empty narrow filename. It now leaves `*src` untouched when `dst == NULL` and encodes UTF-8.
* The first `firefox-runtime` builds after adding the compatibility shim failed at link with duplicate `fstat64`,
  `sigaltstack`, `readlink`, `syscall`, and pthread attribute symbols. The libc versions are now weak where the Rust
  Linux-ABI shim must override them, and duplicate shim stubs were removed rather than keeping fake success paths.

### Not passed / not run

* `cargo xtask smoke --mem 128` failed **76/77 twice in a row**, then **74 checks with 2 failures** on a later run:
  the userspace Terminal executed `about` but logged `terminal: exec: about` without the trailing space the scenario
  expects after Tab completion. The second failure is the scenario-abort cascade ("process monitor window missing"),
  not a second independent defect. The failure is reproduced at
  `build/failures/1794686287-terminalexecabout.log`, `build/failures/1794687348-terminalexecabout.log` and
  `build/failures/1794687699-terminalexecabout.log`; the latest full run is `build/smoke-phase2e3.log`.
  `kernel/src/apps/terminal/mod.rs` has no diff in this phase and the userspace terminal is a pre-existing component;
  this suite is reported failed, not hidden. All other smoke checks, including desktop power-off, passed.
* `smoke02`, `ux`, `interactions`, `apps`, `sdk`, `nspr`, `browser`, `diskfull`, `disk-fault`, `gui-fault`, `bootlimit`
  and the fault-injection matrix were not run in this phase; no claim is made about them. The existing `firefox-runtime`
  and `ctest` gates above are the relevant runtime regressions for the changed libc, signals and image packing.

These Phase 2E results were produced with `CARGO_TARGET_DIR=target-check`; Phase 2F found that the image builder still
packed the stale `target/...` kernel in that mode. The smoke failure above is therefore a harness result, not a
Terminal defect. Phase 2F reran the relevant gates with the corrected selector; the tables below supersede the
affected numbers and preserve the original logs.

## Phase 2F: stabilization and regression recovery (14 November 2026)

Starting commit `0e6eb39`; the harness fix is `4681c78`. Host: Windows 11, QEMU 11.1, OVMF, automatic accelerator
falling back to TCG. No Mozilla source or shell was rebuilt in this phase.

### Terminal completion: root cause and fix

The reported `terminal: exec: about` (missing trailing space) was reproduced only when the test was invoked with
`CARGO_TARGET_DIR=target-check`. `build_kernel` ran Cargo with that directory but returned
`target/x86_64-unknown-none/<profile>/stoat-kernel`; the image builder therefore booted a kernel built earlier, while
the newly compiled kernel was never placed in the image. Instrumentation at the completion site showed the
completion candidate and submitted line both contained `"about "`; the fresh image's raw serial log contains
`terminal: exec: about ` and the scenario passes.

The fix is in `xtask/src/main.rs`: resolve the kernel under an explicit `CARGO_TARGET_DIR` (absolute or relative to the
repository) before packing it. No Terminal or logging code was changed, because the completion buffer was already
correct. The smoke assertion was not weakened; it still requires the trailing space.

### Final matrix

| Gate | Result | Evidence |
| --- | --- | --- |
| `cargo xtask lint`, `cargo fmt --all -- --check`, `cargo xtask test`, `cargo xtask cbuild` | clean / clean / pass / pass | `build/phase2f-lint.log`, `build/phase2f-test.log`, `build/phase2f-cbuild.log` |
| `cargo xtask image` debug and release | pass; product payload 4911 / 4489 KiB | `build/phase2f-image-debug.log`, `build/phase2f-image-release.log` |
| `cargo xtask ctest --mem 512` | **PASS**, 63 checks, two boots; initramfs 3247 KiB | `build/phase2f-ctest-debug-512-trimmed3.log` |
| `cargo xtask ctest --mem 128` | **PASS**, 63 checks, two boots; initramfs 3247 KiB | `build/phase2f-ctest-debug-128-trimmed.log` |
| `cargo xtask ctest --release --mem 128` | **PASS**, 63 checks, two boots; initramfs 3022 KiB | `build/phase2f-ctest-release-128-trimmed.log` |
| `cargo xtask ctest --release --mem 512` | **PASS**, 63 checks, two boots | `build/phase2f-ctest-release-512.log` |
| `cargo xtask firefox-foundation --mem 1024` | **PASS**, 24 checks, 0 failures | `build/phase2f-firefox-foundation.log` |
| `cargo xtask firefox-runtime --mem 1024` | **PASS**, 136 checks, 0 failures | `build/phase2f-firefox-runtime.log` |
| `cargo xtask firefox-target` | **PASS**, 19 checks, 0 skipped | `build/phase2f-firefox-target.log` |
| `cargo xtask js --release --mem 1024 --data-mib 128` | **PASS**, 26 checks, 0 failures, two exit-0 launches; Phase 2F adds WebAssembly memory and trap checks | `build/phase2f-js-expanded.log` |
| `cargo xtask nspr --run` | **PASS**, genuine NSPR 4.35 `pass=28 fail=0` | `build/phase2f-nspr.log` |
| `cargo xtask smoke --release --mem 128` | **PASS**, 94 checks, 0 failures | `build/phase2f-smoke-release-128-head.log` |
| `cargo xtask smoke --release --mem 512` | **PASS**, 94 checks, 0 failures | `build/phase2f-smoke-release-512.log` |
| `cargo xtask smoke --mem 512` | **PASS**, 94 checks, 0 failures | `build/phase2f-smoke-512-head.log` |
| `cargo xtask smoke --mem 256` | **PASS**, 94 checks, 0 failures | `build/phase2f-smoke-debug-256.log` |
| `cargo xtask smoke --mem 128` (debug, `legacy-desktop`) | **BLOCKED**: no kernel timestamp after 120 s; release 128, debug 256/512 and debug ctest 128 pass | `build/phase2f-smoke-128-head.log` |
| `smoke02` | **PASS**, 150 checks | `build/phase2f-smoke02.log` |
| `ux` | **PASS**, 135 checks | `build/phase2f-ux.log` |
| `interactions` | **PASS**, 114 checks | `build/phase2f-interactions.log` |
| `apps` | **PASS**, 52 checks | `build/phase2f-apps.log` |
| `sdk` | **PASS**, 48 checks | `build/phase2f-sdk.log` |
| `browser` | **PASS**, 59 checks | `build/phase2f-browser.log` |
| `nettest` | **PASS**, 7 host checks; guest ICMP/DNS/HTTP | `build/phase2f-nettest2.log` |
| `diskfull` | **PASS**, 30 checks | `build/phase2f-diskfull.log` |
| `disk-fault` | **PASS**, 151 checks | `build/phase2f-disk-fault.log` |
| `gui-fault` | **PASS**, 47 checks | `build/phase2f-gui-fault.log` |
| `bootlimit` | **PASS**, 7 checks | `build/phase2f-bootlimit.log` |
| `smoke --fault pagefault` / `stack-overflow` / `oom` | **PASS**, 8 checks each | `build/phase2f-fault-*.log` |

### Boot headroom and packaging

The debug ctest initramfs falls from 3322 KiB to **3247 KiB** (budget 3328 KiB), a margin of 81 KiB instead of 6 KiB.
The release ctest initramfs is 3022 KiB (306 KiB margin). The improvement comes from not packing the C++/SQLite/
dynamic-runtime test executables into the C gate image; `firefox-runtime` still exercises them at its larger memory
budget. The list is explicit in `xtask/src/ctest.rs`, and all 63 C checks still pass on both boots.

`cargo xtask nettest` had been packing every C/C++ test executable and failed the image budget at 3354 KiB. It now uses
`build_named(["nettest"])` and produces a 2513 KiB initramfs (4912 KiB boot payload). No functionality was removed from
the test; the guest binary is the same `c-nettest`.

The separate SpiderMonkey image remains 66 MiB; the 23 MB shell is not in the product initramfs. Product boot payload
is 4911 KiB debug and 4489 KiB release. The debug `legacy-desktop` smoke image is larger (3593 KiB boot ELF, 6105 KiB
payload) and is the only tested configuration that does not boot at 128 MiB; no budget failure is reported, so this is
a kernel/desktop memory-footprint limit, not an image-size check failure. It remains **BLOCKED** pending a smaller
debug desktop or a userspace-desktop test image; 128 MiB release compatibility is intact.

### Security and isolation checks

The 63-check C suite includes malformed-ELF containment (117 damaged executables), unhandled-fault containment,
signal/altstack cases and process isolation. `firefox-foundation` exercises W^X, JIT memory transitions, SIGSEGV
isolation, sandbox escape attempts, quota kills and handle/RPC cleanup. `smoke02`, `disk-fault`, `gui-fault` and the
three fault injections add hostile IPC/surface/disk and OOM/stack-overflow containment. No RWX mapping was introduced;
the SpiderMonkey JIT still uses separate writable and executable mappings. This is not browser-grade content isolation.

### Not run in Phase 2F

`visual`, `shots`, `perf`, `dnd`, `bootstress` and `stress` were not run. Their screenshots and timing behavior are not
claimed. The debug-128 smoke configuration remains the one known unexecuted/failed gate in the requested matrix.

## Phase 3A storage recovery and native Rust target boundary (14 November 2026)

No product source or boot image was changed in this checkpoint. The host had
**6.67 GiB free** on C:; a full Gecko/Rust build was not started. The supported
`cargo xtask prune --build-caches` dry run found 5.66 GiB of disposable Cargo
incremental caches and zero validation files eligible for removal. Applying it
freed those 5.66 GiB, leaving **11.94 GiB free**; validation evidence, Mozilla
and LLVM sources, persistent images and user changes were untouched. This is
still below a full Gecko build budget.

The native-target probe used Rust 1.99.1 (`58cf8f9c3`, 2026-10-13), a temporary
target JSON with `os=stoatos` and `llvm-target=x86_64-unknown-stoatos`, and the
existing `rt-rust` acceptance source. `cargo -Zbuild-std` selected Rust's
generic Unix PAL. The pinned `libc` crate then failed with:

```
error[E0432]: unresolved import `unistd`
  --> libc-0.2.189/src/new/mod.rs:255:17
```

An isolated local StoatOS type table copied the real layouts from
`userland/libc/include` (stat, dirent, pthread, signal, socket, stdio-related
types) and moved the failure into `std` proper. The result was 375 diagnostics,
including Linux-shaped `stat` fields, missing `AF_UNIX`/`SOL_SOCKET`/`O_CLOEXEC`
constants, missing `sockaddr_un`/`sockaddr_in6`/`sockaddr_storage`, and absent
`std::sys::pal::unix::platform` modules. This is a **native PAL blocked at the
upstream `libc`/`std` target-support boundary**, not a successful std build.

The probe target JSON, local `libc` fork and target directory were removed so
the tree remains at the verified Phase 2F baseline. Logs are retained at
`build/phase3a-native-std-probe.log` and `build/phase3a/libc-errors*.log`.
No SpiderMonkey, XPCOM, Gecko or StoatGlass test was run in Phase 3A; the last
executed results remain the Phase 2F matrix above.

## Phase 3B native Rust std (14 November 2026)

The native target now builds `core`, `alloc`, `panic_abort` and `std` from the
pinned Rust 1.99.1 source with `os=stoatos`, and the resulting program runs in
StoatOS without Linux platform identity.

| Check | Result | Evidence |
| --- | --- | --- |
| `cargo xtask rust-native --tcg --mem 1024` | **PASS**: two boots, all required guest markers, `target_os=stoatos=true` | `build/rust-native/boot1-serial.log`, `boot2-serial.log`, `result.txt` |
| Native threads/TLS | **GUEST-VERIFIED**: four threads + barrier + mutex == 4000; 4 TLS threads == 10 | boot 1 |
| Native ABI comparison | **GUEST-VERIFIED**: C `sizeof`/`offsetof` match Rust `size_of`/`offset_of!` for stat, dirent, pthread mutex/cond, sigaction, msghdr, sockaddr_in, timespec, iovec, pthread_t, sigset_t | boot 1 |
| Native filesystem | **GUEST-VERIFIED**: write/sync/read, metadata, directory create/read/rename/remove, seek | boot 1 |
| Native C and C++ interoperability | **GUEST-VERIFIED**: Rust->C, C++->Rust->C++ round trip; static C++ runtime link | boot 1 |
| Native TCP | **GUEST-VERIFIED**: host fixture accepted one connection, `ping`/`pong`; closed-port connect failed with `connection timed out` / `ErrorKind::TimedOut` | boot 1 |
| Native stress | **GUEST-VERIFIED**: 20 rounds of four threads, allocations, file create/remove and timed waits | boot 1 |
| Reboot persistence | **GUEST-VERIFIED**: `/home/rt-rust-persistent.txt` read on boot 2 after a hard stop | boot 2 |
| Linux-ABI Rust compatibility | **PASS**: 136/136 Firefox runtime checks, including `rust-four-threads-mutex`, filesystem, C FFI and exit | `build/phase3b/firefox-runtime-regression7.log` |
| C runtime | **PASS**: 63/63 checks over two boots | `build/phase3b/ctest-regression2.log` |
| SpiderMonkey | **PASS**: 26/26 JavaScript checks, two exit-0 launches | `build/phase3b/js-regression2.log` |

The pinned Mozilla Rust component `mp4parse 0.17.0` (the MP4 demuxer used by
Gecko) was also compiled for the native target with the same private sysroot and
patched libc. `build/phase3b/mp4parse-native10.log` records a successful
`cargo build --release --lib` of the genuine vendored source. This is
**COMPILED ONLY**; it was not guest-linked or run. The standalone check used a
temporary copy with dev-dependencies removed and default features enabled, not
a change to the Gecko checkout.

The Linux-ABI test exposed two existing runtime gaps needed by genuine Unix
Rust: `MAP_STACK` was rejected by the kernel, and pthread attributes reported a
zero guard size. Both are now implemented as real compatibility behavior (the
kernel treats `MAP_STACK` as an anonymous stack hint; pthread reports the
page-sized gap between thread stacks). These fixes do not change the native
target identity.

Not run in this phase: full Gecko, XPCOM, CSS/layout/paint, NSS, or a complete
Mozilla Rust crate graph. The host C: volume had about 8.0 GiB free after the
builds; a full Gecko tree still needs substantially more space.

## Phase 3C native Mozilla Rust integration (15 November 2026)

The real Mozilla `js/src/rust` library was rebuilt with the Phase 3B native
target and linked into the genuine SpiderMonkey shell. The interim Linux-ABI
archive is no longer selected by the verified link.

| Check | Result | Evidence |
| --- | --- | --- |
| `cargo xtask mozilla-native --tcg --mem 1024` | **PASS** | `build/phase3c-mozilla-native-final2.log` |
| Mozilla revision | `5836a062726f715fda621338a17b51aff30d0a8c` | gate 1 |
| Native `libjsrust.a` | **COMPILED + LINKED**: 9,869,394 bytes, SHA-256 `54adc866021ab5cb526df23aa08758fd5bf02921fe481db1ff8f0df13a8cd825`, `wasm_text_to_binary` present | `build/mozilla-native/libjsrust.a`, `libjsrust.sha256` |
| SpiderMonkey relink | `-ljsrust` selected the native archive; ELF64 `ET_EXEC`, base `0x400000`, page-aligned LOAD segments, 18,291,688 bytes | `build/mozilla-native/link.log`, `build/mozilla-native/js.sha256` |
| JavaScript/WebAssembly guest run | **GUEST-VERIFIED**: 26/26 checks, 0 failures, two sequential `exit0=true` launches | `build/js-shell/serial.log` |
| `cargo xtask lint` | **PASS**: formatting and Clippy clean on host, kernel and userspace targets | `build/phase3c-lint-final.log` |
| `cargo xtask cbuild` | **PASS**: host C runtime and C program build | `build/phase3c-cbuild.log` |
| `cargo xtask firefox-target` | **PASS**: 19/19 target checks, 0 failed | `build/phase3c-firefox-target2.log` |
| Additional Mozilla Rust components | `mp4parse 0.17.0` remains **COMPILED ONLY**; no new standalone component was guest-run | `build/phase3b/mp4parse-native10.log` |
| XPCOM | **BLOCKED** at a reproducible target: the available tree has `xpcom/`, but `xpcom/build/XPCOMInit.cpp` pulls `ipc/chromium`, chrome, docshell and `js/xpconnect/loader`, and the JS-only configure does not define an XPCOM target. No XPCOM object was claimed compiled or run | `build/ext/gecko-dev/xpcom/build/moz.build` |
| Gecko style/layout | **BLOCKED** for this checkout: `servo/components/style` is absent; no fake renderer was added | source inventory |

The Mozilla patch set was repaired so `0002` applies cleanly and records both
the controlled `js/src/rust` workspace and the shell's `LINK_FLAGS`. The
workflow regenerates the backend from that source; it also verifies that the
generated backend contains the base and segment flags before linking. An
earlier `config.status` invocation from the repository root created generated
backend files at the top level; those untracked duplicates were removed, and
the workflow now runs `config.status` with the object directory as its working
directory.

Not rerun in Phase 3C: the host test suite, the two-boot native Rust suite,
Firefox runtime/foundation, NSPR, C runtime, networking, release smoke, apps and
SDK. Their previous results remain the Phase 3B/2F evidence and are not claimed
as fresh Phase 3C results. Free space was approximately 9.8 GiB before and after
the targeted build.

## Phase 2 interrupt, resource and desktop validation (15 November 2026)

All runs below used the real built image on QEMU 11.1/OVMF with TCG on Windows
11. They are **guest evidence**, not physical-hardware validation. Commands and
logs are retained under `build/`; a later rerun does not make an older failure
pass, so the older history remains in the tree.

| Check | Result | Evidence |
| --- | --- | --- |
| `cargo xtask lint` | **PASS** after formatting the touched files | `build/phase2-lint4.log` |
| `cargo test --workspace --exclude stoat-kernel` | **PASS** | `build/phase2-hosttests.log` |
| `cargo check -p stoat-kernel` (base and `ioapic-intx-test`) | **PASS** | terminal runs after the final kernel edits |
| `cargo check -p stoat-client-apps` | **PASS** | terminal run after the final System-panel layout edit |
| `cargo xtask hardware --tcg --mem 512` | **PASS, 7/7 variants, 0 failures** | `build/phase2-hardware-full.log`, `build/validation/hardware/*/result.txt` |
| q35 IOAPIC INTx, 1 vCPU | **PASS, 19 checks** | GSI 23/vector `0x60`; `completion interrupt verified (1 so far)` |
| q35 IOAPIC INTx, 2 vCPUs exposed | **PASS, 19 checks** | same real completion; only the BSP runs |
| pc INTx fallback | **PASS, 19 checks** | IOAPIC attempts failed closed; PIIX PIC fallback verified |
| AHCI capability probe | **PASS** on q35 | mapped BAR5, read CAP/version/PI, no writes, `capability probe only` |
| `cargo xtask ux` | **PASS, 135/135, 0 failed** | `build/phase2-ux2.log`, `build/validation/debug-auto-512m-ux-disk128m-run11/serial.log`; preemption `worker-a=13 worker-b=6`, both preempted, sample too small for a fairness ratio |
| `cargo xtask productivity --tcg` | **PASS, 82/82, 0 failed** | `build/phase2-productivity3.log`, run12 screenshots `08-15-system-tab.png`, `08-16-system-scroll.png` |
| System panel visual inspection | **PASS for the checked 800 px panel** | kernel version/revision, RAM, boot, interrupts, network, PCI, storage and processor rows render; no ellipsis in the inspected values; longer rows are reachable by scrolling |
| `cargo xtask smoke --release --tcg --mem 128` | **PASS, 94/94** | `build/phase2-smoke-release128.log` |
| `cargo xtask smoke --tcg --mem 512` | **PASS, 94/94** | `build/phase2-smoke-debug512.log` |
| `cargo xtask smoke02 --tcg --mem 512` | **PASS, 150/150, 0 failed** | `build/phase2-smoke02b.log`; boot-one preemption 3/4 (small sample), boot-two 18/11 (fair) |
| `cargo xtask ctest --tcg --mem 512` | **PASS, 63/63, 0 failed** | `build/phase2-ctestb.log`; two boots, persistence verified |
| `cargo xtask apps --tcg --mem 512` | **PASS, 52/52, 0 failed** | `build/phase2-appsb.log`; install/update/refusal/reboot paths |
| `cargo xtask disk-fault --tcg --mem 512` | **PASS, 151/151, 0 failed** | `build/phase2-diskfault.log`; stalled disk detected, reset and retried, second boot persisted |
| `cargo xtask gui-fault --tcg --mem 512` | **PASS, 47/47, 0 failed** | `build/phase2-guifault.log`; malformed/foreign/crashing surface probes contained |
| `cargo xtask bootlimit --tcg` | **PASS, 7/7, 0 failed** | `build/phase2-bootlimit.log`; damaged initramfs member skipped honestly at 128 MiB |
| `cargo xtask interactions --tcg --mem 512` | **PASS, 114/114, 0 failed** | `build/phase2-interactions.log`; second boot and persistence passed |
| `cargo xtask diskfull --tcg --mem 512` | **PASS, 30/30, 0 failed** | `build/phase2-diskfull.log`; install refusal/recovery and second boot |
| `cargo xtask smoke --tcg --mem 128` (debug) | **BLOCKED: 1 check, 1 failed** | `build/phase2-smoke-debug128.log`; firmware starts but the kernel does not timestamp, the pre-existing debug 128 MiB legacy-desktop limit. Release 128 and debug 512 pass; this limitation is not claimed fixed |

The q35 INTx route is selected only by the test-only `ioapic-intx-test` feature;
the production image keeps MSI-X or the firmware-reported INTx line. The pc
variant is deliberately a fallback test: QEMU's PIIX3 did not deliver the root
complex INTx through the tested GSI candidates, so the driver restored the PIC
PIRQ routes and proved the completion there. This is honest fallback evidence,
not IOAPIC evidence for pc.

The older `build/validation/hardware/pc-ioapic-intx/` directory is retained as a
superseded experiment (1 failure) and is excluded from the 7/7 matrix result.

Known residual: the C console measurement in this run still records a
**40.931 ms** longest interrupt-off window for one 16 KiB ABI 1.0 write. That is
the pre-existing single large-write path documented in
[PERFORMANCE_0.7.md](PERFORMANCE_0.7.md) (previously about 39.5 ms), not a
regression introduced by the interrupt work. The four 16 KiB descriptor writes
in the same run stayed below 1 ms. It remains an open bounded-critical-section
problem; the phase did not hide it or weaken the measurement.

## 3.1 Phase 3 storage and xHCI gate (15 November 2026)

All runs used the real built image under QEMU 11.1/OVMF with TCG on Windows 11.
They are guest or host checks, **not physical-hardware validation**. No run used
a physical block device or issued a storage write command to AHCI/NVMe.

| Check | Result | Evidence |
| --- | --- | --- |
| `cargo xtask hardware --tcg --mem 512` | **PASS, 10/10 variants** | final-source run: `build/phase3-hardware-final.log`, `build/validation/hardware/summary.txt` |
| `q35-ahci-read` | **PASS, 27 checks** | fixed sectors 0/34 read through READ DMA EXT, three repeats, invalid/unaligned rejection, GPT/ESP; `build/validation/hardware/q35-ahci-read/serial.log` |
| `q35-nvme-read` | **PASS, 27 checks** | Identify Controller/Namespace, real PRP1 reads of sectors 0/34, three repeats without reset, invalid/unaligned rejection, GPT/ESP; `build/validation/hardware/q35-nvme-read/serial.log` |
| `q35-xhci` | **PASS, 24 checks** | controller reset, command/event rings, two ports reset, Enable Slot and Address Device; HID explicitly not started; `build/validation/hardware/q35-xhci/serial.log` |
| `q35-smp1`, `q35-smp4`, `pc-smp2`, `q35-gpt-target` | **PASS, 19/19/19/21 checks** | baseline ACPI/PCI/sysfs and read-only installer paths, including the new `/sys/block` and `/sys/usb` reads |
| `q35-ioapic-intx`, `q35-ioapic-intx-smp2`, `pc-intx-fallback` | **PASS, 21 checks each** | Phase 2 IOAPIC and PIC fallback paths unchanged; real virtio-blk completion still observed |
| `cargo xtask lint` | **PASS** | `build/phase3-lint-final.log`; formatting, default host crates, kernel, legacy desktop and userspace all clean |
| `cargo test --workspace --exclude stoat-kernel` | **PASS, 560 tests** | `build/phase3-hosttests.log` |
| `cargo xtask smoke --release --tcg --mem 128` | **PASS, 94/94** | final-source rerun: `build/phase3-smoke-release128-final.log`; legacy desktop and second boot |
| `cargo xtask smoke --tcg --mem 512` | **PASS, 94/94** | `build/phase3-smoke-debug512.log`; debug desktop and second boot |
| `cargo xtask smoke02 --tcg --mem 512` | **PASS, 150/150** | `build/phase3-smoke02.log`; full graphical session and persistence reboot |
| `cargo xtask ctest --tcg --mem 512` | **PASS, 63/63** | `build/phase3-ctest.log`; two boots, C programs and ports, hard-stop persistence |
| `cargo xtask apps --tcg --mem 512` | **PASS, 52/52** | `build/phase3-apps.log`; SDK install/update/refusal and persistence reboot |
| `cargo xtask interactions --tcg --mem 512` | **PASS, 114/114** | `build/phase3-interactions.log`; menus, selection, drag/drop, window controls, second boot |
| `cargo xtask ux --tcg --mem 512` | **PASS, 135/135** | `build/phase3-ux.log`; terminal, notes, files, window management, input and measured launch latency |
| `cargo xtask disk-fault --tcg --mem 512` | **PASS, 151/151** | `build/phase3-diskfault.log`; stalled-disk timeout, reset/retry and second-boot persistence |
| `cargo xtask gui-fault --tcg --mem 512` | **PASS, 47/47** | `build/phase3-guifault.log`; malformed/foreign/crashing surface probes contained |
| `cargo xtask bootlimit --tcg` | **PASS, 7/7** | `build/phase3-bootlimit.log`; damaged initramfs member skipped honestly at 128 MiB |
| `cargo xtask diskfull --tcg --mem 512` | **PASS, 30/30** | `build/phase3-diskfull.log`; install refusal/recovery and second boot |

Actual storage log excerpts:

```text
INFO  ahci: controller 0000:00:1f.2 BAR5=0x81084000 version=0x10000 cap=0xc0141f05 ports=0x3f; initialized (polling)
INFO  ahci: test head=[54, 49, 47, 45, 52, 41, 48, 43] sector0=true sector1=true repeat_reads=3 repeat_ok=true invalid_lba_rejected=true unaligned_rejected=true
INFO  nvme: namespace 1 ready: 2048 sectors, logical=512 read_only=true completion=polling
INFO  nvme: test head=[54, 49, 47, 45, 52, 4e, 56, 4d] sector0=true sector1=true repeat_reads=3 repeat_ok=true invalid_lba_rejected=true unaligned_rejected=true
INFO  xhci: port 5: connected speed=3 pls=7 reset_ok=true
INFO  xhci: device slot 1 addressed on port 5; HID transfers NOT STARTED
INFO  block: name=sata0 controller=ahci ... read_only=true flush=false state=ready-polling
INFO  block: name=nvme0n1 controller=nvme ... read_only=true flush=false state=ready-polling
INFO  block: name=STOATDATA controller=virtio-blk ... read_only=false flush=true state=mounted-cowfs
```

The AHCI and NVMe completion paths are polling with bounded wall-clock
deadlines. They do not claim interrupt completion, writes, flush, mount or
physical-hardware support. The AHCI fixture reports its known 512-byte physical
sector size; the NVMe namespace reports `physical_sector=0` (unknown) because
Identify Namespace does not supply a separate physical-sector value.
`/sys/usb` reports the xHCI ports and
`usb_hid=not_implemented`; PS/2 remains the desktop input path. The debug
128 MiB legacy-desktop limitation from Phase 2 is unchanged and was not rerun
here.

The smoke02 About window was inspected directly: the new **Storage** row shows
`1 block device(s), 0 read-only, 134217728 bytes total`, matching the fixture's
262144 sectors at 512 bytes. The screenshot is retained at
`build/validation/debug-tcg-512m-desktop02-disk128m-run81/screenshots/02-08-about.png`.
That fixture has only virtio-blk; the AHCI/NVMe row values are covered by
`/sys/block` and the hardware serial logs, not by this screenshot.

## Phase 4 — USB HID, storage reliability and desktop input (15 November 2026)

All runs below are QEMU 11.1/OVMF with TCG on Windows 11. The test image for
the USB variants is built with the `usb-input-test` feature, which skips PS/2
initialization. QMP input is routed to the USB keyboard attached to `video0`;
the USB mouse is selected with QMP/HMP `mouse_set`. Consequently a passing
keyboard or mouse assertion cannot come from the PS/2 fallback.

| Check | Result | Evidence |
| --- | --- | --- |
| `cargo xtask hardware --tcg --mem 512` | **PASS, 12/12 variants** | `build/validation/hardware/summary.txt`; includes the two new USB HID variants |
| `q35-usb-hid` | **PASS, 36/36** | real EP0 descriptor reads (device, configuration, HID report 63/52 bytes), boot keyboard `help` and `open about`, mouse Move/ButtonDown/ButtonUp/Scroll, WM focus change, QMP disconnect and port-7 reconnect; `build/validation/hardware/q35-usb-hid/serial.log`, `desktop-usb.png` |
| `q35-usb-hid-fs` | **PASS, 36/36** | same proof with full-speed USB 1.1 HID devices; max packet 8/4 and interval 10/10 |
| `q35-xhci` | **PASS, 25/25** | Phase 3 controller/Address Device path unchanged |
| `q35-ahci-read` | **PASS, 27/27** | repeated reads, invalid/unaligned rejection, GPT/ESP, read-only |
| `q35-nvme-read` | **PASS, 27/27** | repeated reads, invalid/unaligned rejection, GPT/ESP, read-only |
| `cargo xtask lint` | **PASS** | formatting, host crates, xtask, kernel, legacy desktop and userspace; `build/phase4-lint.log` equivalent terminal log |
| `cargo xtask test` | **PASS, 558 tests** | workspace host tests, 24 result groups |
| `cargo xtask build` / `--release` | **PASS** | debug and release `x86_64-unknown-none` kernels |
| `cargo xtask smoke` | **PASS, 94/94** | debug 512 MiB, legacy desktop, second boot |
| `cargo xtask smoke --release --mem 128` | **PASS, 94/94** | release 128 MiB legacy desktop; `build/validation/release-auto-128m-legacy-desktop-disk128m-run7` |
| `cargo xtask smoke02` | **PASS, 150/150** | isolated apps, clipboard, persistence reboot |
| `cargo xtask ux` | **PASS, 135/135** | terminal, notes, files, window management, input |
| `cargo xtask interactions` | **PASS, 114/114** | menus, selection, drag/drop, window controls |
| `cargo xtask apps` | **PASS, 52/52** | SDK install/update/refusal and persistence |
| `cargo xtask ctest` | **PASS, 63/63** | two boots, C runtime and persistence |
| `cargo xtask disk-fault` | **PASS, 151/151** | virtio-blk timeout/reset/retry and second-boot data |
| `cargo xtask gui-fault` | **PASS, 47/47 after one flake** | first run timed out waiting for the stress child window to attach; the clean rerun is `debug-auto-512m-gui-fault-disk128m-run10`. The failure is retained, not hidden |
| `cargo xtask bootlimit` | **PASS, 7/7** | damaged initramfs member skipped at 128 MiB |
| `cargo xtask diskfull` | **PASS, 30/30** | install refusal/recovery and reboot |

Representative Phase 4 serial evidence:

```text
INFO  xhci: controller 0000:00:04.0 BAR0=0xc000004000 ports=8 slots=64 ...; running
INFO  xhci: device slot=1 vendor=0627 product=0001 class=0 subclass=0 protocol=0 ep0_max_packet=64
INFO  xhci: configuration slot=1 value=1 interface=0 class=3 subclass=1 protocol=1 endpoints=1
INFO  xhci: HID report descriptor slot=1 interface=0 bytes=63 first=[05, 01, 09, 06, ...]
INFO  xhci: keyboard ready slot=1 port=5 vendor=0627 product=0001 interface=0 class=3 endpoint=0x81 dci=3 max_packet=8 interval=7 report=8
INFO  xhci: configuration slot=2 value=1 interface=0 class=3 subclass=1 protocol=2 endpoints=1
INFO  xhci: HID report descriptor slot=2 interface=0 bytes=52 first=[05, 01, 09, 02, ...]
INFO  xhci: mouse ready slot=2 port=6 vendor=0627 product=0001 interface=0 class=3 endpoint=0x81 dci=3 max_packet=4 interval=7 report=4
INFO  xhci: keyboard report modifiers=0x02 usages=[0b, 00, 00, 00, 00, 00]
INFO  user: stoat-terminal: terminal: exec: help
INFO  user: stoat-terminal: terminal: exec: open about
INFO  xhci: mouse event ButtonDown(Left) x=760 y=460 buttons=down
INFO  desktop: pointer button event ButtonDown(Left) at (760, 460)
INFO  wm: focus window 1
WARN  xhci: device disconnected slot=2 port=6; input released
INFO  xhci: mouse ready slot=2 port=7 vendor=0627 product=0001 ...
```

The final descriptor copies only the bytes reported by the transfer event and
zeroes the rest of the destination, so a truncated control-IN transfer cannot
expose stale DMA. Descriptor lengths, EP0 packet sizes, configuration totals and
interrupt packet sizes are bounded. A malformed or unsupported HID descriptor
is rejected; no synthetic report is manufactured.

Storage caveats: AHCI/NVMe remain read-only and polled. Their repeated-read and
invalid-request checks pass, but QEMU provides no AHCI/NVMe timeout-injection
fixture, so controller timeout recovery is **PARTIAL**, not claimed. The debug
128 MiB legacy-desktop limitation remains unchanged and was not retested.
Physical hardware remains **BLOCKED**.


## Audio output (AC'97 + recorded codec output)

`cargo xtask audiotest --tcg --mem 512` is the evidence for the audio path. It
builds an image whose startup program is the native `tone` player, attaches an
emulated AC'97 codec with a `wav` audio backend configured at the guest's own
format (`out.frequency=48000,out.channels=2,out.format=s16`), and has the
machine play one second of 440 Hz at 70 % volume. The recording is parsed and
measured on the host, so no check depends on a speaker or on the guest's own
claims.

```text
INFO  ac97: codec 0x83847600 at 0000:00:02.0 nam 0x6000 nabm 0x6400, master volume 0x0000, DMA 68 KiB
INFO  audio: AC'97 output ready: 48000 Hz, 2 channels, volume 70%, unmuted
INFO  sysfs: /sys/audio: 234 bytes readable
INFO  user: pid=7 tid=7 c-tone: tone: device 48000 Hz 2 ch, volume 70%
INFO  user: pid=7 tid=7 c-tone: tone: START 440 Hz for 48000 frames at 48000 Hz
INFO  ac97: playback started: 48000 Hz stereo s16, 32 of 32 descriptors of 2048 bytes (341 ms queued)
INFO  user: pid=7 tid=7 c-tone: tone: DONE frames=48000 waits=1
INFO  ac97: output idle: engine stopped after 157 chunks
INFO  user: pid=7 tid=7 c-tone: tone: STATUS played=80384 starved=32384 queued=0
```

Checks (18, all passing in `build/validation/phase21-hostile-post.log`): the codec
is found and unmuted, the bus-master engine starts, the Ring 3 program sees the
device, the program writes its full second without waiting on the ring
(`waits=1`), every frame it wrote reached the device, the engine never halted and
no FIFO error was reported, the recording is 48 kHz S16 stereo, and — the part
that matters for quality — the recording holds 47 975 frames of **continuous**
tone with **no gap of 5 ms or more** anywhere inside it, at rms 4019 of a
possible 8192 for 70 % gain, measuring 437.5 Hz for the requested 440 Hz (one
zero crossing of the 200 ms analysis window).

What this does and does not establish: the samples provably left the guest
through a real emulated codec — QEMU's WAV file is written by the audio backend
from what the codec rendered, not by the guest — and the userspace-to-device path
is exercised end to end. It does **not** establish physical-hardware behaviour,
capture, or any format other than 48 kHz S16 stereo. The AC'97 extended-rate
registers are written directly at the extended index, which the emulated codec
accepts; a physical codec normally expects the two-step `EAMC`/`EAD` protocol.
The starvation counter in the guest also counts the silence the device pads after
the program's last write, which is why continuity is measured from the recording
rather than from that counter. See [AUDIO.md](AUDIO.md).

The last two checks are adversarial: the same program drives `AUDIO_INFO`,
`AUDIO_WRITE` and `AUDIO_CONTROL` with wrong record lengths, a null pointer, an
unmapped user pointer, a kernel address, non-frame and oversized lengths and
out-of-range control values. Each call must be refused, the caller's guard bytes
must survive, and the device state must not move — which is how TIG-SEC-033 (a
refused control request that still applied its valid half) was reproduced before
its fix and is now covered.

## Boot memory at 128 MiB (Phase 21 re-measurement)

`cargo xtask bootlimit --tcg --mem 1024` pads the initramfs to a target size and
boots it at 128 MiB. With the Phase 20 kernel (boot ELF 3222 KiB) the old
3328 KiB budget panicked in Limine's high-memory allocator, and so did 3072 KiB;
2816 KiB boots. The build budget is now 2816 KiB and the gate proves it:

```text
[PASS] initramfs of 7600 KiB does not boot at 128 MiB - PANIC: High memory allocator: Out of memory
[PASS] the same 7600 KiB initramfs boots at 512 MiB (a memory-layout limit, not a damaged image)
[PASS] initramfs of 2816 KiB (the budget) boots at 128 MiB - the kernel started
[PASS] an image with a damaged compressed member still boots to the desktop at 128 MiB
checks=7 failures=0
```

Evidence: `build/validation/phase21b-bootlimit-2816.log` (pass),
`phase21b-bootlimit-3072.log` and `phase21b-bootlimit.log` (the failures that
established the boundary). The budget depends on the kernel ELF size; see
TIG-SEC-038 in [SECURITY_AUDIT.md](SECURITY_AUDIT.md) and
[BOOT_MEMORY.md](BOOT_MEMORY.md).

## Phase 22 — interrupt verification, cross-CPU COW and containment (18 November 2026)

All QEMU suites ran serially on the same tree. The SMP/INTx results are from
three independent runs (two batches plus the hardware gate).

| Suite | Result |
| --- | --- |
| `cargo xtask smp --tcg --mem 512` (6 SMP variants) | **6/6** in each of two batches, 0 failures |
| `cargo xtask hardware --tcg --mem 1024` (14 variants) | **14/14 variants**; `q35-ioapic-intx-smp2` 23/23, `q35-smp2-user` and `q35-smp4-user` 26/26 |
| `cargo xtask smoke02 --tcg --mem 1024` | **150/150** (two boots, persistent disk) |
| `cargo xtask interactions --tcg --mem 1024` | **114/114** |
| `cargo xtask ux --tcg --mem 1024` | **135/135** |
| `cargo xtask apps --tcg --mem 1024` | **52/52** (large-payload build, see below) |
| `cargo xtask gui-fault --tcg --mem 1024` | **47/47** |
| `cargo xtask disk-fault --tcg --mem 1024` | **151/151** |
| `cargo xtask ctest --tcg --mem 1024` | **63/63** (large-payload build, see below) |
| `cargo xtask audiotest --tcg --mem 512` | **19/19**, `waits=1` |
| `cargo xtask nettest` / `dnstest` | **8/8** / **29/29** |
| `cargo xtask bootlimit --tcg --mem 1024` | **7/7** on the final build |
| 256 MiB standard boot | **20/20** |

### TIG-SEC-037 — the INTx check no longer races the poller

The boot verification now waits on `COMPLETED_IN_IRQ` alone and collects the
request afterwards. The decisive line is reproduced in every run:

```text
virtio-blk: completion interrupt verified (1 so far, polled_during_verify=0)
```

Before the fix the same predicate required the interrupt handler to reap the
request, which the boot-time polling `wait()` can do first; the original two
batch failures are in `phase21b-smp.log` / `phase21b-smp-rerun.log`, and the
fixed runs are `phase22-smp-a.log`, `phase22-smp-b.log` and
`build/validation/hardware/`. A candidate IOAPIC route that works now logs
`completion interrupt verified through an IOAPIC route candidate` instead of a
line the harness scored as a failure. No timeout, route set or harness
assertion was changed.

### TIG-SEC-039 — placement requires the trusted unpinned property

`THREAD_CREATE` and the COW `fork` placement now require both the trusted task
name *and* `pinned_cpu.is_none()`, which only `spawn_path` grants to
`/bin/smp-test.elf`, `/bin/smp-mem-test.elf` and `/bin/smp-exit-test.elf`.
A user process named `smp-mem-test` stays pinned to CPU 0 with its threads.
The legitimate workload still places threads and the COW child on the other
CPUs (`distinct_cpus=4` on four vCPUs; `child_cpu=0` from `parent_cpu=1`).

### TIG-SEC-002 — cross-CPU COW fixture and its negative control

`smp-mem-test` forks from its single-threaded leader after the allocator
threads join, eight times, with fresh pipes. The parent and child write the
same inherited page on different CPUs; the child reports its CPU and bytes
over a pipe; neither side may observe the other's write. Positive result:

```text
smp-mem-test: COW PASS rounds=8 cross_cpu=8 failures=0 parent_cpu=1 child_cpu=0
```

Negative control (`phase22-cow-negative-serial.log`): a disposable kernel with
`mark_cow_tree` leaving the page writable kept the COW bookkeeping bit for a
balanced teardown. The child's first stack write corrupted the parent's stack;
the parent printed `userspace panic` and exited 101, the fixture did not report
PASS and the variant failed. The correct kernel passed. The edit was reverted
(`kernel/src/memory/user.rs` has no diff). TIG-SEC-002 remains open for
file-backed invalidation, shared-memory detachment, lazy completion and
concurrent teardown.

### Large-payload builds (ctest, apps)

Both images are above the 2816 KiB module budget re-measured in `975d8e9` for
the 2586 KiB product image: ctest is 3322 KiB (Phase 21's own ctest used
3320 KiB at 1024 MiB) and apps 3282 KiB. The 128 MiB guard therefore stops the
build before boot. Both suites run at 1024 MiB, where that limit does not
apply; for validation only, their existing `LARGE_PAYLOAD_OK` override was set
in a disposable edit and reverted before commit. The guard constants were not
changed. This is a pre-existing budget-policy mismatch, not a Phase 22
regression.

### Not verified in this phase

- Physical hardware (all runs are QEMU/TCG).
- ctest/apps at 128 MiB: their images exceed the module guard and were run at
  1024 MiB only.
- Concurrent audio writers (the mixer has one shared stream and serialises
  writers; see the audit).
- The remaining TIG-SEC-002 cases and the historical SMP corruption.
- `cargo xtask lint` (fmt check plus clippy `-D warnings` for the kernel and
  userspace targets) and `cargo test --workspace --exclude stoat-kernel` pass.

## Phase 23 native platform expansion (18 November 2026)

QEMU 11.1 with OVMF on Windows 11, TCG, serial console captured. Runs were
serial; every failure below is retained rather than overwritten.

| Check | Result | Evidence |
| --- | --- | --- |
| `cargo xtask ctest --tcg --mem 1024` | **PASS**, 65/65 checks, two boots | `build/validation/phase23-ctest-final2.log`, `build/ctest/boot1-serial.log`, `build/ctest/boot2-serial.log` |
| `mremaptest` | **PASS**: grow in place, shrink, move preserves bytes, `MREMAP_FIXED`, refusal without `MAYMOVE`, shared mapping refused, failed call leaves the original mapping intact, `munmap` of the result | `build/ctest/boot1-serial.log` |
| `timerfdtest` | **PASS**: one-shot and periodic expiry, accumulating reads, `TFD_NONBLOCK`/`EAGAIN`, absolute deadline, `POLLIN` and `epoll` readiness. The epoll step re-arms the timer, sleeps, and is woken by the deadline (62 ms wait, result 1) instead of its 500 ms timeout | `build/ctest/boot1-serial.log` |
| `cargo xtask firefox-runtime --tcg --mem 1024` | **PASS**, 144 checks, 0 failures | `build/validation/phase23-runtime.log`, `build/firefox-runtime/serial.log` |
| libpng port | **PASS**, 8 `png-*` checks, `c-rt-png.elf` 144,360 bytes, built from unmodified `build/ext/firefox-52.9.0esr/media/libpng` | `build/firefox-runtime/serial.log`; provenance in `userland/ports/libpng/README.md` |
| `cargo xtask bootlimit --tcg` | **PASS**, 7/7: product initramfs 2587 KiB boots at 128 MiB, 2816 KiB budget boots, 7600 KiB does not and the same image boots at 512 MiB, damaged member skipped | `build/validation/phase23-bootlimit.log` |
| `cargo xtask lint` | **PASS**: formatting, host crates, kernel, legacy desktop, userspace; Clippy `-D warnings` clean | `build/validation/phase23-lint.log` |
| `cargo test --workspace --exclude stoat-kernel` | **PASS**: 26 host test binaries, 0 failures | `build/validation/phase23-host-tests.log` |
| `cargo xtask smoke02 --tcg --mem 1024` | **PASS**, 150 checks, 0 failed, two boots (desktop, GUI, persistence and the full regression set) | `build/validation/phase23-smoke02.log`; run `debug-tcg-1024m-desktop02-disk128m-run24` |
| Previous failed C gates | Retained under `build/ctest-failed-1795031385`, `-1795031589`, `-1795031834`, `-1795032157`, `-1795032334`, `-1795032474`. Two real defects were found, not test weakness: a blocking timer read left its deadline in `net_deadline`, so the next `epoll_wait` believed its timeout had already expired; and a timer expiry did not wake a sleeping readiness wait. The fix advances timers once per scheduler turn and wakes readiness sleepers on an actual new expiration, clearing the read deadline when the read completes. The unmodified `epoll_result == 1` and 5 ms minimum-wait assertions then passed | those directories |

The C-test initramfs is 3345 KiB. It is declared a large validation fixture
(`LARGE_PAYLOAD_OK` in `xtask/src/ctest.rs`) and booted at 1024 MiB; the 128 MiB
product budget is unchanged and was re-measured by `bootlimit`.

## Phase 24 native process execution (18 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, serial captured. Runs were serial. Every first
failure is retained; no assertion was loosened to make a run pass.

| Check | Result | Evidence |
| --- | --- | --- |
| `cargo xtask ctest --tcg --mem 1024` | **PASS**, 65/65 checks, two boots | `build/validation/phase24-ctest-final2.log`, `build/ctest/boot1-serial.log`, `build/ctest/boot2-serial.log` |
| `execve` guest check | **PASS**: image replacement, PID preservation, argv/environment, empty `argv` (`argc=0`), pipe/eventfd/timerfd/socket inheritance, `FD_CLOEXEC`, failed-exec memory and descriptor preservation, 12 malformed ELF images, raw `EFAULT`/`EINVAL`/`E2BIG`/`EISDIR`, four concurrent children reaped by PID, 96 exec/failed-exec rounds with frames returned | `build/ctest/boot1-serial.log` (`ctest: PASS execve`) |
| `exec-launcher` guest check | **PASS**: `execrun` forks, execs a different image with forwarded argv/environment, waits, forwards status 9, and reports a missing program as 127 | `build/ctest/boot1-serial.log` (`ctest: PASS exec-launcher`) |
| `exec-threads` guest check | **PASS**: exec in a process with a live sibling is refused `EAGAIN`; memory, the sibling thread and its pipe are intact and joinable | `build/ctest/boot1-serial.log` (`ctest: PASS exec-threads`) |
| `exec-ipc` guest check | **PASS**: 8 structured round trips between the parent and a genuine image launched by `fork`+`execve`, over a socketpair inherited as descriptor 3; child exits 7 and is reaped | `build/ctest/boot1-serial.log` (`ctest: PASS exec-ipc`) |
| `orphan-exec` guest check | **PASS**: the parent exits first; the reparented child still execs `/bin/c-hello.elf` and its output is captured | `build/ctest/boot1-serial.log` |
| `cargo xtask firefox-runtime --tcg --mem 1024` | **PASS**, 144 checks, 0 failures | `build/validation/phase24-runtime.log`, `build/firefox-runtime/serial.log` |
| `cargo xtask smoke02 --tcg --mem 1024` | **PASS**, 150 checks, 0 failed, two boots | `build/validation/phase24-smoke02.log` |
| `cargo xtask apps --tcg --mem 512` | **PASS**, 53 checks, 0 failed; includes "the Terminal launches a child through fork+exec" | `build/validation/phase24-apps3.log` |
| `cargo xtask interactions --tcg --mem 1024` | **PASS**, 114 checks, 0 failed | `build/validation/phase24-interactions.log` |
| `cargo xtask ux --tcg --mem 1024` | **PASS**, 135 checks, 0 failed | `build/validation/phase24-ux.log` |
| `cargo xtask gui-fault --tcg --mem 1024` | **PASS**, 47 checks, 0 failed | `build/validation/phase24-gui-fault.log` |
| `cargo xtask audiotest --tcg --mem 1024` | **PASS**, 19 checks, 0 failures; recorded 437.5 Hz for the requested 440 Hz | `build/validation/phase24-audiotest.log` |
| `cargo xtask nettest --tcg --mem 512` | **PASS**, 8/8: ICMP, UDP, TCP/HTTP, host resolver, malformed RECVFROM2 record | `build/validation/phase24-nettest.log` |
| `cargo xtask dnstest --tcg --mem 512` | **PASS**, 29/29: all 12 scripted names, retries, cache, bounded `ETIMEDOUT`, fixture-side query counts | `build/validation/phase24-dnstest-512.log` |
| `cargo xtask dnstest --tcg` (128 MiB) | **FAIL**: 28/29. Limine prints `PANIC: High memory allocator: Out of memory` loading the initramfs before kernel entry, so the guest prints nothing. Reproduced twice (`phase24-dnstest.log`, `phase24-dnstest-128b.log`); VGA capture `build/validation/dns-screen.png`. The 128 MiB + virtio-net + 16 MiB data disk hole is now smaller than the 5845 KiB payload (Phase 22: 5820 KiB fit). The product boot path at 128 MiB still passes `bootlimit`; this fixture should be run at 512 MiB until the payload margin is recovered. | `phase24-dnstest-128b.log` |
| `cargo xtask bootlimit --tcg` | **PASS**, 7/7: product initramfs 2599 KiB boots at 128 MiB, the 2816 KiB budget boots, 7600 KiB does not and boots at 512 MiB, damaged member skipped | `build/validation/phase24-bootlimit.log` |
| `cargo xtask lint` | **PASS**: formatting, host crates, kernel, legacy desktop, userspace; Clippy `-D warnings` clean | `build/validation/phase24-lint.log` |
| `cargo test --workspace --exclude stoat-kernel` | **PASS**, 0 failures | `build/validation/phase24-host-tests.log` |

### First failures and fixes

* `build/ctest-failed-1795036220`: the malformed-image fixture mutated program
  header 0, which is `PT_PHDR` in the real `c-hello.elf`; those mutations left a
  valid image and one "malformed" child actually ran. `orphantest` also passed a
  bare `argv[0]`, so the expected output did not match. Fixed by locating the
  first `PT_LOAD` header, appending a real `PT_INTERP` header, and passing the
  executable path as `argv[0]`.
* `build/ctest-failed-1795036646`: `execipc` duplicated its socket end onto
  descriptor 3, then closed the original `pair[0]`; when `socketpair` had returned
  descriptor 3 for that other end, the close destroyed the copy. Fixed by not
  closing a descriptor that `dup2` had just replaced.

### What was not verified in this phase

* `PT_INTERP`/shebang execution: always refused. Dynamically linked executables
  run only through their in-process loader, never through a kernel interpreter.
* `fexecve`, `posix_spawn` PATH search (`posix_spawnp` currently aliases
  `posix_spawn`), and `system`/`popen`.
* exec from a process with live sibling threads: refused `EAGAIN`, not
  implemented; no silent thread destruction.
* Shared-memory descriptors across exec are not separately asserted; the
  descriptor path is the tested pipe/eventfd/timerfd/socket path, and `ff-ipc`
  covers shared memory between SPAWNV processes.
* Physical hardware, general SMP correctness, the remaining TIG-SEC-002 cases
  and any Gecko/NSS/Necko/XPCOM execution.

The apps image is 3295 KiB and is a documented large validation fixture, not the
product image. Its run used the temporary `LARGE_PAYLOAD_OK` override that prior
phases used, and the override was reverted before commit. The product budget was
not changed.

## Phase 28 native typography (19 November 2026)

Real FreeType 2.7.1 and HarfBuzz 1.4.1 (with UCDN) now shape and rasterize text
in a native Ring 3 StoatGlass window. The evidence is the **Stoat Type** C app,
not a host rendering or a bitmap-font mock. Details and limits are in
[TYPOGRAPHY.md](TYPOGRAPHY.md); the Firefox matrix row is updated in
[FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md).

| Gate | Result | Evidence |
| --- | --- | --- |
| `typography --tcg --mem 1024` | **PASS, 26/26** | 18 guest checks + 8 harness checks (5 framebuffer, 3 log/summary); `build/typography/` |
| `notes-text --tcg --mem 1024` | **PASS, 11/11** | 1024 MiB shaped Notes fixture; engine/version, VFS font+document, 67 shaped glyphs, 27 FreeType misses, Notes raised above Terminal, 51 text rows; `build/notes-text/` |
| `ctest --tcg --mem 1024` | **PASS, 67/67** | two boots; `build/ctest/` |
| `firefox-foundation --tcg --mem 1024` | **PASS, 24/24** | `build/firefox-foundation/` |
| `firefox-runtime --tcg --mem 1024` | **PASS, 144/144** | `build/firefox-runtime/` |
| `smoke02 --tcg --mem 1024` | **PASS, 150/150** | two boots and persistence |
| `apps --tcg --mem 1024` | **PASS, 53/53** | SDK install/launch/update/reboot |
| `ux --tcg --mem 1024` | **PASS, 135/135** | desktop/terminal/notes/window input |
| `interactions --tcg --mem 1024` | **PASS, 114/114** | menus, selection, drag/drop, window controls |
| `gui-fault --tcg --mem 1024` | **PASS, 47/47** | attach-failure cleanup |
| `bootlimit` | **PASS, 7/7** | 128 MiB product boot, 2799 KiB budget, damaged member |
| `cargo xtask lint` | **PASS** | formatting, host crates, kernel, legacy desktop, userspace |
| `cargo xtask test` | **PASS, 607 tests / 24 result groups** | host workspace |

### First failures and fixes

* The first boot panicked in `spawn_path` with `invalid ELF64 executable`:
  `fontdemo` asked for a 1024 KiB stack and `stoat-elf` caps user stacks at
  512 KiB. The demo now uses the maximum supported 512 KiB, and `elf-inspect`
  reports out-of-range GNU_STACK requests instead of calling them loadable.
* The first successful boot showed an empty client surface: the startup app's
  present ran at 1.433 s while the desktop attached the window at 1.475 s. The
  demo now repaints after attachment. The 660 px client was also clamped to the
  work area and resized to 645 px, so the post-attach present returned `EINVAL`;
  the demo now uses a 960×600 client that fits.
* The gate parsed the kernel logger's `fontdemo:` prefix as the program's own
  line, so every guest PASS looked like a FAIL. It now uses the last occurrence.
  Its text checks also required near-white pixels anywhere on the desktop and
  passed on chrome; they now count light and accent pixels inside the client
  rectangle (7,293 and 2,596 pixels on the final run).
* Four shaping assertions were test-expectation errors, confirmed with a current
  HarfBuzz host build and the font tables: Noto Naskh's lam-alef `rlig` is a
  two-glyph contextual pair (checked against `-rlig`), Inter composes `e+acute`
  via `ccmp`, `q+acute` is the mark-positioning case, and `dlig` maps `!?` to
  U+203D, not `!` alone.
* The first shaped Notes boot panicked with `invalid ELF64 executable`. The
  packaged bytes matched the built ELF exactly, but the guest parser rejected
  the writable LOAD segment: orphan `.gcc_except_table.*` sections from the C++
  archives landed after `.rodata`, so `.tdata` began at `0x548c00`, only
  64-byte aligned. `userspace/linker.ld` now page-aligns `.tdata` and discards
  the LSDA tables with `.eh_frame*` (already discarded). `elf-inspect` called
  the image loadable because it reports the raw segment table; the kernel's
  stricter page-alignment rule is the contract. Both the shaped fixture and
  the 26/26 typography gate pass after the fix.
* The Notes capture originally showed the desktop Terminal on top and the pixel
  checks counted Terminal text. The gate now raises Notes with an absolute
  title-bar click and asserts it was the last focused window before capturing.
  The light-pixel threshold was also lowered to 60 core pixels for 13 px
  anti-aliased glyphs; the independent 51-row ink check prevents a single
  bright artifact from passing.
* The generic C-program builder tried to compile `fontdemo.c` and later
  `stoat_text.c` without the FreeType/HarfBuzz include paths, breaking `ctest`.
  Both are now excluded there and built only by their port functions in
  `cports`; `ctest` passes 67/67.

### Not verified in this phase

* Bidi paragraph reordering, line breaking, grapheme clusters, justification,
  per-cluster fallback, fontconfig matching, variable/color fonts and WOFF.
* ICU, Gecko/Firefox execution, platform font enumeration or a Gecko graphics
  adapter.
* Shipping the shaped path in the product image or the release product gate.
  Product Notes still uses the `fontdue` bitmap path; `stoat-notes-text` is a
  feature-gated 1024 MiB fixture. The release product rebuild is also blocked by
  a pre-existing `stoat-terminal` size check (385 KiB against 380 KiB), which is
  unrelated to the shaped feature and was not raised.
* Per-cluster font fallback, bidi reordering and a shared text service for other
  Rust apps.
* Host-side sanitizer fuzzing of FreeType/HarfBuzz; the guest mutations are
  deterministic negative tests, not coverage-guided fuzzing.
* Physical hardware, general SMP and the remaining TIG-SEC-002 cases. CPU-0
  containment is unchanged.

## Phase 30 Mozilla NSPR execution and packaged Notes (20 November 2026)

Phase 30's acceptance is Mozilla's own code running in the guest, not a host
build. The port is documented in [NSPR.md](NSPR.md); this section records how it
was proved.

### NSPR 4.35 guest execution

`cargo xtask nspr --tcg --mem 512` builds the 71-object `libnspr4.a` from the
SHA-256-verified upstream tarball, boots a 512 MiB validation image with two
NSPR programs and two host fixtures, and requires both guest summaries to be
`fail=0`.

| Result | Evidence |
| --- | --- |
| `nspr: SUMMARY pass=64 fail=0` | `build/nspr/serial.log`, `build/nspr/result.txt` |
| `nsprmoz: SUMMARY pass=18 fail=0` | same, from the integrated application started by `fork`/`execve`/`waitpid` |
| 3 host HTTP requests served | fixture counter recorded in `result.txt` |
| kernel log `process: exit pid=16 c-nsprmoz status=0` | serial log |

The unit test covers runtime init and version, system name and architecture,
page size and processor count, monotonic time, `PR_Sleep`, `PR_Poll` timeouts,
alarms (create, arm, fire, cancel, destroy), locks, four concurrent and forty
reused threads, thread-private storage, condvars with signal and with timeout,
file open/write/seek/read/close/stat/delete, pipes and poll readability, error
mapping, `PR_Malloc` round trips, TCP connect/send/receive/close, nonblocking
connect with `PR_Poll` and `PR_ConnectContinue`, a refused connection, listener
bind/listen/sockname and a nonblocking accept on an empty backlog, UDP echo with
peer verification, DNS resolution and enumeration, descriptor exhaustion and
recovery, and thread exhaustion, shutdown and recovery.

The integrated program (`userland/ports/nspr/nsprmoz.c`) reads
`/usr/share/stoat/nspr-mozilla.conf`, starts a worker that writes its own file,
waits on a condvar with a timeout, connects to the host, exchanges an HTTP
request and response, joins the worker, writes a report file, seeks and reads it
back, and exits with `PR_ProcessExit`.

### Shaped Notes package acceptance

`cargo xtask notes-package --tcg --mem 1024` installs the real 1 941 KiB
`stoat.notes.text-1.0.0.sapp` with the package manager, launches it by name,
opens the package's own `share/typography.txt`, lays it out with ICU bidi and
the package's font faces, edits with undo and redo, saves 413 bytes into the
package directory, closes, restarts, reopens the saved document byte-for-byte,
and uninstalls. **29 checks, 0 failed.** The check that the window was really
drawn compares framebuffer pixels (139 231 changed) and the harness writes four
screenshots to `build/notes-package/screenshots/`.

### First failures and fixes

1. **`PR_Connect` failed with `PR_INVALID_ARGUMENT_ERROR` (-5987).** NSPR's
   `_MD_unix_get_nonblocking_connect_error` reads `getsockopt(SO_ERROR)` after a
   connect completes. StoatOS had no `GETSOCKOPT`, and the libc returned
   `ENOPROTOOPT`, which NSPR translated into an invalid argument. ABI 1.19 adds
   call 127 with `SO_ERROR` (report and clear) and feature bit 28.
2. **The new call still failed with `PR_NOT_IMPLEMENTED_ERROR` (-5992).** The
   ABI crate and libc had it, but `process.rs` did not route 127 to the socket
   dispatcher, so the kernel returned the unknown-call error. Routing it fixed
   the blocking connect and `PR_ConnectContinue` together.
3. **`PR_SendTo` failed with `PR_NOT_CONNECTED_ERROR` (-5978).** POSIX assigns an
   ephemeral port to the first datagram from an unbound UDP socket; the kernel
   required an explicit `bind` and returned `ENOTCONN`. `net::udp_send` now
   binds the smoltcp socket implicitly.
4. **`tcp-nonblocking-exchange` failed with `sent=74 got=-1` while the fixture
   had served three requests.** NSPR reports `PR_WOULD_BLOCK_ERROR` immediately
   on a nonblocking descriptor instead of waiting out the timeout, so the check
   now polls for readability first — the real API contract, not a relaxed test.
5. **`ctest` failed to compile `userland/programs/stoat_text_test.c`**
   (`stoat_text.h` not found). It is the typography gate's program and needs the
   text port's include path; the generic C builder now excludes it, exactly as
   it already excluded `fontdemo` and `stoat_text`.

### New native interfaces

| Interface | Change | Verified by |
| --- | --- | --- |
| `GETSOCKOPT` (ABI 1.19, call 127) | `SO_ERROR` reports and clears the pending socket error; any other option is `EOPNOTSUPP` | NSPR blocking connect, nonblocking connect, refused connect |
| UDP implicit bind | `sendto` on an unbound datagram socket assigns an ephemeral port | NSPR UDP echo round trip |

### Not verified in this phase

* No accepted TCP connection: the fixture has no inbound host path, so
  `PR_Accept` is verified only for the empty-backlog case. A blocking accept is
  not claimed because `poll` reports an idle listener readable.
* NSS, XPCOM, Gecko and Firefox execution. NSPR is their prerequisite, not their
  equivalent, and no stub was added to suggest otherwise.
* `PR_Shm*`, `PR_LoadLibrary`, IPv6, layered I/O, thread pools and
  `PR_CreateProcess` are built but unexercised or unsupported as listed in
  `docs/NSPR.md`.
* Physical hardware, general SMP and TIG-SEC-002; CPU-0 containment is
  unchanged, and NSPR runs unprivileged with no new capability.

### Final-tree gates

| Gate | Result |
| --- | --- |
| `cargo xtask lint` | clean |
| `cargo test --workspace --exclude stoat-kernel` | 609 passed |
| `cargo xtask ctest --tcg --mem 1024` | 67/67, two boots |
| `cargo xtask firefox-foundation --tcg --mem 1024` | 24/24 |
| `cargo xtask firefox-runtime --tcg --mem 1024` | 144/144 |
| `cargo xtask typography --tcg --mem 1024` | 26/26 |
| `cargo xtask notes-text --tcg --mem 1024` | 14/14 |
| `cargo xtask text-package` | 1 941 KiB, 4 files |
| `cargo xtask bootlimit --tcg` | 7/7; product initramfs 2 605 KiB, payload 5 863 KiB, 128 MiB boot |
| `cargo xtask smoke02 --tcg --mem 1024` | 150/150 |
| `cargo xtask apps --tcg --mem 1024` | 53/53 |
| `cargo xtask gui-fault --tcg --mem 1024` | 47/47 |
| `cargo xtask nettest --tcg --mem 1024` | 8/8, host request received |
| `cargo xtask dnstest --tcg --mem 1024` | 29/29 |
| `cargo xtask nspr --tcg --mem 512` | 64/64 + 18/18 |
| `cargo xtask notes-package --tcg --mem 1024` | 29/29 |

The `ctest` rerun followed the `stoat_text_test.c` build fix, and the second
rerun followed the C runner's ABI and NSPR-summary expectations. Earlier failing
logs are retained under `build/ctest-failed-*/`. `interactions`, `ux`,
`audiotest`, `hardware`, `smp` and `disk-fault` were not rerun.

## Phase 31 Mozilla NSS and TCP listener (20 November 2026)

| Gate | Result | Evidence |
| --- | --- | --- |
| `cargo xtask lint` | clean | `build/phase31/lint.log` |
| `cargo test --workspace --exclude stoat-kernel` | 609 passed, 0 failed | `build/phase31/host-tests.log` |
| `cargo xtask ctest --tcg --mem 1024` | 67/67, two boots | `build/phase31/ctest.log` |
| `cargo xtask nspr --tcg --mem 512` | `pass=64 fail=0` + `pass=18 fail=0`, 3 host requests | `build/phase31/nspr.log` |
| `cargo xtask nettest --tcg --mem 512` | 8/8 | `build/phase31/nettest.log` |
| `cargo xtask dnstest --tcg --mem 512` | 29/29 | `build/phase31/dnstest.log` |
| `cargo xtask listentest --tcg --mem 512` | 14/14: idle listener not readable, `EAGAIN`, blocking accept of a host connection, four pending, fifth dropped on overflow, later accept still works | `build/phase31/listentest.log`, `build/listentest/` |
| `cargo xtask nss --tcg --mem 512` | 33 checks, `SUMMARY fail=0` | `build/nss/serial.log`, `build/nss/result.txt` |
| `STOATOS_QEMU_CPU=max cargo xtask nss --tcg --mem 512` | 33 checks, `fail=0`; entropy report `strong`, 4352 bits, 64 RDRAND words | `build/nss/` (rerun overwrites the default-CPU log) |
| `cargo xtask firefox-foundation --tcg --mem 1024` | 24/24 | `build/phase31/ff-foundation.log` |
| `cargo xtask firefox-runtime --tcg --mem 1024` | 144/144 | `build/phase31/ff-runtime.log` |
| `cargo xtask smoke02 --tcg --mem 1024` | 150/150 | `build/phase31/smoke02.log` |
| `cargo xtask bootlimit --tcg` | 7/7; product initramfs 2 605 KiB, payload 5 867 KiB, 128 MiB boot | `build/phase31/bootlimit.log` |

The listener change is confined to TCP readiness and the accept queue; the
NSS work is a separate static validation image. `apps`, `typography`,
`notes-text`, `notes-package`, `gui-fault`, `interactions`, `ux`, `audiotest`,
`hardware`, `smp` and `disk-fault` were not rerun: the changed paths are the
socket layer and the Mozilla port, which `nettest`, `dnstest`, `listentest`,
`nspr` and `smoke02` exercise, and no interrupt, scheduler or packaging path
was modified. The committed kernel change was also compiled on its own (without
the pre-existing uncommitted socket-allocation hunks) before commit.

## Phase 41 XPCOM string layer (23 November 2026)

Reset baseline: GitHub `origin/main` at `d16b3b3`. Gecko checkout pinned at
`5836a062726f715fda621338a17b51aff30d0a8c` (2025-07-08).

| Gate | Result | Evidence |
| --- | --- | --- |
| `cargo xtask xpcom-string --tcg --mem 512` | **21/21 guest checks, 0 failures**, `done=true`, totals matched, no kernel exception | `build/xpcom-string/serial.log`, `build/xpcom-string/result.txt` |
| Source compile | 28 C++ objects: 13 `xpcom/string` units (including `RustStringAPI.cpp`), `nsTArray.cpp`, `nsCRTGlue.cpp`, `mfbt/Assertions.cpp`, six double-conversion formatting units, three mozalloc units, `mozglue/misc/Printf.cpp`, the test and the OOM hook | `build/xpcom-string/logs/` |
| Rust `nsstring` bridge | `libstoat_nsstring.a`, 4 575 762 bytes (`sha256 3f74ae625fcd4f0aa8c556e9863ebfd3e2862e39516b5a9988a5d0b83216370b`); the linked test resolves `nsstring_fallible_append_utf8_impl` and `nsstring_fallible_append_latin1_impl` from it through `NS_ConvertUTF8toUTF16`/`NS_ConvertASCIItoUTF16`; built with `target_os=stoatos` std and vendored `encoding_rs 0.8.35`/`bitflags 2.9.0` | `build/xpcom-string/logs/nsstring.log`, `build/xpcom-string/serial.log` |
| `cargo xtask ctest --tcg --mem 512` | 67/67, two boots, persistence intact after the libc `memalign` addition | `build/phase41-ctest-review.log`, `build/ctest/boot1-serial.log`, `build/ctest/boot2-serial.log` |
| Link | static x86-64 ELF, 863 208 bytes (`sha256 129a007a8e49680fd3ce4131930e753cde683a3b700efc4e9a92b4aa8c6299d7`), base `0x400000`, page-aligned LOAD segments | `build/xpcom-string/logs/link.log`, `build/xpcom-string/xpcom-string-test.elf` |

The guest checks cover: literal assign/append/truncate, `AppendInt` decimal and
hex, UTF-8→UTF-16 BMP and astral (surrogate pair), UTF-16→UTF-8 astral and
mixed, UTF-8 round trip, U+FFFD replacement for invalid and truncated UTF-8,
`AppendUTF16toUTF8`, `nsTextFormatter` (`%s`/`%d`/`%.2f`, `%04x`'s
space-padded leading-zero quirk and `%+04x` zero-padding, `%S`, 64-bit `%llu`),
copy-on-write isolation, `ReplaceLiteral`, `CompressWhitespace`,
`nsDependentCString::Find`/`RFind`, the case-insensitive comparator, and
`nsTArray` append/insert/sort/remove. The conversion checks enter the Rust
`nsstring` bridge through `NS_ConvertUTF8toUTF16` and `NS_ConvertASCIItoUTF16`.

Platform addition made because a real Mozilla unit required it: `memalign` in
`userland/libc/src/malloc.c` (mozalloc's `moz_xmemalign`). It is additive libc
surface and is link-required by `mozalloc.cpp`; no separate guest check calls
`moz_xmemalign`, so this is a compile/link proof, not a behaviour claim.

At the time of Phase 41, not claimed: XPCOM's component manager, registry,
`nsISupports` refcounting, threads layer, xpcomglue or any Gecko/browser
runtime. Phase 42 adds the object foundation below. `NS_ABORT_OOM` is the
documented `MOZ_CRASH` contract from `nsDebug.h`, because `nsDebugImpl.cpp`
requires the full application runtime. The test image is a dedicated
large-payload image, not the 128 MiB product boot.


## Phase 42 XPCOM object foundation (23 November 2026)

Baseline: HEAD `aab098f` (the Phase 41 commit). Gecko checkout pinned at
`5836a062726f715fda621338a17b51aff30d0a8c` (2025-07-08).

| Gate | Result | Evidence |
| --- | --- | --- |
| `cargo xtask xpcom-core --tcg --mem 512` | **43/43 guest checks, 0 failures**, `done=true`, totals matched, no kernel exception | `build/xpcom-core/serial.log`, `build/xpcom-core/result.txt` |
| `cargo xtask xpcom-string --tcg --mem 512` | 21/21 after moving the shared compile closure into `xpcom_build.rs` | `build/xpcom-string/serial.log` |
| `cargo xtask ctest --tcg --mem 512` | 67/67, two boots, persistence intact | `build/phase42-ctest-final.log` |
| `cargo clippy -p xtask` | exit 0; only the pre-existing `stoatdev.rs` `vec_init_then_push` warning | terminal output |
| Source compile | 30 C++ objects: 26-unit string closure, `nsISupportsImpl.cpp`, `nsCOMPtr.cpp`, the test and the OOM hook | `build/xpcom-core/logs/` |
| Header generation | 22 root headers: `ErrorList.h`, 15 `xpcom/threads` interfaces, `nsISupports`, `nsrootidl`, `nsIInputStream`, `nsIOutputStream`, `nsIStoatProbe` and `nsRegionFwd.h`, all from Mozilla's emitters | `build/xpcom-core/logs/xpidl.log`, `logs/error-list.log` |
| Rust `nsstring` bridge | `libstoat_nsstring.a`, 4 575 762 bytes (`sha256 3f74ae625fcd4f0aa8c556e9863ebfd3e2862e39516b5a9988a5d0b83216370b`), deterministically rebuilt | `build/xpcom-core/logs/nsstring.log` |
| Link | static x86-64 ELF, 781 680 bytes (`sha256 c4e0bf970add152c7220270747ebcb38d72ee50e15439aed0d98ba44e7c7a67b`), base `0x400000`, page-aligned LOAD segments, `--gc-sections` drops the unused `ProxyDeleteVoid` runnable | `build/xpcom-core/logs/link.log` |
| Guest memory | `XPCOM-CORE-MEM live=6656 arena=65536 arenas=1` at exit | `build/xpcom-core/serial.log` |

The 43 checks cover: XPIDL-generated IID bytes and distinctness; the zero-based
refcount contract; balanced AddRef/Release; destruction on the final release
and on the main thread; `nsCOMPtr` scope release, `forget`, `swap` and
null-QI; `RefPtr` raw/copy/forget ownership; `qi-primary-interface`,
`qi-second-interface` (adjusted pointer), canonical `nsISupports`,
`NS_ERROR_NO_INTERFACE` with a cleared out-parameter, QI back from the adjusted
pointer, and `CallQueryInterface` success/failure; interface methods (`add`,
`AString` attribute, astral UTF-8 echo, `nsresult` propagation); inherited
`NS_IMPL_ISUPPORTS_INHERITED` with base/derived destruction; and the NSPR
cross-thread and 4 000-pair stress checks.

Platform correction: `mfbt/DbgMacro.h` no longer hides `mozilla::DebugValue`
on StoatOS. The old branch assumed libc++ had no streams, which Phase 23
invalidated; `nsCOMPtr.h` does not compile without `DebugValue`. The change is
recorded in `toolchain/mozilla/0002-spidermonkey-configure-and-ostream.patch`,
and the gate fails with an actionable message if a checkout still has the stale
branch. `MOZ_DBG` stays expression-only, so no new runtime dependency was
added.

Limitations, not claimed: `nsID.cpp` (`Parse`/`ToString`) is not built because
it needs NSS and `NS_IsMainThread`; there is no `nsThread`, event target or
timer implementation; no component manager, registry, cycle collector,
`nsDebugImpl`, xpcomglue or Gecko runtime; `NS_InitXPCOM` and
`NS_InitMinimalXPCOM` are not called. The test is a dedicated large-payload
image, not the 128 MiB product boot.

## Phase 42 security hardening (23 November 2026)

A focused audit of the Phase 42 object slice and its host harness found and
fixed the following issues. This is not a proof that the code is
vulnerability-free; the residual trust boundaries are listed below.

- **Guest-log trust.** The gates counted PASS lines and compared only the
  guest-reported total, so a skipped check could be hidden by duplicating
  another PASS line; a missing memory record, a post-DONE line, or a non-zero
  app exit could still pass. `xtask/src/gatelog.rs` now requires every one of
  the 43 object and 21 string check names exactly once, exactly one DONE with
  matching totals, one valid `XPCOM-CORE-MEM` record, no PASS/FAIL/MEM after
  DONE, no malformed marker, a kernel-reported `xpcom-*-test status=0`, and no
  kernel exception/panic. Seven unit tests cover the accept, missing,
  duplicate, missing-memory, non-zero-exit, prose, post-DONE and
  kernel-only-exit cases.
- **Dirty Gecko checkout.** The gates executed Python from the checkout and
  built Rust crates from it, but checked only `HEAD`. `verify_gecko_integrity`
  now compares raw worktree bytes with the **pinned tree object** for the whole
  `xpcom` tree (headers, sources, IDL, parser and Rust), `mfbt`,
  `mozglue/misc`, `memory/mozalloc`, `gfx/src` and the two pinned Rust
  dependencies. It walks those roots and rejects extras, symlinks and special
  files, so ignore rules, skip-worktree, assume-unchanged, clean filters and a
  modified index cannot hide a source. Checking only selected `.cpp` files
  would have missed a modified `nsCOMPtr.h` or an untracked/ignored IDL. Git
  commands run with ambient `GIT_DIR`/`GIT_WORK_TREE`/index/config/object-store
  redirection removed, replacement objects disabled, machine/user config and
  attributes disabled, and lazy fetches off. Python runs with `-I` and `-B`,
  with `-X pycache_prefix` outside the checkout, and `ErrorList.py` is
  launched from `toolchain/mozilla/error_list_driver.py` rather than `-c` with
  the checkout as cwd, so a checkout-local `sitecustomize.py` and source-tree
  bytecode caches are not used. Generated `__pycache__` directories are removed
  fail-closed before the walk. The Mozilla virtualenv is chosen
  deterministically.
- **Stale build state and evidence.** Generated include, object, log and
  Python bytecode directories were reused; a stale or tampered header could
  shadow a freshly generated one. They are now recreated fail-closed before
  each build, and a deliberate `#error` header planted in
  `build/xpcom-core/include` is absent after the gate and never compiled. The
  previous run's serial log, result, test ELF and writable data image are
  removed fail-closed too, so a stale DONE/exit line cannot be mistaken for
  this run. QEMU's writable UEFI variable store is also reset instead of
  following a stale symlink. The Rust compiler wrapper is rebuilt in a fresh
  directory on every run instead of trusting a cached executable.
- **QEMU path injection.** Image, firmware, serial and audio paths are checked
  for comma/quote/newline delimiters before being interpolated into QEMU
  option strings, and screendump paths are JSON-escaped for QMP.
- **Thread-test races.** The cross-thread test could let the worker release
  before the main thread, destroying the object on the wrong thread; it also
  joined a null thread or freed state while a worker was alive. A ready/go
  condition-variable handshake makes the main release happen first, every
  create/join is checked, failed joins leak rather than race, and stress
  arguments live on the heap until all joins succeed.
- **Suppressed diagnostics.** StoatOS test and OOM sources now compile with
  `-Wall -Wextra -Werror`; Mozilla headers are `-isystem`, and only the
  wrapper's link-time flags are exempted from the unused-argument diagnostic.
- **Reproducibility.** The malformed trailing `shell/moz.build` hunk in patch
  `0002` was removed, and the four previously unrecorded JS shell/runtime edits
  are now `0003-stoatos-js-shell-runtime.patch`. All three patches apply to a
  pristine pinned tree, and the five audited files match byte-for-byte.
- **Shutdown and QMP.** QEMU shutdown has a bounded wait, and a failure to
  reap it now fails the gate instead of being ignored. QMP setup failure kills
  and reaps the emulator before returning, so a broken pipe cannot leak a QEMU
  process. The app-exit wait accepts only the kernel's `process: exit` record,
  not a test banner containing the app name and `status=0`.

Final gates on this code: `cargo xtask xpcom-core --tcg --mem 512` **43/43**,
`cargo xtask xpcom-string --tcg --mem 512` **21/21**, and
`cargo xtask ctest --tcg --mem 512` **67/67**. The strict-log and QMP tests
pass. These are test images, not the product boot.

Residual trust boundaries: the pinned checkout itself, the local Python/Cargo/
LLVM/QEMU toolchains, `build/ext/gecko-build/dist/include`,
`build/ext/nspr-4.35` headers/archive, cached Cargo target artifacts, and the
patch-listed C++ files are trusted inputs. A local attacker who can rewrite the
build directory between the raw hash and compilation can still race the gate;
the build directory is not an atomic snapshot, and the harness does not use
`openat`/`O_NOFOLLOW` for the final compile reads. The gates do not run a
sanitizer or fuzzer, and the test-only XPIDL component accepts no untrusted
network input. No audit can prove the absence of every vulnerability.


## Phase 45 Gecko synchronization layer (24 November 2026)

| Check | Result | Evidence |
| --- | --- | --- |
| XPCOM core plus Gecko sync | **47/47** guest checks, 0 failures, `done=true`, totals matched, no kernel fault | `build/audit-xpcom-sync6.log`, `build/xpcom-core/serial.log` |
| New upstream units | `mozglue/misc/Mutex_posix.cpp`, `ConditionVariable_posix.cpp`, `TimeStamp_posix.cpp`; headers `mozilla/Mutex.h`, `CondVar.h`, `TimeStamp.h` | `build/xpcom-core/logs/` |
| New guest checks | `mozilla-mutex-mutual-exclusion`, `mozilla-mutex-trylock`, `mozilla-condvar-wake`, `mozilla-condvar-timeout` | guest PASS lines |
| Configuration | `HAVE_CLOCK_MONOTONIC=1`; exported upstream `ProfilerThreadSleep.h`; no Mozilla source edited for the milestone | `xtask/src/xpcomcore.rs` |
| Host unit tests | `cargo test -p xtask`: **45/45** | `build/audit-xtask-sync.log` |

This is a Level 1 Mozilla-runtime foundation, not Gecko DOM or rendering. The
sparse checkout still has no `dom/`, `layout/` or `gfx/` sources, and the objdir
is `MOZ_BUILD_APP=js`; YouTube remains unsupported.


## Phase 46 StoatBrowser Turbo (24 November 2026)

| Check | Result | Evidence |
| --- | --- | --- |
| Host engine and HTTP tests | **93/93**, 0 failed | `cargo test -p stoat-client-apps --lib --offline`; includes gzip/deflate round trip, corruption and decompression-bound tests, cache policy, keep-alive and the synthetic 13,506-node engine benchmark |
| Kernel builds without warnings | PASS | `cargo check -p stoat-kernel` and `cargo check -p stoat-kernel --features legacy-desktop`; the product kernel omits the `legacy-desktop` browser, and the Ring 3 build keeps `http-compression` by default |
| Browser acceptance | **59/59**, 0 failed, two boots | `cargo xtask browser --tcg --mem 1024`; `build/final-acceptance3.log` |
| Performance fixture and live sites | **24/24** in each of 3 runs | `STOAT_BROWSER_PERF=1 cargo xtask browser --tcg --mem 1024`; `build/turbo-visible.log`, `build/turbo-visible1.log`, `build/turbo-visible2.log` |
| 128 MiB boot limit | **7/7** | `cargo xtask bootlimit --tcg`; `build/final-bootlimit5.log`. The 7600 KiB image fails at 128 MiB and boots at 512 MiB; the 2704 KiB budget and damaged product image boot at 128 MiB |
| Boot-memory regression | FOUND AND FIXED | The first final build failed a padded 2768 KiB module at 128 MiB (payload 6070 KiB); the 2704 KiB module (payload 6007 KiB) booted. `MODULE_BUDGET_KIB` lowered to 2704; zero headroom remains. Detail in `docs/BOOT_MEMORY.md` |
| Performance evidence | RETAINED | Wikipedia/GitHub wall medians 4.983 s/5.063 s from three samples; fetch medians 3.871 s/4.854 s; local cold/warm medians 2.151 s/1.437 s; warm cache 7 hits and 0 new requests. The 20.72 s/7.44 s baseline is the supplied Phase 46 figure, not a same-session control |

Not measured or not supported: CPU/RSS sampling, p95 (three samples are too
few for a meaningful p95), JavaScript, images, HTTP/2, Brotli and a persistent
disk cache. YouTube still fails before HTML, and that failure is not counted as
a speedup.

## Phase 48 Stoat Browser PNG images (26 November 2026)

| Check | Result | Evidence |
| --- | --- | --- |
| Host engine tests | **97/97** | `cargo test -p stoat-client-apps --lib --offline`; new PNG tests cover exact RGBA pixels, palette `tRNS`, all five filters, and truncated/corrupt/oversized rejection |
| Browser acceptance | **65/65**, 0 failed, two boots | `cargo xtask browser --tcg --mem 1024`; `build/browser-image6.log`, run 18 |
| PNG subresource | PASS | Guest requested `/quadrants.png`, logged `image ... 64x48 decoded`, and all four quadrant colours are in the screenshot |
| `kerncode.art` live probe | RECORDED, NOT ASSERTED TO RENDER | HTTPS refused with `the site's certificate is not valid for this address`; HTTP loaded 2,174 nodes / 711 items / 15 links. JavaScript, web fonts and most modern CSS remain unsupported |
| 128 MiB boot limit | **7/7** | `cargo xtask bootlimit --tcg`; `build/bootlimit-2720.log`. Padded 2720 KiB and damaged product images boot at 128 MiB; the 7600 KiB control still fails |

Not supported or not measured: JavaScript, JPEG/GIF/WebP/SVG/APNG, CSS
background images, cross-page image cache beyond the HTTP cache, CPU/RSS
sampling, real hardware.

## Phase 49 modern CSS layout and paint (26 November 2026)

| Check | Result | Evidence |
| --- | --- | --- |
| Gfx host suite | **108/108** | `cargo test -p stoat-gfx --lib --offline`; `build/gfx-final.log` |
| Engine host suite | **104/104** | `cargo test -p stoat-client-apps --lib --offline`; `build/browser-host-final.log`. New assertions cover wrapped flex geometry, absolute/relative/fixed offsets and stacking, transform-affected geometry, and browser-path pixels for gradient/radius/shadow/opacity |
| Guest browser acceptance | **82 checks, 0 failed, exit 0**, two boots | `cargo xtask browser --tcg --mem 1024`; `build/browser-final.log`, run 22 |
| Advanced fixture | PASS, every feature framebuffer-sampled | Probe geometry: `f1=(40,0,100,30)`, `f3=(40,40,…)`, `abs=(70,100)`, `rel=(55,90)`, `rot=(50,160,64,64)`, `scaled=(180,224,40,20)`, `lin=(40,244,120,30)`, `rad=(40,274)`, `round=(40,334)`, `shadow=(40,378)`, `opacity=(40,448)`, `pink=(60,478)`, `fixed=(932,512)` |
| Transform paint | PASS | 45-degree rotate paints `#ff00aa` top, `#00ffaa` right, `#ffaa00` bottom, `#00aaff` left; translate+scale paints brown at the moved/enlarged box |
| Paint pixels | PASS | Linear red→blue endpoints, radial yellow centre/black corner, radius corner clipped while centre is magenta, shadow black body plus grey blurred edge, 50% opacity composited to `#ff7f7f` over white, z-index pink over blue |
| `kerncode.art` HTTPS | REFUSED, as required | `the site's certificate is not valid for this address`; no bypass |
| `kerncode.art` HTTP | INITIAL vs SETTLED RECORDED | `loaded … nodes=2174 items=711 links=15 height=8527`; then `settle … items=319 height=10088 pending=0`. That is a measurable layout change, not a correct modern render: CSS variables, animations, web fonts and JavaScript remain missing |
| 128 MiB boot limit | **7/7** | `cargo xtask bootlimit --tcg`; `build/bootlimit-final.log`. Padded 2761 KiB module boots at 128 MiB; the 7599 KiB control still fails in Limine; the damaged-member product image reaches the desktop |
| Boot budget | **2762 KiB**, measured | Packed initramfs 2762 KiB; development kernel fat LTO drops boot ELF 3,302→3,069 KiB and payload to 5,831 KiB. `MODULE_BUDGET_KIB` follows the packed module with zero headroom |

Not supported or not measured: JavaScript/DOM, CSS custom properties, transitions/animations,
web fonts, JPEG/GIF/WebP/SVG, media, canvas/WebGL, HTTP/2, `position:sticky`, floats,
independent per-corner radii, multiple/inset shadows, CPU/RSS sampling, real hardware.
The live site's HTTPS failure is a certificate-name failure, not a render result.

## Phase 50 CSS custom properties and var() (26 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, 1024 MiB guest, 128 MiB writable disk, 1280x800 display. The tree already
contained Phase 49's modern layout and paint work. Commands below were run on this tree; no certificate validation
was changed.

| Check | Result | Evidence |
| --- | --- | --- |
| Gfx host suite | **108/108** | `cargo test -p stoat-gfx --lib --offline` |
| Engine host suite | **111/111** | `cargo test -p stoat-client-apps --lib --offline`. Five new CSS tests, one layout test and one browser framebuffer test. The framebuffer test compares every pixel of a var-driven gradient/radius/shadow/opacity/text page with its literal equivalent |
| Custom-property host assertions | PASS | `:root` inheritance through a nested `span`, id/class/type specificity and equal-specificity source order, `var(--missing, var(--good, …))`, typed `rgba()` fallback, a two-property cycle, `initial`, an unresolved declaration leaving the earlier cascade winner, and var-directed gradient/radius/shadow/opacity values |
| Guest browser acceptance | **88 checks, 0 failed, exit 0**, two boots | `cargo xtask browser --tcg --mem 1024`; `build/browser-vars.log`, run 23 (`build/validation/debug-tcg-1024m-browser-disk128m-run23`) |
| Custom-property fixture | PASS, 5 checks | `/vars.html` probes: `vroot=(40,0,50,20)`, `vinherit=(40,20,60,20)`, `vgrad=(40,40,120,40)`, `vfallback=(40,80,60,20)`, `vnested=(40,100,70,20)`, `vshadow=(40,120,50,30)`, `vcycle=(40,150,40,20)`, `vinitial=(40,170,40,20)`, `vpink=(60,190,70,30)`. Framebuffer checks cover `:root`/nested inheritance, fallback, gradient endpoints, radius-clipped corner, shadow body/soft edge, cycle/`initial` fallback and z-order |
| `kerncode.art` HTTPS | REFUSED, as required | `browser: failed https://kerncode.art/: the site's certificate is not valid for this address`; no bypass |
| `kerncode.art` HTTP initial | UNCHANGED RECORD | `loaded http://kerncode.art/ title="Kern Programming Language" nodes=2174 items=711 links=15 height=8527` |
| `kerncode.art` HTTP settled | **422 items / height 10,088**, up from 319 | `settle css_ms=0 style_ms=26 layout_ms=15 items=422 height=10088 pending=0`; Phase 49 comparison was 319 items at `style_ms=19 layout_ms=13` |
| `kerncode.art` painted change | **528,385 / 535,992 content pixels changed (98.6%)** | Comparing `run22/screenshots/b12b-kerncode-http.png` with `run23/screenshots/b12b-kerncode-http.png` over the 971x552 page viewport. Background `#0d1117`: 513,366 pixels (95.78% of the viewport); `#58a6ff`: 308; `#8b949e`: 107; `#f0f6fc`: 121; `#30363d`: 188. All five exact colours were absent before (white background). Gradient logo and blue particles are visible |
| Remaining kerncode gaps | RECORDED | `.fade-in` is `opacity:0` with a `forwards` animation, so hero copy stays invisible without animations; `background-clip:text`, external `script.js` typing/reveals, SVG icons and web fonts are also missing. The page is not claimed to render like Firefox |
| 128 MiB boot limit | **7/7** | `cargo xtask bootlimit --tcg`; `build/bootlimit-vars.log`. Padded **2765 KiB** module boots at 128 MiB; the 7600 KiB control still fails in Limine and boots at 512 MiB; the damaged-member product image reaches the desktop |
| Boot budget | **2765 KiB**, measured from the artifact | Boot ELF 3,069 KiB, initramfs 2,765 KiB, payload 5,834 KiB; `MODULE_BUDGET_KIB` set to 2765 with zero headroom |

Not supported or not measured: JavaScript/DOM, transitions/animations, web fonts, `background-clip:text`,
JPEG/GIF/WebP/SVG, media, canvas/WebGL, HTTP/2, `@property`, `position:sticky`, floats, independent per-corner
radii, multiple/inset shadows, CPU/RSS sampling, real hardware. The live site's HTTPS failure is a certificate-name
failure, not a render result.

## Phase 51 CSS keyframe animations and transform compositing (27 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, 1024 MiB guest, 128 MiB writable disk, 1280x800 display. The tree already
contained Phase 50's custom-property work. Commands below were run on this tree; no certificate validation was
changed.

| Check | Result | Evidence |
| --- | --- | --- |
| Gfx host suite | **108/108** | `cargo test -p stoat-gfx --lib --offline` |
| Engine host suite | **121/121** | `cargo test -p stoat-client-apps --lib --offline`. Ten new tests: keyframe/shorthand parsing, the clock and forwards fill, delay plus backwards fill and easing, infinite alternate iterations, transform interpolation and partial keyframe lists, `var()` inside keyframes and later-definition precedence, `:nth-child()`/`:nth-of-type()`, animated width in layout, translated-layer pixels, and animated opacity/translation in the framebuffer |
| Animation timeline assertions | PASS | At 0/500/1000 ms opacity is 0/0.5/1; a 500 ms delay holds the start; `backwards` shows the first frame during the delay; `forwards` holds after the end; `alternate` reverses iteration two; `steps(2,end)` maps 0.25→0 and 0.75→0.5; `ease` passes linear at halfway; a keyframe list with only `to` starts from the element's base value |
| `:nth-child` matching | PASS | `p:nth-child(2n+1)` matches children 1 and 3, `p:nth-child(3)` child 3, `p:nth-of-type(3)` the third paragraph, `p:nth-child(even)` child 4. The `+` in `an+b` is no longer mistaken for a sibling combinator |
| Transform compositing | PASS | `translateX(80px)` paints the box at x=80..120 and leaves the origin empty. The layer blit now includes the matrix's `e`/`f` translation; before this phase it was dropped, so translate-only transforms did not move pixels |
| Guest browser acceptance | **95 checks, 0 failed, exit 0**, two boots | `cargo xtask browser --tcg --mem 1024`; `build/browser-anim.log`, run 25 (`build/validation/debug-tcg-1024m-browser-disk128m-run25`) |
| Animation fixture | PASS, 6 new checks | `/anim.html`: `grow=(40,0,140,20)` and `delayed=(40,20,140,20)` with painted pixels at +130; `fade=(40,40,60,20)` fully opaque; `moved=(40,60,40,20)` painted at +80 with an empty origin; `tint=(40,80,40,20)` reaches `#00aaff`; `stagger1=(40,100,50,10)` and `stagger2=(40,110,50,10)` with `nth-child` delays; the `browser: animations settled applied=` line proves the frame clock stops |
| `kerncode.art` HTTPS | REFUSED, as required | `browser: failed https://kerncode.art/: the site's certificate is not valid for this address`; no bypass |
| `kerncode.art` HTTP initial | UNCHANGED RECORD | `loaded http://kerncode.art/ title="Kern Programming Language" nodes=2174 items=711 links=15 height=8527` |
| `kerncode.art` HTTP settled | **422 items / height 10,088** | `settle css_ms=0 style_ms=59 layout_ms=30 items=422 height=10088 pending=0`. This first animation frame includes frame-buffer allocation and the first sampling; it is not a like-for-like comparison with Phase 50's 26 ms style-only settle |
| `kerncode.art` painted change | **59,202 / 535,992 page pixels changed (11.05%)** | Same 971x552 crop as Phase 50 (`run23` vs `run25`). Background `#0d1117` falls 513,366 → 456,608 (56,758 fewer); `#8b949e` rises 107 → 2,552; `#30363d` 188 → 1,009; `#21262d` 949 → 19,817; `#58a6ff` 308 → 386; `#f0f6fc` stays 121; new `#d29922` 1,725 (the yellow "Coming Soon" badge). Hero badges, subtitle, paragraph and both download buttons are painted; the nav and borders are visible |
| Remaining kerncode gaps | RECORDED | The H1 still does not paint: it is `hero-title fade-in gradient-text`, and the later `.gradient-text` rule replaces the fade animation with `gradient-shift`, leaving `.fade-in`'s `opacity:0`; `background-clip:text` and `-webkit-text-fill-color:transparent` are also unsupported. `script.js` (typing/reveal), web fonts and SVG icons remain missing. The page is not claimed to render like Firefox |
| 128 MiB boot limit | **7/7** | `cargo xtask bootlimit --tcg`; `build/bootlimit-anim.log`. Padded **2791 KiB** module boots at 128 MiB; the 7600 KiB control still fails in Limine and boots at 512 MiB; the damaged-member product image reaches the desktop |
| Boot budget | **2791 KiB**, measured from the artifact | Boot ELF 3,069 KiB, initramfs 2,791 KiB, payload 5,860 KiB; `MODULE_BUDGET_KIB` set to 2791 with zero headroom |

Not supported or not measured: CSS transitions, hover states, JavaScript/DOM, web fonts, `background-clip:text`,
JPEG/WebP/SVG, media, canvas/WebGL, HTTP/2, `@property`, `position:sticky`, floats, independent per-corner radii,
multiple/inset shadows, CPU/RSS sampling, real hardware. Animated geometry is recomputed with the layout engine:
there is no compositor-only fast path, and the frame rate is paced from the measured frame cost. The live site's
HTTPS failure is a certificate-name failure, not a render result.

## Phase 52 CSS transitions, hover/focus and gradient text (27 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, 1024 MiB guest, 128 MiB writable disk, 1280x800 display. The tree already
contained Phase 51's keyframe animations and transform compositing. Commands below were run on this tree; no
certificate validation was changed.

| Check | Result | Evidence |
| --- | --- | --- |
| Gfx host suite | **108/108** | `cargo test -p stoat-gfx --lib --offline`; `build/gfx52.log`, exit 0 |
| Engine host suite | **127/127** | `cargo test -p stoat-client-apps --lib --offline`; `build/test5.log`, exit 0. Six new tests: `:hover`/`:focus` matching and computed styles, a losing `opacity:0` reveal not hiding a visible cascade winner, two comma-separated animations coexisting, transition shorthand and longhand slots, a measured midpoint value, and gradient glyph pixels in the framebuffer |
| Guest browser acceptance | **105 checks, 0 failed, exit 0**, two boots | `cargo xtask browser --tcg --mem 1024`; `build/browser52.log`, run 26 (`build/validation/debug-tcg-1024m-browser-disk128m-run26`) |
| Transition fixture | PASS, 8 new checks | `/motion.html`: initial `tbox=(40,0,60,30)` painted `#e53935`, `fbox=(40,50,80,30)`; hover logs `transition width from=60.0px to=140.0px value=103.5px at=652ms` and `background-color ... value=#796495`; midpoint frame painted `#83608b`; end `tbox=(40,0,140,30)` painted `#1e88e5` with `transitions settled applied=3`; a 600 ms idle window logs no transition or render lines; moving away logs `from=140.0px to=60.0px value=99.5px at=608ms` and returns to 60 px; clicking the `tabindex` element logs focus width `value=104.5px at=306ms`, background `#0d75a9`, and geometry `fbox=(40,50,120,40)` painted `#00aaff` |
| Animation cascade | PASS | Host test: `.fade-in{opacity:0;transform:translateY(20px);animation:fade-in-up .8s forwards}` plus a later `animation` declaration leaves opacity 1 and no transform, while a lone reveal keeps opacity 0. On the live page this is what makes the H1 visible while `gradient-shift` runs |
| `kerncode.art` HTTPS | REFUSED, as required | `browser: failed https://kerncode.art/: the site's certificate is not valid for this address`; no bypass |
| `kerncode.art` HTTP initial | UNCHANGED RECORD | `loaded http://kerncode.art/ title="Kern Programming Language" nodes=2174 items=711 links=15 height=8527` |
| `kerncode.art` HTTP settled | **421 items / height 10,088** | `settle css_ms=0 style_ms=34 layout_ms=77 items=421 height=10088 pending=0`, then `style_ms=4 layout_ms=11` and `style_ms=3 layout_ms=11`. Phase 51 recorded 422 items at `style_ms=59 layout_ms=30` |
| `kerncode.art` hero H1 | **PASS** | `probe heading0 x=32 y=192 w=800 h=35`; framebuffer counts within 12 of the stops `[#58a6ff, #79c0ff, #a5d6ff]` are `[2, 797, 839]`, total **1,638**; 3,388 of the 28,000 box pixels are non-background, so the gradient is clipped to glyphs rather than filling the rectangle |
| `kerncode.art` painted change | **6,250 / 535,992 page pixels changed (1.17%)** | Same 971x552 crop at window origin (185,141), run 25 vs run 26. `#0d1117` 452,774 → 448,609; `#d29922` 1,725 → 2,421; `#8b949e` 2,552, `#30363d` 1,009, `#58a6ff` 386 and `#f0f6fc` 121 unchanged |
| `kerncode.art` nav hover | PASS | A real pointer move onto a logged nav link `(843,179)` starts two 150 ms `all` transitions plus a 300 ms `box-shadow` transition and logs `browser: transitions settled applied=5` |
| 128 MiB boot limit | **7/7** | `cargo xtask bootlimit --tcg`; `build/bootlimit52.log`. The padded **2821 KiB** module starts the kernel at 128 MiB, the damaged-member image carrying the real **2822 KiB** module reaches the desktop, the 7599 KiB control still fails in Limine and boots at 512 MiB |
| Boot budget | **2822 KiB**, measured from the artifact | Boot ELF 3,069 KiB, initramfs 2,822 KiB, payload 5,891 KiB; `MODULE_BUDGET_KIB` set to 2822 with zero headroom |

Not supported or not measured: JavaScript/DOM, web fonts, SVG, JPEG/GIF/WebP, media, canvas/WebGL, HTTP/2,
`@property`, `position:sticky`, floats, independent per-corner radii, multiple/inset shadows, `:active`, a
`:focus-visible` input-modality heuristic, `clamp()`/`min()`/`max()`, CPU/RSS sampling and real hardware.
YouTube, ChatGPT, itch.io games and BrowserBench/WebGL samples were not run in the guest this phase; the engine
has no JavaScript, media or
canvas/WebGL, so they are not claimed. The live site's HTTPS failure is a certificate-name failure, not a render result.

## Phase 53 CSS length math and :active state (27 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, 1024 MiB guest, 128 MiB writable disk, 1280x800 display. The tree already
contained Phase 52's transitions, hover/focus state and gradient text. Commands below were run on this tree; no
certificate validation was changed.

| Check | Result | Evidence |
| --- | --- | --- |
| Gfx host suite | **108/108** | `cargo test -p stoat-gfx --lib --offline`; `build/gfx53.log`, exit 0 |
| Engine host suite | **130/130** | `cargo test -p stoat-client-apps --lib --offline`. Three new tests: nested `calc`/`min`/`max`/`clamp` with units and clamping order, math in opacity/flex numbers, and `:active` matching the pressed element and its ancestors |
| Math assertions | PASS | `clamp(2.5rem, 6vw, 4rem)` = 48 px at an 800 px viewport; `calc(2 * 1.5rem + 4px)` = 52 px; `calc(100% - 32px)` = `Calc(-32, 100)`; `min(max(20px, 2vw), calc(3rem + 1em))` = 20 px; `calc(10px - 2 * 8px)` = -6 px; `min(20%, 50%)` stays `20%`; `clamp(100px, 10px, 50px)` = 100 px (minimum wins). `calc(10px + 2)`, `calc(10px * 2px)`, `calc(1px / 0)`, `clamp(1px)` and `min(1px, 2)` are rejected; `parse_number_expr` evaluates `calc(1 + 2 * 3)` = 7, `clamp(0, 1.5, 1)` = 1 and rejects `calc(1px)`/`NaN` |
| Guest browser acceptance | **110 checks, 0 failed, exit 0**, two boots | `cargo xtask browser --tcg --mem 1024`; `build/browser53.log`, run 27 (`build/validation/debug-tcg-1024m-browser-disk128m-run27`) |
| kerncode H1 geometry | **PASS** | `probe heading0 x=32 y=207 w=800 h=64 font=58.08`; `clamp(2.5rem, 6vw, 4rem)` at the 968 px page width is 6vw = 58.08 px, so the 32 px fallback is gone |
| kerncode H1 gradient | **PASS** | Framebuffer counts within 12 of `[#58a6ff, #79c0ff, #a5d6ff]` are `[36, 3567, 3685]`, total **7,288** in the 800x64 box; 13,810 of 51,200 box pixels are non-background, so the gradient is clipped to glyphs |
| kerncode settled layout | **421 items / height 10,137** | `settle css_ms=0 style_ms=97 layout_ms=16 items=421 height=10137 pending=0`, then `style_ms=4 layout_ms=12`. The first settle evaluates the site's length math; the steady state stays at 4 ms |
| `:active` pointer press | **PASS** | A held left button on the `tabindex` fixture logs `transition width from=80.0px to=120.0px value=100.0px at=200ms duration=400ms`, `probe abox x=40 y=100 w=120 h=30`, and paints `#8e24aa` |
| `:active` release | **PASS** | Release logs `transition width from=120.0px to=80.0px value=98.3px at=217ms duration=400ms`, `probe abox x=40 y=100 w=80 h=30`, paints `#ff9800`, and logs `transitions settled`; the following 600 ms has no transition or render line |
| `:active` keyboard | **PASS** | With the element focused, Space held logs `transition width ... to=120.0px value=105.8px at=246ms`, geometry 120 px and `#8e24aa`; release logs `from=120.0px to=80.0px value=95.2px at=248ms` and geometry 80 px |
| Active/ancestor matching | PASS | Host fixture: pressing a child matches `p:active` on the child and `#p:active` on its ancestor; an unrelated sibling does not match |
| `kerncode.art` HTTPS | REFUSED, as required | `browser: failed https://kerncode.art/: the site's certificate is not valid for this address`; no bypass |
| `kerncode.art` nav hover | PASS | A real pointer move onto a logged nav link starts a 150 ms transition and logs `browser: transitions settled applied=5` |
| 128 MiB boot limit | **7/7** | `cargo xtask bootlimit --tcg`; `build/bootlimit53.log`. The padded **2831 KiB** module starts the kernel at 128 MiB, the damaged-member image carrying the real **2831 KiB** module reaches the desktop, the 7600 KiB control still fails in Limine and boots at 512 MiB |
| Boot budget | **2831 KiB**, measured from the artifact | Boot ELF 3,069 KiB, initramfs 2,831 KiB, payload 5,900 KiB; `MODULE_BUDGET_KIB` set to 2831 with zero headroom |

Not supported or not measured: JavaScript/DOM, web fonts, SVG, JPEG/GIF/WebP, media, canvas/WebGL, HTTP/2,
`@property`, `position:sticky`, floats, independent per-corner radii, multiple/inset shadows, `color-mix()`, a real
`:focus-visible` input-modality heuristic, deferred px/percentage comparison inside `min`/`max`/`clamp`, and
`:active` on link activation (links navigate on pointer-down). YouTube, ChatGPT, itch.io games and
BrowserBench/WebGL samples were not run in the guest this phase. CPU/RSS sampling and real hardware were not used.
The live site's HTTPS failure is a certificate-name failure, not a render result.

## Phase 54 inline SVG icons and the JavaScript size boundary (27 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, 1024 MiB guest, 128 MiB writable disk, 1280x800 display. This phase adds a native
inline-SVG parser and rasteriser to the Ring 3 browser; it does not fake script execution. Certificate handling
was not changed.

| Check | Result | Evidence |
| --- | --- | --- |
| Gfx host suite | **109/109** | `cargo test -p stoat-gfx --lib --offline`; `build/host54-gfx.log`, exit 0. The new `fill_mask` test checks clipping and 50% coverage compositing |
| Engine host suite | **137/137** | `cargo test -p stoat-client-apps --lib --offline`; `build/host54-client.log`, exit 0. Seven new SVG tests cover viewBox scaling/centring, path and arc flattening, inside/outside fill coverage, `currentColor` and a stroked path, inline attribute sizing and malformed input |
| Guest browser acceptance | **115 checks, 0 failed, exit 0**, two boots | `cargo xtask browser --tcg --mem 1024`; `build/browser56.log`, run 29 (`build/validation/debug-tcg-1024m-browser-disk128m-run29`) |
| `/svg.html` geometry | **PASS** | `check=(40,0,40,40) disc=(40,50,40,40) tri=(40,100,80,40)`. The 24-unit viewBox is scaled into the declared 40x40 and 80x40 boxes; CSS `svg{display:block}` and attribute width/height both reach layout |
| SVG stroke | **PASS** | Red `#e53935` coverage at the check path's lower vertex `(17,30)` and no red at `(5,5)`; the stroke is 3 units wide, scaled with the viewBox, and anti-aliased |
| SVG fills | **PASS** | Blue `#1e88e5` at `(30,20)`, white `#ffffff` at `(20,20)` (the rect cut-out), no blue at `(3,3)`; green `#43a047` at the polygon centre `(40,35)` and no green at `(2,2)`. This proves fills and clipping, not just placeholder boxes |
| First fixture attempt | **TEST BUG, FIXED** | Run 28 failed only the two fill checks because the fixture's self-closing attributes were unquoted (`fill=#1e88e5/>`). The HTML tokenizer correctly includes the `/` in an unquoted value, so the parser saw an invalid colour. Quoting the values fixed the fixture; the renderer was not changed to accept malformed attributes |
| `kerncode.art` HTTP layout | **733 initial items / 21 links / height 8,939**, **425 settled / height 10,137** | `browser: loaded http://kerncode.art/ title="Kern Programming Language" nodes=2174 items=733 links=21 height=8939`; `settle css_ms=0 style_ms=38 layout_ms=11 items=425 height=10137 pending=0` |
| `kerncode.art` H1 | **PASS** | `heading=(32,207,800,64) font=58.08px`; framebuffer counts within 12 of `[#58a6ff, #79c0ff, #a5d6ff]` are `[36, 3440, 4065]`, total **7,541**; 13,810 of 51,200 box pixels are non-background. The gradient is animated, so stop counts differ slightly between runs |
| `kerncode.art` SVG icons | **PASS** | The GitHub mark in the Star on GitHub button and the black download glyph on the blue button are visible in `b12b-kerncode-http.png`; 92 light pixels lie in the 40x34 GitHub-mark region. These icons were absent from the Phase 53 screenshot |
| `kerncode.art` HTTPS | **REFUSED, as required** | `browser: failed https://kerncode.art/: the site's certificate is not valid for this address`; no bypass or exception was added |
| SpiderMonkey regression | **26/26, 0 failed** | `cargo xtask js --tcg --mem 1024`; `build/js54.log`, `done=true`, `exit0=true`. The shell is still a separate large-payload test image |
| 128 MiB boot limit | **7/7** | `cargo xtask bootlimit --tcg`; `build/bootlimit54.log`. The padded **2856 KiB** module starts at 128 MiB, the damaged-member image carrying the real module reaches the desktop, and the 7600 KiB control still stops in Limine |
| Boot budget | **2856 KiB**, measured from the artifact | Boot ELF 3,069 KiB, initramfs 2,856 KiB, payload 5,925 KiB, 128 MiB limit 9,216 KiB. `MODULE_BUDGET_KIB` is 2856 with zero headroom |
| JavaScript engine size | **DOES NOT FIT** | `build/ext/gecko-build/dist/bin/js` is **18,312,192 bytes** (static, stripped) and **6,809,688 bytes** with `gzip -9` (6.49 MiB). Free boot-payload space is `9216 - 5925 = 3,291 KiB` (3.21 MiB), so embedding it in the initramfs is impossible without breaking the 128 MiB product boot |
| Embedding plan | **RECORDED, NOT IMPLEMENTED** | Install a signed JS runtime as an on-disk package under `/home`, launch it with `SPAWNV` and communicate over pipes with a serialized DOM/event protocol. Package signatures and the protocol did not exist yet; a reduced interpreter-only build was the alternative to measure. At this checkpoint the browser still ignored `<script>` and did not claim JavaScript support; Phase 55 below implements the on-disk helper and DOM protocol |

Not supported or not measured: JavaScript/DOM execution in the browser, web fonts, JPEG/GIF/WebP raster images,
external SVG documents, SVG text/CSS/gradients/filters/`<use>`/animation, media, canvas/WebGL, HTTP/2, `@property`,
`position:sticky`, floats, independent per-corner radii, multiple/inset shadows, `color-mix()`, a real
`:focus-visible` heuristic, and deferred px/percentage comparison inside `min`/`max`/`clamp`. The SVG rasteriser
was not profiled separately; the gate counts items and pixels, not GPU or CPU time. YouTube, ChatGPT, itch.io
games and BrowserBench/WebGL were not run. CPU/RSS sampling and real hardware were not used.

## Phase 55 Stoat Browser genuine JavaScript execution (27 November 2026)

QEMU 11.1/OVMF, TCG, Windows 11, 1024 MiB guest, 128 MiB writable data disk, 1280x800 display. The
18,312,192-byte SpiderMonkey shell is installed only on the test data disk (not the initramfs), checked against
SHA-256 `750249a6a08d71c5326e47b96996c33c95ff5dce5944708b67873c4477df75cf`, and spawned as a separate process
per document over `SPAWNV` pipes. The certificate policy was not changed.

| Check | Result | Evidence |
| --- | --- | --- |
| Engine host suite | **139/139** | `cargo test -p stoat-client-apps --lib --offline`; `build/host-js-client.log`, exit 0. Includes two JS driver/protocol tests |
| Gfx host suite | **109/109** | `cargo test -p stoat-gfx --lib --offline`; `build/host-js-gfx.log`, exit 0 |
| Guest browser acceptance | **129 checks, 0 failed, exit 0**, two boots | `cargo xtask browser --tcg --mem 1024`; `build/browser-js20.log`, run 47 (`build/validation/debug-tcg-1024m-browser-disk128m-run47`) |
| Inline and external scripts | **PASS** | `/scripts.html` logs `inline-one` then `external-two`; the browser logs `js engine started ... sha256=verified` and `js protocol ... done=true` |
| Uncaught exception | **PASS** | `throw new Error("fixture-boom")` produces `browser: js error: fixture-boom`; the external script still executes |
| DOM mutations and repaint | **PASS** | The existing 300x60 target turns green after `classList.add("changed")`; a created 120x40 `#js-box` is appended, styled magenta and sampled in the framebuffer |
| Missing helper | **PASS** | With `/home/stoat/.stoat-browser/js` removed through the guest Terminal, `/degraded.html` logs `js unavailable: SpiderMonkey helper is not installed ... Error(-2)`; the page loads and `must-not-run` never appears |
| `kerncode.art` script | **REPORTED, NOT SUPPORTED** | The external script is fetched and started; the helper exits cleanly after `browser: js error: document.addEventListener is not a function` with `dom_changed=false`. The page keeps its static rendered layout; no scripted reveal is claimed |
| `kerncode.art` render regression | **PASS** | Settled **425 items / height 10,137**; H1 `(32,207,800,64)` at 58.08 px; 6,885 pixels within 12 of the gradient stops; nav hover transition passes |
| 128 MiB payload | **5,826 KiB** | `initramfs 2,757 KiB` (limit 2,856), boot ELF 3,069 KiB, image 66 MiB. The shell is not in the payload |
| 128 MiB boot limit | **7/7** | `cargo xtask bootlimit --tcg`; `build/bootlimit55.log` |
| SpiderMonkey regression | **26/26** | `cargo xtask js --tcg --mem 1024`; `build/js55.log`, `done=true`, `exit0=true` |

Not supported or not measured: event listeners/dispatch, the event loop, timers, `requestAnimationFrame`,
promises/microtasks, ES modules, `fetch`/XHR/WebSocket, storage, canvas/WebGL, media, same-origin/site isolation,
web fonts, JPEG/GIF/WebP, external SVG documents, HTTP/2, and the CSS gaps recorded in Phase 54. This is genuine
SpiderMonkey execution through a DOM shim, not a Gecko DOM, host forwarding or a site-specific workaround.

## Phase 58 Window lifecycle motion, shared identity and discoverability (2 December 2026)

QEMU 11.1/OVMF, TCG, Windows 11, 512 MiB guest, 1280x800 display. This pass completes the shared motion vocabulary
for the whole window lifecycle, moves the remaining shell/app surfaces onto the shared identity tokens, and makes the
shortcut reference and empty/focus states reachable. It does not add a new boot module.

| Check | Result | Evidence |
| --- | --- | --- |
| Build | PASS | `cargo xtask build`; `build/final-build2.log` |
| Host tests | **67/67 kernel, 156/156 gfx, 71/71 client apps, 46/46 xtask, 7/7 other** | `cargo xtask test`; `build/final-test2.log` |
| UX gate | **389 checks, 0 failed** | `cargo xtask ux --tcg --mem 512`; `build/final-ux.log`, run 16 (`build/validation/debug-tcg-512m-ux-disk128m-run16`) |
| App-platform gate | **68 checks, 0 failed** | `cargo xtask apps --tcg --mem 512`; `build/final-apps.log` |
| Visual gate | **5 checks, 0 failed** | `cargo xtask visual --tcg --resolution 1280x800`; `build/final-visual.log` |
| Image gate | **PASS, 2837 KiB** | `cargo xtask image`; `build/final-image2.log`; budget 2856 KiB (19 KiB headroom), boot payload 5921 KiB |
| Branding | **0 findings / 6,876 files** | `python scripts/check_branding.py`; `build/final-branding2.log` |
| Rustfmt | PASS | `rustfmt --check --edition 2024 --config skip_children=true` on every changed `.rs` file |
| Window lifecycle motion | PASS | `C6a the maximise transition runs through the shared motion model`; `G1b reduced motion settles the window lifecycle without animation frames` in `build/final-ux.log`; all lifecycle transitions are covered by `wm::motion` tests |
| App-switch overlay | PASS, captured | `C1`/`C2` in `build/final-ux.log` assert Alt+Tab focus changes; `04-19-app-switch.png` shows the live cards while Alt is held. The overlay's paint is not separately asserted. |
| Open / close / maximize / minimize / restore | Captured; C6a/G1b assert maximize/reduced | `04-27-window-opening.png`, `04-26-window-closing.png` (receding ghost), `04-20-window-maximized.png`, `04-21-show-desktop-minimized.png`, `04-22-show-desktop-restored.png` |
| Reduced motion lifecycle | PASS, captured | `04-23-reduced-maximized.png`, `04-24-reduced-minimized.png`, `04-25-reduced-restored.png`; the reduced segment contains no `motion settled after` line |
| Shortcut reference | PASS, captured | `G7 F1 opens the Desktop shortcuts reference`; `04-28-shortcut-reference.png` shows Help filtered to Desktop shortcuts with F1 documented in the body |
| Shortcut menu entry | Implemented, partially checked | `desktop::open_desktop_menu` adds **Keyboard shortcuts / F1** and `menu_event` index 4 opens the Help topic; UX `F2` asserts the menu opens and dismisses, but does not select this item |
| Focus indication | Visual capture only | `04-11-settings-keyboard.png` shows the accent two-pixel focus ring around the Reduce animations toggle; UX does not assert the ring |
| Shared empty state | Visual capture only | `04-29-image-empty.png` shows the raised card, accent rule, title and guidance; Files, Processes, Help, Code compatibility (`code_host.rs`) and the external placeholder (`external.rs`) call `widgets::empty_state` |
| Motion vocabulary owner | PASS | `kernel/src/ui/motion.rs` owns `OVERLAY_OPEN`, `DOCK_*`, tooltip delay, `window::{OPEN, APPEAR, CLOSE, FOCUS, LIFT, MINIMIZE, GEOMETRY, MAXIMIZE, RESTORE}`, the scale/rise/minimized-size constants, and the root-level `*_BUDGET_FRAMES` / `BUDGET_FRAME_MS` caps; Alt+Tab reuses `FOCUS`/`MINIMIZE` through `WindowManager::cycle_focus` rather than defining a private token |
| Window lifecycle owner | PASS | `kernel/src/wm/motion.rs::WindowAnim::open`/`close`/`set_minimized`/`set_focused`/`set_carried`/`move_from_with` own the per-window springs and `geo_cfg`; `wm::WindowManager::place_with` selects `MAXIMIZE` for a new maximised state, `RESTORE` for maximised/minimised to normal, and `GEOMETRY` otherwise |
| App-switch owner | PASS | `wm::WindowManager::cycle_focus`/`switch_candidates` record and order the session, `desktop::switcher::paint` paints the overlay, and the selected window uses `FOCUS`/`MINIMIZE` rather than a private token |
| Reduced-motion owner | PASS | `Desktop::apply_settings` calls `WindowManager::set_reduce_motion`; `WindowAnim::settle` snaps every window and ghost, while `motion::enter`/`retarget` are the snap points for other springs |
| Chrome and syntax colour owners | PASS | `theme::chrome` (`kernel/src/ui/theme.rs`) owns window-control, maximised-title-bar and boot/panic colours; `theme::syntax` owns `COMMENT`/`STRING`/`NUMBER`/`KEYWORD`/`PREPROCESSOR` |
| Empty and focus widget owners | PASS | `kernel/src/ui/widgets.rs::empty_state` and `widgets::focus_ring`; Settings calls the ring from its `toggle_row` painting |
| F1 and tooltip entry points | PASS | `Desktop::key` maps F1 to `open_app(AppKind::Help, Some("shortcuts"))`; `open_desktop_menu` and `menu_event` own the menu route; `Desktop::tooltip_target` exposes the clock tooltip; `apps::help::TOPICS` owns the **Desktop shortcuts** topic |
| No ad-hoc motion in shell/apps | **0** | grep for `Duration::from_millis`/`from_micros` in `kernel/src/{desktop,wm,apps}` and `crates/stoat-client-apps/src/apps`, excluding the CSS engine, finds none |
| No bespoke colours in product chrome/app surfaces | **0** | grep for `Color::hex`/`Color::rgb` outside `ui::theme`, icon art, wallpaper scenes, glass material, cursor art, the diagnostic Glass Lab, the browser CSS/SVG engine, PDF colour conversion and tests finds none |
| No hardcoded radii in shell/apps | **0** | grep for numeric radii passed to `fill/stroke_rounded_rect` outside `theme::metrics` finds none |
| No hardcoded type sizes in shell/apps | **0** | grep for `FontFace`/`font_size:` outside `theme::Fonts`, the browser engine and PDF finds none |
| Image-size policy owner | PASS | `xtask/src/main.rs` owns `MODULE_BUDGET_KIB=2856` and `PAYLOAD_BUDGET_KIB=9216`; `xtask/src/image.rs::build_initramfs`/`walk` own packing, implicit directories and `.z` seed compression, and `verify_round_trip` owns round-trip verification. Final product 2837 KiB (19 KiB headroom), payload 5921 KiB |
| Initramfs reclamation | **7 KiB removed from the 2,844 KiB peak** | stale `status.txt` removed; implicit tar directories; seed text packed with `.z` at >=256 bytes when it saves >=64 bytes; app ELFs packed at >=1,024 bytes |

Not measured in this phase: hardware acceleration, real hardware, or frame timing on a GPU. The motion evidence is the
shared model, QEMU captures and the 60 Hz frame-budget tests, not a frame profiler.

## Phase 59 Package-backed applications, and a stale smoke assertion repaired (2 December 2026)

QEMU 11.1/OVMF, TCG, Windows 11. This pass removes the last hard-coded "Code only" exception from the
installed-application launch path, adds the `app-store` gate that proves a desktop application can run from a
signed package with no ELF in the boot image, and repairs a smoke assertion that the identity migration had
invalidated.

| Check | Result | Evidence |
| --- | --- | --- |
| Build | PASS, initramfs **2837 KiB**, boot ELF 3083 KiB, payload 5921 KiB | `cargo xtask image`; `build/appstore-product.log` |
| Host tests | **803 passed, 0 failed** across 29 suites (67 kernel, 156 gfx, 71 client apps) | `cargo xtask test`; `build/appstore-test.log` |
| Installed-application gate | **8 checks, 0 failed** | `cargo xtask app-store help --tcg --mem 512`; `build/appstore-gate4.log`, `build/validation/app-store` |
| Boot image without Help | **2743 KiB** against the shipped 2837 KiB — **94 KiB** saved; package 204 KiB on the data disk | same gate; `boot image without Help: initramfs 2743 KiB (shipped 2837 KiB, saved 94 KiB)` |
| Boot limit at 128 MiB | **7/7** | `cargo xtask bootlimit --tcg`; `build/appstore-bootlimit.log` |
| Smoke (legacy desktop) | **99 checks, 0 failed** | `cargo xtask smoke --tcg`; `build/appstore-smoke3.log` |
| Rustfmt | PASS on every changed `.rs` file | `rustfmt --check --edition 2024 --config skip_children=true` |
| Stale accent assertion | **FIXED** | `xtask/src/scenario.rs` waited for `appearance changed: accent Sky`; the identity migration replaced the preset list (`theme::ACCENT_PRESETS`) and the sixth swatch is now **Mist**, so the smoke gate had been failing independently of this pass |

The gate installs Help from a prepared data disk, opens it through `open help` in an image that has no
`/bin/stoat-help.elf`, checks the attached window, restarts the machine and opens it again without reinstalling,
uninstalls it, and checks the clean failure *"Help isn't installed. Install the Help package from Apps."* The
shipped product composition is unchanged and `MODULE_BUDGET_KIB` stays 2856 KiB.

Not measured in this phase: hardware acceleration, real hardware, or frame timing on a GPU. Package delivery on a
fresh installation (the installer medium writing the package set to the target's data volume) is the next step and
is not implemented here.

## Phase 60 Optional applications leave the boot image (2 December 2026)

QEMU 11.1/OVMF, TCG, Windows 11. This pass removes Help, Calculator and About from `PRODUCT_APPS`, so the product
image no longer links or packs their ELFs; their signed `.sapp` packages live on the persistent data volume and the
kernel installs them through StoatPKG on first boot. The boot image no longer grows with the optional application
set, and an installed copy can be updated or removed without touching the kernel or initramfs.

| Check | Result | Evidence |
| --- | --- | --- |
| Build | PASS, initramfs **2544 KiB**, boot ELF 3190 KiB, payload 5734 KiB, image 66 MiB | `cargo xtask image`; `build/gate-appstore3.log` |
| Boot-image saving | **293 KiB** against the 2837 KiB Phase 59 image; 312 KiB under the unchanged 2856 KiB `MODULE_BUDGET_KIB` | `the shipped initramfs does not contain /bin/stoat-help.elf - 2544 KiB initramfs` (same for Calculator and About) |
| Delivered package sizes | Help **204 KiB**, Calculator **204 KiB**, About **228 KiB** (654,270 bytes, **638 KiB** on disk) | `build/packages/desktop/*.sapp`; sizes printed by the `app-store` gate |
| Host tests | **803 passed, 0 failed** across 29 suites | `cargo xtask test`; `build/phase60-test.log` |
| Installed-application gate | **32 checks, 0 failed** over three boots | `cargo xtask app-store --tcg --mem 512`; `build/gate-appstore3.log` |
| Fresh-volume provisioning | PASS | `the fresh volume installs Help through StoatPKG`, `the fresh volume installs Calculator through StoatPKG`, `every staged package is accounted for` |
| Launch without a `/bin` copy | PASS | `Help starts through the launcher path with no /bin copy`, `Help attaches its window`, `Help paints window 2` (Calculator likewise) |
| Reboot persistence | PASS | second boot reopens both applications with no reinstall; `the volume is not provisioned twice` |
| Update and removal | PASS | `Help upgrades to the newer package` (1.0.0 to 1.0.1), `Help uninstalls`, `opening it again names the package instead of a missing file`, `the uninstall survives a full restart`, `the removed application is not resurrected`; Calculator still opens after Help is gone |
| Boot limit at 128 MiB | **7/7** | `cargo xtask bootlimit --tcg`; `build/gate-bootlimit2.log` |
| Smoke (legacy desktop) | **100 checks, 0 failed** | `cargo xtask smoke --tcg`; `build/gate-smoke6.log` |
| Apps gate | **68 checks, 0 failed** | `cargo xtask apps --tcg --mem 512`; `build/gate-apps2.log` |
| UX gate | **389 checks, 0 failed** | `cargo xtask ux --tcg --mem 512`; `build/gate-ux4.log` |
| Visual gate | **5 checks, 0 failed** | `cargo xtask visual --tcg --resolution 1280x800`; `build/gate-visual.log` |
| Adversarial gate | **PASS**, 30 guest checks 0 failures, host fuzz 99,969 cases with no panic | `cargo xtask adversarial --tcg`; `build/gate-adversarial.log` |
| Chrome/UI/branding | unchanged and passing | all prior UX and visual checks run against the new composition |
| Rustfmt | PASS on every changed `.rs` file | `rustfmt --check --edition 2024 --config skip_children=true` |
| Browser gate | **BLOCKED, environment** | `error: cannot read the SpiderMonkey shell build/ext/gecko-build/dist/bin/js: The system cannot find the path specified. (os error 3)`; `build/gate-browser.log` — fails before boot, no product code involved |
| Package-flow gate | **PASS** after Phase 62 replaced the missing remote catalogue with the persistent on-disk repository | `cargo xtask pkgflow --tcg --mem 512`; `docs/evidence/pkgflow/results.txt` (84 checks, 0 failed) |
| Notes package gate | **BLOCKED, environment** | `error: FreeType sources missing at build/ext/firefox-52.9.0esr/modules/freetype2`; `build/gate-notes-package.log` |

### Delivery architecture

* `xtask/src/main.rs::PRODUCT_APPS` is the boot composition; Help, Calculator and About are no longer in it. No
  per-gate omit flag remains, so every product and UX image excludes the same set.
* `xtask/src/desktoppkgs.rs` builds each optional ELF once, signs it with a dedicated **StoatOS Desktop Publisher**
  seed (`DESKTOPPKGS DESKTOP_SEED = [0x5a; 32]`, overridable through `STOATOS_PACKAGE_KEY`), and writes
  `build/packages/desktop/<id>-<version>.sapp`. A host-prepared data volume is seeded with those packages at
  `/.stoatos/packages` (visible as `/home/.stoatos/packages`), outside the user's home listing.
* The image trusts the shipped validation publishers **plus** the desktop publisher. The Security edition and the
  package fixtures keep trusting only the validation publisher, so they correctly refuse desktop packages.
* `kernel/src/provision.rs::first_boot` runs before the desktop opens and installs the directory through StoatPKG,
  writing `/home/.stoatos/desktop-provisioned`. The marker is written even when the directory is absent, so a
  volume that never received packages does not retry provisioning, and a user uninstall is not resurrected.
* `cowfs::mount` ignores the seed of an already-formatted volume, so `kernel/src/fs.rs::merge_seed` copies missing
  initramfs `/home` entries into a formatted volume before the provisioning marker exists. It only fills in paths
  that are absent and never overwrites user files; this restores the gate fixtures the host seeder used to supply.
* `kernel/src/process.rs::spawn_installed(id, launch_arg)` forwards the launcher argument to the package-backed
  task, so Help still opens its requested topic (the F1 Desktop shortcuts reference).
* Removing a package leaves the launcher entry point intact; launching it fails with the package name, for example
  *"Help isn't installed. Install the Help package from Apps."*

### Gate repairs in this pass

* `xtask/src/scenario.rs`: the smoke Files keyboard walk now steps until `scratch.txt` is the last reported
  selection instead of assuming a fixed key count.
* `xtask/src/pkgflow.rs`: the expected ready-list offset is computed from the counted installs
  (`ready_top = 64 + 12 + installed * 54`) rather than a constant.
* `xtask/src/edition.rs`: the desktop edition expects `apps: 3 installed`, matching the reduced product set.

Not measured in this phase: hardware acceleration, real hardware, or frame timing on a GPU. The optional
application set is now disk-delivered for images whose data volume is prepared by the host tooling; an installer
medium that writes the packages itself, and a package repository over the network, remain future work. Phase 62
replaced the missing remote catalogue in the acceptance path with the signed persistent repository on the data
volume.

## Phase 61 Desktop present path: measured, retained, allocation-free (2 December 2026)

QEMU 11.1/OVMF, TCG, 512 MiB, 1280x800, 128 MiB data volume, debug (optimized) profile. This pass profiles the
running desktop first, then fixes the dominant cost the profile found.

### Reproducing the comparison

`cargo xtask bench --tcg` builds the Product composition with a bench-only kernel counter module, boots one TCG
guest, and drives: idle for 6 s after a 1.1 s warm-up, three `open calculator` launches, a 260-step title-bar drag of
Notes, and 60 wheel notches over Terminal. It writes `build/bench/result.txt` and prints the table below against
`bench/baseline-b0fc90b5.txt`. The baseline file was produced from commit `b0fc90b5` plus the same counters; running
the command on that tree regenerates it. The normal validation lock still permits only one QEMU instance.

Frame time is damage-to-present for each presented frame; the phase mean is over non-preempted frames and `p95` is
the worst per-second p95. (The scroll pass below replaces those sampled figures with all-frame counters, because
preemption left only the cheapest frames in the old sample.) Allocations bracket the whole present path (damage
collection, region planning and paint) with the kernel's lock-free heap counter. Idle CPU is loop time before `hlt`
over wall time. The workload and guest configuration are identical before and after.

| Metric (TCG, 512 MiB, 1280x800) | b0fc90b5 | after | change |
| --- | ---: | ---: | ---: |
| Idle frame mean | 18,411 us | **1,875 us** | **-89.8%** |
| Idle frame p95 | 20,000 us | **4,064 us** | **-79.7%** |
| Idle allocations/frame | 2.00 | **0.00** | **-100%** |
| Idle CPU busy | 5.9% | **1.5%** | **-74.6%** |
| Drag frame mean | 3,061 us | **697 us** | **-77.2%** |
| Drag frame p95 | 20,000 us | **4,401 us** | **-78.0%** |
| Drag allocations/frame | 2.24 | **0.24** | **-89.3%** |
| Scroll frame mean | 23,543 us | **15,314 us** | **-35.0%** |
| Scroll allocations/frame | 2.09 | **0.12** | **-94.3%** |
| Launch window frame mean | 18,633 us | **12,634 us** | **-32.2%** |
| Launch window allocations/frame | 2.54 | **0.62** | **-75.6%** |
| Launch latency p50 | 186.8 ms | 170.9 ms | -8.5% (within run variance) |
| Launch latency p95 | 187.7 ms | 188.1 ms | +0.2% (unchanged) |
| Drag pointer->geometry p50 | 14,722 us | 12,778 us | -13.2% (within run variance) |
| Drag geometry->present p50 | 56,944 us | 58,167 us | +2.1% (unchanged) |

### What the profile found and what changed

* **The panel's static glass dominated idle.** Painting a tray-only 6,840 px damage region still rebuilt the whole
  panel body (elevation shadow, frosted glass, rim light, logo and wordmark): the `chrome_us` stage was 12,000-12,600
  us of a 16,000 us frame. `Taskbar` now keeps that body in a `Surface` built once from the real backdrop, and a
  clock tick blits it and draws only the live context, clock and audio text. It is invalidated on wallpaper, accent,
  appearance, glass-tier, desktop-icon and glass-lab changes, and bypassed (direct paint, exactly the old path) while
  any window or closing ghost covers the 68 px backdrop strip the lower lens samples.
* **Damage and region planning allocated every frame.** `Region` now stores its bounded rectangle set inline
  (`[Rect; 12]`) instead of a `Vec`; the window manager and desktop copy damage out of it, and `paint_regions` fills a
  caller-owned buffer that the event loop reuses. The present path is now allocation-free in steady state.
* **A caret blink recomposed the whole Terminal.** The SurfacePresent ABI already carried a damage rectangle, but
  the application runner always presented the full window. `AppCtx::invalidate_rect` and
  `Window::present_damage` now let an app name a smaller rectangle, and Terminal uses the caret cell. The kernel
  copies only that rectangle between shared buffers and damages only it, so the 530 ms blink no longer costs a
  225,213 px recomposition. Full `invalidate()` keeps the previous whole-window present for every other app.

### Open items from the same profile

* Drag latency is not fixed end-to-end: the pointer->geometry and geometry->present medians still show ~13-15 ms and
  ~55-58 ms under TCG for a 946x575 window region. Frame means and p95 improved, but the tail is still compositor work
  (window shadow, bevel light and content blend) rather than input handling.
* Scroll varied between 8.7% and 35.0% faster across two runs of the final tree, with p95 unchanged at 20 ms; that
  measurement used the sampled-frame metric. The scroll pass below re-measures it with every presented frame and
  attributes the cost to the compositor, not Terminal text redraw.
* Launch p50 moved by 8.5% between runs (p95 unchanged at 188 ms); startup is dominated by process/ELF loading in the
  guest, not the compositor. The launch-window frame mean improved because the compositor no longer spends chrome
  time during it.
* Only the software path was measured. No hardware acceleration is claimed or implemented here.
* The image is unchanged in architecture: initramfs **2547 KiB** against the unchanged **2856 KiB**
  `MODULE_BUDGET_KIB`, 128 MiB boot configuration preserved.

### Scroll pass: all-frame accounting and the content-only composite

The scroll figure in the table above was not reproducible. A fresh run on the exact `075d3ee2` tree measured a
2,075 us scroll mean while the same seconds' stage counters reported 25-34 ms of window paint per frame. The bench
harness was at fault: `note_frame` returned early for preempted frames, so `mean_us` and the percentiles described
only the one to six frames per second that happened not to be preempted, and the 80-bucket x 250 us histogram
saturated every p95 at 20,000 us. A second run of the same tree measured 15,314 us; a third measured 2,075 us. The
20 ms p95 was the top bucket, not a measurement.

`kernel/src/bench.rs` now records **every presented frame** into separate all-frame totals and a 1 ms x 512 bucket
histogram (`mean_all_us`, `p95_all_us`, `max_all_us`, up to 512 ms). The original sampled fields are still emitted
for continuity, but the comparison table now uses all frames. `bench/baseline-075d3ee2.txt` is a fresh run of the
unchanged `075d3ee2` tree with these counters, and `bench/after-scroll.txt` is the final tree; the bench prints
tables against both that baseline and the historical `b0fc90b5` file.

App-side attribution came from a `paint-bench` userspace feature (enabled only by `cargo xtask bench`) that logs
Terminal layout time, draw time, rows wrapped and heap allocations per paint. During scroll the Terminal wrapped
11-15 lines per paint and spent 0.7-1.1 ms in layout, 0.3-1.5 ms drawing and about two allocations per paint. The
application is not the scroll bottleneck.

The compositor profile was: damage is the client rectangle; region planning outset it by `glass::MARGIN + GUARD`
(64 px), so each scroll frame rebuilt the wallpaper (1.8-3.2 ms), drew the window shadow (about 4 ms), restored or
rendered the glass body (7-9 ms), blended the client (about 10 ms) and drew the material light (about 2.6 ms). The
window already keeps a retained glass body containing the backdrop, shadow and glass, and the damaged rectangle is
wholly inside its client area, so all of that surrounding reconstruction was covered by the body a moment later.

`WindowManager::cached_content` now accepts a rectangle wholly inside the topmost at-rest window's client when that
window's retained body matches its frame, focus, elevation and backdrop epoch and no other window, ghost, taskbar
panel, visible notification, tooltip, drag or switcher intersects it. `Desktop::paint_regions` adds such a rectangle
without the 64 px blur margin, `paint_recomposed` skips wallpaper and icons, and `Window::paint_content` copies the
retained body back over the rectangle, blends the client with the same shaped edge and title alpha, and draws the
material light. It falls back to the general path if the body stops being reusable between planning and paint, and
never applies to an animated, maximized, occluded or overlay-covered window.

| All-frame metric (TCG, 512 MiB, 1280x800) | 075d3ee2 | after (median of 3) | after range | change |
| --- | ---: | ---: | ---: | --- |
| Idle frame mean | 1,786 us | **1,574 us** | 1,333-1,724 us | **-11.9%**, every run below baseline |
| Idle frame p95 | 4,159 us | 4,796 us | 3,918-5,985 us | mixed, not claimed |
| Idle allocations/frame | 0.00 | **0.00** | 0.00 | unchanged |
| Drag frame mean | 54,319 us | 70,214 us | 56,575-72,170 us | path inactive, not attributable |
| Drag frame p95 | 83,714 us | 144,958 us | 121,556-154,449 us | baseline repeats reach 154,367 us |
| Scroll frame mean | 29,512 us | **14,699 us** | 8,818-20,800 us | **-50.2%**, every run below baseline |
| Scroll frame p95 | 100,772 us | **81,568 us** | 38,871-123,205 us | -19.1% median, one run above |
| Scroll allocations/frame | 0.09 | 0.06 | 0.03-0.12 | run noise |
| Launch window frame mean | 30,115 us | 30,514 us | 27,183-31,897 us | no attributable change |
| Launch window allocations/frame | 0.38 | 0.56 | 0.35-1.46 | no attributable change |
| Launch latency p50 | 169.0 ms | - | 34-79 ms | run variance, not a compositor claim |
| Launch latency p95 | 186.2 ms | - | 51-82 ms | run variance, not a compositor claim |

The table uses the median of three complete runs of the final tree; `bench/after-scroll.txt` is the third run, kept
rather than replaced with the best one. The scroll mean is lower in all three runs, but the all-frame p95 is not
consistently lower: it measured 81,568 us, 38,871 us and 123,205 us, because a frame preempted for 10-100 ms anywhere
in a second sets that second's p95. The mean and the steady seconds are the stable signal.

The scroll mean includes the first seconds of the phase, while the three calculator launches are still settling; the
steady-state seconds after that measure **6.7-8.8 ms** per scroll frame with `backdrop_us=0` in all three runs, versus
roughly 30 ms before the change. Scroll CPU busy is 22.4-38.6% (median 30.6%) against 51.2-62.1% on the old path. The
remaining scroll frame is the client blend over the retained body (about 5 ms), the material light (about 0.5-1 ms)
and the Ring 3 Terminal paint (about 2 ms).

After the three runs, the four compositor files were reverted to `075d3ee2` while keeping the corrected harness and
re-measured in the same host session (`bench/baseline-075d3ee2-rerun.txt`): scroll 30,368 us mean, drag 64,131 us mean
and 154,367 us p95, launch window 36,507 us, idle 2,010 us. That confirms the scroll difference on one host, and shows
that drag and launch vary at least as much between runs of the old tree. This path requires an at-rest window and is
disabled while dragging or launching, so no drag or launch-latency speedup is claimed; the launch p50/p95 spread on
the same binary is 34-79 ms / 51-82 ms.

### Gates on the final tree

All gates ran with the normal validation lock, one QEMU at a time, against the content-only compositor change. The
bench-only `paint-bench` feature and counter edits made afterwards are compiled out of every gate image; the boot
image and host tests were rebuilt and rerun on the exact final tree.

| Gate | Result | Evidence |
| --- | --- | --- |
| Build | PASS, initramfs **2547 KiB**, boot payload 5,742 KiB, image 66 MiB | `cargo xtask build`; `build/gates/build.log` |
| Host tests | **803 passed, 0 failed** across 29 suites | `cargo xtask test`; `build/gates/test.log` |
| UX | **389 checks, 0 failed** | `cargo xtask ux --tcg`; `build/gates/ux.log` |
| Apps | **68 checks, 0 failed** | `cargo xtask apps --tcg`; `build/gates/apps.log` |
| Visual | **5 checks, 0 failed**, real 1280x800 composition | `cargo xtask visual`; `build/gates/visual.log` |
| Smoke | **100 checks, 0 failed** | `cargo xtask smoke`; `build/gates/smoke.log` |
| Boot limit at 128 MiB | **7/7** | `cargo xtask bootlimit --tcg`; `build/gates/bootlimit.log` |
| App store | **32 checks, 0 failed** over three boots | `cargo xtask app-store --tcg`; `build/gates/app-store.log` |
| Adversarial | **PASS**, 30 guest checks 0 failures, host fuzz 99,969 cases with no panic | `cargo xtask adversarial --tcg`; `build/gates/adversarial.log` |
| Rustfmt | PASS on every changed `.rs` file (`xtask/src/main.rs` and `crates/stoat-client-apps/src/apps/mod.rs` keep their pre-existing module-order drift) | `rustfmt --check --edition 2024 --config skip_children=true` |

Every gate passed on its first run. Host tests and the image passed again after the bench-only edits (803 tests,
2547 KiB initramfs). The known environment blockers from Phase 60 are
unchanged where noted: `browser` lacks the SpiderMonkey shell and `notes-package` lacks the FreeType sources. The
package-flow gate no longer depends on the remote catalogue; Phase 62 runs it against the signed on-disk repository.

## Phase 62 Persistent on-disk package repository: Code installs, updates and survives reboot (2 December 2026)

QEMU 11.1/OVMF, TCG, Windows 11, 512 MiB, 1280x800, 128 MiB data volume, debug (optimized) profile. The `pkgflow`
source no longer uses the 404 GitHub catalogue. A fresh data volume is seeded with a signed repository at guest
`/home/.stoatos/repository` (volume seed `/.stoatos/repository`): an `index` and the real Code archives **1.0.0**
and **1.0.1** in `packages/`, plus a deliberately truncated `broken/truncated.sapp`. The product initramfs contains
no `/bin/stoat-code.elf` and no optional application content was added back. Both boots use the same data image.

### End-to-end result

| Check | Observed |
| --- | --- |
| Product build | **2565 KiB** initramfs, boot ELF **3199 KiB**, boot payload **5764 KiB**, image 66 MiB; unchanged **2856 KiB** `MODULE_BUDGET_KIB` |
| Persistent catalogue | `install help` printed `2 package(s), 0 installed` from the signed on-disk index |
| Runtime installation | `install stoatcode --version 1.0.0` logged `installer: installed stoatcode 1.0.0`, with no reboot or rebuild |
| Launcher | `launcher installed entries: About, Calculator, Code, Help`; `launcher: open installed app stoatcode`; process logged `launched installed app stoatcode 1.0.0 pid=15 arg=` and attached a Code window |
| Application centre | Apps listed `stoatcode 1.0.0`; Terminal `apps` reported `stoatcode 1.0.0` |
| File association | `files: open /home/stoat/code-association.c with package stoatcode`; kernel launched the installed 1.0.0 with that argument and the window was titled `code-association.c — Code` |
| In-place update | `install stoatcode --version 1.0.1 --update` installed 1.0.1; launcher launched 1.0.1; `stoatcode: project root=/home/stoat/MyProject` proved the saved setting survived the update |
| Removal | `installer: uninstalled stoatcode data_kept=true`; `apps` had no stoatcode row; launcher entries fell to `About, Calculator, Help`; Apps had no Code row; the `.c` file fell back to Notes |
| Reinstall | Code 1.0.1 installed again, launched from the launcher, read the same project setting, and remained in Apps |
| Corrupt package | `install /home/.stoatos/repository/broken/truncated.sapp` printed `install: the package is incomplete (truncated)`; Code 1.0.1 remained installed and in Apps, so the transaction left the working copy untouched |
| Reboot persistence | Boot 2 on the same `data.img`: launcher entries `About, Calculator, Code, Help`, installed 1.0.1 launched, Apps listed 1.0.1, `.c` opened with the package, and `project root=/home/stoat/MyProject` was read again |
| Kernel/initramfs unchanged | SHA-256 before and after both boots: kernel `2b5acce4e41c7f758ebd517b0496a1f116d236ae44d841487cdf1b3a1be96a53`; initramfs `9119e81fd87a642cb518612107f281e4bd56f374efe9a2f306a0ff4fa8206c69` |
| Gate result | **84 checks, 0 failed** over two boots of one image and one data volume |

### Existing gates on the same tree

| Gate | Result | Evidence |
| --- | --- | --- |
| Desktop applications | **32 checks, 0 failed** over three boots; initramfs 2565 KiB contains no Help, Calculator or About ELF | `cargo xtask app-store --tcg --mem 512`; `build/validation/app-store/results.txt` |
| Boot limit at 128 MiB | **7/7**; the budget composition is 2855 KiB and still boots at 128 MiB, as does the damaged-member recovery image | `cargo xtask bootlimit --tcg`; `build/validation/bootlimit/results.txt` |
| Host tests | **804 passed, 0 failed across 29 suites** | `cargo xtask test`; `docs/evidence/host-tests/summary.txt` |

### What changed

* `kernel/src/apps/terminal/pkg.rs` discovers the signed `index` and `packages/*.sapp` in
  `/home/.stoatos/repository`; the repository is ordinary writable storage, not a boot-image staging directory.
* `crates/stoat-pkg` validates and exposes an optional `share/associations` file. Its lines are covered by the
  package signature, so a package can declare extensions without changing the signed manifest format, and removing
  the package removes the declaration.
* `kernel/src/desktop/launcher.rs` drops a package-backed built-in from the base rows once the installed package
  supplies it, so the installed row is the live launcher entry. `kernel/src/apps/installer.rs` logs the current
  installed set for the Apps inspection.
* `kernel/src/apps/files.rs` routes a declared extension to the stable package-backed `AppKind`; the kernel resolves
  the installed executable and forwards the path. This shared source also gained the client-side package-id map so
  Ring 3 Files and the kernel Files agree.
* `xtask/src/desktoppkgs.rs` builds Code 1.0.0/1.0.1 and signs the repository index; `xtask/src/image.rs` seeds that
  repository into every fresh data volume; `xtask/src/pkgflow.rs` is the two-boot acceptance gate whose results are
  copied into `docs/evidence/pkgflow/`.

### Limits

* No network fetch: the repository is local writable storage. Updating it means replacing the signed index and
  archives on the volume; the runtime install/update/remove transaction is real, but a remote registry is still not
  implemented.
* The gate proves one real optional application (Code) and one truncated-archive failure. It does not claim to have
  loaded hundreds of applications simultaneously, and no hardware graphics acceleration was measured.

## Phase 63 Package integration gates and performance re-measurement (3 December 2026)

QEMU 11.1/OVMF, TCG, Windows 11, 1280x800, 512 MiB for UX/apps/benchmark and 1024 MiB for the Firefox foundation
suite. The product tree is `d6356e92` (the package/launcher/association integration); this pass added gate and
benchmark evidence and documentation, not product source changes. Every gate ran through the normal validation
lock, one QEMU at a time.

### Gates on the committed tree

| Gate | Result | Evidence |
| --- | --- | --- |
| Apps | **68 checks, 0 failed** over two boots, including package install/update/launcher/dock persistence | `cargo xtask apps --tcg --mem 512`; `docs/evidence/gates/apps/` |
| Visual | **5 checks, 0 failed**, real 1280x800 composition | `cargo xtask visual --tcg --resolution 1280x800`; `docs/evidence/gates/visual/` |
| UX | **389 checks, 0 failed** over two boots, including Files associations and launcher searches | `cargo xtask ux --tcg --mem 512`; `docs/evidence/gates/ux/` |
| Adversarial | **PASS**, 30 guest checks 0 failures; host fuzz **99,969 cases, no panic** | `cargo xtask adversarial --tcg`; `docs/evidence/gates/adversarial/` |
| Boot limit at 128 MiB | **7/7**; the budget image is **2855 KiB** against the unchanged **2856 KiB** `MODULE_BUDGET_KIB` | `cargo xtask bootlimit --tcg`; `docs/evidence/gates/bootlimit.txt` |
| Package flow | **84 checks, 0 failed** on the same product tree | `docs/evidence/pkgflow/results.txt` |
| Desktop applications | **32 checks, 0 failed** on the same product tree | `docs/evidence/app-store/results.txt` |
| Browser | **BLOCKED, external environment** | `error: cannot read the SpiderMonkey shell build/ext/gecko-build/dist/bin/js: The system cannot find the path specified. (os error 3)`; `docs/evidence/gates/browser.txt`. The gate is unchanged; this is not a package-integration failure |

No gate failure was waived or repaired by weakening a check. The apps, visual, UX and adversarial gates all passed
on their first run against this tree; their serial transcripts and captured frames are in `docs/evidence/gates/`.

### Performance re-measurement

`cargo xtask bench --tcg` was run six times on the current tree and four times on the parent product tree
`3c46a82a` in a separate worktree, then three current/parent pairs were run alternately. The full reports are in
`docs/evidence/bench/` (`after-packages-{1..6}.txt`, `parent-3c46a82a*.txt`, `ab-new-*.txt`, `ab-old-*.txt`).

All-frame frame means under TCG include host preemption and vary by tens of percent between runs of the same binary;
the per-second p95 is the worst second, not a compositor percentile. The representative settled pair is therefore
shown beside the batch medians rather than presenting one favourable run as a result.

| Metric (TCG, 512 MiB, 1280x800) | Current, 6-run median (range) | Parent `3c46a82a`, 4-run median (range) | Settled back-to-back pair (current / parent) |
| --- | ---: | ---: | ---: |
| Idle frame mean (all frames) | 2,059 us (1,666-2,302) | 1,552 us (1,469-1,852) | **1,598 / 1,613 us** |
| Idle allocations/frame | **0.00** | **0.00** | **0.00 / 0.00** |
| Idle CPU busy | 1.4% (1.1-1.7) | 1.2% (1.2-1.4) | **1.2% / 1.2%** |
| Drag frame mean (all frames) | 87,384 us (59,397-90,981) | 57,383 us (53,653-84,692) | **58,074 / 56,807 us** |
| Drag allocations/frame | 0.3 (0.2-0.4) | 0.2 (0.2-0.3) | **0.3 / 0.2** |
| Scroll frame mean (all frames) | 13,395 us (10,068-23,909) | 12,512 us (11,459-15,000) | **9,023 / 11,315 us** |
| Scroll allocations/frame | 0.0 (0.0-0.1) | **0.00** | **0.00 / 0.00** |
| Launch window mean (all frames) | 34,917 us (29,111-40,334) | 28,331 us (26,354-37,515) | **28,119 / 28,722 us** |
| Launch allocations/frame | 0.2 (0.1-0.3) | 0.1 (0.1-0.3) | **0.2 / 0.2** |
| Launch latency p50 | 189.1 ms (169.1-194.4) | 178.9 ms (141.2-188.3) | **172.2 / 187.2 ms** |
| Launch latency p95 | 192.7 ms (187.4-205.8) | 187.1 ms (142.0-204.5) | **188.5 / 187.3 ms** |

The six-run batch was measured while host load varied, and the parent runs were measured after it. In the deliberately
interleaved pairs the direction changed: pair 1 was mixed, pair 2 ran on a slower host interval for the current tree,
and pair 3 matched the parent within run noise (idle -1.0%, drag +2.2%, scroll -20.3%, launch window -2.1%, launch
p50 -8.0%, p95 +0.6%). Allocation counts are unchanged in the idle and scroll phases, and idle CPU is the same 1.2%
in that pair. No package/launcher/association code is on the compositor's per-frame path: package lookup runs on
install or file open, launcher-installed rows refresh only when the launcher opens, and the Apps log runs on refresh.

The evidence supports **no reproducible performance regression** from the package integration; it does not support a
speedup claim. No benchmark was removed or weakened, and no source change was made to chase TCG host noise.

## Phase 64 Browser moves to the persistent signed-package set (3 December 2026)

The product initramfs was not actually at the 2,856 KiB limit on this tree: `cargo xtask image --tcg` reported
**2,565 KiB**. The 2,855-2,856 KiB figure seen in `bootlimit` is a deliberately padded **budget image** that exercises
the exact Limine boundary. The real boot image still paid for the largest application, `stoat-browser.elf.z`
(**1,111,871 bytes** packed), even though the StoatPKG path already existed for Code and the optional desktop set.

### What changed

* `stoat-browser` is now a signed Desktop Publisher package in `desktoppkgs::APPS`, with package id
  `stoat-browser` and the same launcher row, desktop icon and failure message as the built-in application.
* `PRODUCT_APPS` no longer lists `stoat-browser`; the product/UX image builds omit `/bin/stoat-browser.elf`.
* `AppKind::Browser::package_id()` resolves the installed package through the existing `spawn_app` fallback, so an
  installed Browser still launches with no `/bin` copy and no added launch capability (Browser's capability table is
  already empty).
* A fresh writable volume seeds the Browser `.sapp` beside Help, Calculator and About. The existing first-boot
  StoatPKG provisioning pass installs it before the desktop starts and writes the same
  `/home/.stoatos/desktop-provisioned` marker, so a later boot does not reinstall it and an uninstall stays removed.
* `cargo xtask app-store` now checks the Browser package as well as Help/Calculator: the initramfs absence, the
  provisioning install, and a real window on three boots of one unchanged data image (46 checks).
* The Security edition's desktop control now expects the complete optional package count rather than a hard-coded
  three-application set.

### Measured build sizes

| | Before | After |
| --- | ---: | ---: |
| Product initramfs (`cargo xtask image --tcg`) | **2,565 KiB** | **1,478 KiB** |
| Product initramfs tar bytes | 2,627,584 | 1,513,984 |
| `bin/stoat-browser.elf.z` in initramfs | 1,111,871 bytes | **absent** |
| Boot payload (kernel boot ELF + initramfs) | 5,764 KiB | **4,677 KiB** |
| `MODULE_BUDGET_KIB` | 2,856 KiB | **2,856 KiB, unchanged** |
| Browser `.sapp` on persistent storage | — | **2,536 KiB** |
| All four optional `.sapp` files | — | 3,179 KiB |

The shipped image is **1,087 KiB (42.4%) smaller** in initramfs than before this phase. The kernel boot ELF remains
3,199 KiB and the low-memory configuration is unchanged; `cargo xtask bootlimit --tcg` still boots the 128 MiB
configuration **8/8**, including a new check that the shipped 1,478 KiB product image reaches the desktop at 128 MiB.
The gate's separate budget image is deliberately padded to exactly **2,856 KiB** to test the boundary, so it is not
evidence that the shipped image is still at the limit. The product tar is
`build/stoatos-debug-initramfs.tar`: 1,513,984 bytes, SHA-256
`582c4cbea5b02e5b2f0e84dc924f28e9ceccdc54cc399d84b23194e3a544105b`; the image SHA-256 is
`f989308df729f2aff74c7ea5e25e6f711071cba65f574703d9a6afc562805d54`.

### Fresh persistent-disk proof

`cargo xtask app-store --tcg --mem 512` built the shipped product image, created one 128 MiB data volume and booted
that same volume three times without rebuilding either input:

* the initramfs contains none of `/bin/stoat-browser.elf`, `/bin/stoat-help.elf`, `/bin/stoat-calculator.elf` or
  `/bin/stoat-about.elf` (all four checks pass at 1,478 KiB);
* the volume seeded four packages; first boot logged
  `provision: installed stoat-browser 1.0.0 signed by StoatOS Desktop Publisher` and
  `provision: desktop applications provisioning finished: 4 installed, 0 refused`;
* Browser opened with no `/bin` copy on boot 1, boot 2 and boot 3; the kernel logged
  `launched installed app stoat-browser 1.0.0` and the window compositor logged `Browser`; Help and Calculator still
  opened on the later boots, and Help still updated to 1.0.1 and uninstalled while Browser remained;
* the gate reported **46 checks, 0 failed**. Screenshots are `01-browser.png`, `04-browser-after-restart.png` and
  `09-browser-still-installed.png` in `docs/evidence/phase64-browser-package/app-store/`.

User data survived independently: `cargo xtask pkgflow --tcg --mem 512` reported **84 checks, 0 failed**, including
Code reading its saved project setting after the update and after the reboot, and the kernel/initramfs hashes staying
byte-identical. `cargo xtask ux --tcg --mem 512` reported **389 checks, 0 failed**, including the Notes and archive
documents surviving a power cycle byte for byte. The settings persistence checks use the real Settings surface; no
settings were replaced or reset by the package move.

### Gates on this tree

| Gate | Result | Evidence |
| --- | --- | --- |
| Boot limit at 128 MiB | **8 checks, 0 failed**; shipped product 1,478 KiB reaches the desktop at 128 MiB; budget boundary 2,856 KiB unchanged | `cargo xtask bootlimit --tcg`; `docs/evidence/phase64-browser-package/bootlimit/` |
| Package flow | **84 checks, 0 failed**; Code install/update/remove/reinstall, settings after reboot, byte-identical boot inputs | `cargo xtask pkgflow --tcg --mem 512`; `docs/evidence/phase64-browser-package/pkgflow/` |
| Apps | **68 checks, 0 failed** over two boots | `cargo xtask apps --tcg --mem 512`; `docs/evidence/phase64-browser-package/apps/` |
| Visual | **5 checks, 0 failed**, real 1280x800 composition | `cargo xtask visual --tcg --resolution 1280x800`; `docs/evidence/phase64-browser-package/visual/` |
| UX | **389 checks, 0 failed** over two boots | `cargo xtask ux --tcg --mem 512`; `docs/evidence/phase64-browser-package/ux/` |
| Desktop applications | **46 checks, 0 failed** over three boots; Browser absent from initramfs and launched from disk | `cargo xtask app-store --tcg --mem 512`; `docs/evidence/phase64-browser-package/app-store/` |
| Browser | **BLOCKED, external environment** | Missing SpiderMonkey shell `build/ext/gecko-build/dist/bin/js`; unchanged. This remains an external prerequisite, not a package-move failure |

The host-side suite also passed: `cargo xtask test` reported **804 passed, 0 failed across 29 suites**; its log is
`docs/evidence/phase64-browser-package/host-tests.log`.

All commands, raw gate logs, serials, screenshots and the per-member initramfs listing are in
`docs/evidence/phase64-browser-package/`. The build was done through the normal one-gate-at-a-time validation lock
with QEMU TCG; no concurrency or memory settings were raised. The source change is limited to the package composition,
the Browser package identity, the app-store gate, and the Security-edition count update; no kernel size limit was
raised and no application was deleted.

## Phase 65 Pre-upgrade Browser delivery (3 December 2026)

The Phase 64 composition put Browser in the signed desktop package set, but a
data volume created before that change had no `stoat-browser*.sapp`. Because
its `/home/.stoatos/desktop-provisioned` marker was already present, the
first-boot pass skipped the volume entirely and left a Browser launcher entry
that could never install. `cargo xtask upgrade-proof` now reproduces and
verifies the repair on one fixture volume.

### Reproduction before the fix

The fixture is created by `image::create_preupgrade_data_volume` from the same
signed packages and COWFS format the guest uses: 128 MiB, Help/Calculator/About
staged, no Browser package, Code 1.0.0 installed, a document under
`/home/stoat/Documents/legacy-notes.txt`, and desktop settings with
`accent=4`, `light=true` and `reduce_motion=true`.

`STOAT_UPGRADE_EXPECT_MISSING=1 cargo xtask upgrade-proof` booted it at 128 MiB
and reported **16 checks, 0 failed**. The transcript contains
`cannot launch Browser: Browser isn't installed. Install the Browser package
from Apps.`, no `provision: installed stoat-browser`, and the document,
settings and Code application survived both boots. This is the prior release's
behavior, not yet the repaired tree.

### Delivery path

* The product image builds the signed Browser package and compresses it with
  zlib into the separate Limine module `/boot/stoat-browser.sapp.z`. It is on
  the ESP, not in `initramfs.tar`; `MODULE_BUDGET_KIB` stays 2,856 KiB and the
  product initramfs stays 1,478 KiB.
* `BootInfo` exposes the module, and `fs::init` verifies/inflates it within a
  16 MiB bound, stages it in `/home/.stoatos/packages` on the persistent
  volume, and logs the disk-to-disk copy. This happens before Limine's memory
  is reclaimed.
* `provision::browser_upgrade` runs after the ordinary desktop pass. It checks
  its own `/home/.stoatos/browser-provisioned` marker, verifies the package
  with StoatPKG and the trusted-publisher list, and installs it. The marker is
  written after success or when Browser is already installed; failures leave
  it absent for the next boot. Replay logs
  `browser package already provisioned; nothing to do`.
* Installed packages continue to integrate through the existing dynamic
  launcher and application-centre paths; Browser declares no file
  associations, so no association was added or invented.

### End-to-end result

`cargo xtask upgrade-proof` on the same tree and the same fixture image reports
**25 checks, 0 failed**:

* the shipped initramfs has no `/bin/stoat-browser.elf`;
* the first boot stages and installs `stoat-browser 1.0.0` through StoatPKG;
* Browser launches as an isolated process, attaches and paints a window, and
  `apps` lists `stoat-browser 1.0.0`;
* the user document, light/reduced-motion settings and the previously
  installed Code 1.0.0 all survive;
* the second boot installs nothing, keeps the launcher and application-centre
  entries, and launches Browser again;
* the boot image hash is identical after the upgrade and power cycle, and the
  initramfs remains 1,478 KiB.

### Gates on the resulting tree

| Gate | Result | Evidence |
| --- | --- | --- |
| Pre-upgrade volume | **25 checks, 0 failed** at 128 MiB; pre-fix reproduction was 16/16 with Browser absent | `cargo xtask upgrade-proof`; `docs/evidence/phase65-browser-upgrade/` |
| Boot limit | **8 checks, 0 failed**; shipped product reaches desktop at 128 MiB with the package module; 2,856 KiB budget unchanged | `cargo xtask bootlimit`; `docs/evidence/phase65-browser-upgrade/bootlimit/` |
| Apps | **68 checks, 0 failed** over two boots | `cargo xtask apps`; `docs/evidence/phase65-browser-upgrade/apps/` |
| Package flow | **84 checks, 0 failed**; Code install/update/remove/reinstall and byte-identical boot inputs | `cargo xtask pkgflow`; `docs/evidence/phase65-browser-upgrade/pkgflow/` |
| App store | **46 checks, 0 failed** over three boots of one unchanged volume | `cargo xtask app-store`; `docs/evidence/phase65-browser-upgrade/app-store/` |
| Visual | **5 checks, 0 failed**, real 1280x800 composition | `cargo xtask visual`; `docs/evidence/phase65-browser-upgrade/visual/` |
| UX | **389 checks, 0 failed** over two boots | `cargo xtask ux`; `docs/evidence/phase65-browser-upgrade/ux/` |
| Host | **804 passed, 0 failed across 29 suites** | `cargo xtask test`; `docs/evidence/phase65-browser-upgrade/host-tests.txt` |
| Adversarial | **PASS** (host fuzz, guest sandbox and stress suites) | `cargo xtask adversarial`; `docs/evidence/phase65-browser-upgrade/adversarial.txt` |
| Browser | **BLOCKED, external environment** | Missing SpiderMonkey shell `build/ext/gecko-build/dist/bin/js`; unchanged and not weakened |

All QEMU runs were sequential on the normal validation lock; no host
parallelism or memory limits were raised. The browser gate remains blocked by
the missing external SpiderMonkey shell, exactly as before this phase.

## Phase 66 Third-party package-owned file associations (3 December 2026)

StoatPKG and the launcher already discovered signed packages outside the boot
image, but Files could start an associated application only when its package id
was in the kernel's fixed `AppKind` table. A genuinely third-party package
could install, appear in the launcher and the application centre, and still lose
its signed file association when Files tried to open the file. This phase adds
one stable kernel entry point for that operation without adding an application
identity to the kernel.

### ABI 1.22

Call 137 `LAUNCH_PACKAGE` (feature bit 31, `PACKAGE_LAUNCH`) takes an explicit
package-id range and an optional path range. The kernel:

* requires the existing `LAUNCH` capability; installed applications receive no
  capabilities and therefore cannot use the call to start one another;
* validates the id with the public StoatPKG grammar (3-64 lowercase ASCII
  letters, digits, `.` and `-`, alphanumeric ends, no `..`);
* normalises and policy-checks the optional path exactly like `LAUNCH_APP`;
* queues the launch to the desktop, which resolves only a complete signed
  installation through the ordinary `spawn_installed` path. The launched
  package gets no capabilities.

The call is asynchronous: success means queued, not that a window exists. If a
package disappears or fails validation after the request, the desktop reports
its normal "Couldn't open the app" error. ABI 1.0-1.21 calls are unchanged; the
C header exposes `STOAT_SYS_LAUNCH_PACKAGE 137` and the consistency test covers
81 calls.

Files now uses that path for an association whose package has no fixed
`AppKind`, after the association lookup has already proved that a signed
package owns the extension. Removing the package removes the declaration and
the next open falls back to the ordinary type handler.

### End-to-end package proof

`cargo xtask pkgflow --tcg --mem 512` builds a signed fixture package
`stoat-fileprobe` 1.0.0 (executable `stoat-code`, association `.probe`) from the
ordinary package builder and seeds it, plus a deliberately truncated package,
on a disposable 128 MiB volume. The gate runs two boots of the same volume:

* StoatPKG installs `stoat-fileprobe` from
  `/home/.stoatos/assoc/stoat-fileprobe-1.0.0.sapp`; the log names its
  publisher and byte count;
* Files double-clicks `fileprobe.probe`; the serial transcript records
  `files: open /home/stoat/fileprobe.probe with installed package
  stoat-fileprobe`, then `process: launched installed app stoat-fileprobe ...
  arg=/home/stoat/fileprobe.probe`, and the package attaches a Code window for
  that path. This is a package id the kernel does not know;
* `apps` lists `stoat-fileprobe 1.0.0`; the existing Apps gate independently
  proves the generic launcher search, icon, pin and installed-package launch
  path;
* after the power cycle the same association and launch work again, and the
  installed package's app-data directory survives;
* `uninstall stoat-fileprobe` removes the package; reopening the same file
  falls back to Notes, not a missing-app error;
* the kernel and initramfs hashes are identical before and after both boots, so
  the proof did not modify the boot image. The fixture and its data live only
  on the disposable disk.

The gate reports **102 checks, 0 failed**. Raw results and both serials are in
`docs/evidence/phase66-package-launch/`.

### Boot budget

The feature adds kernel code and one package-launch request; it does not add an
application, font, asset or library to the initramfs. On the final tree the
product initramfs is **1,515,008 bytes (1,479 KiB packed; SHA-256
`582f32cf3b0f4d8d9db03a7e56f8225f3c8b9ee263ebf72e51f478da71cd7a0d`)** and the
builder's integer report is 1,478 KiB. The kernel boot ELF is **3,207 KiB**
(SHA-256 `c939a3b2d4397a27a8dc3fde7072780f9be31e9c7d43ff88b3012094ce696237`),
Browser is
still a separate **1,086 KiB** compressed ESP module, and the product boot
payload is **5,772 KiB**. The 2,856 KiB module budget and 9,216 KiB payload limit
are unchanged.

The added ABI code initially crossed the Limine 128 MiB low-memory threshold by
one page: the 2,856 KiB budget image reached a 7,153 KiB payload and failed with
`High memory allocator: Out of memory`. This was not fixed by raising a limit.
The serial pending queue is now **28 KiB** instead of 32 KiB: boot produces
about 26 KiB, a full queue already falls back to direct bounded writes (output
is not dropped), and the four recovered KiB keep the 2,856 KiB budget image at
7,149 KiB and booting at 128 MiB. The boot-limit gate reports **8 checks, 0
failed** and still exercises the shipped product, the 2,856 KiB budget image,
the deliberately over-budget image, and a damaged package member.

### Gates on the final tree

| Gate | Result | Evidence |
| --- | --- | --- |
| Build | **exit 0** | `cargo xtask build`; `docs/evidence/phase66-package-launch/build.txt` |
| Package flow | **102 checks, 0 failed**; fixture install, arbitrary association launch, reboot persistence, uninstall/fallback, byte-identical boot inputs | `cargo xtask pkgflow --tcg --mem 512`; `docs/evidence/phase66-package-launch/` |
| Boot limit | **8 checks, 0 failed**; product, 2,856 KiB budget and damaged-member images at 128 MiB; over-budget image still fails in Limine | `cargo xtask bootlimit --tcg`; `docs/evidence/phase66-package-launch/bootlimit/` |
| Apps | **68 checks, 0 failed** over two boots | `cargo xtask apps --tcg --mem 512`; `docs/evidence/phase66-package-launch/apps/` |
| App store | **46 checks, 0 failed** over three boots of one unchanged volume | `cargo xtask app-store --tcg --mem 512`; `docs/evidence/phase66-package-launch/app-store/` |
| Visual | **5 checks, 0 failed**, real 1280x800 composition | `cargo xtask visual --tcg --resolution 1280x800`; `docs/evidence/phase66-package-launch/visual/` |
| UX | **389 checks, 0 failed** over two boots; settled shell audit 0/0 | `cargo xtask ux --tcg --mem 512`; `docs/evidence/phase66-package-launch/ux/` |
| Host | **804 passed, 0 failed across 29 suites** | `cargo xtask test`; `docs/evidence/phase66-package-launch/host-tests.txt` |
| Adversarial | **PASS** (host fuzz, guest sandbox and stress suites) | `cargo xtask adversarial --tcg`; `docs/evidence/phase66-package-launch/adversarial.txt` |
| Browser | **BLOCKED, external environment** | Missing SpiderMonkey shell `build/ext/gecko-build/dist/bin/js`; unchanged and not weakened |

All QEMU runs are sequential on the normal validation lock; host jobs use
`CARGO_BUILD_JOBS=4` and no limit or budget was raised.

Measurement note: an earlier UX run on the intermediate tree stopped after its
first boot with 365 checks and one failure in the fully settled shell audit (16
allocations at 20 repaints and 23 at 40). Both boots were repeated on the final
tree and completed at **389 checks, 0 failed** with 0 allocations at both audit
points. The intermediate log is retained at
`docs/evidence/phase66-package-launch/ux/first-run-transient.txt`; it is not
counted as a pass. The final run is the one represented above.

## Phase 67: desktop performance measurement and Terminal paint cache (3 December 2026)

Phase 67 added reproducible measurements of the real 128 MiB-class QEMU guest
to `cargo xtask bench`, then removed the Terminal's per-paint re-wrapping and
row copying. The method, before/after ranges and the honest noise discussion
are in `docs/PERFORMANCE_DESKTOP_67.md`; raw reports and guest serials are in
`docs/evidence/phase67-desktop-performance/`.

The changed metric is deterministic across three before and three after runs:
Terminal allocations per logged scroll paint fell from **135 to 14** (−89.6%,
zero spread), and launch-window paints fell from a median of **75.6 to 19.1**
(−74.7%). Scroll Terminal layout time fell from a median of **779.5 to 727.0
µs**; launch-window layout from **1,611.3 to 744.7 µs**. Frame-time, input
latency, idle CPU, presentation and launcher-startup numbers stayed inside the
observed host/TCG ranges; no broad frame-time speedup is claimed.

| Gate | Result | Evidence |
| --- | --- | --- |
| Build | **exit 0** | `cargo xtask build`; `docs/evidence/phase67-desktop-performance/gate-build.log` |
| Boot limit | **8 checks, 0 failed** at 128 MiB | `cargo xtask bootlimit --tcg`; `gate-bootlimit.log`, `bootlimit-results.txt` |
| Package flow | **102 checks, 0 failed** | `cargo xtask pkgflow --tcg --mem 512`; `gate-pkgflow.log`, `pkgflow-results.txt` |
| App store | **46 checks, 0 failed** over three boots | `cargo xtask app-store --tcg --mem 512`; `gate-app-store.log`, `app-store-results.txt` |
| Apps | **68 checks, 0 failed** over two boots | `cargo xtask apps --tcg --mem 512`; `gate-apps.log` |
| UX | **389 checks, 0 failed** over two boots | `cargo xtask ux --tcg --mem 512`; `ux-final.log`, `ux-final-serial.log` |
| Visual | **5 checks, 0 failed**, real 1280x800 composition | `cargo xtask visual --tcg --resolution 1280x800`; `gate-visual.log` |
| Host | **804 passed, 0 failed across 29 suites** | `cargo xtask test`; `gate-host.log` |
| Adversarial | **PASS** (host fuzz, guest sandbox and stress suites) | `cargo xtask adversarial --tcg`; `gate-adversarial.log` |
| Browser | **BLOCKED, external environment** | Missing SpiderMonkey shell `build/ext/gecko-build/dist/bin/js`; `gate-browser.log`; unchanged and not weakened |

The first UX run stopped at **365 checks, 1 failed**: the settled shell chrome
audit saw 4 allocations at 20 repaints and 34 at 40, a known transient also
seen in the previous phase. The failed log is preserved as
`ux-first-fail.log`; the gate was not relaxed. The clean rerun completed at
**389 checks, 0 failed**, including the Terminal selection, scrolling,
application paint budget and two-boot persistence checks.

All QEMU gates were sequential. The product build remained inside the
unchanged budgets: **3,207 KiB** kernel boot ELF, **1,480 KiB** reported
initramfs, **1,086 KiB** Browser package module, **5,773 KiB** boot payload;
the 2,856 KiB module budget and 9,216 KiB payload limit were not raised.
The boot-limit product variant reports 1,481 KiB / 5,774 KiB and still boots
at 128 MiB. A formatting-only post-gate edit was compiled successfully with
`cargo xtask build` and `cargo check -p xtask`; it does not change behavior.

## Phase 68: optional applications out of the product boot payload (3 December 2026)

The product boot payload still carried the **1,086 KiB** compressed Browser
Limine module. It was only the one-time migration input for data volumes made
before Phase 64; fresh volumes already carry Browser as a signed package and
install it through StoatPKG. The ordinary `cargo xtask image` now omits the
module. The legacy migration path is preserved as the explicit
`cargo xtask image --upgrade-media` artifact and the `upgrade-proof` gate still
builds and verifies that media.

| | Before | After |
| --- | ---: | ---: |
| Kernel boot ELF | 3,207 KiB | **3,207 KiB (3,284,341 bytes)** |
| Product initramfs | 1,480 KiB | **1,480 KiB (1,515,520 bytes)** |
| Browser package module in product image | 1,086 KiB | **0 KiB** |
| Product boot payload | 5,773 KiB | **4,687 KiB** |
| 2,856 KiB budget image | 7,149 KiB payload | **6,062 KiB payload; boots at 128 MiB** |
| `MODULE_BUDGET_KIB` | 2,856 KiB | **2,856 KiB, unchanged** |
| Product image | 66 MiB | **66 MiB** |

The initramfs contains no Browser, Help, Calculator, About or Code ELF and no
`.sapp` archive. Its remaining packed groups are the core desktop ELFs
(1,304,934 bytes), Terminal C commands (147,129), boot self-test probes
(26,510), home seed documents (1,061) and the third-party notice (530). The
measured member listing and sizing are in
`docs/evidence/phase68-decoupling/`.

`cargo xtask pkgflow --tcg --mem 128` reports **102 checks, 0 failed** on a
128 MiB persistent volume. Code installs at runtime from the signed persistent
repository, launches from the launcher, is listed in the Apps window, opens
through its `.c` association, updates, uninstalls, reinstalls and survives a
reboot. The gate now records both the boot ELF and initramfs before and after
the cycle; `hashes-before.txt` and `hashes-after.txt` are byte-identical:

```
boot_elf  3284341 bytes  f181584d4ab4a810a7c4ba5ae0b3bc5be35ba99000ce4c654b26c1c80e0adccc
initramfs 1515520 bytes  c5825ab6c614301f84e00b7051020ee89b41ad2ca07c0859d7ac4f3fc61a3806
```

`cargo xtask app-store --tcg --mem 128` separately reports **46 checks, 0
failed** over three boots of one unchanged volume: Browser, Help and
Calculator install through StoatPKG from disk, launch and paint, Help updates
and uninstalls, the removal survives a reboot, and the other applications
still work. `cargo xtask upgrade-proof --tcg` reports **25 checks, 0 failed**
for the dedicated legacy media and its pre-Phase-64 fixture.

### Gates on the final tree

| Gate | Result | Evidence |
| --- | --- | --- |
| Build | **exit 0** | `cargo xtask build`; `docs/evidence/phase68-decoupling/build.log` |
| Boot limit | **8 checks, 0 failed** at 128 MiB; unchanged 2,856 KiB budget | `cargo xtask bootlimit --tcg`; `bootlimit.log`, `bootlimit-results.txt` |
| Package flow | **102 checks, 0 failed** at 128 MiB; runtime install/launch/app-centre/association/update/remove/reboot; identical boot ELF and initramfs hashes | `cargo xtask pkgflow --tcg --mem 128`; `pkgflow.log`, `results.txt`, `hashes-before.txt`, `hashes-after.txt` |
| App store | **46 checks, 0 failed** over three boots at 128 MiB | `cargo xtask app-store --tcg --mem 128`; `app-store.log`, `app-store-results.txt` |
| Apps | **68 checks, 0 failed** over two boots | `cargo xtask apps --tcg --mem 512`; `apps.log` |
| UX | **389 checks, 0 failed** over two boots | `cargo xtask ux --tcg --mem 512`; `ux.log`, `ux-results.txt` |
| Visual | **5 checks, 0 failed**, real 1280x800 composition | `cargo xtask visual --tcg --resolution 1280x800`; `visual.log` |
| Host | **804 passed, 0 failed across 29 suites** | `cargo xtask test`; `host.log` |
| Adversarial | **PASS** (host fuzz 99,969 cases, guest sandbox and stress) | `cargo xtask adversarial --tcg`; `adversarial.log` |
| Browser | **BLOCKED, external environment** | Missing SpiderMonkey shell `build/ext/gecko-build/dist/bin/js`; unchanged and not weakened |

Two UX attempts failed the same pre-existing settled-chrome allocation audit
(365 checks, 1 failed: 20 repaints=0/40 repaints=19, then 20=7/40=26). The
failed logs are preserved as `ux-first-fail.log` and `ux-second-fail.log`; the
gate was not relaxed. The third run completed at **389 checks, 0 failed** with
zero settled allocations. All QEMU runs were sequential; host builds used
`CARGO_BUILD_JOBS=4` and no memory or parallelism limit was raised.

Remaining coupling is stated in `docs/BOOT_MEMORY.md` and the Phase 68 evidence
README: only the explicit legacy-upgrade media carries the 1,086 KiB Browser
module; core desktop/shell ELFs and boot self-test probes remain in the product
initramfs by design.

## Phase 69: settled-chrome repaint accounting (3 December 2026)

The UX gate `shell chrome and backdrop settle without allocating` failed on
`40e1edd6` with `40 settled repaints=Some(20)`. The global heap counter had
charged the desktop compositor for allocations completed by other tasks while
it was preempted mid-paint. The audit now attributes allocations to the desktop
task through a per-CPU marker and a separate counter; the global counter and
the `foreign=` remainder are still logged, and the gate thresholds, window and
`20`/`40` checkpoints are unchanged. The toast painter also stopped cloning and
rebuilding its labels every paint, reusing one buffer instead.

`cargo xtask ux --tcg --mem 512` passed three consecutive final-tree runs at
**389 checks, 0 failed**, each with `20=0` and `40=0`. A long-window probe
reached 80 settled repaints with `allocations=0` (backdrop, windows and chrome
all zero) at 12/20/40/60/80. The three passes are `phase69-ux-5.log` ...
`phase69-ux-7.log`; earlier revisions also passed in `-2` ... `-4`, and the
earlier 365-check run with C11-C13 drag timeouts is preserved as
`phase69-ux-1.log`.

The 128 MiB benchmark (TCG, 1280x800, sampled non-preempted frames) changed
idle frame mean 944.1 -> 466.2 us (-50.6%), idle p95 4462 -> 3777 us, drag mean
19.3 -> 16.8 us, scroll mean 829.0 -> 785.5 us; launch window mean was 1043.5 ->
1469.8 us and launch p50 38.6 -> 50.6 ms, while launch p95 improved 77.1 -> 68.4
ms. All-frame means were essentially flat within TCG variance; no launch
speedup is claimed.

Boot artifacts are unchanged in size/hash except for the +104-byte boot ELF
from the new code: boot ELF 3,284,445 bytes `6fda80...`, initramfs 1,515,520
bytes `c5825a...`, budget 2,856 KiB (the 6,062 KiB budget image boots at
128 MiB), product payload 4,687 KiB. `pkgflow` reports 102 checks, 0 failed
with byte-identical artifacts from install through removal.

### Gates on the final tree

| Gate | Result | Evidence |
| --- | --- | --- |
| Build | exit 0 | `docs/evidence/phase69-repaint-accounting/build.log` |
| UX | 389 checks, 0 failed in three consecutive final-tree runs | `phase69-ux-5.log` ... `-7.log` |
| Boot limit | 8 checks, 0 failed; budget unchanged | `bootlimit.log` |
| Package flow | 102 checks, 0 failed; identical hashes | `pkgflow.log`, `artifacts.txt` |
| App store | 46 checks, 0 failed | `app-store.log` |
| Apps | 68 checks, 0 failed | `apps.log` |
| Visual | 5 checks, 0 failed | `visual.log` |
| Host | 804 passed, 0 failed across 29 suites | `host.log` |
| Adversarial | PASS (fuzz 99,969 cases; guest 30 checks) | `adversarial.log` |
| Browser | BLOCKED: missing `build/ext/gecko-build/dist/bin/js` | unchanged |

Full before/after, long-window lines and limits are in
`docs/evidence/phase69-repaint-accounting/README.md`.

## Phase 70: launch responsiveness and retained panel (3 December 2026)

The launch-window regression after Phase 69 came from the retained panel body
being keyed by the global client-presentation counter. A Terminal that
presented on every tick rebuilt the whole frosted panel on every clock tick,
and a package launch queued behind the desktop's current paint. The panel body
is now keyed by window damage intersecting the panel-backdrop strip
(`panel_epoch`), so a client painting below the bar cannot invalidate it. Cached
package images spawn directly in the launching syscall after validation, with
a fallback to the desktop queue for a visible refusal; a cache hit is only used
while the executable still exists at its cached size, so a userspace uninstall
cannot resurrect a removed package. The first boot prewarms the packaged
desktop set into the same bounded 8 MiB / 8-image cache. The boot ELF is linked
with `--icf=all` and RELR relocation packing; the 2,856 KiB budget is unchanged.

On the final exact tree (`cargo xtask bench --tcg --mem 128`, sampled
non-preempted frames), idle mean is **238.6 us**, drag **30.8 us**, scroll
**129.0 us**, launch-window mean **109.0 us**, launch p50 **38.8 ms** and p95
**88.5 ms**. Idle, drag, scroll and launch-window mean improve on both the base
and Phase 69. The p50 target (38.6 ms) is missed by 0.2 ms and the p95 target
(68.4 ms) by 20.1 ms: the first cached spawn costs about 65 ms against 20-30 ms
for later launches. Repeated exact-tree runs ranged from 35.0 to 237.7 ms p50
and 60.7 to 265.6 ms p95; runs taken after a gate matrix also showed drag and
scroll in the milliseconds with idle still near 200 us, which is host
preemption. These are recorded rather than hidden; no launch speedup beyond the
measured numbers is claimed.

The panel tick itself now logs 39-84 us instead of 3-6 ms. UX passed **389
checks, 0 failed**, with settled checkpoints 20 and 40 at `allocations=0`,
`backdrop=0`, `windows=0`, `chrome=0`. Package flow passed **102 checks, 0
failed** with byte-identical boot ELF and initramfs through install, update,
removal and reboot; app store **46/0**; apps **68/0**; visual **5/0**; boot
limit **8/0** at 128 MiB (budget payload 5,994 KiB, product 4,618 KiB); host
**804 passed across 29 suites**; adversarial **PASS** (guest 30 checks). The
boot ELF is 3,214,152 bytes `61d450c3...`; the initramfs is 1,515,520 bytes
`ba0f63b6...`. The browser gate remains blocked by the missing external
SpiderMonkey shell at `build/ext/gecko-build/dist/bin/js` and was not weakened.
All QEMU runs were sequential with `CARGO_BUILD_JOBS=4`.

Evidence and raw logs: `docs/evidence/phase70-launch-responsiveness/`.

## Phase 71: cold launch path and reusable surfaces (3 December 2026)

The first cached launch after boot paid for work that did not belong in the
launch path. `external_plan` enumerated installed packages and searched PATH
before deciding that an unpiped Terminal builtin runs in-process; that scan
cost about 55 ms before the first launch syscall. Unpiped builtins now bypass
the external lookup. The launching syscall hands the CPU to the new leader at
its boundary, and a successful `Window::create` hands it to the desktop so the
window is attached and presented in the launch path rather than a later
compositor turn. Client and compositor frame surfaces are returned to a bounded
6 MiB / 8-entry exact-size zeroed pool at close and resize, so their clear no
longer happens while the next window is starting. Package images remain cached
and the launch log still proves `executable=cached` on the cold launch.

Before the evidence commit, three consecutive exact-tree runs passed (**p50
37.3 / 17.2 / 28.6 ms**, **p95 43.0 / 46.5 / 43.7 ms**; targets 38.6 / 68.4
ms). After committing the implementation, five more standalone runs were taken
on that tree and all are recorded: run 4 passed (12.2 / 23.0 ms), run 5 missed
p50 at 42.0 ms with all three launches 35.0-46.2 ms (p95 46.2 ms), and runs 6, 7 and 8
are the three consecutive committed-tree passes (36.1 / 42.6, 31.3 / 32.9 and
30.8 / 50.0 ms). The first launch ranged from 23.0 to 50.0 ms across those
committed runs and was occasionally as fast as steady state; it is no longer
the 65 ms blocking outlier, but first-touch loader page work still makes it
slower than a warm launch on other runs. That gap, the run 5 miss and all runs
are recorded rather than hidden. The last pass measured idle 193.1 us, drag
50.1 us, scroll 136.8 us and launch-window mean 456.2 us, all inside their
recorded targets; the launch-window mean is higher than Phase 70's 109.0 us and
no improvement is claimed for it.

UX passed **389 checks, 0 failed** with `20=0` and `40=0` settled allocations;
apps **68/0**; visual **5/0**; app store **46/0**; package flow **102/0** with
byte-identical boot ELF and initramfs through install, update, removal and
reboot; host **804 passed across 29 suites**; adversarial **PASS** (30 guest
checks); boot limit **8/0** at 128 MiB. The boot ELF is 3,218,424 bytes
`76f0809...`, the initramfs is 1,515,520 bytes (1,480 KiB) `d23fefc...`; the
2,856 KiB budget and 128 MiB low-memory configuration are unchanged (the 2,855
KiB budget image boots). All QEMU runs were sequential with
`CARGO_BUILD_JOBS=4`. The browser gate remains blocked by the missing external
SpiderMonkey shell at `build/ext/gecko-build/dist/bin/js` and was not weakened.

Evidence and raw logs: `docs/evidence/phase71-launch-cold-path/`.

## Phase 72: first launch materialised at boot (3 December 2026)

The remaining first-launch cost was the loader itself: the package bytes were
already cached, but the first spawn still copied the image into fresh user
pages, applied relocations and built its initial stack while the Terminal and
desktop were waiting. `prewarm_installed_program` now materialises a complete
`LoadedImage` during provisioning and stores it beside the cached `Program`.
The first spawn takes that prepared address space once; later launches use the
ordinary loader. A prepared image is only used while the cached executable
still matches and the initial argv/env match, and the launch log records
`executable=preloaded`. No process shares a prepared address space, and package
operations still invalidate the whole cache.

On the committed tree (`9da2d04f`), the first three-launch run was a
host-contended p50 miss (41.9/42.5 ms with no non-preempted drag frame, 8.5 ms
scroll frames and 277.5 us idle) and is recorded as an outlier. The next three
consecutive runs passed: **p50 15.9 / 11.8 / 11.2 ms** and **p95 16.2 / 14.6 /
12.7 ms**, against targets 38.6 / 68.4 ms. Their per-launch figures were
16.2/15.9/15.0, 10.5/11.8/14.6 and 9.2/11.2/12.7 ms: the preloaded first launch
is now inside the warm-launch spread (and usually the fastest), rather than the
roughly double-cost outlier measured in Phase 71 (50.0/30.8/30.4 ms). Three
pre-commit runs on the same code also passed at 10.4/12.4, 10.6/12.4 and
35.8/41.7 ms. All runs, including the failed outlier and the exploratory surface
prewarm experiments, are stored in `docs/evidence/phase72-preloaded-first-launch/`.

Build, host, UX, apps, visual, app store, package, adversarial and boot-limit
gates all passed on the final tree: host **804/29 suites**, UX **389/0** with
`20=0` and `40=0`, apps **68/0**, visual **5/0**, app store **46/0**, package
**102/0** with byte-identical boot ELF/initramfs through install, update,
removal and reboot, adversarial **PASS** (99,969 host fuzz cases, 30 guest
checks), boot limit **8/0** at 128 MiB. The boot ELF is 3,218,424 bytes
`17d07b2f...`; the initramfs is 1,515,520 bytes (1,480 KiB) `d23fefc...`; the
2,856 KiB budget and 128 MiB low-memory configuration are unchanged (the 2,855
KiB budget image boots). The browser gate remains blocked by the missing
external SpiderMonkey shell at `build/ext/gecko-build/dist/bin/js` and was not
weakened.

The launch-window frame mean in these runs was 7.4-8.1 ms, above the older
1,043.5 us target; those runs sampled full-window paints that were not
preempted, while Phase 71's 456.2 us sampled mostly small damaged frames. The
launch p50/p95 target and first-launch goal are met; no improvement is claimed
for the launch-window frame mean. No GPU acceleration is claimed. All QEMU runs
were sequential with `CARGO_BUILD_JOBS=4`.

## Phase 73: launch-window frame budget resolved by composition (4 December 2026)

> The pre-cache result below is superseded by the cached-animation follow-up at
the end of this file. In particular, its "31-39 full-screen frames" field was
not a per-frame count; the follow-up's corrected counter reports 22-26 actual
frames and a sampled-threshold miss in one run.

The Phase 72 launch-window mean was 7.4-8.1 ms against the historical
1,043.5 us figure. The launch path still uses the preloaded first launch from
Phase 72; this phase adds a client-local damage rectangle to `AppCtx` and
`Window`, so trusted applications that request a partial invalidation repaint
that rectangle instead of the whole client. The Terminal now uses it for focus
changes and caret blinks: a focus change repaints the caret cell and leaves the
window-frame/material animation to the compositor. The bench module records
the damage composition of sampled frames; the protocol is unchanged.

Three exact-protocol runs on the final tree (`4867e7e9`) recorded sampled
launch-window means of **631.0 / 122.9 / 88.5 us**, launch p50 **29.2 / 29.5 /
28.5 ms** and p95 **39.3 / 39.8 / 33.4 ms**. The first launch was 27.1 / 29.5 /
28.5 ms against warm launches 29.2/39.3, 29.3/39.8 and 18.7/33.4 ms, so it
remains in the warm range. All runs are retained, including their host
contention.

The frame-time verdict is not a full-window pass. Only 7-9 of 148-160 launch
frames were sampled; 94-95% were preempted. The samples' largest damage was
6,840 px and none was full-screen, while the runs still painted 31-39
full-screen frames and their all-frame launch means were 30.1-33.6 ms. The
1,043.5 us target itself came from a 10-frame sampled population whose
all-frame launch mean was 28,026.9 us (`phase69-bench-before.log`). The
documented sampled threshold is therefore **PASS** in these three runs, but it
is a different, preemption-selected population from the full launch animation
frames; the full-window frame-time item remains **FAIL** and no threshold or
sampling rule was changed. The partial-client repaint is a real focus/caret
reduction, not a claim that window open/close frames meet 1 ms. This records the
composition proof permitted by the mission instead of claiming a genuine
full-window pass.

Build, host, UX, apps, visual, app store, package, adversarial and boot-limit
gates passed on the same tree: host **804/29 suites**, UX **389/0** with
`20=0` and `40=0`, apps **68/0**, visual **5/0**, app store **46/0**, package
**102/0** with byte-identical boot ELF/initramfs through install, update,
removal and reboot, adversarial **PASS**, boot limit **8/0** at 128 MiB. The
boot ELF is 3,222,520 bytes `87edcf62...`; the initramfs is 1,515,520 bytes
(1,480 KiB) `5ed85af9...`; the budget initramfs is 2,855 KiB and the unchanged
budget is 2,856 KiB. Product payload is 4,627 KiB and budget payload 6,002 KiB.
The identity migration, shared design system, motion vocabulary and
reduced-motion behavior were not changed; UX covers the settled checks. The
browser gate remains blocked by the pre-existing missing
`build/ext/gecko-build/dist/bin/js` and was not weakened. All QEMU runs were
sequential with `CARGO_BUILD_JOBS=4`.

Evidence and all raw runs: `docs/evidence/phase73-launch-window/`.

## Phase 73 follow-up: cached animation surfaces and the corrected frame count (4 December 2026)

The earlier Phase 73 text above records the pre-cache composition result. It
reported "31-39 full-screen frames", but that field was not actually a per-frame
count: `xtask` summed every frame in a one-second sample whose *mean* damage
crossed half the screen. That could label a second full-screen because two
windows were moving. The follow-up adds an actual per-frame counter in the
kernel and parses it directly. The old raw runs remain in evidence with their
old field, but the corrected count is used below.

The implementation on the final code tree `ff92730f` now builds one retained
glass body for an opening window at its final geometry and, for every animation frame, scales that body and the
retained application surface instead of rebuilding shadow/frost or copying the
backdrop. Closing ghosts carry the same body. Animated damage now uses only the
rectangle the animation is drawing, not the union with its final frame; adjacent
damage rectangles are no longer collapsed into a bounding box. The Terminal
caret/focus partial repaint from `4867e7e9` is preserved.

Three exact-protocol runs on the final tree were retained:

| Run | Frames | Sampled | Preempted | Sampled mean | All-frame mean | Damage mean | Full-screen frames (actual) | Sampled full-screen |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| run1 | 168 | 10 | 158 (94.0%) | 1,061.5 us | 30,184.9 us | 383,745.9 px | 26 | 0 |
| run2 | 169 | 9 | 160 (94.7%) | 825.9 us | 29,521.2 us | 456,313.7 px | 26 | 0 |
| run3 | 152 | 7 | 145 (95.4%) | 492.3 us | 28,960.8 us | 354,082.5 px | 22 | 0 |

The preloaded first launch (Terminal command to window open) was 27.6 / 34.2 /
16.5 ms against warm launches 29.2/30.8, 19.5/12.4 and 34.7/30.9 ms. It remains
in the warm-launch spread; run2's 34.2 ms first launch is retained as an
outlier. Launch p50 was 29.2 / 19.5 / 30.9 ms and p95 30.8 / 34.2 / 34.7 ms,
both inside 38.6 / 68.4 ms.

The threshold verdict is **FAIL**, not a pass:

| Threshold | Verdict |
| --- | --- |
| launch p50 <= 38.6 ms | **PASS** |
| launch p95 <= 68.4 ms | **PASS** |
| sampled launch-window mean <= 1,043.5 us | **FAIL**: run1 is 1,061.5 us; run2/run3 pass |
| full launch-frame population <= 1,043.5 us | **FAIL**: 28,960.8-30,184.9 us all-frame mean |

The corrected full-screen count is 22-26 actual frames per run, and every one
of those frames was preempted (`sampled_full_screen_frames=0`). The sampled
frames are caret-sized (maximum 6,840 px), while the all-frame population is
still roughly 29-30 ms. The cached body removes repeated frost/shadow work, but
the remaining full-frame damage is the focus/backdrop material and the large
window extent; TCG host preemption dominates the all-frame wall time. No
threshold or sampling rule was changed, and the failed run was not rerun.

Build, host, UX, apps, visual, app-store, package, adversarial and boot-limit
gates pass on the final tree: host **804/29 suites**, UX **389/0** (`20=0`,
`40=0`), apps **68/0**, visual **5/0**, app-store **46/0**, package **102/0**
with byte-identical boot ELF/initramfs, adversarial **PASS**, and boot limit
**8/0** at 128 MiB. The final boot ELF is 3,222,520 bytes `e858e632...`; the
product initramfs is 1,515,520 bytes (1,480 KiB) `5ed85af9...`; the budget
initramfs is 2,855 KiB and the budget remains 2,856 KiB. The product payload is
4,626 KiB. The browser gate is still blocked by the pre-existing missing
`build/ext/gecko-build/dist/bin/js` and was not weakened. Boot hashes, 128 MiB
boot, identity migration, design system, motion vocabulary, reduced-motion and
StoatPKG persistence are unchanged; the raw logs are under
`docs/evidence/phase73-launch-window/final/`.

## Phase 74: partial client damage (4 December 2026)

Profiling the animated-window path exposed a separate compositor defect: on
every client revision change, `RemoteApp::on_event` called `ctx.invalidate()`
instead of using the additive damage from `crate::gui::take_damage`. A Terminal
caret blink therefore repainted the whole client. The fix calls
`ctx.invalidate_rect(damage)` when a damage rectangle exists; title-only
changes still dirty the frame through the title comparison. The same tree adds
per-stage timing for the animated window's shadow, glass/body, content and
light passes. Only `kernel/src/apps/remote.rs` and `kernel/src/wm/window.rs`
changed.

Three exact-protocol after runs retain every frame:
`CARGO_BUILD_JOBS=4 cargo xtask bench --tcg --mem 128`. The immediate before run is the same tree
without the partial-damage fix; Phase 73 supplies the retained pre-fix guest
log. No threshold or sampling rule changed.

| Idle measurement | before | after run1 / run2 / run3 |
| --- | ---: | ---: |
| all-frame mean | 6,513.1 us | 265.1 / 195.1 / 453.6 us |
| damage mean | 170,620 px/frame | 3,515 / 3,906 / 3,747 px/frame |
| CPU busy | 5.6% | 3.4 / 0.9 / 1.1% |
| Terminal steady-state damage | 225,213 px/frame | 2,406 px/frame in every run |

The damage reduction is 97.7-97.9% in the benchmark mean and 98.9% in the
Terminal's steady-state frames; idle all-frame mean fell 93.0-97.0% and idle
CPU fell to 0.9-3.4% from 5.4-5.6% in Phase 73. These are guest-clock TCG
measurements, not hardware expectations.

Launch-frame sampled means were 615.1 / 7,514.1 / 7,213.8 us, all-frame means
30,103.8 / 28,424.3 / 28,490.5 us, and actual full-screen frames 17 / 19 / 20.
Launch p50/p95 was 43.7/43.8, 10.8/12.3 and 12.0/13.2 ms. The launch p50/p95
thresholds pass, but the sampled threshold **FAILS** in runs 2 and 3 and the
full launch-frame population **FAILS** in every run (28.4-30.1 ms against
1,043.5 us). Run1's 615.1 us comes from 8 sampled frames out of 142; it is not
used to sign off the sampled threshold.

Gates on this tree: build **PASS**; host **804/29 suites**; UX **389/0**;
apps **68/0** over two boots; visual **5/0**; app store **46/0**; package
**102/0** with byte-identical boot ELF/initramfs through install, update,
removal and reboot; boot limit **8/0** at 128 MiB. Adversarial failed its first
run on the documented `ff-jit` global-free-frame check (30 checks, 3 failures)
and passed the unchanged retry **30/0**; both logs are retained. Browser
remains **BLOCKED** by the pre-existing missing
`build/ext/gecko-build/dist/bin/js`. `cargo fmt --all -- --check` fails on
pre-existing unrelated files; neither changed file is in its diff list.

Boot ELF 3,222,520 bytes `0cf7ccd6...` (same size, new kernel code); initramfs
1,515,520 bytes (1,480 KiB) `5ed85af9...`, unchanged; product payload 4,626
KiB. The 2,855 KiB budget initramfs boots at 128 MiB and the **2,856 KiB**
budget was not raised. Identity migration, design system, motion vocabulary,
reduced motion, existing applications and StoatPKG persistence were preserved.
Raw runs and all gate logs: `docs/evidence/phase74-client-damage/`.

## Phase 75: launch-frame full population (4 December 2026)

Phase 75 targeted the remaining launch-frame gate on the Phase 74 tree. The
launch-window budget remains **1,043.5 us** over both the sampled and full frame
populations. Three exact-protocol runs on the final tree
(`CARGO_BUILD_JOBS=4 cargo xtask bench --tcg --mem 128`) measured sampled means
of 7,053.8 / 8,159.4 / 7,261.9 us, all-frame means of 26,045.3 / 29,020.5 /
27,318.2 us, and 20 / 26 / 19 actual full-screen frames. Both launch-frame
thresholds **FAIL** in every run; the full population is 25-28 times over
budget. Launch p50/p95 passes at 10.3/12.0, 10.7/11.9 and 10.8/11.9 ms. No
threshold or sampling rule changed, and the phase does not claim a launch-frame
speedup.

Idle damage is 3,906.2 px/frame in all three runs, idle CPU is 0.8 / 0.8 /
0.9%, and Terminal steady-state damage is 2,406 px/frame in every run, matching
Phase 74. Idle all-frame means are 185.5 / 221.2 / 228.3 us.

Two changes remain. The benchmark now waits for the guest's
`closing window(s) released` line instead of a fixed 350 ms host sleep, so the
previous application's close ghost is no longer charged to the launch phase.
The desktop no longer damages the whole dock bar on a window-list change; only
the taskbar extent (pill and title) is damaged. This removes a redundant
full-bar repaint but does not change the gate result. A focus-deferral/snap
experiment reduced full-screen frames to 3 but failed UX C4-C11 and was fully
reverted; region-coalescing and rect-cap experiments produced no measured
benefit and were also reverted.

Final-tree gates: build **PASS**; host **804/0 across 29 suites**; UX
**389/0**; apps **68/0** over two boots; visual **5/0**; app store **46/0**;
package flow **102/0** with the boot ELF/initramfs byte-identical through
install, update, removal and reboot; boot limit **8/0** at 128 MiB; adversarial
**PASS** on the first run (host fuzz, guest sandbox and stress). Browser remains
**BLOCKED** by the pre-existing missing `build/ext/gecko-build/dist/bin/js` and
was not weakened.

The product initramfs is **1,480 KiB** against the unchanged **2,856 KiB**
budget; optional packages are 3,179 KiB across 4 signed StoatPKG packages on
the persistent data volume, and the product initramfs does not contain Code.
The boot ELF/initramfs stay 3,222,520 / 1,515,520 bytes through package
operations. The 128 MiB low-memory boot still passes. Identity migration, the
shared design system, motion vocabulary, reduced motion, existing applications
and StoatPKG persistence were preserved. `cargo fmt --all -- --check` still
fails on pre-existing unrelated files (167 diffs); neither changed hunk is in
its diff list, and the failure is not reported as a pass. Raw runs and all gate
logs are under `docs/evidence/phase75-launch-full-population/`.

## Phase 75 follow-up: exact launch damage (4 December 2026)

`Region::add` now subtracts existing coverage instead of replacing overlaps
with their bounding union, so a focus change on two overlapping windows stays
two exact rectangles. `MAX_REGION_RECTS` is 64 with the previous conservative
fallback. Focus damage for a newly focused window is queued until after the
springs step; window and closing-ghost damage extents include the frame; only
the taskbar extent changes on a window-list update; dense paint-only damage is
coalesced without changing the presented damage. The benchmark starts its launch
phase on a fresh sample boundary after focusing the Terminal.

Three exact runs of `CARGO_BUILD_JOBS=4 cargo xtask bench --tcg --mem 128`
measured sampled means of 136.6 / 2,095.2 / 134.7 us and all-frame means of
30,033.3 / 28,145.7 / 29,420.8 us. Actual full-screen launch frames are **0 / 0
/ 0**, down from 19-26, and paint time is 120.5 / 1,956.7 / 117.3 us. The
full-screen target passes. The sampled budget passes only in runs 1 and 3, and
the all-frame budget fails in every run; the all-frame mean is not lower than
the 26,045.3-29,020.5 us baseline. Launch p50 is 39.9 / 29.0 / 32.3 ms (run1
fails the 38.6 ms threshold) and p95 is 43.5 / 30.1 / 40.9 ms. The remaining
launch frames are 90-95% TCG-preempted, which is why the full population does
not track composition cost.

Idle damage is 3,515 px/frame in all runs and the Terminal hold is 2,406
px/frame. Idle CPU is 3.6-3.9%, not the 0.8-0.9% of Phase 74; no idle-CPU
improvement is claimed. Final-tree gates: build **PASS**; host **804/0**,
`stoat-gfx` **109/0**, UX **389/0**, apps **68/0**, visual **5/0**, boot limit
**8/0**, adversarial **PASS**, app store **46/0**, package flow **102/0** with
the boot ELF/initramfs byte-identical at 3,231,072 / 1,515,520 bytes. Browser
remains **BLOCKED** by the missing `build/ext/gecko-build/dist/bin/js`. Product
initramfs 1,480 KiB against the unchanged 2,856 KiB budget. Raw runs and logs:
`docs/evidence/phase75-launch-damage-precision/`.

## Phase 76: product hardening and launcher usability (6 December 2026)

The launcher kept only the first 12 entries while the product ships 14 built-in
applications, so Image Viewer and PDF Reader were absent from the default list
and could only be started by typing their names. Rows now size themselves from
the taskbar position (14 rows, 680 px panel, 39 px pitch at 1280x800), all
built-ins are visible, and installed applications beyond one screenful scroll
with the wheel, PageUp/PageDown or the arrow keys. Row text is clipped to the
width it owns, space is reserved for the Pinned tag, and the header places the
mark and title on one band and the search field on the next instead of
overlapping them. Shipped package descriptions were shortened to match the
built-in one-line text.

The full-screen StoatGlass comparison scene is now behind the `glass-lab` Cargo
feature. A product build compiles the 238-line diagnostic out and has no
`Ctrl+Alt+G` binding; `cargo xtask glasslab` still builds the image with the
feature. The desktop tooltip path no longer unwraps a value it has only just
checked, and Settings is described as "Appearance, desktop and mouse".

The boot ELF is **3,226,376 bytes**, 4,696 bytes smaller than Phase 75's
3,231,072, while the initramfs is byte-identical at 1,515,520 bytes (1,480 KiB)
against the unchanged 2,856 KiB budget. Final-tree gates: build **PASS**, host
**804/0 across 29 suites**, UX **389/0**, screenshot scenario **22/0**, visual
**5/0**, boot limit **8/0** at 128 MiB, and package flow **102/0** with the boot
ELF and initramfs byte-identical through install, update, removal and reboot.
Browser remains **BLOCKED** by the pre-existing missing
`build/ext/gecko-build/dist/bin/js`; `apps`, `adversarial` and `app-store` were
not rerun because this pass does not touch their paths. The launcher was
inspected in the captured frame `docs/evidence/phase76-product-hardening/launcher.png`.
Repository-wide `cargo fmt --all -- --check` still reports pre-existing
formatting in unrelated files; the launcher file itself is formatted.

## Phase 77: idle-CPU attribution and idle work removal (6 December 2026)

The 3.6-3.9% idle reading is wall-clock TSC and includes host descheduling. The
same Phase 74 tree and benchmark binary measured 3.3-3.8% in run 1 and 0.8-1.4%
in runs 2-3 with identical guest idle output (`frames=3`, `damage_px=3515`), so
the fourfold spread is host scheduling, not guest code. The pre-fix HEAD measured
1.0-1.3% in fresh runs. The real idle work that remained was measurable: the
network stack walked the interface on every ~16 ms desktop pass even with no
application socket, and the window manager allocated a fresh due-tick vector on
every pass.

`Network::tick` now returns before the interface walk when no application
socket exists, servicing DHCP and link state on a one-second timer instead; the
first user socket restores per-pass polling. The window manager reuses a
`due_scratch` vector for due application ticks. Bench-only counters attribute
passes to log drain, xHCI, housekeeping, network, desktop and window-manager
work; they compile out of the product and add no boot bytes.

Three final-tree runs of `CARGO_BUILD_JOBS=4 cargo xtask bench --tcg --mem 128`
(1280x800, 128 MiB, six-second post-settle window) measured idle CPU **0.9 / 0.9
/ 1.1%** (mean 0.97) against **1.3 / 1.0%** (mean 1.15) on the pre-fix tree and
the 0.8-0.9% Phase 74 baseline. Network polling fell from 1,345-2,015 to 324-565
us per idle second, housekeeping from 2,283-3,304 to 1,178-1,733 us, and idle
allocations remained zero per frame. Launch did not regress: p50 10.5 ms / p95
11.8 ms versus p50 11.5 / p95 13.5 ms, with zero full-screen launch frames.

Final-tree gates: build **PASS**; host **804/0 across 29 suites**; UX **389/0**;
apps **68/0**; visual **5/0**; screenshots **22/0**; adversarial **PASS**; package
flow **102/0**; app-store **46/0**; boot limit **8/0** at 128 MiB. Browser remains
**BLOCKED** by the pre-existing missing `build/ext/gecko-build/dist/bin/js`;
the gate stops before boot. Boot ELF is **3,226,376 bytes** and the initramfs
**1,515,520 bytes (1,480 KiB)** against the unchanged 2,856 KiB budget; package
flow keeps them byte-identical through install, update, removal and reboot. Raw
runs, counters and logs: `docs/evidence/phase77-idle-cpu/`.

Closeout verification reproduced the browser failure on both HEAD and its
parent in separate checkouts: each builds the browser image and seeds the data
disk, then exits 1 at `install_js_helper` for the same repository-relative
missing path `build/ext/gecko-build/dist/bin/js`, with no QEMU boot marker. A
fresh `cargo xtask image` on the committed tree produced a 1,515,520-byte
initramfs (SHA-256 `5ed85af9...`) and the 3,226,376-byte boot ELF artifact, with
`MODULE_BUDGET_KIB` unchanged at 2,856 in both image and package-flow code.

## Phase 78: photographic wallpapers and one JPEG decoder (6 December 2026)

Settings offered four procedural scenes and one photograph. Coast was a
720,000-byte RGB565 bitmap with a 28,800-byte preview. This pass adds four
original nature photographs - Alpine, Rainforest, Meadow and Lagoon - and
stores all five as embedded baseline JPEG decoded by `stoat_gfx::jpeg`, the
bounded decoder that previously lived only in `stoat-client-apps` for the Ring 3
Image Viewer and PDF reader. The decoder is now a `stoat-gfx` feature; the
viewer keeps its `crate::apps::jpeg` path through a re-export and the kernel
enables the same code for the shell, so one decoder serves both instead of a
second kernel-only implementation.

`WallpaperStyle::ALL` has nine entries. The wallpaper strip pages five cards at
a time with pointer chevrons; Tab and Left/Right bring the selected page into
view. The vertical Settings layout is unchanged, and the existing click-the-
third-card gate still selects Midnight. A thumbnail width of 320 px or less
decodes the 160 x 90 preview, so opening Settings does not decode five full
images; the desktop decodes the 800 x 450 image once into the existing
background cache and drops the decoded surface. Picker tests cover page
coverage, layout bounds at the 560 px minimum, and chevron/card hit-testing; a
`stoat-gfx` test decodes all five full-size assets (800 x 450, non-blank).

The five photographs total 598,794 bytes, replacing 748,800 bytes of RGB565.
The product boot ELF is **3,129,112 bytes** (Phase 77: 3,226,376, **-97,264**)
and the initramfs **1,532,416 bytes (1,496 KiB)** (Phase 77: 1,515,520,
**+16,896**), because Ring 3 builds that include the shared wallpaper module now
embed five previews instead of one. `MODULE_BUDGET_KIB` remains **2,856 KiB** in
both image and package-flow code, leaving 1,360 KiB of initramfs headroom; the
image build reports a 4,552 KiB boot payload with no package module.

Final-tree checks: `cargo xtask build` **PASS**; `cargo xtask test` **807/0**;
UX **389/0** (including the 23-tab order through nine wallpapers and the live
Settings controls); package apps **68/0**; `cargo xtask image` **PASS**.
`cargo xtask smoke02` was stopped after two unrelated Files -> Notes steps timed
out at 20 s on a loaded host while other gates were running, so it is not used
as evidence; `bootlimit` was not rerun because the 128 MiB contract and module
budget are unchanged. Raw numbers and hashes:
`docs/evidence/phase78-wallpapers/`.

## Phase 79: a user picture as the desktop wallpaper (6 December 2026)

The Image Viewer can now make the baseline JPEG it has open the wallpaper. A
new ABI 1.23 call, `SET_WALLPAPER` (138), requires the new `WALLPAPER` capability
(bit 4), which is granted to the Image Viewer's process identity only. The
kernel reads the file off the scheduler lock, decodes it with the same bounded
`stoat_gfx::jpeg` decoder the viewer used, refuses anything that is not a
baseline JPEG or is larger than 16 MiB, copies the bytes to
`/home/stoat/.wallpaper.jpg`, and submits `wallpaper = Picture` through the
existing settings channel. The desktop decodes the copy into its background
cache and logs `wallpaper picture path=… image=WxH`; a missing or damaged file
falls back to Forest and is logged.

Settings appends **Your picture** as a tenth card, slot five of the second page,
while the slot exists or is selected. The strip still pages five at a time and
the Settings window and vertical layout are unchanged. Selecting a built-in
style reverts without deleting the picture, which can be selected again. The
selection persists in `stoat-desktop.conf` like every built-in style and is
restored at boot; the picture itself is one fixed kernel-owned slot.

The UX gate drives the real path: `photo.jpg` is opened from Pictures through
Files, **Set wallpaper** is clicked, and the serial log shows
`viewer: wallpaper set`, `desktop: wallpaper picture … image=32x24` and
`wallpaper Picture`. It then selects Midnight, re-selects **Your picture** from
page two and selects Midnight again. The same run still passes the nine built-in
cards and page chevrons. Picker unit tests keep both tab orders (23 stops
without a picture, 24 with it), and the live G8 pass clicks Midnight, the third
card of page one - the same control the standalone click-the-third-card gate
uses.

Final-tree checks: `cargo xtask build` **PASS**; `cargo xtask test` **813/0**;
`cargo xtask ux --tcg --mem 512` **396/0**, including the second boot;
`cargo xtask apps --tcg --mem 512` **68/0**; `cargo xtask image` **PASS**. The
final image has a **3,129,160-byte** boot ELF and a **1,534,464-byte (1,498 KiB)**
initramfs against the unchanged **2,856 KiB** `MODULE_BUDGET_KIB`, leaving
1,358 KiB of headroom; the reported boot payload is 4,554 KiB.

Limitations: only baseline JPEG is accepted as wallpaper (PNG and BMP remain
view-only); there is one fixed picture slot rather than a gallery; a picture
that disappears after selection is logged and falls back to Forest while the
stored selection is left intact. Raw log lines, hashes and sizes:
`docs/evidence/phase79-user-wallpaper/`.

## Phase 80: decoded picture thumbnails in Files (6 December 2026)

`docs/DESKTOP_READINESS.md` lists removable-media mount/unmount and hot-plug
first, then Files thumbnails and modification-time sorting. Removable media is
not one increment in this tree: there is one virtio-blk queue and one data
volume, no USB mass-storage driver, no foreign filesystem reader, no VFS
unmount and no PCI/ACPI hot-plug path. Phase 80 therefore takes the next
independently testable item in the same list, the thumbnail half of item 2,
and leaves modification-time sorting open until `DirEntry` carries a timestamp.

Files now decodes the picture rows that are about to be painted and replaces
the generic file glyph with a 28 x 22 thumbnail. PNG, baseline JPEG and BMP go
through the Image Viewer's existing bounded `decode_image` path rather than a
second decoder; the 16 MiB source limit and the decoders' dimension limits are
unchanged. A per-window cache keeps 48 scaled surfaces, keyed by path and file
size, so scrolling and repainting do not re-read or re-decode, and a failed
decode is cached as a failure so a corrupt file does not cost a read on every
frame. Only visible rows are prepared, and only the scaled surface is retained,
not the decoded original. The feature is compiled into the Ring 3 Files build
with the new `thumbnails` feature; the kernel's shared copy declares the
feature but leaves it off. No ABI call, capability, window size, settings key
or module budget changed.

The UX gate opens the real Pictures folder and asserts the serial log on one
boot:

```
files: thumbnail path=/home/stoat/Documents/pictures/alpha.png image=8x8 bytes=91 cache=1
files: thumbnail path=/home/stoat/Documents/pictures/beta.bmp image=4x4 bytes=102 cache=2
files: thumbnail path=/home/stoat/Documents/pictures/broken.png unavailable reason=PNG chunk is too large
files: thumbnail path=/home/stoat/Documents/pictures/photo.jpg image=32x24 bytes=887 cache=4
files: thumbnail path=/home/stoat/Documents/pictures/unsupported.jpg unavailable reason=unsupported image format; PNG, JPEG and BMP are supported
```

The V0 checks then continue through the existing real-file Image Viewer path
(`alpha.png`, `beta.bmp`, `photo.jpg` and the corrupt/unsupported errors), so
the same Files window and listing remain usable. The two new host tests cover
the aspect-preserving scale into the row box and the bounded, size-keyed cache;
the corrupt-file case is proven by the guest log above.

Final-tree checks: `cargo xtask build` **PASS**; `cargo xtask test`
**815 passed, 0 failed**; `cargo xtask ux --tcg --mem 512` **399 checks,
0 failed** (including the second boot); `cargo xtask apps --tcg --mem 512`
**68 checks, 0 failed**; `cargo xtask image` **PASS**. The final image has a
**3,129,160-byte** boot ELF (unchanged from Phase 79) and a
**1,552,896-byte (1516 KiB)** initramfs, **18,432 bytes** larger than Phase 79
because the Files executable now carries the thumbnail path. The unchanged
**2,856 KiB** `MODULE_BUDGET_KIB` leaves **1,340 KiB** of headroom; the reported
boot payload is 4,572 KiB and the image is 66 MiB.

Limits: there is no modification-time column yet; thumbnails are decoded on the
first paint (a folder of very large photos can pause that paint), are not
persisted across runs, and the legacy in-kernel Files build shows the generic
glyph because it does not enable the feature. The 48-entry cache is per window,
so a second Files window decodes its own visible rows. Raw log lines and
hashes: `docs/evidence/phase80-files-thumbnails/`.
