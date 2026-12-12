//! A forgiving HTML tokenizer and tree builder. It follows the shape of the
//! HTML parsing algorithm that matters for rendering (void elements, raw text
//! elements, character references, implied end tags) without the full state
//! machine, and never panics on malformed input.

use alloc::string::String;
use alloc::vec::Vec;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Element { tag: String, attrs: Vec<(String, String)> },
    Text(String),
}

#[derive(Clone, Debug)]
pub struct Node {
    pub kind: NodeKind,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

/// An arena of nodes; node 0 is the document root.
#[derive(Clone, Debug)]
pub struct Document {
    pub nodes: Vec<Node>,
}

const MAX_NODES: usize = 60_000;
const MAX_DEPTH: usize = 256;

const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];
// `noscript` is raw text because this browser always parses and runs script:
// a `<style>` inside it must stay inert, or a page like Google's home document
// that hides its no-script fallback would hide the whole page.
const RAW_TEXT: &[&str] = &["script", "style", "textarea", "title", "noscript"];
const BLOCK_START: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "details",
    "dialog",
    "div",
    "dl",
    "fieldset",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "ul",
];

impl Document {
    pub fn tag(&self, index: usize) -> Option<&str> {
        match &self.nodes.get(index)?.kind {
            NodeKind::Element { tag, .. } => Some(tag),
            NodeKind::Text(_) => None,
        }
    }

    pub fn attr(&self, index: usize, name: &str) -> Option<&str> {
        match &self.nodes.get(index)?.kind {
            NodeKind::Element { attrs, .. } => attrs.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str()),
            NodeKind::Text(_) => None,
        }
    }

    /// Sets an attribute, adding it when absent. The browser uses this to write
    /// a resolved image URL and its intrinsic size back into the document.
    pub fn set_attr(&mut self, index: usize, name: &str, value: &str) {
        let Some(Node { kind: NodeKind::Element { attrs, .. }, .. }) = self.nodes.get_mut(index) else { return };
        if let Some((_, current)) = attrs.iter_mut().find(|(key, _)| key == name) {
            *current = String::from(value);
        } else {
            attrs.push((String::from(name), String::from(value)));
        }
    }

    /// All text below `index`, in document order.
    pub fn text_content(&self, index: usize) -> String {
        let mut out = String::new();
        let mut stack = alloc::vec![index];
        while let Some(current) = stack.pop() {
            match &self.nodes[current].kind {
                NodeKind::Text(text) => out.push_str(text),
                NodeKind::Element { .. } => stack.extend(self.nodes[current].children.iter().rev()),
            }
        }
        out
    }

    /// Text that a reader can see: the same as `text_content`, but a
    /// `style`, `script`, `title`, `noscript` or `template` subtree
    /// contributes nothing. A button label or an option label must not include
    /// a stylesheet that the page declared inside the control.
    pub fn rendered_text(&self, index: usize) -> String {
        let mut out = String::new();
        let mut stack = alloc::vec![index];
        while let Some(current) = stack.pop() {
            match &self.nodes[current].kind {
                NodeKind::Text(text) => out.push_str(text),
                NodeKind::Element { .. } => {
                    if matches!(self.tag(current), Some("style" | "script" | "title" | "noscript" | "template" | "head")) {
                        continue;
                    }
                    stack.extend(self.nodes[current].children.iter().rev());
                }
            }
        }
        out
    }

    pub fn find_tag(&self, tag: &str) -> Option<usize> {
        (0..self.nodes.len()).find(|&i| self.tag(i) == Some(tag))
    }

    pub fn title(&self) -> String {
        let text = self.find_tag("title").map(|i| self.text_content(i)).unwrap_or_default();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// The contents of every `<style>` element.
    pub fn style_sheets(&self) -> Vec<String> {
        (0..self.nodes.len()).filter(|&i| self.tag(i) == Some("style")).map(|i| self.text_content(i)).collect()
    }

    /// The first element whose `id` is `id`.
    #[cfg(test)]
    pub fn element_by_id(&self, id: &str) -> Option<usize> {
        (0..self.nodes.len()).find(|&i| self.attr(i, "id") == Some(id))
    }

    /// Creates a detached element for a script-created node. The caller appends
    /// it to the tree with [`Document::append_child`] or
    /// [`Document::insert_before`]; the returned index is stable for its lifetime.
    pub fn create_element(&mut self, tag: &str) -> Option<usize> {
        if self.nodes.len() >= MAX_NODES {
            return None;
        }
        let index = self.nodes.len();
        self.nodes.push(Node {
            kind: NodeKind::Element { tag: tag.to_ascii_lowercase(), attrs: Vec::new() },
            parent: None,
            children: Vec::new(),
        });
        Some(index)
    }

    /// Creates a detached text node.
    pub fn create_text(&mut self, text: &str) -> Option<usize> {
        if self.nodes.len() >= MAX_NODES {
            return None;
        }
        let index = self.nodes.len();
        self.nodes.push(Node { kind: NodeKind::Text(String::from(text)), parent: None, children: Vec::new() });
        Some(index)
    }

    /// True when `ancestor` is `node` or one of its ancestors.
    pub fn is_ancestor(&self, ancestor: usize, node: usize) -> bool {
        let mut at = Some(node);
        while let Some(index) = at {
            if index == ancestor {
                return true;
            }
            at = self.nodes.get(index).and_then(|n| n.parent);
        }
        false
    }

    fn detach(&mut self, child: usize) {
        let Some(parent) = self.nodes.get(child).and_then(|n| n.parent) else { return };
        if let Some(children) = self.nodes.get_mut(parent).map(|n| &mut n.children)
            && let Some(at) = children.iter().position(|&index| index == child)
        {
            children.remove(at);
        }
        self.nodes[child].parent = None;
    }

    /// Appends an existing or script-created node. Returns false for a cycle, the
    /// document root, or an out-of-range node; a hostile script cannot corrupt
    /// the arena.
    pub fn append_child(&mut self, parent: usize, child: usize) -> bool {
        if parent >= self.nodes.len() || child >= self.nodes.len() || parent == child || child == 0 {
            return false;
        }
        if self.is_ancestor(child, parent) {
            return false;
        }
        self.detach(child);
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.push(child);
        true
    }

    /// Inserts `child` before `reference` under `parent`.
    pub fn insert_before(&mut self, parent: usize, child: usize, reference: Option<usize>) -> bool {
        if parent >= self.nodes.len() || child >= self.nodes.len() || parent == child || child == 0 {
            return false;
        }
        if self.is_ancestor(child, parent) {
            return false;
        }
        let Some(reference) = reference else { return self.append_child(parent, child) };
        if self.nodes.get(reference).and_then(|n| n.parent) != Some(parent) {
            return false;
        }
        self.detach(child);
        self.nodes[child].parent = Some(parent);
        let at = self.nodes[parent].children.iter().position(|&index| index == reference).unwrap_or(0);
        self.nodes[parent].children.insert(at, child);
        true
    }

    /// Detaches a node but keeps it usable for a later reinsertion.
    pub fn remove_child(&mut self, child: usize) -> bool {
        if child == 0 || child >= self.nodes.len() {
            return false;
        }
        self.detach(child);
        true
    }

    /// Replaces a node's children with one text node (the `textContent` setter).
    pub fn set_text_content(&mut self, node: usize, text: &str) -> bool {
        if node >= self.nodes.len() || node == 0 {
            return false;
        }
        let old = core::mem::take(&mut self.nodes[node].children);
        for child in old {
            self.nodes[child].parent = None;
        }
        if !text.is_empty() {
            if let Some(child) = self.create_text(text) {
                self.nodes[child].parent = Some(node);
                self.nodes[node].children.push(child);
            }
        }
        true
    }

    pub fn ancestor_with_tag(&self, mut index: usize, tag: &str) -> Option<usize> {
        while let Some(parent) = self.nodes[index].parent {
            if self.tag(parent) == Some(tag) {
                return Some(parent);
            }
            index = parent;
        }
        None
    }

    fn add(&mut self, parent: usize, kind: NodeKind) -> Option<usize> {
        if self.nodes.len() >= MAX_NODES {
            return None;
        }
        let index = self.nodes.len();
        self.nodes.push(Node { kind, parent: Some(parent), children: Vec::new() });
        self.nodes[parent].children.push(index);
        Some(index)
    }
}

fn entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{a0}",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "hellip" => "…",
        "mdash" => "—",
        "ndash" => "–",
        "lsquo" => "‘",
        "rsquo" => "’",
        "ldquo" => "“",
        "rdquo" => "”",
        "laquo" => "«",
        "raquo" => "»",
        "bull" => "•",
        "middot" => "·",
        "times" => "×",
        "deg" => "°",
        "euro" => "€",
        "pound" => "£",
        "larr" => "←",
        "rarr" => "→",
        "uarr" => "↑",
        "darr" => "↓",
        _ => return None,
    })
}

/// Replaces character references in `text`.
pub fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return String::from(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find(';').filter(|&e| e <= 10);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            if let Some(number) = name.strip_prefix('#') {
                let value = match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => number.parse().ok(),
                }?;
                char::from_u32(value).map(|c| (String::from(c), e))
            } else {
                entity(name).map(|s| (String::from(s), e))
            }
        });
        match decoded {
            Some((text, e)) => {
                out.push_str(&text);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':')
}

/// Parses the attributes of a start tag whose name ended at `i`. Returns the
/// attributes, whether the tag self-closes, and the index after `>`.
fn parse_attrs(b: &[u8], html: &str, mut i: usize) -> (Vec<(String, String)>, bool, usize) {
    let mut attrs: Vec<(String, String)> = Vec::new();
    let mut self_closing = false;
    while i < b.len() {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        match b[i] {
            b'>' => return (attrs, self_closing, i + 1),
            b'/' => {
                self_closing = true;
                i += 1;
                continue;
            }
            _ => {}
        }
        self_closing = false;
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        let name = html[start..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let quote = b[i];
                i += 1;
                let from = i;
                while i < b.len() && b[i] != quote {
                    i += 1;
                }
                value = decode_entities(&html[from..i]);
                i = (i + 1).min(b.len());
            } else {
                let from = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                value = decode_entities(&html[from..i]);
            }
        }
        if !name.is_empty() && !attrs.iter().any(|(k, _)| *k == name) && attrs.len() < 64 {
            attrs.push((name, value));
        }
    }
    (attrs, self_closing, b.len())
}

/// Parses `html` into a [`Document`].
pub fn parse(html: &str) -> Document {
    let mut doc = Document {
        nodes: alloc::vec![Node {
            kind: NodeKind::Element { tag: "#document".into(), attrs: Vec::new() },
            parent: None,
            children: Vec::new()
        }],
    };
    let b = html.as_bytes();
    let mut stack: Vec<usize> = alloc::vec![0];
    let mut i = 0;
    while i < b.len() {
        let top = *stack.last().expect("the root is never popped");
        if b[i] != b'<' {
            let end = html[i..].find('<').map_or(b.len(), |e| i + e);
            let text = decode_entities(&html[i..end]);
            if !text.is_empty() && doc.add(top, NodeKind::Text(text)).is_none() {
                break;
            }
            i = end;
            continue;
        }
        let rest = &html[i..];
        if rest.starts_with("<!--") {
            i = rest.find("-->").map_or(b.len(), |e| i + e + 3);
            continue;
        }
        if rest.len() > 1 && (b[i + 1] == b'!' || b[i + 1] == b'?') {
            i = rest.find('>').map_or(b.len(), |e| i + e + 1);
            continue;
        }
        if rest.len() > 2 && b[i + 1] == b'/' && b[i + 2].is_ascii_alphabetic() {
            let mut j = i + 2;
            while j < b.len() && is_name_byte(b[j]) {
                j += 1;
            }
            let name = html[i + 2..j].to_ascii_lowercase();
            i = html[j..].find('>').map_or(b.len(), |e| j + e + 1);
            if let Some(depth) = stack.iter().rposition(|&n| doc.tag(n) == Some(name.as_str())) {
                if depth > 0 {
                    stack.truncate(depth);
                }
            }
            continue;
        }
        if rest.len() > 1 && b[i + 1].is_ascii_alphabetic() {
            let mut j = i + 1;
            while j < b.len() && is_name_byte(b[j]) {
                j += 1;
            }
            let tag = html[i + 1..j].to_ascii_lowercase();
            let (attrs, self_closing, next) = parse_attrs(b, html, j);
            i = next;
            close_implied(&doc, &mut stack, &tag);
            let parent = *stack.last().expect("the root is never popped");
            let Some(node) = doc.add(parent, NodeKind::Element { tag: tag.clone(), attrs }) else { break };
            if RAW_TEXT.contains(&tag.as_str()) && !self_closing {
                let close = find_ignore_case(&html[i..], &alloc::format!("</{tag}"));
                let end = close.map_or(b.len(), |e| i + e);
                let raw = &html[i..end];
                let text = if tag == "script" || tag == "style" { String::from(raw) } else { decode_entities(raw) };
                // A `noscript` element is not rendered when scripting is on, so
                // its markup is never turned into nodes or stylesheets.
                if !text.is_empty() && tag != "noscript" {
                    let _ = doc.add(node, NodeKind::Text(text));
                }
                i = html[end..].find('>').map_or(b.len(), |e| end + e + 1);
                continue;
            }
            if !self_closing && !VOID.contains(&tag.as_str()) && stack.len() < MAX_DEPTH {
                stack.push(node);
            }
            continue;
        }
        // A `<` that starts nothing is text.
        if doc.add(top, NodeKind::Text(String::from("<"))).is_none() {
            break;
        }
        i += 1;
    }
    doc
}

fn find_ignore_case(haystack: &str, needle: &str) -> Option<usize> {
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    if n.len() > h.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

/// Pops elements that the start of `tag` implicitly ends.
fn close_implied(doc: &Document, stack: &mut Vec<usize>, tag: &str) {
    let name = |n: usize| doc.tag(n).unwrap_or("");
    if BLOCK_START.contains(&tag) && name(*stack.last().expect("root")) == "p" {
        stack.pop();
    }
    let pop_to = |stack: &mut Vec<usize>, target: &[&str], stop: &[&str]| {
        for depth in (1..stack.len()).rev() {
            let current = name(stack[depth]);
            if target.contains(&current) {
                stack.truncate(depth);
                return;
            }
            if stop.contains(&current) {
                return;
            }
        }
    };
    match tag {
        "li" => pop_to(stack, &["li"], &["ul", "ol", "menu"]),
        "dt" | "dd" => pop_to(stack, &["dt", "dd"], &["dl"]),
        "tr" => pop_to(stack, &["tr"], &["table", "tbody", "thead", "tfoot"]),
        "td" | "th" => pop_to(stack, &["td", "th"], &["tr", "table"]),
        "option" => pop_to(stack, &["option"], &["select", "datalist"]),
        "tbody" | "thead" | "tfoot" => pop_to(stack, &["tbody", "thead", "tfoot"], &["table"]),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(doc: &Document) -> Vec<&str> {
        (1..doc.nodes.len()).filter_map(|i| doc.tag(i)).collect()
    }

    #[test]
    fn noscript_markup_stays_inert() {
        let doc = parse(
            "<html><head><style>p{color:red}</style></head><body><noscript><style>div,p{display:none}</style><p>enable script</p></noscript><p>visible</p></body></html>",
        );
        assert!(doc.style_sheets().iter().all(|sheet| !sheet.contains("display:none")), "noscript styles must not apply");
        assert_eq!(doc.find_tag("p").map(|p| doc.text_content(p)).as_deref(), Some("visible"));
        assert_eq!(doc.nodes.iter().filter(|node| matches!(&node.kind, NodeKind::Text(text) if text.contains("enable script"))).count(), 0);
    }

    #[test]
    fn builds_a_tree_and_decodes_entities() {
        let doc = parse(
            "<!DOCTYPE html><html><head><title> A &amp; B </title></head><body><p class=x id='y'>Hi &lt;there&gt; &#65;&#x42;</p></body></html>",
        );
        assert_eq!(doc.title(), "A & B");
        let p = doc.find_tag("p").expect("p");
        assert_eq!(doc.attr(p, "class"), Some("x"));
        assert_eq!(doc.attr(p, "id"), Some("y"));
        assert_eq!(doc.text_content(p), "Hi <there> AB");
        assert_eq!(doc.element_by_id("y"), Some(p));
    }

    #[test]
    fn implied_end_tags() {
        let doc = parse("<ul><li>a<li>b<li>c</ul><p>one<p>two<div>three</div>");
        assert_eq!(tags(&doc), ["ul", "li", "li", "li", "p", "p", "div"]);
        let ul = doc.find_tag("ul").expect("ul");
        assert_eq!(doc.nodes[ul].children.len(), 3);
        let first_p = doc.find_tag("p").expect("p");
        assert_eq!(doc.nodes[first_p].parent, Some(0));
        let table = parse("<table><tr><td>1<td>2<tr><td>3</table>");
        let t = table.find_tag("table").expect("table");
        assert_eq!(table.nodes[t].children.len(), 2);
    }

    #[test]
    fn void_raw_and_comment_handling() {
        let doc = parse("<p>a<br>b<img src=x.png alt=\"pic\"><!-- <b> --><script>if (a<b) {}</script><style>p{color:red}</style></p>");
        assert_eq!(tags(&doc), ["p", "br", "img", "script", "style"]);
        let script = doc.find_tag("script").expect("script");
        assert_eq!(doc.text_content(script), "if (a<b) {}");
        assert_eq!(doc.style_sheets(), ["p{color:red}"]);
        let img = doc.find_tag("img").expect("img");
        assert_eq!(doc.attr(img, "alt"), Some("pic"));
    }

    #[test]
    fn rendered_text_skips_stylesheets_and_scripts() {
        let doc = parse("<button>AI Mode<style>.b{color:red}</style><script>var x = 1</script></button>");
        let button = doc.find_tag("button").expect("button");
        assert_eq!(doc.text_content(button), "AI Mode.b{color:red}var x = 1");
        assert_eq!(doc.rendered_text(button), "AI Mode");
    }

    #[test]
    fn malformed_input_does_not_panic() {
        for source in ["<", "<a", "<a href=", "<a href=\"x", "</", "</p>", "<<>>", "a < b", "<div", "&", "&#99999999999;", "<p><b></p></b>"]
        {
            let doc = parse(source);
            assert!(!doc.nodes.is_empty());
        }
        let deep: String = "<div>".repeat(5000);
        assert!(parse(&deep).nodes.len() <= MAX_NODES);
    }
}
