//! Block flow and inline text layout.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use tigerweb_core::{CssPx, Edges, ImageData, LimitExceeded, LimitKind, Rect, ResourceLimits, TextMeasurer, Viewport};
use tigerweb_css::{ComputedStyle, Display, Length, StyledDocument, ROOT_FONT_SIZE};
use tigerweb_dom::{Dom, NodeId, NodeKind};

use crate::tree::{LayoutId, LayoutKind, LayoutNode, LayoutTree, TextLine};

/// Fatal layout failure (resource limits).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayoutError {
    Limit(LimitExceeded),
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LayoutError::Limit(err) => write!(f, "layout limit: {err}"),
        }
    }
}

impl std::error::Error for LayoutError {}

impl From<LimitExceeded> for LayoutError {
    fn from(value: LimitExceeded) -> Self {
        LayoutError::Limit(value)
    }
}

/// Lay out a document into a viewport.
pub fn layout_document(
    dom: &Dom,
    styles: &StyledDocument,
    viewport: Viewport,
    measurer: &dyn TextMeasurer,
    limits: &ResourceLimits,
) -> Result<LayoutTree, LayoutError> {
    let images = HashMap::new();
    layout_document_with_images(dom, styles, &images, viewport, measurer, limits)
}

/// Lay out a document with decoded images available for `<img>` elements.
pub fn layout_document_with_images(
    dom: &Dom,
    styles: &StyledDocument,
    images: &HashMap<NodeId, Arc<ImageData>>,
    viewport: Viewport,
    measurer: &dyn TextMeasurer,
    limits: &ResourceLimits,
) -> Result<LayoutTree, LayoutError> {
    let layouter = Layouter { dom, styles, images, measurer, limits, tree: LayoutTree::new(viewport), line_count: 0 };
    layouter.run(viewport)
}

struct Metrics {
    margin: Edges,
    padding: Edges,
    content_width: CssPx,
    fixed_height: Option<CssPx>,
}

impl Metrics {
    fn compute(style: &ComputedStyle, containing_width: CssPx) -> Metrics {
        let font_size = style.font_size;
        let padding = Edges::new(
            resolve(style.padding.top, containing_width, font_size),
            resolve(style.padding.right, containing_width, font_size),
            resolve(style.padding.bottom, containing_width, font_size),
            resolve(style.padding.left, containing_width, font_size),
        );
        let specified = style.width.resolve(containing_width, font_size, ROOT_FONT_SIZE);
        let left_auto = matches!(style.margin.left, Some(Length::Auto));
        let right_auto = matches!(style.margin.right, Some(Length::Auto));
        let mut margin_left = resolve(style.margin.left, containing_width, font_size);
        let mut margin_right = resolve(style.margin.right, containing_width, font_size);
        let margin_top = resolve(style.margin.top, containing_width, font_size);
        let margin_bottom = resolve(style.margin.bottom, containing_width, font_size);
        let mut content_width = specified.unwrap_or(0.0);

        if specified.is_none() {
            content_width = (containing_width - padding.horizontal() - margin_left - margin_right).max(0.0);
        } else {
            let free = containing_width - padding.horizontal() - content_width;
            if left_auto && right_auto {
                if free > 0.0 {
                    margin_left += free / 2.0;
                    margin_right += free / 2.0;
                }
            } else if left_auto {
                margin_left += free.max(0.0);
            } else if right_auto {
                margin_right += free.max(0.0);
            }
        }

        // Percentage heights in normal flow have an indefinite containing
        // block; treat them as auto rather than inventing a basis.
        let fixed_height = match style.height {
            Length::Percent(_) => None,
            other => other.resolve(containing_width, font_size, ROOT_FONT_SIZE),
        };

        Metrics {
            margin: Edges::new(margin_top, margin_right, margin_bottom, margin_left),
            padding,
            content_width: content_width.max(0.0),
            fixed_height: fixed_height.map(|height| height.max(0.0)),
        }
    }

    /// Metrics for a replaced element. Auto width/height use the image's
    /// intrinsic size; an explicit width with auto height preserves aspect
    /// ratio, as CSS 2.1 specifies for replaced elements.
    fn for_image(style: &ComputedStyle, containing_width: CssPx, image: &ImageData) -> Metrics {
        let font_size = style.font_size;
        let padding = Edges::new(
            resolve(style.padding.top, containing_width, font_size),
            resolve(style.padding.right, containing_width, font_size),
            resolve(style.padding.bottom, containing_width, font_size),
            resolve(style.padding.left, containing_width, font_size),
        );
        let margin_top = resolve(style.margin.top, containing_width, font_size);
        let margin_right = resolve(style.margin.right, containing_width, font_size);
        let margin_bottom = resolve(style.margin.bottom, containing_width, font_size);
        let margin_left = resolve(style.margin.left, containing_width, font_size);

        let intrinsic_width = image.width() as CssPx;
        let intrinsic_height = image.height() as CssPx;
        let specified_width = style.width.resolve(containing_width, font_size, ROOT_FONT_SIZE);
        // Normal-flow containing-block heights are indefinite in this subset,
        // so percentage heights are treated as auto for replaced boxes too.
        let specified_height = match style.height {
            Length::Percent(_) => None,
            other => other.resolve(containing_width, font_size, ROOT_FONT_SIZE),
        };
        let content_width = specified_width.unwrap_or(intrinsic_width).max(0.0);
        let content_height = match specified_height {
            Some(height) => height.max(0.0),
            None if specified_width.is_some() && intrinsic_width > 0.0 => intrinsic_height * content_width / intrinsic_width,
            None => intrinsic_height,
        };

        Metrics {
            margin: Edges::new(margin_top, margin_right, margin_bottom, margin_left),
            padding,
            content_width,
            fixed_height: Some(content_height.max(0.0)),
        }
    }

    fn border_width(&self) -> CssPx {
        self.content_width + self.padding.horizontal()
    }

    fn border_height(&self, content_height: CssPx) -> CssPx {
        content_height + self.padding.vertical()
    }
}

fn resolve(length: Option<Length>, basis: CssPx, font_size: CssPx) -> CssPx {
    length.and_then(|length| length.resolve(basis, font_size, ROOT_FONT_SIZE)).unwrap_or(0.0)
}

fn collapse_margins(previous: CssPx, next: CssPx) -> CssPx {
    if previous >= 0.0 && next >= 0.0 {
        previous.max(next)
    } else if previous < 0.0 && next < 0.0 {
        previous.min(next)
    } else {
        previous + next
    }
}

struct Layouter<'a> {
    dom: &'a Dom,
    styles: &'a StyledDocument,
    images: &'a HashMap<NodeId, Arc<ImageData>>,
    measurer: &'a dyn TextMeasurer,
    limits: &'a ResourceLimits,
    tree: LayoutTree,
    line_count: usize,
}

impl<'a> Layouter<'a> {
    fn run(mut self, viewport: Viewport) -> Result<LayoutTree, LayoutError> {
        let Some(html) = self.dom.first_element_by_tag("html") else {
            self.tree.set_document_height(0.0);
            return Ok(self.tree);
        };
        let Some(style) = self.styles.style(html).copied() else {
            self.tree.set_document_height(0.0);
            return Ok(self.tree);
        };
        if !style.display.generates_box() {
            self.tree.set_document_height(0.0);
            return Ok(self.tree);
        }

        let metrics = Metrics::compute(&style, viewport.width);
        let border_x = metrics.margin.left;
        let border_y = metrics.margin.top;
        let root = self.layout_block(html, border_x, border_y, &metrics, &style)?;
        let document_height = self.tree.node(root).map(|node| node.rect.bottom() + metrics.margin.bottom).unwrap_or(0.0);
        self.tree.set_root(root);
        self.tree.set_document_height(document_height);
        Ok(self.tree)
    }

    fn layout_block(
        &mut self,
        node: NodeId,
        border_x: CssPx,
        border_y: CssPx,
        metrics: &Metrics,
        style: &ComputedStyle,
    ) -> Result<LayoutId, LayoutError> {
        let content_x = border_x + metrics.padding.left;
        let content_y = border_y + metrics.padding.top;
        let (children, flowed_height) = self.layout_children(node, content_x, content_y, metrics.content_width, style)?;
        let content_height = metrics.fixed_height.unwrap_or(flowed_height);
        let rect = Rect::new(border_x, border_y, metrics.border_width(), metrics.border_height(content_height));
        let content = Rect::new(content_x, content_y, metrics.content_width, content_height);

        self.push_node(LayoutNode {
            node: Some(node),
            kind: LayoutKind::Block,
            rect,
            content,
            font_size: style.font_size,
            color: style.color,
            background: style.background_color,
            decoration: style.text_decoration,
            padding: metrics.padding,
            children,
        })
    }

    fn layout_image(
        &mut self,
        node: NodeId,
        border_x: CssPx,
        border_y: CssPx,
        metrics: &Metrics,
        style: &ComputedStyle,
        image: Arc<ImageData>,
    ) -> Result<LayoutId, LayoutError> {
        let content_x = border_x + metrics.padding.left;
        let content_y = border_y + metrics.padding.top;
        let content_height = metrics.fixed_height.unwrap_or(image.height() as CssPx);
        let rect = Rect::new(border_x, border_y, metrics.border_width(), metrics.border_height(content_height));
        let content = Rect::new(content_x, content_y, metrics.content_width, content_height);
        self.push_node(LayoutNode {
            node: Some(node),
            kind: LayoutKind::Image { image },
            rect,
            content,
            font_size: style.font_size,
            color: style.color,
            background: style.background_color,
            decoration: style.text_decoration,
            padding: metrics.padding,
            children: Vec::new(),
        })
    }

    fn layout_children(
        &mut self,
        parent: NodeId,
        content_x: CssPx,
        content_y: CssPx,
        content_width: CssPx,
        parent_style: &ComputedStyle,
    ) -> Result<(Vec<LayoutId>, CssPx), LayoutError> {
        let child_ids: Vec<NodeId> = self.dom.children(parent).collect();
        let mut out = Vec::new();
        let mut index = 0usize;
        let mut cursor = content_y;
        let mut previous_margin: CssPx = 0.0;
        let mut first_block = true;

        while index < child_ids.len() {
            let child = child_ids[index];

            if let Some(image) = self.images.get(&child).cloned() {
                index += 1;
                let Some(style) = self.styles.style(child).copied() else {
                    continue;
                };
                if !style.display.generates_box() {
                    continue;
                }
                let metrics = Metrics::for_image(&style, content_width, &image);
                let gap = if first_block { metrics.margin.top } else { collapse_margins(previous_margin, metrics.margin.top) };
                let border_y = cursor + gap;
                let border_x = content_x + metrics.margin.left;
                let child_id = self.layout_image(child, border_x, border_y, &metrics, &style, image)?;
                out.push(child_id);
                let border_height = self.tree.node(child_id).map(|node| node.rect.height).unwrap_or(0.0);
                cursor = border_y + border_height;
                previous_margin = metrics.margin.bottom;
                first_block = false;
                continue;
            }

            if self.is_inline_level(child) {
                let mut group = Vec::new();
                while index < child_ids.len() && self.is_inline_level(child_ids[index]) {
                    group.push(child_ids[index]);
                    index += 1;
                }
                let base_line = self.measurer.line_height(parent_style.font_size);
                let mut flow = InlineFlow::new(content_x, content_width, cursor, base_line.max(1.0));
                for inline_node in group {
                    self.flow_inline_node(inline_node, &mut flow, parent_style, &mut out)?;
                }
                cursor = flow.finish();
                previous_margin = 0.0;
                first_block = false;
                continue;
            }

            index += 1;
            let Some(style) = self.styles.style(child).copied() else {
                continue;
            };
            if !style.display.generates_box() {
                continue;
            }
            if matches!(style.display, Display::Inline) {
                let base_line = self.measurer.line_height(parent_style.font_size);
                let mut flow = InlineFlow::new(content_x, content_width, cursor, base_line.max(1.0));
                self.flow_inline_node(child, &mut flow, parent_style, &mut out)?;
                cursor = flow.finish();
                previous_margin = 0.0;
                first_block = false;
                continue;
            }

            let metrics = Metrics::compute(&style, content_width);
            let gap = if first_block { metrics.margin.top } else { collapse_margins(previous_margin, metrics.margin.top) };
            let border_y = cursor + gap;
            let border_x = content_x + metrics.margin.left;
            let child_id = self.layout_block(child, border_x, border_y, &metrics, &style)?;
            out.push(child_id);
            let border_height = self.tree.node(child_id).map(|node| node.rect.height).unwrap_or(0.0);
            cursor = border_y + border_height;
            previous_margin = metrics.margin.bottom;
            first_block = false;
        }

        Ok((out, (cursor - content_y).max(0.0)))
    }

    fn flow_inline_node(
        &mut self,
        node: NodeId,
        flow: &mut InlineFlow,
        inherited: &ComputedStyle,
        out: &mut Vec<LayoutId>,
    ) -> Result<(), LayoutError> {
        match self.dom.kind(node) {
            Some(NodeKind::Text(text)) => self.flow_text(node, text, inherited, flow, out),
            Some(NodeKind::Element(_)) => {
                let style = self.styles.style(node).copied().unwrap_or(*inherited);
                if !style.display.generates_box() {
                    return Ok(());
                }
                let children: Vec<NodeId> = self.dom.children(node).collect();
                for child in children {
                    self.flow_inline_node(child, flow, &style, out)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn flow_text(
        &mut self,
        node: NodeId,
        text: &str,
        style: &ComputedStyle,
        flow: &mut InlineFlow,
        out: &mut Vec<LayoutId>,
    ) -> Result<(), LayoutError> {
        let font_size = style.font_size;
        let line_height = self.measurer.line_height(font_size).max(1.0);
        flow.bump_line_height(line_height);

        let mut lines: Vec<TextLine> = Vec::new();
        let mut current = String::new();
        let mut line_x = flow.x;
        let mut has_content = false;
        let right = flow.content_x + flow.content_width;
        let mut byte_index = 0usize;

        while byte_index < text.len() {
            let ch = match text[byte_index..].chars().next() {
                Some(ch) => ch,
                None => break,
            };

            // Normal HTML whitespace (including source indentation and
            // newlines) collapses to a single space and is dropped at the
            // start of a line. `<pre>` is not supported yet.
            if is_collapsible_whitespace(ch) {
                while byte_index < text.len() {
                    let next = text[byte_index..].chars().next().unwrap_or(' ');
                    if is_collapsible_whitespace(next) {
                        byte_index += next.len_utf8();
                    } else {
                        break;
                    }
                }
                if flow.x <= flow.content_x || flow.last_was_space {
                    continue;
                }
                let width = self.measure(" ", font_size);
                if flow.x + width <= right {
                    current.push(' ');
                    flow.x += width;
                    flow.last_was_space = true;
                }
                continue;
            }

            let start = byte_index;
            while byte_index < text.len() {
                let next = text[byte_index..].chars().next().unwrap_or(' ');
                if next == ' ' || next == '\t' || next == '\n' {
                    break;
                }
                byte_index += next.len_utf8();
            }
            let word = &text[start..byte_index];
            let width = self.measure(word, font_size);
            if (has_content || flow.has_content) && flow.x + width > right && width <= flow.content_width {
                self.finish_line(&mut lines, &mut current, line_x, flow.line_top, line_height, font_size)?;
                flow.newline(line_height);
                line_x = flow.content_x;
            }
            current.push_str(word);
            flow.x += width;
            has_content = true;
            flow.has_content = true;
            flow.last_was_space = false;
        }

        self.finish_line(&mut lines, &mut current, line_x, flow.line_top, line_height, font_size)?;

        if lines.is_empty() {
            return Ok(());
        }
        let rect = bounding_rect(&lines);
        let id = self.push_node(LayoutNode {
            node: Some(node),
            kind: LayoutKind::Text { lines },
            rect,
            content: rect,
            font_size,
            color: style.color,
            background: tigerweb_core::Color::TRANSPARENT,
            decoration: style.text_decoration,
            padding: Edges::ZERO,
            children: Vec::new(),
        })?;
        out.push(id);
        Ok(())
    }

    fn finish_line(
        &mut self,
        lines: &mut Vec<TextLine>,
        current: &mut String,
        line_x: CssPx,
        line_y: CssPx,
        line_height: CssPx,
        font_size: f32,
    ) -> Result<(), LayoutError> {
        let trimmed = current.trim_end();
        let width = self.measure(trimmed, font_size);
        if !trimmed.is_empty() {
            self.line_count += 1;
            if self.line_count > self.limits.max_text_lines {
                return Err(LayoutError::Limit(LimitExceeded::new(LimitKind::TextLines, self.limits.max_text_lines, self.line_count)));
            }
            lines.push(TextLine { text: trimmed.to_string(), rect: Rect::new(line_x, line_y, width, line_height) });
        }
        current.clear();
        Ok(())
    }

    fn measure(&self, text: &str, font_size: f32) -> CssPx {
        let width: CssPx = text.chars().map(|ch| self.measurer.advance(ch, font_size).max(0.0)).sum();
        if width.is_finite() {
            width
        } else {
            0.0
        }
    }

    fn is_inline_level(&self, node: NodeId) -> bool {
        if matches!(self.dom.kind(node), Some(NodeKind::Text(_))) {
            return true;
        }
        match self.styles.style(node) {
            Some(style) => style.display.is_inline_level() && !matches!(style.display, Display::Block),
            None => false,
        }
    }

    fn push_node(&mut self, node: LayoutNode) -> Result<LayoutId, LayoutError> {
        if self.tree.len() >= self.limits.max_layout_boxes {
            return Err(LayoutError::Limit(LimitExceeded::new(LimitKind::LayoutBoxes, self.limits.max_layout_boxes, self.tree.len() + 1)));
        }
        self.tree.push(node)
    }
}

fn is_collapsible_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{0c}')
}

fn bounding_rect(lines: &[TextLine]) -> Rect {
    let mut rect = lines[0].rect;
    for line in &lines[1..] {
        let right = rect.right().max(line.rect.right());
        let bottom = rect.bottom().max(line.rect.bottom());
        rect = Rect::new(rect.x, rect.y, right - rect.x, bottom - rect.y);
    }
    rect
}

/// Mutable inline formatting state.
struct InlineFlow {
    content_x: CssPx,
    content_width: CssPx,
    x: CssPx,
    line_top: CssPx,
    line_height: CssPx,
    has_content: bool,
    last_was_space: bool,
}

impl InlineFlow {
    fn new(content_x: CssPx, content_width: CssPx, line_top: CssPx, line_height: CssPx) -> InlineFlow {
        InlineFlow { content_x, content_width, x: content_x, line_top, line_height, has_content: false, last_was_space: false }
    }

    fn bump_line_height(&mut self, height: CssPx) {
        self.line_height = self.line_height.max(height);
    }

    fn newline(&mut self, line_height: CssPx) {
        self.line_top += self.line_height.max(line_height);
        self.x = self.content_x;
        self.has_content = false;
        self.last_was_space = false;
    }

    fn finish(&self) -> CssPx {
        if self.has_content {
            self.line_top + self.line_height
        } else {
            self.line_top
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tigerweb_core::{ResourceLimits, TextMeasurer, Viewport};
    use tigerweb_css::{parse_stylesheet, resolve_styles};
    use tigerweb_html::parse_html;

    /// Deterministic 8px-at-16px font with a 1.25 line-height.
    struct TestFont;

    impl TextMeasurer for TestFont {
        fn advance(&self, _ch: char, font_size: f32) -> f32 {
            font_size / 2.0
        }

        fn line_height(&self, font_size: f32) -> f32 {
            font_size * 1.25
        }

        fn ascent(&self, font_size: f32) -> f32 {
            font_size
        }
    }

    // Lay out and return the parsed DOM alongside the tree.
    struct Fixture {
        dom: Dom,
        tree: LayoutTree,
    }

    fn fixture(html: &str, css: &str, width: f32, height: f32) -> Fixture {
        let limits = ResourceLimits::default();
        let parsed = parse_html(html, &limits).expect("html");
        let sheet = parse_stylesheet(css, &limits).expect("css");
        let styles = resolve_styles(&parsed.dom, &[&sheet], &limits).expect("styles");
        let tree = layout_document(&parsed.dom, &styles, Viewport::new(width, height), &TestFont, &limits).expect("layout");
        Fixture { dom: parsed.dom, tree }
    }

    impl Fixture {
        fn find(&self, tag: &str) -> &LayoutNode {
            let dom_id = self.dom.first_element_by_tag(tag).expect("dom element");
            self.tree
                .iter()
                .find(|(_, node)| node.node == Some(dom_id))
                .map(|(_, node)| node)
                .unwrap_or_else(|| panic!("no layout node for <{tag}>"))
        }

        fn nodes_with_tag(&self, tag: &str) -> Vec<&LayoutNode> {
            self.dom
                .elements_by_tag(tag)
                .filter_map(|dom_id| self.tree.iter().find(|(_, node)| node.node == Some(dom_id)).map(|(_, node)| node))
                .collect()
        }
    }

    #[test]
    fn body_fills_viewport_minus_ua_margin() {
        let f = fixture("<body><p>x</p></body>", "", 800.0, 600.0);
        let html = f.find("html");
        assert_eq!(html.rect, Rect::new(0.0, 0.0, 800.0, html.rect.height));
        let body = f.find("body");
        assert_eq!(body.rect.x, 8.0);
        assert_eq!(body.rect.y, 8.0);
        assert_eq!(body.rect.width, 784.0);
    }

    #[test]
    fn padding_and_margins_are_applied() {
        let f = fixture("<body><div id=\"x\" style=\"width: 100px; padding: 10px; margin-left: 5px;\">text</div></body>", "", 800.0, 600.0);
        let div = f.find("div");
        assert_eq!(div.rect.x, 13.0); // body content x (8) + margin 5
        assert_eq!(div.content.x, 23.0);
        assert_eq!(div.rect.width, 120.0);
        assert_eq!(div.content.width, 100.0);
        assert_eq!(div.rect.y, 8.0); // body content y; no top margin is set
    }

    #[test]
    fn auto_width_fills_content_box() {
        let f = fixture("<body><div style=\"padding: 10px\"><div style=\"height: 20px\"></div></div></body>", "", 500.0, 400.0);
        let divs = f.nodes_with_tag("div");
        assert_eq!(divs.len(), 2);
        let outer = divs[0];
        let inner = divs[1];
        assert_eq!(f.find("body").content.width, 484.0);
        // Auto width fills the containing block minus this box's padding.
        assert_eq!(outer.rect.width, 484.0);
        assert_eq!(outer.content.width, 464.0);
        assert_eq!(inner.rect.x, outer.content.x);
        assert_eq!(inner.rect.width, outer.content.width);
        assert_eq!(inner.rect.y, outer.content.y);
    }

    #[test]
    fn sibling_margins_collapse() {
        let f = fixture(
            "<body><div style=\"height: 20px; margin-bottom: 10px\"></div><div style=\"height: 30px; margin-top: 25px\"></div></body>",
            "",
            400.0,
            600.0,
        );
        let divs = f.nodes_with_tag("div");
        assert_eq!(divs.len(), 2);
        assert_eq!(divs[0].rect.y, 8.0);
        assert_eq!(divs[0].rect.height, 20.0);
        // Adjacent margins collapse to the larger of 10px and 25px.
        assert_eq!(divs[1].rect.y, 8.0 + 20.0 + 25.0);
    }

    #[test]
    fn text_wraps_by_measured_advance() {
        // 8px per char at 16px, content width 80 => 10 chars per line.
        let f = fixture("<body><div style=\"width: 80px\">abcdefghij klmno</div></body>", "", 400.0, 400.0);
        let text_node = f
            .tree
            .iter()
            .find_map(|(_, node)| match &node.kind {
                LayoutKind::Text { lines } => Some((node.rect, lines.clone())),
                _ => None,
            })
            .expect("text box");
        assert_eq!(text_node.1.len(), 2);
        assert_eq!(text_node.1[0].text, "abcdefghij");
        assert_eq!(text_node.1[1].text, "klmno");
        assert_eq!(text_node.1[0].rect.height, 20.0);
    }

    #[test]
    fn nested_blocks_stack_vertically() {
        let f =
            fixture("<body><div style=\"height: 10px\"></div><div style=\"height: 10px; padding: 5px\"></div></body>", "", 400.0, 400.0);
        let divs = f.nodes_with_tag("div");
        assert_eq!(divs.len(), 2);
        assert_eq!(divs[0].rect.y, 8.0);
        assert_eq!(divs[0].rect.height, 10.0);
        assert_eq!(divs[1].rect.y, 18.0);
        assert_eq!(divs[1].rect.height, 20.0);
        assert_eq!(divs[1].content.height, 10.0);
    }

    #[test]
    fn display_none_is_skipped() {
        let f = fixture("<body><div style=\"display: none; height: 100px\"></div><p>x</p></body>", "", 400.0, 400.0);
        let hidden = f.dom.first_element_by_tag("div").unwrap();
        assert!(f.tree.iter().all(|(_, node)| node.node != Some(hidden)));
        assert!(f.tree.iter().any(|(_, node)| matches!(node.kind, LayoutKind::Text { .. })));
    }

    #[test]
    fn headings_use_larger_font_sizes() {
        let f = fixture("<body><h1>Title</h1></body>", "", 400.0, 400.0);
        let h1 = f.find("h1");
        assert_eq!(h1.font_size, 32.0);
        let text = f
            .tree
            .iter()
            .find_map(|(_, node)| match &node.kind {
                LayoutKind::Text { lines } => Some(lines.clone()),
                _ => None,
            })
            .unwrap();
        assert!(text[0].rect.height >= 40.0);
    }

    #[test]
    fn document_height_and_scrolling() {
        let f = fixture("<body><div style=\"height: 1000px\"></div></body>", "", 400.0, 300.0);
        assert!(f.tree.document_height() >= 1000.0);
        assert!(f.tree.max_scroll_y() >= 700.0);
        let mut scroll = crate::ScrollState::default();
        scroll.scroll_by(5000.0, &f.tree);
        assert_eq!(scroll.offset_y, f.tree.max_scroll_y());
    }

    #[test]
    fn layout_box_limit_is_enforced() {
        let mut limits = ResourceLimits::tiny_for_tests();
        limits.max_layout_boxes = 4;
        let parsed = parse_html("<body><div><div><div><div>x</div></div></div></div></body>", &limits).expect("html");
        let styles = resolve_styles(&parsed.dom, &[], &limits).expect("styles");
        let result = layout_document(&parsed.dom, &styles, Viewport::new(400.0, 300.0), &TestFont, &limits);
        assert!(matches!(result, Err(LayoutError::Limit(_))));
    }
}
