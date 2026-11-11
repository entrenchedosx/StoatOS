# Tiger Browser

Tiger Browser is a native web browser for TigerOS. It is **TigerOS's own browser engine, not Firefox, Gecko,
Chromium or WebKit**: the HTML parser, CSS engine, layout engine, HTTP client and user interface are new code in
this repository. It runs as an isolated Ring 3 program (`/bin/tiger-browser.elf`), is installed in the OS image,
has a desktop icon and a dock entry like the other applications, and starts with a double click.

It is a real browser for simple, mostly static websites that are served over plain HTTP. It is **not** a modern
web browser: there is no JavaScript and no HTTPS, so most of today's internet will not work in it. The
[Firefox port assessment](FIREFOX_PORT.md) records why porting a full engine is blocked on this machine.

## What works (guest-verified by `cargo xtask browser`)

| Area | Status |
| --- | --- |
| Launch from the desktop icon by double click, window, close, relaunch | WORKING AND GUEST-VERIFIED |
| HTTP/1.1 over the guest TCP stack: DNS, connect, request, `Content-Length`, chunked bodies, close-delimited bodies, redirects (301/302/303/307/308, at most 8) | WORKING AND GUEST-VERIFIED (against a local server through virtio-net) |
| HTML: tokenizer and tree builder for headings, paragraphs, lists, tables, links, forms, `<pre>`, entities, implied end tags | WORKING AND GUEST-VERIFIED |
| CSS: external and inline stylesheets, selectors (type, class, id, attribute, `>`, `+`, descendant, `:first-child`), cascade by specificity and order, inheritance, `em`/`rem`/`%`/`vw`, shorthands, `@media (min/max-width)` | WORKING AND GUEST-VERIFIED |
| Layout: block flow, margin collapsing between siblings, inline wrapping, alignment, `display: flex` (row/column, grow, gap, justify, align), `display: grid` (fixed, `fr`, `repeat`, `auto-fit` columns), tables, lists, inline-block | WORKING AND GUEST-VERIFIED for the fixtures in the scenario; not a complete CSS implementation |
| Forms: text, password, checkbox, radio, select, textarea, buttons; GET and POST submission | GET WORKING AND GUEST-VERIFIED; POST IMPLEMENTED BUT UNTESTED in the guest |
| Cookies: stored per host, sent back, deleted by `Max-Age=0`, saved to the profile | WORKING AND GUEST-VERIFIED |
| Tabs: new, switch, close; each keeps its own page, history and scroll | WORKING AND GUEST-VERIFIED |
| Back, forward, reload, stop (Esc), address bar with select-all, bookmarks (Ctrl+D) | WORKING AND GUEST-VERIFIED (back, new tab, bookmark); forward and reload IMPLEMENTED BUT UNTESTED |
| Scrolling: wheel, Page Up/Down, Space, arrows, Home/End, scrollbar | Page Down WORKING AND GUEST-VERIFIED; the rest IMPLEMENTED BUT UNTESTED |
| Profile persistence (bookmarks, visited pages, cookies in `/home/.tiger-browser`) | WORKING AND GUEST-VERIFIED across a full power cycle |
| `file://` and built-in `about:home` / `about:blank` pages | `about:home` verified; `file://` IMPLEMENTED BUT UNTESTED |

## What does not work

* **JavaScript: NOT IMPLEMENTED.** Scripts are ignored. Pages that need JavaScript to show content will be empty
  or broken. DOM events, `<noscript>` fallbacks, timers and `fetch` do not exist.
* **HTTPS and TLS: NOT IMPLEMENTED.** An `https://` address shows an explicit "not supported" page and sends
  nothing. TigerOS has no TLS library, no certificate store and no entropy source yet.
* **Images: NOT IMPLEMENTED.** `<img>` draws a labelled placeholder box. There is no PNG/JPEG/GIF/SVG decoder.
* **Fonts:** only the bundled Inter (several sizes, regular and semibold) and JetBrains Mono faces, at the sizes
  the build generates, with a fixed character set. There is no italic, no web fonts and no font fallback.
* No `position: absolute/fixed`, floats, `flex-wrap`, transforms, transitions, animations, gradients, background
  images, `:hover`/`:focus` styling, pseudo-elements, `overflow` clipping, `<iframe>`, media, canvas or SVG.
* No downloads, no printing, no history page UI, no settings page, no HTTP cache, no proxies, no HTTP/2 or HTTP/3,
  no authentication prompts, no content-encoding (requests send `Accept-Encoding: identity`).
* Name resolution and the initial request write block for as long as the kernel's own timeouts allow; the TCP
  handshake and the response are non-blocking, so the window keeps painting while a page arrives.
* Only the active tab loads; a background tab resumes when it is brought to the front.

## Security notes

The browser runs with **no capabilities** (`for_app(BROWSER) == 0`): it cannot launch processes, kill other
processes, change settings or power off the machine. It has its own address space and the usual W^X/NX/user
pointer validation of every Ring 3 program. It executes no web-supplied code (there is no JavaScript), so page
content cannot run anything; the parsers are bounded (at most 60,000 nodes, 150,000 display items, 8 MiB per
response, 256 nesting levels) and are unit-tested against malformed input. Cookies are scoped by host and a
server cannot set a cookie for an unrelated domain. HTTP is unencrypted, so anything sent over it, including
form fields, cookies and passwords, is readable on the network. Do not use it for anything sensitive.

## Using it

Double-click **Tiger Browser** on the desktop (or the launcher, or `open browser` is not provided; use the
icon). Type an address in the bar and press Enter; a bare host such as `10.0.2.2:8081/` gets `http://`.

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
| `kernel/src/apps/browser/url.rs` | URL parsing, resolution, form encoding |
| `crates/tiger-client-apps/src/browser_net.rs` | TCP connections over TigerOS system calls (Ring 3) |
| `kernel/src/browser_net.rs` | stub for the in-kernel compatibility desktop (no network) |
| `userspace/src/tiger_browser.rs` | the executable's entry point |
| `xtask/src/scenario06.rs` | the acceptance scenario |

The same module compiles for the kernel's compatibility desktop and for the isolated Ring 3 program, as the
other applications do; its parsers and layout run in host unit tests under `cargo xtask test`.

## Tests

* Host unit tests (`cargo test -p tiger-client-apps browser`, also part of `cargo xtask test`): URL resolution,
  HTTP parsing including chunked and truncated responses, cookies, the HTML builder on malformed input, CSS
  parsing, cascade and media queries, and layout of paragraphs, flex, grid, tables and lists.
* Guest acceptance, `cargo xtask browser --tcg`: boots TigerOS, double-clicks the desktop icon, drives the real
  keyboard and mouse, serves fixtures from the host through QEMU user networking, and checks the guest's own log,
  the requests the host server received and screenshots (kept under `build/validation/*browser*/screenshots`).
  It covers launch, an HTTP page, clicking a link and going back, an external stylesheet with flexbox and grid,
  form submission, scrolling, a redirect, cookies, tabs, the HTTPS refusal, a connection failure, closing and
  relaunching the browser, and bookmark persistence across a power cycle.

The numbers of the last run are in [VALIDATION.md](VALIDATION.md).

## Next steps, in order of value

1. A TLS library with certificate validation (needs `getrandom`, trusted time and a CA bundle).
2. Image decoding (PNG and JPEG) and image fetching.
3. A JavaScript engine (a small interpreter first) and a DOM binding, with the same-origin and sandbox rules.
4. `flex-wrap`, floats, positioning, `:hover`, a text-selection and find-in-page UI.
5. Loading background tabs, a connection pool and an HTTP cache.
