//! Hard resource limits applied to untrusted content.
//!
//! Every parser and the network stack accept a [`ResourceLimits`] and refuse
//! work beyond these bounds instead of allocating until failure. The numbers
//! are deliberately conservative for a 0.2 engine; the policy type in
//! `tigerweb-security` can tighten (never loosen beyond compile-time ceilings)
//! them.

use std::fmt;

/// Which bounded resource was exceeded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitKind {
    DocumentBytes,
    ResponseBytes,
    DomNodes,
    DomDepth,
    AttributesPerElement,
    CssBytes,
    CssRules,
    CssDeclarations,
    SelectorsPerRule,
    LayoutBoxes,
    UrlLength,
    Redirects,
    HeaderBytes,
    HeaderCount,
    TextLines,
    Subresources,
    SubresourceBytes,
    ImagePixels,
    DecodedImageBytes,
}

impl LimitKind {
    pub fn label(self) -> &'static str {
        match self {
            LimitKind::DocumentBytes => "document bytes",
            LimitKind::ResponseBytes => "response bytes",
            LimitKind::DomNodes => "DOM nodes",
            LimitKind::DomDepth => "DOM depth",
            LimitKind::AttributesPerElement => "attributes per element",
            LimitKind::CssBytes => "CSS bytes",
            LimitKind::CssRules => "CSS rules",
            LimitKind::CssDeclarations => "CSS declarations",
            LimitKind::SelectorsPerRule => "selectors per rule",
            LimitKind::LayoutBoxes => "layout boxes",
            LimitKind::UrlLength => "URL length",
            LimitKind::Redirects => "redirects",
            LimitKind::HeaderBytes => "header bytes",
            LimitKind::HeaderCount => "header count",
            LimitKind::TextLines => "text lines",
            LimitKind::Subresources => "subresources",
            LimitKind::SubresourceBytes => "total subresource bytes",
            LimitKind::ImagePixels => "image pixels",
            LimitKind::DecodedImageBytes => "decoded image bytes",
        }
    }
}

/// A structured, non-panicking limit violation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LimitExceeded {
    pub kind: LimitKind,
    pub limit: usize,
    pub observed: usize,
}

impl LimitExceeded {
    pub const fn new(kind: LimitKind, limit: usize, observed: usize) -> Self {
        LimitExceeded { kind, limit, observed }
    }
}

impl fmt::Display for LimitExceeded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} limit exceeded (limit {}, observed {})", self.kind.label(), self.limit, self.observed)
    }
}

impl std::error::Error for LimitExceeded {}

/// Budgets shared by the parsers, layout and network layers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceLimits {
    pub max_document_bytes: usize,
    pub max_response_bytes: usize,
    pub max_dom_nodes: usize,
    pub max_dom_depth: usize,
    pub max_attributes_per_element: usize,
    pub max_css_bytes: usize,
    pub max_css_rules: usize,
    pub max_css_declarations: usize,
    pub max_selectors_per_rule: usize,
    pub max_layout_boxes: usize,
    pub max_url_length: usize,
    pub max_redirects: usize,
    pub max_header_bytes: usize,
    pub max_header_count: usize,
    pub max_text_lines: usize,
    pub max_subresources: usize,
    pub max_total_subresource_bytes: usize,
    pub max_image_pixels: usize,
    pub max_decoded_image_bytes: usize,
    pub connect_timeout_ms: u64,
    pub read_timeout_ms: u64,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        ResourceLimits {
            max_document_bytes: 4 * 1024 * 1024,
            max_response_bytes: 8 * 1024 * 1024,
            max_dom_nodes: 100_000,
            max_dom_depth: 256,
            max_attributes_per_element: 256,
            max_css_bytes: 2 * 1024 * 1024,
            max_css_rules: 10_000,
            max_css_declarations: 100_000,
            max_selectors_per_rule: 64,
            max_layout_boxes: 200_000,
            max_url_length: 8 * 1024,
            max_redirects: 10,
            max_header_bytes: 64 * 1024,
            max_header_count: 100,
            max_text_lines: 100_000,
            max_subresources: 128,
            max_total_subresource_bytes: 32 * 1024 * 1024,
            max_image_pixels: 4 * 1024 * 1024,
            max_decoded_image_bytes: 64 * 1024 * 1024,
            connect_timeout_ms: 10_000,
            read_timeout_ms: 15_000,
        }
    }
}

impl ResourceLimits {
    /// Limits suitable for hostile public content (the default).
    pub fn strict() -> Self {
        Self::default()
    }

    /// Small limits used by parser fuzz-style tests.
    pub fn tiny_for_tests() -> Self {
        ResourceLimits {
            max_document_bytes: 1024,
            max_response_bytes: 1024,
            max_dom_nodes: 32,
            max_dom_depth: 8,
            max_attributes_per_element: 4,
            max_css_bytes: 1024,
            max_css_rules: 16,
            max_css_declarations: 64,
            max_selectors_per_rule: 4,
            max_layout_boxes: 64,
            max_url_length: 128,
            max_redirects: 2,
            max_header_bytes: 512,
            max_header_count: 8,
            max_text_lines: 32,
            max_subresources: 8,
            max_total_subresource_bytes: 2048,
            max_image_pixels: 64,
            max_decoded_image_bytes: 1024,
            connect_timeout_ms: 1_000,
            read_timeout_ms: 1_000,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_limits_are_bounded() {
        let limits = ResourceLimits::strict();
        assert!(limits.max_document_bytes <= 16 * 1024 * 1024);
        assert!(limits.max_dom_depth <= 512);
        assert!(limits.max_redirects <= 20);
        assert!(limits.max_url_length <= 16 * 1024);
    }

    #[test]
    fn error_message_names_the_limit() {
        let err = LimitExceeded::new(LimitKind::DomDepth, 8, 9);
        let msg = err.to_string();
        assert!(msg.contains("DOM depth"));
        assert!(msg.contains('8'));
        assert!(msg.contains('9'));
    }
}
