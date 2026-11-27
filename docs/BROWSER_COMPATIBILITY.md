# Tiger Browser compatibility matrix

Last updated: 27 November 2026 (Phase 52). This matrix records what was actually
observed in a TigerOS guest, not what the engine is expected to support. The
status vocabulary is defined in [README.md](README.md#status-vocabulary).
Everything here is Tiger Browser's own engine; it is **not Firefox, Gecko,
Chromium or WebKit**, and no host browser or screenshot forwarding is involved.

## Sites exercised inside the guest

| Site / URL | Transport | What ran | Result | Verdict |
| --- | --- | --- | --- | --- |
| `kerncode.art` | HTTP | Full page gate in run 26: load, external stylesheet, settle, screenshot, pointer hover | 2,174 nodes, 711 initial items, **421 settled items at height 10,088 px**. The gradient H1 paints: 1,638 pixels within 12 of two stops in an `800x35` heading box, 3,388 non-background pixels. A real pointer hover on a nav link starts a 150 ms transition and logs `transitions settled applied=5`. 6,250 / 535,992 page pixels (1.17%) changed against Phase 51 | **PARTIAL**: the styled page and its hero render; JavaScript, web fonts, SVG icons and the `clamp()` heading size are missing |
| `kerncode.art` | HTTPS | Certificate validation, no bypass | Refused with `the site's certificate is not valid for this address` (the GitHub Pages certificate does not cover the name); no request is sent | **REFUSED CORRECTLY**: a security result, not a render |
| `en.wikipedia.org/wiki/Web_browser` | HTTPS | Last recorded in the Phase 46 perf run (`TIGER_BROWSER_PERF=1`); **not re-run in Phase 52** | Median 4.98 s from navigation typing to first render against the supplied 7.44 s baseline. The article renders without JavaScript | **LAST RECORDED, NOT RE-RUN** |
| `github.com` | HTTPS | Last recorded in the Phase 46 perf run; **not re-run in Phase 52** | Median 5.06 s to first render against the supplied 20.72 s baseline. Static chrome renders; scripted interactions do not exist | **LAST RECORDED, NOT RE-RUN** |
| `youtube.com` | HTTPS | Probed on 24 November 2026 | DNS resolved to `142.251.150.4`, but no HTTP response arrived; the browser showed its own "The server took too long to answer" error after 30 s. It never reached HTML parsing, JavaScript or media | **NOT SUPPORTED**: no JavaScript and no media pipeline |
| `chatgpt.com` | HTTPS | Not run | No JavaScript engine, so authentication, conversations and streaming cannot function | **NOT TESTED, NOT SUPPORTED** |
| `itch.io` HTML5 games | HTTPS | Not run | No JavaScript, canvas or WebGL | **NOT TESTED, NOT SUPPORTED** |
| BrowserBench / WebGL samples | HTTPS | Not run | No JavaScript or WebGL | **NOT TESTED, NOT SUPPORTED** |

The gate also loads local fixtures through QEMU user networking; those are not
internet sites and are listed below as standards evidence.

## Web-platform features exercised in Phase 52

| Feature | Status | Evidence |
| --- | --- | --- |
| `transition` shorthand and longhands, `all` | WORKING (for the interpolable set) | Host tests cover the shorthand, longhands and slot preservation; `/motion.html` logs a width of **103.5 px at 652 ms** of a 1200 ms transition |
| Transition interpolation | WORKING for width, height, opacity, colour, background colour, transform, shadow, border and spacing values | Midpoint frame painted `#83608b` between `#e53935` and `#1e88e5`; focus background midpoint `#0d75a9`; endpoint `#00aaff` |
| `:hover` | WORKING | Real pointer move on the fixture and on kerncode's nav; ancestors also match |
| `:focus`, `:focus-visible` | PARTIAL | A click on a `tabindex` element reaches width 120 px and height 40 px; `:focus-visible` is currently the same as `:focus` (no input-modality heuristic). `:active` is missing |
| Transition frame stop | WORKING | `browser: transitions settled applied=3`; the next 600 ms contains no transition or render line |
| Reveal cascade (`opacity:0` losing to another animation) | WORKING | Host test; kerncode's `.fade-in` no longer hides the H1 while `.gradient-text`'s `gradient-shift` runs |
| Comma-separated animations | WORKING | Host test: two animation groups coexist instead of merging |
| `background-clip:text` / `-webkit-background-clip:text` | WORKING for the engine's linear/radial gradients | Per-glyph coverage; kerncode H1 pixel counts `[2, 797, 839]` within 12 of three stops, 3,388 non-background pixels in the box |
| `-webkit-text-fill-color: transparent` | WORKING | Needed for the clip; the gradient is painted through the glyph, not as a filled rectangle |
| Keyframe animations and `:nth-child` | WORKING (subset) | `/anim.html`, 6 checks; see Phase 51 records |
| Layout: flex wrap, grid, positioned boxes, transforms | WORKING (subset) | `/advanced.html`; no floats, `position:sticky` or 3D transforms |
| Length math: `clamp()`, `min()`, `max()` | NOT IMPLEMENTED | kerncode's `font-size: clamp(2.5rem,6vw,4rem)` is dropped; the H1 uses the 32 px heading default |
| JavaScript / DOM / events | NOT IMPLEMENTED | Scripts are ignored |
| Web fonts, SVG, JPEG/GIF/WebP | NOT IMPLEMENTED | Inter and JetBrains Mono only; PNG only |
| HTML5 media, MSE, Web Audio | NOT IMPLEMENTED | — |
| Canvas 2D, WebGL, WebGL2, WebGPU | NOT IMPLEMENTED | — |
| Cookies, HTTP cache, HTTP/1.1, gzip/deflate, verified TLS | WORKING | Earlier phases; TLS 1.2/1.3 with certificate and hostname checks |
| HTTP/2, Brotli, service workers, IndexedDB, localStorage | NOT IMPLEMENTED | — |

## Fixtures run by `cargo xtask browser --tcg --mem 1024` (run 26)

| Fixture | Result |
| --- | --- |
| `/motion.html` | PASS, 8 new checks: base styles, measured midpoint width and colour, painted midpoint, settled colour and frame stop, idle no-frame window, reversal, clicked `:focus` + `:focus-visible` |
| `/anim.html` | PASS, 6 checks (Phase 51): animated width with and without delay, opacity, translation, colour, `:nth-child` stagger, settle line |
| `/advanced.html` | PASS: flex wrapping, positioned boxes, rotation, translate/scale, gradients, radius, shadow, opacity, z-index |
| `/vars.html` | PASS: `:root` inheritance, nested inheritance, fallback, cycle/`initial`, var-driven gradient/radius/shadow/z-index |

The whole run is **105 checks, 0 failed, exit 0**, over two boots. Raw evidence:
`build/browser52.log` and
`build/validation/debug-tcg-1024m-browser-disk128m-run26/`.

## Reproduce

```
cargo test -p tiger-client-apps --lib --offline
cargo test -p tiger-gfx --lib --offline
cargo xtask browser --tcg --mem 1024
cargo xtask bootlimit --tcg
```

## What this matrix does not claim

* YouTube, ChatGPT, github.com's interactive features, itch.io games and
  BrowserBench/WebGL samples do **not** work. The engine has no JavaScript,
  media, canvas or WebGL; no result for them is implied by the kerncode rows.
* The kerncode page is not pixel-comparable with Firefox. Missing web fonts,
  SVG, JavaScript and `clamp()` change its typography and remove scripted
  reveals.
* `kerncode.art` over HTTPS is refused because of its certificate name. That is
  correct validation behaviour, and no bypass exists.
* Only QEMU/TCG was used. No physical hardware and no GPU acceleration were
  tested. CPU/RSS sampling and a same-hardware Firefox comparison were not
  performed.
