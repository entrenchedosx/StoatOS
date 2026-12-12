# Stoat Browser

Stoat Browser is a native web browser for StoatOS. It is **StoatOS's own browser engine, not Firefox, Gecko,
Chromium or WebKit**: the HTML parser, CSS engine, layout engine, HTTP client and user interface are new code in
this repository. It runs as an isolated Ring 3 program (`/bin/stoat-browser.elf`). It ships as a signed StoatPKG
package: Apps installs it into `/home/stoat/Applications/`, after which it has a launcher entry and a desktop
icon like the other applications.

**Last gate (10 December 2026, not re-run since):** run 121 reported 385 checks, 0 failed, 0 blocked over two boots. The SpiderMonkey
helper was present at `build/ext/gecko-build/dist/bin/js` (18,079,616 bytes, SHA-256 `28999c…`).

It is a real browser for small and medium, increasingly scripted websites, over HTTP and verified HTTPS. It
now executes page JavaScript in a genuine, separately spawned SpiderMonkey shell with a persistent event loop: DOM
event listeners, capture/bubble dispatch, browser-routed click and keyboard input, parser load events, measured
`setTimeout`/`setInterval`, native promise microtasks, present-driven `requestAnimationFrame`, Promise `fetch` with
streamed bodies and abort, async `XMLHttpRequest`, host-backed cookies/localStorage/sessionStorage, and real ES
modules with static imports/exports, re-exports, live bindings, URL resolution and cycles are real. It
is **not** a modern web browser: IndexedDB and service workers are still missing. WebSocket, `<audio>`/`<video>`
elements with WAVE audio playback and a software WebGL 1 subset now exist, but video codecs, MSE, Web Audio and
WebGL extensions do not (canvas 2D has its own rasteriser); PNG, baseline and progressive JPEG and GIF (first frame) rasters plus
layered, tiled CSS background images are decoded, and inline SVG is limited to static shapes. Most of today's internet
will not look right in it. The [Firefox port assessment](FIREFOX_PORT.md) records why porting a full engine is blocked on this machine.

> **Related claims — keep these separate.** This page owns the Stoat Browser (own engine).
> [BROWSER_PORT.md](BROWSER_PORT.md) owns the **BLOCKED** Chromium port and its runtime prerequisites. Mozilla work is
> not this browser: [FIREFOX_PORT.md](FIREFOX_PORT.md), [FIREFOX_REQUIREMENTS.md](FIREFOX_REQUIREMENTS.md),
> [NSPR.md](NSPR.md), [NSS.md](NSS.md) and [RUST_NATIVE.md](RUST_NATIVE.md). HTTPS here is the browser's own
> rustls stack, not Mozilla NSS TLS. The canonical claim index is [docs/README.md](README.md), under *By task*.

## What works (guest-verified by `cargo xtask browser`)

| Area | Status |
| --- | --- |
| Launch from the desktop icon by double click, window, close, relaunch | WORKING AND GUEST-VERIFIED |
| HTTP/1.1 over the guest TCP stack: DNS, connect, request, `Content-Length`, chunked bodies, close-delimited bodies, redirects (301/302/303/307/308, at most 8) | WORKING AND GUEST-VERIFIED (against a local server through virtio-net) |
| HTTP/1.1 keep-alive and a bounded idle socket pool (at most 6 idle sockets, keyed by scheme/host/port, 30 s), DNS cache (32 hosts, 120 s), six concurrent stylesheet fetches with deduplication and cancellation | WORKING AND GUEST-VERIFIED: six sheets start within one poll window and a second request reuses the first connection; a warm page makes zero requests |
| `gzip`/`deflate` response decoding with CRC/size verification and an 8 MiB decoded cap | WORKING AND GUEST-VERIFIED in the Ring 3 browser, with host tests for round trip, corruption and decompression bounds. The in-kernel browser is compiled only for the `legacy-desktop` feature; the product kernel does not include it |
| In-memory HTTP cache (16 MiB, 4 MiB per entry): `Cache-Control: max-age` freshness, `ETag`/`Last-Modified` conditional revalidation, 304 handling, eviction; responses with cookies, `Set-Cookie`, `private`, `no-store` or a non-`Accept-Encoding` `Vary` are never cached | WORKING AND GUEST-VERIFIED: a warm navigation served seven hits with zero new requests |
| HTML: tokenizer and tree builder for headings, paragraphs, lists, tables, links, forms, `<pre>`, entities, implied end tags | WORKING AND GUEST-VERIFIED |
| JavaScript: the genuine SpiderMonkey shell (`/home/stoat/.stoat-browser/js`, 18,079,616 bytes, SHA-256 pinned) is read from the writable data disk, verified, and spawned as a separate Ring 3 process per document through the kernel-enforced `SANDBOX_SPAWN` policy (dedicated root `/home/stoat/.stoat-browser`; no network, DNS, clipboard, window, spawn or exec authority; frame, thread and process-tree quotas) over pipes. Scripts execute in page order; external `<script src>` bodies are fetched before the helper starts, `defer` scripts follow classic scripts and `async` scripts follow deferred ones (because the helper launches only after every fetch, async is not claimed to run at fetch completion). The helper is persistent: `document`, elements and `window` expose `addEventListener`/`removeEventListener`/`dispatchEvent` with a real capture/target/bubble path, `target`/`currentTarget`, listener `this`, `once`, `preventDefault` and `stopPropagation`; `DOMContentLoaded` and `load` are dispatched by the parser host, and real published click and keydown/keyup input is routed in from StoatOS after layout hit-testing. `setTimeout`/`setInterval` fire on the browser's measured clock, native promise jobs are drained before timers, and a helper crash or throw is isolated from the browser frame loop. A `<script type="module">` is deferred until the document parses; the driver fetches the whole static import graph over the browser's own HTTP/TLS stack (four requests at a time, one fetch per URL), resolves every specifier against the importing module's URL through the host, rewrites only the specifier strings to private registry keys, and lets SpiderMonkey's `parseModule`/`registerModule`/`moduleLink`/`moduleEvaluate` parse, link and evaluate the otherwise unchanged bodies. Import order, cycles, re-exports and live bindings are the engine's semantics, not a shim. `console.log`/`error` reach the browser log; an uncaught exception is reported with its message; created/appended/inserted/removed elements, `textContent`, attributes, `classList`, `style` and `id`/tag/class lookup produce protocol operations applied to the live `Document`, then trigger the real cascade, layout and repaint. Element-scoped `querySelector`/`querySelectorAll` (Phase 57: type, id, class, the six attribute operators (equality, prefix, suffix, substring, word and dash match), descendant and `>` combinators, comma groups and `:first-child`/`:last-child`/`:only-child`/`:empty`/`:nth-child()`/`:first-of-type`/`:last-of-type`/`:nth-of-type()`/`:not()`), `matches`, `closest`, `getElementById`, `getElementsByClassName`, `getElementsByTagName`, live `children`/`parentElement`/siblings/`contains`, `dataset`, offsets, a dynamic inline `style` proxy, `classList`, attribute/text setters, `getBoundingClientRect`, `window.innerWidth`/`innerHeight`/`scrollX`/`scrollY`/`scrollTo` and an initial-only `IntersectionObserver` are exposed; geometry queries force one fresh layout when the batch mutated the document, then answer synchronously between protocol batches. The 18 MB shell never enters the initramfs | WORKING AND GUEST-VERIFIED: `/scripts.html` asserts inline/external console output in order, `fixture-boom`, a class-driven green repaint, and a script-created magenta box sampled from the framebuffer; `/interactive.html` proves parser load listeners, capture/target/bubble ordering, `preventDefault`, `stopPropagation`, a real hit-tested click mutating the live DOM to green in the framebuffer, a listener throw that does not stop the later listener (cyan pixels), focused keydown/keyup, native promise-before-timer ordering, a deferred and an async external script mutating their boxes, and an 8000 ms timer that paints orange after the delay. `/selectors.html` checks element-scoped hits and misses, `matches`/`closest`, descendant/scoped queries, `classList`/style/attribute/text mutation, a post-mutation `getBoundingClientRect()` that reads back the changed width (220 px), and a click on a queried node that repaints the live document. On live kerncode the external script now reaches `js ready` with no uncaught error, successive `textContent +=` writes grow the hero subtitle (lengths `0,1,2,3`) and paint 177 accent pixels after 0, and the nav still logs a hover transition. `/degraded.html` removes the helper through the guest Terminal and asserts a clear `SpiderMonkey helper is not installed` diagnostic without executing the script or crashing. `/modules.html` checks a 16-file graph: default, named, renamed and namespace imports, re-exports, `export *`, live bindings, child/up/absolute/full-URL/HTTPS specifiers, a cycle, an inline module, recovery after a 404 and a syntax error, one fetch and one evaluation per shared URL, and `this === undefined` with no global leak (35 checks). This is a real protocol boundary, not a complete DOM binding: WebSocket, canvas/WebGL and WAVE media are supported, but IndexedDB and service workers are not, and there is no dynamic `import()`, import map or worker module (a bare specifier is joined as a relative URL instead of being resolved through an import map), no event default actions or page focus/blur/input/submit events, and no sibling combinators (`+`, `~`) or `:has()` in the selector engine. The helper is persistent after startup, so the old 30 s startup limit applies only until `READY`; there is one content process per document rather than per origin, and origin isolation is enforced by the browser's fetch/response policy and origin-keyed storage rather than by a process per origin |
| Asynchronous web APIs: `fetch()` returns a Promise for a real `Response` (`status`, `statusText`, `ok`, `url`, `redirected`, `headers.get`/`has`/`forEach`, `text()`, `json()` and `arrayBuffer()`), rejects on network and certificate failures, follows redirects, resolves relative URLs, and streams a chunked or close-delimited body through `body.getReader()`; `AbortController`/`signal` rejects an in-flight request with `AbortError`. `XMLHttpRequest` is a bounded async GET with `readyState` 0–4, `status`, `responseText`, `onprogress` and `onload`/`onerror`. `document.cookie` reads and writes host cookie state while `HttpOnly` cookies are sent but hidden. `localStorage` (host-owned, 5 MiB, saved in the profile) and `sessionStorage` (per tab) implement get/set/remove/clear/key/length with quota errors. `requestAnimationFrame` is driven by the compositor's present path: one callback per presented frame with that frame's elapsed timestamp, `cancelAnimationFrame` removes a pending callback, and the loop stops requesting frames when empty. Timers, native promises, `queueMicrotask` and rAF share the helper's measured clock and ordering | WORKING AND GUEST-VERIFIED: `/webapi.html` asserts exact fetch bodies (plain, relative, redirected, chunked and gzip), a three-chunk stream with strictly increasing cumulative counts, `AbortError` rejection, a bad-certificate `TypeError`, a valid TLS fetch, XHR status 200/readyState 4/progress/body, and that localStorage, sessionStorage and cookies survive an F5 reload with a new document shell. A real internet fetch of `https://example.com/` completed in 403 ms (577 bytes); a `https://kerncode.art/` fetch is refused on its certificate and never bypassed. The same fixture samples rAF-driven pixels and checks four presented frames, cancellation and promise/microtask/timer ordering. Request bodies are strings or binary buffers. WebSocket is real: `ws`/`wss`, text and binary messages, fragmentation, ping/pong and the closing handshake, with a 1 MiB message bound. `/subsystems.html` in a real QEMU/xtask guest opened `ws://10.0.2.2:8084/echo`, logged `ws-open=1`, received `stoat-ws-pong`, and closed with code 1000. IndexedDB and service workers are not implemented. `<audio>`/`<video>` elements decode RIFF/WAVE PCM (8/16/24/32-bit integer or 32-bit float) to 48 kHz stereo and play through the system mixer; a `<video>` shows its poster and controls but no video container is decoded. `canvas.getContext("webgl")` returns a software WebGL 1 context with a bounded GLSL ES 1.00 expression language, buffers, textures, depth, blending and viewport/scissor; WebGL2 and extensions return null. Script requests are origin-restricted: a cross-origin read needs an explicit `Access-Control-Allow-Origin` (the exact origin, or `*` without credentials), non-simple requests use a real preflight, credentialed requests and cross-origin `Set-Cookie` require `Access-Control-Allow-Credentials`, and `file:`/`about:` documents have opaque origins |
| Images: `<img src>` and CSS `background-image: url(...)` over HTTP, HTTPS and `file:`, fetched with the page's cookies and cache, bounded to 64 images, 2 at a time, 2,000,000 pixels and 16 MiB decoded per page; PNG 8-bit greyscale, RGB, palette, grey+alpha and RGBA with all five filters and `tRNS`; baseline and progressive JPEG (SOF0/SOF1/SOF2, 4:4:4/4:2:2/4:2:0, spectral selection, successive approximation, restart markers) and the first frame of a GIF87a/GIF89a (global/local palette, transparency, interlacing); intrinsic size becomes the element's width/height, CSS size wins, nearest-neighbour scaling, per-pixel alpha; up to eight bitmap `background-image` layers with per-layer `background-size: cover`/`contain`/`100% 100%`/auto, `background-position` percentages and `background-repeat: repeat`/`repeat-x`/`repeat-y`/`no-repeat`; the `background` shorthand reads `position/size` and repeat keywords, and a gradient before the first bitmap paints as an overlay | WORKING AND GUEST-VERIFIED: the 7 December 2026 gate fetched a 32x24 baseline JPEG, a 64x48 palette GIF, the same JPEG as a `cover` background and as a `contain` background; all four decoded at their intrinsic sizes, cover filled the box, contain left white side bars instead of stretching, and the JPEG/GIF quadrants were sampled from the framebuffer. On 8 December 2026 the same gate tiled the 64x48 four-quadrant PNG across a 200x120 box: the top-left quadrant painted at (24,20), at (88,20) one tile to the right and at (24,68) one tile down, while the same bitmap with `no-repeat` was white beyond its single 64x48 copy |
| Inline SVG: `<svg>` with `viewBox`, `preserveAspectRatio`, intrinsic width/height plus CSS width/height, `style="width:1em;height:1em"` and `currentColor`; `<g>`, `<path>` (M/L/H/V/C/S/Q/T/A/Z, relative and absolute), `<rect>` (including rounded corners), `<circle>`, `<ellipse>`, `<line>`, `<polyline>` and `<polygon>`; `fill`, `stroke`, stroke width and butt/round linecaps, fill/stroke opacity, element opacity, transform lists, and anti-aliased 2x2 coverage rasterisation; `preserveAspectRatio` supports the default meet behaviour and `none`, not `slice` | WORKING AND GUEST-VERIFIED: `/svg.html` checks a 40x40 stroked check path, a 40x40 circle with a white rect cut-out, and an 80x40 polygon; on live `kerncode.art` the GitHub mark in the *Star on GitHub* button and the download glyph now paint. Not a complete SVG implementation: no `<text>`, `<use>`, `<defs>`, gradients, patterns, filters, `clipPath`/`mask`, CSS inside SVG, animation or external `.svg` documents |
| CSS: external and inline stylesheets, selectors (type, class, id, attribute, `>`, `+`, descendant, `:first-child`, `:nth-child(an+b)`, `:nth-of-type`), cascade by specificity and order, inheritance, `em`/`rem`/`%`/`vw`, shorthands, `@media (min/max-width)`; custom properties (`--name`) on `:root`, elements and matching rules cascade and inherit like other inherited properties; `var()` substitutes into any supported value with comma fallbacks, nested `var()`, cycle detection and bounded depth/size; a cycle or unresolved reference without a fallback drops that declaration | WORKING AND GUEST-VERIFIED: the fixture asserts `:root` inheritance through nested elements, fallback, cycle/`initial` handling, and var-driven gradient, radius, shadow, colour and z-index in the framebuffer |
| CSS `overflow` clipping and generated `::before`/`::after` boxes: `overflow`/`overflow-x`/`overflow-y` with `visible`/`hidden`/`clip`/`auto`/`scroll`; `::before`/`::after` with a string `content` (including `''`), `display`, `position`, `color`, `background-*`, width/height, margin and padding | WORKING AND GUEST-VERIFIED: `/overflow.html` proves a 200x200 child inside a 40x20 `overflow:hidden` box paints only the 40x20 corner, the nested clip intersects the outer one (grey, not red, at 60 px right and 30 px down), a positioned child and a `transform:translate` layer are cut at the container edge, and `overflow:clip` behaves the same. `/pseudo.html` proves a 60x14 block `::before` above the text, a 40x10 empty `::after` below it, a sized `content:''` box that grows its parent, `content:none` with no box or pixels, and an inline-block `::before` painted in its line box. Not supported: `counter()`, `attr()` and `url()` content; `auto`/`scroll` parse but do not create a scroll container, so they clip like `hidden` |
| CSS animations: `@keyframes` (`from`, `to`, percentages and the `-webkit-` alias), the `animation` shorthand and its longhands (name, duration, delay, timing function including `cubic-bezier()` and `steps()`, iteration count including `infinite`, direction, fill mode and play state). Opacity, transforms, colours, lengths, margins, padding, border widths, radius, insets, gap and font size interpolate; other supported properties switch at the halfway point. Delays, `forwards`/`backwards`/`both` fills, `alternate`/`alternate-reverse`, fractional iterations and `var()` inside keyframes are honoured. Frames run on the browser's monotonic clock; a frame that only changes animated values reuses the cached cascade, and a transform/opacity-only frame updates its composited layers over a cached static page instead of re-laying out the document | WORKING AND GUEST-VERIFIED: `/anim.html` asserts grown widths with and without a delay, opacity raised from zero, a translated layer at its offset with an empty origin, an interpolated colour, and `:nth-child` stagger; the host suite pins the timeline at 0/50/100%, delay and fill states, easing, alternate iterations and partial keyframe lists. Infinite animations are host-tested and run on the live kerncode page |
| Layout: block flow, margin collapsing between siblings, inline wrapping, alignment, `display: flex` (row/column, grow/shrink/basis, the `flex` shorthand with `1`/`100%`/`auto`/`none`, gap, justify, align, multi-line `flex-wrap` with `align-content`), `display: grid` (fixed, `fr`, `repeat`, `auto-fit` columns and rows, `minmax()`, explicit `grid-row`/`grid-column`/`grid-area` placement, spans, auto-flow, `justify-items`/`justify-self`/`align-self`, overlapping items), `min-height`/`max-height`, tables, lists, inline-block | WORKING AND GUEST-VERIFIED. The advanced fixture asserts wrapped-line geometry (two 100 px boxes per line, second line at y=40) and every painted box; on the saved Google home document a `grid-template-rows:minmax(0,1fr)` hero with three stacked `grid-area:1/1` children lays out at 968x200 without displacing the 500x200 logo, a `flex:100%` field inside the centred `max-width` bar lands at 688x52 with its 140 px left offset, its 706-byte external base stylesheet is fetched and applies (a probe box moves from x=0 to x=16), and its doodle bitmap is fetched, decoded and painted across the 500x200 box. This is not a complete CSS implementation |
| CSS value math: `calc()`, `min()`, `max()` and `clamp()` with nested functions, parentheses, unary signs, `+`/`-`/`*`/`/`, and px, em/rem, %, vw/vh/vmin/vmax, pt/pc/in/cm/mm/q/ex/ch units. Lengths are parsed through the same path as literals, including font-size, line-height, width/height, margins, padding, borders, gaps, insets, transforms and shadows; unitless numbers use the same evaluator for opacity, z-index and flex factors | WORKING AND GUEST-VERIFIED: kerncode's `font-size: clamp(2.5rem, 6vw, 4rem)` resolves to **58.08 px** at the page's 968 px width (6vw), giving the H1 a **64 px** box with the 32 px fallback gone, and 7,541 pixels within 12 of its gradient stops in run 29 (the gradient is animated, so the per-stop counts vary between frames). Host tests pin nested `min(max(...), calc(...))`, `calc(100% - 32px)` carried as px+percent into layout, negative results, `clamp()` returning its minimum when min > max, invalid type mixing and division by zero being rejected, and `calc()` numbers. A mixed px/percentage argument list inside `min`/`max`/`clamp` is compared at the viewport width, because a deferred comparison is not represented |
| Positioned layout and stacking: `position: relative/absolute/fixed`, `top/right/bottom/left`, `inset`, absolute containing blocks, viewport anchoring for fixed elements, `z-index` among positioned siblings | WORKING AND GUEST-VERIFIED: `pos=(40,80)`, `abs=(70,100)`, `rel=(55,90)`, the fixed box at the viewport's bottom-right, and the higher `z-index` box over its sibling. `position: sticky` is not implemented |
| 2D transforms: `translate*`, `scale*`, `rotate`, `matrix`, `transform-origin`, composition order; compositing applies the whole matrix about the origin, including its translation | WORKING AND GUEST-VERIFIED: a 45-degree rotation paints all four rotated quadrants, and translate plus scale moves and enlarges the painted box; a host framebuffer test asserts that `translateX` moves pixels. No 3D transforms or `skew` |
| CSS transitions and pointer state: the `transition` shorthand and its longhands (property, duration, delay, timing function), `all`, and interpolation of width, height, opacity, colour, background colour, transform, shadow, border and spacing values. `:hover` follows the deepest hit box and also matches ancestors; `:focus`/`:focus-visible` apply to real clicks on form fields and `tabindex` elements and to Tab; `:active` applies while the pointer is pressed on an element or its descendant and while Enter/Space is held on a focused `tabindex` element, and clears on release, pointer-leave, blur/navigation and tab switch. A rule whose `opacity:0` reveal loses the `animation` cascade to another declaration does not keep the hidden start state | WORKING AND GUEST-VERIFIED: `/motion.html` measures a 1200 ms width transition at **103.5 px after 652 ms** (60 → 140 px) with the painted midpoint `#83608b`, settles at `#1e88e5`, reverses to 60 px, and a clicked `tabindex` element reaches `:focus` width 120 px plus `:focus-visible` height 40 px. A real held press applies `:active` width 80 → 120 px at **100.0 px after 200 ms** (400 ms), paints `#8e24aa`, and clears to 80 px and `#ff9800` on release; Space held on the focused element repeats 120 px and clears to 80 px. `browser: transitions settled` proves the frame clock stops, and the 600 ms windows after settle log no frame requests. `:focus-visible` is still treated as `:focus` (no input-modality heuristic), and a link navigates on pointer-down, so its `:active` state is not observable |
| Paint: linear gradients (`deg`, `to <side>`), radial gradients, `border-radius` clipping, one outer `box-shadow`, element `opacity`, grouped/transformed offscreen compositing; `background-clip:text`/`-webkit-background-clip:text` paints the gradient through glyph coverage (with `-webkit-text-fill-color:transparent`) instead of filling the box; `var()`-resolved values use these same paths and are pixel-identical to literal values in a host framebuffer comparison | WORKING AND GUEST-VERIFIED with framebuffer samples: gradient start/end, radial centre/corner, clipped corner, shadow body/soft edge, a 50% opacity element over white, the custom-property fixture, keyframe-animated width, opacity, translation and colour, and gradient glyph pixels on kerncode's H1 (**7,541 pixels within 12 of the three stops in run 29**; 13,810 non-background pixels in an 800x64 heading box painted by the nearest bundled face, 56 px, for the computed 58.08 px font). No inset shadows or `filter`/`backdrop-filter`, and no `image-set()`/CSS `image()` backgrounds |
| Forms: text, password, checkbox, radio, select, textarea, buttons; GET and POST submission | GET WORKING AND GUEST-VERIFIED; POST IMPLEMENTED BUT UNTESTED in the guest |
| Cookies: stored per host, sent back, deleted by `Max-Age=0`, saved to the profile | WORKING AND GUEST-VERIFIED |
| Tabs: new, switch, close; each keeps its own page, history and scroll | WORKING AND GUEST-VERIFIED |
| Back, forward, reload, stop (Esc), address bar with select-all, bookmarks (Ctrl+D) | WORKING AND GUEST-VERIFIED (back, new tab, bookmark); forward and reload IMPLEMENTED BUT UNTESTED |
| Scrolling: wheel, Page Up/Down, Space, arrows, Home/End, scrollbar | Page Down WORKING AND GUEST-VERIFIED; the rest IMPLEMENTED BUT UNTESTED |
| Profile persistence (bookmarks, visited pages, cookies in `/home/.stoat-browser`) | WORKING AND GUEST-VERIFIED across a full power cycle |
| **HTTPS**: TLS 1.2 and 1.3 (rustls with the pure-Rust RustCrypto provider), certificates verified against the Mozilla root list plus DER roots in `/etc/ssl/certs`, hostname and IP checks, expiry checked against the system clock; failures give a "Secure connection failed" page with the reason and **no way to continue** | WORKING AND GUEST-VERIFIED: a valid chain, a link and an http-to-https redirect over TLS, a real internet site (example.com, verified against the built-in roots), and refusal of an expired, a wrong-name and an unknown-issuer certificate (with no request sent to those servers) |
| Secure random numbers for TLS from the kernel (`GETRANDOM`, ABI 1.12) | WORKING AND GUEST-VERIFIED (`randtest`); see the entropy caveat below |
| `file://` and built-in `about:home` / `about:blank` pages | `about:home` verified; `file://` IMPLEMENTED BUT UNTESTED |

## Performance

Phase 46 removed the largest measured costs: stylesheets now load concurrently
over reused keep-alive sockets, DNS results and HTTP responses are cached,
`gzip`/`deflate` cut real page transfers by about 5.3x, and layout runs once after
the stylesheet batch instead of once per sheet. On the final three TCG samples,
from navigation typing to first render, GitHub's median wall time was 5.06 s
against the supplied 20.72 s baseline, and Wikipedia's was 4.98 s against
7.44 s. The full method, per-phase guest timings,
raw samples and remaining bottlenecks are in
[BROWSER_PERFORMANCE.md](BROWSER_PERFORMANCE.md).

Phase 57 (9 December 2026) added a repo-hosted heavy page to the guest gate:
7,073 nodes, 24 baseline/progressive JPEG `<img>` bitmaps, 8 CSS background
bitmaps, 1,000 text cards and a continuous transform/opacity animation. On the
same TCG guest the measured full-page load fell from **24,865 ms to 4,306 ms**
(8,842 ms at run 38, 5,572 ms at run 54), one 320x240 JPEG decode from
**611-797 ms to 12-81 ms**, and the animation paint work from **862 ms to 3 ms
of CPU** (4–5 ms maximum; ten frames now arrive 17–24 ms apart instead of
61 ms, though one host-scheduled frame in each window still takes 66–74 ms of
wall time). The fixes are an integer IJG JPEG
IDCT, 16-bit fixed-point YCbCr conversion, a transform/opacity compositor path
that patches only the animated layer's damage instead of relaying out 7,073
nodes or blitting the whole window, a 1 ms animation tick that does not yield
when the next tick is due, gzip HTML decoding, and sixteen concurrent image
fetches for the fixture's close-per-request server. That run reported **166
checks, 2 failed, 1 blocked**. Both failures are wall-clock: the 74 ms maximum
interval and 66 ms maximum frame cost, while the frame consumed 3 ms average /
5 ms maximum CPU. A 61 ms poll call and a 32 ms present (0.73 ms CPU) filled the
wall time in the instrumented run; the blocked section was the JavaScript/canvas
fixtures because the pinned SpiderMonkey helper was absent at that point. Details and limits
are in [BROWSER_PERFORMANCE.md](BROWSER_PERFORMANCE.md).

Phase 62 (9 December 2026) fixed the defects that the saved Google home
document exposed. Text inside `<style>` and `<script>` no longer enters layout
or a control's label: an inline stylesheet inside Google's AI Mode button had
made that button **19,883 px** wide and pushed the page to about 20,000 px; the
same button now measures 83 px. A `transparent` border keeps its width but
paints nothing, so the 8 px transparent border under Google's empty search
textarea no longer draws a black bar. Form controls take their fill, text,
border and radius from the page cascade, and a missing image is a neutral light
placeholder with its alt text. The header's apps-grid icon declares only a
24x24 viewBox; it now uses that viewBox as its size instead of the 300x150
replaced default, and relative smooth cubic curves (`s`) reflect their control
point once in absolute coordinates, so the nine dots paint as a clean glyph.
Intrinsic widths now include a child's `min-width`, so Google's 109 px Sign in
pill reserves its full width in its flex item and stays inside the 968 px
viewport. On a diagnostic run the live `https://www.google.com/` document loaded
in **2,862 ms** (35,857 wire bytes, 94,220 decoded, **107 nodes, 27 items**); on
the final run it loaded in **10,639 ms** through a slower outside network and
painted the real logo, header, clean apps icon, complete Sign in pill, search
field, buttons and footer. That phase's final run reported **171 checks, 0 failed,
1 blocked** (the JavaScript helper was absent then).

After the document settles, the browser reports three consecutive 10-frame
windows. Each of run 113's windows is under the target: **10/13, 10/16 and
10/14 ms** average/maximum gap at **1/3, 1/3 and 1/2 ms** average/maximum cost,
with about 0.8 ms of CPU per frame. The heavy page also carries a nested
animated element; it repainted between screenshots (4,682 pixels changed), so
the one-time cache work did not freeze the paint. The earlier 9-13 ms cost was
the animated badge re-rendering its static shadow and text into a new surface
every frame; a transform/opacity-only frame now re-blits the cached layer, so
its paint phase fell from **4.1 ms to about 0.5 ms**. A full layout clears the
cache, and host tests cover a restyled layer, a resized layer and a nested
animated child. Per-frame readings are in
[BROWSER_PERFORMANCE.md](BROWSER_PERFORMANCE.md).

## What does not work

* **JavaScript is a bounded subset.** Inline/external scripts, `defer`/`async` ordering, static ES modules
  (default/named/renamed/namespace imports, re-exports, `export *`, live bindings, cycles and URL resolution),
  `console`, exceptions, DOM mutation, listener dispatch, measured timers, promise jobs,
  `requestAnimationFrame`, `fetch`/XHR, WebSocket and Web Storage are real; IndexedDB and service workers are not,
  there is no dynamic `import()`, import maps or worker modules, and WebGL is a software 1.0 subset with a bounded
  GLSL ES 1.00 expression language (no control flow, user functions, WebGL2 or extensions). Canvas 2D has its own
  rasteriser, gated on the helper. A bare module
  specifier is joined as a relative URL instead of being resolved through an import map. There are also no event
  default actions, and the selector engine has no sibling combinators (`+`, `~`) or `:has()`; modern frameworks
  still cannot bootstrap because IndexedDB and video codecs are missing, although script network
  access is now CORS-restricted to origins that explicitly grant it. Modern applications
  (YouTube, ChatGPT, Discord, GitHub's interactive UI, itch.io games) cannot run yet, and sites whose scripts use those
  APIs remain static or report an exception. A 24 November 2026 HTTPS probe of `https://www.youtube.com/` resolved
  DNS but received no HTTP response before the 30 s error; it never reached HTML parsing. The custom engine is not a
  Gecko replacement.
* **Images: PNG, baseline and progressive JPEG and GIF.** WebP, SVG documents, APNG animation, 16-bit PNG samples, interlaced PNGs, arithmetic/CMYK JPEG and animated GIF frames after the first are not decoded; an unsupported `<img>` keeps its labelled placeholder box and an unsupported background is left empty. CSS `background-image` supports up to eight `url(...)` bitmap layers with per-layer `background-size` (`cover`, `contain`, `100% 100%` or intrinsic), percentage `background-position` and `background-repeat`; a gradient before the first bitmap is painted as an overlay. There is no `image-set()` or CSS `image()` function, `background-attachment`, non-percentage position lengths, or gradient tiling. Images are cached in memory within the page and by the HTTP cache, not across browser restarts.
* **Fonts:** only the bundled Inter (several sizes, regular and semibold) and JetBrains Mono faces, at the sizes
  the build generates, with a fixed character set. There is no italic, no web fonts and no font fallback.
* CSS is still a subset. Custom properties, `var()`, keyframe animations, transitions, length math and
  `:hover`/`:focus`/`:active` styling, `::before`/`::after` generated boxes, `overflow` clipping, grid rows and
  placement and `min-height`/`max-height` now work for the declarations this engine supports. A `<noscript>
  subtree is inert and never contributes nodes or styles (as in a script-enabled browser), and
  `<link rel="stylesheet" media="print">` is ignored on screen. Generated content is string-literal only: `content: none`/`normal`
  generate nothing, an empty string still creates the declared box, and `counter()`, `attr()` and `url()` are not
  included. `overflow: hidden`/`clip` confine every descendant, positioned and transformed ones included, to the
  padding box; `auto`/`scroll` parse and clip but do not create a scroll container. There are no floats,
  `position: sticky` or `<iframe>`; `<audio>`/`<video>` are replaced boxes with their own controls. Inline SVG paints static shapes, but SVG text, CSS, gradients, `<use>`, filters, clipping and animation
  are not implemented, and `.svg` files loaded through `<img>` are still placeholders. `color-mix()` is not implemented, a mixed px/percentage `min`/`max`/`clamp` list compares at the
  viewport width, and links navigate on pointer-down. Transforms are 2D affine only. A `border-radius` uses one radius per box (the
  largest of the parsed corners), not four independently shaped corners; `box-shadow` supports one outer shadow.
  There is no `@property`, no animation of custom properties and no CSS-wide keyword handling beyond `initial`,
  `unset` and `inherit`; a custom property is stored as a token string and resolved by `var()` at consumption.
  These gaps, plus the missing
  JavaScript and web fonts, are why `kerncode.art` is still not rendered like Firefox even though its stylesheet
  now changes layout, paint and the hero's entrance animation, and its inline SVG icons paint.
* No downloads, no printing, no history page UI, no settings page, no **persistent disk** cache, no proxies, no
  HTTP/2 or HTTP/3, no Brotli, no authentication prompts. The HTTP cache is in-memory only and is lost when the
  browser exits; it is not a substitute for a disk cache.
* The JavaScript binding now has listeners, capture/bubble dispatch, parser load events, measured timers, native
  promise jobs, `fetch`/XHR, WebSocket, Web Storage, static ES modules, present-driven rAF (the shell spins to
  the next animation deadline while a page animates instead of halting on the host-coalesced timer), canvas 2D, WAVE media
  and a software WebGL 1 subset, but no IndexedDB, service workers, video codecs or full WebGL, so a JavaScript-heavy
  page still cannot be benchmarked as a working application. Kerncode's script now completes startup with no uncaught error: its
  `navLinks.querySelectorAll` call returns live nodes, its `IntersectionObserver` observes the reveal targets, and
  its typing interval reads back each `textContent +=` write. Under TCG the animated 10,000-pixel page paints a
  frame only every tens of seconds, so the interval completed three characters within the 150 s sample and painted
  177 subtitle accent pixels where the pre-typing frame had none; the full 50-character line is not claimed at
  that frame rate. PNG, JPEG and GIF images, CSS background bitmaps and inline SVG shapes are painted, but WebP/APNG
  rasters and external SVG documents remain labelled placeholders. The image, cover and contain claims above are
  guest-verified; the JavaScript section also runs in the guest against the pinned helper.
* DNS is still a blocking kernel `RESOLVE` on a cache miss, and `send_all` can sleep while a full socket drains; the
  rest of the fetch path is non-blocking. TLS uses the portable RustCrypto provider, so a cold handshake costs
  hundreds of milliseconds under TCG.
* Name resolution and the initial request write block for as long as the kernel's own timeouts allow; the TCP
  handshake and the response are non-blocking, so the window keeps painting while a page arrives.
* Only the active tab loads; a background tab resumes when it is brought to the front.

## HTTPS and entropy: what is and is not guaranteed

* Certificates are always verified; there is no "proceed anyway", no way to disable it, and a computer whose clock is
  unset (before 2025) refuses every certificate rather than guess.
* Pages loaded over HTTPS show a padlock in the address bar. Mixed content is not enforced yet. Script
  `fetch`/XHR may request any `http`/`https` origin, but a cross-origin response is readable only when it names
  the document origin in `Access-Control-Allow-Origin` (or `*` when credentials are not included); a credentialed
  request additionally needs `Access-Control-Allow-Credentials: true`, and a non-simple request is preflighted.
* Only TLS 1.2/1.3 with the RustCrypto suites are offered; there is no session resumption, no OCSP/CRL revocation
  checking and no HSTS or certificate transparency. The root list is compiled in (`webpki-roots`) and extended by
  `/etc/ssl/certs/*.der`; it is updated only by rebuilding.
* The random numbers behind TLS come from `GETRANDOM`. On hardware with `RDRAND` the generator is seeded from it. **On
  QEMU's default CPU model there is no `RDRAND`, so the guest is seeded from timing jitter only** (`/sys/random` says
  which); that is weaker than a hardware source. For anything that matters, run with `-cpu max` (or real hardware).
* The cryptography is the unaudited pure-Rust RustCrypto code and runs without constant-time guarantees in this
  freestanding build (portable backends only). Treat it as a working client, not a hardened one.

## Security notes

The browser runs with **no capabilities** (`for_app(BROWSER) == 0`): it cannot launch processes, kill other
processes, change settings or power off the machine. It has its own address space and the usual W^X/NX/user
pointer validation of every Ring 3 program. Page JavaScript executes in a separate Ring 3 helper process spawned
by the browser through `SANDBOX_SPAWN`; the helper binary is integrity-checked against a pinned SHA-256 before
launch. The kernel confines that process to `/home/stoat/.stoat-browser` plus read-only `/sys` information and
`/dev/urandom`/`/dev/random`, denies raw sockets and DNS, clipboard, window creation and spawn/exec, replaces
inherited descriptors outside the root, logs the first eight denied paths for audit, and enforces frame (4–64 MiB),
thread (8) and process-tree (4) quotas. The browser validates every protocol line, caps lines at 512 KiB and the
unconsumed buffer at 2 MiB, caps canvas argument lists, and applies every DOM/fetch request against its own
references; a helper crash, hang or protocol flood terminates only that document's content process.

This is a real kernel sandbox and the browser enforces an origin model: a document's origin is
`(scheme, host, port)` with default ports normalized, `file:`/`about:` documents are opaque, script
`fetch`/XHR is deny-by-default with CORS, Web Storage is partitioned by origin, and cookies are scoped by host.
There is still one content process per document rather than one per origin, so the process boundary is not the
isolation boundary; the browser's response policy is. Treat scripted pages as untrusted code. The parsers are bounded (at most
60,000 nodes, 150,000 display items, 8 MiB per response, 256 nesting levels, 256 KiB SVG path data) and are
unit-tested and host-fuzzed against malformed input. Cookies are scoped by host and a
server cannot set a cookie for an unrelated domain. Plain `http://` is unencrypted, so anything sent over it, including
form fields, cookies and passwords, is readable on the network; use `https://` for anything sensitive, and note the
entropy caveat above.

## Using it

Double-click **Stoat Browser** on the desktop (or start it from the launcher). Type an address in the bar and press Enter; a bare host such as `10.0.2.2:8081/` gets `http://`.

| Keys | Action |
| --- | --- |
| Ctrl+L | focus and select the address bar |
| Ctrl+T / Ctrl+W | new tab / close tab (closing the last tab closes the window) |
| Ctrl+Tab | next tab |
| Ctrl+D | add or remove a bookmark |
| Alt+Left / Alt+Right | back / forward |
| F5, Ctrl+R | reload |
| Esc | stop loading, leave the address bar |
| Ctrl+V | paste into the address bar |
| Page Up/Down, Space, arrows, Home, End, mouse wheel | scroll |

Middle-click on a link opens it in a new tab.

## Source layout

| File | Role |
| --- | --- |
| `kernel/src/apps/browser/mod.rs` | the application: tabs, address bar, input, loading state machine, painting |
| `kernel/src/apps/browser/html.rs` | HTML tokenizer and tree builder |
| `kernel/src/apps/browser/css.rs` | stylesheet parser, selectors, cascade, computed style |
| `kernel/src/apps/browser/layout.rs` | block, inline, flex, grid, table layout into a display list |
| `kernel/src/apps/browser/http.rs` | HTTP request/response messages and the cookie jar (no I/O) |
| `kernel/src/apps/browser/image.rs` | bounded PNG decoder (chunk CRC, filters, palette, `tRNS`) |
| `kernel/src/apps/browser/url.rs` | URL parsing, resolution, form encoding |
| `crates/stoat-client-apps/src/browser_net.rs` | TCP connections over StoatOS system calls (Ring 3) |
| `kernel/src/browser_net.rs` | stub for the in-kernel compatibility desktop (no network) |
| `userspace/src/stoat_browser.rs` | the executable's entry point |
| `xtask/src/scenario06.rs` | the acceptance scenario |

The same module compiles for the kernel's compatibility desktop and for the isolated Ring 3 program, as the
other applications do; its parsers and layout run in host unit tests under `cargo xtask test`.

## Live-site evidence

The browser gate probes the mission's reference site live (neither outcome is
asserted to be a successful modern render). On 27 November 2026 inside the
guest, `https://kerncode.art/` was refused with
`the site's certificate is not valid for this address` (the GitHub Pages
certificate does not cover the name), and no bypass was added. `http://kerncode.art/`
loaded the 54 KiB document into 2,174 nodes, 733 display items, 21 links and an
initial height of 8,939 px. The gate waits for the post-CSS settle and records
**425 display items at height 10,137 px** (`style_ms=139 layout_ms=28`; run 74). The first settle now
evaluates the site's length math during the cascade; the steady state stays at
4 ms.

The gradient H1 now paints at its clamped size. `font-size: clamp(2.5rem, 6vw, 4rem)`
resolves to **58.08 px** at the 968 px page width, and the heading box is
`(32,207,800,64)` — the 32 px fallback is gone. Inside it, 6,789 pixels lie
within 12 of the site's three stops (1,529, 3,757 and 1,503 respectively), so
the gradient is still clipped to glyphs rather than filling the box. The reveal conflict is resolved by the cascade rule
below, not by merging the two animations. Moving a real pointer onto a nav link
starts a 150 ms transition and logs `browser: transitions settled applied=5`.

The cascade rule: when a rule declares `opacity:0` plus a transform and its
`animation`/`animation-name` loses the cascade to another animation declaration
on the same element, that losing rule's opacity and transform are skipped. A
lone reveal rule with no competing animation still starts at zero and animates.
This is what makes `hero-title fade-in gradient-text` visible while the
later `.gradient-text` animation runs.

This is still not a correct modern render. The external `script.js` now reaches the genuine
SpiderMonkey shell and completes startup with no uncaught error. Its `navLinks.querySelectorAll` call returns live
nodes, its `IntersectionObserver` observes the reveal targets, and its typing interval reads back each
`textContent +=` write it makes. In the 150 s TCG sample the interval completed three characters (`len=0,1,2,3`) and painted 168 subtitle accent
pixels where the pre-typing frame had none; the gate samples three successive writes, not the full
50-character line. The subtitle band is anchored to the painted hero because this site centres it with flex, so
the layout probe's y is not where the glyphs land.
Web fonts are still missing. Inline SVG icons paint, and links
navigate on pointer-down so their `:active` state cannot be observed. A mixed
px/percentage argument list inside `min`/`max`/`clamp` is compared at the
viewport width rather than deferred to the property's basis. The page is not
claimed to render like Firefox. Site-by-site results are kept in
[BROWSER_COMPATIBILITY.md](BROWSER_COMPATIBILITY.md).

## Tests

* Host unit tests (`cargo test -p stoat-client-apps browser`, also part of `cargo xtask test`): URL resolution,
  HTTP parsing including chunked and truncated responses, cookies, the HTML builder on malformed input, CSS
  parsing, cascade, custom-property inheritance/fallback/cycles, `var()`-driven layout and paint equality,
  keyframe parsing, the animation timeline (delay, fill, easing, alternate iteration and custom properties in
  keyframes), `:nth-child`/`:nth-of-type`, transform interpolation and translated-layer pixels, hover/focus/active
  selector state (including `:active` on the ancestors of the pressed node), the losing-reveal cascade rule,
  multiple animation groups, transition shorthand/longhands and midpoint interpolation, CSS math functions (nested
  `calc`/`min`/`max`/`clamp`, units, clamping order and rejected invalid expressions), layout of paragraphs, flex,
  grid, tables and lists, gradient glyph painting, the SVG parser/path flattener/rasteriser (viewBox scaling,
  transforms, arc conversion, fills, strokes and clipping), PNG decoding (filters, palette transparency,
  corrupt/truncated/oversized rejection), JPEG decoding (a baseline photo, a progressive 4:2:0 colour fixture and an
  odd-sized progressive greyscale fixture), and the JavaScript driver/protocol encoder-decoder.
* Guest acceptance, `cargo xtask browser --tcg`: boots StoatOS, double-clicks the desktop icon, drives the real
  keyboard and mouse, serves fixtures from the host through QEMU user networking, and checks the guest's own log,
  the requests the host server received and screenshots (kept under `build/validation/*browser*/screenshots`).
  It covers launch, an HTTP page, clicking a link and going back, an external stylesheet with flexbox and grid,
  form submission, scrolling, a redirect, cookies, tabs, fetched and painted PNG, baseline/progressive JPEG and GIF images, the HTTPS refusal, a
  connection failure, closing and relaunching the browser, bookmark persistence across a power cycle, the
  advanced layout/paint fixture (flex wrapping, positioned boxes, rotation, scale/translate, both gradients,
  radius, shadow, opacity and z-index, each sampled in the framebuffer), the custom-property fixture (`:root`
  inheritance, nested inheritance, fallback, cycle/`initial`, var-driven gradient/radius/shadow/z-index), the
  animation fixture (width, opacity, transform, colour, delay, `:nth-child` stagger and the settle line), the
  motion fixture (a measured mid-transition width and colour, the settled frame stop, an idle no-frame window,
  reversal, clicked `:focus`/`:focus-visible`, a held pointer press applying `:active` and clearing on release,
  keyboard activation and the idle state after release), and live probes for `kerncode.art` including its settled
  layout, the clamped H1 geometry and gradient pixels, and a real nav hover transition. The SVG fixture checks
  attribute sizing, stroke coverage, circle/rect fills and polygon geometry. The JavaScript
  fixtures check the on-disk helper launch and pinned digest, inline and external console output in document order,
  an uncaught exception message, a class-driven green repaint and a script-created magenta element sampled from the
  framebuffer. The asynchronous fixture checks Promise `fetch` bodies and headers, relative and redirected URLs,
  chunked and gzip framing, a `ReadableStream` reader delivering several chunks with increasing cumulative bytes,
  `AbortError` and bad-certificate rejection, a valid HTTPS fetch, async XHR status/readyState/progress/body,
  cookies and both storages surviving an F5 reload, and present-driven rAF (one callback per presented frame,
  timestamps, painted pixels, cancellation and timer/microtask ordering). The interactive fixture additionally checks parser `DOMContentLoaded`/`load`, capture → target →
  bubble ordering, `preventDefault`, `stopPropagation`, a real guest click hitting the painted node and repainting it
  green, focused keydown/keyup, independent listener-error reporting with a later listener still painting cyan, a
  native promise before the 8000 ms timer, deferred and async external DOM mutations, and the timer's orange pixels
  after its measured delay. The ES-module fixture checks a 16-file static graph: default, named, renamed and
  namespace imports, re-exports and `export *`, live bindings, `./`/`../`/`/`/full-`https://` specifiers, a cycle, an
  inline module, one fetch and one evaluation per shared URL, visible 404 and syntax errors with later scripts
  still running, and `this === undefined` with no global leak (35 checks). The selector fixture checks element-scoped hits and misses through `querySelector`,
  `querySelectorAll`, `getElementById`, `getElementsByClassName`/`TagName`, `matches` and `closest`, a descendant and
  an element-scoped query, live `classList`/style/attribute/text mutation sampled green, and a click on a queried
  node whose listener repaints it orange. A separate degraded fixture removes the helper in the guest Terminal and
  checks the diagnostic and that the page script did not run. Run 121 (10 December 2026) is the last full run: 385 checks, 0 failed, 0 blocked, with the helper present. An
  earlier 8 December run, before the helper was restored, reported **144 checks, 0 failed,
  1 blocked** and exited with the missing artifact instead of aborting during setup: the blocked entry names
  `build/ext/gecko-build/dist/bin/js`, while every static, CSS, image, form, tab, TLS and persistence check still ran.
  That run added the overflow and generated-content fixtures: a 200x200 child inside a 40x20 `overflow:hidden` box
  left `[238,238,238]` 20 px to its right, and a `::before` box of `60x14` painted `[0,200,83]` with its empty
  `::after` painted `[213,0,0]` directly below it (see the compatibility matrix).
  The guest serial log shows `quadrants.png 64x48 png decoded layout=full`, `photo.jpg 32x24 jpeg decoded
  layout=preserved`, `quadrants.gif 64x48 gif decoded layout=preserved`, and both `?bg=1`/`?bg=2` backgrounds with
  `layout=preserved`; the JPEG, GIF, cover and contain pixels all passed, and in run 10 the tiled PNG's top-left
  quadrant matched at (24,20), (88,20) and (24,68) while the `no-repeat` copy was white beyond one tile. The decoder,
  layout and paint paths are also host-tested (213/213 in `stoat-client-apps`).

The numbers of the last run are in [BROWSER_COMPATIBILITY.md](BROWSER_COMPATIBILITY.md).

## Next steps, in order of value

1. (done) TLS with certificate validation. Next: HSTS, revocation, session resumption.
2. (PNG, JPEG, GIF, CSS background images and inline SVG done) WebP/APNG raster decoding, external SVG documents
   and `@import`.
3. (on-disk shell, DOM protocol, events, timers, promise jobs, element-scoped selectors, present-driven rAF,
   `fetch`/XHR, WebSocket, cookies, Web Storage, WAVE media, software WebGL 1 and static ES modules done) Add IndexedDB and service workers, video codecs/MSE/Web Audio, then
   dynamic `import()`/import maps, event default actions and page focus/input/submit events, reusing the same
   protocol boundary. Then add site isolation (one content process per origin) and a disk quota for the content
   root; the origin model and CORS policy are already enforced in the browser process. The genuine shell still cannot fit the initramfs; it stays an on-disk,
   SHA-256-pinned helper spawned per document. The sizing evidence and remaining plan are in
   [FIREFOX_PORT.md](FIREFOX_PORT.md).
4. A real `:focus-visible` input-modality heuristic, `:active` on link activation (links navigate on
   pointer-down), floats and independent per-corner radii; a text-selection and find-in-page UI. (Flex wrapping,
   positioning, transforms, gradients, radius, shadow, opacity, CSS custom properties, keyframe animations,
   transitions, CSS length math and hover/focus/active state are done.)
5. Loading background tabs and a persistent disk cache (the connection pool and in-memory HTTP cache are done).
