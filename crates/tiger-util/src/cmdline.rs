//! Command-line parsing for the Tiger Terminal: quoting, escapes, variable
//! expansion (`$NAME`, `${NAME}`, `$?`, a leading `~`), output redirection
//! (`>` / `>>`), input redirection (`<`) and pipelines (`|`).

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// Output redirection target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Redirect {
    pub append: bool,
    pub target: String,
}

/// A parsed command line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Command {
    /// Command name followed by its arguments (the first stage of a pipeline).
    pub args: Vec<String>,
    pub redirect: Option<Redirect>,
    /// Standard input for the first stage (`< file`).
    pub input: Option<String>,
    /// The later stages of `a | b | c`, each a name followed by arguments.
    pub pipe: Vec<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    UnterminatedQuote,
    MissingRedirectTarget,
    TrailingEscape,
    /// A `|` with no command before or after it.
    EmptyPipeStage,
    /// `2>` or `&>` asked for a separate error stream; the Terminal merges it.
    SeparateStderr,
    /// `${` without the closing brace.
    UnterminatedVariable,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnterminatedQuote => "unterminated quote",
            Self::MissingRedirectTarget => "missing file name after redirection",
            Self::TrailingEscape => "line ends with a backslash",
            Self::EmptyPipeStage => "missing command next to |",
            Self::SeparateStderr => "error output is always shown with normal output; only 2>&1 is accepted",
            Self::UnterminatedVariable => "missing } after ${",
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Word(String),
    Redirect { append: bool },
    Input,
    Pipe,
}

/// Value of a variable by name, or `None` when it is not set.
pub type Lookup<'a> = &'a dyn Fn(&str) -> Option<String>;

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Expands the variable after a `$` into `word`.
fn expand(chars: &mut core::iter::Peekable<core::str::Chars<'_>>, env: Lookup<'_>, word: &mut String) -> Result<(), ParseError> {
    let name = match chars.peek().copied() {
        Some('?') => {
            chars.next();
            String::from("?")
        }
        Some('{') => {
            chars.next();
            let mut name = String::new();
            loop {
                match chars.next() {
                    Some('}') => break,
                    Some(c) => name.push(c),
                    None => return Err(ParseError::UnterminatedVariable),
                }
            }
            name
        }
        Some(c) if is_name_char(c) && !c.is_ascii_digit() => {
            let mut name = String::new();
            while let Some(&c) = chars.peek() {
                if !is_name_char(c) {
                    break;
                }
                name.push(c);
                chars.next();
            }
            name
        }
        // A lone `$` is an ordinary character.
        _ => {
            word.push('$');
            return Ok(());
        }
    };
    if let Some(value) = env(&name) {
        word.push_str(&value);
    }
    Ok(())
}

fn tokenize(line: &str, env: Option<Lookup<'_>>) -> Result<Vec<Token>, ParseError> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => {
                if in_word {
                    tokens.push(Token::Word(core::mem::take(&mut word)));
                    in_word = false;
                }
            }
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => word.push(c),
                        None => return Err(ParseError::UnterminatedQuote),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('$') if env.is_some() => expand(&mut chars, env.unwrap(), &mut word)?,
                        Some('\\') => match chars.next() {
                            Some('n') => word.push('\n'),
                            Some('t') => word.push('\t'),
                            Some(c @ ('"' | '\\' | '$')) => word.push(c),
                            Some(c) => {
                                word.push('\\');
                                word.push(c);
                            }
                            None => return Err(ParseError::UnterminatedQuote),
                        },
                        Some(c) => word.push(c),
                        None => return Err(ParseError::UnterminatedQuote),
                    }
                }
            }
            '\\' => {
                in_word = true;
                word.push(chars.next().ok_or(ParseError::TrailingEscape)?);
            }
            '$' if env.is_some() => {
                in_word = true;
                expand(&mut chars, env.unwrap(), &mut word)?;
            }
            '~' if env.is_some() && !in_word && matches!(chars.peek(), None | Some('/') | Some(' ') | Some('\t')) => {
                in_word = true;
                word.push_str(&env.unwrap()("HOME").unwrap_or_else(|| String::from("~")));
            }
            '2' if env.is_some() && !in_word && chars.peek() == Some(&'>') => {
                chars.next();
                let rest: String = chars.clone().take(2).collect();
                if rest == "&1" {
                    chars.next();
                    chars.next();
                } else {
                    return Err(ParseError::SeparateStderr);
                }
            }
            '&' if env.is_some() && !in_word && chars.peek() == Some(&'>') => return Err(ParseError::SeparateStderr),
            '>' => {
                if in_word {
                    tokens.push(Token::Word(core::mem::take(&mut word)));
                    in_word = false;
                }
                let append = chars.peek() == Some(&'>');
                if append {
                    chars.next();
                }
                tokens.push(Token::Redirect { append });
            }
            '<' | '|' => {
                if in_word {
                    tokens.push(Token::Word(core::mem::take(&mut word)));
                    in_word = false;
                }
                tokens.push(if c == '<' { Token::Input } else { Token::Pipe });
            }
            c => {
                in_word = true;
                word.push(c);
            }
        }
    }
    if in_word {
        tokens.push(Token::Word(word));
    }
    Ok(tokens)
}

/// Parses one command line without variable expansion. An empty line yields a
/// command with no arguments.
pub fn parse(line: &str) -> Result<Command, ParseError> {
    parse_tokens(tokenize(line, None)?)
}

/// Parses a command line, expanding `$NAME`, `${NAME}`, `$?` (outside single
/// quotes) and a leading `~` through `env`. An unset variable expands to
/// nothing. The result is not split into words again, so a value with spaces
/// stays one argument.
pub fn parse_with(line: &str, env: Lookup<'_>) -> Result<Command, ParseError> {
    parse_tokens(tokenize(line, Some(env))?)
}

fn parse_tokens(tokens: Vec<Token>) -> Result<Command, ParseError> {
    let mut command = Command::default();
    let mut tokens = tokens.into_iter();
    let mut stage: Vec<String> = Vec::new();
    let mut piped = false;
    while let Some(token) = tokens.next() {
        match token {
            Token::Word(w) => stage.push(w),
            Token::Redirect { append } => match tokens.next() {
                Some(Token::Word(target)) => command.redirect = Some(Redirect { append, target }),
                _ => return Err(ParseError::MissingRedirectTarget),
            },
            Token::Input => match tokens.next() {
                Some(Token::Word(target)) => command.input = Some(target),
                _ => return Err(ParseError::MissingRedirectTarget),
            },
            Token::Pipe => {
                if stage.is_empty() {
                    return Err(ParseError::EmptyPipeStage);
                }
                if piped {
                    command.pipe.push(core::mem::take(&mut stage));
                } else {
                    command.args = core::mem::take(&mut stage);
                    piped = true;
                }
            }
        }
    }
    if piped {
        if stage.is_empty() {
            return Err(ParseError::EmptyPipeStage);
        }
        command.pipe.push(stage);
    } else {
        command.args = stage;
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        parse(line).unwrap().args
    }

    #[test]
    fn splits_on_whitespace() {
        assert_eq!(args("ls  -l   /etc"), ["ls", "-l", "/etc"]);
        assert_eq!(args("   "), Vec::<String>::new());
        assert_eq!(args(""), Vec::<String>::new());
    }

    #[test]
    fn quotes_group_words() {
        assert_eq!(args(r#"echo "hello world" 'a  b'"#), ["echo", "hello world", "a  b"]);
        assert_eq!(args(r#"echo "say \"hi\"""#), ["echo", r#"say "hi""#]);
        assert_eq!(args(r"echo 'no \n escapes'"), ["echo", r"no \n escapes"]);
        assert_eq!(args(r#"echo "a\nb""#), ["echo", "a\nb"]);
        assert_eq!(args("echo ''"), ["echo", ""], "an empty quoted string is still an argument");
        assert_eq!(args(r#"echo pre"mid dle"post"#), ["echo", "premid dlepost"]);
    }

    #[test]
    fn backslash_escapes_outside_quotes() {
        assert_eq!(args(r"echo a\ b"), ["echo", "a b"]);
        assert_eq!(args(r"echo \>"), ["echo", ">"]);
    }

    #[test]
    fn redirection() {
        let c = parse("echo hi > /tmp/out").unwrap();
        assert_eq!(c.args, ["echo", "hi"]);
        assert_eq!(c.redirect, Some(Redirect { append: false, target: "/tmp/out".into() }));
        let c = parse("echo hi>>log.txt").unwrap();
        assert_eq!(c.args, ["echo", "hi"]);
        assert_eq!(c.redirect, Some(Redirect { append: true, target: "log.txt".into() }));
        assert_eq!(args(r#"echo ">" not redirect"#), ["echo", ">", "not", "redirect"]);
    }

    #[test]
    fn pipelines_and_input_redirection() {
        let c = parse("c-gen 100 | c-count").unwrap();
        assert_eq!(c.args, ["c-gen", "100"]);
        assert_eq!(c.pipe, [vec!["c-count".to_string()]]);
        let c = parse("a x|b y | c > out.txt < in.txt").unwrap();
        assert_eq!(c.args, ["a", "x"]);
        assert_eq!(c.pipe, [vec!["b".to_string(), "y".to_string()], vec!["c".to_string()]]);
        assert_eq!(c.redirect, Some(Redirect { append: false, target: "out.txt".into() }));
        assert_eq!(c.input.as_deref(), Some("in.txt"));
        let c = parse("cat < /etc/motd").unwrap();
        assert_eq!((c.args.as_slice(), c.input.as_deref(), c.pipe.len()), (&["cat".to_string()][..], Some("/etc/motd"), 0));
        assert!(parse("echo hi").unwrap().pipe.is_empty());
        assert_eq!(args(r#"echo "a|b" 'c<d' e\|f"#), ["echo", "a|b", "c<d", "e|f"], "quoted and escaped metacharacters stay words");
    }

    fn env(name: &str) -> Option<String> {
        match name {
            "HOME" => Some("/home/tiger".into()),
            "NAME" => Some("Ada Lovelace".into()),
            "?" => Some("3".into()),
            _ => None,
        }
    }

    fn expanded(line: &str) -> Vec<String> {
        parse_with(line, &env).unwrap().args
    }

    #[test]
    fn variables_expand_outside_single_quotes() {
        assert_eq!(expanded("echo $NAME"), ["echo", "Ada Lovelace"]);
        assert_eq!(expanded("echo ${NAME}s"), ["echo", "Ada Lovelaces"]);
        assert_eq!(expanded(r#"echo "hi $NAME""#), ["echo", "hi Ada Lovelace"]);
        assert_eq!(expanded("echo '$NAME'"), ["echo", "$NAME"]);
        assert_eq!(expanded(r"echo \$NAME"), ["echo", "$NAME"]);
        assert_eq!(expanded("echo $?"), ["echo", "3"]);
        assert_eq!(expanded("echo $UNSET end"), ["echo", "", "end"]);
        assert_eq!(expanded("echo $"), ["echo", "$"]);
        assert_eq!(expanded("echo $1"), ["echo", "$1"]);
        assert_eq!(args("echo $NAME"), ["echo", "$NAME"], "plain parse keeps the dollar");
    }

    #[test]
    fn tilde_and_stderr_merge() {
        assert_eq!(expanded("cd ~"), ["cd", "/home/tiger"]);
        assert_eq!(expanded("ls ~/Desktop"), ["ls", "/home/tiger/Desktop"]);
        assert_eq!(expanded("echo a~b"), ["echo", "a~b"]);
        assert_eq!(expanded("c-hello 2>&1"), ["c-hello"]);
        assert_eq!(parse_with("c-hello 2>err.txt", &env), Err(ParseError::SeparateStderr));
        assert_eq!(parse_with("c-hello &>out", &env), Err(ParseError::SeparateStderr));
        assert_eq!(expanded("echo 2 > /tmp/x"), ["echo", "2"], "a bare 2 is an ordinary argument");
        assert_eq!(parse_with("echo ${NAME", &env), Err(ParseError::UnterminatedVariable));
    }

    #[test]
    fn errors() {
        assert_eq!(parse("| b"), Err(ParseError::EmptyPipeStage));
        assert_eq!(parse("a |"), Err(ParseError::EmptyPipeStage));
        assert_eq!(parse("a | | b"), Err(ParseError::EmptyPipeStage));
        assert_eq!(parse("a <"), Err(ParseError::MissingRedirectTarget));
        assert_eq!(parse("echo 'oops"), Err(ParseError::UnterminatedQuote));
        assert_eq!(parse("echo \"oops"), Err(ParseError::UnterminatedQuote));
        assert_eq!(parse("echo hi >"), Err(ParseError::MissingRedirectTarget));
        assert_eq!(parse("echo hi > >"), Err(ParseError::MissingRedirectTarget));
        assert_eq!(parse("echo \\"), Err(ParseError::TrailingEscape));
    }
}
