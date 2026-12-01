//! Tiny `key = value` configuration format used for persisted settings.
//!
//! One entry per line; `#` starts a comment; keys and values are trimmed.
//! Unknown keys are preserved so newer settings survive a round trip through
//! older code.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// An ordered list of configuration entries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    entries: Vec<(String, String)>,
}

impl Config {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses configuration text. Malformed lines (no `=`) are skipped.
    pub fn parse(text: &str) -> Self {
        let entries = text
            .lines()
            .filter_map(|line| {
                let line = line.split('#').next().unwrap_or("").trim();
                let (key, value) = line.split_once('=')?;
                let key = key.trim();
                (!key.is_empty()).then(|| (key.to_string(), value.trim().to_string()))
            })
            .collect();
        Self { entries }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// Looks up a key and parses it.
    pub fn get_parsed<T: core::str::FromStr>(&self, key: &str) -> Option<T> {
        self.get(key)?.parse().ok()
    }

    /// Boolean values: `true`/`false`/`yes`/`no`/`on`/`off`/`1`/`0`.
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        match self.get(key)? {
            "true" | "yes" | "on" | "1" => Some(true),
            "false" | "no" | "off" | "0" => Some(false),
            _ => None,
        }
    }

    /// Sets a key, replacing any existing value.
    pub fn set(&mut self, key: &str, value: impl core::fmt::Display) {
        let value = value.to_string();
        match self.entries.iter_mut().find(|(k, _)| k == key) {
            Some(entry) => entry.1 = value,
            None => self.entries.push((key.to_string(), value)),
        }
    }

    /// Serialises to configuration text.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for (key, value) in &self.entries {
            out.push_str(key);
            out.push_str(" = ");
            out.push_str(value);
            out.push('\n');
        }
        out
    }
}

/// The value of the `Label:   value` line in generated status text, such as
/// `/sys/cpuinfo`. The label must match the whole text before the colon.
pub fn labelled<'a>(text: &'a str, label: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        (name.trim() == label).then(|| value.trim())
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn labelled_values_match_whole_labels() {
        let text = "Model name:   Fancy CPU @ 3.7GHz\nModel:        85\nBootloader:   Limine v12\nBootloader version: 12\n";
        assert_eq!(super::labelled(text, "Model name"), Some("Fancy CPU @ 3.7GHz"));
        assert_eq!(super::labelled(text, "Model"), Some("85"));
        assert_eq!(super::labelled(text, "Bootloader"), Some("Limine v12"));
        assert_eq!(super::labelled(text, "Boot"), None);
        assert_eq!(super::labelled(text, "Missing"), None);
        assert_eq!(super::labelled("no colon here", "no colon here"), None);
        assert_eq!(super::labelled("Key:\n", "Key"), Some(""));
    }

    use super::*;

    #[test]
    fn parses_entries_comments_and_whitespace() {
        let c = Config::parse("# header\naccent = 3\n  name=Stoat OS  # trailing\n\nbogus line\n=novalue\n");
        assert_eq!(c.get("accent"), Some("3"));
        assert_eq!(c.get("name"), Some("Stoat OS"));
        assert_eq!(c.get("bogus line"), None);
        assert_eq!(c.get_parsed::<usize>("accent"), Some(3));
        assert_eq!(c.get_parsed::<usize>("name"), None);
    }

    #[test]
    fn booleans() {
        let c = Config::parse("a=yes\nb=off\nc=maybe\nd=1");
        assert_eq!(c.get_bool("a"), Some(true));
        assert_eq!(c.get_bool("b"), Some(false));
        assert_eq!(c.get_bool("c"), None);
        assert_eq!(c.get_bool("d"), Some(true));
        assert_eq!(c.get_bool("missing"), None);
    }

    #[test]
    fn set_replaces_and_round_trips() {
        let mut c = Config::parse("a = 1\nunknown = keep me\n");
        c.set("a", 2);
        c.set("b", true);
        let text = c.render();
        assert_eq!(text, "a = 2\nunknown = keep me\nb = true\n");
        assert_eq!(Config::parse(&text), c);
    }

    #[test]
    fn last_duplicate_wins_on_lookup() {
        let c = Config::parse("k = old\nk = new\n");
        assert_eq!(c.get("k"), Some("new"));
    }
}
