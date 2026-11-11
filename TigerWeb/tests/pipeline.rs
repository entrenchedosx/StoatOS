//! End-to-end tests over the real parse -> style -> layout -> paint pipeline.

use std::path::PathBuf;

use tigerweb::core::{Color, Viewport};
use tigerweb::layout::ScrollState;
use tigerweb::platform::HostFileSystem;
use tigerweb::render::Surface;
use tigerweb::url::Url;
use tigerweb::{Engine, EngineConfig, EngineError, Page};

fn sample_url() -> Url {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/sample.html");
    Url::from_file_path_string(&path.to_string_lossy()).expect("sample file URL")
}

fn development_engine(width: f32, height: f32) -> Engine {
    Engine::new(EngineConfig::development(Viewport::new(width, height)))
}

fn sample_page(engine: &Engine) -> Page {
    engine.load(&sample_url(), &HostFileSystem::new()).expect("sample page loads")
}

#[test]
fn sample_page_renders_through_the_real_pipeline() {
    let engine = development_engine(1100.0, 480.0);
    let page = sample_page(&engine);

    assert_eq!(page.title.as_deref(), Some("TigerWeb Sample Page"));
    assert!(page.dom.node_count() > 40);
    assert!(page.layout.len() > 20);
    assert!(page.layout.document_height() > 480.0);

    let hero = page
        .dom
        .elements_by_tag("div")
        .find(|id| page.dom.attr(*id, "class").map(|value| value.split_whitespace().any(|class| class == "hero")).unwrap_or(false))
        .expect("hero element");
    let hero_style = page.styles.style(hero).expect("hero style");
    assert_eq!(hero_style.background_color, Color::rgb(16, 42, 67));

    let accent = page
        .dom
        .elements_by_tag("p")
        .find(|id| page.dom.attr(*id, "class").map(|value| value.split_whitespace().any(|class| class == "accent")).unwrap_or(false))
        .expect("accent paragraph");
    assert_eq!(page.styles.style(accent).expect("accent style").color, Color::rgb(194, 65, 12));

    let h1 = page.dom.first_element_by_tag("h1").expect("heading");
    let h1_layout = page.layout.iter().find(|(_, node)| node.node == Some(h1)).map(|(_, node)| node).expect("laid-out heading");
    assert!(h1_layout.rect.width > 0.0);
    assert!(h1_layout.rect.height > 0.0);
    assert!(h1_layout.font_size >= 32.0);

    let list = engine.paint(&page, ScrollState::default());
    assert!(list.text_count() > 8, "only {} text runs visible in the viewport", list.text_count());
    assert!(list.fill_count() >= 4);

    let mut surface = Surface::new(1100, 480);
    engine.render_to_surface(&page, ScrollState::default(), &mut surface);
    let pixels = surface.pixels();
    let coloured = pixels.chunks_exact(4).filter(|pixel| pixel[0..3] != [255, 255, 255]).count();
    assert!(coloured > 100_000, "only {coloured} coloured pixels");
    assert!(pixels.chunks_exact(4).any(|pixel| pixel[0..3] == [16, 42, 67]), "hero background was not rasterised");

    let mut scrolled = ScrollState::default();
    scrolled.scroll_to(f32::MAX, &page.layout);
    assert!(scrolled.offset_y > 0.0);
    let bottom = engine.paint(&page, scrolled);
    assert!(bottom.text_count() > 0);
}

#[test]
fn cascade_and_inheritance_reach_layout_and_paint() {
    let engine = development_engine(600.0, 400.0);
    let page = engine
        .render_html(
            "<html><head><style>\
             p { font-size: 20px; color: #123456; }\
             .note { color: #c2410c; }\
             </style></head><body>\
             <p class=\"note\">parent <span>child</span></p>\
             </body></html>",
            None,
            Viewport::new(600.0, 400.0),
        )
        .expect("render");

    let p = page.dom.first_element_by_tag("p").expect("p");
    let span = page.dom.first_element_by_tag("span").expect("span");
    assert_eq!(page.styles.style(p).unwrap().color, Color::rgb(194, 65, 12));
    assert_eq!(page.styles.style(span).unwrap().color, Color::rgb(194, 65, 12));
    assert_eq!(page.styles.style(span).unwrap().font_size, 20.0);
    assert!(page.layout.document_height() > 0.0);
    assert!(engine.paint(&page, ScrollState::default()).text_count() >= 2);
}

#[test]
fn malformed_html_is_recovered_and_rendered() {
    let engine = development_engine(500.0, 400.0);
    let page = engine
        .render_html(
            "<!doctype html><html><head><title>Broken</title>\
             <body><div><p>one<p>two</div><ul><li>a<li>b</ul>\
             <p>unclosed <b>bold</div></orphan>",
            None,
            Viewport::new(500.0, 400.0),
        )
        .expect("malformed input must not abort rendering");

    assert_eq!(page.title.as_deref(), Some("Broken"));
    assert!(page.dom.validate_links());
    assert!(page.layout.document_height() > 0.0);
    assert!(engine.paint(&page, ScrollState::default()).text_count() >= 3);
    assert!(!page.diagnostics.is_empty());
}

#[test]
fn strict_policy_blocks_loopback_and_private_hosts() {
    let engine = Engine::new(EngineConfig::default());
    for input in ["http://127.0.0.1:9/", "http://localhost:9/", "http://10.0.0.1/", "http://[::1]:9/"] {
        let url = Url::parse(input).expect("URL");
        let error = engine.load(&url, &HostFileSystem::new()).expect_err("strict policy must block");
        assert!(matches!(error, EngineError::Security(_)), "expected security error for {input}, got {error}");
    }
}

#[test]
fn document_limits_surface_as_engine_errors() {
    let mut config = EngineConfig::development(Viewport::new(400.0, 300.0));
    config.policy.limits.max_dom_nodes = 16;
    let engine = Engine::new(config);
    let result = engine.render_html(&"<p>flood</p>".repeat(50), None, Viewport::new(400.0, 300.0));
    assert!(matches!(result, Err(EngineError::Html(_))));
}

#[test]
fn reflow_keeps_the_document_usable_at_a_new_width() {
    let engine = development_engine(900.0, 600.0);
    let mut page = sample_page(&engine);
    let before = page.layout.document_height();
    engine.reflow(&mut page, Viewport::new(420.0, 600.0)).expect("reflow");
    assert_eq!(page.layout.viewport().width, 420.0);
    assert!(page.layout.document_height() > before);
    let mut surface = Surface::new(420, 600);
    engine.render_to_surface(&page, ScrollState::default(), &mut surface);
}
