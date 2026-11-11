//! The calculator's expression evaluator.
//!
//! A hand-written recursive-descent parser over a fixed grammar; nothing is
//! ever executed or looked up, so no input can do more than produce a number
//! or an error.
//!
//! ```text
//! expression = term { ("+" | "-") term }
//! term       = unary { ("*" | "/" | "%") unary }
//! unary      = ("-" | "+") unary | primary
//! primary    = number | "(" expression ")"
//! number     = digits [ "." digits ] | "." digits
//! ```
//!
//! `*` and `×` multiply, `/` and `÷` divide, `%` is the remainder. Arithmetic
//! is IEEE double precision; [`format`] rounds the display to ten decimals so
//! `0.1 + 0.2` shows `0.3`. Nesting is limited so a long run of `(` cannot
//! exhaust the stack, and so is the length of the text.

use alloc::format;
use alloc::string::String;
use core::fmt;

/// Longest expression accepted, in characters.
pub const MAX_LEN: usize = 200;
/// Deepest nesting of parentheses and unary signs.
pub const MAX_DEPTH: usize = 48;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CalcError {
    Empty,
    TooLong,
    /// A character that is not part of an expression, with its position.
    UnexpectedChar(char, usize),
    /// The expression stops where more is needed (`2 +`).
    UnexpectedEnd,
    /// Something other than what the grammar allows here, with its position.
    Expected(&'static str, usize),
    /// A number that is not valid (`1.2.3`).
    BadNumber(usize),
    DivideByZero,
    /// The result is too large to represent.
    Overflow,
    TooDeep,
}

impl fmt::Display for CalcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("Type an expression"),
            Self::TooLong => write!(f, "Expression is longer than {MAX_LEN} characters"),
            Self::UnexpectedChar(c, at) => write!(f, "Unexpected '{c}' at position {}", at + 1),
            Self::UnexpectedEnd => f.write_str("The expression is incomplete"),
            Self::Expected(what, at) => write!(f, "Expected {what} at position {}", at + 1),
            Self::BadNumber(at) => write!(f, "Not a valid number at position {}", at + 1),
            Self::DivideByZero => f.write_str("Cannot divide by zero"),
            Self::Overflow => f.write_str("The result is too large"),
            Self::TooDeep => f.write_str("Too many nested parentheses"),
        }
    }
}

impl core::error::Error for CalcError {}

struct Parser<'a> {
    chars: &'a [char],
    at: usize,
}

impl Parser<'_> {
    fn skip_spaces(&mut self) {
        while self.chars.get(self.at).is_some_and(|c| c.is_whitespace()) {
            self.at += 1;
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_spaces();
        self.chars.get(self.at).copied()
    }

    fn expression(&mut self, depth: usize) -> Result<f64, CalcError> {
        let mut value = self.term(depth)?;
        while let Some(op @ ('+' | '-')) = self.peek() {
            self.at += 1;
            let rhs = self.term(depth)?;
            value = if op == '+' { value + rhs } else { value - rhs };
            check(value)?;
        }
        Ok(value)
    }

    fn term(&mut self, depth: usize) -> Result<f64, CalcError> {
        let mut value = self.unary(depth)?;
        while let Some(op @ ('*' | '/' | '%' | '\u{d7}' | '\u{f7}')) = self.peek() {
            self.at += 1;
            let rhs = self.unary(depth)?;
            value = match op {
                '*' | '\u{d7}' => value * rhs,
                '/' | '\u{f7}' => {
                    if rhs == 0.0 {
                        return Err(CalcError::DivideByZero);
                    }
                    value / rhs
                }
                _ => {
                    if rhs == 0.0 {
                        return Err(CalcError::DivideByZero);
                    }
                    value % rhs
                }
            };
            check(value)?;
        }
        Ok(value)
    }

    fn unary(&mut self, depth: usize) -> Result<f64, CalcError> {
        if depth > MAX_DEPTH {
            return Err(CalcError::TooDeep);
        }
        match self.peek() {
            Some('-') => {
                self.at += 1;
                Ok(-self.unary(depth + 1)?)
            }
            Some('+') => {
                self.at += 1;
                self.unary(depth + 1)
            }
            _ => self.primary(depth),
        }
    }

    fn primary(&mut self, depth: usize) -> Result<f64, CalcError> {
        match self.peek() {
            None => Err(CalcError::UnexpectedEnd),
            Some('(') => {
                self.at += 1;
                let value = self.expression(depth + 1)?;
                match self.peek() {
                    Some(')') => {
                        self.at += 1;
                        Ok(value)
                    }
                    Some(c) => Err(CalcError::UnexpectedChar(c, self.at)),
                    None => Err(CalcError::UnexpectedEnd),
                }
            }
            Some(c) if c.is_ascii_digit() || c == '.' => self.number(),
            Some('*' | '/' | '%' | '\u{d7}' | '\u{f7}' | ')') => Err(CalcError::Expected("a number or '('", self.at)),
            Some(c) => Err(CalcError::UnexpectedChar(c, self.at)),
        }
    }

    fn number(&mut self) -> Result<f64, CalcError> {
        let start = self.at;
        let mut digits = String::new();
        let mut dots = 0;
        while let Some(&c) = self.chars.get(self.at) {
            match c {
                '0'..='9' => digits.push(c),
                '.' => {
                    dots += 1;
                    digits.push(c);
                }
                _ => break,
            }
            self.at += 1;
        }
        if dots > 1 || digits == "." {
            return Err(CalcError::BadNumber(start));
        }
        // A number runs into a letter or another dot: `2x`, `1..2`.
        if let Some(&c) = self.chars.get(self.at)
            && (c.is_alphabetic() || c == '_')
        {
            return Err(CalcError::UnexpectedChar(c, self.at));
        }
        let value: f64 = digits.parse().map_err(|_| CalcError::BadNumber(start))?;
        check(value)?;
        Ok(value)
    }
}

fn check(value: f64) -> Result<(), CalcError> {
    if value.is_finite() { Ok(()) } else { Err(CalcError::Overflow) }
}

/// Evaluates `text`.
pub fn evaluate(text: &str) -> Result<f64, CalcError> {
    if text.trim().is_empty() {
        return Err(CalcError::Empty);
    }
    let chars: alloc::vec::Vec<char> = text.chars().collect();
    if chars.len() > MAX_LEN {
        return Err(CalcError::TooLong);
    }
    let mut parser = Parser { chars: &chars, at: 0 };
    let value = parser.expression(0)?;
    match parser.peek() {
        None => Ok(value),
        Some(c) => Err(CalcError::UnexpectedChar(c, parser.at)),
    }
}

/// The value as shown: whole numbers without a fraction, others rounded to ten
/// decimals with trailing zeros removed, very large or small values in
/// scientific form.
pub fn format(value: f64) -> String {
    if value == 0.0 {
        return String::from("0");
    }
    let magnitude = if value < 0.0 { -value } else { value };
    if !(1e-10..1e15).contains(&magnitude) {
        return format!("{value:e}");
    }
    let mut text = format!("{value:.10}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    if text == "-0" { String::from("0") } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(text: &str) -> String {
        match evaluate(text) {
            Ok(v) => format(v),
            Err(e) => alloc::format!("error: {e}"),
        }
    }

    #[test]
    fn arithmetic_and_precedence() {
        assert_eq!(eval("1+2*3"), "7");
        assert_eq!(eval("(1+2)*3"), "9");
        assert_eq!(eval("10-4-3"), "3", "subtraction is left-associative");
        assert_eq!(eval("100/10/5"), "2", "division is left-associative");
        assert_eq!(eval("2*3+4*5"), "26");
        assert_eq!(eval("7%4"), "3");
        assert_eq!(eval("8 \u{f7} 2 \u{d7} 3"), "12");
        assert_eq!(eval("  12 +  30 "), "42");
    }

    #[test]
    fn decimals_and_display() {
        assert_eq!(eval("0.1+0.2"), "0.3");
        assert_eq!(eval("1/3"), "0.3333333333");
        assert_eq!(eval("2.50*2"), "5");
        assert_eq!(eval(".5+.25"), "0.75");
        assert_eq!(eval("10/4"), "2.5");
        assert_eq!(eval("0*5"), "0");
        assert_eq!(eval("-0"), "0", "no negative zero");
        assert_eq!(eval("123456789*1000"), "123456789000");
    }

    #[test]
    fn unary_signs_and_nesting() {
        assert_eq!(eval("-5+3"), "-2");
        assert_eq!(eval("-(2+3)"), "-5");
        assert_eq!(eval("2*-3"), "-6");
        assert_eq!(eval("--4"), "4");
        assert_eq!(eval("+7"), "7");
        assert_eq!(eval("((((1))))"), "1");
        assert_eq!(eval("2*(3+(4-1))"), "12");
    }

    #[test]
    fn errors_are_specific() {
        assert_eq!(eval("1/0"), "error: Cannot divide by zero");
        assert_eq!(eval("5%0"), "error: Cannot divide by zero");
        assert_eq!(eval("1/(2-2)"), "error: Cannot divide by zero");
        assert_eq!(eval(""), "error: Type an expression");
        assert_eq!(eval("   "), "error: Type an expression");
        assert_eq!(eval("2+"), "error: The expression is incomplete");
        assert_eq!(eval("(2+3"), "error: The expression is incomplete");
        assert_eq!(eval("2+3)"), "error: Unexpected ')' at position 4");
        assert_eq!(eval("*5"), "error: Expected a number or '(' at position 1");
        assert_eq!(eval("1.2.3"), "error: Not a valid number at position 1");
        assert_eq!(eval("."), "error: Not a valid number at position 1");
        assert_eq!(eval("2x"), "error: Unexpected 'x' at position 2");
        assert_eq!(eval("2 3"), "error: Unexpected '3' at position 3");
        assert_eq!(eval("1+abc"), "error: Unexpected 'a' at position 3");
        assert_eq!(eval("1e5"), "error: Unexpected 'e' at position 2", "no scientific input");
    }

    #[test]
    fn limits_protect_the_calculator() {
        let deep = "(".repeat(200) + "1" + &")".repeat(200);
        assert_eq!(eval(&deep), "error: Expression is longer than 200 characters");
        let nested = "(".repeat(90) + "1" + &")".repeat(90);
        assert_eq!(eval(&nested), "error: Too many nested parentheses");
        let signs = "-".repeat(150) + "1";
        assert_eq!(eval(&signs), "error: Too many nested parentheses");
        let long = "1+".repeat(150) + "1";
        assert_eq!(eval(&long), "error: Expression is longer than 200 characters");
        // The length limit keeps results far below the overflow point; the check is defensive.
        assert!(eval(&("9".repeat(100) + "*" + &"9".repeat(99))).contains('e'));
    }

    #[test]
    fn large_and_small_results_use_scientific_form() {
        assert_eq!(eval("1000000*1000000*1000000"), "1e18");
        assert_eq!(eval("1/10000000000000"), "1e-13");
    }

    #[test]
    fn arbitrary_text_never_panics() {
        let alphabet: [char; 16] = ['0', '1', '9', '.', '+', '-', '*', '/', '%', '(', ')', ' ', 'x', '\u{d7}', '\u{f7}', 'e'];
        let mut state = 0x9e37_79b9u32;
        for _ in 0..4000 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let len = (state >> 28) as usize + 1;
            let text: String = (0..len)
                .map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    alphabet[(state >> 24) as usize % alphabet.len()]
                })
                .collect();
            let _ = evaluate(&text);
        }
    }
}
