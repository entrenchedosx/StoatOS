//! Layout tree representation and scrolling.

use std::sync::Arc;

use tigerweb_core::{Color, Edges, ImageData, Point, Rect, Size, Viewport};
use tigerweb_dom::NodeId;

use crate::LayoutError;

/// An index into a [`LayoutTree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LayoutId(u32);

impl LayoutId {
    pub fn index(self) -> usize {
        self.0 as usize
    }

    pub fn as_u32(self) -> u32 {
        self.0
    }
}

/// A line of laid-out text.
#[derive(Clone, Debug, PartialEq)]
pub struct TextLine {
    /// Visible text on this line (trailing whitespace trimmed).
    pub text: String,
    /// Line box in document coordinates. The baseline is `y + ascent`.
    pub rect: Rect,
}

/// What a layout box represents.
#[derive(Clone, Debug)]
pub enum LayoutKind {
    /// A block box (content + padding; borders are not implemented yet).
    Block,
    /// A text box containing one or more wrapped lines.
    Text { lines: Vec<TextLine> },
    /// A replaced image box.
    Image { image: Arc<ImageData> },
}

/// A layout box.
#[derive(Clone, Debug)]
pub struct LayoutNode {
    /// The originating DOM node (`Some` for elements and text nodes).
    pub node: Option<NodeId>,
    pub kind: LayoutKind,
    /// Border box: content plus padding. Box backgrounds paint here.
    pub rect: Rect,
    /// Content box (inside padding).
    pub content: Rect,
    pub font_size: f32,
    pub color: Color,
    pub background: Color,
    pub decoration: tigerweb_css::TextDecoration,
    pub padding: Edges,
    pub children: Vec<LayoutId>,
}

/// A layout box and the exact painted rectangle under a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutHit {
    pub layout: LayoutId,
    pub node: Option<NodeId>,
    /// The matched rectangle in document coordinates. For text this is the
    /// individual line box, not the union of all lines in the text box.
    pub rect: Rect,
}

/// The laid-out document.
#[derive(Clone, Debug)]
pub struct LayoutTree {
    nodes: Vec<LayoutNode>,
    root: Option<LayoutId>,
    viewport: Viewport,
    document_height: f32,
}

impl LayoutTree {
    pub(crate) fn new(viewport: Viewport) -> Self {
        LayoutTree { nodes: Vec::new(), root: None, viewport, document_height: 0.0 }
    }

    pub fn root(&self) -> Option<LayoutId> {
        self.root
    }

    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    pub fn node(&self, id: LayoutId) -> Option<&LayoutNode> {
        self.nodes.get(id.index())
    }

    pub fn node_mut(&mut self, id: LayoutId) -> Option<&mut LayoutNode> {
        self.nodes.get_mut(id.index())
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (LayoutId, &LayoutNode)> {
        self.nodes.iter().enumerate().map(|(index, node)| (LayoutId(index as u32), node))
    }

    /// Height of the laid-out content in CSS pixels (excludes viewport slack).
    pub fn document_height(&self) -> f32 {
        self.document_height
    }

    pub fn document_size(&self) -> Size {
        Size::new(self.viewport.width, self.document_height)
    }

    pub fn max_scroll_y(&self) -> f32 {
        (self.document_height - self.viewport.height).max(0.0)
    }

    /// Find the most specific painted box under a document-space point.
    ///
    /// Text uses per-line geometry, which is essential for wrapped links. Text
    /// wins over its containing block; otherwise the smallest containing box
    /// wins (images over their parents, and deep blocks over ancestors).
    pub fn hit_test(&self, point: Point) -> Option<LayoutHit> {
        if !point.x.is_finite() || !point.y.is_finite() {
            return None;
        }
        let mut text_hit = None;
        let mut box_hit: Option<(LayoutHit, f32, bool)> = None;
        for (index, node) in self.nodes.iter().enumerate() {
            match &node.kind {
                LayoutKind::Text { lines } => {
                    if let Some(line) = lines.iter().rev().find(|line| line.rect.contains_point(point)) {
                        text_hit = Some(LayoutHit { layout: LayoutId(index as u32), node: node.node, rect: line.rect });
                    }
                }
                LayoutKind::Block | LayoutKind::Image { .. } => {
                    if node.rect.contains_point(point) {
                        let area = node.rect.width.max(0.0) * node.rect.height.max(0.0);
                        let is_block = matches!(node.kind, LayoutKind::Block);
                        let replace = box_hit
                            .as_ref()
                            .map(|(_, best_area, best_is_block)| area < *best_area || (area == *best_area && !is_block && *best_is_block))
                            .unwrap_or(true);
                        if replace {
                            box_hit =
                                Some((LayoutHit { layout: LayoutId(index as u32), node: node.node, rect: node.rect }, area, is_block));
                        }
                    }
                }
            }
        }
        text_hit.or_else(|| box_hit.map(|(hit, _, _)| hit))
    }

    pub(crate) fn push(&mut self, node: LayoutNode) -> Result<LayoutId, LayoutError> {
        let id = LayoutId(self.nodes.len() as u32);
        self.nodes.push(node);
        Ok(id)
    }

    pub(crate) fn set_root(&mut self, root: LayoutId) {
        self.root = Some(root);
    }

    pub(crate) fn set_document_height(&mut self, height: f32) {
        self.document_height = height.max(0.0);
    }
}

/// Vertical scroll position, clamped to the document.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollState {
    pub offset_y: f32,
}

impl ScrollState {
    pub fn new(offset_y: f32) -> Self {
        ScrollState { offset_y: offset_y.max(0.0) }
    }

    pub fn clamp(&mut self, tree: &LayoutTree) {
        let max = tree.max_scroll_y();
        if !self.offset_y.is_finite() {
            self.offset_y = 0.0;
        }
        self.offset_y = self.offset_y.clamp(0.0, max);
    }

    pub fn scroll_by(&mut self, dy: f32, tree: &LayoutTree) {
        if dy.is_finite() {
            self.offset_y += dy;
        }
        self.clamp(tree);
    }

    pub fn scroll_to(&mut self, offset: f32, tree: &LayoutTree) {
        self.offset_y = offset;
        self.clamp(tree);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree_with_height(height: f32, viewport_height: f32) -> LayoutTree {
        let mut tree = LayoutTree::new(Viewport::new(800.0, viewport_height));
        tree.set_document_height(height);
        tree
    }

    #[test]
    fn scroll_is_clamped() {
        let tree = tree_with_height(2000.0, 600.0);
        let mut scroll = ScrollState::default();
        scroll.scroll_by(100.0, &tree);
        assert_eq!(scroll.offset_y, 100.0);
        scroll.scroll_by(10_000.0, &tree);
        assert_eq!(scroll.offset_y, 1400.0);
        scroll.scroll_by(-100_000.0, &tree);
        assert_eq!(scroll.offset_y, 0.0);
    }

    #[test]
    fn short_documents_do_not_scroll() {
        let tree = tree_with_height(300.0, 600.0);
        assert_eq!(tree.max_scroll_y(), 0.0);
        let mut scroll = ScrollState::new(50.0);
        scroll.clamp(&tree);
        assert_eq!(scroll.offset_y, 0.0);
    }

    #[test]
    fn hit_testing_uses_text_line_boxes_and_topmost_nodes() {
        let mut tree = tree_with_height(500.0, 400.0);
        let lower = tree
            .push(LayoutNode {
                node: None,
                kind: LayoutKind::Block,
                rect: Rect::new(0.0, 0.0, 200.0, 100.0),
                content: Rect::new(0.0, 0.0, 200.0, 100.0),
                font_size: 16.0,
                color: Color::BLACK,
                background: Color::TRANSPARENT,
                decoration: tigerweb_css::TextDecoration::None,
                padding: Edges::ZERO,
                children: Vec::new(),
            })
            .unwrap();
        let upper = tree
            .push(LayoutNode {
                node: None,
                kind: LayoutKind::Text {
                    lines: vec![
                        TextLine { text: "first".into(), rect: Rect::new(10.0, 10.0, 50.0, 20.0) },
                        TextLine { text: "second".into(), rect: Rect::new(10.0, 40.0, 60.0, 20.0) },
                    ],
                },
                rect: Rect::new(10.0, 10.0, 60.0, 50.0),
                content: Rect::new(10.0, 10.0, 60.0, 50.0),
                font_size: 16.0,
                color: Color::BLACK,
                background: Color::TRANSPARENT,
                decoration: tigerweb_css::TextDecoration::None,
                padding: Edges::ZERO,
                children: Vec::new(),
            })
            .unwrap();

        let first_line = tree.hit_test(Point::new(20.0, 15.0)).expect("text line");
        assert_eq!(first_line.layout, upper);
        assert_eq!(first_line.rect, Rect::new(10.0, 10.0, 50.0, 20.0));
        let second_line = tree.hit_test(Point::new(20.0, 50.0)).expect("second line");
        assert_eq!(second_line.rect, Rect::new(10.0, 40.0, 60.0, 20.0));
        let lower_hit = tree.hit_test(Point::new(5.0, 95.0)).expect("lower node");
        assert_eq!(lower_hit.layout, lower);
        assert!(tree.hit_test(Point::new(500.0, 500.0)).is_none());
    }
}
