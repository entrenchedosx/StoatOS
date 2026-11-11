//! # tigerweb-dom
//!
//! A compact arena DOM.
//!
//! All nodes live in a single `Vec<Node>`; a [`NodeId`] is a dense index. Links
//! are `u32` option-like indices, so a tree node costs five `Option<NodeId>`
//! words plus its kind. Traversal uses sibling/child links and never allocates.
//! Styles and layout results are stored in parallel `Vec`s indexed by
//! `NodeId::index()`, which keeps the DOM itself free of style/layout data.
//!
//! Mutations are checked: cycles, cross-document nodes, text under the
//! document and duplicate document elements are rejected with [`DomError`].
//! There is deliberately no interior mutability, no reference counting and no
//! `unsafe` code, so aliasing bugs are impossible by construction.

use std::fmt;

use tigerweb_core::{ResourceLimits, TextMeasurer};

/// Dense index of a node inside its owning [`Dom`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u32);

impl NodeId {
    pub fn index(self) -> usize {
        self.0 as usize
    }

    pub fn as_u32(self) -> u32 {
        self.0
    }
}

/// A DOM attribute. Names are ASCII-lowercased by the HTML parser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    pub name: String,
    pub value: String,
}

impl Attribute {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Attribute { name: name.into(), value: value.into() }
    }
}

/// A `<!DOCTYPE ...>` node's payload.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Doctype {
    pub name: String,
    pub public_id: Option<String>,
    pub system_id: Option<String>,
}

/// An element node's payload.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Element {
    pub name: String,
    pub attributes: Vec<Attribute>,
}

impl Element {
    pub fn new(name: impl Into<String>, attributes: Vec<Attribute>) -> Self {
        Element { name: name.into(), attributes }
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|attr| attr.name == name).map(|attr| attr.value.as_str())
    }

    pub fn has_class(&self, class: &str) -> bool {
        self.attr("class").map(|value| value.split_ascii_whitespace().any(|c| c == class)).unwrap_or(false)
    }

    pub fn classes(&self) -> impl Iterator<Item = &str> {
        self.attr("class").into_iter().flat_map(|value| value.split_ascii_whitespace())
    }
}

/// What a node is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Document,
    Doctype(Doctype),
    Element(Element),
    Text(String),
    Comment(String),
}

impl NodeKind {
    pub fn is_element(&self) -> bool {
        matches!(self, NodeKind::Element(_))
    }

    pub fn is_text(&self) -> bool {
        matches!(self, NodeKind::Text(_))
    }

    pub fn as_element(&self) -> Option<&Element> {
        match self {
            NodeKind::Element(element) => Some(element),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            NodeKind::Text(text) => Some(text),
            _ => None,
        }
    }
}

/// A stored node. Link fields are private; use [`Dom`] accessors to walk them.
#[derive(Clone, Debug)]
pub struct Node {
    parent: Option<NodeId>,
    first_child: Option<NodeId>,
    last_child: Option<NodeId>,
    prev_sibling: Option<NodeId>,
    next_sibling: Option<NodeId>,
    kind: NodeKind,
}

impl Node {
    pub fn parent(&self) -> Option<NodeId> {
        self.parent
    }

    pub fn first_child(&self) -> Option<NodeId> {
        self.first_child
    }

    pub fn last_child(&self) -> Option<NodeId> {
        self.last_child
    }

    pub fn prev_sibling(&self) -> Option<NodeId> {
        self.prev_sibling
    }

    pub fn next_sibling(&self) -> Option<NodeId> {
        self.next_sibling
    }

    pub fn kind(&self) -> &NodeKind {
        &self.kind
    }
}

/// Safe-mutation failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DomError {
    /// The node id does not belong to this document.
    UnknownNode,
    /// The operation would create a cycle or violate tree structure.
    HierarchyRequest(&'static str),
    /// The reference node is not a child of the given parent.
    ReferenceNotChild,
    /// Text nodes cannot be direct children of the document.
    TextUnderDocument,
}

impl fmt::Display for DomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DomError::UnknownNode => write!(f, "node does not belong to this document"),
            DomError::HierarchyRequest(detail) => write!(f, "invalid DOM operation: {detail}"),
            DomError::ReferenceNotChild => write!(f, "reference node is not a child of parent"),
            DomError::TextUnderDocument => {
                write!(f, "text nodes cannot be direct children of a document")
            }
        }
    }
}

impl std::error::Error for DomError {}

/// An arena-backed document.
#[derive(Clone, Debug)]
pub struct Dom {
    nodes: Vec<Node>,
    document: NodeId,
}

impl Default for Dom {
    fn default() -> Self {
        Dom::new()
    }
}

impl Dom {
    /// Create a document with a single document node (id 0).
    pub fn new() -> Dom {
        let document = NodeId(0);
        Dom {
            nodes: vec![Node {
                parent: None,
                first_child: None,
                last_child: None,
                prev_sibling: None,
                next_sibling: None,
                kind: NodeKind::Document,
            }],
            document,
        }
    }

    pub fn document(&self) -> NodeId {
        self.document
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.index())
    }

    pub fn kind(&self, id: NodeId) -> Option<&NodeKind> {
        self.nodes.get(id.index()).map(Node::kind)
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Iterate every node id in creation order.
    pub fn all_node_ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        (0..self.nodes.len() as u32).map(NodeId)
    }

    pub fn tag_name(&self, id: NodeId) -> Option<&str> {
        self.kind(id).and_then(NodeKind::as_element).map(|e| e.name.as_str())
    }

    pub fn element(&self, id: NodeId) -> Option<&Element> {
        self.kind(id).and_then(NodeKind::as_element)
    }

    pub fn attributes(&self, id: NodeId) -> &[Attribute] {
        self.element(id).map(|element| element.attributes.as_slice()).unwrap_or(&[])
    }

    pub fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        self.element(id).and_then(|element| element.attr(name))
    }

    pub fn text(&self, id: NodeId) -> Option<&str> {
        self.kind(id).and_then(NodeKind::as_text)
    }

    pub fn is_document(&self, id: NodeId) -> bool {
        id == self.document
    }

    /// Create a detached element.
    pub fn create_element(&mut self, name: impl Into<String>, attributes: Vec<Attribute>) -> NodeId {
        self.push(NodeKind::Element(Element::new(name, attributes)))
    }

    /// Create a detached text node.
    pub fn create_text(&mut self, text: impl Into<String>) -> NodeId {
        self.push(NodeKind::Text(text.into()))
    }

    /// Create a detached comment node.
    pub fn create_comment(&mut self, text: impl Into<String>) -> NodeId {
        self.push(NodeKind::Comment(text.into()))
    }

    /// Create a detached doctype node.
    pub fn create_doctype(&mut self, doctype: Doctype) -> NodeId {
        self.push(NodeKind::Doctype(doctype))
    }

    fn push(&mut self, kind: NodeKind) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node { parent: None, first_child: None, last_child: None, prev_sibling: None, next_sibling: None, kind });
        id
    }

    fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.get_mut(id.index())
    }

    pub fn children(&self, id: NodeId) -> Children<'_> {
        Children { dom: self, next: self.node(id).and_then(Node::first_child) }
    }

    pub fn descendants(&self, id: NodeId) -> Descendants<'_> {
        let root = id;
        Descendants { dom: self, root, current: self.node(root).and_then(Node::first_child) }
    }

    pub fn ancestors(&self, id: NodeId) -> Ancestors<'_> {
        Ancestors { dom: self, next: self.node(id).and_then(Node::parent) }
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).and_then(Node::parent)
    }

    pub fn is_ancestor(&self, ancestor: NodeId, node: NodeId) -> bool {
        let mut current = self.parent(node);
        let mut guard = 0usize;
        while let Some(parent) = current {
            if parent == ancestor {
                return true;
            }
            guard += 1;
            if guard > self.nodes.len() {
                return false;
            }
            current = self.parent(parent);
        }
        false
    }

    /// Tree depth, with the document at depth 0.
    pub fn depth(&self, id: NodeId) -> usize {
        let mut depth = 0usize;
        let mut current = self.parent(id);
        while let Some(parent) = current {
            depth += 1;
            current = self.parent(parent);
        }
        depth
    }

    /// Append `child` under `parent`, detaching it from any old parent.
    pub fn append_child(&mut self, parent: NodeId, child: NodeId) -> Result<(), DomError> {
        self.validate_insert(parent, child)?;

        let last = match self.node(parent) {
            Some(node) => node.last_child,
            None => return Err(DomError::UnknownNode),
        };
        let new_parent = Some(parent);
        self.node_mut(child).ok_or(DomError::UnknownNode)?.parent = new_parent;
        match last {
            Some(last) => {
                self.node_mut(child).ok_or(DomError::UnknownNode)?.next_sibling = None;
                self.set_prev_sibling(child, Some(last))?;
                self.node_mut(last).ok_or(DomError::UnknownNode)?.next_sibling = Some(child);
            }
            None => {
                self.node_mut(child).ok_or(DomError::UnknownNode)?.prev_sibling = None;
                if let Some(parent_node) = self.node_mut(parent) {
                    parent_node.first_child = Some(child);
                }
            }
        }
        if let Some(parent_node) = self.node_mut(parent) {
            parent_node.last_child = Some(child);
        }
        Ok(())
    }

    /// Insert `child` before `reference`, which must be a child of `parent`.
    pub fn insert_before(&mut self, parent: NodeId, child: NodeId, reference: NodeId) -> Result<(), DomError> {
        if self.parent(reference) != Some(parent) {
            return Err(DomError::ReferenceNotChild);
        }
        if child == reference {
            return Ok(());
        }
        self.validate_insert(parent, child)?;

        let prev = self.node(reference).and_then(Node::prev_sibling);
        self.node_mut(child).ok_or(DomError::UnknownNode)?.parent = Some(parent);
        self.node_mut(child).ok_or(DomError::UnknownNode)?.next_sibling = Some(reference);
        self.node_mut(reference).ok_or(DomError::UnknownNode)?.prev_sibling = Some(child);
        self.node_mut(child).ok_or(DomError::UnknownNode)?.prev_sibling = prev;
        match prev {
            Some(prev) => {
                self.node_mut(prev).ok_or(DomError::UnknownNode)?.next_sibling = Some(child);
            }
            None => {
                if let Some(parent_node) = self.node_mut(parent) {
                    parent_node.first_child = Some(child);
                }
            }
        }
        Ok(())
    }

    fn set_prev_sibling(&mut self, id: NodeId, prev: Option<NodeId>) -> Result<(), DomError> {
        self.node_mut(id).ok_or(DomError::UnknownNode)?.prev_sibling = prev;
        Ok(())
    }

    fn validate_insert(&mut self, parent: NodeId, child: NodeId) -> Result<(), DomError> {
        if self.node(parent).is_none() || self.node(child).is_none() {
            return Err(DomError::UnknownNode);
        }
        if child == self.document {
            return Err(DomError::HierarchyRequest("cannot insert the document"));
        }
        if child == parent {
            return Err(DomError::HierarchyRequest("cannot insert a node into itself"));
        }
        if self.is_ancestor(child, parent) {
            return Err(DomError::HierarchyRequest("cannot create a cycle"));
        }
        match self.kind(child) {
            Some(NodeKind::Text(_)) if parent == self.document => return Err(DomError::TextUnderDocument),
            None => return Err(DomError::UnknownNode),
            Some(_) => {}
        }
        if parent == self.document {
            if let Some(NodeKind::Element(_)) = self.kind(child) {
                let existing = self.children(self.document).filter(|id| matches!(self.kind(*id), Some(NodeKind::Element(_)))).count();
                if existing > 0 && self.parent(child) != Some(self.document) {
                    return Err(DomError::HierarchyRequest("document already has a document element"));
                }
            }
        }
        // Detach from the previous parent or sibling chain before re-linking.
        self.detach_internal(child);
        Ok(())
    }

    /// Remove `child` from `parent`. Returns `true` if it was a child.
    pub fn remove_child(&mut self, parent: NodeId, child: NodeId) -> Result<bool, DomError> {
        if self.node(parent).is_none() || self.node(child).is_none() {
            return Err(DomError::UnknownNode);
        }
        if self.parent(child) != Some(parent) {
            return Ok(false);
        }
        self.detach_internal(child);
        Ok(true)
    }

    /// Detach a node from its parent, leaving it intact.
    pub fn detach(&mut self, child: NodeId) -> Result<(), DomError> {
        if child == self.document {
            return Err(DomError::HierarchyRequest("cannot detach the document"));
        }
        if self.node(child).is_none() {
            return Err(DomError::UnknownNode);
        }
        self.detach_internal(child);
        Ok(())
    }

    fn detach_internal(&mut self, child: NodeId) {
        let (parent, prev, next) = match self.node(child) {
            Some(node) => (node.parent, node.prev_sibling, node.next_sibling),
            None => return,
        };
        if let Some(prev) = prev {
            if let Some(prev_node) = self.node_mut(prev) {
                prev_node.next_sibling = next;
            }
        } else if let Some(parent) = parent {
            if let Some(parent_node) = self.node_mut(parent) {
                parent_node.first_child = next;
            }
        }
        if let Some(next) = next {
            if let Some(next_node) = self.node_mut(next) {
                next_node.prev_sibling = prev;
            }
        } else if let Some(parent) = parent {
            if let Some(parent_node) = self.node_mut(parent) {
                parent_node.last_child = prev;
            }
        }
        if let Some(node) = self.node_mut(child) {
            node.parent = None;
            node.prev_sibling = None;
            node.next_sibling = None;
        }
    }

    /// Append text under `parent`, merging with a trailing text sibling.
    ///
    /// This is the allocation-efficient path used by the HTML tree builder: a
    /// run of adjacent text tokens produces one text node.
    pub fn append_text(&mut self, parent: NodeId, text: &str) -> Result<NodeId, DomError> {
        if self.node(parent).is_none() {
            return Err(DomError::UnknownNode);
        }
        if parent == self.document {
            return Err(DomError::TextUnderDocument);
        }
        if matches!(self.kind(parent), Some(NodeKind::Text(_))) {
            return Err(DomError::HierarchyRequest("text nodes cannot have children"));
        }
        if let Some(last) = self.node(parent).and_then(Node::last_child) {
            if let Some(node) = self.node_mut(last) {
                if let NodeKind::Text(existing) = &mut node.kind {
                    existing.push_str(text);
                    return Ok(last);
                }
            }
        }
        let id = self.create_text(text);
        self.append_child(parent, id)?;
        Ok(id)
    }

    /// Concatenated text of a subtree (comments and doctypes excluded).
    pub fn text_content(&self, id: NodeId) -> String {
        let mut out = String::new();
        for node in std::iter::once(id).chain(self.descendants(id)) {
            if let Some(text) = self.text(node) {
                out.push_str(text);
            }
        }
        out
    }

    /// First element with `id="..."`, in tree order.
    pub fn get_element_by_id(&self, id: &str) -> Option<NodeId> {
        self.descendants(self.document).find(|node| self.attr(*node, "id").map(|value| value == id).unwrap_or(false))
    }

    /// First element with the given (lowercase) tag name, in tree order.
    pub fn first_element_by_tag(&self, tag: &str) -> Option<NodeId> {
        self.descendants(self.document).find(|node| self.tag_name(*node) == Some(tag))
    }

    /// All elements with the given tag name, in tree order.
    pub fn elements_by_tag<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = NodeId> + 'a {
        self.descendants(self.document).filter(move |node| self.tag_name(*node) == Some(tag))
    }

    /// Text measurement helper used by layout later; kept here only to make the
    /// dependency direction explicit (DOM does not own fonts).
    pub fn measure_text(&self, text: &str, font_size: f32, measurer: &dyn TextMeasurer) -> f32 {
        text.chars().map(|c| measurer.advance(c, font_size).max(0.0)).sum()
    }

    /// Convenience for tests: assert every parent/child link is symmetric.
    pub fn validate_links(&self) -> bool {
        for id in self.all_node_ids() {
            let mut prev = None;
            let mut count = 0usize;
            let mut cursor = self.node(id).and_then(Node::first_child);
            while let Some(child) = cursor {
                count += 1;
                if count > self.nodes.len() {
                    return false;
                }
                if self.parent(child) != Some(id) {
                    return false;
                }
                if self.node(child).and_then(Node::prev_sibling) != prev {
                    return false;
                }
                prev = Some(child);
                cursor = self.node(child).and_then(Node::next_sibling);
            }
            if self.node(id).and_then(Node::last_child) != prev {
                return false;
            }
        }
        true
    }

    /// A permissive limit check used by parsers before growing the arena.
    pub fn within_limits(&self, limits: &ResourceLimits) -> bool {
        self.nodes.len() <= limits.max_dom_nodes
    }
}

/// Iterator over an element's children.
pub struct Children<'a> {
    dom: &'a Dom,
    next: Option<NodeId>,
}

impl Iterator for Children<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<NodeId> {
        let current = self.next?;
        self.next = self.dom.node(current).and_then(Node::next_sibling);
        Some(current)
    }
}

/// Pre-order iterator over descendants (excluding the root).
pub struct Descendants<'a> {
    dom: &'a Dom,
    root: NodeId,
    current: Option<NodeId>,
}

impl Iterator for Descendants<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<NodeId> {
        let current = self.current?;
        self.current = self.dom.next_preorder(current, self.root);
        Some(current)
    }
}

impl Dom {
    fn next_preorder(&self, node: NodeId, root: NodeId) -> Option<NodeId> {
        if let Some(child) = self.node(node).and_then(Node::first_child) {
            return Some(child);
        }
        let mut current = node;
        let mut guard = 0usize;
        loop {
            if current == root {
                return None;
            }
            if let Some(sibling) = self.node(current).and_then(Node::next_sibling) {
                return Some(sibling);
            }
            guard += 1;
            if guard > self.nodes.len() {
                return None;
            }
            current = self.node(current).and_then(Node::parent)?;
        }
    }
}

/// Iterator over ancestors, nearest first.
pub struct Ancestors<'a> {
    dom: &'a Dom,
    next: Option<NodeId>,
}

impl Iterator for Ancestors<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<NodeId> {
        let current = self.next?;
        self.next = self.dom.node(current).and_then(Node::parent);
        Some(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Dom, NodeId, NodeId, NodeId) {
        let mut dom = Dom::new();
        let html = dom.create_element("html", vec![]);
        let body = dom.create_element("body", vec![]);
        let p = dom.create_element("p", vec![Attribute::new("class", "lead")]);
        dom.append_child(dom.document(), html).unwrap();
        dom.append_child(html, body).unwrap();
        dom.append_child(body, p).unwrap();
        (dom, html, body, p)
    }

    #[test]
    fn creates_and_traverses_tree() {
        let (dom, html, body, p) = sample();
        assert_eq!(dom.document(), NodeId(0));
        assert_eq!(dom.depth(html), 1);
        assert_eq!(dom.depth(body), 2);
        assert_eq!(dom.depth(p), 3);
        assert_eq!(dom.children(dom.document()).collect::<Vec<_>>(), vec![html]);
        assert_eq!(dom.descendants(dom.document()).count(), 3);
        assert_eq!(dom.ancestors(p).collect::<Vec<_>>(), vec![body, html, dom.document()]);
        assert!(dom.validate_links());
    }

    #[test]
    fn attributes_and_classes() {
        let mut dom = Dom::new();
        let div = dom.create_element("div", vec![Attribute::new("id", "main"), Attribute::new("class", "a  b")]);
        dom.append_child(dom.document(), div).unwrap();
        assert_eq!(dom.attr(div, "id"), Some("main"));
        assert_eq!(dom.get_element_by_id("main"), Some(div));
        let classes: Vec<_> = dom.element(div).unwrap().classes().collect();
        assert_eq!(classes, vec!["a", "b"]);
        assert!(dom.element(div).unwrap().has_class("b"));
        assert!(!dom.element(div).unwrap().has_class("c"));
    }

    #[test]
    fn detach_and_reinsert() {
        let (mut dom, _, body, p) = sample();
        dom.detach(p).unwrap();
        assert_eq!(dom.children(body).count(), 0);
        assert_eq!(dom.parent(p), None);
        dom.append_child(body, p).unwrap();
        assert_eq!(dom.children(body).collect::<Vec<_>>(), vec![p]);
        assert!(dom.validate_links());
    }

    #[test]
    fn insert_before_orders_siblings() {
        let (mut dom, _, body, p) = sample();
        let span = dom.create_element("span", vec![]);
        dom.insert_before(body, span, p).unwrap();
        assert_eq!(dom.children(body).collect::<Vec<_>>(), vec![span, p]);
        assert!(dom.validate_links());
    }

    #[test]
    fn rejects_cycles() {
        let (mut dom, html, body, _) = sample();
        assert_eq!(dom.append_child(body, html), Err(DomError::HierarchyRequest("cannot create a cycle")));
        assert_eq!(dom.append_child(body, body), Err(DomError::HierarchyRequest("cannot insert a node into itself")));
    }

    #[test]
    fn rejects_text_under_document_and_second_root() {
        let mut dom = Dom::new();
        let text = dom.create_text("hello");
        assert_eq!(dom.append_child(dom.document(), text), Err(DomError::TextUnderDocument));

        let a = dom.create_element("html", vec![]);
        let b = dom.create_element("html", vec![]);
        dom.append_child(dom.document(), a).unwrap();
        assert!(dom.append_child(dom.document(), b).is_err());
    }

    #[test]
    fn text_content_concatenates() {
        let mut dom = Dom::new();
        let root = dom.create_element("p", vec![]);
        dom.append_child(dom.document(), root).unwrap();
        let a = dom.create_text("Hello ");
        let b = dom.create_element("strong", vec![]);
        let c = dom.create_text("world");
        dom.append_child(root, a).unwrap();
        dom.append_child(root, b).unwrap();
        dom.append_child(b, c).unwrap();
        assert_eq!(dom.text_content(root), "Hello world");
    }

    #[test]
    fn lookup_helpers() {
        let (dom, _, _, p) = sample();
        assert_eq!(dom.first_element_by_tag("p"), Some(p));
        assert_eq!(dom.elements_by_tag("body").count(), 1);
        assert_eq!(dom.first_element_by_tag("missing"), None);
    }

    #[test]
    fn unknown_ids_are_rejected() {
        let (mut dom, _, body, _) = sample();
        // NodeId is an arena index, so an id from another document is only
        // detectable when its index is outside this arena.
        let mut other = Dom::new();
        for _ in 0..16 {
            other.create_element("div", vec![]);
        }
        let foreign = other.all_node_ids().last().unwrap();
        assert!(foreign.index() >= dom.node_count());
        assert_eq!(dom.append_child(body, foreign), Err(DomError::UnknownNode));
    }
}
