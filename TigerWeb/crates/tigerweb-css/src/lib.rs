//! # tigerweb-css
//!
//! A deliberately small CSS engine: tokenizer, stylesheet parser, type/class/
//! ID selectors with descendant and child combinators, specificity, cascade and
//! inheritance, and a typed computed style.
//!
//! ## Supported properties
//!
//! `display`, `color`, `background-color`, `font-size`, `width`, `height`,
//! `margin`/`margin-*`, `padding`/`padding-*`, `text-decoration`.
//!
//! ## Not implemented (documented, not silently wrong)
//!
//! * No `@media`, `@supports`, `@import` or other conditional at-rules: they
//!   are skipped. Unconditional style rules are applied regardless of media.
//! * No pseudo-classes/pseudo-elements, attribute selectors or sibling
//!   combinators.
//! * No `inherit`/`initial`/`unset` keywords, `var()`, `calc()` or custom
//!   properties.
//! * No shorthands beyond `margin`/`padding`; `background` and `border` are
//!   ignored.
//! * No CSS animations, transitions, flexbox or grid.
//!
//! The cascade only applies declarations to a typed [`ComputedStyle`]; no
//! later stage re-parses strings.

mod parser;
mod selector;
mod style;
mod tokenizer;
mod values;

pub use parser::{
    parse_declaration_list, parse_stylesheet, user_agent_stylesheet, CssError, Declaration, Diagnostic, Property, StyleRule, Stylesheet,
    Value,
};
pub use selector::{Combinator, CompoundSelector, Selector, SelectorPart, Specificity};
pub use style::{resolve_styles, ComputedStyle, StyledDocument, INITIAL_FONT_SIZE, ROOT_FONT_SIZE};
pub use tokenizer::{Token, Tokenizer};
pub use values::{Display, Length, LengthEdges, TextDecoration};
