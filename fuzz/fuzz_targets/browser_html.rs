#![no_main]

use libfuzzer_sys::fuzz_target;
use stoat_client_apps::apps::browser::{css, html, layout, svg};

fuzz_target!(|data: &[u8]| {
    let source = String::from_utf8_lossy(data);
    let doc = html::parse(&source);
    let mut sheets: Vec<_> = doc.style_sheets().iter().map(|sheet| css::parse_stylesheet(sheet, 640.0)).collect();
    sheets.push(css::parse_stylesheet(&source, 640.0));
    let styles = css::compute_styles(&doc, &sheets, 640.0);
    let _ = layout::layout(&doc, &styles, 640, 480);
    for node in 0..doc.nodes.len() {
        if doc.tag(node) == Some("svg") {
            let _ = svg::drawing(&doc, node, &styles);
        }
    }
});
