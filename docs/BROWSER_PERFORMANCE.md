# Stoat Browser performance (Phase 46)

Phase 46 measured Stoat Browser end to end and removed the largest avoidable
costs in the loader, the network path, the cascade and the paint loop. This page
keeps the method, the raw evidence and the limits of the measurements. It does
not claim to be a comparison with Firefox, Chromium or Gecko.

## Environment and method

* QEMU TCG, debug profile (the product profile), 1024 MiB guest memory, 128 MiB
  writable disk, 1280x800 display.
* Local fixtures are deterministic servers on `10.0.2.2`: six stylesheets each
  delayed by 200 ms, plus a warm-cache navigation of the same page.
* Real-site samples use the network at the time of the run. Wall times are from
  the harness starting to type the URL until the browser logs its first render
  after the fetch, so they include QMP typing time (roughly 1.2-2 s), the fetch
  and the first style/layout pass. They are page-load times, not network-only
  times. The `browser: timing` line reports the guest's own DNS, connect, TLS,
  TTFB, total and byte counts separately.
* Three runs were retained. Variance is dominated by outside network
  throughput, not by parsing or layout; the phase does not hide slow samples.
* The old 20.72 s GitHub / 7.44 s Wikipedia numbers are the baseline supplied
  with the Phase 46 request. The old binary was not rebuilt as a control because
  the timing instrumentation and the perf fixture are part of this change; the
  before/after table labels that limitation instead of presenting the two sides
  as a same-session experiment.

## What was actually slow

| Cause | Evidence | Fix |
| --- | --- | --- |
| Stylesheets were fetched one at a time | The six-sheet fixture took one 200 ms delay after another; the old loop waited for each sheet before starting the next | Bounded scheduler: up to six sockets in flight, queued remainder, dedup by URL, cancellation on navigation; the page fetch has priority |
| Every request opened a new TCP connection and sent `Connection: close` | `reused=0` on every resource; a cold TLS handshake costs 250-460 ms under TCG | HTTP/1.1 keep-alive plus an idle pool keyed by scheme/host/port (at most 6 idle, 30 s) and one retry on a fresh socket after a stale pooled write |
| Repeated DNS lookups | `dns_ms` was paid per navigation/resource | 32-entry DNS cache with a 120 s TTL |
| HTML was downloaded uncompressed | Requests asked for identity; real pages are highly compressible | `Accept-Encoding: gzip, deflate`; `miniz_oxide` inflate with CRC32/size verification and an 8 MiB decoded cap |
| No HTTP cache; revisiting downloaded everything again | Warm navigation made a request per resource | In-memory 16 MiB cache (4 MiB/entry), `max-age` freshness, `ETag`/`Last-Modified` conditional requests, 304 reuse, conservative exclusions (cookies, `Set-Cookie`, `private`, `no-store`, unsupported `Vary`), eviction |
| One full layout per stylesheet | A six-sheet page relaid out repeatedly as each sheet arrived | One initial layout after HTML, then one final layout after the stylesheet batch (or one early layout at a 600 ms deadline) |
| CSS matched every rule against every node | Wikipedia's 7,670-node page spent 0.7-1.3 s in style calculation | Selectors bucketed by the most selective rightmost compound (id > class > tag > universal); class tokens cached once per node; duplicate candidates removed |
| Profile written after every response | Disk writes while a page streamed | Dirty flag, 1 s debounce, one forced write per completed page |
| Full repaint after every network read | The UI thread painted far more often than the display needed | 100 ms progress repaint throttle; a global 256 KiB per-tick receive budget keeps input work bounded |
| Small TCP receive buffer | 8 KiB socket buffer capped in-flight data | 32 KiB kernel TCP buffer |

## Results

### Real sites, three final samples (wall, including typing)

Wall time from navigation typing to first render:

| Site | Sample 1 | Sample 2 | Sample 3 | Median | Supplied baseline | Median change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Wikipedia (`/wiki/Web_browser`) | 5.436 s | 4.983 s | 4.539 s | **4.983 s** | 7.44 s | **-33.0%** |
| GitHub (`/`) | 8.579 s | 5.063 s | 4.763 s | **5.063 s** | 20.72 s | **-75.6%** |

Guest fetch time from the same samples (`browser: timing ... total_ms`):

| Site | Sample 1 | Sample 2 | Sample 3 | Median |
| --- | ---: | ---: | ---: | ---: |
| Wikipedia | 4,208 ms | 3,871 ms | 3,522 ms | **3,871 ms** |
| GitHub | 8,159 ms | 4,854 ms | 4,448 ms | **4,854 ms** |

The fetch lines also show why the wall times vary: GitHub's TTFB was 81-334 ms
but its 101 KB encoded body took between 1.9 s and 8.2 s to arrive, while DNS
and the TLS handshake stayed in the same range. That spread is outside network
throughput through the emulated NIC, not a browser parse regression. The
largest sample is retained in the table instead of being discarded.

### Compression on real pages

| Page | Wire bytes | Decoded bytes | Ratio |
| --- | ---: | ---: | ---: |
| Wikipedia | 77,276 | 417,007 | 5.4x |
| GitHub | 100,791-101,071 | 537,220-537,697 | 5.3x |

### Local deterministic fixture

The fixture's six stylesheets each answer after 200 ms and the server keeps the
connection open between requests.

| Measurement | Result |
| --- | --- |
| Six stylesheet requests | 6 |
| Start spread (first to last request) | 31-42 ms |
| Connections | 6, with at most 2 requests on one connection |
| Warm navigation | 7 cache hits, **0 new requests** |
| Warm wall time, median of 3 (includes typing) | 1.437 s |
| Cold wall time, median of 3 (includes typing) | 2.151 s |

### Engine phases in the guest

The render log separates parse, CSS parse, style and layout. On Wikipedia
(7,670 nodes, 2,799 layout items) the samples measured:

| Phase | Range |
| --- | ---: |
| HTML parse | 56-157 ms |
| CSS parse | 3-39 ms |
| Style calculation | 700-1,255 ms |
| Layout | 121-273 ms |

GitHub's 2,792-node render was 24-52 ms of style and 38-93 ms of layout. The
class-token cache and single sort in this phase did not produce a
statistically distinguishable change in Wikipedia's style phase; they are kept
for their bounded work, not presented as a measured win. The host benchmark
(`cargo test ... synthetic_document_engine_benchmark -- --nocapture`) parses a
13,506-node synthetic page with parse 2 ms, CSS 0 ms, style 4 ms and layout
5 ms natively, which shows how much of the guest cost is TCG and how much is
selector complexity.

## Boot-memory regression found and fixed

The first final build failed the 128 MiB limit: a padded 2768 KiB module
(payload 6070 KiB) stopped in Limine with `High memory allocator: Out of
memory`, while the 2704 KiB product image (payload 6007 KiB) booted. The product
kernel no longer compiles the legacy in-kernel browser at all; it is behind the
`legacy-desktop` feature because the product always launches the Ring 3
`stoat-browser`. `MODULE_BUDGET_KIB` was re-measured down from 2768 to 2704 KiB
and `cargo xtask bootlimit --tcg` passed **7/7**. There is zero headroom left:
any initramfs growth must be paid for by shrinking the kernel or an application.

## What is still slow or unimplemented

* **Cold TLS** is 220-482 ms under TCG with the portable RustCrypto provider.
  It is paid once per host thanks to keep-alive, not once per resource.
* **CSS on very class-heavy pages** remains the largest CPU phase and is why
  Wikipedia is 33% faster rather than 50%. There is no incremental style
  invalidation, ancestor-indexed matching or parallel cascade yet.
* **No JavaScript, and PNG-only image decoding**, so a JavaScript-heavy
  application, a JPEG/WebP image-heavy page, MDN and YouTube cannot be
  benchmarked as successful page loads.
  YouTube still fails before HTML; a faster failure is not reported as a win.
* **No HTTP/2, HTTP/3 or Brotli.** HTTP/1.1 keep-alive and gzip/deflate are the
  supported optimizations.
* **No persistent disk cache.** The cache is lost when the browser exits.
* **DNS is still blocking** on a cache miss, and the final request write can
  sleep while a full socket drains. The rest of the fetch path is non-blocking.
* CPU and RSS were not sampled by the harness; phase timings and bounded cache
  sizes are the available resource evidence. No speed claim here relies on an
  unmeasured CPU number.
* The browser still loads only the active tab; there is no background tab
  scheduler.

## Reproducing

```sh
# Deterministic parallel/reuse/cache checks plus live samples
STOAT_BROWSER_PERF=1 cargo xtask browser --tcg --mem 1024

# Full browser acceptance (88 checks, two boots)
cargo xtask browser --tcg --mem 1024

# Host engine and HTTP tests (93 tests, including gzip and cache policy)
cargo test -p stoat-client-apps --lib --offline

# Raw evidence from this phase
build/turbo-visible.log
build/turbo-visible1.log
build/turbo-visible2.log
build/final-bootlimit5.log
build/validation/debug-tcg-1024m-browser-disk128m-run*/serial.log
```

The perf mode is opt-in (`STOAT_BROWSER_PERF=1`); the normal acceptance run
keeps its original fixtures and checks.

## Phase 49: modern CSS cost and boot headroom (26 November 2026)

The new layout and paint features were added without a speed claim: there is no
before/after page-load benchmark for this pass. What is measured is the cost of
settling `kerncode.art` after its external stylesheet arrives: **style 19 ms,
layout 13 ms, 319 display items, height 10,088 px** under QEMU/TCG (from the
`browser: settle` line in `build/browser-final.log`, run 22). The initial load is
711 items at height 8,527 px before CSS; the settled layout is smaller because
`position: fixed` removes the navigation from flow and the site's later content
is laid out under the styled rules.

Transforms and non-trivial opacity use an offscreen `Surface` and
`Canvas::blit_transformed`; a layer is capped at `MAX_LAYER_PIXELS = 2,000,000`
and clipped to the viewport when larger. That keeps a hostile transform from
allocating unbounded memory, but it means every transformed/translucent group
costs one extra layer allocation and a per-pixel inverse-transform sample.
Plain groups, solid rectangles, text and images still paint directly, and the
existing static-image path is unchanged.

The boot budget was the limiting resource. The packed product module is 2,762
KiB and no longer booted at 128 MiB beside the un-LTO'd development kernel. The
development kernel now uses fat LTO: boot ELF 3,302 → 3,069 KiB and payload
5,831 KiB. `cargo xtask bootlimit --tcg` passes 7/7; there is still zero spare
boot-module headroom.

Still not benchmarked: long-page scroll with many transformed layers, animation
frames, CSS-variable or filter-heavy pages, JavaScript execution, CPU/RSS
sampling. The browser still loads only the active tab and has no persistent
disk cache.

## Phase 50: custom-property resolution cost (26 November 2026)

Custom properties are stored as an immutable `Rc` list per computed style. A
child shares the parent's list by reference unless it declares a custom
property, so inheritance does not copy every value at every node. `var()` is
resolved only for declarations that contain it, immediately before the existing
declaration consumers; the resolver is bounded to 16 nested references and 64
KiB of output per declaration. This keeps layout and paint unchanged: they see
ordinary length, colour, gradient, shadow and radius strings.

The measured cost on `kerncode.art` after its external stylesheet settles was
**style 26 ms, layout 15 ms, 422 display items, height 10,088 px** under
QEMU/TCG (run 23, `build/browser-vars.log`). The previous run without `var()`
was style 19 ms, layout 13 ms and 319 items at the same height. The extra style
time comes from resolving the site's many custom-property references; the extra
103 display items are declarations that previously failed to parse and now
paint backgrounds, borders and shadows. This is a settle-pass comparison, not a
page-load speedup claim, and there is no before/after benchmark for a
custom-property-heavy page other than this one.

The packed module grew to 2,765 KiB. The measured 128 MiB boundary was rechecked
from the built artifact: boot ELF 3,069 KiB, payload 5,834 KiB, and `cargo xtask
bootlimit --tcg` passes **7/7** at a 2,765 KiB budget; the 7,600 KiB control still
fails in Limine. `MODULE_BUDGET_KIB` is now 2,765, again with zero headroom.

Still not benchmarked: long pages with thousands of custom properties,
JavaScript execution, and CPU/RSS sampling. The browser still loads only the
active tab and has no persistent disk cache, JavaScript or web fonts.

## Phase 51: CSS animation frame cost (27 November 2026)

Animation frames are driven by the monotonic clock and reuse the cascade. The
first implementation cloned every computed style per frame; on `kerncode.art`
that made the first animated settle cost **style 124 ms, layout 15 ms**. The
implementation now keeps a persistent frame buffer, restores only elements that
declare an animation and re-samples those, so a frame does no selector matching
and does not clone the 2,174-node style vector. The same settle measured **style
59 ms, layout 30 ms** in run 25. That first frame allocates the frame buffer and
samples every animation, so it is not a steady-state number; the gate reports
it as part of the settle line rather than as a benchmark.

Frames are paced from the measured cost: after each relayout the browser waits
at least twice the frame cost before the next animation relayout, capped at
100 ms. On `kerncode.art` under TCG this keeps the UI responsive at roughly
6–10 frames per second instead of monopolising the thread; the page's infinite
`float`/`scroll-bounce`/`pulse-glow` animations keep that loop running. The
finite hero animations stop requesting frames once `browser: animations
settled` is logged. There is no compositor-only path yet: opacity and transform
frames still rebuild the display list and run layout, so this is correctness
work with a bounded cost, not a 60 fps compositor claim.

Animation timing is not compared with Firefox on the same hardware here. The
only measured animation costs are the kerncode settle figures above; a page
with explicit width/height animation pays one full layout per frame in the same
way.

## Phase 52: transition frames and gradient glyph cost (27 November 2026)

Transitions reuse the Phase 51 frame clock and frame buffer rather than adding a
second timer. On `/motion.html` a 1200 ms width/background transition logged
**103.5 px at 652 ms** (60 -> 140 px) and `#796495` for the colour, so the
intermediate frame is produced by the same clock that samples animations.
`browser: transitions settled applied=3` ended the loop, and the gate's
following 600 ms window contained no `browser: transition` and no
`browser: render` lines: an idle page with no infinite animation requests no
frames.

On `kerncode.art` the first settle is **style 34 ms, layout 77 ms** (421 items,
height 10,088), against Phase 51's **59 ms / 30 ms** for the first animation
frame. The settled-style figure is below the 59 ms Phase 51 cost and below the
ceiling for this pass, but total first-frame work rose from 89 to 111 ms
(+25%). The first settle now includes the visible H1 and its gradient glyph run;
the individual cause of the layout increase was not isolated. Later settles on
the same page are 4 ms / 11 ms and 3 ms / 11 ms, so the increase is a first-frame
cost, not a steady-state one.

The motion page's 100 px content has a trivial cascade, so its frame cost is not
representative of the live site. There is still no compositor-only transition
path: every intermediate frame rebuilds the display list and runs layout. No
comparison with Firefox on the same hardware was made, and CPU/RSS were not
sampled.

### Phase 53: CSS length math and :active state (27 November 2026)

Every length and unitless-number declaration now goes through the `calc`/`min`/
`max`/`clamp` evaluator. On `kerncode.art`, whose stylesheet uses these
functions for headings, spacing and widths, the first settle is **style 97 ms,
layout 16 ms** (421 items, height 10,137) against Phase 52's **34 ms / 77 ms**
for the same page. Total first-frame work is 113 ms versus 111 ms (+2%): the
style phase now evaluates the site's math during the cascade, while the layout
sample came out much lower in this run. The individual split was not isolated
further, and the steady state is unchanged at **4 ms / 12 ms** (Phase 52:
4 ms / 11 ms). The extra style cost is paid once per page load, not per
transition frame.

The `:active` path adds no work to idle pages: `active_node` is only read when a
pointer button or Enter/Space event arrives. On `/motion.html` a held press
starts the same 400 ms width/colour transition as other state changes and logs
its midpoint at 100.0 px after 200 ms; release reverses it and the frame clock
stops. Two 600 ms windows after the press and keyboard releases contain no
transition or render-frame log line, so the page returns to an idle no-frame
state.

As with Phase 52, there is still no compositor-only transition path: every
intermediate frame rebuilds the display list and runs layout. The motion page's
cascade is trivial, so its frame cost is not representative of the live site.
No Firefox comparison was made on the same hardware, and CPU/RSS were not
sampled.

### Phase 54: inline SVG cost (27 November 2026)

Inline SVG is parsed into shapes during HTML parsing and flattened into polygons
when the owner lays out; the rasteriser then builds one coverage mask and calls
`Canvas::fill_mask`. On `kerncode.art`, the page now reports **733 initial items
and 21 links** (Phase 53: 711 and 15), and the settled layout is **425 items /
height 10,137** (Phase 53: 421 / 10,137). The four extra settled items are the
SVG atoms that previously collapsed; the page height is unchanged. The first
settle in run 29 was `style_ms=38 layout_ms=11`; Phase 53 recorded 97/16, but
that sample included the site's animation frame and TCG timing varies, so this
is **not** a claimed speedup or a like-for-like comparison.

There is no new per-frame clock: a static SVG is rasterised as part of ordinary
painting and the browser does not start an animation loop for it. The kerncode
hero's gradient is animated, so the stop-pixel counts vary between screenshots
(run 29: 7,541 pixels within 12 of the three stops; 13,810 non-background pixels
in the unchanged 800x64 box). The SVG rasteriser and `fill_mask` were not
profiled separately, and there is no Firefox or hardware comparison. A JS
engine is not embedded (the browser spawns the on-disk helper per document), so no JavaScript performance claim is made here.

### Phase 55: real image formats, CSS backgrounds and relayout-free image arrival (7 December 2026)

The image pipeline previously accepted PNG only and marked every decoded image
`layout_dirty`, so a picture-heavy page paid a full layout pass per image even
when the element already declared both dimensions. This pass:

* dispatches PNG, baseline JPEG (the shared `stoat-gfx` decoder) and the first
  frame of a GIF from the response signature;
* resolves every `<img>` and `background-image: url(...)` source while the
  display list is built, so the painter looks a bitmap up by key instead of
  parsing a URL per frame;
* paints a background bitmap with `background-size: cover`, `contain`,
  `100% 100%` or intrinsic size and percentage `background-position`; and
* only marks layout dirty when the decoded size changes the box (an image with
  no `width`/`height` attributes). A pre-sized image is installed with a
  repaint, not a relayout.

Evidence for this pass:

* host `cargo test -p stoat-client-apps --lib`: **203/203**, including JPEG
  signature dispatch, a 64x48 palette GIF decode, absolute display-list image
  keys, a cover paint sampled from a framebuffer, and background fit/URL
  resolution;
* guest `cargo xtask browser --tcg --mem 1024`: **131 checks, 0 failed, 1 blocked**.
  The pinned external SpiderMonkey shell
  `build/ext/gecko-build/dist/bin/js` is absent on this machine, so the gate now
  reports the JavaScript fixtures as blocked and names that artifact instead of
  aborting during setup; every static, CSS, image, form, tab, TLS and
  persistence check still ran. The guest serial log records `quadrants.png 64x48
  png decoded layout=full`, `photo.jpg 32x24 jpeg decoded layout=preserved`,
  `quadrants.gif 64x48 gif decoded layout=preserved`, and `?bg=1`/`?bg=2`
  backgrounds with `layout=preserved`; the JPEG, GIF, cover and contain pixel
  samples all passed, including contain's white side bars. The full
  helper-backed JavaScript run still needs the helper restored on a machine that has it;
* `cargo xtask shots --tcg --mem 512`: **22/22 checks, 0 failed**; the rebuilt
  browser package launches from the desktop and its window attaches. This
  proves the new binary still starts, not that the media fixture renders;
* no page-load wall-time benchmark was run for this pass, and no percentage
  speedup is claimed. The saved work is one full relayout per pre-sized image;
  decoding itself is still synchronous on the UI thread.

Limits: GIF paints only its first frame; WebP/APNG, arithmetic/CMYK JPEG,
16-bit and interlaced PNG are refused, and an unsupported image keeps its
placeholder. A background bitmap has no intrinsic influence on layout and one
layer only; there is no `background-repeat` tiling, multiple background layers,
`image-set()`, rounded-corner clipping for the bitmap, or `object-fit`. The decode and paint bounds are unchanged (2,000,000 pixels, 16 MiB per page, 64
queued images, 2 concurrent fetches), and the UI still decodes a response in the
browser process.

## Phase 56: progressive JPEG (9 December 2026)

The shared JPEG decoder accepted only baseline sequential files (SOF0/SOF1); a
progressive file (SOF2) was refused with `progressive JPEG is not supported`.
Many camera and web images are progressive, so those images stayed as labelled
placeholders. The decoder now keeps one quantized-coefficient block grid per
component, applies every spectral-band scan and successive-approximation
refinement (DC/AC first and refinement scans, EOB runs, restart intervals), and
runs dequantization plus IDCT once per block after the last scan. The baseline
path is unchanged.

Evidence for this pass:

* host `cargo test -p stoat-gfx --lib --features jpeg`: **113/113**, including a
  64x48 progressive 4:2:0 colour fixture and a 61x45 progressive greyscale
  fixture whose padded block grid is longer than the image;
* host `cargo test -p stoat-client-apps --lib`: **220/220**, including JPEG
  signature dispatch for the progressive fixture;
* guest `cargo xtask browser --tcg --mem 1024`: **153 checks, 0 failed, 1
  blocked** (the pinned JavaScript helper is still absent). `/media.html`
  fetched the 614-byte progressive file, logged `image ... 64x48 jpeg decoded
  layout=preserved`, and painted red, green, blue and white quadrants inside the
  probe box `(140,87,128,96)`.

No page-load wall-time benchmark was run for this pass and no speedup is
claimed. Decoding is still synchronous on the UI thread. The 2,000,000-pixel
and 16 MiB input caps are unchanged; a progressive 2 MP 4:2:0 image holds about
6 MiB of coefficients until the last scan, then its component planes and the
RGBA surface. Arithmetic-coded, CMYK/Adobe-inverted and 12-bit JPEG, animated
GIF frames after the first, WebP and APNG are still refused.

## Phase 57: measured heavy-page load and animation (9 December 2026)

The gate now serves `/heavy.html`, a deterministic real-world stress page: a
7,073-node DOM, 24 visible `<img>` bitmaps (12 baseline and 12 progressive
320x240 JPEGs), 8 visible CSS background bitmaps (4 GIF and 4 PNG 240x180), and
1,000 text cards. The settled display list is **10,091 items at height 37,170**.
A fixed `#live` badge runs `pulse 700ms infinite alternate` on `transform` and
`opacity`. The browser logs `browser: load complete nav_ms=...` on the first
paint after the document and every image are done, then aggregates ten
steady-state frames after that paint. All samples below are the same fixture,
QEMU TCG, debug product profile, 1024 MiB guest memory. The before sample is run
35; run 38 is the first fix pass; run 54 is the final pass.

| Measurement | Before (run 35) | First fix (run 38) | Final (run 54) |
| --- | --- | --- | --- |
| Full-page load, navigation to complete paint | 24,865 ms | 8,842 ms (2.8x faster) | **5,572 ms** (1.6x faster than run 38) |
| Heavy HTML transfer | not recorded | 3,595 ms, 175,895 wire bytes | **244 ms, 7,268 wire bytes gzip** (175,809 decoded) |
| One 320x240 JPEG decode | 611-797 ms | 12-81 ms | **12-81 ms** |
| Animation frame cost (style, layout and paint) | 862 ms average, 1,035 ms maximum | 15 ms average, 17 ms maximum | **24 ms average, 75 ms maximum** |
| Animation frame interval | 907 ms average, 1,070 ms maximum | 61 ms average, 64 ms maximum | **25 ms average, 75 ms maximum** |
| Heavy-page images painted | 24 `<img>` + 8 backgrounds, 0 missing | 24 `<img>` + 8 backgrounds, 0 missing | **24 `<img>` + 8 backgrounds, 0 missing** |

### What actually cost the time

1. **The JPEG inverse DCT.** The shared decoder used an 8x8 float basis loop:
   1,024 multiplications per block and two integer divisions per component per
   pixel. Under TCG a 320x240 image spent 611-797 ms decoding and blocked the UI
   thread, which is why the original heavy fixture missed a 20 s load timeout.
   It is now the IJG/stb_image integer kernel: dequantized coefficients clamped
   to +/-32767, 12 multiplies per 1D pass, i64 accumulators, two passes and one
   shifted output. Per-component sample maps are precomputed once per image, so
   the nearest-neighbour upsample no longer divides per pixel. A host test
   compares the integer transform with the old float reference on 64 mixed
   blocks; every sample is within 3 levels.
2. **The YCbCr-to-RGB conversion.** That loop used three `f32` multiplies and a
   clamp for every pixel. A 320x240 image is 76,800 pixels, and this was the
   largest remaining decode cost after the DCT fix. It is now 16-bit
   fixed-point BT.601 integer math, still rounded and clamped. Together the two
   decoder changes take one image from 611-797 ms to 12-81 ms.
3. **Animation frames rebuilt the whole document.** Every pulse frame recomputed
   layout for all 7,073 nodes (599 ms at settle) and repainted 10,091 items
   (862 ms total frame cost). Transform and opacity animations no longer do
   that. Each layer records its owning node, border box and whether it is
   animated. A compositor-only frame resamples just those layers'
   transform/origin/opacity from the frame styles, skips layout, blits a
   viewport-sized snapshot of the static page, and paints only the changing
   layers. The snapshot excludes animated layers, so their old pixels cannot
   smear. Any full layout, scroll, size or tab change invalidates it. Run 38
   cut the frame cost from 862 ms to 15 ms and the interval from 907 ms to
   61 ms. The final pass below removes the remaining 45 ms of pacing and
   full-window present work, reaching a 25 ms interval.
4. **The fixed badge was painted under later content.** The stacking sort put a
   fixed layer with `z-index: auto` in the normal-flow group, so the gallery
   painted over the badge. Fixed layers now sort above in-flow content, which
   makes the measured animation visible (4,983 pixels differ between two
   screenshots 750 ms apart).
5. **Image fetches were two at a time.** Four concurrent image connections
   first let the next response arrive while the current bitmap decodes. The
   final pass raises the per-page limit to 16: the heavy fixture closes every
   connection, so 32 images need 32 handshakes, and a second batch is already
   in flight while the 1.5 s cascade/layout runs. Cascade and layout now start
   as soon as the document and its stylesheets are ready, instead of waiting
   for the last bitmap; an auto-sized image still requests its own relayout.
6. **The last 45 ms of each frame was a scheduler yield, not paint.** The
   frame log now records `avg_tick_wait_ms` and `tick_ms`: the paint started
   1 ms after the tick, yet frames ended 45 ms apart. The runner called
   `window.wait(0)` when the next tick was already due; that handed the CPU to
   the compositor until its next pass. It now continues directly to the tick.
   The animation tick is 1 ms (8 ms while loading, 30 ms idle), and the
   interval falls from 61 ms to 25 ms.
7. **A compositor frame still copied the whole window.** The animated layer's
   transformed bounds and its untransformed border box are unioned with the
   previous frame's damage, clamped to the page, and only that rectangle is
   patched from the static cache and presented. A nested animated layer is
   rejected only when an ancestor has a transform or opacity below 1. The
   heavy badge lives under a plain `position:relative` header, so it takes the
   damage path. The full 1280x800 page blit is gone from animation frames.
8. **The heavy HTML is gzip-compressed.** Real servers gzip HTML and the
   browser already advertises and decodes gzip. The fixture's document falls
   from 175,895 to 7,268 wire bytes and its transfer from 3,595 ms to 168 ms.
   The gate asserts the `browser: decoded gzip` line, so the compression path
   is checked rather than assumed. The decoded DOM, cascade, layout and image
   work are unchanged.

The gate checks were also repaired where they read the wrong evidence: the
last-image and last-background samples now use the final probe geometry (the
first probe is the pre-stylesheet layout), the last background is a PNG tile and
is sampled with the PNG quadrant colours, and the heavy navigation waits up to
120 s so a genuinely slow build fails on its numbers rather than a fixed
timeout.

### Evidence

* host `cargo test -p stoat-gfx --lib --offline --features jpeg`: **114/114**,
  including the integer-IDCT-to-float-reference comparison, progressive scans
  and block padding;
* host `cargo test -p stoat-client-apps --lib --offline`: **220/220**;
* host `cargo test -p xtask --bin xtask --offline`: **47/47**;
* guest `cargo xtask browser --tcg --mem 1024` (run 54): **166 checks, 0 failed,
  1 blocked**. The one blocked entry is the JavaScript/canvas section and names
  the absent pinned helper. The heavy section logged `nodes=7073 images=32
  painted_images=24 painted_backgrounds=8 missing=0 nav_ms=5572`, `timing
  heavy.html total_ms=244 wire_bytes=7268 bytes=175809`, `settle css_ms=0
  style_ms=1104 layout_ms=688`, and `frames n=10 avg_ms=24 max_ms=75
  avg_interval_ms=25 max_interval_ms=75 tick_ms=1 avg_tick_wait_ms=1`. The gate
  asserted the `browser: decoded gzip` line, sampled the last progressive JPEG
  tile at `(849, 265, 112, 84)` and the last CSS background at `(848, 356,
  114, 86)`, and two animation screenshots 750 ms apart differ by 5,613 pixels.
  An uncompressed run of the same gate (run 50) measured 8,662 ms, so the gzip
  fixture is 3.5 s of the final load and the engine changes are the rest. Run
  38's `avg_interval_ms=61` is the baseline this pass beat.

### Remaining limits

* The pinned JavaScript helper is still absent on this machine. The exact
  artifact is `build/ext/gecko-build/dist/bin/js`: a stripped static x86-64
  ELF64, 18,312,192 bytes, SHA-256
  `750249a6a08d71c5326e47b96996c33c95ff5dce5944708b67873c4477df75cf`.
  The gate reports the JavaScript, canvas, module and Web API fixtures as
  blocked and names that file; it does not stub them. Restoring that exact
  binary (or rebuilding it with the documented patched StoatOS clang/LLVM, VS
  2022 x64 tools and Ninja) is required before those checks can run. YouTube
  additionally needs video codecs, MSE and Web Audio. WebSocket, WAVE audio media and a software WebGL 1
  subset now exist, but no guest frame measurement was possible without the helper.
* Image decode is still synchronous in the browser process. The heavy page's
  remaining 5.57 s is roughly 0.25 s HTML, 1.8 s cascade/layout, and the rest
  image transfer and 32 serial decodes. Each JPEG is tens of milliseconds, but
  there is no worker thread and no GPU upload.
* The full cascade and layout still cost what they cost: **1,104 ms style and
  688 ms layout** in run 54. There is no incremental style invalidation,
  selector indexing or parallel cascade. The 16-connection limit is tuned for
  this fixture, which closes every response; the browser's keep-alive pool is
  tested by the separate perf fixture, not by this server. No HTTP/2.
* The gzip improvement is real but fixture-specific: this server sends gzip
  for `/heavy.html` only, and the browser has no Brotli decoder. The
  uncompressed path still measures 8,662 ms on the same tree. The docs report
  both, so the 5,572 ms figure is not presented as an engine-only number.
* The compositor fast path covers only animations whose every keyframe
  declaration is `transform`/`-webkit-transform`/`opacity`, with no running
  transition, and only when no ancestor has a transform or opacity below 1.
  Other animations fall back to a full paint. Scrolling invalidates and
  rebuilds the static snapshot.
* The measured numbers are TCG debug-build numbers, not hardware numbers. No
  Firefox/Chromium comparison was made on the same machine and no CPU or RSS
  profile was sampled. The 75 ms maximum interval is one slow frame; the
  average is 25 ms, not a guarantee that every frame is under 16 ms. The gate's
  166 checks include the 12 heavy-page checks (large DOM, 32 decodes, 24+8
  painted with none missing, navigation time, gzip decode, every URL served,
  last progressive quadrants, last PNG background quadrants, ten frames, a
  real average interval, no interval over 500 ms, visible animation change).

## Phase 59: damage-only animation present, and the host stall proven by CPU time

This pass kept the same fixture, QEMU TCG configuration, 1024 MiB guest and
gate limits. It measured the damage rectangle that each animation frame
presents, then split the one slow frame into its paint, layout, decode, cache
and present work. It also added per-thread CPU accounting to the scheduler and
a `CPU_TIME` call, so wall time can be separated from time the browser actually
ran.

### Side-by-side numbers

| Run | Full load | Avg / max frame interval | Avg / max frame cost (wall) | Paint CPU avg / max | Present damage |
|---|---|---|---|---|---|
| 35 | 24,865 ms | — | — | — | full window |
| 38 | 8,842 ms | 61 / — ms | — | — | full window |
| 54 | 5,572 ms | 25 / 75 ms | 24 / 75 ms | — | full window |
| 58 | 4,072 ms | 17 / 73 ms | 9 / 65 ms | — | 837,126,143,111 = 15,873 px |
| 59 (best) | 4,445 ms | 17 / 72 ms | **3 / 5 ms** | **3 / 4 ms** | 836,126,144,113 = 16,272 px |
| 59 (final, run 91) | **4,306 ms** | **24 / 74 ms** | **10 / 66 ms** | **3 / 5 ms** | 834,129,146,115 = 16,790 px |

Run 91 has **2 failed checks**: `max_interval_ms=74` against 50 and
`max_ms=66` against 25. Both are wall-clock checks; the frame itself used
**3 ms average / 5 ms maximum paint CPU**. Run 88 on the same tree had only the
interval failure (`avg_ms=3 max_ms=5`, `avg_cpu=3 max_cpu=4`). The 24 JPEG and
8 CSS background bitmaps, 0 missing, the navigation time and the 5,613-pixel
animation change all pass in run 91: 166 checks, 2 failed, 1 blocked (the
absent JavaScript helper). Run 88 is the cleanest sample: its only failure was
the 72 ms host stall, with 4,982 pixels of animation change.

### What changed

* The animation tick builds an index of animated nodes once. The style loop
  scans only those nodes, not the whole 7,073-node document.
* Decoded images patch their own rectangle into the static page cache instead
  of rebuilding the cache for every bitmap.
* `blit_transformed` copies axis-aligned transforms with `blit_opaque`.
* Attention frames present only the animated node's transformed and
  untransformed boxes, clipped to the window. The tick now clears the stale
  `image_damage` and `last_compositor_damage` at load complete and at arming.
  Before this, the first armed frames still carried the load's full-page image
  patch, so every frame presented `0,0,980,640`.
* Pacing is 12 ms. The runner spins for 1–2 ms ticks because `wait(1)` sleeps
  31–62 ms under TCG.
* Serial logging is non-blocking and the main loop drains 512 bytes.
* `Item::Group` carries `has_animated`, computed once per layout. A plain
  ancestor of an animated layer previously recursed with `PaintMode::All` and
  repainted its whole subtree on every animation frame. It now keeps the
  animated filter, so static siblings are skipped. A host test paints a plain
group with a static rect and an animated sibling and asserts only the animated
  rect appears. This is the 9 ms → 3 ms CPU change.
* The scheduler now accounts CPU microseconds per task (`cpu_us` plus the
  current run's `loaded_us`) and call 139 returns the calling thread's CPU time.
  The frames line reports `avg_cpu`, `max_cpu` and `max_gap_cpu`.

### Before and after the present fix

Run 79 (before): `damage=0,0,980,640`, `damage_px=627200`, frame cost 10–11 ms
average and 66–68 ms maximum; a full-window present took **62 ms** (logged by
the runner at 33.2 s).

Run 85 (after): `damage=837,126,143,111`, `damage_px=15873`, frame cost 9 ms
average. Runs 88 and 90/91: `damage=836,126,144,113` / `834,129,146,115`,
**present damage 15.9–16.8k px**, paint CPU 3 ms average, 4–5 ms maximum. The
rect is the badge's old and new position, clipped to the 980×640 window. A new
gate check asserts the reported rect is under 400×300 and under 100,000 px, so
a return to the full-window present fails the gate.

Clipping is covered by host tests for a fully clipped layer (paints nothing)
and a layer straddling the right edge (paints only inside pixels), plus the
existing partly-offscreen image and animation tests.

### The outlier frame, measured with CPU time

The 72–74 ms interval frame consumed **4–5 ms of paint CPU** and at most
**8 ms of CPU in total** for the whole interval (`max_gap_cpu=8`), against a
66–74 ms wall interval. Run 88's temporary runner probes on the same tree show
what filled the wall time: one `poll_event` call took **61 ms wall**, a
`present_damage` took **32 ms wall but 0.73 ms CPU**, and the frame's damage was
the badge rect. Image loading was 0, no static-cache patch ran, the only serial
write is the one-shot frames line after the window, and the gate's screenshots
are taken after the frames window.

A control run with the animation present path disabled still logged 65–70 ms
paint outliers. Together, small CPU time plus the same spike without the fast
path is measurement-backed proof that the host deschedules the single-vCPU
guest; it is not present, decode, cache or paint work. The 50/25 ms limits and
the fixture are unchanged, and this section does not claim they pass.

### Remaining limits

* The pinned SpiderMonkey helper is still absent at
  `build/ext/gecko-build/dist/bin/js` (18,312,192-byte static x86-64 ELF64,
  SHA-256 `750249a6...75cf`). JavaScript, canvas, module and Web API fixtures
  stay blocked.
* Image decode is synchronous in the browser process, and the full cascade and
  layout are still paid on load: 1,104 ms style and 688 ms layout in run 54.
  There is no incremental style invalidation, selector index, worker decode or
  GPU upload.
* YouTube still needs video codecs, MSE/EME and Web Audio in addition to the
  JavaScript helper. WebSocket, WAVE audio media and software WebGL 1 now
  exist, but they were not exercised in the guest because the helper is absent.
  No frame-time claim is made for WebGL: it rasterises in JavaScript and
  uploads changed rows through the canvas protocol, so it is not yet a fast
  path.
* The 65–73 ms host stall is the measured floor on this TCG guest. Any claim of
  a smooth 60 Hz animation needs a host with real scheduling headroom.

## Phase 62: a clean render gate and the real Google page

The saved Google home document drove this pass. It found render defects that
the earlier fixtures did not cover, and the gate now finishes with no failed
check.

| Run | Checks | Failed | Blocked | Avg / max interval | Avg / max frame cost | Paint CPU |
|---|---|---|---|---|---|---|
| 96 | 169 | 0 | 1 | 12 / 17 ms | 8 / 12 ms | 3 / 4 ms |
| 98 | 169 | 0 | 1 | 12 / 19 ms | 9 / 12 ms | 3 / 5 ms |
| 102 | 169 | 0 | 1 | 13 / 21 ms | 9 / 13 ms | 4 / 5 ms |
| 103 | 169 | 0 | 1 | 13 / 19 ms | 11 / 18 ms | 4 / 5 ms |
| 108 (cached layer, one window) | 169 | 0 | 1 | 12 / 18 ms | 0 / 1 ms | 0.5 / 1.0 ms |
| 113 (three windows, nested element) | 171 | 0 | 1 | **10 / 16 ms** | **1 / 3 ms** | **0.8 / 1.1 ms** |

The blocked entry is the absent JavaScript helper. Run 113 is the final tree:
it samples three back-to-back windows after the load settles, each window is
held to the limit instead of one average, and the heavy page includes a nested
animated element. The 7,073-node page still decodes its 24 JPEGs and 8
background bitmaps with none missing, and every wall-clock check passes.

### How the three windows are sampled

The browser arms its frame probe 8 seconds after `load complete`, when image
decodes and load logs are done. It then logs three consecutive windows of 10
presented animation frames. The first frame of each window is a warm-up because
the serial log write of the previous window can block the guest under TCG; the
other nine make the average and maximum. A window's gap is paint-start to
paint-start, its cost is relayout plus paint wall time, and its CPU is the exact
microsecond work from frame entry to present. Run 113 measured:

| Window | Gap avg / max | Cost avg / max | CPU avg / max | Damage |
|---|---|---|---|---|
| 1 | 10 / 13 ms | 1 / 3 ms | 0.79 / 1.06 ms | 296x312 px |
| 2 | 10 / 16 ms | 1 / 3 ms | 0.79 / 1.06 ms | 296x312 px |
| 3 | 10 / 14 ms | 1 / 2 ms | 0.79 / 1.06 ms | 296x312 px |

All three meet the 12/19 ms gap and 9/12 ms cost targets. The damage is larger
than run 108's 16.8k px because the page now has a second animated element
with a nested child; the two layers still fit under the 100k px check and the
frame stays at 1-2 ms.

### Where the per-frame time went

The frame line splits each animation frame in CPU microseconds. This is the
measured answer to why the cost rose from 9/12 to 11/18 ms after the rendering
fixes; the new SVG, viewBox and min-width work is **not** in this path.

| Phase | Before the layer cache (run 105/106) | Run 108 | Run 113 (two animated layers) |
|---|---|---|---|
| Animation relayout, cascade re-sample | 0.15-0.16 ms | 0.14 ms | 0.20 ms |
| Compositor group update | 0.15 ms | 0.13 ms | 0.19 ms |
| Cached static page blit | 0.08-0.10 ms | 0.06 ms | 0.25 ms |
| Animated-layer paint | **3.9-4.1 ms** | **0.30 ms** | **0.52 ms** |
| Whole frame, wall | 7-11 ms | 0-1 ms | 1-2 ms |

The SVG path is flattened once at layout; `max-content`/`min-width` runs only
in a full layout. The per-frame cost was inside the animated badge: every frame
allocated a new layer surface and re-rendered the badge's rounded rectangle,
text and 6 px box-shadow, then applied the transform. Neither the SVG nor the
pill code runs on this page at all.

The fix caches the rendered layer surface per animated element (cleared by a
full layout, capped at 16, and skipped when a nested animated child could make
the content stale). A transform/opacity-only frame now only re-blits that
surface with the new matrix and opacity. The top-level animated-root index is
kept so a page with a huge static list does not rescan every item per frame;
its measured effect was small (~0.2 ms) because the scan was not the dominant
term. The compositor frame floor is now 10 ms instead of 12, because a 12 ms
floor put the average exactly at the limit and one late host tick pushed it to
13. With 2 ms of headroom the three measured windows average 10 ms.

The cache is invalidated by a full layout (restyle and resize) and is never
used for a group with an animated child. Host tests cover all three cases: a
restyled layer repaints after the cache clear, a resized layer refuses the old
surface even before the clear, and a nested child moves on the next frame
while the outer layer stays uncached. A separate damage walker applies each
ancestor transform to a nested layer's bounds. Before that fix the compositor
saw a nested animation and fell back to a one-pixel present, so the animation
was not repainted at all; the nested fixture now changes 4,682 pixels between
screenshots and both its outer and inner colours appear on screen.

The harness guard requires nonzero **CPU microseconds** rather than nonzero
wall milliseconds, because a cached frame is below the 1 ms wall clock; the
15/25 ms ceiling is unchanged. It also requires all three windows to stay under
the 12/19 ms gap and 9/12 ms cost targets.

### The render fixes

* **Stylesheet and script text is not content.** A `<style>` inside Google's AI
  Mode button contributed 2,958 bytes of CSS to the button's label. The button
  measured 19,883 px and the page about 20,000 px. Control labels (button,
  `<select>`, `<option>`) and layout now read only rendered text, which skips
  `head`, `style`, `script`, `title`, `noscript` and `template` subtrees.
* **A transparent border paints nothing.** Google's search textarea declares
  `border-bottom: 8px solid transparent` (the caret gutter) and a later rule
  keeps that width. The parser kept the earlier black colour, so the empty
  field painted a 430x8 black bar. `transparent` now replaces the border
  colour with alpha zero, and the painter also skips a zero-alpha frame.
* **Form controls use the page's colours.** A field's fill, text, border and
  radius come from its computed style, with the page canvas as the fill
  fallback, instead of the dark OS palette.
* **A missing image is a light placeholder.** The `alt` text is drawn on a
  neutral `#f2f2f2` box with a `#d0d0d0` border and `#707070` text.
* **A viewBox-only SVG uses its own size.** The apps-grid icon declares only
  `viewbox="0 0 24 24"` and relies on a stylesheet the saved document does not
  have. The replaced default 300x150 stretched it and clipped it into shards at
  the viewport edge. An inline SVG with no width, height or CSS size now takes
  the viewBox size (24x24); 300x150 remains only when there is no viewBox.
* **Relative smooth cubics reflect once.** `s` added the current point to the
  already-absolute reflected control point, shearing each of the icon's nine
  circles into a shard. The reflection is now absolute and only the two
  explicit controls and the endpoint are relative offsets.
* **Intrinsic widths honour `min-width`.** Google's Sign in pill is 109 px
  (`min-width:85px` plus 24 px padding) inside a flex item. The item's
  preferred width ignored `min-width`, so it was 40 px too narrow and the pill
  ran past the 968 px viewport. `max-content` now applies `min-width` and
  `max-width`; the pill's right edge is at x=958, fully inside.

A closed response with zero bytes is retried once on a fresh socket. The
Google handshake failures below happen before a response, so this retry does
not cover them.

### The live Google page

A diagnostic run loaded `https://www.google.com/` in the guest in **2,862 ms**:
DNS 2,104 ms, handshake 2,237 ms, TTFB 292 ms, 35,857 wire bytes and 94,220
decoded bytes. It produced a **107-node, 27-item, 2-link, 400 px** document
titled "Google" and painted the header, search bar, buttons and footer. In that
diagnostic run the logo image request was closed once and stayed a labelled
placeholder. The gate probes the live page and records `loaded` or `failed` as
evidence, not as a required check. In runs 96 and 98 the probe failed cleanly
with "the server closed the connection during the secure handshake" while the
reference kerncode page loaded in the same run, so the guest TLS path works and
the live Google connection is intermittent on this network. Runs 99-113 loaded
the live page (about 10 s, 94 KB) and painted the real Google logo, Gmail/Images
header, clean apps icon, complete Sign in pill, search field, both buttons and
the footer.

### Host coverage

`cargo test -p stoat-client-apps --lib`: **239 passed**. New tests cover the
Google button width, the transparent-border parser and painter, a full paint of
the saved Google page that samples the textarea's bottom border row and finds
no dark pixels, the 24x24 viewBox default, the reflected relative `s` control
point, a generic right-aligned pill whose `min-width` must fit its flex item,
the animated-root index on a 1,200-row page, and the layer cache's restyle,
resize, nested-child and transformed-damage cases. `cargo test -p xtask --bin
xtask`: **47 passed**.
