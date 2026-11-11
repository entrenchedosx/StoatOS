//! Single-line editor with history, used by the terminal prompt.

use alloc::string::String;
use alloc::vec::Vec;

/// Most history entries retained.
pub const MAX_HISTORY: usize = 100;

#[derive(Clone, Debug, Default)]
pub struct LineEditor {
    buffer: Vec<char>,
    cursor: usize,
    history: Vec<String>,
    /// Index into `history` while browsing it.
    browsing: Option<usize>,
    /// The in-progress line stashed while browsing history.
    stash: String,
}

impl LineEditor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(&self) -> String {
        self.buffer.iter().collect()
    }

    pub fn chars(&self) -> &[char] {
        &self.buffer
    }

    /// Cursor position in characters.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    pub fn history(&self) -> &[String] {
        &self.history
    }

    fn leave_history(&mut self) {
        self.browsing = None;
    }

    pub fn insert(&mut self, c: char) {
        self.leave_history();
        self.buffer.insert(self.cursor, c);
        self.cursor += 1;
    }

    pub fn insert_str(&mut self, s: &str) {
        for c in s.chars().filter(|c| !c.is_control()) {
            self.insert(c);
        }
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.leave_history();
            self.cursor -= 1;
            self.buffer.remove(self.cursor);
        }
    }

    pub fn delete(&mut self) {
        if self.cursor < self.buffer.len() {
            self.leave_history();
            self.buffer.remove(self.cursor);
        }
    }

    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.buffer.len());
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.buffer.len();
    }

    /// Ctrl+U: deletes everything before the cursor.
    pub fn kill_to_start(&mut self) {
        self.leave_history();
        self.buffer.drain(..self.cursor);
        self.cursor = 0;
    }

    /// Ctrl+K: deletes everything from the cursor to the end.
    pub fn kill_to_end(&mut self) {
        self.leave_history();
        self.buffer.truncate(self.cursor);
    }

    /// Ctrl+W: deletes the word before the cursor.
    pub fn kill_word(&mut self) {
        self.leave_history();
        let mut start = self.cursor;
        while start > 0 && self.buffer[start - 1] == ' ' {
            start -= 1;
        }
        while start > 0 && self.buffer[start - 1] != ' ' {
            start -= 1;
        }
        self.buffer.drain(start..self.cursor);
        self.cursor = start;
    }

    /// Ctrl+Left: moves to the start of the previous word.
    pub fn word_left(&mut self) {
        while self.cursor > 0 && self.buffer[self.cursor - 1] == ' ' {
            self.cursor -= 1;
        }
        while self.cursor > 0 && self.buffer[self.cursor - 1] != ' ' {
            self.cursor -= 1;
        }
    }

    /// Ctrl+Right: moves past the end of the next word.
    pub fn word_right(&mut self) {
        while self.cursor < self.buffer.len() && self.buffer[self.cursor] == ' ' {
            self.cursor += 1;
        }
        while self.cursor < self.buffer.len() && self.buffer[self.cursor] != ' ' {
            self.cursor += 1;
        }
    }

    /// Ctrl+Delete: deletes the word after the cursor.
    pub fn delete_word_forward(&mut self) {
        self.leave_history();
        let start = self.cursor;
        self.word_right();
        self.buffer.drain(start..self.cursor);
        self.cursor = start;
    }

    /// Up arrow: recalls the previous history entry.
    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let index = match self.browsing {
            None => {
                self.stash = self.text();
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.browsing = Some(index);
        self.load(self.history[index].clone());
    }

    /// Down arrow: moves towards newer entries and finally back to the stash.
    pub fn history_next(&mut self) {
        match self.browsing {
            None => {}
            Some(i) if i + 1 < self.history.len() => {
                self.browsing = Some(i + 1);
                self.load(self.history[i + 1].clone());
            }
            Some(_) => {
                self.browsing = None;
                let stash = core::mem::take(&mut self.stash);
                self.load(stash);
            }
        }
    }

    fn load(&mut self, text: String) {
        self.buffer = text.chars().collect();
        self.cursor = self.buffer.len();
    }

    /// Finishes the line: returns its text, clears the editor and records the
    /// line in the history (blank lines and immediate repeats are skipped).
    pub fn submit(&mut self) -> String {
        let text = self.text();
        if !text.trim().is_empty() && self.history.last() != Some(&text) {
            if self.history.len() == MAX_HISTORY {
                self.history.remove(0);
            }
            self.history.push(text.clone());
        }
        self.buffer.clear();
        self.cursor = 0;
        self.browsing = None;
        self.stash.clear();
        text
    }

    /// Discards the current line (Ctrl+C) without recording it.
    pub fn cancel(&mut self) {
        self.buffer.clear();
        self.cursor = 0;
        self.browsing = None;
        self.stash.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor_with(text: &str) -> LineEditor {
        let mut e = LineEditor::new();
        e.insert_str(text);
        e
    }

    #[test]
    fn word_movement_and_forward_delete() {
        let mut e = editor_with("ls  -la /tmp");
        e.word_left();
        assert_eq!(e.cursor(), 8);
        e.word_left();
        assert_eq!(e.cursor(), 4);
        e.word_right();
        assert_eq!(e.cursor(), 7);
        e.home();
        e.delete_word_forward();
        assert_eq!(e.text(), "  -la /tmp");
        e.word_left();
        assert_eq!(e.cursor(), 0);
    }

    #[test]
    fn inserts_and_edits_at_the_cursor() {
        let mut e = editor_with("helo");
        e.left();
        e.insert('l');
        assert_eq!(e.text(), "hello");
        e.home();
        e.delete();
        assert_eq!(e.text(), "ello");
        e.end();
        e.backspace();
        assert_eq!(e.text(), "ell");
        assert_eq!(e.cursor(), 3);
    }

    #[test]
    fn cursor_is_bounded() {
        let mut e = editor_with("ab");
        e.right();
        assert_eq!(e.cursor(), 2);
        e.home();
        e.left();
        assert_eq!(e.cursor(), 0);
        e.backspace();
        assert_eq!(e.text(), "ab");
    }

    #[test]
    fn kill_commands() {
        let mut e = editor_with("one two three");
        e.kill_word();
        assert_eq!(e.text(), "one two ");
        e.kill_word();
        assert_eq!(e.text(), "one ");
        let mut e = editor_with("hello world");
        for _ in 0..5 {
            e.left();
        }
        e.kill_to_start();
        assert_eq!(e.text(), "world");
        e.kill_to_end();
        assert_eq!(e.text(), "");
    }

    #[test]
    fn history_browsing_round_trip() {
        let mut e = LineEditor::new();
        for line in ["first", "second", "third"] {
            e.insert_str(line);
            assert_eq!(e.submit(), line);
        }
        e.insert_str("draft");
        e.history_prev();
        assert_eq!(e.text(), "third");
        e.history_prev();
        assert_eq!(e.text(), "second");
        e.history_prev();
        e.history_prev();
        assert_eq!(e.text(), "first", "stops at the oldest entry");
        e.history_next();
        assert_eq!(e.text(), "second");
        e.history_next();
        e.history_next();
        assert_eq!(e.text(), "draft", "returns to the line being typed");
        e.history_next();
        assert_eq!(e.text(), "draft");
    }

    #[test]
    fn history_skips_blanks_and_repeats() {
        let mut e = LineEditor::new();
        e.insert_str("   ");
        e.submit();
        e.insert_str("ls");
        e.submit();
        e.insert_str("ls");
        e.submit();
        assert_eq!(e.history(), ["ls"]);
    }

    #[test]
    fn editing_a_recalled_line_detaches_from_history() {
        let mut e = LineEditor::new();
        e.insert_str("echo hi");
        e.submit();
        e.history_prev();
        e.insert('!');
        assert_eq!(e.text(), "echo hi!");
        e.history_next();
        assert_eq!(e.text(), "echo hi!", "not browsing any more, so Down does nothing");
    }

    #[test]
    fn control_characters_are_not_inserted_by_insert_str() {
        let mut e = LineEditor::new();
        e.insert_str("a\tb\nc");
        assert_eq!(e.text(), "abc");
    }

    #[test]
    fn history_is_capped() {
        let mut e = LineEditor::new();
        for i in 0..MAX_HISTORY + 20 {
            e.insert_str(&alloc::format!("cmd{i}"));
            e.submit();
        }
        assert_eq!(e.history().len(), MAX_HISTORY);
        assert_eq!(e.history()[0], "cmd20");
    }
}
