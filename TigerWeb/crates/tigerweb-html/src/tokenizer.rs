//! Explicit-state HTML tokenizer.
//!
//! The tokenizer consumes UTF-8 input as bytes but only splits at ASCII
//! boundaries, so text slices remain valid UTF-8. Every loop is bounded by the
//! input length and every accumulation buffer has a ceiling; hostile input can
//! produce diagnostics and replacement characters, never unbounded memory or a
//! panic.

use crate::entities::{decode_named, decode_named_legacy};

const MAX_TAG_NAME: usize = 256;
const MAX_ATTRIBUTE_NAME: usize = 256;
const MAX_ATTRIBUTE_VALUE: usize = 64 * 1024;
const MAX_ATTRIBUTES: usize = 1024;
const MAX_COMMENT: usize = 256 * 1024;
const MAX_DOCTYPE_PART: usize = 1024;
const MAX_DIAGNOSTICS: usize = 32;
const MAX_ENTITY_NAME: usize = 32;

/// An attribute produced by the tokenizer (values are entity-decoded).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttributeToken {
    pub name: String,
    pub value: String,
}

/// A `<!DOCTYPE ...>` token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DoctypeToken {
    pub name: String,
    pub public_id: Option<String>,
    pub system_id: Option<String>,
}

/// Tokenizer output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Doctype(DoctypeToken),
    StartTag { name: String, attributes: Vec<AttributeToken>, self_closing: bool },
    EndTag { name: String },
    Text(String),
    Comment(String),
    Eof,
}

/// A non-fatal parse problem. Bounded so a malicious page cannot exhaust
/// memory through diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub offset: usize,
    pub message: String,
}

/// Explicit tokenizer states (subset of HTML5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Data,
    TagOpen,
    EndTagOpen,
    TagName,
    BeforeAttributeName,
    AttributeName,
    BeforeAttributeValue,
    AttributeValueDoubleQuoted,
    AttributeValueSingleQuoted,
    AttributeValueUnquoted,
    AfterAttributeValueQuoted,
    SelfClosingStartTag,
    MarkupDeclarationOpen,
    CommentStart,
    CommentStartDash,
    Comment,
    CommentEndDash,
    CommentEnd,
    CommentEndBang,
    Doctype,
    RawText,
    Eof,
}

#[derive(Default)]
struct TagBuilder {
    name: String,
    end: bool,
    self_closing: bool,
    attributes: Vec<AttributeToken>,
    pending_name: Option<String>,
    pending_value: String,
    dropped_attributes: usize,
}

impl TagBuilder {
    fn reset(&mut self, end: bool) {
        self.name.clear();
        self.end = end;
        self.self_closing = false;
        self.attributes.clear();
        self.pending_name = None;
        self.pending_value.clear();
        self.dropped_attributes = 0;
    }

    fn start_attribute(&mut self) {
        self.flush_attribute();
        self.pending_name = Some(String::new());
        self.pending_value.clear();
    }

    fn flush_attribute(&mut self) {
        if let Some(name) = self.pending_name.take() {
            if self.attributes.len() >= MAX_ATTRIBUTES {
                self.dropped_attributes += 1;
                self.pending_value.clear();
                return;
            }
            self.attributes.push(AttributeToken { name, value: std::mem::take(&mut self.pending_value) });
        }
    }

    fn pending_name_mut(&mut self) -> &mut String {
        if self.pending_name.is_none() {
            self.pending_name = Some(String::new());
        }
        self.pending_name.as_mut().expect("just set")
    }
}

#[derive(Clone, Debug)]
struct RawText {
    end_name: String,
    rcdata: bool,
}

/// A streaming HTML tokenizer.
pub struct Tokenizer<'a> {
    input: &'a [u8],
    pos: usize,
    state: State,
    tag: TagBuilder,
    comment: String,
    rawtext: Option<RawText>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Tokenizer<'a> {
    pub fn new(input: &'a str) -> Tokenizer<'a> {
        Tokenizer {
            input: input.as_bytes(),
            pos: 0,
            state: State::Data,
            tag: TagBuilder::default(),
            comment: String::new(),
            rawtext: None,
            diagnostics: Vec::new(),
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn offset(&self) -> usize {
        self.pos
    }

    /// Switch to RAWTEXT (script/style) or RCDATA (title/textarea) mode.
    pub fn enter_raw_text(&mut self, name: &str, rcdata: bool) {
        self.rawtext = Some(RawText { end_name: name.to_ascii_lowercase(), rcdata });
        self.state = State::RawText;
    }

    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.diagnostics)
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    fn warn(&mut self, message: impl Into<String>) {
        if self.diagnostics.len() < MAX_DIAGNOSTICS {
            self.diagnostics.push(Diagnostic { offset: self.pos, message: message.into() });
        }
    }

    /// Produce the next token. `Eof` is returned repeatedly once reached.
    pub fn next_token(&mut self) -> Token {
        let mut steps = 0usize;
        let mut last_progress = (self.pos, self.state);
        let mut stalled = 0usize;
        loop {
            if let Some(token) = self.step() {
                return token;
            }
            steps += 1;
            if (self.pos, self.state) == last_progress {
                stalled += 1;
            } else {
                stalled = 0;
                last_progress = (self.pos, self.state);
            }
            if stalled > 8 || steps > 4096 {
                self.warn("tokenizer made no progress; forcing end of input");
                self.pos = self.input.len();
                self.state = State::Eof;
            }
        }
    }

    fn step(&mut self) -> Option<Token> {
        match self.state {
            State::Data => self.step_data(),
            State::TagOpen => self.step_tag_open(),
            State::EndTagOpen => self.step_end_tag_open(),
            State::TagName => self.step_tag_name(),
            State::BeforeAttributeName => self.step_before_attribute_name(),
            State::AttributeName => self.step_attribute_name(),
            State::BeforeAttributeValue => self.step_before_attribute_value(),
            State::AttributeValueDoubleQuoted => self.step_quoted_value(b'"'),
            State::AttributeValueSingleQuoted => self.step_quoted_value(b'\''),
            State::AttributeValueUnquoted => self.step_unquoted_value(),
            State::AfterAttributeValueQuoted => self.step_after_attribute_value(),
            State::SelfClosingStartTag => self.step_self_closing(),
            State::MarkupDeclarationOpen => self.step_markup_declaration(),
            State::CommentStart => self.step_comment_start(),
            State::CommentStartDash => self.step_comment_start_dash(),
            State::Comment => self.step_comment(),
            State::CommentEndDash => self.step_comment_end_dash(),
            State::CommentEnd => self.step_comment_end(),
            State::CommentEndBang => self.step_comment_end_bang(),
            State::Doctype => Some(self.parse_doctype()),
            State::RawText => self.step_raw_text(),
            State::Eof => Some(Token::Eof),
        }
    }

    fn at_end(&self) -> bool {
        self.pos >= self.input.len()
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }

    fn bump(&mut self) {
        if self.pos < self.input.len() {
            self.pos += 1;
        }
    }

    fn peek_char(&self) -> Option<char> {
        std::str::from_utf8(&self.input[self.pos..]).ok().and_then(|text| text.chars().next())
    }

    fn next_char(&mut self) -> Option<char> {
        let ch = self.peek_char()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn step_data(&mut self) -> Option<Token> {
        if self.at_end() {
            self.state = State::Eof;
            return Some(Token::Eof);
        }
        if self.peek() == Some(b'<') {
            self.bump();
            self.state = State::TagOpen;
            return None;
        }

        let mut text = String::new();
        while !self.at_end() {
            let byte = self.input[self.pos];
            if byte == b'<' {
                break;
            }
            if byte == b'&' {
                if self.try_entity(&mut text) {
                    continue;
                }
                text.push('&');
                self.bump();
                continue;
            }
            if byte == b'\r' {
                self.bump();
                if self.peek() == Some(b'\n') {
                    self.bump();
                }
                text.push('\n');
                continue;
            }
            if byte == 0 {
                self.bump();
                text.push('\u{fffd}');
                self.warn("NUL in text replaced with U+FFFD");
                continue;
            }
            match self.next_char() {
                Some(ch) => text.push(ch),
                None => break,
            }
        }

        if text.is_empty() {
            None
        } else {
            Some(Token::Text(text))
        }
    }

    fn step_tag_open(&mut self) -> Option<Token> {
        match self.peek() {
            None => {
                self.state = State::Data;
                Some(Token::Text("<".to_string()))
            }
            Some(b'/') => {
                self.bump();
                self.state = State::EndTagOpen;
                None
            }
            Some(b'!') => {
                self.bump();
                self.state = State::MarkupDeclarationOpen;
                None
            }
            Some(b'?') => {
                self.bump();
                self.comment.clear();
                self.warn("'<?' treated as a bogus comment");
                self.state = State::Comment;
                None
            }
            Some(byte) if byte.is_ascii_alphabetic() => {
                self.tag.reset(false);
                self.state = State::TagName;
                None
            }
            Some(_) => {
                self.state = State::Data;
                Some(Token::Text("<".to_string()))
            }
        }
    }

    fn step_end_tag_open(&mut self) -> Option<Token> {
        match self.peek() {
            None => {
                self.state = State::Data;
                Some(Token::Text("</".to_string()))
            }
            Some(byte) if byte.is_ascii_alphabetic() => {
                self.tag.reset(true);
                self.state = State::TagName;
                None
            }
            Some(b'>') => {
                self.bump();
                self.warn("empty end tag ignored");
                self.state = State::Data;
                None
            }
            Some(_) => {
                self.comment.clear();
                self.warn("bogus end tag treated as a comment");
                self.state = State::Comment;
                None
            }
        }
    }

    fn step_tag_name(&mut self) -> Option<Token> {
        loop {
            let byte = match self.peek() {
                None => {
                    self.warn("end of input inside a tag");
                    self.state = State::Data;
                    return Some(self.finish_tag());
                }
                Some(byte) => byte,
            };
            match byte {
                b'>' => {
                    self.bump();
                    self.state = State::Data;
                    return Some(self.finish_tag());
                }
                b'/' => {
                    self.bump();
                    self.state = State::SelfClosingStartTag;
                    return None;
                }
                b if b.is_ascii_whitespace() => {
                    self.bump();
                    self.state = State::BeforeAttributeName;
                    return None;
                }
                b if b.is_ascii_uppercase() => {
                    self.bump();
                    let len = self.tag.name.len();
                    if len < MAX_TAG_NAME {
                        self.tag.name.push((b + 32) as char);
                    }
                }
                b if b < 0x80 => {
                    self.bump();
                    let len = self.tag.name.len();
                    if len < MAX_TAG_NAME {
                        self.tag.name.push(b as char);
                    }
                }
                _ => {
                    let ch = self.next_char()?;
                    if self.tag.name.len() + ch.len_utf8() <= MAX_TAG_NAME {
                        self.tag.name.push(ch);
                    }
                }
            }
        }
    }

    fn step_before_attribute_name(&mut self) -> Option<Token> {
        loop {
            match self.peek() {
                None => {
                    self.warn("end of input inside a start tag");
                    self.state = State::Data;
                    return Some(self.finish_tag());
                }
                Some(b) if b.is_ascii_whitespace() => {
                    self.bump();
                }
                Some(b'>') => {
                    self.bump();
                    self.state = State::Data;
                    return Some(self.finish_tag());
                }
                Some(b'/') => {
                    self.bump();
                    self.state = State::SelfClosingStartTag;
                    return None;
                }
                Some(_) => {
                    self.tag.start_attribute();
                    self.state = State::AttributeName;
                    return None;
                }
            }
        }
    }

    fn step_attribute_name(&mut self) -> Option<Token> {
        loop {
            let byte = match self.peek() {
                None => {
                    self.warn("end of input inside an attribute name");
                    self.state = State::Data;
                    return Some(self.finish_tag());
                }
                Some(byte) => byte,
            };
            match byte {
                b'>' => {
                    self.bump();
                    self.state = State::Data;
                    return Some(self.finish_tag());
                }
                b'/' => {
                    self.bump();
                    self.state = State::SelfClosingStartTag;
                    return None;
                }
                b'=' => {
                    self.bump();
                    self.state = State::BeforeAttributeValue;
                    return None;
                }
                b if b.is_ascii_whitespace() => {
                    self.bump();
                    self.state = State::BeforeAttributeName;
                    return None;
                }
                b if b.is_ascii_uppercase() => {
                    self.bump();
                    let name = self.tag.pending_name_mut();
                    if name.len() < MAX_ATTRIBUTE_NAME {
                        name.push((b + 32) as char);
                    }
                }
                b if b < 0x80 => {
                    self.bump();
                    let name = self.tag.pending_name_mut();
                    if name.len() < MAX_ATTRIBUTE_NAME {
                        name.push(b as char);
                    }
                }
                _ => {
                    let ch = self.next_char()?;
                    let name = self.tag.pending_name_mut();
                    if name.len() + ch.len_utf8() <= MAX_ATTRIBUTE_NAME {
                        name.push(ch);
                    }
                }
            }
        }
    }

    fn step_before_attribute_value(&mut self) -> Option<Token> {
        loop {
            match self.peek() {
                None => {
                    self.warn("end of input before an attribute value");
                    self.state = State::Data;
                    return Some(self.finish_tag());
                }
                Some(b) if b.is_ascii_whitespace() => {
                    self.bump();
                }
                Some(b'"') => {
                    self.bump();
                    self.state = State::AttributeValueDoubleQuoted;
                    return None;
                }
                Some(b'\'') => {
                    self.bump();
                    self.state = State::AttributeValueSingleQuoted;
                    return None;
                }
                Some(b'>') => {
                    self.bump();
                    self.warn("attribute without a value");
                    self.state = State::Data;
                    return Some(self.finish_tag());
                }
                Some(_) => {
                    self.state = State::AttributeValueUnquoted;
                    return None;
                }
            }
        }
    }

    fn step_quoted_value(&mut self, quote: u8) -> Option<Token> {
        loop {
            let byte = match self.peek() {
                None => {
                    self.warn("end of input inside a quoted attribute value");
                    self.state = State::Data;
                    return Some(self.finish_tag());
                }
                Some(byte) => byte,
            };
            if byte == quote {
                self.bump();
                self.state = State::AfterAttributeValueQuoted;
                return None;
            }
            if byte == b'&' {
                let mut decoded = String::new();
                if self.try_entity(&mut decoded) {
                    let value = &mut self.tag.pending_value;
                    if value.len() + decoded.len() <= MAX_ATTRIBUTE_VALUE {
                        value.push_str(&decoded);
                    }
                    continue;
                }
                self.push_value_char('&');
                self.bump();
                continue;
            }
            if byte == b'\r' {
                self.bump();
                if self.peek() == Some(b'\n') {
                    self.bump();
                }
                self.push_value_char('\n');
                continue;
            }
            if byte == 0 {
                self.bump();
                self.push_value_char('\u{fffd}');
                continue;
            }
            {
                let ch = self.next_char()?;
                self.push_value_char(ch)
            }
        }
    }

    fn push_value_char(&mut self, ch: char) {
        let value = &mut self.tag.pending_value;
        if value.len() + ch.len_utf8() <= MAX_ATTRIBUTE_VALUE {
            value.push(ch);
        }
    }

    fn step_unquoted_value(&mut self) -> Option<Token> {
        loop {
            match self.peek() {
                None => {
                    self.warn("end of input inside an attribute value");
                    self.state = State::Data;
                    return Some(self.finish_tag());
                }
                Some(b) if b.is_ascii_whitespace() => {
                    self.bump();
                    self.state = State::BeforeAttributeName;
                    return None;
                }
                Some(b'>') => {
                    self.bump();
                    self.state = State::Data;
                    return Some(self.finish_tag());
                }
                Some(b'&') => {
                    let mut decoded = String::new();
                    if self.try_entity(&mut decoded) {
                        let value = &mut self.tag.pending_value;
                        if value.len() + decoded.len() <= MAX_ATTRIBUTE_VALUE {
                            value.push_str(&decoded);
                        }
                    } else {
                        self.push_value_char('&');
                        self.bump();
                    }
                }
                Some(b) if b < 0x80 => {
                    self.bump();
                    self.push_value_char(b as char);
                }
                Some(_) => {
                    let ch = self.next_char()?;
                    self.push_value_char(ch)
                }
            }
        }
    }

    fn step_after_attribute_value(&mut self) -> Option<Token> {
        match self.peek() {
            None => {
                self.warn("end of input after an attribute value");
                self.state = State::Data;
                Some(self.finish_tag())
            }
            Some(b) if b.is_ascii_whitespace() => {
                self.bump();
                self.state = State::BeforeAttributeName;
                None
            }
            Some(b'/') => {
                self.bump();
                self.state = State::SelfClosingStartTag;
                None
            }
            Some(b'>') => {
                self.bump();
                self.state = State::Data;
                Some(self.finish_tag())
            }
            Some(_) => {
                self.warn("missing whitespace between attributes");
                self.state = State::BeforeAttributeName;
                None
            }
        }
    }

    fn step_self_closing(&mut self) -> Option<Token> {
        match self.peek() {
            None => {
                self.warn("end of input after '/'");
                self.state = State::Data;
                Some(self.finish_tag())
            }
            Some(b'>') => {
                self.bump();
                self.tag.self_closing = true;
                self.state = State::Data;
                Some(self.finish_tag())
            }
            Some(_) => {
                self.warn("'/' not followed by '>'");
                self.state = State::BeforeAttributeName;
                None
            }
        }
    }

    fn step_markup_declaration(&mut self) -> Option<Token> {
        if self.starts_with_ci(b"doctype") {
            self.pos += 7;
            self.state = State::Doctype;
            return None;
        }
        if self.input[self.pos..].starts_with(b"--") {
            self.pos += 2;
            self.comment.clear();
            self.state = State::CommentStart;
            return None;
        }
        self.comment.clear();
        self.warn("bogus markup declaration treated as a comment");
        self.state = State::Comment;
        None
    }

    fn step_comment_start(&mut self) -> Option<Token> {
        if self.at_end() {
            return Some(self.finish_comment());
        }
        match self.peek() {
            Some(b'-') => {
                self.bump();
                self.state = State::CommentStartDash;
                None
            }
            Some(b'>') => {
                self.bump();
                self.state = State::Data;
                Some(self.finish_comment())
            }
            _ => {
                self.state = State::Comment;
                None
            }
        }
    }

    fn step_comment_start_dash(&mut self) -> Option<Token> {
        match self.peek() {
            None => Some(self.finish_comment()),
            Some(b'-') => {
                self.bump();
                self.state = State::CommentEnd;
                None
            }
            Some(b'>') => {
                self.bump();
                self.state = State::Data;
                Some(self.finish_comment())
            }
            Some(_) => {
                self.push_comment('-');
                self.state = State::Comment;
                None
            }
        }
    }

    fn push_comment(&mut self, ch: char) {
        if self.comment.len() + ch.len_utf8() <= MAX_COMMENT {
            self.comment.push(ch);
        }
    }

    fn step_comment(&mut self) -> Option<Token> {
        loop {
            match self.peek() {
                None => return Some(self.finish_comment()),
                Some(b'-') => {
                    self.bump();
                    self.state = State::CommentEndDash;
                    return None;
                }
                Some(b) if b < 0x80 => {
                    self.bump();
                    self.push_comment(b as char);
                }
                Some(_) => match self.next_char() {
                    Some(ch) => self.push_comment(ch),
                    None => return Some(self.finish_comment()),
                },
            }
        }
    }

    fn step_comment_end_dash(&mut self) -> Option<Token> {
        match self.peek() {
            None => Some(self.finish_comment()),
            Some(b'-') => {
                self.bump();
                self.state = State::CommentEnd;
                None
            }
            Some(b'>') => {
                self.bump();
                self.state = State::Data;
                Some(self.finish_comment())
            }
            Some(_) => {
                self.push_comment('-');
                self.state = State::Comment;
                None
            }
        }
    }

    fn step_comment_end(&mut self) -> Option<Token> {
        match self.peek() {
            None => Some(self.finish_comment()),
            Some(b'>') => {
                self.bump();
                self.state = State::Data;
                Some(self.finish_comment())
            }
            Some(b'!') => {
                self.bump();
                self.state = State::CommentEndBang;
                None
            }
            Some(b'-') => {
                self.bump();
                self.push_comment('-');
                None
            }
            Some(_) => {
                self.push_comment('-');
                self.push_comment('-');
                self.state = State::Comment;
                None
            }
        }
    }

    fn step_comment_end_bang(&mut self) -> Option<Token> {
        match self.peek() {
            None => Some(self.finish_comment()),
            Some(b'>') => {
                self.bump();
                self.state = State::Data;
                Some(self.finish_comment())
            }
            Some(_) => {
                self.push_comment('-');
                self.push_comment('-');
                self.push_comment('!');
                self.state = State::Comment;
                None
            }
        }
    }

    fn finish_comment(&mut self) -> Token {
        self.state = State::Data;
        Token::Comment(std::mem::take(&mut self.comment))
    }

    fn finish_tag(&mut self) -> Token {
        self.tag.flush_attribute();
        if self.tag.dropped_attributes > 0 {
            self.warn("too many attributes; extras dropped");
        }
        let tag = std::mem::take(&mut self.tag);
        if tag.name.is_empty() {
            self.warn("tag with empty name ignored");
        }
        if tag.end {
            if !tag.attributes.is_empty() {
                self.warn("attributes on an end tag ignored");
            }
            Token::EndTag { name: tag.name }
        } else {
            Token::StartTag { name: tag.name, attributes: tag.attributes, self_closing: tag.self_closing }
        }
    }

    fn starts_with_ci(&self, needle: &[u8]) -> bool {
        let hay = &self.input[self.pos..];
        hay.len() >= needle.len() && hay[..needle.len()].eq_ignore_ascii_case(needle)
    }

    fn skip_whitespace(&mut self) {
        while let Some(byte) = self.peek() {
            if byte.is_ascii_whitespace() {
                self.bump();
            } else {
                break;
            }
        }
    }

    fn read_doctype_part(&mut self) -> String {
        let mut out = String::new();
        while let Some(byte) = self.peek() {
            if byte == b'>' || byte.is_ascii_whitespace() {
                break;
            }
            if byte < 0x80 {
                self.bump();
                if out.len() < MAX_DOCTYPE_PART {
                    out.push(byte.to_ascii_lowercase() as char);
                }
            } else {
                match self.next_char() {
                    Some(ch) => {
                        if out.len() + ch.len_utf8() <= MAX_DOCTYPE_PART {
                            out.push(ch.to_ascii_lowercase());
                        }
                    }
                    None => break,
                }
            }
        }
        out
    }

    fn read_quoted(&mut self) -> Option<String> {
        let quote = match self.peek() {
            Some(b'"') => b'"',
            Some(b'\'') => b'\'',
            _ => return None,
        };
        self.bump();
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return Some(out),
                Some(byte) if byte == quote => {
                    self.bump();
                    return Some(out);
                }
                Some(b'>') => return Some(out),
                Some(byte) if byte < 0x80 => {
                    self.bump();
                    if out.len() < MAX_DOCTYPE_PART {
                        out.push(byte as char);
                    }
                }
                Some(_) => match self.next_char() {
                    Some(ch) => {
                        if out.len() + ch.len_utf8() <= MAX_DOCTYPE_PART {
                            out.push(ch);
                        }
                    }
                    None => return Some(out),
                },
            }
        }
    }

    fn skip_to_tag_end(&mut self) {
        let mut quote: Option<u8> = None;
        while let Some(byte) = self.peek() {
            self.bump();
            match (quote, byte) {
                (Some(q), b) if b == q => quote = None,
                (Some(_), _) => {}
                (None, b'"') | (None, b'\'') => quote = Some(byte),
                (None, b'>') => return,
                _ => {}
            }
        }
    }

    fn parse_doctype(&mut self) -> Token {
        self.skip_whitespace();
        let name = self.read_doctype_part();
        if name.is_empty() {
            self.warn("doctype without a name");
        }
        let mut public_id = None;
        let mut system_id = None;
        loop {
            self.skip_whitespace();
            match self.peek() {
                None => break,
                Some(b'>') => {
                    self.bump();
                    break;
                }
                _ => {}
            }
            if self.starts_with_ci(b"public") {
                self.pos += 6;
                self.skip_whitespace();
                public_id = self.read_quoted();
                self.skip_whitespace();
                if matches!(self.peek(), Some(b'"') | Some(b'\'')) {
                    system_id = self.read_quoted();
                }
                continue;
            }
            if self.starts_with_ci(b"system") {
                self.pos += 6;
                self.skip_whitespace();
                system_id = self.read_quoted();
                continue;
            }
            self.warn("unrecognised content in doctype ignored");
            self.skip_to_tag_end();
            break;
        }
        self.state = State::Data;
        Token::Doctype(DoctypeToken { name, public_id, system_id })
    }

    fn step_raw_text(&mut self) -> Option<Token> {
        let raw = match self.rawtext.clone() {
            Some(raw) => raw,
            None => {
                self.state = State::Data;
                return None;
            }
        };
        if self.at_end() {
            self.rawtext = None;
            self.state = State::Eof;
            return Some(Token::Eof);
        }
        let mut pattern = Vec::with_capacity(raw.end_name.len() + 2);
        pattern.extend_from_slice(b"</");
        pattern.extend_from_slice(raw.end_name.as_bytes());

        let hay = &self.input[self.pos..];
        let found = find_ci(hay, &pattern).filter(|idx| is_end_tag_boundary(hay, idx + pattern.len()));

        match found {
            Some(0) => {
                // Emit the end tag via the normal tag states.
                self.pos += 2;
                self.rawtext = None;
                self.tag.reset(true);
                self.state = State::TagName;
                None
            }
            Some(rel) => {
                let text = self.take_raw_text(rel, raw.rcdata);
                Some(Token::Text(text))
            }
            None => {
                let remaining = self.input.len() - self.pos;
                if remaining == 0 {
                    self.rawtext = None;
                    self.state = State::Eof;
                    return Some(Token::Eof);
                }
                let text = self.take_raw_text(remaining, raw.rcdata);
                self.rawtext = None;
                self.state = State::Data;
                Some(Token::Text(text))
            }
        }
    }

    fn take_raw_text(&mut self, len: usize, rcdata: bool) -> String {
        let end = (self.pos + len).min(self.input.len());
        let slice = &self.input[self.pos..end];
        self.pos = end;
        let text = String::from_utf8_lossy(slice).into_owned();
        if rcdata {
            decode_entities(&text)
        } else {
            text
        }
    }

    /// Attempt to consume a character reference at `self.pos` (which must be
    /// `&`). Returns false without consuming anything on failure.
    fn try_entity(&mut self, out: &mut String) -> bool {
        match entity_at(self.input, self.pos, out) {
            Some(new_pos) => {
                self.pos = new_pos;
                true
            }
            None => false,
        }
    }
}

/// Attempt to decode a character reference starting at `start` (an `&`).
/// Returns the position after the reference, appending decoded text to `out`.
fn entity_at(input: &[u8], start: usize, out: &mut String) -> Option<usize> {
    let mut idx = start + 1;
    if idx >= input.len() {
        return None;
    }

    if input[idx] == b'#' {
        idx += 1;
        let hex = idx < input.len() && (input[idx] == b'x' || input[idx] == b'X');
        if hex {
            idx += 1;
        }
        let digits_start = idx;
        let mut value: u32 = 0;
        let mut digits = 0usize;
        while idx < input.len() && digits < 8 {
            let byte = input[idx];
            let digit = match byte {
                b'0'..=b'9' => Some((byte - b'0') as u32),
                b'a'..=b'f' if hex => Some((byte - b'a' + 10) as u32),
                b'A'..=b'F' if hex => Some((byte - b'A' + 10) as u32),
                _ => None,
            };
            match digit {
                Some(d) => {
                    let radix = if hex { 16 } else { 10 };
                    value = value.saturating_mul(radix).saturating_add(d);
                    idx += 1;
                    digits += 1;
                }
                None => break,
            }
        }
        if idx == digits_start || digits == 0 {
            return None;
        }
        if idx < input.len() && input[idx] == b';' {
            idx += 1;
        }
        out.push(numeric_reference_char(value));
        return Some(idx);
    }

    let mut end = idx;
    while end < input.len() && end - idx < MAX_ENTITY_NAME && input[end].is_ascii_alphanumeric() {
        end += 1;
    }
    if end == idx {
        return None;
    }
    let name = std::str::from_utf8(&input[idx..end]).ok()?;
    if end < input.len() && input[end] == b';' {
        if let Some(value) = decode_named(name) {
            out.push_str(value);
            return Some(end + 1);
        }
        return None;
    }
    if let Some(value) = decode_named_legacy(name) {
        out.push_str(value);
        return Some(end);
    }
    None
}

/// Decode character references in an owned string (used for RCDATA).
///
/// This deliberately does not tokenise: `<` in RCDATA is literal text.
fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] == b'&' {
            if let Some(new_pos) = entity_at(bytes, pos, &mut out) {
                pos = new_pos;
                continue;
            }
        }
        let rest = std::str::from_utf8(&bytes[pos..]).ok();
        match rest.and_then(|text| text.chars().next()) {
            Some(ch) => {
                out.push(ch);
                pos += ch.len_utf8();
            }
            None => break,
        }
    }
    out
}

fn find_ci(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    (0..=haystack.len() - needle.len()).find(|&idx| haystack[idx..idx + needle.len()].eq_ignore_ascii_case(needle))
}

fn is_end_tag_boundary(haystack: &[u8], idx: usize) -> bool {
    idx >= haystack.len() || matches!(haystack[idx], b'>' | b'/') || haystack[idx].is_ascii_whitespace()
}

fn numeric_reference_char(value: u32) -> char {
    match value {
        0 => '\u{fffd}',
        // C1 controls and non-characters become replacement characters; the
        // full HTML5 table maps these to Windows-1252 lookalikes, which we do
        // not implement yet.
        0x80..=0x9f => '\u{fffd}',
        _ => match char::from_u32(value) {
            Some(ch) if ch.is_control() && !matches!(ch, '\t' | '\n' | '\r' | '\u{0c}') => '\u{fffd}',
            Some(ch) => ch,
            None => '\u{fffd}',
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(input: &str) -> Vec<Token> {
        let mut tokenizer = Tokenizer::new(input);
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

    #[test]
    fn basic_start_end_and_text() {
        let out = tokens("<p class=\"a\">Hi</p>");
        assert_eq!(
            out,
            vec![
                Token::StartTag {
                    name: "p".into(),
                    attributes: vec![AttributeToken { name: "class".into(), value: "a".into() }],
                    self_closing: false
                },
                Token::Text("Hi".into()),
                Token::EndTag { name: "p".into() },
                Token::Eof
            ]
        );
    }

    #[test]
    fn attribute_quoting_styles() {
        let out = tokens("<a href=/x title='hi' data-x=\"y z\">t</a>");
        match &out[0] {
            Token::StartTag { attributes, .. } => {
                assert_eq!(attributes[0].value, "/x");
                assert_eq!(attributes[1].value, "hi");
                assert_eq!(attributes[2].value, "y z");
            }
            other => panic!("expected start tag, got {other:?}"),
        }
    }

    #[test]
    fn decodes_entities() {
        let out = tokens("a&amp;b &#65;&#x42; &hellip; &unknown; &");
        assert_eq!(out, vec![Token::Text("a&b AB \u{2026} &unknown; &".into()), Token::Eof]);
    }

    #[test]
    fn parses_comments_and_doctype() {
        let out = tokens("<!DOCTYPE html><!-- hello --><p>x</p>");
        assert_eq!(out[0], Token::Doctype(DoctypeToken { name: "html".into(), public_id: None, system_id: None }));
        assert_eq!(out[1], Token::Comment(" hello ".into()));
    }

    #[test]
    fn unterminated_comment_is_emitted() {
        let out = tokens("<!-- broken");
        assert_eq!(out, vec![Token::Comment(" broken".into()), Token::Eof]);
    }

    #[test]
    fn raw_text_stops_at_end_tag() {
        let mut tokenizer = Tokenizer::new("<style>p{color:red}</style>after");
        let open = tokenizer.next_token();
        assert!(matches!(open, Token::StartTag { .. }));
        tokenizer.enter_raw_text("style", false);
        assert_eq!(tokenizer.next_token(), Token::Text("p{color:red}".into()));
        assert_eq!(tokenizer.next_token(), Token::EndTag { name: "style".into() });
        assert_eq!(tokenizer.next_token(), Token::Text("after".into()));
    }

    #[test]
    fn rcdata_decodes_entities() {
        let mut tokenizer = Tokenizer::new("<title>a &amp; b</title>");
        let _ = tokenizer.next_token();
        tokenizer.enter_raw_text("title", true);
        assert_eq!(tokenizer.next_token(), Token::Text("a & b".into()));
    }

    #[test]
    fn malformed_input_never_panics() {
        for input in [
            "<",
            "</",
            "<div",
            "<div class",
            "<div class=",
            "<div class=\"x",
            "<!--",
            "<!-- --!",
            "<!doctype",
            "<a b='c",
            "&#;",
            "&#x;",
            "&#xFFFFFFFFF;",
            "</>",
            "<??>",
            "\u{0}\u{1}\u{feff}",
            "<p>\u{00e9}\u{4e16}</p>",
        ] {
            let out = tokens(input);
            assert!(matches!(out.last(), Some(Token::Eof)));
        }
    }

    #[test]
    fn numeric_references_map_invalid_to_replacement() {
        assert_eq!(numeric_reference_char(0), '\u{fffd}');
        assert_eq!(numeric_reference_char(0x110000), '\u{fffd}');
        assert_eq!(numeric_reference_char(0xd800), '\u{fffd}');
        assert_eq!(numeric_reference_char(0x41), 'A');
    }

    #[test]
    fn long_attribute_values_are_bounded() {
        let input = format!("<p title=\"{}\">", "x".repeat(70_000));
        let out = tokens(&input);
        match &out[0] {
            Token::StartTag { attributes, .. } => {
                assert!(attributes[0].value.len() <= MAX_ATTRIBUTE_VALUE);
            }
            other => panic!("expected start tag, got {other:?}"),
        }
    }
}
