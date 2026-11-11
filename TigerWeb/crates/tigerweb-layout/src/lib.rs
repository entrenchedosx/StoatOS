//! # tigerweb-layout
//!
//! Vertical block flow with inline text layout.
//!
//! ## Implemented
//!
//! * Block-level boxes with width auto-fill or fixed widths, margins, padding,
//!   height from content and `display: none`.
//! * Adjacent-sibling vertical margin collapsing.
//! * Inline flow with word wrapping against measured glyph advances, explicit
//!   line breaks and per-line decoration metadata.
//! * Viewport-relative document height and clamped scrolling.
//! * Hard limits on layout boxes and produced text lines.
//!
//! ## Not implemented (0.1)
//!
//! * No parent-child margin collapsing, floats, positioning, flexbox or grid.
//! * No inline-block shrink-to-fit, replaced elements (images) or tables.
//! * No vertical-align/baseline sharing between different font sizes on one
//!   line; line boxes are top-aligned and sized by the largest line height.
//! * Percentage heights resolve as `auto` because containing-block heights are
//!   indefinite in normal flow.
//!
//! Geometry is in CSS pixels with a top-left origin; scrolling is applied by
//! the renderer, not by mutating layout boxes.

mod block;
mod tree;

pub use block::{layout_document, LayoutError};
pub use tree::{LayoutId, LayoutKind, LayoutNode, LayoutTree, ScrollState, TextLine};
