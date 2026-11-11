# TigerWeb performance measurements

## Method

Measured with Criterion 0.5 (`cargo bench -p tigerweb --bench engine`) using the
default 100 samples, 3 second warm-up and 5 second measurement per benchmark.
The `criterion` dependency is benchmark-only and is not part of the browser.

Environment:

- CPU: AMD Ryzen 5 7500F, 6 cores
- RAM: 15.5 GiB
- OS: Microsoft Windows 11 Home
- Toolchain: rustc 1.99.1, `x86_64-pc-windows-msvc`
- Date: 2026-11-11

Corpus:

- `html_parse_sample`: [`examples/sample.html`](../examples/sample.html),
  approximately 3.1 KiB of HTML and CSS.
- `dom_construct_500_nodes`: 100 repetitions of a four-element row (about 500
  DOM nodes), exercising tokenizer + tree builder + DOM allocation.
- `css_parse_stylesheet`: a representative stylesheet with type, class, ID,
  descendant and comma selectors, shorthands and colours.
- `layout_sample_1180x800`: layout of the parsed and styled sample at an
  1180x800 viewport with the bundled bitmap font.
- `pipeline_parse_style_layout`: parse + style + layout from scratch for the
  sample.
- `link_hit_test_sample`: layout hit-test and relative URL resolution for the
  sample's `example.com` link.
- `navigation_load_sample_file`: `Engine::load` from an in-memory `file:` source,
  measuring file read + HTML parse + style + layout. Network/TLS is excluded.

## Results

Times are Criterion's lower bound, median and upper bound of the confidence
interval. Medians are bold.

| Benchmark | Lower | Median | Upper |
|-----------|-------|--------|-------|
| `html_parse_sample` | 89.61 µs | **91.95 µs** | 94.23 µs |
| `dom_construct_500_nodes` | 328.41 µs | **334.42 µs** | 340.76 µs |
| `css_parse_stylesheet` | 11.35 µs | **11.74 µs** | 12.16 µs |
| `css_ua_stylesheet_lookup` | 1.088 ns | **1.106 ns** | 1.124 ns |
| `layout_sample_1180x800` | 17.85 µs | **18.19 µs** | 18.56 µs |
| `pipeline_parse_style_layout` | 119.10 µs | **122.59 µs** | 126.26 µs |
| `link_hit_test_sample` | 506.57 ns | **520.31 ns** | 532.56 ns |
| `navigation_load_sample_file` | 155.55 µs | **158.44 µs** | 161.28 µs |

Raw Criterion output is reproducible with the command above. Individual runs
vary with host load and CPU frequency; a previous run of the same code measured
`html_parse_sample` at 66 µs and `pipeline_parse_style_layout` at 97.5 µs, so
treat these as order-of-magnitude figures for this machine, not stable
constants.

## Interpretation

- For the small sample page, the complete parse -> style -> layout path is
  around 0.12 ms on this host. Network latency and painting are not included.
- Parsing dominates the pipeline; CSS parsing and layout of this document are
  tens of microseconds.
- DOM construction is linear in nodes for this corpus (~0.67 µs per node in the
  500-node case), but the benchmark is too small to establish asymptotic claims.
- The UA stylesheet access benchmark (1.1 ns) only measures returning a reference
  to a cached stylesheet, not selector matching.
- Link hit-testing plus relative URL resolution is about 0.52 µs on the sample.
  This is the per-frame hover cost for one pointer position, not a full-page
  hit-test benchmark.
- File navigation through the complete engine path is about 158 µs for this
  3.1 KiB sample on this host. It is a local, in-memory-file measurement and
  excludes DNS, TCP, TLS and HTTP latency.

These results demonstrate that the foundation has no accidental super-linear
behavior on this small page. They are **not** claims about large real-world
documents, complex selector sets, font shaping, image-heavy pages, JavaScript,
network throughput, memory usage or idle CPU.

## Memory and redraw checks

- A loopback test with two `<img>` elements pointing at the same URL verifies
  that one body/decode is performed and both DOM nodes share the same
  `Arc<ImageData>` allocation.
- A headless desktop test verifies that an unchanged hover position does not set
  the redraw flag, and that clearing an already-empty hover state is a no-op.
- These are behavioral checks, not allocator or RSS measurements.

## What is not measured

- Allocator-level memory use per page or per crate.
- Idle CPU / power while the desktop window is open.
- Painting and rasterization throughput (the PNG example is not a benchmark).
- Large or adversarial documents, CSS selector-heavy pages, and deep trees.
- Network latency/throughput or TLS handshake cost.
- TigerOS performance; all numbers are from the Windows host.

Before making production performance claims, add benchmarks for full-page paint,
large DOM/CSS corpora, memory high-water marks, input-to-paint latency, network
navigation, idle resource use and the TigerOS target.

## Reproducing

```bash
cargo bench -p tigerweb --bench engine
cargo run -p tigerweb --release --example render_page -- \
  examples/sample.html docs/sample.png 1180
```

The renderer reports the output dimensions and byte size; the generated image is
the screenshot linked from the README. It uses the same layout, display list and
rasterizer as the desktop window.
