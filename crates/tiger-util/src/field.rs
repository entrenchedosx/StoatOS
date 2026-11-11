//! A single-line text field model: UTF-8 text, a caret and an optional
//! selection, with the editing operations every field needs.
//!
//! The model owns no clipboard and no rendering; callers move text to and from
//! the clipboard with [`Field::selected_text`], [`Field::cut`] and
//! [`Field::insert_str`]. Positions are byte offsets that are always on a
//! `char` boundary, so no operation can split a UTF-8 sequence.

use alloc::string::String;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    pub text: String,
    /// Caret position (byte offset, char boundary).
    pub caret: usize,
    /// The other end of the selection; `None` means no selection.
    pub anchor: Option<usize>,
}

/// Upper bound on the text a field accepts, so pasting cannot exhaust memory.
pub const MAX_FIELD_BYTES: usize = 4096;

impl Field {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_text(text: &str) -> Self {
        let mut field = Self::new();
        field.set_text(text);
        field
    }

    /// Replaces the contents; the caret goes to the end and nothing is selected.
    pub fn set_text(&mut self, text: &str) {
        self.text = text.chars().filter(|c| !c.is_control()).collect();
        self.text.truncate(floor_boundary(&self.text, MAX_FIELD_BYTES));
        self.caret = self.text.len();
        self.anchor = None;
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    fn fix(&mut self) {
        self.caret = floor_boundary(&self.text, self.caret);
        if let Some(a) = self.anchor {
            self.anchor = Some(floor_boundary(&self.text, a));
        }
    }

    /// Selected byte range, if any and non-empty.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        let (lo, hi) = if a <= self.caret { (a, self.caret) } else { (self.caret, a) };
        (lo != hi).then_some((lo.min(self.text.len()), hi.min(self.text.len())))
    }

    pub fn selected_text(&self) -> Option<&str> {
        self.selection().map(|(lo, hi)| &self.text[lo..hi])
    }

    /// Deletes the selection, returning whether there was one.
    pub fn delete_selection(&mut self) -> bool {
        self.fix();
        match self.selection() {
            Some((lo, hi)) => {
                self.text.drain(lo..hi);
                self.caret = lo;
                self.anchor = None;
                true
            }
            None => {
                self.anchor = None;
                false
            }
        }
    }

    /// Cuts the selection, returning its text.
    pub fn cut(&mut self) -> Option<String> {
        let text = self.selected_text().map(String::from)?;
        self.delete_selection();
        Some(text)
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.caret = self.text.len();
    }

    /// Inserts text at the caret, replacing any selection. Control characters
    /// (including line breaks) are dropped; the field stays within
    /// [`MAX_FIELD_BYTES`].
    pub fn insert_str(&mut self, s: &str) {
        self.fix();
        self.delete_selection();
        for c in s.chars().filter(|c| !c.is_control()) {
            if self.text.len() + c.len_utf8() > MAX_FIELD_BYTES {
                break;
            }
            self.text.insert(self.caret, c);
            self.caret += c.len_utf8();
        }
    }

    pub fn insert_char(&mut self, c: char) {
        let mut buf = [0u8; 4];
        self.insert_str(c.encode_utf8(&mut buf));
    }

    pub fn backspace(&mut self) {
        self.fix();
        if self.delete_selection() {
            return;
        }
        if let Some(prev) = self.prev_boundary(self.caret) {
            self.text.drain(prev..self.caret);
            self.caret = prev;
        }
    }

    pub fn delete(&mut self) {
        self.fix();
        if self.delete_selection() {
            return;
        }
        if let Some(next) = self.next_boundary(self.caret) {
            self.text.drain(self.caret..next);
        }
    }

    fn prev_boundary(&self, at: usize) -> Option<usize> {
        self.text[..at].char_indices().next_back().map(|(i, _)| i)
    }

    fn next_boundary(&self, at: usize) -> Option<usize> {
        self.text[at..].chars().next().map(|c| at + c.len_utf8())
    }

    fn begin_move(&mut self, extend: bool) {
        self.fix();
        if extend {
            self.anchor.get_or_insert(self.caret);
        }
    }

    pub fn left(&mut self, extend: bool) {
        if !extend && let Some((lo, _)) = self.selection() {
            self.caret = lo;
            self.anchor = None;
            return;
        }
        self.begin_move(extend);
        if let Some(prev) = self.prev_boundary(self.caret) {
            self.caret = prev;
        }
        self.finish_move(extend);
    }

    pub fn right(&mut self, extend: bool) {
        if !extend && let Some((_, hi)) = self.selection() {
            self.caret = hi;
            self.anchor = None;
            return;
        }
        self.begin_move(extend);
        if let Some(next) = self.next_boundary(self.caret) {
            self.caret = next;
        }
        self.finish_move(extend);
    }

    pub fn home(&mut self, extend: bool) {
        self.begin_move(extend);
        self.caret = 0;
        self.finish_move(extend);
    }

    pub fn end(&mut self, extend: bool) {
        self.begin_move(extend);
        self.caret = self.text.len();
        self.finish_move(extend);
    }

    pub fn word_left(&mut self, extend: bool) {
        self.begin_move(extend);
        while let Some(prev) = self.prev_boundary(self.caret) {
            if !self.text[prev..self.caret].chars().all(char::is_whitespace) {
                break;
            }
            self.caret = prev;
        }
        while let Some(prev) = self.prev_boundary(self.caret) {
            if self.text[prev..self.caret].chars().all(char::is_whitespace) {
                break;
            }
            self.caret = prev;
        }
        self.finish_move(extend);
    }

    pub fn word_right(&mut self, extend: bool) {
        self.begin_move(extend);
        while let Some(next) = self.next_boundary(self.caret) {
            if !self.text[self.caret..next].chars().all(char::is_whitespace) {
                break;
            }
            self.caret = next;
        }
        while let Some(next) = self.next_boundary(self.caret) {
            if self.text[self.caret..next].chars().all(char::is_whitespace) {
                break;
            }
            self.caret = next;
        }
        self.finish_move(extend);
    }

    fn finish_move(&mut self, extend: bool) {
        if !extend || self.anchor == Some(self.caret) {
            self.anchor = None;
        }
    }

    /// Moves the caret to the byte offset nearest `at` (for mouse clicks).
    pub fn set_caret(&mut self, at: usize, extend: bool) {
        self.begin_move(extend);
        self.caret = floor_boundary(&self.text, at);
        self.finish_move(extend);
    }
}

/// The largest char boundary of `s` that is at most `at`.
fn floor_boundary(s: &str, at: usize) -> usize {
    let mut at = at.min(s.len());
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_respect_utf8_boundaries() {
        let mut f = Field::new();
        f.insert_str("é日a");
        assert_eq!(f.caret, 6);
        f.left(false);
        f.backspace();
        assert_eq!(f.text, "éa");
        f.home(false);
        f.delete();
        assert_eq!(f.text, "a");
        assert_eq!(f.caret, 0);
    }

    #[test]
    fn selection_extend_replace_cut() {
        let mut f = Field::with_text("hello world");
        f.home(false);
        f.word_right(true);
        assert_eq!(f.selected_text(), Some("hello"));
        f.insert_str("bye");
        assert_eq!(f.text, "bye world");
        f.select_all();
        assert_eq!(f.cut().as_deref(), Some("bye world"));
        assert!(f.is_empty());
    }

    #[test]
    fn left_right_collapse_a_selection() {
        let mut f = Field::with_text("abcdef");
        f.home(false);
        f.right(true);
        f.right(true);
        assert_eq!(f.selection(), Some((0, 2)));
        f.right(false);
        assert_eq!((f.caret, f.anchor), (2, None));
        f.left(true);
        f.left(true);
        f.left(false);
        assert_eq!(f.caret, 0);
    }

    #[test]
    fn control_characters_and_overlong_text_are_refused() {
        let mut f = Field::new();
        f.insert_str("a\nb\tc\u{7}d");
        assert_eq!(f.text, "abcd");
        f.insert_str(&"x".repeat(MAX_FIELD_BYTES * 2));
        assert_eq!(f.text.len(), MAX_FIELD_BYTES);
        let mut g = Field::new();
        g.insert_str(&"é".repeat(MAX_FIELD_BYTES));
        assert!(g.text.len() <= MAX_FIELD_BYTES && g.text.is_char_boundary(g.text.len()));
    }

    #[test]
    fn word_movement_skips_runs_of_spaces() {
        let mut f = Field::with_text("ls  -la /tmp");
        f.word_left(false);
        assert_eq!(&f.text[f.caret..], "/tmp");
        f.word_left(false);
        assert_eq!(&f.text[f.caret..], "-la /tmp");
        f.word_right(false);
        assert_eq!(&f.text[..f.caret], "ls  -la");
    }

    #[test]
    fn stale_positions_are_repaired() {
        let mut f = Field::with_text("日本");
        f.caret = 1;
        f.anchor = Some(99);
        // The stale anchor clamps to the end, so the whole text was selected.
        f.insert_char('x');
        assert_eq!(f.text, "x");
        let mut g = Field::with_text("x日本");
        g.set_caret(2, false);
        assert_eq!(g.caret, 1, "a position inside a character moves back to its start");
    }
}
