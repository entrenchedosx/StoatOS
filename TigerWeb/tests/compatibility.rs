//! Internal compatibility baseline for the HTML/CSS/layout subset.
//!
//! These checks are derived from standard behavior (CSS cascade, CSS box
//! model, HTML whitespace and recovery, URL resolution, security policy) but
//! they are **not** Web Platform Tests. Passing this file is not evidence of
//! Edge-level or modern-site compatibility. It exists so regressions in the
//! implemented subset are measured automatically. See `docs/roadmap.md` for
//! the plan to add external conformance suites once scripting and the broader
//! document platform exist.

use tigerweb::core::{Color, Rect, Viewport};
use tigerweb::layout::{LayoutKind, LayoutNode, ScrollState};
use tigerweb::security::{Policy, SecurityError};
use tigerweb::url::Url;
use tigerweb::{Engine, EngineConfig, Page};

const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 600.0;

fn render(html: &str) -> Page {
    Engine::new(EngineConfig::development(Viewport::new(WIDTH, HEIGHT)))
        .render_html(html, None, Viewport::new(WIDTH, HEIGHT))
        .expect("compatibility fixture renders")
}

fn element_by_id(page: &Page, id: &str) -> tigerweb::dom::NodeId {
    page.dom
        .descendants(page.dom.document())
        .find(|node| page.dom.attr(*node, "id") == Some(id))
        .unwrap_or_else(|| panic!("missing element #{id}"))
}

fn layout_by_id<'a>(page: &'a Page, id: &str) -> &'a LayoutNode {
    let dom_id = element_by_id(page, id);
    page.layout
        .iter()
        .find_map(|(_, node)| (node.node == Some(dom_id)).then_some(node))
        .unwrap_or_else(|| panic!("missing layout box for #{id}"))
}

fn text_lines(page: &Page) -> Vec<(f32, String)> {
    let mut out = Vec::new();
    for (_, node) in page.layout.iter() {
        if let LayoutKind::Text { lines } = &node.kind {
            for line in lines {
                out.push((line.rect.x, line.text.clone()));
            }
        }
    }
    out
}

#[test]
fn css_specificity_orders_id_class_and_type_selectors() {
    let page = render(
        "<style>\
         p { color: #111111; font-size: 14px; }\
         .x { color: #222222; }\
         #y { color: #333333; }\
         p.x { font-size: 20px; }\
         </style>\
         <p id=\"y\" class=\"x\">specific</p><p>plain</p>",
    );

    let specific = element_by_id(&page, "y");
    let specific_style = page.styles.style(specific).expect("style");
    assert_eq!(specific_style.color, Color::rgb(0x33, 0x33, 0x33));
    assert_eq!(specific_style.font_size, 20.0);

    let plain = page.dom.elements_by_tag("p").nth(1).expect("second paragraph");
    let plain_style = page.styles.style(plain).expect("style");
    assert_eq!(plain_style.color, Color::rgb(0x11, 0x11, 0x11));
    assert_eq!(plain_style.font_size, 14.0);
}

#[test]
fn important_author_rule_beats_inline_normal_style() {
    let important = render(
        "<style>.a { color: #010203 !important; }</style>\
         <p class=\"a\" style=\"color: #040506\">text</p>",
    );
    let p = important.dom.first_element_by_tag("p").expect("p");
    assert_eq!(important.styles.style(p).expect("style").color, Color::rgb(1, 2, 3));

    let normal = render(
        "<style>.a { color: #010203; }</style>\
         <p class=\"a\" style=\"color: #040506\">text</p>",
    );
    let p = normal.dom.first_element_by_tag("p").expect("p");
    assert_eq!(normal.styles.style(p).expect("style").color, Color::rgb(4, 5, 6));
}

#[test]
fn inherited_properties_reach_descendants_but_backgrounds_do_not() {
    let page = render(
        "<div style=\"color: #123456; font-size: 20px; background-color: #abcdef\">\
         <span>child</span></div>",
    );
    let span = page.dom.first_element_by_tag("span").expect("span");
    let style = page.styles.style(span).expect("style");
    assert_eq!(style.color, Color::rgb(0x12, 0x34, 0x56));
    assert_eq!(style.font_size, 20.0);
    assert_eq!(style.background_color.a, 0);
}

#[test]
fn html_whitespace_collapses_and_trims_lines() {
    let page = render("<p>  alpha\n   beta  </p>");
    let lines = text_lines(&page);
    assert_eq!(lines.first().map(|(_, text)| text.as_str()), Some("alpha beta"));
}

#[test]
fn whitespace_between_inline_elements_still_separates_text() {
    let page = render("<p><span>a</span> <span>b</span></p>");
    let lines = text_lines(&page);
    let a = lines.iter().find(|(_, text)| text == "a").expect("a text run");
    let b = lines.iter().find(|(_, text)| text == "b").expect("b text run");
    assert!(b.0 > a.0, "inline whitespace was dropped: {lines:?}");
}

#[test]
fn malformed_nesting_is_recovered_into_a_valid_dom() {
    let page = render("<div><p>one<p>two</div><ul><li>a<li>b</ul>");
    assert_eq!(page.dom.elements_by_tag("p").count(), 2);
    assert_eq!(page.dom.elements_by_tag("li").count(), 2);
    assert!(page.dom.validate_links());
    assert!(page.layout.document_height() > 0.0);
}

#[test]
fn css_box_model_geometry_matches_specified_pixels() {
    let page = render(
        "<style>#box { width: 100px; height: 40px; padding: 10px; margin: 5px; }</style>\
         <div id=\"box\"></div>",
    );
    let node = layout_by_id(&page, "box");
    // Body content starts at (8, 8) from the UA margin; the box adds 5px margin.
    assert_eq!(node.rect, Rect::new(13.0, 13.0, 120.0, 60.0));
    assert_eq!(node.content, Rect::new(23.0, 23.0, 100.0, 40.0));
}

#[test]
fn auto_width_fills_the_containing_content_box() {
    let page = render("<div id=\"outer\"><div id=\"inner\" style=\"height: 20px\"></div></div>");
    let outer = layout_by_id(&page, "outer");
    let inner = layout_by_id(&page, "inner");
    assert_eq!(outer.rect.x, 8.0);
    assert_eq!(outer.rect.width, 784.0);
    assert_eq!(inner.rect.x, outer.content.x);
    assert_eq!(inner.rect.width, outer.content.width);
}

#[test]
fn display_none_removes_the_box_but_not_siblings() {
    let page = render(
        "<div id=\"gone\" style=\"display: none; height: 100px\"></div>\
         <p>after</p>",
    );
    let gone = element_by_id(&page, "gone");
    assert!(page.layout.iter().all(|(_, node)| node.node != Some(gone)), "display:none element produced a layout box");
    assert!(!text_lines(&page).is_empty());
    assert!(page.layout.document_height() > 0.0);
}

#[test]
fn text_wraps_within_the_specified_content_width() {
    let page = render("<div style=\"width: 100px\">aaaa bbbb cccc</div>");
    let lines = text_lines(&page);
    assert!(lines.len() >= 2, "text did not wrap: {lines:?}");
    for (_, text) in &lines {
        assert!(!text.is_empty());
    }
    let width: f32 = 12.0; // bundled bitmap font advance at 16px
    for (_, text) in &lines {
        assert!(text.chars().count() as f32 * width <= 100.0 + 0.01, "line overflows the content width: {text:?}");
    }
}

#[test]
fn document_height_controls_the_scroll_range() {
    let page = render("<div style=\"height: 1200px\"></div>");
    assert!(page.layout.document_height() >= 1200.0);
    let max_scroll = page.layout.max_scroll_y();
    assert!(max_scroll > 0.0);
    let mut scroll = ScrollState::default();
    scroll.scroll_to(f32::MAX, &page.layout);
    assert_eq!(scroll.offset_y, max_scroll);
}

#[test]
fn url_reference_resolution_follows_rfc_3986() {
    let base = Url::parse("https://example.com/a/b?x=1#frag").expect("base URL");
    assert_eq!(base.resolve("../c?d=2").expect("relative").to_string(), "https://example.com/c?d=2");
    assert_eq!(base.resolve("//other.example/z").expect("network path").to_string(), "https://other.example/z");
    assert!(Url::parse("javascript:alert(1)").is_err());
    assert!(Url::parse("data:text/html,x").is_err());
}

#[test]
fn strict_policy_blocks_local_and_private_destinations() {
    let policy = Policy::strict();
    assert!(matches!(policy.check_url(&Url::parse("file:///etc/passwd").expect("file URL")), Err(SecurityError::FileUrlDisallowed)));
    assert!(matches!(policy.check_url(&Url::parse("http://127.0.0.1/").expect("loopback URL")), Err(SecurityError::LoopbackDisallowed(_))));
    assert!(matches!(
        policy.check_url(&Url::parse("http://192.168.1.1/").expect("private URL")),
        Err(SecurityError::PrivateNetworkDisallowed(_))
    ));
    assert!(policy.check_url(&Url::parse("https://example.com/").expect("public URL")).is_ok());
}
