# TigerWeb

A pure-Rust web browser and browser-engine foundation for **TigerOS**.

TigerWeb 0.2 is an interactive foundation, not a Chrome replacement. It parses,
styles, lays out, paints, loads, links and scrolls real HTML pages through its
own pipeline, with no Chromium, Electron, CEF, WebKit or system webview anywhere
in the dependency graph.

![TigerWeb rendering the bundled sample page](docs/sample.png)

The screenshot above was produced by TigerWeb's own renderer from
[`examples/sample.html`](examples/sample.html). The bitmap text is the bundled
5x7 ASCII font, not a system font or browser rendering.

## What is implemented

| Area | Working foundation |
|------|--------------------|
| HTML | Explicit-state tokenizer, character references, comments/doctype, raw-text and RCDATA elements, a documented HTML5-subset tree builder, malformed-input recovery |
| DOM | Arena-backed document/element/text/comment nodes, attributes, parent/child links, safe mutation, traversal and tag lookup |
| CSS | Tokenizer, stylesheet/rule/declaration parsing, type/class/ID selectors, descendant and child combinators, specificity, cascade origins and `!important`, inheritance, UA stylesheet |
| Style properties | `display`, `color`, `background-color`, `font-size`, `width`, `height`, `margin`, `padding`, `text-decoration` (including shorthands and `px`/`em`/`%` values) |
| Layout | Block formatting, measured text with wrapping, margins and collapsing sibling margins, padding, fixed/auto widths and heights, viewport and document height, vertical scrolling |
| Rendering | Backend-independent display list (fills, text, images, clip push/pop), RGBA8 software rasterizer, nearest-neighbour image scaling, 95-glyph bitmap font, alpha compositing, underline decoration |
| Resources | External `<link rel=stylesheet>` sheets cascaded in document order; `<img src>` PNG bytes decoded into RGBA8 and painted as replaced boxes; bounded parallel fetching, per-document URL deduplication, redirect-aware final URLs, `<base>`/RFC 3986 resolution, per-resource diagnostics and budgets |
| Networking | HTTP/1.1 GET over TCP and TLS, strict bounded response parsing (`Content-Length`, chunked, trailers), redirects with policy checks, timeouts, response/header/subresource limits |
| TLS | `rustls` with `ring` and `webpki-roots`, certificate-chain and hostname verification, ALPN restricted to `http/1.1`; no verification-bypass API |
| Security | Strict/development URL policies, loopback/private-address blocking, bounded parsers, structured security and limit errors, credential redaction |
| Desktop app | Native host window, caret-editing address bar, clickable links with hover feedback and cursor changes, Go, Back/Forward history with scroll restore, draggable scrollbar, loading/error states, wheel/keyboard scrolling, resize reflow, generation-tagged stale-load rejection |
| Quality | Full workspace test suite, including 13 standards-derived compatibility checks and 8 loopback resource-loading checks; headless desktop state-machine tests; loopback socket integration test; real HTTPS verification; Criterion benchmarks; sample-page renderer |

## What is deliberately not implemented

TigerWeb 0.2 does **not** claim JavaScript, complete HTML5, complete CSS, or
compatibility with modern websites. In particular:

- No JavaScript engine, DOM scripting, events or forms.
- Image decoding is PNG-only. There is no JPEG, GIF, WebP, SVG, canvas, audio,
  video, `<picture>`, `srcset` or web-font loading. Images become block-level
  replaced boxes; inline image alignment, `object-fit` and animated images are
  not implemented.
- External resources are limited to `<link rel=stylesheet>` and `<img src>`.
  There is no CSS `@import` or CSS `url()` fetching, no media-query-gated
  stylesheet scheduling, no `<script src>` and no cross-page resource cache.
  Duplicate URLs are coalesced within one document, and up to four subresources
  are fetched at once; a slow resource still delays that document's load. The
  desktop host invalidates stale document results, but blocking reads already in
  progress are not forcibly interrupted.
- No tables, flexbox, grid, floats, positioning, inline-block, borders,
  border-radius, shadows or transitions.
- No full HTML5 tree construction: no adoption agency algorithm, foster
  parenting, `<template>` fragments or foreign content.
- No cookies, storage, CSP enforcement, service workers, caching or
  authentication UI.
- No HTTP/2, HTTP/3, compression, connection reuse, proxies or charset
  conversion. Bodies are decoded as UTF-8 lossily.
- No accessibility layer, tabs, downloads or sandboxed renderer process.
- The desktop shell is a development host built on `minifb`; the engine crates
  do not depend on it.

These are documented limits, not hidden stubs. See
[`docs/architecture.md`](docs/architecture.md) and
[`docs/security.md`](docs/security.md).

## Workspace

```text
TigerWeb/
├── crates/
│   ├── tigerweb-core/       geometry, colours, limits, text metrics
│   ├── tigerweb-url/        parsing, normalisation, resolution
│   ├── tigerweb-security/   URL policy, limits, origins, redaction
│   ├── tigerweb-dom/        arena DOM and safe mutation
│   ├── tigerweb-html/       tokenizer and subset tree builder
│   ├── tigerweb-css/        CSS parser, selectors, cascade, computed style
│   ├── tigerweb-layout/     block/text layout, scroll state
│   ├── tigerweb-render/     display list, bitmap font, software rasterizer
│   ├── tigerweb-net/        HTTP/1.1, TLS transport abstraction, redirects
│   └── tigerweb-platform/   platform traits and host adapters
├── apps/tigerweb-desktop/   host browser window (minifb)
├── src/                     `tigerweb` facade and `Engine`
├── examples/                sample page, PNG renderer, live fetch
├── benches/                 Criterion benchmarks
├── tests/                   end-to-end pipeline tests
└── docs/                    architecture, security, TigerOS, performance
```

Dependency direction is downward only; the facade depends on every engine crate,
and no engine crate depends on the desktop app. `minifb` is confined to
`apps/tigerweb-desktop`.

## Quick start

Requires Rust 1.82 or newer (verified on rustc 1.99.1, Windows 11, x86-64 MSVC).

```bash
# All unit, integration and loopback tests
cargo test --workspace

# Native development browser (loads examples/sample.html by default)
cargo run -p tigerweb-desktop -- examples/sample.html

# Render a page to a PNG with the real pipeline
cargo run -p tigerweb --release --example render_page -- \
  examples/sample.html docs/sample.png 1180

# Live HTTPS fetch and TLS verification
cargo run -p tigerweb --example fetch_live -- https://example.com/

# Benchmarks
cargo bench -p tigerweb --bench engine
```

The explicit `-p tigerweb` is needed for examples and benchmarks because the
workspace also contains the desktop binary.

You can type a URL or an existing file path into the desktop address bar. Local
paths are converted to `file:` URLs; relative paths are tried against the
current directory, the executable directory, and the workspace root, so the
bundled example opens even when the binary is started from `target/release`.
Bare `localhost:PORT` is treated as HTTP; other bare hostnames are treated as
HTTPS. Click links in the page to navigate;
the pointer changes and the target line is highlighted while hovering. `Ctrl+L`
focuses the address bar, `Enter` navigates, `Escape` cancels editing or an
in-flight load, and the arrow/page/home/end keys scroll when the address bar is
not focused. The scrollbar can be clicked or dragged.

## Measured performance

Criterion 0.5, 100 samples, 3 s warm-up, 5 s measurement, on an AMD Ryzen 5
7500F (6 cores), 15.5 GiB RAM, Windows 11 Home, rustc 1.99.1. Times are the
Criterion confidence interval with the median in bold in
[`docs/performance.md`](docs/performance.md).

| Benchmark | Time |
|-----------|------|
| HTML parse, bundled sample (~3.1 KiB) | 89.6 - **91.9** - 94.2 µs |
| DOM construction, 100 repeated rows (~500 nodes) | 328 - **334** - 341 µs |
| CSS parse, representative stylesheet | 11.35 - **11.74** - 12.16 µs |
| UA stylesheet access | 1.09 - **1.11** - 1.12 ns |
| Layout of sample at 1180x800 | 17.85 - **18.19** - 18.56 µs |
| Parse + style + layout pipeline | 119.1 - **122.6** - 126.3 µs |
| Link hit-test + URL resolution on sample | 506.6 - **520.3** - 532.6 ns |
| File navigation of sample (read + parse + style + layout) | 155.6 - **158.4** - 161.3 µs |

These numbers are specific to this host and this small corpus. They are not
claims about general web performance; large documents, pathological CSS and
network latency are not represented. Navigation above uses an in-memory file
system and excludes network/TLS time. Duplicate image resources are verified to
share one decoded allocation; allocator-level memory high-water marks and idle
CPU were not profiled.

## Compatibility evidence

TigerWeb has **no WPT or Edge-level compatibility claim**. The internal baseline
(`cargo test -p tigerweb --test compatibility`) runs 13 standards-derived checks
for the implemented subset: selector specificity, `!important` versus inline
style, inheritance, whitespace collapsing, malformed recovery, box geometry,
auto widths, `display: none`, text wrapping, scroll range, RFC 3986 URL
resolution and strict URL policy.

Passing those checks is regression evidence, not external conformance. See
[`docs/compatibility.md`](docs/compatibility.md) for the matrix and the plan for
a real WPT harness once scripting exists.

## Security posture

All document and network bytes are treated as untrusted. The engine applies
hard limits at every stage: 4 MiB documents, 8 MiB responses, 100k DOM nodes,
depth 256, 2 MiB CSS, 10k rules, 200k layout boxes, 64 KiB headers, 10 redirects,
128 subresources/32 MiB total subresource bytes, 4M image pixels/64 MiB decoded
image bytes, and explicit connect/read timeouts. The strict policy blocks local
files, loopback and private-network destinations; the development policy used
by the desktop sample relaxes only those destination checks.

TLS verification is always on. Rust's memory safety removes whole classes of
bugs but does not make the browser secure: there is no renderer sandbox, no
cross-origin isolation, no CSP enforcement and no JavaScript yet. Do not treat
this milestone as safe for hostile public browsing. Read
[`docs/security.md`](docs/security.md) for the full threat model and roadmap.

## TigerOS integration

The engine never calls host APIs directly. Time, filesystem, graphics, input and
task execution are behind traits in `tigerweb-platform`; TCP/TLS is behind
`tigerweb-net::Transport`. Host adapters live outside the engine crates. A
TigerOS port must provide those interfaces, a framebuffer, input events, a
working allocator and a TLS stack with a trusted root store.

[`docs/tigeros.md`](docs/tigeros.md) lists the exact capability checklist and
porting order. TigerOS itself was not modified during this milestone.

## Next priorities

1. Harden the content pipeline: fuzzing, dependency audit in CI, renderer
   process/sandbox design, CSP and origin isolation.
2. Expand the resource platform: asynchronous cancellable loading, caching,
   CSS `@import`/`url()`, more image formats, forms, charset decoding, more
   HTML5 tree construction and CSS box features.
3. Add the JavaScript engine only inside an isolated, interruptible runtime.
4. Port the platform traits and a native TigerOS window/framebuffer shell.
5. Add memory/idle-CPU budgets and large-page benchmarks before making
   performance claims.

The full phased plan, including scripting isolation, external conformance,
tabs/downloads/bookmarks and native TigerOS integration, is in
[`docs/roadmap.md`](docs/roadmap.md).

## Documentation

- [Architecture](docs/architecture.md)
- [Roadmap and long-term architecture](docs/roadmap.md)
- [Compatibility evidence](docs/compatibility.md)
- [Security](docs/security.md)
- [TigerOS integration requirements](docs/tigeros.md)
- [Performance measurements](docs/performance.md)

## License

MIT OR Apache-2.0.
