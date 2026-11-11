# TigerWeb roadmap and long-term architecture

## Status and non-claims

TigerWeb 0.2 is a working interactive foundation: its own HTML/CSS/layout/paint
pipeline, HTTP/TLS loading, clickable links, bounded parallel resource loading,
security limits and a native host shell. The long-term target
is a general-purpose browser comparable in role to Microsoft Edge on Windows.

TigerWeb is **not** Edge-compatible today and does not claim modern-site
compatibility. No percentage or "supported site" claim may be made without
executed conformance evidence. The current evidence is the workspace test suite
and the internal compatibility baseline in
[`compatibility.md`](compatibility.md), not Web Platform Tests.

## What exists now

| Foundation | Evidence |
|------------|----------|
| HTML tokenizer/tree builder subset | parser unit tests, malformed-input tests, pipeline tests |
| Arena DOM and safe mutation | DOM tests and parser link validation |
| CSS parse/cascade/inheritance | CSS unit tests, compatibility baseline |
| Block/text layout, margins, scrolling | layout tests and geometry compatibility checks |
| Display list and RGBA rasterizer | render tests, sample PNG, image paint tests, end-to-end tests |
| External CSS and PNG images | eight loopback resource-loading tests, including duplicate-URL caching and redirects, through `Engine::load` |
| HTTP/1.1, TLS, redirects, limits | parser tests, mock redirect tests, real loopback test, live HTTPS run |
| Security policy and resource bounds | security/limit tests and pipeline checks |
| Desktop shell | headless navigation/link/hover/scroll/history tests; native window startup smoke test |

## Long-term architecture

The target architecture separates the browser product from an isolated content
engine. The exact process primitive will depend on TigerOS capabilities, but the
boundaries must exist even if they start as threads/protection domains.

```text
┌──────────────────────────────── Browser / UI process ────────────────────────────────┐
│ tabs · address bar · history · bookmarks · downloads · settings · devtools frontend   │
│ session restore · permission prompts · update/security UI                             │
└───────────────┬───────────────────────────┬───────────────────────┬───────────────────┘
                │ capability-checked IPC    │                       │
      ┌─────────▼─────────┐       ┌─────────▼─────────┐   ┌─────────▼─────────┐
      │ Renderer process  │       │ Network service   │   │ Storage service   │
      │ per site/origin   │       │ HTTP/2/3, TLS,    │   │ cookies, cache,   │
      │ HTML/CSS/layout   │       │ DNS, proxy, cache │   │ origins, quotas   │
      │ JS/Wasm/media     │       └─────────┬─────────┘   └─────────┬─────────┘
      │ paint/compositor  │                 │                       │
      └─────────┬─────────┘                 │                       │
                │ frames / input            │                       │
      ┌─────────▼───────────────────────────▼───────────────────────▼─────────┐
      │ TigerOS platform: sockets/TLS, framebuffer/compositor, input, tasks,  │
      │ filesystem, clocks, allocator, sandbox capabilities                    │
      └────────────────────────────────────────────────────────────────────────┘
```

### Process and privilege model

- **Browser/UI process** owns navigation policy, tabs, downloads, profiles,
  bookmarks, permission prompts and the update mechanism. It never renders
  untrusted documents itself.
- **Renderer process(es)** parse and render untrusted content. Each site/origin
  gets an isolated renderer when possible. Renderers have no ambient filesystem,
  network or device access; all capabilities cross a narrow IPC boundary.
- **Network service** applies URL/origin policy, DNS, TLS, cookies, cache,
  redirects and resource limits. It is the only component allowed to open
  sockets.
- **Storage service** partitions cookies, cache and site data by origin, enforces
  quotas and supports clearing/expiry.
- **Compositor/GPU path** receives only display lists or shared frame buffers.
  The current software rasterizer remains the reference/fallback.

The 0.2 engine is a single process. Adding scripting without this isolation
would create an unacceptable security architecture; process isolation is a gate
for the scripting milestone.

### Engine internals

- **Resource loader**: asynchronous, cancellable, priority-aware, policy-checked
  loading of CSS, images and future scripts. It must not expose raw sockets to
  the document.
- **Document platform**: HTML parser with full insertion modes, DOM, events,
  forms, shadow trees, custom elements and accessibility hooks.
- **Style engine**: full selector matching, cascade layers, custom properties,
  animations/transitions, media queries, font loading and incremental restyle.
- **Layout**: inline/block formatting contexts, tables, flex, grid, floats,
  positioning, writing modes, fragmentation and incremental relayout.
- **Paint/compositor**: stacking contexts, filters, transforms, images, video,
  damage tracking and frame scheduling.
- **Script runtime**: a Rust JavaScript engine and Rust WebAssembly runtime in
  the renderer sandbox, with generated Web IDL bindings, an event loop and
  interrupt/watchdog controls.
- **Web APIs**: Fetch/XHR, storage, workers, WebSocket/WebRTC, media, canvas,
  IndexedDB and the rest of the platform, each behind explicit security review.
- **Developer tools**: an out-of-process protocol server with a frontend; the
  debugger must not weaken the renderer sandbox.

### Proposed crate growth

The 0.2 crates keep their responsibilities. Future crates should be added only
when a phase begins, not as empty scaffolding:

| Proposed crate | Phase | Purpose |
|----------------|-------|---------|
| `tigerweb-resource` | 0.2 | policy-checked async resource loading, priorities, cancellation |
| `tigerweb-charset` | 0.2 | encoding detection/decoding and text conversion |
| `tigerweb-text` | 0.3 | font loading, shaping, line breaking, bidi |
| `tigerweb-script` | 0.4 | JavaScript engine integration boundary |
| `tigerweb-bindings` | 0.4 | generated DOM/Web IDL bindings and event loop glue |
| `tigerweb-wasm` | 0.4/0.5 | WebAssembly runtime integration |
| `tigerweb-storage` | 0.5 | origin-partitioned storage, cookies, quotas |
| `tigerweb-net` (extend) | 0.5 | HTTP/2/3, cache, proxy, connection pooling |
| `tigerweb-media` | 0.6 | image/audio/video decode and playback boundary |
| `tigerweb-a11y` | 0.6 | accessibility tree and platform bridge |
| `tigerweb-devtools` | 0.7 | debugging/inspection protocol |
| `tigerweb-browser` | 0.7 | tabs, sessions, downloads, bookmarks, policy UI |
| `tigerweb-tigeros` | 0.9 | TigerOS-specific platform adapters |

No proposed crate may wrap Chromium, WebKit, CEF, Electron or a system webview.
TLS/JS/Wasm/media libraries are permitted only when they are Rust-usable and fit
the security model; each choice needs an explicit review.

## Phased plan and exit criteria

Dates are intentionally omitted. A phase is complete only when its tests and
documentation are complete.

### 0.1 Foundation — complete

Delivered: parsers, DOM, style, layout, display list, rasterizer, HTTP/TLS,
security policy, desktop shell, tests, benchmarks, docs.

Exit evidence: all workspace tests pass; release build, formatting and Clippy
pass; sample page renders; live HTTPS and loopback HTTP verified.

### 0.2 Interactive browsing — complete for the documented subset

Delivered: document-ordered external stylesheets with base-URL resolution and
graceful failure; `<img src>` PNG decode, replaced-box layout and paint; bounded
parallel subresource fetching with per-document URL deduplication and redirect
handling; geometry-based link hit-testing, relative resolution, same-page
fragments, hover feedback and cursor changes; caret-aware address editing;
Back/Forward with scroll restoration; generation-based stale-load rejection;
draggable scrollbar; loopback HTTP and headless desktop integration tests.

Remaining for a later resource milestone: a cross-page cache,
forced cancellation of in-progress blocking reads, priority scheduling,
charset decoding, per-origin resource policy, CSS `url()`/`@import`, additional
image formats and basic downloads handoff.

Exit gates met: resource-loading integration tests (loopback HTTP and local
files), link/navigation/history/cancellation tests, bounded async work,
image/CSS failures produce diagnostics rather than crashes, formatting/Clippy/
release builds pass.

### 0.3 CSS and layout breadth

Deliverables: borders/backgrounds, inline formatting contexts, floats,
positioning and stacking contexts, tables, flexbox, grid, font loading/shaping,
media queries, transforms, reftest-style geometry fixtures.

Exit gates: standards-derived geometry/interaction fixtures for each feature;
visual reftest comparison; no rendering regressions in the sample corpus.

### 0.4 Scripting inside the sandbox

Deliverables: a Rust JavaScript engine behind the renderer boundary, DOM/event
bindings, timers, microtasks, console, script security policy and watchdog
interruption; WebAssembly design begins here.

Exit gates: renderer isolation threat model reviewed; scripts cannot access
host files, raw sockets or unpartitioned storage; runaway scripts are
terminated; script tests run in isolation and under fuzzing.

### 0.5 Web APIs, networking and storage

Deliverables: Fetch/XHR, cookies with `Secure`/`HttpOnly`/`SameSite`, origin
storage, quotas, cache, CSP enforcement, HSTS/HTTPS-only mode, HTTP/2 and HTTP/3
evaluation, connection reuse and compression.

Exit gates: two-origin isolation tests, cookie/CSP security tests, HTTP/2/3
interoperability tests, cache correctness tests, no policy bypass in redirects
or subresources.

### 0.6 Media, fonts and accessibility

Deliverables: additional image formats and colour management, audio/video
playback, captions, font loading/shaping, accessibility tree and platform
bridge, IME and keyboard navigation.

Exit gates: media formatting/decoding tests, accessibility tree tests and manual
assistive-technology checks, font fallback/geometry fixtures.

### 0.7 Browser product

Deliverables: multiple tabs, session restore, bookmarks, history UI, downloads,
settings, permission prompts, crash recovery, developer-tools frontend.

Exit gates: end-to-end UI tests for tab lifecycle/downloads/bookmarks; data
loss and recovery tests; no cross-tab data leakage.

### 0.8 Hardening and conformance

Deliverables: WPT harness for supported areas, reftests, fuzzing in CI, site
isolation, permissions, `cargo audit`/`cargo deny`, external security review.

Exit gates: published, reproducible conformance results with pass/skip/fail
counts; fuzzers run continuously; no known critical vulnerabilities; performance
budgets met on target hardware.

### 0.9 TigerOS integration

Deliverables: implementations of the platform traits, native window/compositor,
TigerOS VFS, TCP/TLS and trust-store integration, packaging and updates.

Exit gates: the full test suite runs on TigerOS; startup, navigation, rendering,
input and TLS work with no host compatibility layer; resource and security
budgets are measured on target.

### 1.0 Release claim

A 1.0 claim requires evidence across the compatibility, security, performance,
accessibility and TigerOS gates. "Edge-class" may only be used with a published
methodology and results, never as a marketing assertion.

## Compatibility measurement policy

1. Every standard behavior added must have an executable test or a reftest.
2. Internal baseline results live in [`compatibility.md`](compatibility.md) and
   must not be presented as WPT results.
3. WPT integration starts when the harness can execute the relevant tests
   (scripting for most DOM/CSS tests). The WPT revision, environment, pass/skip/
   fail counts and exclusions must be pinned and published.
4. No aggregate percentage without the denominator and skipped-test policy.
5. Regressions block a phase exit; new features do not count as progress if they
   break existing compatibility cases.
6. Security and performance claims require separate measurements; compatibility
   passing does not imply either.

## Risks

- **Scope**: a full browser is multi-year work. Phases must remain independently
  useful and testable.
- **Security**: script and network features expand the attack surface. Isolation
  and fuzzing are prerequisites, not follow-up work.
- **Standards drift**: pin conformance corpora and record versions.
- **Performance**: incremental style/layout and compositing are required before
  large pages are usable; measure on TigerOS hardware.
- **TigerOS dependencies**: TLS roots, entropy, framebuffer, input and task
  primitives must be available and verified before native integration.
- **Attribution/honesty**: no "Edge-level", "secure", or "standards-compliant"
  claim without the corresponding evidence.
