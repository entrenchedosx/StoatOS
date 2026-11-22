//! Text selection, search and word wrapping shared by Terminal and Notes.
//!
//! Everything here works on plain `char` offsets of logical lines, never on
//! pixels or on a particular wrap width, so a selection or a match stays
//! attached to the same text when the window is resized or the view scrolls.

use alloc::string::String;
use alloc::vec::Vec;

/// A place in a sequence of lines. `line` is an absolute, ever-increasing line
/// number (not an index), so it survives the oldest lines being discarded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: u64,
    pub col: usize,
}

impl Pos {
    pub const fn new(line: u64, col: usize) -> Self {
        Self { line, col }
    }
}

/// A selection between an anchor and a moving head, in either direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Pos,
    pub head: Pos,
}

impl Selection {
    pub const fn new(anchor: Pos) -> Self {
        Self { anchor, head: anchor }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// `(start, end)` with `start <= end`.
    pub fn ordered(&self) -> (Pos, Pos) {
        if self.anchor <= self.head { (self.anchor, self.head) } else { (self.head, self.anchor) }
    }

    /// The columns of line `line` selected, given that the line has `len`
    /// characters; `None` when nothing on it is selected. A line wholly inside
    /// a multi-line selection includes its newline as one extra column so the
    /// highlight reads as continuous.
    pub fn columns(&self, line: u64, len: usize) -> Option<(usize, usize)> {
        let (start, end) = self.ordered();
        if start == end || line < start.line || line > end.line {
            return None;
        }
        let from = if line == start.line { start.col.min(len) } else { 0 };
        let to = if line == end.line { end.col.min(len) } else { len + 1 };
        (from < to).then_some((from, to))
    }

    /// The selected text. `line_text(n)` returns the text of absolute line `n`
    /// or `None` if it no longer exists; vanished lines contribute nothing, so
    /// stale data is never copied.
    pub fn extract<'a>(&self, line_text: impl Fn(u64) -> Option<&'a str>) -> String {
        let (start, end) = self.ordered();
        let mut out = String::new();
        let mut line = start.line;
        let mut first = true;
        while line <= end.line {
            if let Some(text) = line_text(line) {
                if !first {
                    out.push('\n');
                }
                first = false;
                let len = text.chars().count();
                let from = if line == start.line { start.col.min(len) } else { 0 };
                let to = if line == end.line { end.col.min(len) } else { len };
                out.extend(text.chars().skip(from).take(to.saturating_sub(from)));
            }
            line += 1;
        }
        out
    }
}

/// Every non-overlapping match of `needle` in `hay`, as `(start, end)` char
/// offsets. Matching ignores case when `fold` is set (the usual Unicode
/// lowercase mapping, one char to one char). An empty needle matches nothing.
pub fn find_all(hay: &str, needle: &str, fold: bool) -> Vec<(usize, usize)> {
    let needle: Vec<char> = needle.chars().map(|c| lower(c, fold)).collect();
    if needle.is_empty() {
        return Vec::new();
    }
    let hay: Vec<char> = hay.chars().map(|c| lower(c, fold)).collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at + needle.len() <= hay.len() {
        if hay[at..at + needle.len()] == needle[..] {
            found.push((at, at + needle.len()));
            at += needle.len();
        } else {
            at += 1;
        }
    }
    found
}

fn lower(c: char, fold: bool) -> char {
    if !fold {
        return c;
    }
    let mut it = c.to_lowercase();
    match (it.next(), it.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}

/// Replaces every non-overlapping match of `needle` in `hay` with `with`.
/// Returns the new text and the number of replacements. An empty needle
/// changes nothing.
pub fn replace_all(hay: &str, needle: &str, with: &str, fold: bool) -> (String, usize) {
    let hits = find_all(hay, needle, fold);
    if hits.is_empty() {
        return (String::from(hay), 0);
    }
    let chars: Vec<char> = hay.chars().collect();
    let mut out = String::with_capacity(hay.len());
    let mut at = 0;
    for (start, end) in &hits {
        out.extend(chars[at..*start].iter());
        out.push_str(with);
        at = *end;
    }
    out.extend(chars[at..].iter());
    (out, hits.len())
}

/// The index of the first item to show when only `cap` of `count` items fit
/// and `selected` must stay visible (roughly centred).
pub fn window_start(count: usize, selected: usize, cap: usize) -> usize {
    if count <= cap { 0 } else { selected.saturating_sub(cap / 2).min(count - cap) }
}

/// `text` shortened to at most `max` characters, ending in an ellipsis when
/// cut, never splitting a character.
pub fn ellipsize(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return String::from(text);
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}

/// One clickable part of a path shown as breadcrumbs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crumb {
    pub label: String,
    /// Absolute path that clicking the crumb goes to.
    pub path: String,
}

/// Splits an absolute path into breadcrumbs: `/` first, then each component
/// with the path up to and including it. `/home/tiger` gives `/`, `home`, `tiger`.
pub fn crumbs(path: &str) -> Vec<Crumb> {
    let mut out = alloc::vec![Crumb { label: String::from("/"), path: String::from("/") }];
    let mut so_far = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        so_far.push('/');
        so_far.push_str(part);
        out.push(Crumb { label: String::from(part), path: so_far.clone() });
    }
    out
}

/// The first crumb to show when `widths` (one per crumb, in pixels) plus
/// `gap` pixels between neighbours must fit in `avail`: crumbs are dropped
/// from the left, and the last (current folder) is always kept.
pub fn first_visible_crumb(widths: &[i32], gap: i32, avail: i32) -> usize {
    let mut used = 0;
    let mut start = widths.len();
    for (i, w) in widths.iter().enumerate().rev() {
        let next = used + w + if used > 0 { gap } else { 0 };
        if next > avail && start < widths.len() {
            break;
        }
        used = next;
        start = i;
    }
    start.min(widths.len().saturating_sub(1))
}

/// Searches `(title, body)` topics for every whitespace-separated word of
/// `query` (case-insensitive). Returns topic indices, best first: a word in the
/// title counts five times a word in the body, and ties keep document order. An
/// empty query returns every topic in order.
pub fn search_topics(topics: &[(&str, &str)], query: &str) -> Vec<usize> {
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut scored: Vec<(usize, usize)> = Vec::new();
    for (index, (title, body)) in topics.iter().enumerate() {
        let mut score = 0;
        let mut all = true;
        for word in &words {
            let in_title = find_all(title, word, true).len();
            let in_body = find_all(body, word, true).len();
            if in_title + in_body == 0 {
                all = false;
                break;
            }
            score += in_title * 5 + in_body.min(5);
        }
        if all {
            scored.push((score, index));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, index)| index).collect()
}

/// Splits one logical line into display rows of at most `cols` characters
/// (plus one trailing space that may hang past the edge), breaking after
/// spaces where a word fits and in the middle of a word only when the word
/// alone is wider than a row. Returns `(start, end)` char
/// offsets covering the line exactly (no characters are dropped or added), so
/// wrapping never changes the document. An empty line is one empty row.
pub fn wrap_rows(line: &str, cols: usize) -> Vec<(usize, usize)> {
    let chars: Vec<char> = line.chars().collect();
    let cols = cols.max(1);
    let mut rows = Vec::new();
    let mut start = 0;
    while chars.len() - start > cols {
        let limit = start + cols;
        // Prefer to break after the last space that fits. A space just past the
        // edge may hang over it (it is invisible), so a row never starts with
        // the space that ended the previous one.
        let cut = chars[start..=limit].iter().rposition(|c| *c == ' ').map(|i| start + i + 1).filter(|cut| *cut > start);
        let end = cut.unwrap_or(limit);
        rows.push((start, end));
        start = end;
    }
    rows.push((start, chars.len()));
    rows
}

/// Which row of a wrapped line holds char offset `col`, and the offset within it.
pub fn locate(rows: &[(usize, usize)], col: usize) -> (usize, usize) {
    for (i, (start, end)) in rows.iter().enumerate() {
        let last = i + 1 == rows.len();
        if col < *end || last {
            return (i, col.saturating_sub(*start).min(end - start));
        }
    }
    (0, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of<'a>(lines: &'a [&'a str], base: u64) -> impl Fn(u64) -> Option<&'a str> {
        move |n| n.checked_sub(base).and_then(|i| lines.get(i as usize)).copied()
    }

    #[test]
    fn selection_orders_both_directions() {
        let mut s = Selection::new(Pos::new(5, 3));
        s.head = Pos::new(4, 9);
        assert_eq!(s.ordered(), (Pos::new(4, 9), Pos::new(5, 3)));
        assert!(!s.is_empty());
        assert!(Selection::new(Pos::new(1, 1)).is_empty());
    }

    #[test]
    fn extracts_across_lines_and_utf8() {
        let lines = ["alpha", "βeta γ", "omega"];
        let mut s = Selection::new(Pos::new(10, 2));
        s.head = Pos::new(12, 2);
        assert_eq!(s.extract(text_of(&lines, 10)), "pha\nβeta γ\nom");
        let r = Selection { anchor: s.head, head: s.anchor };
        assert_eq!(r.extract(text_of(&lines, 10)), "pha\nβeta γ\nom");
    }

    #[test]
    fn discarded_lines_contribute_nothing() {
        let lines = ["kept", "also"];
        let mut s = Selection::new(Pos::new(3, 0));
        s.head = Pos::new(11, 4);
        assert_eq!(s.extract(text_of(&lines, 10)), "kept\nalso");
    }

    #[test]
    fn columns_clip_to_each_line() {
        let mut s = Selection::new(Pos::new(0, 2));
        s.head = Pos::new(2, 1);
        assert_eq!(s.columns(0, 5), Some((2, 6)));
        assert_eq!(s.columns(1, 3), Some((0, 4)));
        assert_eq!(s.columns(2, 4), Some((0, 1)));
        assert_eq!(s.columns(3, 4), None);
        assert_eq!(Selection::new(Pos::new(0, 2)).columns(0, 5), None);
    }

    #[test]
    fn finds_matches_with_and_without_case() {
        assert_eq!(find_all("Foo foo FOO", "foo", true), [(0, 3), (4, 7), (8, 11)]);
        assert_eq!(find_all("Foo foo FOO", "foo", false), [(4, 7)]);
        assert_eq!(find_all("aaaa", "aa", false), [(0, 2), (2, 4)]);
        assert!(find_all("abc", "", true).is_empty());
        assert_eq!(find_all("Ünï Ünï", "ünï", true).len(), 2);
    }

    #[test]
    fn wrap_breaks_after_spaces_and_covers_the_line() {
        let line = "the quick brown fox";
        let rows = wrap_rows(line, 10);
        assert_eq!(rows, [(0, 10), (10, 19)]);
        let rebuilt: String = rows.iter().flat_map(|(a, b)| line.chars().skip(*a).take(b - a)).collect();
        assert_eq!(rebuilt, line);
        for width in 1..25 {
            let rows = wrap_rows(line, width);
            assert_eq!(rows.first().map(|r| r.0), Some(0));
            assert_eq!(rows.last().map(|r| r.1), Some(19));
            assert!(rows.windows(2).all(|w| w[0].1 == w[1].0));
            assert!(rows.iter().all(|(a, b)| b - a <= width + 1));
            assert!(rows.iter().all(|(a, b)| b - a <= width || line.chars().nth(b - 1) == Some(' ')));
        }
    }

    #[test]
    fn wrap_splits_long_words_and_keeps_empty_lines() {
        assert_eq!(wrap_rows("abcdefghij", 4), [(0, 4), (4, 8), (8, 10)]);
        assert_eq!(wrap_rows("", 8), [(0, 0)]);
        assert_eq!(wrap_rows("héllo wörld", 6), [(0, 6), (6, 11)]);
        // A space exactly at the edge stays with the row it ends.
        assert_eq!(wrap_rows("abcd efgh", 4), [(0, 5), (5, 9)]);
    }

    #[test]
    fn replace_all_counts_and_keeps_the_rest() {
        assert_eq!(replace_all("a-b-c", "-", "+", false), (String::from("a+b+c"), 2));
        assert_eq!(replace_all("Foo foo", "FOO", "x", true), (String::from("x x"), 2));
        assert_eq!(replace_all("Foo foo", "FOO", "x", false), (String::from("Foo foo"), 0));
        assert_eq!(replace_all("aaa", "aa", "b", false), (String::from("ba"), 1));
        assert_eq!(replace_all("héllo", "é", "ée", false), (String::from("héello"), 1));
        assert_eq!(replace_all("abc", "", "x", false), (String::from("abc"), 0));
        assert_eq!(replace_all("grow", "grow", "", false), (String::new(), 1));
    }

    #[test]
    fn window_start_keeps_the_selection_visible() {
        assert_eq!(window_start(3, 2, 8), 0);
        assert_eq!(window_start(20, 0, 8), 0);
        assert_eq!(window_start(20, 10, 8), 6);
        for selected in 0..20 {
            let start = window_start(20, selected, 8);
            assert!((start..start + 8).contains(&selected));
        }
    }

    #[test]
    fn ellipsize_cuts_on_character_boundaries() {
        assert_eq!(ellipsize("Files and Folders", 17), "Files and Folders");
        assert_eq!(ellipsize("日本語日本語日本語", 5).chars().count(), 5);
        assert!(ellipsize("a very long window title indeed", 10).ends_with('\u{2026}'));
        assert_eq!(ellipsize("abc", 0), "\u{2026}");
    }

    #[test]
    fn breadcrumbs_name_every_ancestor() {
        let c = crumbs("/home/tiger/Documents");
        let labels: Vec<&str> = c.iter().map(|c| c.label.as_str()).collect();
        let paths: Vec<&str> = c.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(labels, ["/", "home", "tiger", "Documents"]);
        assert_eq!(paths, ["/", "/home", "/home/tiger", "/home/tiger/Documents"]);
        assert_eq!(crumbs("/").len(), 1);
        assert_eq!(crumbs("//a//b/")[2].path, "/a/b");
    }

    #[test]
    fn breadcrumbs_drop_from_the_left_and_keep_the_current_folder() {
        let widths = [20, 50, 60, 80];
        assert_eq!(first_visible_crumb(&widths, 10, 1000), 0);
        assert_eq!(first_visible_crumb(&widths, 10, 240), 0);
        assert_eq!(first_visible_crumb(&widths, 10, 239), 1);
        assert_eq!(first_visible_crumb(&widths, 10, 209), 2);
        assert_eq!(first_visible_crumb(&widths, 10, 149), 3);
        assert_eq!(first_visible_crumb(&widths, 10, 5), 3, "the current folder always stays");
        assert_eq!(first_visible_crumb(&[], 10, 100), 0);
    }

    #[test]
    fn topic_search_ranks_titles_and_needs_every_word() {
        let topics = [
            ("Files", "Browse folders. Copy and paste files."),
            ("Terminal", "Run commands. Files can be listed with ls."),
            ("Notes", "Edit text"),
        ];
        assert_eq!(search_topics(&topics, ""), [0, 1, 2]);
        assert_eq!(search_topics(&topics, "files"), [0, 1], "a title match ranks first");
        assert_eq!(search_topics(&topics, "FILES ls"), [1]);
        assert_eq!(search_topics(&topics, "files zebra"), Vec::<usize>::new());
        assert_eq!(search_topics(&topics, "  edit  "), [2]);
    }

    #[test]
    fn locate_finds_row_and_offset() {
        let rows = wrap_rows("the quick brown fox", 10);
        assert_eq!(locate(&rows, 0), (0, 0));
        assert_eq!(locate(&rows, 10), (1, 0));
        assert_eq!(locate(&rows, 19), (1, 9));
    }
}
