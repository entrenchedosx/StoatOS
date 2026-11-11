# Compatibility evidence

## What this is

TigerWeb has an internal, standards-derived compatibility baseline for the
subset it implements. It is not Web Platform Tests (WPT), not an Acid test and
not evidence of Edge-level or modern-site compatibility.

Run it with:

```bash
cargo test -p tigerweb --test compatibility
```

The file [`tests/compatibility.rs`](../tests/compatibility.rs) contains 13 checks.
Each asserts a behavior derived from HTML, CSS, URL or security standards for
the subset the engine actually implements. They complement, rather than replace,
the crate unit tests and end-to-end pipeline tests.

## Current baseline

| # | Check | Area |
|---|-------|------|
| 1 | ID/class/type selector specificity and source rules | CSS cascade |
| 2 | Author `!important` beats inline normal; inline normal beats author normal | CSS cascade |
| 3 | Inherited colour/font size; non-inherited background | CSS inheritance |
| 4 | HTML whitespace collapsing and line trimming | HTML text |
| 5 | Whitespace between inline elements preserves separation | HTML text/inline layout |
| 6 | Malformed nesting recovers to a valid DOM | HTML error recovery |
| 7 | Explicit width/height/padding/margin border and content boxes | CSS box model |
| 8 | Auto width fills the containing content box | CSS layout |
| 9 | `display: none` removes the box but not siblings | CSS layout |
| 10 | Text wraps within a specified content width | Text layout |
| 11 | Document height controls the clamped scroll range | Scrolling |
| 12 | RFC 3986 relative/network-path resolution; active schemes rejected | URL |
| 13 | Strict policy blocks file, loopback and private destinations | Security |

All 13 pass in the 0.2 tree. The general workspace suite also covers parsing,
limits, HTTP framing, redirects, TLS configuration, rendering, link hit-testing,
resource concurrency/caching and the full pipeline; see the README test summary.

## Resource-loading evidence

External resources have a separate loopback-only integration suite:

```bash
cargo test -p tigerweb --test resources
```

The eight checks use a local HTTP server (`127.0.0.1:0`) and assert through the
public `Engine::load` API:

| Check | Observable result |
|-------|-------------------|
| External CSS with `<base>` | Relative and absolute URLs resolve; document-order cascade changes computed colour, font size, layout and paint |
| Missing stylesheet | HTTP 404 becomes a diagnostic; the page still lays out and paints its text |
| Timed-out stylesheet | Read timeout becomes a diagnostic; the page still renders |
| Oversized stylesheet | The CSS/subresource byte limit skips the sheet; the page still renders |
| Subresource budget | Count/total-byte limits stop further fetches without aborting the document |
| PNG image | Bytes are fetched, decoded, laid out as a replaced box and rasterized into the surface |
| Duplicate image URL | One fetch and one decoded `Arc<ImageData>` are shared by both image elements |
| Redirected stylesheet | The redirect is followed, the final URL is recorded, and the redirected CSS applies |

These are regression checks for the subset above. They are not WPT results and
say nothing about modern-site compatibility.

## Supported subset

This is a functional matrix, not a conformance percentage.

| Area | Supported now | Not supported |
|------|---------------|---------------|
| HTML | elements, attributes, text, comments, doctype, entities, raw text/RCDATA, implicit structure, common auto-closing, basic recovery | full HTML5 insertion modes, adoption agency, foster parenting, templates, foreign content, forms, scripting |
| CSS syntax | rules, declarations, type/class/ID selectors, descendant/child combinators, specificity, cascade, inheritance, `!important`, UA sheet | attribute/pseudo selectors, pseudo-elements, media queries, custom properties, animations, layers, `@import` |
| CSS properties | `display`, `color`, `background-color`, `font-size`, `width`, `height`, `margin`, `padding`, `text-decoration` | borders, backgrounds, positioning, flex/grid, tables, transforms, transitions |
| External resources | `<link rel=stylesheet>` cascaded in document order; `<img src>` PNG decoded and painted; bounded parallel fetch, per-document URL dedupe, redirect final URLs, RFC 3986/`<base>` resolution, per-resource failure diagnostics and budgets | CSS `url()`/`@import`, JPEG/GIF/WebP/SVG, `srcset`/`<picture>`, cross-page caching, forced cancellation, media-query-gated loading |
| Layout | block flow, inline text wrapping, margin collapsing, padding, auto/fixed dimensions, block replaced images, vertical scrolling | inline formatting contexts in full, inline image alignment, floats, tables, flex/grid, writing modes, fragmentation |
| Rendering | rectangles, text, clipping, underlines, alpha, nearest-neighbour image scaling | filters, transforms, compositing, image interpolation, font shaping/loading |
| URL | http/https/file, percent encoding, IPv4/IPv6 hosts, dot segments, relative resolution | IDNA, `data:`, `blob:`, `about:`, custom schemes |
| Networking | HTTP/1.1 GET, Content-Length/chunked, redirects, TLS verification, limits | HTTP/2/3, compression, keep-alive, cookies, proxies, auth, caching |
| Security | URL policy, loopback/private blocking, size/depth limits, typed errors | sandbox/site isolation, CSP enforcement, permissions, storage controls |

## Why WPT is not integrated yet

Most WPT tests require a JavaScript-capable harness and DOM APIs. TigerWeb 0.2
has no scripting engine, so running those tests would produce meaningless
failures or skipped results. Cherry-picking a handful of JavaScript-free tests
and calling it "WPT compliance" would misrepresent progress.

The roadmap reserves the conformance phase for a real harness: a pinned WPT
revision, a runner that executes tests in the browser's own engine, published
pass/skip/fail counts and an explicit exclusion policy. Until then, this
repository reports only its internal baseline and must not be described as
standards-compliant.

## Adding a compatibility case

1. Pick behavior that the engine claims to implement, with a standards citation
   in the test or comment.
2. Use the public `Engine` API, not private internals.
3. Assert observable DOM/style/layout/render outcomes, not implementation
   details.
4. Keep fixtures self-contained (inline CSS, no network) so the baseline is
   deterministic.
5. Run `cargo test -p tigerweb --test compatibility` and update this table if
   the check set changes.

New features must not reduce the baseline. A deliberate behavior change requires
updating the affected expected values and documenting why the old expectation
was wrong.

## Reporting rules

- State the command and the number of checks that passed.
- Never convert this baseline into an "X% web compatible" claim.
- Separate internal regressions from external conformance results.
- Report skipped/unsupported areas explicitly.
- Treat performance and security as separate evidence streams.
