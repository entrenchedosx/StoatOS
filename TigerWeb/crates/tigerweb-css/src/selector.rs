//! Type, class and ID selectors with descendant/child combinators.
//!
//! Pseudo-classes, attribute selectors and sibling combinators are rejected at
//! parse time so a selector never silently matches more than the author asked.

use tigerweb_dom::{Dom, NodeId};

use crate::tokenizer::Token;

/// Relationship between two compound selectors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combinator {
    Descendant,
    Child,
}

/// A compound selector such as `div.card#main`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompoundSelector {
    /// Lowercase type selector; `None` means universal (`*`).
    pub tag: Option<String>,
    pub id: Option<String>,
    pub classes: Vec<String>,
}

/// One compound selector plus the combinator that links it to the previous one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectorPart {
    pub combinator: Combinator,
    pub compound: CompoundSelector,
}

/// A complete selector, ordered left-to-right.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selector {
    pub parts: Vec<SelectorPart>,
}

/// Selector specificity `(id, class, type)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Specificity {
    pub ids: u16,
    pub classes: u16,
    pub types: u16,
}

impl Specificity {
    pub fn packed(self) -> u32 {
        ((self.ids as u32) << 20) | ((self.classes as u32) << 10) | self.types as u32
    }
}

impl CompoundSelector {
    pub fn matches(&self, dom: &Dom, element: NodeId) -> bool {
        let Some(element_data) = dom.element(element) else {
            return false;
        };
        if let Some(tag) = &self.tag {
            if !element_data.name.eq_ignore_ascii_case(tag) {
                return false;
            }
        }
        if let Some(id) = &self.id {
            if element_data.attr("id") != Some(id.as_str()) {
                return false;
            }
        }
        if !self.classes.is_empty() {
            let class_attr = match element_data.attr("class") {
                Some(value) => value,
                None => return false,
            };
            for class in &self.classes {
                if !class_attr.split_ascii_whitespace().any(|candidate| candidate == class) {
                    return false;
                }
            }
        }
        true
    }

    fn specificity(&self) -> Specificity {
        Specificity {
            ids: u16::from(self.id.is_some()),
            classes: self.classes.len().min(u16::MAX as usize) as u16,
            types: u16::from(self.tag.is_some()),
        }
    }
}

impl Selector {
    pub fn specificity(&self) -> Specificity {
        let mut out = Specificity::default();
        for part in &self.parts {
            let spec = part.compound.specificity();
            out.ids = out.ids.saturating_add(spec.ids);
            out.classes = out.classes.saturating_add(spec.classes);
            out.types = out.types.saturating_add(spec.types);
        }
        out
    }

    /// Match against a single element using ancestor links from the DOM.
    pub fn matches(&self, dom: &Dom, element: NodeId) -> bool {
        let Some(last) = self.parts.last() else {
            return false;
        };
        if !last.compound.matches(dom, element) {
            return false;
        }
        let mut current = element;
        for index in (1..self.parts.len()).rev() {
            let combinator = self.parts[index].combinator;
            let previous = &self.parts[index - 1].compound;
            match combinator {
                Combinator::Child => {
                    let Some(parent) = dom.parent(current) else {
                        return false;
                    };
                    if !previous.matches(dom, parent) {
                        return false;
                    }
                    current = parent;
                }
                Combinator::Descendant => {
                    let mut ancestor = dom.parent(current);
                    let mut found = None;
                    while let Some(candidate) = ancestor {
                        if previous.matches(dom, candidate) {
                            found = Some(candidate);
                            break;
                        }
                        ancestor = dom.parent(candidate);
                    }
                    match found {
                        Some(matched) => current = matched,
                        None => return false,
                    }
                }
            }
        }
        true
    }
}

/// Parse a comma-separated selector list. Invalid selectors are dropped.
pub fn parse_selector_list(tokens: &[Token]) -> Vec<Selector> {
    let mut out = Vec::new();
    for group in split_groups(tokens) {
        if let Some(selector) = parse_selector(group) {
            out.push(selector);
        }
    }
    out
}

fn split_groups(tokens: &[Token]) -> Vec<&[Token]> {
    let mut groups = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    for (idx, token) in tokens.iter().enumerate() {
        match token {
            Token::Function(_) | Token::LParen => depth += 1,
            Token::RParen => depth = depth.saturating_sub(1),
            Token::Comma if depth == 0 => {
                groups.push(&tokens[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    groups.push(&tokens[start..]);
    groups
}

fn skip_whitespace(tokens: &[Token], idx: &mut usize) -> bool {
    let mut had = false;
    while matches!(tokens.get(*idx), Some(Token::Whitespace)) {
        *idx += 1;
        had = true;
    }
    had
}

fn parse_selector(tokens: &[Token]) -> Option<Selector> {
    let mut idx = 0usize;
    skip_whitespace(tokens, &mut idx);
    if idx >= tokens.len() {
        return None;
    }
    let first = parse_compound(tokens, &mut idx)?;
    let mut parts = vec![SelectorPart { combinator: Combinator::Descendant, compound: first }];
    loop {
        let had_whitespace = skip_whitespace(tokens, &mut idx);
        if idx >= tokens.len() {
            break;
        }
        match tokens.get(idx) {
            Some(Token::Eof) => break,
            Some(Token::Delim('>')) => {
                idx += 1;
                skip_whitespace(tokens, &mut idx);
                let compound = parse_compound(tokens, &mut idx)?;
                parts.push(SelectorPart { combinator: Combinator::Child, compound });
            }
            Some(_) if had_whitespace => {
                let compound = parse_compound(tokens, &mut idx)?;
                parts.push(SelectorPart { combinator: Combinator::Descendant, compound });
            }
            _ => return None,
        }
    }
    Some(Selector { parts })
}

fn parse_compound(tokens: &[Token], idx: &mut usize) -> Option<CompoundSelector> {
    let mut compound = CompoundSelector::default();
    let mut found = false;

    match tokens.get(*idx) {
        Some(Token::Ident(name)) => {
            compound.tag = Some(name.to_ascii_lowercase());
            *idx += 1;
            found = true;
        }
        Some(Token::Delim('*')) => {
            *idx += 1;
            found = true;
        }
        _ => {}
    }

    loop {
        match tokens.get(*idx) {
            Some(Token::Hash(id)) => {
                if compound.id.is_some() {
                    return None;
                }
                compound.id = Some(id.clone());
                *idx += 1;
                found = true;
            }
            Some(Token::Delim('.')) => {
                let class = match tokens.get(*idx + 1) {
                    Some(Token::Ident(name)) => name,
                    _ => return None,
                };
                compound.classes.push(class.clone());
                *idx += 2;
                found = true;
            }
            Some(Token::Colon) => return None,
            Some(Token::Delim('*')) if !found => {
                *idx += 1;
                found = true;
            }
            _ => break,
        }
    }

    if found {
        Some(compound)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tigerweb_core::ResourceLimits;
    use tigerweb_html::parse_html;

    fn tokens(css: &str) -> Vec<Token> {
        let mut tokenizer = crate::Tokenizer::new(css);
        let mut out = Vec::new();
        loop {
            let token = tokenizer.next_token();
            let eof = matches!(token, Token::Eof);
            out.push(token);
            if eof {
                break;
            }
        }
        out
    }

    fn doc(html: &str) -> (tigerweb_dom::Dom, Vec<tigerweb_dom::NodeId>) {
        let parsed = parse_html(html, &ResourceLimits::default()).unwrap();
        let ids = parsed.dom.elements_by_tag("target").collect();
        (parsed.dom, ids)
    }

    #[test]
    fn parses_simple_and_compound_selectors() {
        let selectors = parse_selector_list(&tokens("div.card#main"));
        assert_eq!(selectors.len(), 1);
        let selector = &selectors[0];
        assert_eq!(selector.parts.len(), 1);
        assert_eq!(selector.parts[0].compound.tag.as_deref(), Some("div"));
        assert_eq!(selector.parts[0].compound.id.as_deref(), Some("main"));
        assert_eq!(selector.parts[0].compound.classes, vec!["card"]);
    }

    #[test]
    fn parses_descendant_and_child() {
        let selectors = parse_selector_list(&tokens("article p > span"));
        let selector = &selectors[0];
        assert_eq!(selector.parts.len(), 3);
        assert_eq!(selector.parts[0].combinator, Combinator::Descendant);
        assert_eq!(selector.parts[1].combinator, Combinator::Descendant);
        assert_eq!(selector.parts[2].combinator, Combinator::Child);
    }

    #[test]
    fn rejects_unsupported_selectors() {
        assert!(parse_selector_list(&tokens("a:hover")).is_empty());
        assert!(parse_selector_list(&tokens("[href]")).is_empty());
        assert!(parse_selector_list(&tokens("a + b")).is_empty());
    }

    #[test]
    fn specificity_ordering() {
        let class = &parse_selector_list(&tokens(".a"))[0];
        let id = &parse_selector_list(&tokens("#a"))[0];
        let tag = &parse_selector_list(&tokens("p"))[0];
        let compound = &parse_selector_list(&tokens("#a .b p"))[0];
        assert!(id.specificity() > class.specificity());
        assert!(class.specificity() > tag.specificity());
        assert_eq!(compound.specificity(), Specificity { ids: 1, classes: 1, types: 1 });
    }

    #[test]
    fn matches_dom_structure() {
        let (dom, targets) = doc("<div id=\"outer\" class=\"box\"><section><target class=\"x y\"></target></section></div>");
        let target = targets[0];
        let cases = [
            ("target", true),
            (".x", true),
            (".x.y", true),
            (".z", false),
            ("#outer target", true),
            ("div > target", false),
            ("div target", true),
            ("section > target", true),
            ("#outer > section > target", true),
            ("article target", false),
        ];
        for (css, expected) in cases {
            let selectors = parse_selector_list(&tokens(css));
            assert_eq!(selectors.len(), 1, "failed to parse {css}");
            assert_eq!(selectors[0].matches(&dom, target), expected, "selector {css}");
        }
    }
}
