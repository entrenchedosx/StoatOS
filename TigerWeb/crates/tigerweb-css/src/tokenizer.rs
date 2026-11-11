//! CSS tokenizer (stylesheet subset).
//!
//! Handles comments, identifiers with escapes, strings, numbers, dimensions,
//! percentages, hashes, at-keywords, functions and punctuation. It is total:
//! truncated escapes, unterminated strings and unterminated comments consume
//! the remaining input and stop cleanly.

/// A CSS token.
#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Ident(String),
    Function(String),
    AtKeyword(String),
    Hash(String),
    String(String),
    Number(f32),
    Percentage(f32),
    Dimension(f32, String),
    Whitespace,
    Colon,
    Semicolon,
    Comma,
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Delim(char),
    Cdo,
    Cdc,
    Eof,
}

impl Token {
    pub fn is_whitespace(&self) -> bool {
        matches!(self, Token::Whitespace)
    }

    pub fn is_ident(&self, expected: &str) -> bool {
        matches!(self, Token::Ident(name) if name.eq_ignore_ascii_case(expected))
    }
}

const MAX_IDENT: usize = 512;
const MAX_STRING: usize = 64 * 1024;
const MAX_NUMBER_CHARS: usize = 64;

/// Streaming CSS tokenizer.
pub struct Tokenizer<'a> {
    input: &'a [u8],
    pos: usize,
}

impl<'a> Tokenizer<'a> {
    pub fn new(input: &'a str) -> Tokenizer<'a> {
        Tokenizer { input: input.as_bytes(), pos: 0 }
    }

    pub fn offset(&self) -> usize {
        self.pos
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.input.get(self.pos + offset).copied()
    }

    fn bump(&mut self) {
        if self.pos < self.input.len() {
            self.pos += 1;
        }
    }

    fn starts_with(&self, bytes: &[u8]) -> bool {
        self.input[self.pos..].starts_with(bytes)
    }

    pub fn next_token(&mut self) -> Token {
        // Skip whitespace and comments, reporting a single whitespace token.
        let mut saw_whitespace = false;
        loop {
            match self.peek() {
                None => return Token::Eof,
                Some(byte) if byte.is_ascii_whitespace() => {
                    saw_whitespace = true;
                    self.bump();
                }
                Some(b'/') if self.peek_at(1) == Some(b'*') => {
                    saw_whitespace = true;
                    self.skip_comment();
                }
                _ => break,
            }
        }
        if saw_whitespace {
            return Token::Whitespace;
        }

        if self.starts_with(b"<!--") {
            self.pos += 4;
            return Token::Cdo;
        }
        if self.starts_with(b"-->") {
            self.pos += 3;
            return Token::Cdc;
        }

        let byte = match self.peek() {
            Some(byte) => byte,
            None => return Token::Eof,
        };

        match byte {
            b':' => {
                self.bump();
                Token::Colon
            }
            b';' => {
                self.bump();
                Token::Semicolon
            }
            b',' => {
                self.bump();
                Token::Comma
            }
            b'{' => {
                self.bump();
                Token::LBrace
            }
            b'}' => {
                self.bump();
                Token::RBrace
            }
            b'(' => {
                self.bump();
                Token::LParen
            }
            b')' => {
                self.bump();
                Token::RParen
            }
            b'[' => {
                self.bump();
                Token::LBracket
            }
            b']' => {
                self.bump();
                Token::RBracket
            }
            b'"' | b'\'' => self.consume_string(byte),
            b'#' => {
                self.bump();
                let name = self.consume_name();
                if name.is_empty() {
                    Token::Delim('#')
                } else {
                    Token::Hash(name)
                }
            }
            b'@' => {
                self.bump();
                let name = self.consume_name();
                if name.is_empty() {
                    Token::Delim('@')
                } else {
                    Token::AtKeyword(name)
                }
            }
            _ if self.starts_number() => self.consume_numeric(),
            _ if is_ident_start(byte) => self.consume_ident_like(),
            _ => match self.next_char() {
                Some(ch) => Token::Delim(ch),
                None => Token::Eof,
            },
        }
    }

    fn skip_comment(&mut self) {
        self.pos += 2;
        while self.pos < self.input.len() {
            if self.input[self.pos] == b'*' && self.peek_at(1) == Some(b'/') {
                self.pos += 2;
                return;
            }
            self.pos += 1;
        }
        self.pos = self.input.len();
    }

    fn starts_number(&self) -> bool {
        match self.peek() {
            Some(b'0'..=b'9') => true,
            Some(b'.') => matches!(self.peek_at(1), Some(b'0'..=b'9')),
            Some(b'+') | Some(b'-') => match self.peek_at(1) {
                Some(b'0'..=b'9') => true,
                Some(b'.') => matches!(self.peek_at(2), Some(b'0'..=b'9')),
                _ => false,
            },
            _ => false,
        }
    }

    fn consume_numeric(&mut self) -> Token {
        let mut text = String::new();
        if matches!(self.peek(), Some(b'+') | Some(b'-')) {
            text.push(self.peek().unwrap() as char);
            self.bump();
        }
        let mut seen_dot = false;
        let mut seen_exp = false;
        while let Some(byte) = self.peek() {
            match byte {
                b'0'..=b'9' => {
                    if text.len() < MAX_NUMBER_CHARS {
                        text.push(byte as char);
                    }
                    self.bump();
                }
                b'.' if !seen_dot && !seen_exp => {
                    seen_dot = true;
                    if text.len() < MAX_NUMBER_CHARS {
                        text.push('.');
                    }
                    self.bump();
                }
                b'e' | b'E' if !seen_exp => {
                    let next = self.peek_at(1);
                    let valid = matches!(next, Some(b'0'..=b'9'))
                        || (matches!(next, Some(b'+') | Some(b'-')) && matches!(self.peek_at(2), Some(b'0'..=b'9')));
                    if !valid {
                        break;
                    }
                    seen_exp = true;
                    if text.len() < MAX_NUMBER_CHARS {
                        text.push('e');
                    }
                    self.bump();
                    if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                        if text.len() < MAX_NUMBER_CHARS {
                            text.push(self.peek().unwrap() as char);
                        }
                        self.bump();
                    }
                }
                _ => break,
            }
        }
        let value = text.parse::<f32>().ok().filter(|v| v.is_finite()).unwrap_or(0.0);
        if self.peek() == Some(b'%') {
            self.bump();
            return Token::Percentage(value);
        }
        if let Some(byte) = self.peek() {
            if is_ident_start(byte) {
                let unit = self.consume_name().to_ascii_lowercase();
                return Token::Dimension(value, unit);
            }
        }
        Token::Number(value)
    }

    fn consume_ident_like(&mut self) -> Token {
        let name = self.consume_name();
        if self.peek() == Some(b'(') {
            self.bump();
            Token::Function(name)
        } else {
            Token::Ident(name)
        }
    }

    fn consume_name(&mut self) -> String {
        let mut out = String::new();
        while let Some(byte) = self.peek() {
            if byte == b'\\' {
                self.bump();
                self.consume_escape(&mut out);
                continue;
            }
            if is_name_byte(byte) {
                if out.len() < MAX_IDENT {
                    if byte < 0x80 {
                        out.push(byte as char);
                        self.bump();
                    } else if let Some(ch) = self.next_char() {
                        if out.len() + ch.len_utf8() <= MAX_IDENT {
                            out.push(ch);
                        }
                    } else {
                        break;
                    }
                } else {
                    self.bump();
                }
                continue;
            }
            break;
        }
        out
    }

    fn consume_escape(&mut self, out: &mut String) {
        let byte = match self.peek() {
            Some(byte) => byte,
            None => return,
        };
        if byte.is_ascii_hexdigit() {
            let mut value: u32 = 0;
            let mut digits = 0;
            while digits < 6 {
                match self.peek().and_then(hex_value) {
                    Some(digit) => {
                        value = value.saturating_mul(16).saturating_add(digit);
                        self.bump();
                        digits += 1;
                    }
                    None => break,
                }
            }
            if matches!(self.peek(), Some(b) if b.is_ascii_whitespace()) {
                self.bump();
            }
            let ch = char::from_u32(value).filter(|c| !c.is_control()).unwrap_or('\u{fffd}');
            if out.len() + ch.len_utf8() <= MAX_IDENT {
                out.push(ch);
            }
            return;
        }
        if byte == b'\r' || byte == b'\n' {
            // Escaped newline is ignored inside strings; in identifiers it is
            // an invalid escape and simply dropped.
            self.bump();
            if byte == b'\r' && self.peek() == Some(b'\n') {
                self.bump();
            }
            return;
        }
        if let Some(ch) = self.next_char() {
            if out.len() + ch.len_utf8() <= MAX_IDENT {
                out.push(ch);
            }
        }
    }

    fn consume_string(&mut self, quote: u8) -> Token {
        self.bump();
        let mut out = String::new();
        while let Some(byte) = self.peek() {
            if byte == quote {
                self.bump();
                break;
            }
            if byte == b'\n' || byte == b'\r' {
                // Unterminated string: CSS ends it at the newline.
                break;
            }
            if byte == b'\\' {
                self.bump();
                self.consume_escape(&mut out);
                continue;
            }
            if byte == 0 {
                self.bump();
                continue;
            }
            if byte < 0x80 {
                self.bump();
                if out.len() < MAX_STRING {
                    out.push(byte as char);
                }
            } else if let Some(ch) = self.next_char() {
                if out.len() + ch.len_utf8() <= MAX_STRING {
                    out.push(ch);
                }
            } else {
                break;
            }
        }
        Token::String(out)
    }

    fn next_char(&mut self) -> Option<char> {
        let rest = std::str::from_utf8(&self.input[self.pos..]).ok()?;
        let ch = rest.chars().next()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }
}

fn hex_value(byte: u8) -> Option<u32> {
    match byte {
        b'0'..=b'9' => Some((byte - b'0') as u32),
        b'a'..=b'f' => Some((byte - b'a' + 10) as u32),
        b'A'..=b'F' => Some((byte - b'A' + 10) as u32),
        _ => None,
    }
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte == b'-' || byte >= 0x80 || byte == b'\\'
}

fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' || byte >= 0x80
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(css: &str) -> Vec<Token> {
        let mut tokenizer = Tokenizer::new(css);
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
    fn tokenizes_rule() {
        let out = tokens("div.card { color: #ff0000; }");
        assert_eq!(out[0], Token::Ident("div".into()));
        assert_eq!(out[1], Token::Delim('.'));
        assert_eq!(out[2], Token::Ident("card".into()));
        assert_eq!(out[3], Token::Whitespace);
        assert_eq!(out[4], Token::LBrace);
        assert_eq!(out[6], Token::Ident("color".into()));
        assert_eq!(out[7], Token::Colon);
        assert_eq!(out[9], Token::Hash("ff0000".into()));
    }

    #[test]
    fn tokenizes_numbers_and_units() {
        let out = tokens("12px 50% -3.5em 2 .5");
        assert_eq!(out[0], Token::Dimension(12.0, "px".into()));
        assert_eq!(out[2], Token::Percentage(50.0));
        assert_eq!(out[4], Token::Dimension(-3.5, "em".into()));
        assert_eq!(out[6], Token::Number(2.0));
        assert_eq!(out[8], Token::Number(0.5));
    }

    #[test]
    fn tokenizes_functions_and_strings() {
        let out = tokens("rgb(1, 2, 3) \"hi there\"");
        assert_eq!(out[0], Token::Function("rgb".into()));
        assert_eq!(out[1], Token::Number(1.0));
        assert_eq!(out[2], Token::Comma);
        assert!(out.iter().any(|t| t == &Token::String("hi there".into())));
    }

    #[test]
    fn comments_are_whitespace() {
        let out = tokens("a/* comment */b");
        assert_eq!(out[0], Token::Ident("a".into()));
        assert_eq!(out[1], Token::Whitespace);
        assert_eq!(out[2], Token::Ident("b".into()));
    }

    #[test]
    fn handles_escapes() {
        let out = tokens(r".a\+b \31 23");
        assert_eq!(out[1], Token::Ident("a+b".into()));
        assert_eq!(out[3], Token::Ident("123".into()));
    }

    #[test]
    fn malformed_input_terminates() {
        for css in ["\"unterminated", "/* unterminated", "\\", "\\110000", "12.", ".", "-", "@", "#", "a{content:'"] {
            let out = tokens(css);
            assert!(matches!(out.last(), Some(Token::Eof)));
        }
    }
}
