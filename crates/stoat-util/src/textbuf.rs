//! Multi-line text buffer with cursor and selection — the editing model behind
//! Stoat Notes. Text is stored as lines of `char`s so cursor movement and
//! deletion are always on character boundaries.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// A position in the buffer: zero-based line and column (in characters).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Pos {
    pub const fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

#[derive(Clone, Debug)]
pub struct TextBuffer {
    lines: Vec<Vec<char>>,
    cursor: Pos,
    /// Other end of the selection while one exists.
    anchor: Option<Pos>,
    /// Column the cursor tries to return to when moving vertically.
    goal_col: usize,
    modified: bool,
}

impl Default for TextBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextBuffer {
    pub fn new() -> Self {
        Self { lines: vec![Vec::new()], cursor: Pos::default(), anchor: None, goal_col: 0, modified: false }
    }

    /// Builds a buffer from text. `\r\n` and lone `\r` are treated as `\n`.
    pub fn from_text(text: &str) -> Self {
        let mut lines: Vec<Vec<char>> = Vec::new();
        let mut current = Vec::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    lines.push(core::mem::take(&mut current));
                }
                '\n' => lines.push(core::mem::take(&mut current)),
                c => current.push(c),
            }
        }
        lines.push(current);
        Self { lines, cursor: Pos::default(), anchor: None, goal_col: 0, modified: false }
    }

    /// The whole text, lines joined with `\n`.
    pub fn to_text(&self) -> String {
        let mut out = String::with_capacity(self.char_count() + self.lines.len());
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.extend(line.iter());
        }
        out
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn line(&self, index: usize) -> &[char] {
        &self.lines[index]
    }

    /// Total characters, not counting line breaks.
    pub fn char_count(&self) -> usize {
        self.lines.iter().map(Vec::len).sum()
    }

    pub fn cursor(&self) -> Pos {
        self.cursor
    }

    pub fn is_modified(&self) -> bool {
        self.modified
    }

    pub fn mark_saved(&mut self) {
        self.modified = false;
    }

    fn clamp(&self, pos: Pos) -> Pos {
        let line = pos.line.min(self.lines.len() - 1);
        Pos { line, col: pos.col.min(self.lines[line].len()) }
    }

    /// Moves the cursor to `pos` (clamped). With `extend`, grows the selection.
    pub fn set_cursor(&mut self, pos: Pos, extend: bool) {
        let pos = self.clamp(pos);
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = pos;
        self.goal_col = pos.col;
        if self.anchor == Some(self.cursor) {
            self.anchor = None;
        }
    }

    /// The selection as an ordered `(start, end)` pair, if non-empty.
    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let anchor = self.anchor?;
        (anchor != self.cursor).then(|| if anchor < self.cursor { (anchor, self.cursor) } else { (self.cursor, anchor) })
    }

    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection()?;
        let mut out = String::new();
        for line in start.line..=end.line {
            let from = if line == start.line { start.col } else { 0 };
            let to = if line == end.line { end.col } else { self.lines[line].len() };
            if line > start.line {
                out.push('\n');
            }
            out.extend(self.lines[line][from..to].iter());
        }
        Some(out)
    }

    pub fn select_all(&mut self) {
        let last = self.lines.len() - 1;
        self.anchor = Some(Pos::new(0, 0));
        self.cursor = Pos::new(last, self.lines[last].len());
        self.goal_col = self.cursor.col;
        if self.anchor == Some(self.cursor) {
            self.anchor = None;
        }
    }

    /// Deletes the selection, leaving the cursor at its start. Returns whether
    /// anything was deleted.
    pub fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection() else { return false };
        if start.line == end.line {
            self.lines[start.line].drain(start.col..end.col);
        } else {
            let tail: Vec<char> = self.lines[end.line][end.col..].to_vec();
            self.lines[start.line].truncate(start.col);
            self.lines[start.line].extend(tail);
            self.lines.drain(start.line + 1..=end.line);
        }
        self.cursor = start;
        self.goal_col = start.col;
        self.anchor = None;
        self.modified = true;
        true
    }

    pub fn insert_char(&mut self, c: char) {
        self.delete_selection();
        if c == '\n' {
            let Pos { line, col } = self.cursor;
            let rest = self.lines[line].split_off(col);
            self.lines.insert(line + 1, rest);
            self.cursor = Pos::new(line + 1, 0);
        } else {
            self.lines[self.cursor.line].insert(self.cursor.col, c);
            self.cursor.col += 1;
        }
        self.goal_col = self.cursor.col;
        self.modified = true;
    }

    pub fn insert_str(&mut self, text: &str) {
        for c in text.chars() {
            if c != '\r' {
                self.insert_char(c);
            }
        }
    }

    /// Deletes the selection, or the character before the cursor.
    pub fn backspace(&mut self) {
        if self.delete_selection() {
            return;
        }
        let Pos { line, col } = self.cursor;
        if col > 0 {
            self.lines[line].remove(col - 1);
            self.cursor.col -= 1;
        } else if line > 0 {
            let removed = self.lines.remove(line);
            let prev_len = self.lines[line - 1].len();
            self.lines[line - 1].extend(removed);
            self.cursor = Pos::new(line - 1, prev_len);
        } else {
            return;
        }
        self.goal_col = self.cursor.col;
        self.modified = true;
    }

    /// Deletes the selection, or the character at the cursor.
    pub fn delete(&mut self) {
        if self.delete_selection() {
            return;
        }
        let Pos { line, col } = self.cursor;
        if col < self.lines[line].len() {
            self.lines[line].remove(col);
        } else if line + 1 < self.lines.len() {
            let next = self.lines.remove(line + 1);
            self.lines[line].extend(next);
        } else {
            return;
        }
        self.modified = true;
    }

    pub fn move_left(&mut self, extend: bool) {
        if !extend && let Some((start, _)) = self.selection() {
            return self.set_cursor(start, false);
        }
        let Pos { line, col } = self.cursor;
        let target = if col > 0 {
            Pos::new(line, col - 1)
        } else if line > 0 {
            Pos::new(line - 1, self.lines[line - 1].len())
        } else {
            Pos::new(0, 0)
        };
        self.set_cursor(target, extend);
    }

    pub fn move_right(&mut self, extend: bool) {
        if !extend && let Some((_, end)) = self.selection() {
            return self.set_cursor(end, false);
        }
        let Pos { line, col } = self.cursor;
        let target = if col < self.lines[line].len() {
            Pos::new(line, col + 1)
        } else if line + 1 < self.lines.len() {
            Pos::new(line + 1, 0)
        } else {
            self.cursor
        };
        self.set_cursor(target, extend);
    }

    /// Moves up or down by `delta` lines, keeping the goal column. Moving up
    /// from the first line goes to the start of the buffer, and down from the
    /// last line to its end, like most editors.
    pub fn move_vertical(&mut self, delta: isize, extend: bool) {
        let last = self.lines.len() - 1;
        if delta < 0 && self.cursor.line == 0 {
            return self.set_cursor(Pos::new(0, 0), extend);
        }
        if delta > 0 && self.cursor.line == last {
            return self.set_cursor(Pos::new(last, self.lines[last].len()), extend);
        }
        let goal = self.goal_col;
        let line = (self.cursor.line as isize + delta).clamp(0, last as isize) as usize;
        self.set_cursor(Pos::new(line, goal.min(self.lines[line].len())), extend);
        self.goal_col = goal;
    }

    pub fn home(&mut self, extend: bool) {
        self.set_cursor(Pos::new(self.cursor.line, 0), extend);
    }

    pub fn end(&mut self, extend: bool) {
        self.set_cursor(Pos::new(self.cursor.line, self.lines[self.cursor.line].len()), extend);
    }

    pub fn buffer_start(&mut self, extend: bool) {
        self.set_cursor(Pos::new(0, 0), extend);
    }

    pub fn buffer_end(&mut self, extend: bool) {
        let last = self.lines.len() - 1;
        self.set_cursor(Pos::new(last, self.lines[last].len()), extend);
    }

    /// Moves to the start of the previous word.
    pub fn word_left(&mut self, extend: bool) {
        let Pos { line, mut col } = self.cursor;
        if col == 0 {
            return self.move_left(extend);
        }
        let l = &self.lines[line];
        while col > 0 && !is_word(l[col - 1]) {
            col -= 1;
        }
        while col > 0 && is_word(l[col - 1]) {
            col -= 1;
        }
        self.set_cursor(Pos::new(line, col), extend);
    }

    /// Moves to the end of the next word.
    pub fn word_right(&mut self, extend: bool) {
        let Pos { line, mut col } = self.cursor;
        let l = &self.lines[line];
        if col >= l.len() {
            return self.move_right(extend);
        }
        while col < l.len() && !is_word(l[col]) {
            col += 1;
        }
        while col < l.len() && is_word(l[col]) {
            col += 1;
        }
        self.set_cursor(Pos::new(line, col), extend);
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Bounded edit history for an editor. A caller records one whole editing
/// action, so replacing a selection or inserting indentation undoes as a unit.
/// Cursor and selection are restored together with text. Navigation is ignored.
#[derive(Clone, Debug)]
pub struct TextHistory {
    undo: Vec<TextBuffer>,
    redo: Vec<TextBuffer>,
    saved: String,
    byte_budget: usize,
    entry_limit: usize,
}

impl TextHistory {
    pub fn new(buffer: &TextBuffer) -> Self {
        Self::with_limits(buffer, 2 * 1024 * 1024, 64)
    }

    pub fn with_limits(buffer: &TextBuffer, byte_budget: usize, entry_limit: usize) -> Self {
        Self { undo: Vec::new(), redo: Vec::new(), saved: buffer.to_text(), byte_budget, entry_limit }
    }

    /// Call after a successful file save. An undo across the save boundary
    /// becomes modified; redoing back to the saved content clears that flag.
    pub fn mark_saved(&mut self, buffer: &mut TextBuffer) {
        self.saved = buffer.to_text();
        buffer.mark_saved();
    }

    /// Records the state before an action if that action changed any text.
    /// No-op edits and cursor movement preserve the redo branch.
    pub fn record(&mut self, before: TextBuffer, after: &mut TextBuffer) {
        if before.lines == after.lines {
            return;
        }
        self.redo.clear();
        self.undo.push(before);
        self.trim();
        after.modified = after.to_text() != self.saved;
    }

    /// Like [`record`](Self::record), but with `merge` set the edit joins the
    /// previous undo step instead of starting a new one: typing a word is one
    /// step, not one per letter. Nothing merges into an empty history.
    pub fn record_merged(&mut self, before: TextBuffer, after: &mut TextBuffer, merge: bool) {
        if merge && !self.undo.is_empty() && before.lines != after.lines {
            self.redo.clear();
            after.modified = after.to_text() != self.saved;
            return;
        }
        self.record(before, after);
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self, buffer: &mut TextBuffer) -> bool {
        let Some(previous) = self.undo.pop() else { return false };
        self.redo.push(core::mem::replace(buffer, previous));
        buffer.modified = buffer.to_text() != self.saved;
        self.trim();
        true
    }

    pub fn redo(&mut self, buffer: &mut TextBuffer) -> bool {
        let Some(next) = self.redo.pop() else { return false };
        self.undo.push(core::mem::replace(buffer, next));
        buffer.modified = buffer.to_text() != self.saved;
        self.trim();
        true
    }

    fn footprint(buffer: &TextBuffer) -> usize {
        core::mem::size_of::<TextBuffer>()
            + buffer.lines.capacity() * core::mem::size_of::<Vec<char>>()
            + buffer.lines.iter().map(|line| line.capacity() * core::mem::size_of::<char>()).sum::<usize>()
    }

    fn trim(&mut self) {
        let mut bytes = self.undo.iter().chain(&self.redo).map(Self::footprint).sum::<usize>();
        while bytes > self.byte_budget || self.undo.len() + self.redo.len() > self.entry_limit {
            // Oldest undo entry is furthest in the past; redo entries at the
            // front are furthest in the future. Keep the nearest actions.
            let entries = if self.undo.len() >= self.redo.len() { &mut self.undo } else { &mut self.redo };
            if entries.is_empty() {
                break;
            }
            bytes -= Self::footprint(&entries.remove(0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> TextBuffer {
        let mut b = TextBuffer::new();
        b.insert_str(text);
        b
    }

    #[test]
    fn merged_edits_undo_as_one_step() {
        let mut buffer = TextBuffer::new();
        let mut history = TextHistory::new(&buffer);
        for (i, c) in "hello".chars().enumerate() {
            let before = buffer.clone();
            buffer.insert_char(c);
            history.record_merged(before, &mut buffer, i > 0);
        }
        assert_eq!(buffer.to_text(), "hello");
        assert!(history.undo(&mut buffer));
        assert_eq!(buffer.to_text(), "", "one undo removes the whole merged run");
        assert!(!history.can_undo());
        assert!(history.can_redo());
        assert!(history.redo(&mut buffer));
        assert_eq!(buffer.to_text(), "hello");
    }

    #[test]
    fn an_unmerged_edit_starts_a_new_step() {
        let mut buffer = TextBuffer::new();
        let mut history = TextHistory::new(&buffer);
        for word in ["ab", " cd"] {
            for (i, c) in word.chars().enumerate() {
                let before = buffer.clone();
                buffer.insert_char(c);
                history.record_merged(before, &mut buffer, i > 0);
            }
        }
        assert_eq!(buffer.to_text(), "ab cd");
        assert!(history.undo(&mut buffer));
        assert_eq!(buffer.to_text(), "ab");
        assert!(history.undo(&mut buffer));
        assert_eq!(buffer.to_text(), "");
    }

    #[test]
    fn merging_into_an_empty_history_still_records_the_edit() {
        let mut buffer = TextBuffer::new();
        let mut history = TextHistory::new(&buffer);
        let before = buffer.clone();
        buffer.insert_char('x');
        history.record_merged(before, &mut buffer, true);
        assert!(history.undo(&mut buffer));
        assert_eq!(buffer.to_text(), "");
    }

    #[test]
    fn typing_builds_lines() {
        let b = typed("hello\nworld");
        assert_eq!(b.to_text(), "hello\nworld");
        assert_eq!(b.line_count(), 2);
        assert_eq!(b.cursor(), Pos::new(1, 5));
        assert!(b.is_modified());
    }

    #[test]
    fn from_text_handles_line_endings() {
        let b = TextBuffer::from_text("a\r\nb\rc\n");
        assert_eq!(b.line_count(), 4);
        assert_eq!(b.to_text(), "a\nb\nc\n");
        assert!(!b.is_modified());
        assert_eq!(TextBuffer::from_text("").line_count(), 1);
    }

    #[test]
    fn backspace_joins_lines_and_stops_at_start() {
        let mut b = typed("ab\ncd");
        b.set_cursor(Pos::new(1, 0), false);
        b.backspace();
        assert_eq!(b.to_text(), "abcd");
        assert_eq!(b.cursor(), Pos::new(0, 2));
        b.set_cursor(Pos::new(0, 0), false);
        b.backspace();
        assert_eq!(b.to_text(), "abcd");
    }

    #[test]
    fn delete_joins_with_next_line() {
        let mut b = typed("ab\ncd");
        b.set_cursor(Pos::new(0, 2), false);
        b.delete();
        assert_eq!(b.to_text(), "abcd");
        b.buffer_end(false);
        b.delete();
        assert_eq!(b.to_text(), "abcd");
    }

    #[test]
    fn selection_replace_and_delete_across_lines() {
        let mut b = typed("one\ntwo\nthree");
        b.set_cursor(Pos::new(0, 1), false);
        b.set_cursor(Pos::new(2, 2), true);
        assert_eq!(b.selected_text().as_deref(), Some("ne\ntwo\nth"));
        b.insert_char('X');
        assert_eq!(b.to_text(), "oXree");
        assert_eq!(b.selection(), None);
    }

    #[test]
    fn selection_in_either_direction_is_ordered() {
        let mut b = typed("abcdef");
        b.set_cursor(Pos::new(0, 4), false);
        b.set_cursor(Pos::new(0, 1), true);
        assert_eq!(b.selection(), Some((Pos::new(0, 1), Pos::new(0, 4))));
        assert_eq!(b.selected_text().as_deref(), Some("bcd"));
        b.delete();
        assert_eq!(b.to_text(), "aef");
    }

    #[test]
    fn arrow_keys_collapse_selection_to_edges() {
        let mut b = typed("abcdef");
        b.set_cursor(Pos::new(0, 1), false);
        b.set_cursor(Pos::new(0, 4), true);
        b.move_left(false);
        assert_eq!(b.cursor(), Pos::new(0, 1));
        b.set_cursor(Pos::new(0, 4), true);
        b.move_right(false);
        assert_eq!(b.cursor(), Pos::new(0, 4));
        assert_eq!(b.selection(), None);
    }

    #[test]
    fn vertical_movement_keeps_the_goal_column() {
        let mut b = TextBuffer::from_text("long line here\nx\nanother long one");
        b.set_cursor(Pos::new(0, 9), false);
        b.move_vertical(1, false);
        assert_eq!(b.cursor(), Pos::new(1, 1), "clamped to the short line");
        b.move_vertical(1, false);
        assert_eq!(b.cursor(), Pos::new(2, 9), "returns to the goal column");
        b.move_vertical(1, false);
        assert_eq!(b.cursor(), Pos::new(2, 16), "moving down from the last line goes to its end");
        b.set_cursor(Pos::new(0, 3), false);
        b.move_vertical(-1, false);
        assert_eq!(b.cursor(), Pos::new(0, 0));
    }

    #[test]
    fn left_right_wrap_across_lines() {
        let mut b = TextBuffer::from_text("ab\ncd");
        b.set_cursor(Pos::new(0, 2), false);
        b.move_right(false);
        assert_eq!(b.cursor(), Pos::new(1, 0));
        b.move_left(false);
        assert_eq!(b.cursor(), Pos::new(0, 2));
        b.buffer_start(false);
        b.move_left(false);
        assert_eq!(b.cursor(), Pos::new(0, 0));
    }

    #[test]
    fn word_movement() {
        let mut b = TextBuffer::from_text("foo bar_baz  qux");
        b.word_right(false);
        assert_eq!(b.cursor().col, 3);
        b.word_right(false);
        assert_eq!(b.cursor().col, 11);
        b.word_left(false);
        assert_eq!(b.cursor().col, 4);
        b.word_left(false);
        assert_eq!(b.cursor().col, 0);
    }

    #[test]
    fn select_all_and_replace() {
        let mut b = typed("abc\ndef");
        b.select_all();
        assert_eq!(b.selected_text().as_deref(), Some("abc\ndef"));
        b.insert_str("new");
        assert_eq!(b.to_text(), "new");
    }

    #[test]
    fn modified_flag_tracks_edits() {
        let mut b = TextBuffer::from_text("abc");
        assert!(!b.is_modified());
        b.move_right(false);
        assert!(!b.is_modified(), "navigation does not modify");
        b.insert_char('x');
        assert!(b.is_modified());
        b.mark_saved();
        assert!(!b.is_modified());
    }

    #[test]
    fn unicode_is_edited_by_character() {
        let mut b = typed("h\u{00e9}llo \u{4e16}\u{754c}");
        b.backspace();
        assert_eq!(b.to_text(), "h\u{00e9}llo \u{4e16}");
        assert_eq!(b.char_count(), 7);
    }

    #[test]
    fn history_restores_multiline_selection_as_one_action() {
        let mut b = TextBuffer::from_text("one\ntwo\nthree");
        let mut history = TextHistory::new(&b);
        b.set_cursor(Pos::new(2, 2), false);
        b.set_cursor(Pos::new(0, 1), true);
        let before = b.clone();
        b.insert_str("new\ntext");
        history.record(before, &mut b);
        assert_eq!(b.to_text(), "onew\ntextree");
        assert!(history.undo(&mut b));
        assert_eq!(b.to_text(), "one\ntwo\nthree");
        assert_eq!(b.selected_text().as_deref(), Some("ne\ntwo\nth"));
        assert!(!b.is_modified());
        assert!(history.redo(&mut b));
        assert_eq!(b.to_text(), "onew\ntextree");
        assert!(b.is_modified());
    }

    #[test]
    fn history_tracks_save_boundary_and_new_edit_branch() {
        let mut b = TextBuffer::new();
        let mut h = TextHistory::new(&b);
        let before = b.clone();
        b.insert_str("saved");
        h.record(before, &mut b);
        h.mark_saved(&mut b);
        assert!(h.undo(&mut b));
        assert!(b.is_modified());
        assert!(h.redo(&mut b));
        assert!(!b.is_modified());
        assert!(h.undo(&mut b));
        let before = b.clone();
        b.insert_char('x');
        h.record(before, &mut b);
        assert!(!h.redo(&mut b), "editing after undo discards the abandoned future");
    }

    #[test]
    fn history_noops_preserve_redo_and_memory_is_bounded() {
        let mut b = TextBuffer::new();
        let mut h = TextHistory::with_limits(&b, 1024, 2);
        for ch in ['a', 'b', 'c', 'd'] {
            let before = b.clone();
            b.insert_char(ch);
            h.record(before, &mut b);
        }
        assert_eq!(h.undo.len(), 2);
        assert!(h.undo(&mut b));
        let before = b.clone();
        b.move_left(false);
        h.record(before, &mut b);
        assert!(h.redo(&mut b));
        assert_eq!(b.to_text(), "abcd");
        let mut tiny = TextHistory::with_limits(&b, 1, 64);
        let before = b.clone();
        b.insert_char('x');
        tiny.record(before, &mut b);
        assert!(tiny.undo.is_empty());
    }
}
