//! Reproducible engine benchmarks.
//!
//! Run with `cargo bench`, record results in `docs/performance.md`.

use std::path::Path;

use criterion::{black_box, criterion_group, criterion_main, BatchSize, Criterion};

use tigerweb::core::{ResourceLimits, Viewport};
use tigerweb::css::{parse_stylesheet, resolve_styles, user_agent_stylesheet};
use tigerweb::html::parse_html;
use tigerweb::layout::{layout_document, LayoutKind};
use tigerweb::platform::{FileSystem, PlatformError};
use tigerweb::render::BitmapFont;
use tigerweb::url::Url;
use tigerweb::{Engine, EngineConfig};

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

struct BenchFileSystem(&'static str);

impl FileSystem for BenchFileSystem {
    fn read(&self, _path: &Path, max_bytes: usize) -> Result<Vec<u8>, PlatformError> {
        if self.0.len() > max_bytes {
            return Err(PlatformError::TooLarge { limit: max_bytes, observed: self.0.len() });
        }
        Ok(self.0.as_bytes().to_vec())
    }
}

fn bench_link_hit_test(c: &mut Criterion) {
    let engine = Engine::new(EngineConfig::development(Viewport::new(1180.0, 718.0)));
    let url = Url::parse("https://example.com/sample.html").unwrap();
    let page = engine.render_html(SAMPLE, Some(&url), Viewport::new(1180.0, 718.0)).unwrap();
    let line = page
        .layout
        .iter()
        .find_map(|(_, node)| match &node.kind {
            LayoutKind::Text { lines } => lines.iter().find(|line| line.text.contains("example.com")).map(|line| line.rect),
            _ => None,
        })
        .expect("sample link line");
    let point = tigerweb::core::Point::new(line.x + 1.0, line.y + line.height / 2.0);
    c.bench_function("link_hit_test_sample", |b| b.iter(|| engine.link_at(black_box(&page), black_box(point)).expect("link hit")));
}

fn bench_navigation(c: &mut Criterion) {
    let engine = Engine::new(EngineConfig::development(Viewport::new(1180.0, 718.0)));
    let filesystem = BenchFileSystem(SAMPLE);
    let url = Url::parse("file:///sample.html").unwrap();
    c.bench_function("navigation_load_sample_file", |b| {
        b.iter(|| engine.load(black_box(&url), black_box(&filesystem)).expect("navigation"))
    });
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

criterion_group!(benches, bench_html_parse, bench_dom_construction, bench_css_parse, bench_link_hit_test, bench_navigation, bench_layout);
criterion_main!(benches);
