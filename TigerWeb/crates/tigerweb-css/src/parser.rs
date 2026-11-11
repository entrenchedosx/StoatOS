//! Stylesheet and declaration parsing.
//!
//! Malformed constructs are skipped with diagnostics. Only hard resource
//! limits abort parsing, so a partial stylesheet still styles a page.

use std::fmt;
use std::sync::OnceLock;

use tigerweb_core::{Color, LimitExceeded, LimitKind, ResourceLimits};

use crate::selector::{parse_selector_list, Selector};
use crate::tokenizer::{Token, Tokenizer};
use crate::values::{Display, Length, TextDecoration};

/// Supported CSS properties.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Property {
    Display,
    Color,
    BackgroundColor,
    FontSize,
    Width,
    Height,
    MarginTop,
    MarginRight,
    MarginBottom,
    MarginLeft,
    PaddingTop,
    PaddingRight,
    PaddingBottom,
    PaddingLeft,
    TextDecoration,
}

/// A typed property value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Display(Display),
    Color(Color),
    Length(Length),
    TextDecoration(TextDecoration),
}

/// One declaration after shorthand expansion.
#[derive(Clone, Debug, PartialEq)]
pub struct Declaration {
    pub property: Property,
    pub value: Value,
    pub important: bool,
}

/// A style rule with its selector list.
#[derive(Clone, Debug)]
pub struct StyleRule {
    pub selectors: Vec<Selector>,
    pub declarations: Vec<Declaration>,
    /// Document order within the sheet.
    pub order: usize,
}

/// A parsed stylesheet.
#[derive(Clone, Debug)]
pub struct Stylesheet {
    pub rules: Vec<StyleRule>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Non-fatal CSS problem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub offset: usize,
    pub message: String,
}

/// Fatal CSS failure: resource limits only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CssError {
    Limit(LimitExceeded),
}

impl fmt::Display for CssError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CssError::Limit(err) => write!(f, "CSS limit: {err}"),
        }
    }
}

impl std::error::Error for CssError {}

impl From<LimitExceeded> for CssError {
    fn from(value: LimitExceeded) -> Self {
        CssError::Limit(value)
    }
}

const MAX_DIAGNOSTICS: usize = 32;

fn warn(diagnostics: &mut Vec<Diagnostic>, offset: usize, message: impl Into<String>) {
    if diagnostics.len() < MAX_DIAGNOSTICS {
        diagnostics.push(Diagnostic { offset, message: message.into() });
    }
}

/// Parse a stylesheet under explicit resource limits.
pub fn parse_stylesheet(css: &str, limits: &ResourceLimits) -> Result<Stylesheet, CssError> {
    if css.len() > limits.max_css_bytes {
        return Err(CssError::Limit(LimitExceeded::new(LimitKind::CssBytes, limits.max_css_bytes, css.len())));
    }

    let mut tokenizer = Tokenizer::new(css);
    let mut rules: Vec<StyleRule> = Vec::new();
    let mut diagnostics = Vec::new();
    let mut declarations_seen = 0usize;

    loop {
        let mut token = tokenizer.next_token();
        while token.is_whitespace() || matches!(token, Token::Cdo | Token::Cdc) {
            token = tokenizer.next_token();
        }
        match token {
            Token::Eof => break,
            Token::AtKeyword(name) => {
                warn(&mut diagnostics, tokenizer.offset(), format!("at-rule @{name} skipped (conditional rules unsupported)"));
                skip_at_rule(&mut tokenizer);
            }
            other => {
                let mut prelude = vec![other];
                let mut found_block = false;
                loop {
                    match tokenizer.next_token() {
                        Token::LBrace => {
                            found_block = true;
                            break;
                        }
                        Token::Eof => break,
                        token => prelude.push(token),
                    }
                }
                if !found_block {
                    warn(&mut diagnostics, tokenizer.offset(), "rule without a declaration block ignored");
                    break;
                }

                let selectors = parse_selector_list(&prelude);
                let block = collect_block(&mut tokenizer);

                if selectors.is_empty() {
                    warn(&mut diagnostics, tokenizer.offset(), "rule with no supported selector ignored");
                    continue;
                }
                if rules.len() >= limits.max_css_rules {
                    return Err(CssError::Limit(LimitExceeded::new(LimitKind::CssRules, limits.max_css_rules, rules.len() + 1)));
                }

                let declarations = parse_declarations(&block, limits, &mut diagnostics, &mut declarations_seen)?;
                let order = rules.len();
                rules.push(StyleRule { selectors, declarations, order });
            }
        }
    }

    Ok(Stylesheet { rules, diagnostics })
}

/// Parse declarations from a `style=""` attribute (or any declaration list).
pub fn parse_declaration_list(css: &str, limits: &ResourceLimits) -> Result<Vec<Declaration>, CssError> {
    if css.len() > limits.max_css_bytes {
        return Err(CssError::Limit(LimitExceeded::new(LimitKind::CssBytes, limits.max_css_bytes, css.len())));
    }
    let mut tokenizer = Tokenizer::new(css);
    let mut tokens = Vec::new();
    loop {
        let token = tokenizer.next_token();
        let eof = matches!(token, Token::Eof);
        tokens.push(token);
        if eof {
            break;
        }
    }
    let mut diagnostics = Vec::new();
    let mut seen = 0usize;
    parse_declarations(&tokens, limits, &mut diagnostics, &mut seen)
}

fn skip_at_rule(tokenizer: &mut Tokenizer<'_>) {
    let mut depth = 0usize;
    loop {
        match tokenizer.next_token() {
            Token::Eof => break,
            Token::Semicolon if depth == 0 => break,
            Token::LBrace => depth += 1,
            Token::RBrace => {
                if depth <= 1 {
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
}

fn collect_block(tokenizer: &mut Tokenizer<'_>) -> Vec<Token> {
    let mut block = Vec::new();
    let mut depth = 1usize;
    loop {
        match tokenizer.next_token() {
            Token::Eof => break,
            Token::LBrace => {
                depth += 1;
            }
            Token::RBrace => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            token if depth == 1 => block.push(token),
            _ => {}
        }
    }
    block
}

fn parse_declarations(
    tokens: &[Token],
    limits: &ResourceLimits,
    diagnostics: &mut Vec<Diagnostic>,
    seen: &mut usize,
) -> Result<Vec<Declaration>, CssError> {
    let mut out = Vec::new();
    let mut idx = 0usize;
    while idx < tokens.len() {
        while matches!(tokens.get(idx), Some(Token::Whitespace) | Some(Token::Semicolon)) {
            idx += 1;
        }
        if idx >= tokens.len() {
            break;
        }
        let property_name = match &tokens[idx] {
            Token::Ident(name) => name.clone(),
            other => {
                warn(diagnostics, 0, format!("unexpected token {other:?} in declaration block"));
                idx = skip_to_semicolon(tokens, idx);
                continue;
            }
        };
        idx += 1;
        while matches!(tokens.get(idx), Some(Token::Whitespace)) {
            idx += 1;
        }
        if tokens.get(idx) != Some(&Token::Colon) {
            warn(diagnostics, 0, format!("missing ':' after {property_name}"));
            idx = skip_to_semicolon(tokens, idx);
            continue;
        }
        idx += 1;

        let value_start = idx;
        let mut depth = 0usize;
        while idx < tokens.len() {
            match &tokens[idx] {
                Token::Function(_) | Token::LParen => depth += 1,
                Token::RParen => depth = depth.saturating_sub(1),
                Token::Semicolon if depth == 0 => break,
                Token::Eof => break,
                _ => {}
            }
            idx += 1;
        }
        let value_tokens = &tokens[value_start..idx];
        if idx < tokens.len() {
            idx += 1;
        }

        let (value_tokens, important) = strip_important(value_tokens);
        *seen += 1;
        if *seen > limits.max_css_declarations {
            return Err(CssError::Limit(LimitExceeded::new(LimitKind::CssDeclarations, limits.max_css_declarations, *seen)));
        }

        let parsed = parse_property(&property_name, value_tokens);
        match parsed {
            Some(declarations) => {
                for declaration in declarations {
                    out.push(Declaration { important, ..declaration });
                }
            }
            None => warn(diagnostics, 0, format!("unsupported or invalid declaration '{property_name}'")),
        }
    }
    Ok(out)
}

fn skip_to_semicolon(tokens: &[Token], mut idx: usize) -> usize {
    while idx < tokens.len() {
        let is_end = matches!(tokens[idx], Token::Semicolon);
        idx += 1;
        if is_end {
            break;
        }
    }
    idx
}

fn strip_important(tokens: &[Token]) -> (&[Token], bool) {
    let mut idx = tokens.len();
    while idx > 0 && tokens[idx - 1].is_whitespace() {
        idx -= 1;
    }
    if idx == 0 {
        return (tokens, false);
    }
    let important = matches!(&tokens[idx - 1], Token::Ident(name) if name.eq_ignore_ascii_case("important"));
    if !important {
        return (tokens, false);
    }
    idx -= 1;
    while idx > 0 && tokens[idx - 1].is_whitespace() {
        idx -= 1;
    }
    if idx == 0 || tokens[idx - 1] != Token::Delim('!') {
        return (tokens, false);
    }
    idx -= 1;
    (&tokens[..idx], true)
}

fn non_whitespace(tokens: &[Token]) -> Vec<&Token> {
    tokens.iter().filter(|token| !token.is_whitespace() && !matches!(token, Token::Eof)).collect()
}

fn parse_property(name: &str, tokens: &[Token]) -> Option<Vec<Declaration>> {
    let values = non_whitespace(tokens);
    match name.to_ascii_lowercase().as_str() {
        "display" => {
            let value = single_ident(&values)?;
            let display = Display::parse(value)?;
            Some(vec![declaration(Property::Display, Value::Display(display))])
        }
        "color" => {
            let color = parse_color(&values)?;
            Some(vec![declaration(Property::Color, Value::Color(color))])
        }
        "background-color" => {
            let color = parse_color(&values)?;
            Some(vec![declaration(Property::BackgroundColor, Value::Color(color))])
        }
        "font-size" => {
            let length = parse_length(&values, false, false)?;
            Some(vec![declaration(Property::FontSize, Value::Length(length))])
        }
        "width" => {
            let length = parse_length(&values, true, false)?;
            Some(vec![declaration(Property::Width, Value::Length(length))])
        }
        "height" => {
            let length = parse_length(&values, true, false)?;
            Some(vec![declaration(Property::Height, Value::Length(length))])
        }
        "margin" => {
            let [top, right, bottom, left] = parse_box(&values, true, true)?;
            Some(vec![
                declaration(Property::MarginTop, Value::Length(top)),
                declaration(Property::MarginRight, Value::Length(right)),
                declaration(Property::MarginBottom, Value::Length(bottom)),
                declaration(Property::MarginLeft, Value::Length(left)),
            ])
        }
        "padding" => {
            let [top, right, bottom, left] = parse_box(&values, false, false)?;
            Some(vec![
                declaration(Property::PaddingTop, Value::Length(top)),
                declaration(Property::PaddingRight, Value::Length(right)),
                declaration(Property::PaddingBottom, Value::Length(bottom)),
                declaration(Property::PaddingLeft, Value::Length(left)),
            ])
        }
        "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
            let length = parse_length(&values, true, true)?;
            let property = match name.to_ascii_lowercase().as_str() {
                "margin-top" => Property::MarginTop,
                "margin-right" => Property::MarginRight,
                "margin-bottom" => Property::MarginBottom,
                _ => Property::MarginLeft,
            };
            Some(vec![declaration(property, Value::Length(length))])
        }
        "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => {
            let length = parse_length(&values, false, false)?;
            let property = match name.to_ascii_lowercase().as_str() {
                "padding-top" => Property::PaddingTop,
                "padding-right" => Property::PaddingRight,
                "padding-bottom" => Property::PaddingBottom,
                _ => Property::PaddingLeft,
            };
            Some(vec![declaration(property, Value::Length(length))])
        }
        "text-decoration" => {
            let value = single_ident(&values)?;
            let decoration = TextDecoration::parse(value)?;
            Some(vec![declaration(Property::TextDecoration, Value::TextDecoration(decoration))])
        }
        _ => None,
    }
}

fn declaration(property: Property, value: Value) -> Declaration {
    Declaration { property, value, important: false }
}

fn single_ident<'a>(values: &'a [&Token]) -> Option<&'a str> {
    match values {
        [Token::Ident(name)] => Some(name.as_str()),
        _ => None,
    }
}

fn parse_box(values: &[&Token], allow_auto: bool, allow_negative: bool) -> Option<[Length; 4]> {
    if values.is_empty() || values.len() > 4 {
        return None;
    }
    let mut lengths = Vec::with_capacity(4);
    for token in values {
        lengths.push(parse_length_token(token, allow_auto, allow_negative)?);
    }
    Some(match lengths.as_slice() {
        [all] => [*all; 4],
        [vertical, horizontal] => [*vertical, *horizontal, *vertical, *horizontal],
        [top, horizontal, bottom] => [*top, *horizontal, *bottom, *horizontal],
        [top, right, bottom, left] => [*top, *right, *bottom, *left],
        _ => return None,
    })
}

fn parse_length(values: &[&Token], allow_auto: bool, allow_negative: bool) -> Option<Length> {
    match values {
        [token] => parse_length_token(token, allow_auto, allow_negative),
        _ => None,
    }
}

fn parse_length_token(token: &Token, allow_auto: bool, allow_negative: bool) -> Option<Length> {
    let length = match token {
        Token::Ident(name) if allow_auto && name.eq_ignore_ascii_case("auto") => Length::Auto,
        Token::Number(value) if *value == 0.0 => Length::Px(0.0),
        Token::Percentage(value) => Length::Percent(*value),
        Token::Dimension(value, unit) => match unit.as_str() {
            "px" => Length::Px(*value),
            "em" => Length::Em(*value),
            "rem" => Length::Rem(*value),
            "pt" => Length::Px(*value * 4.0 / 3.0),
            "pc" => Length::Px(*value * 16.0),
            "in" => Length::Px(*value * 96.0),
            "cm" => Length::Px(*value * 96.0 / 2.54),
            "mm" => Length::Px(*value * 96.0 / 25.4),
            _ => return None,
        },
        _ => return None,
    };
    if !allow_negative {
        let negative = match length {
            Length::Px(value) | Length::Em(value) | Length::Rem(value) => value < 0.0,
            Length::Percent(value) => value < 0.0,
            Length::Auto => false,
        };
        if negative {
            return None;
        }
    }
    let finite = match length {
        Length::Px(value) | Length::Em(value) | Length::Rem(value) | Length::Percent(value) => value.is_finite(),
        Length::Auto => true,
    };
    if finite {
        Some(length)
    } else {
        None
    }
}

fn parse_color(values: &[&Token]) -> Option<Color> {
    match values {
        [Token::Hash(hex)] => parse_hex_color(hex),
        [Token::Ident(name)] => Color::from_name(name),
        _ => parse_color_function(values),
    }
}

fn parse_color_function(values: &[&Token]) -> Option<Color> {
    let name = match values.first()? {
        Token::Function(name) => name.to_ascii_lowercase(),
        _ => return None,
    };
    if name != "rgb" && name != "rgba" {
        return None;
    }
    let mut groups: Vec<Vec<&Token>> = vec![Vec::new()];
    for token in &values[1..] {
        match token {
            Token::RParen => break,
            Token::Comma => groups.push(Vec::new()),
            other => groups.last_mut()?.push(other),
        }
    }
    if groups.len() != 3 && groups.len() != 4 {
        return None;
    }
    let channel = |group: &[&Token]| -> Option<f32> {
        match group {
            [Token::Number(value)] => Some(*value),
            [Token::Percentage(value)] => Some(*value * 255.0 / 100.0),
            _ => None,
        }
    };
    let r = channel(&groups[0])?;
    let g = channel(&groups[1])?;
    let b = channel(&groups[2])?;
    let a = if groups.len() == 4 {
        match groups[3].as_slice() {
            [Token::Number(value)] => value * 255.0,
            [Token::Percentage(value)] => value * 255.0 / 100.0,
            _ => return None,
        }
    } else {
        255.0
    };
    Some(Color::rgba(clamp_channel(r), clamp_channel(g), clamp_channel(b), clamp_channel(a)))
}

fn clamp_channel(value: f32) -> u8 {
    if !value.is_finite() {
        return 0;
    }
    value.round().clamp(0.0, 255.0) as u8
}

fn parse_hex_color(hex: &str) -> Option<Color> {
    let digits: Vec<u8> = hex
        .bytes()
        .map(|byte| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let channel = |hi: u8, lo: Option<u8>| -> u8 {
        match lo {
            Some(lo) => hi * 16 + lo,
            None => hi * 17,
        }
    };
    match digits.len() {
        3 => Some(Color::rgb(channel(digits[0], None), channel(digits[1], None), channel(digits[2], None))),
        4 => Some(Color::rgba(channel(digits[0], None), channel(digits[1], None), channel(digits[2], None), channel(digits[3], None))),
        6 => {
            Some(Color::rgb(channel(digits[0], Some(digits[1])), channel(digits[2], Some(digits[3])), channel(digits[4], Some(digits[5]))))
        }
        8 => Some(Color::rgba(
            channel(digits[0], Some(digits[1])),
            channel(digits[2], Some(digits[3])),
            channel(digits[4], Some(digits[5])),
            channel(digits[6], Some(digits[7])),
        )),
        _ => None,
    }
}

/// The engine's user-agent stylesheet. Parsed once, on first use.
pub fn user_agent_stylesheet() -> &'static Stylesheet {
    static UA: OnceLock<Stylesheet> = OnceLock::new();
    UA.get_or_init(|| parse_stylesheet(UA_CSS, &ResourceLimits::default()).expect("the built-in user-agent stylesheet must parse"))
}

const UA_CSS: &str = r#"
html, body, div, p, h1, h2, h3, h4, h5, h6, ul, ol, li,
blockquote, pre, section, article, header, footer, main, nav, aside,
figure, figcaption, form, fieldset, hr, table, thead, tbody, tfoot,
tr, td, th, dl, dt, dd, address, details, summary, hgroup, menu {
    display: block;
}
head, title, meta, link, base, style, script, noscript, template {
    display: none;
}
body {
    margin: 8px;
}
p {
    margin: 1em 0;
}
h1 {
    font-size: 2em;
    margin: 0.67em 0;
}
h2 {
    font-size: 1.5em;
    margin: 0.75em 0;
}
h3 {
    font-size: 1.17em;
    margin: 0.83em 0;
}
h4 {
    font-size: 1em;
    margin: 1.33em 0;
}
h5 {
    font-size: 0.83em;
    margin: 1.67em 0;
}
h6 {
    font-size: 0.67em;
    margin: 2.33em 0;
}
ul, ol {
    margin: 1em 0;
    padding-left: 40px;
}
blockquote {
    margin: 1em 40px;
}
pre {
    margin: 1em 0;
}
a {
    color: #0000ee;
    text-decoration: underline;
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(css: &str) -> Stylesheet {
        parse_stylesheet(css, &ResourceLimits::default()).expect("valid stylesheet")
    }

    fn props(sheet: &Stylesheet) -> Vec<(Property, Value)> {
        sheet.rules[0].declarations.iter().map(|d| (d.property, d.value.clone())).collect()
    }

    #[test]
    fn parses_basic_rule() {
        let sheet = parse("p { color: red; }");
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(sheet.rules[0].selectors.len(), 1);
        assert_eq!(props(&sheet), vec![(Property::Color, Value::Color(Color::rgb(255, 0, 0)))]);
    }

    #[test]
    fn parses_multiple_selectors_and_colours() {
        let sheet = parse(".a, #b, div { background-color: #0f0; color: rgb(1, 2, 3); }");
        assert_eq!(sheet.rules[0].selectors.len(), 3);
        assert_eq!(props(&sheet)[0], (Property::BackgroundColor, Value::Color(Color::rgb(0, 255, 0))));
        assert_eq!(props(&sheet)[1], (Property::Color, Value::Color(Color::rgb(1, 2, 3))));
    }

    #[test]
    fn expands_margin_and_padding_shorthands() {
        let sheet = parse("p { margin: 1px 2px 3px 4px; padding: 5px 6px; }");
        let declarations = &sheet.rules[0].declarations;
        assert_eq!(declarations.len(), 8);
        assert_eq!(declarations[0], Declaration { property: Property::MarginTop, value: Value::Length(Length::Px(1.0)), important: false });
        assert_eq!(declarations[1].value, Value::Length(Length::Px(2.0)));
        assert_eq!(declarations[2].value, Value::Length(Length::Px(3.0)));
        assert_eq!(declarations[3].value, Value::Length(Length::Px(4.0)));
        assert_eq!(declarations[4].value, Value::Length(Length::Px(5.0)));
        assert_eq!(declarations[5].value, Value::Length(Length::Px(6.0)));
        assert_eq!(declarations[6].value, Value::Length(Length::Px(5.0)));
        assert_eq!(declarations[7].value, Value::Length(Length::Px(6.0)));
    }

    #[test]
    fn parses_lengths_and_auto() {
        let sheet = parse("div { width: 50%; height: auto; margin-left: -10px; font-size: 2em; }");
        let declarations = &sheet.rules[0].declarations;
        assert_eq!(declarations[0].value, Value::Length(Length::Percent(50.0)));
        assert_eq!(declarations[1].value, Value::Length(Length::Auto));
        assert_eq!(declarations[2].value, Value::Length(Length::Px(-10.0)));
        assert_eq!(declarations[3].value, Value::Length(Length::Em(2.0)));
    }

    #[test]
    fn marks_important() {
        let sheet = parse("p { color: red !important; width: 10px; }");
        let declarations = &sheet.rules[0].declarations;
        assert!(declarations[0].important);
        assert!(!declarations[1].important);
    }

    #[test]
    fn skips_malformed_and_unknown() {
        let sheet = parse(
            "@media (max-width: 100px) { p { color: red; } }\
             p { unknown: 1; color:; width: bogus; padding: -1px; }\
             .broken:hover { color: red; }\
             div { color: blue; }",
        );
        assert_eq!(sheet.rules.len(), 2);
        assert!(!sheet.diagnostics.is_empty());
    }

    #[test]
    fn supports_rgba_and_hex_forms() {
        let sheet = parse(
            "a { color: #ff0000; } b { color: #f00; } \
             c { color: #00ff0080; } d { color: rgba(0, 0, 255, 0.5); }",
        );
        assert_eq!(sheet.rules[0].declarations[0].value, Value::Color(Color::rgb(255, 0, 0)));
        assert_eq!(sheet.rules[1].declarations[0].value, Value::Color(Color::rgb(255, 0, 0)));
        assert_eq!(sheet.rules[2].declarations[0].value, Value::Color(Color::rgba(0, 255, 0, 128)));
        assert_eq!(sheet.rules[3].declarations[0].value, Value::Color(Color::rgba(0, 0, 255, 128)));
    }

    #[test]
    fn enforces_css_size_and_rule_limits() {
        let limits = ResourceLimits::tiny_for_tests();
        let too_big = "x".repeat(limits.max_css_bytes + 1);
        assert!(matches!(
            parse_stylesheet(&too_big, &limits),
            Err(CssError::Limit(err)) if err.kind == LimitKind::CssBytes
        ));

        // 20 rules exceed the 16-rule limit while staying under 1 KiB.
        let css = "p { color: red; }".repeat(20);
        assert!(matches!(
            parse_stylesheet(&css, &limits),
            Err(CssError::Limit(err)) if err.kind == LimitKind::CssRules
        ));
    }

    #[test]
    fn ua_stylesheet_parses() {
        let ua = user_agent_stylesheet();
        assert!(ua.rules.len() >= 10);
        assert!(ua.diagnostics.is_empty());
    }

    #[test]
    fn declaration_lists_parse() {
        let decls = parse_declaration_list("color: red; font-size: 20px !important", &ResourceLimits::default()).unwrap();
        assert_eq!(decls.len(), 2);
        assert!(decls[1].important);
        assert_eq!(decls[1].value, Value::Length(Length::Px(20.0)));
    }
}
