# Stoat Browser compatibility matrix

Last updated: 9 December 2026 (Phase 62). This matrix records what was actually
observed in a StoatOS guest, not what the engine is expected to support. The
status vocabulary is defined in [README.md](README.md#status-vocabulary).
Everything here is Stoat Browser's own engine; it is **not Firefox, Gecko,
Chromium or WebKit**, and no host browser or screenshot forwarding is involved.

## Sites exercised inside the guest

| Site / URL | Transport | What ran | Result | Verdict |
| --- | --- | --- | --- | --- |
| `kerncode.art` | HTTP | Full page gate: load, external stylesheet, external script handed to the on-disk SpiderMonkey helper, final `pending=0` settle, screenshot | 2,174 nodes, **733 initial items / 21 links / height 11,581**, **469 settled items at height 10,579 px**. `clamp(2.5rem, 6vw, 4rem)` resolves to **58.08 px** at the 968 px page width; the H1 box is `(32,207,800,64)` and paints gradient glyph pixels (run 32 sampled 785 / 3,633 / 2,350 near the three stops, 6,768 total; the gradient is animated, so the per-stop counts vary). Hover transitions are proven on the controlled `/motion.html` fixture. The inline GitHub mark in the *Star on GitHub* button and the download glyph paint. The external script now completes startup with `js ready` and no uncaught error: `navLinks.querySelectorAll` returns live nodes, `IntersectionObserver` observes the reveal targets, and the typing interval's successive `textContent +=` writes reached lengths `[0,1,2,3]` with 20 live DOM changes and **177 subtitle accent pixels after 0** | **PARTIAL**: the styled page, live script and typing mutation run (hover is fixture-verified); the full 50-character typing line is not completed within the 150 s sample because TCG repaints this animated 10,000-pixel page only every tens of seconds. Web fonts are still missing |
| `kerncode.art` | HTTPS | Certificate validation, no bypass | Refused with `the site's certificate is not valid for this address` (the GitHub Pages certificate does not cover the name); no request is sent | **REFUSED CORRECTLY**: a security result, not a render |
| `en.wikipedia.org/wiki/Web_browser` | HTTPS | Last recorded in the Phase 46 perf run (`STOAT_BROWSER_PERF=1`); **not re-run in Phase 52** | Median 4.98 s from navigation typing to first render against the supplied 7.44 s baseline. The article renders without JavaScript | **LAST RECORDED, NOT RE-RUN** |
| `github.com` | HTTPS | Last recorded in the Phase 46 perf run; **not re-run in Phase 52** | Median 5.06 s to first render against the supplied 20.72 s baseline. Static chrome renders; scripted interactions do not exist | **LAST RECORDED, NOT RE-RUN** |
| `youtube.com` | HTTPS | Probed on 24 November 2026 | DNS resolved to `142.251.150.4`, but no HTTP response arrived; the browser showed its own "The server took too long to answer" error after 30 s. It never reached HTML parsing, JavaScript or media | **NOT SUPPORTED YET**: WebSocket, WAVE audio, media elements, canvas 2D and a software WebGL 1 subset now exist, but there is no video codec, MSE/EME or Web Audio, so YouTube video still cannot play |
| `chatgpt.com` | HTTPS | Not run | ES modules, `fetch`/XHR, WebSocket and storage now work, but there is no IndexedDB or service worker, so the app cannot bootstrap | **NOT TESTED, NOT SUPPORTED** |
| `itch.io` HTML5 games | HTTPS | Not run | ES modules, `fetch`, rAF, canvas 2D and a software WebGL 1 subset exist; engines that need full GLSL control flow, WebGL2 extensions or Web Audio still cannot start | **NOT TESTED, NOT SUPPORTED** |
| BrowserBench / WebGL samples | HTTPS | Not run | Software WebGL 1 supports clear, buffers, textures, shader pairs and draw calls; ES modules, `requestAnimationFrame`, `fetch` and XHR work. Full GLSL control flow and WebGL2 are missing | **NOT TESTED, NOT SUPPORTED** |

The gate also loads local fixtures through QEMU user networking; those are not
internet sites and are listed below as standards evidence.

## Web-platform features exercised in Phases 52–57

| Feature | Status | Evidence |
| --- | --- | --- |
| `transition` shorthand and longhands, `all` | WORKING (for the interpolable set) | Host tests cover the shorthand, longhands and slot preservation; `/motion.html` logs a width of **103.5 px at 652 ms** of a 1200 ms transition |
| Transition interpolation | WORKING for width, height, opacity, colour, background colour, transform, shadow, border and spacing values | Midpoint frame painted `#83608b` between `#e53935` and `#1e88e5`; focus background midpoint `#0d75a9`; endpoint `#00aaff` |
| `:hover` | WORKING | Real pointer move on the fixture; ancestors also match |
| `:focus`, `:focus-visible` | PARTIAL | A click on a `tabindex` element reaches width 120 px and height 40 px; `:focus-visible` is currently the same as `:focus` (no input-modality heuristic) |
| `:active` | WORKING | A held left button applies width 120 px to the hit `tabindex` element (and would match its ancestors); logs a 400 ms transition at 100.0 px after 200 ms and paints `#8e24aa`. Release returns to 80 px and `#ff9800`; Space held on the focused element repeats 120 px and clears to 80 px; both releases settle and leave no frame requests. Links navigate on pointer-down, so their active state is not observable |
| Transition frame stop | WORKING | `browser: transitions settled applied=3`; the next 600 ms contains no transition or render line |
| Reveal cascade (`opacity:0` losing to another animation) | WORKING | Host test; kerncode's `.fade-in` no longer hides the H1 while `.gradient-text`'s `gradient-shift` runs |
| Comma-separated animations | WORKING | Host test: two animation groups coexist instead of merging |
| `background-clip:text` / `-webkit-background-clip:text` | WORKING for the engine's linear/radial gradients | Per-glyph coverage; kerncode H1 pixel counts `[36, 3567, 3685]` within 12 of three stops, 13,810 non-background pixels in the `800x64` box |
| `-webkit-text-fill-color: transparent` | WORKING | Needed for the clip; the gradient is painted through the glyph, not as a filled rectangle |
| Keyframe animations and `:nth-child` | WORKING (subset) | `/anim.html`, 6 checks; see Phase 51 records |
| Layout: flex wrap, grid rows and explicit placement, positioned boxes, transforms | WORKING (subset) | `/advanced.html`, and the saved Google home page: `grid-template-rows:minmax(0,1fr)` with three stacked `grid-area:1/1` children produces the 968x200 hero, and the `flex:100%` field inside the centred `max-width` bar is 688x52 at x=140. No floats, `position:sticky` or 3D transforms |
| Length math: `calc()`, `clamp()`, `min()`, `max()` | WORKING (subset) | kerncode's `font-size: clamp(2.5rem,6vw,4rem)` resolves to 58.08 px and a 64 px box (fallback gone); host tests cover nested functions, px/em/rem/%/vw units, negatives and clamping order, and reject invalid expressions. A mixed px/percentage argument list inside `min`/`max` compares at the viewport width |
| Inline SVG (`<svg>`, path, basic shapes, fill/stroke, transforms) | WORKING for the static-shape subset | `/svg.html` geometry, stroke, circle/rect and polygon checks; live kerncode GitHub mark and download glyph. No SVG text, CSS, gradients, `<use>`, filters, clipping or animation; external `.svg` files are not loaded |
| JavaScript / DOM | WORKING for a bounded subset (BLOCKED on this machine: the pinned helper is absent; see §"Supplying the pinned JavaScript helper") | Genuine on-disk SpiderMonkey shell spawned per document over pipes; inline/external scripts in page order, `defer`/`async` ordering, `console.log`/`error`, uncaught exception text, create/append/insert/remove, `textContent`, attributes, `classList`, `style` and id/tag/class lookup mutate the live document and repaint. Element-scoped `querySelector`/`querySelectorAll`, `matches`, `closest`, `getElementById`, `getElementsByClassName`/`TagName`, live `children`/`parentElement`/siblings/`contains`, `dataset`, offsets, `getBoundingClientRect`, viewport/scroll properties and `IntersectionObserver` are exposed; selector support covers type/id/class, attribute operators, descendant/`>` combinators, comma groups and `:first-child`/`:last-child`/`:only-child`/`:empty`/`:nth-child()`/`:first-of-type`/`:last-of-type`/`:nth-of-type()`/`:not()`. There are no sibling combinators (`+`, `~`) or `:has()`, and results are snapshots rather than live `NodeList`s. `/scripts.html`, `/selectors.html` and `/degraded.html` guest checks |
| JavaScript events and event loop | WORKING for the implemented event surface | Persistent helper with `addEventListener`/`removeEventListener`/`dispatchEvent`, capture/target/bubble on initial and script-created nodes, `target`/`currentTarget`, `once`, `preventDefault`, `stopPropagation`/`stopImmediatePropagation`; parser `DOMContentLoaded`/`load`; real hit-tested left-click on release and focused keydown/keyup routed from published guest input. `/interactive.html` checks capture → target → bubble order, `prevented=true`, a throwing listener not stopping a later listener, and ancestor suppression by `stopPropagation`. No page focus/blur/input/submit/resize/scroll events, pointermove/down/up events, default actions or shadow DOM |
| `fetch`, XHR, cookies and Web Storage | WORKING for the implemented surface | `fetch` returns a real `Response` with `status`/`ok`/`headers`/`text()`/`json()`/`arrayBuffer()`, rejects on network and certificate errors, follows redirects and resolves relative URLs; a chunked body is exposed incrementally through `body.getReader()`, and `AbortController` rejects in flight with `AbortError`. Async GET XHR exposes `readyState` 0–4, `status`, `responseText`, `onprogress` and `onload`/`onerror`. `document.cookie` reflects the host cookie jar while `HttpOnly` cookies stay hidden; `localStorage` (5 MiB, persisted in the profile) and `sessionStorage` (per tab) support get/set/remove/clear/key/length. `/webapi.html` checks exact bodies, three increasing stream chunks, abort and bad-cert rejection, a valid TLS fetch, XHR, and persistence across an F5 reload. Request bodies are strings; WebSocket is guest-verified (see its row) but IndexedDB and service workers are not, and CORS on fetch is enforced while script-level mixed-content blocking remains partial |
| JavaScript timers, microtasks and animation frames | WORKING | `setTimeout`/`setInterval` on the measured clock, `clearTimeout`/`clearInterval`, native promise jobs before timers, and `queueMicrotask` on the native job queue. `requestAnimationFrame` is present-driven: the browser sends one frame command per presented frame, runs one callback per frame with that frame's timestamp, and stops asking when no callback is pending; `cancelAnimationFrame` removes one. `/webapi.html` checks a promise and `queueMicrotask` before a `setTimeout` macrotask, an interval cleared by `clearInterval`, four presented rAF frames with timestamps and painted movement, and cancellation. No worker timers or timer clamping/throttling beyond the measured clock |
| ES modules | WORKING for static module graphs | `<script type="module">` is deferred until the document parses; the graph is fetched over the browser's own HTTP/TLS stack with one fetch per URL, every specifier resolves against the importing module (`./`, `../`, `/` and full `https://`), and SpiderMonkey's `parseModule`/`registerModule`/`moduleLink`/`moduleEvaluate` parse, link and evaluate the unchanged bodies. `/modules.html` checks 35 assertions: default, named, renamed and namespace imports, re-exports, `export *`, live bindings, a cycle, an inline module, visible 404 and syntax-error reporting, recovery in later module and classic scripts, one fetch and one evaluation per shared URL, and `this === undefined` with no global leak. No dynamic `import()`, import maps, worker modules or bare-specifier resolution |
| CSS background layers, `background-repeat`, shorthand fit | WORKING, GUEST-VERIFIED | Up to eight bitmap `background-image` layers with per-layer `background-size` (`cover`/`contain`/`100% 100%`/auto), `background-position` percentages and `background-repeat` (`repeat`, `repeat-x`, `repeat-y`, `no-repeat`); a longhand list repeats cyclically across layers and the `background` shorthand reads `position/size` and repeat keywords. A gradient declared before the first bitmap paints as an overlay on top of the images. Host tests cover layer splitting, the gradient-offset layer indexing and cyclic longhands; `/tiles.html` in run 10 painted the same 64x48 quadrant at (24,20), (88,20) and (24,68) of a 200x120 box and left white beyond one tile with `no-repeat`. No `background-attachment`, non-percentage position lengths, `image-set()` or gradient tiling |
| `overflow` clipping (`hidden`, `clip`, `-x`/`-y` longhands) | WORKING, GUEST-VERIFIED | A box with `overflow:hidden`/`clip` clips every descendant to its padding box. `/overflow.html`: a 200x200 child inside a 40x20 box paints only its 40x20 corner; the nested clip intersects the outer 120x60 clip (grey, not red, at 60 px right and 30 px down; white beyond the outer edge); a positioned child is cut at the container edge; a `transform: translate(40px,40px)` layer paints inside the clip and is white past its bottom edge; `overflow:clip` clips identically. `visible`/`auto`/`scroll` parse; `auto`/`scroll` clip like `hidden` because there is no scroll container |
| `::before` / `::after` generated boxes | WORKING, GUEST-VERIFIED | String-literal `content` (including `''`) generates a real box inserted as the first/last child, laid out by the normal block/inline/flex paths and painted with its own `background`, `color`, width/height, margin and padding. `content: none`/`normal` generate nothing; an empty string keeps the declared size (clearfix/icon pattern). `/pseudo.html`: a 60x14 `::before` above the text and a 40x10 empty `::after` directly below it, an empty `::before` of 50x18 that grows its empty parent, `content:none` with no probe and no pixels, and an inline-block `::before` painted inside its line box. No `counter()`, `attr()`, `url()` or quote keywords |
| Heavy media page (large DOM, JPEG/GIF/PNG, continuous animation) | WORKING, GUEST-VERIFIED (2 wall-clock timing checks fail) | `/heavy.html` in run 91: 7,073 nodes, 10,091 settled items, 24 baseline/progressive JPEG `<img>` bitmaps and 8 CSS background bitmaps all decoded, with 24 + 8 painted and 0 missing. Full load `nav_ms=4306` (run 54: 5,572; run 38: 8,842; run 35: 24,865); the HTML arrived gzip-compressed (7,268 wire bytes, 175,809 decoded; `total_ms=244`). One 320x240 JPEG decode is 12-81 ms. Ten animation frames used **3 ms of CPU on average (5 ms maximum)** and arrived **24 ms** apart on average; the maximum wall frame cost is **66 ms** and the maximum interval **74 ms**, so the 50 ms and 25 ms wall checks fail. A per-thread CPU counter, a 61 ms `poll_event` wait, a 32 ms present that used 0.73 ms CPU, and 74 ms walls against 5 ms CPU show the single-vCPU host schedule, not browser work. The present damage is the badge rect `834,129,146,115` (16,790 px), clipped to the window, not the full page. The last progressive tile and the last PNG background passed their quadrant samples, and two screenshots 750 ms apart differed by 5,613 pixels. The pinned JavaScript helper is still absent |
| Progressive JPEG (SOF2) | WORKING, GUEST-VERIFIED | The shared JPEG decoder applies spectral-selection and successive-approximation scans (DC/AC first and refinement, EOB runs, restart markers) and reconstructs component planes at the end. Host tests decode a 64x48 4:2:0 colour fixture and a 61x45 greyscale fixture with block padding; `/media.html` in run 33 fetched the 614-byte progressive file, logged `64x48 jpeg decoded layout=preserved`, and painted its red, green, blue and white quadrants inside the probe box `(140,87,128,96)`. Arithmetic-coded, CMYK and 12-bit JPEG are still refused |
| WebSocket | WORKING, GUEST-VERIFIED | Real RFC 6455 client: masked frames, fragmentation, ping/pong, closing handshake, SHA-1 accept check, subprotocols, cookies and origin; `ws`/`wss` reuse the browser's TCP/TLS path, a secure page cannot open `ws`, and one message is bounded at 1 MiB. Host tests cover the RFC accept key, frame codecs, fragmentation, close codes and bounds. `/subsystems.html` in the QEMU/xtask guest opened `ws://10.0.2.2:8084/echo`; the host received the 308-byte handshake and the 19-byte masked text frame `stoat-ws-ping`, the page logged `ws-open=1` and `ws-message=stoat-ws-pong`, and the close logged `ws-closed=1000` with a FIN (`CloseWait`), not a reset. The fixture server must call `set_nonblocking(false)` on a Windows accepted socket: without it the first read returns `WouldBlock`, the server closes, and the late handshake gets a TCP reset |
| IndexedDB, service workers | NOT IMPLEMENTED | — |
| WebGL 1 | PARTIAL, SOFTWARE | `getContext("webgl")` returns a software context: clear, viewport/scissor, depth, cull, alpha blending, buffers and attributes, textures, shader compile/link and drawArrays/drawElements. Shaders use a bounded GLSL ES 1.00 expression subset (no control flow, user functions or preprocessor); WebGL2, extensions and GPU acceleration are not present. Verified by a standalone Node harness (clear, a matrix-transformed triangle and shader rejection). `/subsystems.html` in the guest created the context, compiled and linked both shaders, drew with `webgl-error=0`, and the framebuffer showed the clear colour and the uniform-transformed orange triangle inside `(10, 46, 200, 120)` |
| Web fonts, WebP/APNG | NOT IMPLEMENTED | Inter and JetBrains Mono only; PNG, baseline and progressive JPEG and first-frame GIF rasters are supported, with layered, tiled CSS `background-image` bitmaps |
| HTML5 media, MSE, Web Audio | PARTIAL | `<audio>`/`<video>` are replaced elements with play/pause/currentTime/volume/mute/loop and events. RIFF/WAVE PCM (8/16/24/32-bit integer or 32-bit float, mono/stereo, resampled to 48 kHz stereo) plays through the system mixer; `/subsystems.html` decoded and started a 2 s WAV, and QEMU's AC'97 recording held non-silent PCM (1,422,184 samples above the threshold, peak 8400). `<video poster>` paints its image. MP4/WebM, VP8/VP9, H.264, AV1, AAC/Opus, MSE and Web Audio are not implemented; an unsupported video shows a neutral player box and an error |
| Canvas 2D | IMPLEMENTED, NOT RE-RUN IN THIS PASS | A per-element backing store rasterises fills, strokes, paths, arcs, line joins/caps, linear and radial gradients, `globalAlpha`, save/restore, transforms, `drawImage`, `fillText`/`strokeText` with the bundled faces, `getImageData`/`putImageData` and a PNG `toDataURL` over the helper protocol (`canvas.rs`), and the compositor paints it into the layout box. The `/canvas.html` fixture sits in the helper-gated JavaScript section, so it could not run while the helper is absent |
| WebGL2, WebGPU | NOT IMPLEMENTED | `getContext("webgl2")` returns null; WebGL 1 is the software subset above |
| Cookies, HTTP cache, HTTP/1.1, gzip/deflate, verified TLS | WORKING | Earlier phases; TLS 1.2/1.3 with certificate and hostname checks |
| HTTP/2, Brotli, service workers, IndexedDB | NOT IMPLEMENTED | — |

## Fixtures run by `cargo xtask browser --tcg --mem 1024` (run 38, 9 December 2026)

| Fixture | Result |
| --- | --- |
| `/heavy.html` | 12 heavy-page checks, 2 FAIL (both wall-clock): 7,073 nodes, all 32 distinct bitmaps decoded, 24 `<img>` + 8 background bitmaps painted with 0 missing, `nav_ms=4306`, gzip HTML decoded, every heavy URL served, last progressive JPEG quadrants, last PNG background quadrants, ten frames at `avg_ms=10` wall / 3 ms CPU, `avg_interval_ms=24`, and 5,613 pixels changed between animation screenshots; `max_interval_ms=74` and `max_ms=66` fail their 50/25 ms limits while the frame used 5 ms CPU |
| `/svg.html` | PASS, 4 checks: 40x40 check path, 40x40 circle/rect and 80x40 polygon geometry from attributes and viewBox; red stroke coverage at the vertex and no stroke in the corner; blue fill and white cut-out inside the disc with no blue outside the viewBox; green polygon centre with no green outside |
| `/motion.html` | PASS, 13 checks: base styles, measured midpoint width and colour, painted midpoint, settled colour and frame stop, idle no-frame window, reversal, clicked `:focus` + `:focus-visible`, held pointer press applying `:active` with a measured midpoint, release clearing to the base state, idle after release, Space-held keyboard activation and key-release clearing |
| `/anim.html` | PASS, 6 checks (Phase 51): animated width with and without delay, opacity, translation, colour, `:nth-child` stagger, settle line |
| `/advanced.html` | PASS: flex wrapping, positioned boxes, rotation, translate/scale, gradients, radius, shadow, opacity, z-index |
| `/vars.html` | PASS: `:root` inheritance, nested inheritance, fallback, cycle/`initial`, var-driven gradient/radius/shadow/z-index |
| `/scripts.html` | PASS: inline and external `console.log` in document order, uncaught `fixture-boom`, class-driven green repaint, script-created magenta `#js-box` sampled from the framebuffer |
| `/selectors.html` | PASS, 18 checks: `querySelector`/`querySelectorAll` hit a live node and return `null`/an empty result on a miss; `getElementById`, `getElementsByClassName`, `getElementsByTagName`, attribute, descendant (`#outer #querybox`), child and element-scoped queries hit; `matches` and `closest` resolve; `classList`/style/attribute/text mutation paints the queried box green; a `getBoundingClientRect()` issued immediately after a width change reads back 220 px; a real click on the queried button runs its listener and repaints the queried box orange |
| `/interactive.html` | PASS: parser `DOMContentLoaded`/`load`, persistent `js ready`, capture → target → bubble order, `preventDefault`, `stopPropagation` suppressing the ancestor while a later target listener survives, real hit-tested click repainting green, focused keydown/keyup, promise microtask before an 8000 ms timer, defer/async DOM mutations, and the timer's orange repaint |
| `/modules.html` | PASS, 35 checks: a 16-file static graph over the harness network; default/named/renamed/namespace imports, re-export, `export *`, live bindings, child/up/absolute/full-URL/HTTPS specifiers, a cycle, an inline module, `module-this-undefined=true`, recovery after a 404 and a syntax error, `GET /modules/dep.js count=1`, one `dep-evaluated` line, and a TLS-fetched module |
| `/webapi.html` | PASS: `fetch` exact bodies, header and relative/redirected URLs; chunked and gzip framing; a `ReadableStream` reader delivering 10/20/31 cumulative bytes in three chunks; `AbortError` rejection and a bad-certificate `TypeError`; a valid HTTPS fetch; async XHR status 200, readyState 4, progress and body; localStorage, sessionStorage and cookies surviving an F5 reload with a fresh shell; four presented rAF frames with timestamps, painted movement, cancellation, and promise/`queueMicrotask` before a timer macrotask |
| `/tiles.html` | PASS (run 10): a 64x48 four-quadrant PNG with `background-repeat: repeat` covers a 200x120 box; the top-left quadrant's colour `[18,52,86]` is painted at (24,20), one tile right at (88,20) and one tile down at (24,68). The same bitmap with `background-repeat: no-repeat` paints one copy and is white at (88,20) |
| `/overflow.html` | PASS, 4 checks: `overflow:hidden` clips a 200x200 nested child to the inner 40x20 padding box, the nested clip intersects the outer 120x60 clip rather than replacing it, a positioned child is cut at the container edge, a transformed layer is cut at the bottom edge, and `overflow:clip` behaves the same |
| `/pseudo.html` | PASS, 4 checks: a block `::before` (60x14) is laid out above the content and painted, an empty `content:''` `::after` (40x10) sits directly below it, `content:''` still takes a declared 50x18 size and grows its parent, `content:none` produces neither a probe nor pixels, and an inline-block `::before` paints in its line box |
| `/media.html` | PASS: the baseline JPEG, the progressive JPEG and the first-frame GIF decode at their intrinsic sizes and keep `layout=preserved`; their quadrants paint; the cover background fills its 160x120 box and the contain background leaves white side bars. Run 33 added the progressive JPEG decode and pixel checks; the probe box was `(140,87,128,96)` |
| `/degraded.html` | PASS: with the helper removed through the guest Terminal, the page reports `SpiderMonkey helper is not installed` and does not execute its script |
| `/google-home.html` | PASS, 7 checks: the saved 149,589-byte `www.google.com` home document (all eight `<script>` blocks removed) lays out a 968x200 hero, a 500x200 logo box and a 688x52 search bar at x=140 of 968; the bar is centred to the pixel and its rounded border paints `[218,220,224]`; the page requests its own 2,823-byte stylesheet and its doodle from their full URLs, the stylesheet's `margin-left:16px` moves a live probe box from x=0 to x=16 (the fixture drops the inline duplicate of that one declaration, so only the external sheet supplies it), and the doodle bitmap is the served 289-byte 64x48 GIF, decoded and filling its 500x200 box with 25,000 pixels in each quadrant. Host checks assert the textarea's 8 px `transparent` bottom border paints no dark pixels, a control's fill comes from the page, the apps-grid icon is 24x24, and the Sign in pill's right edge is inside the 968 px viewport (run 100 screenshot shows the clean dots and the complete pill) |
| `www.google.com` (live) | PARTIAL: on a diagnostic run the document loaded in **2,862 ms** (35,857 wire / 94,220 decoded bytes, 107 nodes, 27 items). Runs 99-113 loaded it again in about 10 s; the run 113 screenshot shows the real logo, Gmail/Images header, a clean 3x3 apps icon, a complete Sign in pill, the search field, both buttons and the footer. The gate probes it as evidence only, because it needs outside network access |

The last run with the helper present was **245 checks, 0 failed, exit 0** over two boots. On 9 December 2026 the
helper was absent, so run 113 reported **171 checks, 0 failed, 1 blocked**: the blocked entry is
the JavaScript/canvas section and names the missing pinned helper. The heavy animation's wall-clock checks
run three consecutive windows and all pass: **10/13, 10/16 and 10/14 ms** average/maximum gap at
**1/3, 1/3 and 1/2 ms** average/maximum cost, with about 0.8 ms of CPU per frame. The earlier 9-13 ms cost was
measured to be the animated layer re-rendering its static shadow and text every frame; the layer is now cached
and only the transform/opacity blit runs per frame (paint phase 4.1 ms → about 0.5 ms). A full layout clears the
cache; host tests cover a restyled layer, a resized layer and a nested animated child.
The heavy page now includes a nested animated element. It changes 4,682 pixels between screenshots, and both
its outer and inner colours paint; before the damage walker was fixed, a nested animation fell back to a
one-pixel present and did not repaint. The saved Google document passes every check, including the host checks
for the 24x24 apps icon and the fully visible Sign in pill. The live Google probe loaded in runs 99-113 (about
10 s) and its screenshot shows the logo, header, clean icon, complete pill, search field, buttons and footer.
A TLS check race was fixed by waiting for the error page title before reading its reason. The live kerncode hero
checks run only when that site's own title loads; a captive portal page is recorded and the document-specific
asserts are skipped. Host tests: **239 browser, 47 xtask**. Raw evidence:
`build/browser-heavy-run113-final.log`; the before sample is `build/browser-heavy-run79.log` and run 35.

## Supplying the pinned JavaScript helper

The browser does not interpret JavaScript itself. It verifies and spawns the
on-disk shell at `/home/stoat/.stoat-browser/js` (`HELPER_PATH` and
`HELPER_SHA256` in `kernel/src/apps/browser/js.rs`). The expected artifact is a
**stripped static x86-64 ELF64, 18,079,616 bytes, linked at 0x400000, SHA-256
`28999cf56937312d8d175c4fd327f24fbec374bbc943003e051055357da938f0`**. The gate
reads it from `build/ext/gecko-build/dist/bin/js` and
`install_js_helper` copies it onto the data disk; a different size, ELF layout
or digest is rejected, so a substitute engine is not usable.

The recorded build route is:

1. Install the Visual Studio 2022 x64 build tools and Ninja (the Windows build
   is the pinned host route).
2. Get LLVM `22.1.8` at `ca7933e47d3a3451d81e72ac174dcb5aa28b59d1` into
   `build/ext/llvm-runtimes`, expand the sparse checkout with `llvm clang cmake
   third-party` (and `lld` if wanted), apply
   `toolchain/llvm/0001-stoatos-target.patch`, and run
   `cargo xtask toolchain-build` to produce `build/llvm-build/bin/clang.exe`.
3. Get `mozilla/gecko-dev` at
   `5836a062726f715fda621338a17b51aff30d0a8c` into `build/ext/gecko-dev` and
   apply `toolchain/mozilla/0001-stoatos-target.patch`,
   `0002-spidermonkey-configure-and-ostream.patch` and
   `0003-stoatos-js-shell-runtime.patch` (the recipe is in
   `toolchain/mozilla/README.md`).
4. Configure the StoatOS target into `build/ext/gecko-build` with the patched
   clang and the sysroot, then run `cargo xtask mozilla-native --tcg --mem
   1024`; it builds the native `libjsrust.a`, relinks, strips and runs the
   26-check JavaScript/WebAssembly suite. The shell must reproduce the digest
   above.
5. Copy `build/ext/gecko-build/dist/bin/js` to the guest data disk at
   `/home/stoat/.stoat-browser/js` (the browser gate does this through
   `install_js_helper`).

This machine cannot complete that route: `build/llvm-build` is absent, the
LLVM checkout is runtime-only (271 MB; no `llvm/CMakeLists.txt`), and neither
the Visual Studio x64 build tools nor Ninja is installed. `cargo xtask
mozilla-native` stops at gate 1/4 with no `build/ext/gecko-dev`
(`build/mozilla-native-attempt.log`); `cargo xtask toolchain-build` stops with
the LLVM source missing (`build/toolchain-build-attempt.log`); `cargo xtask
firefox-target` reports no StoatOS clang (`build/firefox-target-attempt.log`).
The exact source archive was still fetched from GitHub: 919,170,999 bytes,
SHA-256 `11f1ea9ff3184d34e17ec17a58c0c5b9b0f3ad00ab0afa3502e62cec73f40e9a`
(`build/ext/gecko-dev.tar.gz`, `build/gecko-fetch.log`). No 18,079,616-byte
file or matching digest exists under `build/`; the data images contain only the
profile path `/home/stoat/.stoat-browser/js`, not the shell.

## Reproduce

```
cargo test -p stoat-client-apps --lib --offline
cargo test -p stoat-gfx --lib --offline
cargo xtask browser --tcg --mem 1024
cargo xtask bootlimit --tcg
```

## What this matrix does not claim

* YouTube, ChatGPT, github.com's interactive features, itch.io games and
  BrowserBench/WebGL samples do **not** work. The engine has a bounded DOM
  JavaScript subset with listeners, timers, promise jobs, element-scoped
  selectors, `fetch`/XHR, WebSocket, Web Storage, static ES modules, present-driven
  rAF, canvas 2D, WAVE media and a software WebGL 1 subset, but no IndexedDB,
  service workers, video codecs or full WebGL; no result for them is implied by
  the kerncode rows.
* The kerncode page is not pixel-comparable with Firefox. Missing web fonts
  change its typography; the script now runs to its ready state without an
  uncaught error, but TCG only completed three characters of its typing effect
  in the sampled window (the mechanism and repaint are proven, the full line at
  60 fps is not). Inline SVG is limited to static shapes (no SVG text, CSS,
  gradients, filters or `<use>`), and a mixed px/percentage `min`/`max`/`clamp`
  list compares at the viewport width.
* `kerncode.art` over HTTPS is refused because of its certificate name. That is
  correct validation behaviour, and no bypass exists.
* Only QEMU/TCG was used. No physical hardware and no GPU acceleration were
  tested. CPU/RSS sampling and a same-hardware Firefox comparison were not
  performed.
