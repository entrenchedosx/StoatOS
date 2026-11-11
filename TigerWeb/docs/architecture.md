# TigerWeb architecture

## Scope

This document describes TigerWeb 0.2, an interactive foundation for a browser
on TigerOS. It is a real engine, but a deliberately small one. The architecture is chosen so
that parsers, style, layout and painting can grow without replacing the host
integration boundary.

Non-goals for this milestone: JavaScript, full HTML5/CSS conformance, a
multi-process sandbox, networking beyond HTTP/1.1, and a production-grade UI.
Those are future work, not hidden implementations.

## Pipeline

```text
file bytes / HTTP(S) response
            │
            ▼
   tigerweb-html tokenizer ──► tree builder ──► arena DOM
                                                  │
          <style> text / fetched <link> CSS ──────┤
          fetched <img> PNG bytes ──► decode ─────┤
                                                  ▼
                                   selector matching + cascade + inheritance
                                                  │
                                                  ▼
                                          StyledDocument
                                                  │
                     viewport + BitmapFont ──► layout engine
                                                  │
                                                  ▼
                                            LayoutTree
                                                  │
                     scroll offset ──► display-list builder
                                                  │
                                                  ▼
                                         DisplayList
                                                  │
                                                  ▼
                                   RGBA8 software rasterizer
                                                  │
                                                  ▼
                                host framebuffer / PNG / minifb window
```

`tigerweb::Engine` owns the pipeline and is the only type an application needs
for loading and rendering. The desktop app is one host of that API.

## Crates and responsibilities

| Crate | Responsibility | Does not do |
|-------|----------------|-------------|
| `tigerweb-core` | CSS-pixel geometry, colours and alpha blending, resource limits, `TextMeasurer`, viewport | Parsing, platform calls |
| `tigerweb-url` | Absolute URL parsing/normalisation, percent encoding, IPv6 literals, relative resolution, `file:` conversion | Network or filesystem I/O |
| `tigerweb-security` | URL policy, loopback/private detection, origins, limits, URL redaction, typed errors | TLS, sandboxing, CSP |
| `tigerweb-dom` | Arena document, element/text/comment nodes, attributes, tree links, validation, traversal, lookup | HTML syntax |
| `tigerweb-html` | State-machine tokenizer, entities, raw text/RCDATA, HTML5-subset tree construction, recovery, diagnostics | CSS or layout |
| `tigerweb-css` | CSS tokenization/parsing, selectors, specificity, UA sheet, cascade, inheritance, computed styles | Fetching stylesheets |
| `tigerweb-layout` | Layout boxes, block flow, inline text wrapping, margin collapsing, replaced image boxes, document height, scroll state | Painting, fonts, image decoding |
| `tigerweb-render` | Display list, clipping, bitmap font, image scaling, rasterisation, RGBA conversion | HTML/CSS parsing, image decoding |
| `tigerweb-net` | HTTP/1.1 request construction, bounded response parsing, redirects, TCP/TLS transport trait | HTML interpretation |
| `tigerweb-platform` | Clock, filesystem, graphics, input, task-spawner and capability traits; host adapters | Browser policy |
| `tigerweb` (root) | Facade, `Engine`, `Page`, document/subresource loading, PNG decode, reflow, paint | Host UI |
| `tigerweb-desktop` | minifb window, chrome, input mapping, history, loading states | Engine internals |

The engine dependency graph is acyclic and points downward. `minifb` is a
dependency of the desktop application only; `cargo tree -p tigerweb` does not
include it.

## Engine facade

`Engine::new(EngineConfig)` holds a `Policy`, viewport and font. Important
operations:

- `render_html(html, url, viewport) -> Page` parses, collects inline `<style>`
  sheets, resolves styles, lays out, and records non-fatal diagnostics. With a
  document URL but no host loader, external stylesheets and images are reported
  as unfetched diagnostics rather than silently applied.
- `load(url, filesystem) -> Page` applies policy, reads a file or fetches over
  HTTP(S), then collects document-ordered stylesheets and images, deduplicates
  their URLs, fetches up to four at a time through the same policy and resource
  budgets, then styles, lays out and prepares the page for paint.
- `link_at(page, document_point)` performs geometry-based link hit-testing and
  resolves the nearest `<a href>` against the document base URL.
- `anchor_scroll_y(page, fragment)` maps `id`/`name` fragment targets to a
  document-space scroll offset.
- `load_async(url, filesystem)` is a host convenience that runs `load` on a
  thread and returns a channel receiver. The desktop host tags each result with
  a navigation generation so an older result cannot replace a newer page. A
  TigerOS host should use its task system instead.
- `reflow(page, viewport)` re-runs layout only; DOM and computed styles are
  reused when the window resizes.
- `paint(page, scroll)` builds a display list; `render_to_surface` rasterises it.

`Page` owns the DOM, computed styles, layout, title, base URL, fetched resources,
decoded images, diagnostics and viewport. It is cloneable so the desktop app can
reflow the current page while retaining history entries. Each failed
subresource is a diagnostic; it never turns the whole page load into an error.

## Key design decisions

### Arena DOM

Nodes live in one `Vec` and are referred to by `NodeId` indices. This gives
compact storage, cache-friendly traversal and cheap parent/child links without
`Rc<RefCell<...>>` cycles. All public mutation validates node identity and tree
relationships; a `NodeId` from another document is rejected rather than
silently indexing unrelated data. Validation helpers (`validate_links`) run in
tests after parser recovery.

The trade-off is that node IDs are document-local and invalidated by replacing
a document. That is acceptable for a browser page model and keeps the hot path
allocation-light.

### Explicit HTML subset

The tokenizer is a byte-oriented state machine with explicit states for tags,
attributes, comments, doctypes and raw text. It is total over arbitrary input:
malformed markup produces diagnostics or replacement characters, never a
panic. The tree builder implements implicit `html`/`head`/`body`, common
auto-closing (`p`, `li`, headings, table cells), void elements and basic
recovery.

It is not the full HTML5 algorithm. Missing insertion modes, the adoption
agency algorithm, foster parenting and templates are documented limitations.
The builder is structured so those algorithms can be added without changing the
tokenizer or DOM API.

Whitespace follows normal HTML collapsing: source indentation and newlines
collapse to a single space, and leading/trailing line whitespace is removed.
`<pre>`/`white-space` preservation is not implemented yet; this is visible in
the sample page and is intentionally documented.

### Typed computed styles

CSS is parsed into structured rules and declarations, then resolved into a
`ComputedStyle` containing typed `Color`, `Length`, `Display` and font values.
The renderer never compares CSS strings. Cascade ordering uses
`(important, origin, specificity, source order)`, with inline declarations and a
UA stylesheet represented as distinct origins. Inheritance is applied for
inherited properties while non-inherited properties reset to their initial
values.

Selectors are limited to type, class, ID, descendant and child combinators.
Unsupported selectors are ignored with diagnostics rather than misinterpreted.

### Layout as a separate tree

Layout produces `LayoutNode`s with border-box and content-box rectangles,
padding, font size, colour, background and children. Text is measured through
the `TextMeasurer` trait; production uses the bundled bitmap font, tests use a
deterministic fixed-advance font. Layout uses CSS pixels (`f32`) throughout.

Block flow handles auto/fixed widths, horizontal and vertical padding/margins,
sibling margin collapsing and fixed heights. Inline text is grouped per block,
wrapped by measured word widths and emitted as text boxes with line rectangles.
Decoded images produce block-level replaced boxes: intrinsic size by default,
explicit CSS width/height when present, and aspect-ratio preservation when only
width is specified. Inline image alignment is not implemented. Percentage
heights are treated as auto because normal-flow containing blocks have
indefinite height in this subset. Tables, floats, flex/grid, positioning,
borders and inline backgrounds are future work.

Layout IDs are post-order: children are pushed before their parent. Painting
therefore walks a root and recursively visits children in document order.
Hit-testing does not rely on vector order: text-line hits win over containing
blocks, and among box hits the smallest containing box wins. This gives links
their wrapped line geometry instead of a loose union rectangle.

### Display list and rasterizer

Painting is split from drawing. A `DisplayList` contains `FillRect`,
`DrawText`, `DrawImage`, `PushClip` and `PopClip` commands with an ordered
command vector and document metadata. The rasterizer maintains a clip stack,
scales decoded RGBA images with nearest-neighbour sampling, and composites
straight-alpha colours into an RGBA8 `Surface`. A host can implement a different
backend (for example a TigerOS framebuffer) without changing paint logic.

The bundled `BitmapFont` provides printable ASCII in a 5x7 grid. Font size is
quantised into integer scale factors, advances are `6 * scale`, and unknown or
non-ASCII characters render as `?`. This is a demonstration font, not a text
shaping or font-loading system.

### Limits and errors

Every untrusted-content boundary takes `ResourceLimits`. Limits are values, not
process-global state, so a strict browsing session and a development/test
configuration can coexist. Errors are typed enums at each layer
(`HtmlError`, `CssError`, `LayoutError`, `NetError`, `SecurityError`,
`PlatformError`) and are composed into `EngineError`, which implements
`Display`/`Error`.

### Host boundary and concurrency

`tigerweb-platform` defines `Clock`, `FileSystem`, `GraphicsDevice`,
`InputSource`, `TaskSpawner` and a capability checklist. `tigerweb-net`
defines `Transport`, whose host implementation uses `std::net` and rustls.
There is no direct OS access in the engine crates.

`Engine` is immutable after construction (apart from borrowed values passed to
methods) and can be shared as `Arc<Engine>`. The desktop app loads documents on
a background thread and polls the channel from its UI loop. A document's unique
subresources are fetched through a scoped worker pool capped at four threads,
with document-wide count/byte budgets enforced when results are reassembled in
discovery order. Painting is synchronous on the host's UI thread. Duplicate URLs
share fetches within one document; there is no cross-page cache, priority
scheduler or forced interruption of an in-progress blocking read. The desktop
host rejects stale document results by generation.

## Desktop shell

`apps/tigerweb-desktop` owns all UI policy:

- minifb window with a fixed toolbar and status bar;
- address bar with caret movement, select-all, selection-on-focus, cancel and
  URL/path resolution;
- clickable hyperlinks resolved against the page base URL, including same-page
  fragment scrolling;
- hover highlighting, open-hand cursor feedback and target URL in the status bar;
- Back/Forward history storing page, scroll position and address, with
  generation-based cancellation of an in-flight navigation;
- Go button, Enter navigation and hover/pressed button feedback;
- mouse wheel, keyboard and draggable-scrollbar scrolling;
- loading state with a background fetch and a progress strip;
- error page with the attempted URL and message;
- resize handling that reflows the page.

The chrome is painted through the same display list/rasterizer as page content,
then composited over the page surface. The engine knows nothing about minifb,
window dimensions or keyboard events.

## Performance design

- Arena DOM and typed styles avoid pointer chasing and string comparisons in
  layout.
- Layout and display-list construction reuse owned strings only where line
  breaks or text runs require them.
- Limits bound worst-case allocation and work.
- Painting does not repaint while idle; the desktop loop sleeps when there is
  nothing to do and only redraws on input, loading completion or resize.
- Page loading is off the UI thread so the window remains responsive.
- Unique subresources fetch concurrently (bounded at four), and duplicate URLs
  share one fetched body and one decoded image allocation per document.
- Hover updates compare the resolved link and rectangle before marking the UI
  dirty; idle frames do not repaint.
- Network requests use `Connection: close` in 0.2; connection reuse is future
  work, not claimed.

See [`performance.md`](performance.md) for measured numbers and caveats.

## Future architecture work

1. **Isolation**: move parsing/layout into a sandboxed renderer process or
   TigerOS protection domain with IPC and resource budgets.
2. **Origin model**: enforce origins for resources, storage and navigation;
   implement CSP parsing/enforcement and a cookie jar with security attributes.
3. **Resource loading**: caching, asynchronous priority scheduling,
   cancellation, per-origin partitioning and CSS `url()`/`@import` dependencies.
4. **HTML/CSS coverage**: full insertion modes, tables, flex/grid, borders,
   font loading and text shaping.
5. **Scripting**: a JavaScript engine in an interruptible, isolated runtime with
   explicit DOM bindings and no ambient host access.
6. **Platform**: implement the traits over TigerOS syscalls and framebuffer,
   with a root-store update path for TLS.

The phased plan, process-isolation model, proposed crates and compatibility
gates are in [`roadmap.md`](roadmap.md). Current test evidence is recorded in
[`compatibility.md`](compatibility.md).
