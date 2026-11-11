//! Subset HTML5 tree construction.
//!
//! The builder creates the implicit document structure, applies a small set of
//! implied-end-tag rules, and recovers from malformed markup. It is explicit
//! about its limits: no adoption agency algorithm, no foster parenting, no
//! `<template>` fragments, no quirks-mode switching.

use std::fmt;

use tigerweb_core::{LimitExceeded, LimitKind, ResourceLimits};
use tigerweb_dom::{Attribute, Doctype, Dom, DomError, NodeId, NodeKind};

use crate::tokenizer::{AttributeToken, Diagnostic, DoctypeToken, Token, Tokenizer};

const MAX_DIAGNOSTICS: usize = 64;

/// Fatal HTML parse failures. Markup defects are warnings, not errors; only
/// resource limits (and impossible DOM operations) are fatal.
#[derive(Debug)]
pub enum HtmlError {
    Limit(LimitExceeded),
    Dom(DomError),
}

impl fmt::Display for HtmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HtmlError::Limit(err) => write!(f, "HTML parser limit: {err}"),
            HtmlError::Dom(err) => write!(f, "HTML tree construction failed: {err}"),
        }
    }
}

impl std::error::Error for HtmlError {}

impl From<LimitExceeded> for HtmlError {
    fn from(value: LimitExceeded) -> Self {
        HtmlError::Limit(value)
    }
}

impl From<DomError> for HtmlError {
    fn from(value: DomError) -> Self {
        HtmlError::Dom(value)
    }
}

/// A parsed document plus non-fatal diagnostics.
#[derive(Debug)]
pub struct HtmlDocument {
    pub dom: Dom,
    pub diagnostics: Vec<Diagnostic>,
}

/// Parse an HTML document with explicit resource limits.
pub fn parse_html(input: &str, limits: &ResourceLimits) -> Result<HtmlDocument, HtmlError> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    if input.len() > limits.max_document_bytes {
        return Err(HtmlError::Limit(LimitExceeded::new(LimitKind::DocumentBytes, limits.max_document_bytes, input.len())));
    }
    TreeBuilder::new(input, limits).run()
}

/// First `<base href>` in the document, if any.
pub fn find_base_href(dom: &Dom) -> Option<String> {
    dom.elements_by_tag("base").find_map(|id| dom.attr(id, "href").map(str::to_string))
}

/// Normalised `<title>` text, if present.
pub fn find_title(dom: &Dom) -> Option<String> {
    let title = dom.first_element_by_tag("title")?;
    let text = dom.text_content(title);
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

struct TreeBuilder<'a> {
    dom: Dom,
    open: Vec<NodeId>,
    html: Option<NodeId>,
    head: Option<NodeId>,
    body: Option<NodeId>,
    limits: &'a ResourceLimits,
    tokenizer: Tokenizer<'a>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> TreeBuilder<'a> {
    fn new(input: &'a str, limits: &'a ResourceLimits) -> Self {
        TreeBuilder {
            dom: Dom::new(),
            open: Vec::new(),
            html: None,
            head: None,
            body: None,
            limits,
            tokenizer: Tokenizer::new(input),
            diagnostics: Vec::new(),
        }
    }

    fn run(mut self) -> Result<HtmlDocument, HtmlError> {
        loop {
            let token = self.tokenizer.next_token();
            let eof = matches!(token, Token::Eof);
            self.process(token)?;
            if eof {
                break;
            }
        }
        let mut diagnostics = std::mem::take(&mut self.diagnostics);
        for diagnostic in self.tokenizer.take_diagnostics() {
            if diagnostics.len() >= MAX_DIAGNOSTICS {
                break;
            }
            diagnostics.push(diagnostic);
        }
        Ok(HtmlDocument { dom: self.dom, diagnostics })
    }

    fn warn(&mut self, message: impl Into<String>) {
        if self.diagnostics.len() < MAX_DIAGNOSTICS {
            self.diagnostics.push(Diagnostic { offset: self.tokenizer.offset(), message: message.into() });
        }
    }

    fn reserve_node(&self) -> Result<(), HtmlError> {
        if self.dom.node_count() >= self.limits.max_dom_nodes {
            return Err(HtmlError::Limit(LimitExceeded::new(LimitKind::DomNodes, self.limits.max_dom_nodes, self.dom.node_count() + 1)));
        }
        Ok(())
    }

    fn create_element(&mut self, name: &str, attributes: Vec<Attribute>) -> Result<NodeId, HtmlError> {
        self.reserve_node()?;
        Ok(self.dom.create_element(name, attributes))
    }

    fn append(&mut self, parent: NodeId, child: NodeId) -> Result<(), HtmlError> {
        self.dom.append_child(parent, child)?;
        Ok(())
    }

    fn current(&self) -> Option<NodeId> {
        self.open.last().copied()
    }

    fn process(&mut self, token: Token) -> Result<(), HtmlError> {
        match token {
            Token::Doctype(doctype) => self.doctype(doctype),
            Token::StartTag { name, attributes, self_closing } => self.start_tag(&name, attributes, self_closing),
            Token::EndTag { name } => self.end_tag(&name),
            Token::Text(text) => self.text(text),
            Token::Comment(text) => self.comment(text),
            Token::Eof => Ok(()),
        }
    }

    fn doctype(&mut self, doctype: DoctypeToken) -> Result<(), HtmlError> {
        if self.html.is_some() {
            self.warn("doctype after the document element ignored");
            return Ok(());
        }
        let has_doctype = self.dom.children(self.dom.document()).any(|id| matches!(self.dom.kind(id), Some(NodeKind::Doctype(_))));
        if has_doctype {
            self.warn("duplicate doctype ignored");
            return Ok(());
        }
        self.reserve_node()?;
        let id = self.dom.create_doctype(Doctype { name: doctype.name, public_id: doctype.public_id, system_id: doctype.system_id });
        let document = self.dom.document();
        self.append(document, id)
    }

    fn ensure_html(&mut self) -> Result<NodeId, HtmlError> {
        if let Some(html) = self.html {
            return Ok(html);
        }
        let id = self.create_element("html", Vec::new())?;
        let document = self.dom.document();
        self.append(document, id)?;
        self.html = Some(id);
        self.open.push(id);
        Ok(id)
    }

    fn ensure_head(&mut self) -> Result<NodeId, HtmlError> {
        self.ensure_html()?;
        if self.body.is_some() {
            // Late `<head>` content is folded into the body by the caller.
            return Ok(self.head.or(self.body).expect("body exists"));
        }
        if let Some(head) = self.head {
            if !self.open.contains(&head) {
                self.open.push(head);
            }
            return Ok(head);
        }
        let html = self.html.expect("ensured");
        let head = self.create_element("head", Vec::new())?;
        self.append(html, head)?;
        self.head = Some(head);
        self.open.push(head);
        Ok(head)
    }

    fn ensure_body(&mut self) -> Result<NodeId, HtmlError> {
        self.ensure_html()?;
        if let Some(body) = self.body {
            if !self.open.contains(&body) {
                self.open.push(body);
            }
            return Ok(body);
        }
        // HTML always has a head, even when the markup omits it. Create it
        // before the body so element order matches a real document.
        self.ensure_head()?;
        if let Some(head) = self.head {
            if let Some(idx) = self.open.iter().position(|id| *id == head) {
                self.open.truncate(idx);
            }
        }
        let html = self.html.expect("ensured");
        let body = self.create_element("body", Vec::new())?;
        self.append(html, body)?;
        self.body = Some(body);
        self.open.push(body);
        Ok(body)
    }

    fn start_tag(&mut self, raw_name: &str, attributes: Vec<AttributeToken>, self_closing: bool) -> Result<(), HtmlError> {
        let name = raw_name.to_ascii_lowercase();
        if name.is_empty() {
            return Ok(());
        }
        let attributes = self.normalize_attributes(attributes);

        match name.as_str() {
            "html" => {
                if let Some(html) = self.html {
                    if !attributes.is_empty() {
                        self.warn("attributes on a duplicate <html> ignored");
                    }
                    if !self.open.contains(&html) {
                        self.open.push(html);
                    }
                    return Ok(());
                }
                let id = self.create_element("html", attributes)?;
                let document = self.dom.document();
                self.append(document, id)?;
                self.html = Some(id);
                self.open.push(id);
                return Ok(());
            }
            "head" => {
                if self.body.is_some() {
                    self.warn("<head> after <body> ignored");
                    return Ok(());
                }
                self.ensure_head()?;
                return Ok(());
            }
            "body" => {
                if self.body.is_some() {
                    self.warn("duplicate <body> ignored");
                    return Ok(());
                }
                self.ensure_body()?;
                return Ok(());
            }
            _ => {}
        }

        let head_context = self.body.is_none() && is_head_content(&name);
        if head_context {
            let head = self.ensure_head()?;
            if let Some(idx) = self.open.iter().position(|id| *id == head) {
                self.open.truncate(idx + 1);
            }
        } else {
            self.ensure_body()?;
        }

        self.prepare_insertion(&name);

        let parent = match self.current() {
            Some(parent) => parent,
            None => self.ensure_body()?,
        };
        let element = self.create_element(&name, attributes)?;

        let new_depth = self.open.len() + 1;
        if new_depth > self.limits.max_dom_depth {
            return Err(HtmlError::Limit(LimitExceeded::new(LimitKind::DomDepth, self.limits.max_dom_depth, new_depth)));
        }

        self.append(parent, element)?;

        if is_void_element(&name) {
            if self_closing {
                // Both `<br>` and `<br/>` are valid void-element spellings.
            }
            return Ok(());
        }

        self.open.push(element);

        if self_closing {
            self.warn(format!("self-closing '/' ignored on non-void <{name}>"));
        }

        match name.as_str() {
            "script" | "style" => self.tokenizer.enter_raw_text(&name, false),
            "title" | "textarea" => self.tokenizer.enter_raw_text(&name, true),
            _ => {}
        }
        Ok(())
    }

    fn normalize_attributes(&mut self, attributes: Vec<AttributeToken>) -> Vec<Attribute> {
        let limit = self.limits.max_attributes_per_element;
        let mut out: Vec<Attribute> = Vec::with_capacity(attributes.len().min(limit));
        for attribute in attributes {
            if out.len() >= limit {
                self.warn("too many attributes on an element; extras dropped");
                break;
            }
            if out.iter().any(|existing| existing.name == attribute.name) {
                continue;
            }
            out.push(Attribute::new(attribute.name, attribute.value));
        }
        out
    }

    fn prepare_insertion(&mut self, name: &str) {
        match name {
            "li" => self.close_list_item("li", &["ul", "ol"]),
            "dt" | "dd" => self.close_list_item_any(&["dt", "dd"], &["dl"]),
            "option" => {
                self.close_if_open("option");
            }
            "tr" => {
                self.close_if_open("td");
                self.close_if_open("th");
                self.close_if_open("tr");
            }
            "td" | "th" => {
                self.close_if_open("td");
                self.close_if_open("th");
            }
            "thead" | "tbody" | "tfoot" => {
                self.close_if_open("td");
                self.close_if_open("th");
                self.close_if_open("tr");
                self.close_if_open("tbody");
                self.close_if_open("thead");
                self.close_if_open("tfoot");
            }
            other if is_heading(other) => self.close_headings(),
            _ => {}
        }
        if name == "p" || is_block_element(name) {
            self.close_if_open("p");
        }
    }

    fn close_list_item(&mut self, name: &str, stops: &[&str]) {
        for idx in (0..self.open.len()).rev() {
            let tag = self.dom.tag_name(self.open[idx]).unwrap_or("");
            if tag == name {
                self.open.truncate(idx);
                return;
            }
            if stops.contains(&tag) {
                return;
            }
        }
    }

    fn close_list_item_any(&mut self, names: &[&str], stops: &[&str]) {
        for idx in (0..self.open.len()).rev() {
            let tag = self.dom.tag_name(self.open[idx]).unwrap_or("");
            if names.contains(&tag) {
                self.open.truncate(idx);
                return;
            }
            if stops.contains(&tag) {
                return;
            }
        }
    }

    fn close_if_open(&mut self, name: &str) -> bool {
        for idx in (0..self.open.len()).rev() {
            if self.dom.tag_name(self.open[idx]) == Some(name) {
                self.open.truncate(idx);
                return true;
            }
        }
        false
    }

    fn close_headings(&mut self) {
        for idx in (0..self.open.len()).rev() {
            if let Some(tag) = self.dom.tag_name(self.open[idx]) {
                if is_heading(tag) {
                    self.open.truncate(idx);
                    return;
                }
            }
        }
    }

    fn end_tag(&mut self, raw_name: &str) -> Result<(), HtmlError> {
        let name = raw_name.to_ascii_lowercase();
        if name.is_empty() {
            return Ok(());
        }
        match name.as_str() {
            // Keeping html/body open means trailing text still lands in the
            // body, matching user expectations without a full insertion-mode
            // implementation.
            "html" | "body" => return Ok(()),
            "head" => {
                self.close_if_open("head");
                return Ok(());
            }
            "br" => return self.start_tag("br", Vec::new(), false),
            "p" => {
                if !self.close_if_open("p") {
                    self.start_tag("p", Vec::new(), false)?;
                    self.close_if_open("p");
                }
                return Ok(());
            }
            _ => {}
        }
        if is_void_element(&name) {
            self.warn(format!("end tag for void element </{name}> ignored"));
            return Ok(());
        }
        if !self.close_if_open(&name) {
            self.warn(format!("unmatched end tag </{name}> ignored"));
        }
        Ok(())
    }

    fn text(&mut self, text: String) -> Result<(), HtmlError> {
        if text.is_empty() {
            return Ok(());
        }
        let only_whitespace = text.trim().is_empty();
        let current_tag = self.current().and_then(|id| self.dom.tag_name(id));
        // Text directly under <html>/<head> (or before any element) belongs to
        // the body, but text inside a head element such as <title> or <style>
        // must stay in that element.
        let inside_head_element = self.current().is_some() && !matches!(current_tag, None | Some("html") | Some("head"));
        if !inside_head_element && (self.html.is_none() || self.body.is_none()) {
            if only_whitespace {
                return Ok(());
            }
            self.ensure_body()?;
        }

        let parent = match self.current() {
            Some(parent) => parent,
            None => self.ensure_body()?,
        };
        self.reserve_node()?;
        self.dom.append_text(parent, &text)?;
        Ok(())
    }

    fn comment(&mut self, text: String) -> Result<(), HtmlError> {
        self.reserve_node()?;
        let node = self.dom.create_comment(text);
        let parent = match self.current() {
            Some(parent) => parent,
            None => self.dom.document(),
        };
        self.append(parent, node)
    }
}

fn is_heading(name: &str) -> bool {
    matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

fn is_void_element(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "basefont"
            | "bgsound"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "keygen"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_head_content(name: &str) -> bool {
    matches!(name, "base" | "basefont" | "bgsound" | "link" | "meta" | "title" | "style" | "script" | "noscript" | "template")
}

fn is_block_element(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "details"
            | "div"
            | "dl"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "li"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "ul"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tigerweb_core::ResourceLimits;
    use tigerweb_dom::NodeId;

    fn parse(input: &str) -> HtmlDocument {
        parse_html(input, &ResourceLimits::default()).expect("parse should succeed")
    }

    fn element_ids(doc: &HtmlDocument, tag: &str) -> Vec<NodeId> {
        doc.dom.elements_by_tag(tag).collect()
    }

    fn parent_tag(doc: &HtmlDocument, id: NodeId) -> Option<String> {
        doc.dom.parent(id).and_then(|parent| doc.dom.tag_name(parent)).map(str::to_string)
    }

    #[test]
    fn builds_full_document_structure() {
        let doc = parse(
            "<!DOCTYPE html><html lang=\"en\"><head><title>My Page</title></head>\
             <body><h1>Hi</h1><p>Hello <b>world</b></p></body></html>",
        );
        assert_eq!(find_title(&doc.dom).as_deref(), Some("My Page"));
        let html = element_ids(&doc, "html");
        assert_eq!(html.len(), 1);
        assert_eq!(doc.dom.attr(html[0], "lang"), Some("en"));
        assert_eq!(find_base_href(&doc.dom), None);

        let head = element_ids(&doc, "head");
        let body = element_ids(&doc, "body");
        assert_eq!(parent_tag(&doc, head[0]).as_deref(), Some("html"));
        assert_eq!(parent_tag(&doc, body[0]).as_deref(), Some("html"));

        let p = element_ids(&doc, "p")[0];
        assert_eq!(parent_tag(&doc, p).as_deref(), Some("body"));
        assert_eq!(doc.dom.text_content(p), "Hello world");
        assert_eq!(doc.dom.text_content(body[0]), "HiHello world");
        assert!(doc.dom.validate_links());
    }

    #[test]
    fn creates_implicit_structure() {
        let doc = parse("<p>Just a paragraph");
        assert_eq!(element_ids(&doc, "html").len(), 1);
        assert_eq!(element_ids(&doc, "head").len(), 1);
        assert_eq!(element_ids(&doc, "body").len(), 1);
        let p = element_ids(&doc, "p")[0];
        assert_eq!(doc.dom.text_content(p), "Just a paragraph");
    }

    #[test]
    fn text_before_markup_goes_into_body() {
        let doc = parse("leading text<p>para</p>");
        let body = element_ids(&doc, "body")[0];
        assert_eq!(doc.dom.text_content(body), "leading textpara");
    }

    #[test]
    fn decodes_entities_in_text_and_attributes() {
        let doc = parse("<a href=\"/x?a=1&amp;b=2\" title='A &amp; B'>A &amp; B &#x41;</a>");
        let a = element_ids(&doc, "a")[0];
        assert_eq!(doc.dom.attr(a, "href"), Some("/x?a=1&b=2"));
        assert_eq!(doc.dom.attr(a, "title"), Some("A & B"));
        assert_eq!(doc.dom.text_content(a), "A & B A");
    }

    #[test]
    fn attributes_are_deduplicated_first_wins() {
        let doc = parse("<div id=\"a\" id=\"b\" class=c>");
        let div = element_ids(&doc, "div")[0];
        assert_eq!(doc.dom.attr(div, "id"), Some("a"));
        assert_eq!(doc.dom.attr(div, "class"), Some("c"));
        assert_eq!(doc.dom.attributes(div).len(), 2);
    }

    #[test]
    fn void_elements_are_not_nested() {
        let doc = parse("<p>one<br>two<img src=x></p><p>three</p>");
        let p = element_ids(&doc, "p");
        assert_eq!(p.len(), 2);
        assert_eq!(doc.dom.text_content(p[0]), "onetwo");
        assert_eq!(doc.dom.children(p[0]).count(), 4); // text, br, text, img
        assert_eq!(parent_tag(&doc, element_ids(&doc, "br")[0]).as_deref(), Some("p"));
    }

    #[test]
    fn malformed_nesting_recovers() {
        let doc = parse("<div><p>one<p>two</div><p>three");
        let p = element_ids(&doc, "p");
        assert_eq!(p.len(), 3);
        assert_eq!(doc.dom.text_content(p[0]), "one");
        assert_eq!(doc.dom.text_content(p[1]), "two");
        assert_eq!(doc.dom.text_content(p[2]), "three");
        assert_eq!(parent_tag(&doc, p[0]).as_deref(), Some("div"));
        assert!(doc.dom.validate_links());
    }

    #[test]
    fn stray_end_tags_are_ignored() {
        let doc = parse("<p>a</span></div></p>b");
        let paragraphs = element_ids(&doc, "p");
        assert_eq!(paragraphs.len(), 1);
        assert_eq!(doc.dom.text_content(paragraphs[0]), "a");
        let body = element_ids(&doc, "body")[0];
        assert_eq!(doc.dom.text_content(body), "ab");
        assert!(!doc.diagnostics.is_empty());
    }

    #[test]
    fn list_items_auto_close() {
        let doc = parse("<ul><li>one<li>two<li>three</ul>");
        let items = element_ids(&doc, "li");
        assert_eq!(items.len(), 3);
        assert!(items.iter().all(|id| parent_tag(&doc, *id).as_deref() == Some("ul")));
    }

    #[test]
    fn headings_and_table_cells_auto_close() {
        let doc = parse("<h1>a<h2>b</h2><table><tr><td>1<td>2</tr></table>");
        assert_eq!(element_ids(&doc, "h1").len(), 1);
        assert_eq!(element_ids(&doc, "h2").len(), 1);
        let cells = element_ids(&doc, "td");
        assert_eq!(cells.len(), 2);
        assert_eq!(parent_tag(&doc, cells[0]).as_deref(), Some("tr"));
    }

    #[test]
    fn raw_text_is_not_parsed_as_markup() {
        let doc = parse(
            "<style>body > p { color: red; }</style>\
             <script>if (a < b && c > d) { x(); }</script>\
             <p>after</p>",
        );
        let style = element_ids(&doc, "style")[0];
        assert_eq!(doc.dom.text_content(style), "body > p { color: red; }");
        let script = element_ids(&doc, "script")[0];
        assert_eq!(doc.dom.text_content(script), "if (a < b && c > d) { x(); }");
        assert_eq!(element_ids(&doc, "p").len(), 1);
    }

    #[test]
    fn script_is_head_content_until_body() {
        let doc = parse("<html><head><script>var x=1;</script></head><body><p>x</p></body></html>");
        let script = element_ids(&doc, "script")[0];
        assert_eq!(parent_tag(&doc, script).as_deref(), Some("head"));
    }

    #[test]
    fn title_entity_is_decoded() {
        let doc = parse("<title>A &amp; B</title>");
        assert_eq!(find_title(&doc.dom).as_deref(), Some("A & B"));
    }

    #[test]
    fn base_href_is_found() {
        let doc = parse("<head><base href=\"https://example.com/dir/\"></head>");
        assert_eq!(find_base_href(&doc.dom).as_deref(), Some("https://example.com/dir/"));
    }

    #[test]
    fn comments_and_doctype_survive() {
        let doc = parse("<!DOCTYPE html><!-- note --><p>x</p>");
        let kinds: Vec<_> = doc.dom.children(doc.dom.document()).map(|id| doc.dom.kind(id).cloned().unwrap()).collect();
        assert!(matches!(kinds[0], NodeKind::Doctype(_)));
        let comment = doc
            .dom
            .descendants(doc.dom.document())
            .find(|id| matches!(doc.dom.kind(*id), Some(NodeKind::Comment(_))))
            .expect("comment should exist");
        assert_eq!(doc.dom.text_content(comment), "");
    }

    #[test]
    fn unicode_text_is_preserved() {
        let doc = parse("<p>Héllo, 世界 — 🦀</p>");
        let p = element_ids(&doc, "p")[0];
        assert_eq!(doc.dom.text_content(p), "Héllo, 世界 — 🦀");
    }

    #[test]
    fn document_size_limit_is_enforced() {
        let limits = ResourceLimits::tiny_for_tests();
        let input = "x".repeat(limits.max_document_bytes + 1);
        assert!(matches!(parse_html(&input, &limits), Err(HtmlError::Limit(LimitExceeded { kind: LimitKind::DocumentBytes, .. }))));
    }

    #[test]
    fn depth_limit_is_enforced() {
        let limits = ResourceLimits::tiny_for_tests();
        let input = "<div>".repeat(32);
        assert!(matches!(parse_html(&input, &limits), Err(HtmlError::Limit(LimitExceeded { kind: LimitKind::DomDepth, .. }))));
    }

    #[test]
    fn node_limit_is_enforced() {
        let limits = ResourceLimits::tiny_for_tests();
        let input = "<p>x</p>".repeat(64);
        assert!(matches!(parse_html(&input, &limits), Err(HtmlError::Limit(LimitExceeded { kind: LimitKind::DomNodes, .. }))));
    }

    #[test]
    fn deeply_hostile_input_does_not_panic() {
        let limits = ResourceLimits::tiny_for_tests();
        let samples = [
            "<div><div><div><div><div><div>",
            "<!-- <!-- <!--",
            "<p></p></p></p>",
            "<a href='",
            "<script>",
            "<title>&#x",
            "<<<<>>>>",
            "<!doctype html><html><body></body></html>",
        ];
        for sample in samples {
            let _ = parse_html(sample, &limits);
        }
    }
}
