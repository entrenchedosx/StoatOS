//! Cascade and computed style resolution.

use tigerweb_core::{Color, ResourceLimits};
use tigerweb_dom::{Dom, NodeId};

use crate::parser::{parse_declaration_list, user_agent_stylesheet, CssError, Declaration, Property, Stylesheet, Value};
use crate::values::{Display, Length, LengthEdges, TextDecoration};

/// The initial font size in CSS pixels (CSS `medium`).
pub const INITIAL_FONT_SIZE: f32 = 16.0;
/// The root font size used for `rem` units.
pub const ROOT_FONT_SIZE: f32 = 16.0;

/// A resolved, inherited style. Only CSS pixels and percentages remain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComputedStyle {
    pub display: Display,
    pub color: Color,
    pub background_color: Color,
    pub font_size: f32,
    pub width: Length,
    pub height: Length,
    pub margin: LengthEdges,
    pub padding: LengthEdges,
    pub text_decoration: TextDecoration,
}

impl ComputedStyle {
    /// Initial values for an element, inheriting font size and colour from its
    /// parent.
    pub fn initial_for(tag: &str, parent_font_size: f32, parent_color: Color) -> Self {
        ComputedStyle {
            display: initial_display(tag),
            color: parent_color,
            background_color: Color::TRANSPARENT,
            font_size: parent_font_size,
            width: Length::Auto,
            height: Length::Auto,
            margin: LengthEdges::zero(),
            padding: LengthEdges::zero(),
            text_decoration: TextDecoration::None,
        }
    }
}

fn initial_display(tag: &str) -> Display {
    match tag {
        "html" | "body" | "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "li" | "blockquote" | "pre" | "section"
        | "article" | "header" | "footer" | "main" | "nav" | "aside" | "figure" | "figcaption" | "form" | "fieldset" | "hr" | "table"
        | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th" | "dl" | "dt" | "dd" | "address" | "details" | "summary" | "hgroup" | "menu" => {
            Display::Block
        }
        "head" | "title" | "meta" | "link" | "base" | "style" | "script" | "noscript" | "template" => Display::None,
        _ => Display::Inline,
    }
}

/// Computed styles for every element node, indexed by `NodeId::index()`.
#[derive(Clone, Debug)]
pub struct StyledDocument {
    styles: Vec<Option<ComputedStyle>>,
}

impl StyledDocument {
    pub fn style(&self, id: NodeId) -> Option<&ComputedStyle> {
        self.styles.get(id.index()).and_then(|style| style.as_ref())
    }

    pub fn node_count(&self) -> usize {
        self.styles.len()
    }
}

#[derive(Clone)]
struct Candidate {
    important: bool,
    origin: u8,
    specificity: u32,
    order: u64,
    declaration: Declaration,
}

/// Resolve styles for all elements using the UA sheet plus the given author
/// sheets. `sheets` later in the slice win ties at equal specificity.
pub fn resolve_styles(dom: &Dom, sheets: &[&Stylesheet], limits: &ResourceLimits) -> Result<StyledDocument, CssError> {
    let ua = user_agent_stylesheet();
    let mut styles: Vec<Option<ComputedStyle>> = vec![None; dom.node_count()];
    let mut candidates: Vec<Candidate> = Vec::new();

    for node in dom.descendants(dom.document()) {
        let Some(element) = dom.element(node) else {
            continue;
        };
        let (parent_font, parent_color) =
            match dom.parent(node).and_then(|parent| styles.get(parent.index())).and_then(|style| style.as_ref()) {
                Some(parent) => (parent.font_size, parent.color),
                None => (INITIAL_FONT_SIZE, Color::BLACK),
            };

        let mut style = ComputedStyle::initial_for(&element.name, parent_font, parent_color);
        candidates.clear();

        collect_matches(dom, node, ua, 0, 0, &mut candidates);
        for (index, sheet) in sheets.iter().enumerate() {
            collect_matches(dom, node, sheet, 1, index as u64 + 1, &mut candidates);
        }

        if let Some(inline) = dom.attr(node, "style") {
            let declarations = parse_declaration_list(inline, limits)?;
            for declaration in declarations {
                candidates.push(Candidate { important: declaration.important, origin: 2, specificity: 0, order: u64::MAX, declaration });
            }
        }

        candidates.sort_by_key(|candidate| (u8::from(candidate.important), candidate.origin, candidate.specificity, candidate.order));

        for candidate in &candidates {
            apply(&mut style, &candidate.declaration, parent_font);
        }
        styles[node.index()] = Some(style);
    }

    Ok(StyledDocument { styles })
}

fn collect_matches(dom: &Dom, node: NodeId, sheet: &Stylesheet, origin: u8, sheet_index: u64, out: &mut Vec<Candidate>) {
    for rule in &sheet.rules {
        let mut specificity = None;
        for selector in &rule.selectors {
            if selector.matches(dom, node) {
                specificity = Some(selector.specificity().packed());
                break;
            }
        }
        let Some(specificity) = specificity else {
            continue;
        };
        for declaration in &rule.declarations {
            out.push(Candidate {
                important: declaration.important,
                origin,
                specificity,
                order: (sheet_index << 32) | (rule.order as u64),
                declaration: declaration.clone(),
            });
        }
    }
}

fn apply(style: &mut ComputedStyle, declaration: &Declaration, parent_font_size: f32) {
    match (&declaration.property, &declaration.value) {
        (Property::Display, Value::Display(display)) => style.display = *display,
        (Property::Color, Value::Color(color)) => style.color = *color,
        (Property::BackgroundColor, Value::Color(color)) => style.background_color = *color,
        (Property::FontSize, Value::Length(length)) => {
            if let Some(px) = length.resolve_font_size(parent_font_size, ROOT_FONT_SIZE) {
                style.font_size = px;
            }
        }
        (Property::Width, Value::Length(length)) => style.width = length.to_px(style.font_size, ROOT_FONT_SIZE),
        (Property::Height, Value::Length(length)) => style.height = length.to_px(style.font_size, ROOT_FONT_SIZE),
        (Property::MarginTop, Value::Length(length)) => style.margin.top = Some(length.to_px(style.font_size, ROOT_FONT_SIZE)),
        (Property::MarginRight, Value::Length(length)) => style.margin.right = Some(length.to_px(style.font_size, ROOT_FONT_SIZE)),
        (Property::MarginBottom, Value::Length(length)) => style.margin.bottom = Some(length.to_px(style.font_size, ROOT_FONT_SIZE)),
        (Property::MarginLeft, Value::Length(length)) => style.margin.left = Some(length.to_px(style.font_size, ROOT_FONT_SIZE)),
        (Property::PaddingTop, Value::Length(length)) => style.padding.top = Some(length.to_px(style.font_size, ROOT_FONT_SIZE)),
        (Property::PaddingRight, Value::Length(length)) => style.padding.right = Some(length.to_px(style.font_size, ROOT_FONT_SIZE)),
        (Property::PaddingBottom, Value::Length(length)) => style.padding.bottom = Some(length.to_px(style.font_size, ROOT_FONT_SIZE)),
        (Property::PaddingLeft, Value::Length(length)) => style.padding.left = Some(length.to_px(style.font_size, ROOT_FONT_SIZE)),
        (Property::TextDecoration, Value::TextDecoration(decoration)) => style.text_decoration = *decoration,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tigerweb_html::parse_html;

    fn styled(html: &str, css: &str) -> (Dom, StyledDocument) {
        let parsed = parse_html(html, &ResourceLimits::default()).expect("html");
        let limits = ResourceLimits::default();
        let sheet = crate::parse_stylesheet(css, &limits).expect("css");
        let styles = resolve_styles(&parsed.dom, &[&sheet], &limits).expect("styles");
        (parsed.dom, styles)
    }

    fn element(dom: &Dom, tag: &str) -> NodeId {
        dom.first_element_by_tag(tag).expect("element exists")
    }

    #[test]
    fn specificity_id_beats_class_beats_type() {
        let (dom, styles) = styled(
            "<div id=\"main\" class=\"box\"><p class=\"box\">x</p></div>",
            "p { color: #ff0000; } .box { color: #00ff00; } #main p { color: #0000ff; }",
        );
        let p = element(&dom, "p");
        assert_eq!(styles.style(p).unwrap().color, Color::rgb(0, 0, 255));
    }

    #[test]
    fn later_rule_wins_equal_specificity() {
        let (dom, styles) = styled("<p>x</p>", "p { color: #ff0000; } p { color: #00ff00; }");
        let p = element(&dom, "p");
        assert_eq!(styles.style(p).unwrap().color, Color::rgb(0, 255, 0));
    }

    #[test]
    fn inheritance_and_em_font_sizes() {
        let (dom, styles) = styled("<div><p>x</p></div>", "div { color: #ff0000; font-size: 20px; } p { font-size: 2em; }");
        let div = element(&dom, "div");
        let p = element(&dom, "p");
        assert_eq!(styles.style(div).unwrap().color, Color::rgb(255, 0, 0));
        let p_style = styles.style(p).unwrap();
        assert_eq!(p_style.color, Color::rgb(255, 0, 0));
        assert_eq!(p_style.font_size, 40.0);
    }

    #[test]
    fn inline_style_beats_author_rule_but_not_important() {
        let (dom, styles) = styled("<p style=\"color: #00ff00\">x</p>", "p { color: #ff0000; }");
        let p = element(&dom, "p");
        assert_eq!(styles.style(p).unwrap().color, Color::rgb(0, 255, 0));

        let (dom, styles) = styled("<p style=\"color: #00ff00\">x</p>", "p { color: #ff0000 !important; }");
        let p = element(&dom, "p");
        assert_eq!(styles.style(p).unwrap().color, Color::rgb(255, 0, 0));
    }

    #[test]
    fn important_inline_wins() {
        let (dom, styles) = styled("<p style=\"color: #00ff00 !important\">x</p>", "p { color: #ff0000 !important; }");
        let p = element(&dom, "p");
        assert_eq!(styles.style(p).unwrap().color, Color::rgb(0, 255, 0));
    }

    #[test]
    fn ua_stylesheet_hides_head_and_sizes_headings() {
        let (dom, styles) = styled("<head><title>T</title></head><body><h1>H</h1></body>", "");
        let title = element(&dom, "title");
        assert_eq!(styles.style(title).unwrap().display, Display::None);
        let h1 = element(&dom, "h1");
        assert_eq!(styles.style(h1).unwrap().font_size, 32.0);
        assert_eq!(styles.style(h1).unwrap().display, Display::Block);
    }

    #[test]
    fn body_has_ua_margin_and_block_display() {
        let (dom, styles) = styled("<body><p>x</p></body>", "");
        let body = element(&dom, "body");
        assert_eq!(styles.style(body).unwrap().margin.top, Some(Length::Px(8.0)));
        assert_eq!(styles.style(body).unwrap().display, Display::Block);
        let p = element(&dom, "p");
        assert_eq!(styles.style(p).unwrap().margin.top, Some(Length::Px(16.0)));
    }

    #[test]
    fn box_model_and_percentages_are_typed() {
        let (dom, styles) = styled("<div>x</div>", "div { width: 50%; height: 120px; padding: 1em; margin-left: auto; }");
        let div = element(&dom, "div");
        let style = styles.style(div).unwrap();
        assert_eq!(style.width, Length::Percent(50.0));
        assert_eq!(style.height, Length::Px(120.0));
        assert_eq!(style.padding.top, Some(Length::Px(16.0)));
        assert_eq!(style.margin.left, Some(Length::Auto));
    }

    #[test]
    fn display_none_is_applied() {
        let (dom, styles) = styled("<div><p>x</p></div>", "p { display: none; }");
        let p = element(&dom, "p");
        assert_eq!(styles.style(p).unwrap().display, Display::None);
    }

    #[test]
    fn text_decoration_links_are_underlined() {
        let (dom, styles) = styled("<a href=\"/\">x</a>", "");
        let a = element(&dom, "a");
        assert_eq!(styles.style(a).unwrap().text_decoration, TextDecoration::Underline);
        assert_eq!(styles.style(a).unwrap().color, Color::rgb(0, 0, 238));
    }
}
