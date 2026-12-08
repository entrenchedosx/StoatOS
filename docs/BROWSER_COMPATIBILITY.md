# Stoat Browser compatibility matrix

Last updated: 8 December 2026 (Phase 60). This matrix records what was actually
observed in a StoatOS guest, not what the engine is expected to support. The
status vocabulary is defined in [README.md](README.md#status-vocabulary).
Everything here is Stoat Browser's own engine; it is **not Firefox, Gecko,
Chromium or WebKit**, and no host browser or screenshot forwarding is involved.

## Sites exercised inside the guest

| Site / URL | Transport | What ran | Result | Verdict |
| --- | --- | --- | --- | --- |
| `kerncode.art` | HTTP | Full page gate: load, external stylesheet, external script handed to the on-disk SpiderMonkey helper, final `pending=0` settle, screenshot, pointer hover | 2,174 nodes, **733 initial items / 21 links / height 8,939**, **425 settled items at height 10,137 px**. `clamp(2.5rem, 6vw, 4rem)` resolves to **58.08 px** at the 968 px page width; the H1 box is `(32,207,800,64)` and paints gradient glyph pixels (run 64 sampled 1,584 / 3,819 / 1,402 near the three stops, 6,805 total). A real pointer hover on a nav link starts transitions and logs `transitions settled`. The inline GitHub mark in the *Star on GitHub* button and the download glyph paint. The external script now completes startup with `js ready` and no uncaught error: `navLinks.querySelectorAll` returns live nodes, `IntersectionObserver` observes the reveal targets, and the typing interval's successive `textContent +=` writes reached lengths `[0,1,2,3]` with 20 live DOM changes and **177 subtitle accent pixels after 0** | **PARTIAL**: the styled page, live script, typing mutation and hover transitions run; the full 50-character typing line is not completed within the 150 s sample because TCG repaints this animated 10,000-pixel page only every tens of seconds. Web fonts are still missing |
| `kerncode.art` | HTTPS | Certificate validation, no bypass | Refused with `the site's certificate is not valid for this address` (the GitHub Pages certificate does not cover the name); no request is sent | **REFUSED CORRECTLY**: a security result, not a render |
| `en.wikipedia.org/wiki/Web_browser` | HTTPS | Last recorded in the Phase 46 perf run (`STOAT_BROWSER_PERF=1`); **not re-run in Phase 52** | Median 4.98 s from navigation typing to first render against the supplied 7.44 s baseline. The article renders without JavaScript | **LAST RECORDED, NOT RE-RUN** |
| `github.com` | HTTPS | Last recorded in the Phase 46 perf run; **not re-run in Phase 52** | Median 5.06 s to first render against the supplied 20.72 s baseline. Static chrome renders; scripted interactions do not exist | **LAST RECORDED, NOT RE-RUN** |
| `youtube.com` | HTTPS | Probed on 24 November 2026 | DNS resolved to `142.251.150.4`, but no HTTP response arrived; the browser showed its own "The server took too long to answer" error after 30 s. It never reached HTML parsing, JavaScript or media | **NOT SUPPORTED**: no media pipeline, and the script runtime still has no canvas/WebGL or media codecs (ES modules, `fetch`, XHR, storage and rAF now work) |
| `chatgpt.com` | HTTPS | Not run | ES modules, `fetch`/XHR and storage now work, but there is no WebSocket, IndexedDB or service worker, so the app cannot bootstrap | **NOT TESTED, NOT SUPPORTED** |
| `itch.io` HTML5 games | HTTPS | Not run | ES modules, `fetch` and rAF exist, but there is no canvas or WebGL, so game runtimes cannot start | **NOT TESTED, NOT SUPPORTED** |
| BrowserBench / WebGL samples | HTTPS | Not run | No WebGL; ES modules, `requestAnimationFrame`, `fetch` and XHR now work | **NOT TESTED, NOT SUPPORTED** |

The gate also loads local fixtures through QEMU user networking; those are not
internet sites and are listed below as standards evidence.

## Web-platform features exercised in Phases 52–57

| Feature | Status | Evidence |
| --- | --- | --- |
| `transition` shorthand and longhands, `all` | WORKING (for the interpolable set) | Host tests cover the shorthand, longhands and slot preservation; `/motion.html` logs a width of **103.5 px at 652 ms** of a 1200 ms transition |
| Transition interpolation | WORKING for width, height, opacity, colour, background colour, transform, shadow, border and spacing values | Midpoint frame painted `#83608b` between `#e53935` and `#1e88e5`; focus background midpoint `#0d75a9`; endpoint `#00aaff` |
| `:hover` | WORKING | Real pointer move on the fixture and on kerncode's nav; ancestors also match |
| `:focus`, `:focus-visible` | PARTIAL | A click on a `tabindex` element reaches width 120 px and height 40 px; `:focus-visible` is currently the same as `:focus` (no input-modality heuristic) |
| `:active` | WORKING | A held left button applies width 120 px to the hit `tabindex` element (and would match its ancestors); logs a 400 ms transition at 100.0 px after 200 ms and paints `#8e24aa`. Release returns to 80 px and `#ff9800`; Space held on the focused element repeats 120 px and clears to 80 px; both releases settle and leave no frame requests. Links navigate on pointer-down, so their active state is not observable |
| Transition frame stop | WORKING | `browser: transitions settled applied=3`; the next 600 ms contains no transition or render line |
| Reveal cascade (`opacity:0` losing to another animation) | WORKING | Host test; kerncode's `.fade-in` no longer hides the H1 while `.gradient-text`'s `gradient-shift` runs |
| Comma-separated animations | WORKING | Host test: two animation groups coexist instead of merging |
| `background-clip:text` / `-webkit-background-clip:text` | WORKING for the engine's linear/radial gradients | Per-glyph coverage; kerncode H1 pixel counts `[36, 3567, 3685]` within 12 of three stops, 13,810 non-background pixels in the `800x64` box |
| `-webkit-text-fill-color: transparent` | WORKING | Needed for the clip; the gradient is painted through the glyph, not as a filled rectangle |
| Keyframe animations and `:nth-child` | WORKING (subset) | `/anim.html`, 6 checks; see Phase 51 records |
| Layout: flex wrap, grid, positioned boxes, transforms | WORKING (subset) | `/advanced.html`; no floats, `position:sticky` or 3D transforms |
| Length math: `calc()`, `clamp()`, `min()`, `max()` | WORKING (subset) | kerncode's `font-size: clamp(2.5rem,6vw,4rem)` resolves to 58.08 px and a 64 px box (fallback gone); host tests cover nested functions, px/em/rem/%/vw units, negatives and clamping order, and reject invalid expressions. A mixed px/percentage argument list inside `min`/`max` compares at the viewport width |
| Inline SVG (`<svg>`, path, basic shapes, fill/stroke, transforms) | WORKING for the static-shape subset | `/svg.html` geometry, stroke, circle/rect and polygon checks; live kerncode GitHub mark and download glyph. No SVG text, CSS, gradients, `<use>`, filters, clipping or animation; external `.svg` files are not loaded |
| JavaScript / DOM | WORKING for a bounded subset | Genuine on-disk SpiderMonkey shell spawned per document over pipes; inline/external scripts in page order, `defer`/`async` ordering, `console.log`/`error`, uncaught exception text, create/append/insert/remove, `textContent`, attributes, `classList`, `style` and id/tag/class lookup mutate the live document and repaint. Element-scoped `querySelector`/`querySelectorAll`, `matches`, `closest`, `getElementById`, `getElementsByClassName`/`TagName`, live `children`/`parentElement`/siblings/`contains`, `dataset`, offsets, `getBoundingClientRect`, viewport/scroll properties and `IntersectionObserver` are exposed; selector support covers type/id/class, attribute operators, descendant/`>` combinators, comma groups and `:first-child`/`:last-child`/`:only-child`/`:empty`/`:nth-child()`/`:first-of-type`/`:last-of-type`/`:nth-of-type()`/`:not()`. There are no sibling combinators (`+`, `~`) or `:has()`, and results are snapshots rather than live `NodeList`s. `/scripts.html`, `/selectors.html` and `/degraded.html` guest checks |
| JavaScript events and event loop | WORKING for the implemented event surface | Persistent helper with `addEventListener`/`removeEventListener`/`dispatchEvent`, capture/target/bubble on initial and script-created nodes, `target`/`currentTarget`, `once`, `preventDefault`, `stopPropagation`/`stopImmediatePropagation`; parser `DOMContentLoaded`/`load`; real hit-tested left-click on release and focused keydown/keyup routed from published guest input. `/interactive.html` checks capture → target → bubble order, `prevented=true`, a throwing listener not stopping a later listener, and ancestor suppression by `stopPropagation`. No page focus/blur/input/submit/resize/scroll events, pointermove/down/up events, default actions or shadow DOM |
| `fetch`, XHR, cookies and Web Storage | WORKING for the implemented surface | `fetch` returns a real `Response` with `status`/`ok`/`headers`/`text()`/`json()`/`arrayBuffer()`, rejects on network and certificate errors, follows redirects and resolves relative URLs; a chunked body is exposed incrementally through `body.getReader()`, and `AbortController` rejects in flight with `AbortError`. Async GET XHR exposes `readyState` 0–4, `status`, `responseText`, `onprogress` and `onload`/`onerror`. `document.cookie` reflects the host cookie jar while `HttpOnly` cookies stay hidden; `localStorage` (5 MiB, persisted in the profile) and `sessionStorage` (per tab) support get/set/remove/clear/key/length. `/webapi.html` checks exact bodies, three increasing stream chunks, abort and bad-cert rejection, a valid TLS fetch, XHR, and persistence across an F5 reload. No request bodies beyond a string, no WebSocket/IndexedDB/service workers, no CORS or mixed-content enforcement |
| JavaScript timers, microtasks and animation frames | WORKING | `setTimeout`/`setInterval` on the measured clock, `clearTimeout`/`clearInterval`, native promise jobs before timers, and `queueMicrotask` on the native job queue. `requestAnimationFrame` is present-driven: the browser sends one frame command per presented frame, runs one callback per frame with that frame's timestamp, and stops asking when no callback is pending; `cancelAnimationFrame` removes one. `/webapi.html` checks a promise and `queueMicrotask` before a `setTimeout` macrotask, an interval cleared by `clearInterval`, four presented rAF frames with timestamps and painted movement, and cancellation. No worker timers or timer clamping/throttling beyond the measured clock |
| ES modules | WORKING for static module graphs | `<script type="module">` is deferred until the document parses; the graph is fetched over the browser's own HTTP/TLS stack with one fetch per URL, every specifier resolves against the importing module (`./`, `../`, `/` and full `https://`), and SpiderMonkey's `parseModule`/`registerModule`/`moduleLink`/`moduleEvaluate` parse, link and evaluate the unchanged bodies. `/modules.html` checks 35 assertions: default, named, renamed and namespace imports, re-exports, `export *`, live bindings, a cycle, an inline module, visible 404 and syntax-error reporting, recovery in later module and classic scripts, one fetch and one evaluation per shared URL, and `this === undefined` with no global leak. No dynamic `import()`, import maps, worker modules or bare-specifier resolution |
| CSS background layers, `background-repeat`, shorthand fit | WORKING, GUEST-VERIFIED | Up to eight bitmap `background-image` layers with per-layer `background-size` (`cover`/`contain`/`100% 100%`/auto), `background-position` percentages and `background-repeat` (`repeat`, `repeat-x`, `repeat-y`, `no-repeat`); a longhand list repeats cyclically across layers and the `background` shorthand reads `position/size` and repeat keywords. A gradient declared before the first bitmap paints as an overlay on top of the images. Host tests cover layer splitting, the gradient-offset layer indexing and cyclic longhands; `/tiles.html` in run 10 painted the same 64x48 quadrant at (24,20), (88,20) and (24,68) of a 200x120 box and left white beyond one tile with `no-repeat`. No `background-attachment`, non-percentage position lengths, `image-set()` or gradient tiling |
| `overflow` clipping (`hidden`, `clip`, `-x`/`-y` longhands) | WORKING, GUEST-VERIFIED | A box with `overflow:hidden`/`clip` clips every descendant to its padding box. `/overflow.html`: a 200x200 child inside a 40x20 box paints only its 40x20 corner; the nested clip intersects the outer 120x60 clip (grey, not red, at 60 px right and 30 px down; white beyond the outer edge); a positioned child is cut at the container edge; a `transform: translate(40px,40px)` layer paints inside the clip and is white past its bottom edge; `overflow:clip` clips identically. `visible`/`auto`/`scroll` parse; `auto`/`scroll` clip like `hidden` because there is no scroll container |
| `::before` / `::after` generated boxes | WORKING, GUEST-VERIFIED | String-literal `content` (including `''`) generates a real box inserted as the first/last child, laid out by the normal block/inline/flex paths and painted with its own `background`, `color`, width/height, margin and padding. `content: none`/`normal` generate nothing; an empty string keeps the declared size (clearfix/icon pattern). `/pseudo.html`: a 60x14 `::before` above the text and a 40x10 empty `::after` directly below it, an empty `::before` of 50x18 that grows its empty parent, `content:none` with no probe and no pixels, and an inline-block `::before` painted inside its line box. No `counter()`, `attr()`, `url()` or quote keywords |
| WebSocket, IndexedDB, service workers, WebGL | NOT IMPLEMENTED | No WebSocket, IndexedDB, service workers, WebGL or WebGPU; canvas 2D has its own rasteriser (below); the selector engine has no sibling combinators or `:has()` |
| Web fonts, WebP/APNG | NOT IMPLEMENTED | Inter and JetBrains Mono only; PNG, baseline JPEG and first-frame GIF rasters are supported, with layered, tiled CSS `background-image` bitmaps |
| HTML5 media, MSE, Web Audio | NOT IMPLEMENTED | — |
| Canvas 2D | IMPLEMENTED, NOT RE-RUN IN THIS PASS | A per-element backing store rasterises fills, strokes, paths, arcs, line joins/caps, linear and radial gradients, `globalAlpha`, save/restore, transforms, `drawImage`, `fillText`/`strokeText` with the bundled faces, `getImageData`/`putImageData` and a PNG `toDataURL` over the helper protocol (`canvas.rs`), and the compositor paints it into the layout box. The `/canvas.html` fixture sits in the helper-gated JavaScript section, so it could not run while the helper is absent |
| WebGL, WebGL2, WebGPU | NOT IMPLEMENTED | `getContext("webgl")`/`"webgl2"` return null |
| Cookies, HTTP cache, HTTP/1.1, gzip/deflate, verified TLS | WORKING | Earlier phases; TLS 1.2/1.3 with certificate and hostname checks |
| HTTP/2, Brotli, service workers, IndexedDB | NOT IMPLEMENTED | — |

## Fixtures run by `cargo xtask browser --tcg --mem 1024` (run 13, 8 December 2026)

| Fixture | Result |
| --- | --- |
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
| `/degraded.html` | PASS: with the helper removed through the guest Terminal, the page reports `SpiderMonkey helper is not installed` and does not execute its script |

The last run with the helper present was **245 checks, 0 failed, exit 0** over two boots. On 8 December 2026 the
helper was absent, so run 13 reported **144 checks, 0 failed, 1 blocked** over two boots: the one blocked entry is
the JavaScript/canvas section and names the missing pinned helper, while every static, CSS, image, media, form, tab,
TLS and persistence check still ran. Raw evidence:
`build/browser-clip3.log` and
`build/validation/debug-tcg-1024m-browser-disk128m-run13/`.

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
  selectors,   `fetch`/XHR, Web Storage, static ES modules and present-driven rAF, but no
  WebSocket/IndexedDB, media, canvas or WebGL; no result for them is implied by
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
