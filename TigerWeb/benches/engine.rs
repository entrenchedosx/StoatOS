//! Reproducible engine benchmarks.
//!
//! Run with `cargo bench`, record results in `docs/performance.md`.

use criterion::{black_box, criterion_group, criterion_main, BatchSize, Criterion};

use tigerweb::core::{ResourceLimits, Viewport};
use tigerweb::css::{parse_stylesheet, resolve_styles, user_agent_stylesheet};
use tigerweb::html::parse_html;
use tigerweb::layout::layout_document;
use tigerweb::render::BitmapFont;

const SAMPLE: &str = include_str!("../examples/sample.html");

const BENCH_CSS: &str = r#"
body { margin: 0; font-size: 16px; color: #1c2430; }
h1, h2, h3 { display: block; margin: 16px 0; }
p { margin: 10px 0; }
.card { background-color: #ffffff; padding: 18px 20px; margin: 16px 0; }
.note { background-color: #fff3cd; padding: 12px 16px; }
#footer { background-color: #d9e2ec; padding: 20px 40px; }
a { color: #0b69a3; text-decoration: underline; }
"#;

fn bench_html_parse(c: &mut Criterion) {
    let limits = ResourceLimits::default();
    c.bench_function("html_parse_sample", |b| b.iter(|| parse_html(black_box(SAMPLE), &limits).unwrap()));
}

fn bench_dom_construction(c: &mut Criterion) {
    let limits = ResourceLimits::default();
    let html = "<div class=\"row\"><p>Hello <strong>world</strong></p><span>x</span></div>".repeat(100);
    c.bench_function("dom_construct_500_nodes", |b| b.iter(|| parse_html(black_box(&html), &limits).unwrap()));
}

fn bench_css_parse(c: &mut Criterion) {
    let limits = ResourceLimits::default();
    c.bench_function("css_parse_stylesheet", |b| b.iter(|| parse_stylesheet(black_box(BENCH_CSS), &limits).unwrap()));
    c.bench_function("css_ua_stylesheet_lookup", |b| b.iter(|| black_box(user_agent_stylesheet()).rules.len()));
}

fn bench_layout(c: &mut Criterion) {
    let limits = ResourceLimits::default();
    let parsed = parse_html(SAMPLE, &limits).unwrap();
    let sheet = parse_stylesheet(BENCH_CSS, &limits).unwrap();
    let styles = resolve_styles(&parsed.dom, &[&sheet], &limits).unwrap();
    let viewport = Viewport::new(1180.0, 800.0);

    c.bench_function("layout_sample_1180x800", |b| {
        b.iter(|| layout_document(black_box(&parsed.dom), black_box(&styles), viewport, &BitmapFont, &limits).unwrap())
    });

    // End-to-end parse + style + layout, measuring the whole pipeline.
    c.bench_function("pipeline_parse_style_layout", |b| {
        b.iter_batched(
            || (),
            |_| {
                let parsed = parse_html(SAMPLE, &limits).unwrap();
                let styles = resolve_styles(&parsed.dom, &[&sheet], &limits).unwrap();
                layout_document(&parsed.dom, &styles, viewport, &BitmapFont, &limits).unwrap()
            },
            BatchSize::SmallInput,
        )
    });
}

criterion_group!(benches, bench_html_parse, bench_dom_construction, bench_css_parse, bench_layout);
criterion_main!(benches);
