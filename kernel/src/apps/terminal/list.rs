//! `;`, `&&` and `||` command lists for the Terminal shell.
//!
//! A line is split into commands here, before variable expansion, so every
//! command sees the state the ones before it left: an assignment or `$?`
//! earlier on the line reaches the commands after it. Each command's own
//! grammar (quoting, pipes, redirection) is [`stoat_util::cmdline`]'s job.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// How a command is joined to the one before it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ListOp {
    /// `;` (and the first command of a line): always run.
    Sequence,
    /// `&&`: run only if the command before it succeeded.
    And,
    /// `||`: run only if the command before it failed.
    Or,
}

impl ListOp {
    /// Whether a command guarded by this operator runs after `status`.
    pub fn allows(self, status: i64) -> bool {
        match self {
            Self::Sequence => true,
            Self::And => status == 0,
            Self::Or => status != 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListError {
    /// A `;`, `&&` or `||` with no command next to it.
    EmptyCommand,
    UnterminatedQuote,
    TrailingEscape,
}

impl fmt::Display for ListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::EmptyCommand => "missing command next to ;, && or ||",
            Self::UnterminatedQuote => "unterminated quote",
            Self::TrailingEscape => "line ends with a backslash",
        })
    }
}

/// Splits a command line into the commands joined by `;`, `&&` and `||`, without
/// expanding variables. Each item is one command's own text and the operator
/// that guards it; the first is always [`ListOp::Sequence`]. A separator inside
/// quotes or escaped with `\` is ordinary text. A trailing `;` is allowed; a
/// separator with no command next to it is an error.
pub fn split_list(line: &str) -> Result<Vec<(String, ListOp)>, ListError> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Quote {
        None,
        Single,
        Double,
    }

    fn finish(items: &mut Vec<(String, ListOp)>, text: &mut String, op: ListOp) -> Result<(), ListError> {
        let command = text.trim();
        if command.is_empty() {
            return Err(ListError::EmptyCommand);
        }
        items.push((String::from(command), op));
        text.clear();
        Ok(())
    }

    let mut items = Vec::new();
    let mut text = String::new();
    let mut quote = Quote::None;
    let mut next = ListOp::Sequence;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Quote::Single => {
                text.push(c);
                if c == '\'' {
                    quote = Quote::None;
                }
            }
            Quote::Double => {
                text.push(c);
                match c {
                    '"' => quote = Quote::None,
                    // The escape is kept: `cmdline` applies its own rules.
                    '\\' => text.extend(chars.next()),
                    _ => {}
                }
            }
            Quote::None => match c {
                '\'' => {
                    quote = Quote::Single;
                    text.push(c);
                }
                '"' => {
                    quote = Quote::Double;
                    text.push(c);
                }
                '\\' => {
                    text.push(c);
                    text.push(chars.next().ok_or(ListError::TrailingEscape)?);
                }
                ';' => {
                    finish(&mut items, &mut text, next)?;
                    next = ListOp::Sequence;
                }
                '&' if chars.peek() == Some(&'&') => {
                    chars.next();
                    finish(&mut items, &mut text, next)?;
                    next = ListOp::And;
                }
                '|' if chars.peek() == Some(&'|') => {
                    chars.next();
                    finish(&mut items, &mut text, next)?;
                    next = ListOp::Or;
                }
                c => text.push(c),
            },
        }
    }
    if quote != Quote::None {
        return Err(ListError::UnterminatedQuote);
    }
    if !text.trim().is_empty() {
        items.push((String::from(text.trim()), next));
    } else if matches!(next, ListOp::And | ListOp::Or) {
        // A list may end with `;`, but `a &&` has no second command.
        return Err(ListError::EmptyCommand);
    }
    Ok(items)
}
