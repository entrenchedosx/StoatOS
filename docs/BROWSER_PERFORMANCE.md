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

Limits: GIF paints only its first frame; WebP/APNG, progressive/arithmetic/CMYK
JPEG, 16-bit and interlaced PNG are refused, and an unsupported image keeps its
placeholder. A background bitmap has no intrinsic influence on layout and one
layer only; there is no `background-repeat` tiling, multiple background layers,
`image-set()`, rounded-corner clipping for the bitmap, or `object-fit`. The
decode and paint bounds are unchanged (2,000,000 pixels, 16 MiB per page, 64
queued images, 2 concurrent fetches), and the UI still decodes a response in the
browser process.
