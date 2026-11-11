//! # tigerweb-html
//!
//! A small HTML parser for trusted-enough, untrusted-input browsing.
//!
//! ## What is implemented
//!
//! * An explicit-state tokenizer (data, tag, attribute, quoted/unquoted value,
//!   comment, doctype and raw-text states).
//! * Character references: numeric (decimal/hex) and a curated named set.
//! * A tree builder that creates the implicit `html`/`head`/`body` structure,
//!   inserts void elements correctly, auto-closes `p`, `li`, `dt`/`dd`,
//!   headings, `option` and table sections/cells, and recovers from stray end
//!   tags.
//! * Raw text for `script`/`style` and RCDATA for `title`/`textarea`.
//! * Hard limits on document size, node count, depth and attribute count.
//!
//! ## What is *not* implemented (by design, for 0.2)
//!
//! * No adoption agency algorithm for misnested formatting elements.
//! * No foster parenting, `<template>` content fragments or `<frameset>`.
//! * No full HTML5 tree-construction insertion modes or quirks-mode handling.
//! * No IDNA, SVG/MathML foreign content or scripting.
//!
//! Malformed input is consumed safely; parser defects must never panic. This is
//! a documented subset, not an HTML5-compliant parser.

mod entities;
mod tokenizer;
mod tree_builder;

pub use tokenizer::{Diagnostic, DoctypeToken, State, Token, Tokenizer};
pub use tree_builder::{find_base_href, find_title, parse_html, HtmlDocument, HtmlError};
