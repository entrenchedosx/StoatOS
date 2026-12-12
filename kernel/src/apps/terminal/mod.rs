//! Stoat Terminal: an interactive command line over the kernel's services.

mod commands;
mod list;
// Package discovery is shared with the Apps window; kept out of `commands` so
// the shell's command table stays a table and not a catalogue parser.
pub mod pkg;

use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::color::Color;
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_input::{Button, Key, KeyEvent, PointerEvent, PointerKind};
use stoat_util::cmdline;
use stoat_util::exec::{MAX_OUTPUT, describe_status};
use stoat_util::lineedit::LineEditor;
use stoat_util::scroll;
use stoat_util::textsel::{self, Pos, Selection};
use stoat_vfs::{NodeKind, path};

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::clipboard;
use crate::ui::cursor::CursorKind;
use crate::ui::menu::{ContextMenu, MenuEvent, MenuItem};
use crate::ui::theme::{Fonts, metrics, palette};
use commands::{Flow, Out, Shell};
use list::ListOp;

/// Scrollback limit in logical lines.
const MAX_LINES: usize = 600;
const PADDING: i32 = metrics::SPACE_3;
const SCROLLBAR_W: i32 = metrics::SPACE_2;
const HOME: &str = "/home/stoat";

/// A run of text in one colour.
#[derive(Clone)]
pub struct Span {
    pub text: String,
    pub color: Color,
}

impl Span {
    pub fn new(text: impl Into<String>, color: Color) -> Self {
        Self { text: text.into(), color }
    }
}

/// One logical output line.
#[derive(Clone)]
pub struct Line {
    pub spans: Vec<Span>,
}

impl Line {
    pub fn plain(text: impl Into<String>, color: Color) -> Self {
        Self { spans: alloc::vec![Span::new(text, color)] }
    }

    fn char_len(&self) -> usize {
        self.spans.iter().map(|s| s.text.chars().count()).sum()
    }
}

/// Splits `line` into rows of at most `cols` characters, each a list of coloured segments.
fn span_width(row: &[Span]) -> usize {
    row.iter().map(|span| span.text.chars().count()).sum()
}

fn row_starts(rows: &[Vec<Span>]) -> Vec<usize> {
    let mut starts = Vec::with_capacity(rows.len());
    let mut start = 0usize;
    for row in rows {
        starts.push(start);
        start += span_width(row);
    }
    starts
}

fn wrap(line: &Line, cols: usize) -> Vec<Vec<Span>> {
    let mut rows: Vec<Vec<Span>> = alloc::vec![Vec::new()];
    let mut used = 0;
    for span in &line.spans {
        let mut buf = String::new();
        for ch in span.text.chars() {
            if used == cols {
                if !buf.is_empty() {
                    rows.last_mut().expect("row").push(Span::new(core::mem::take(&mut buf), span.color));
                }
                rows.push(Vec::new());
                used = 0;
            }
            // Tabs and other control characters occupy one cell as a space.
            buf.push(if ch.is_control() { ' ' } else { ch });
            used += 1;
        }
        if !buf.is_empty() {
            rows.last_mut().expect("row").push(Span::new(buf, span.color));
        }
    }
    rows
}

/// A foreground program (or pipeline) the Terminal is running. Its output is
/// polled from the event loop, so the desktop stays responsive and the program
/// can read what the user types.
struct RunningJob {
    job: crate::process::Job,
    stages: usize,
    redirect: Option<cmdline::Redirect>,
    /// Output kept for a `>` redirection instead of being shown.
    captured: Vec<u8>,
    /// Temporary file holding a builtin's output that feeds the first stage.
    temporary: Option<String>,
    first_line: Option<String>,
    command: String,
    /// Set when the first output byte has been seen (for the start-up figure).
    saw_output: bool,
    /// When a typed line was sent and no output has come back yet.
    input_sent_ms: Option<u64>,
}

/// Largest output kept for a redirection.
const MAX_CAPTURE: usize = 16 * MAX_OUTPUT;
/// Output bytes taken from a program per event-loop pass, so a program that
/// prints without end cannot starve the window's input.
const PUMP_BYTES: usize = 16 * 1024;
const BLINK_MS: u64 = 530;
/// Highlight for Find matches other than the selected one.
fn match_color() -> Color {
    palette::warning()
}

fn default_vars() -> Vec<(String, String)> {
    [("HOME", HOME), ("USER", "stoat"), ("PATH", "/bin:/home/stoat/bin"), ("TERM", "stoat"), ("SHELL", "/bin/stoat-terminal")]
        .into_iter()
        .map(|(name, value)| (String::from(name), String::from(value)))
        .collect()
}

/// One visible display row of the last paint, kept so pointer positions map
/// back to text.
#[derive(Clone, Copy)]
struct RowInfo {
    /// Absolute line number (see `Terminal::base`).
    line: u64,
    /// Character offset of the row's first cell within its logical line.
    start: usize,
    /// Characters on this row.
    len: usize,
    /// Characters in the whole logical line.
    line_len: usize,
}

/// One logical line's visual rows, cached for the current column width. A
/// paint used to clone and re-wrap every visible line; this retains the
/// wrapped spans and their starting offsets until the line or width changes.
struct WrappedLine {
    cols: usize,
    rows: Vec<Vec<Span>>,
    starts: Vec<usize>,
    line_len: usize,
}

/// A visual row in the cached history or in the prompt. Copying this small
/// reference is what replaces copying the row's spans on every paint.
#[derive(Clone, Copy)]
enum RowRef {
    Prompt(usize),
    Line {
        index: usize,
        row: usize,
    },
    /// Padding row for a caret beyond the end of a full prompt row.
    Empty,
}

/// The Find bar over the scrollback.
struct Find {
    query: String,
    /// Index into `hits` of the match shown, if any.
    current: Option<usize>,
    /// Every match: absolute line, start and end character offsets.
    hits: Vec<(u64, usize, usize)>,
}

pub struct Terminal {
    lines: Vec<Line>,
    /// Wrapped rows parallel to `lines`; `None` means it has not been painted
    /// at the current width yet.
    wrapped: Vec<Option<WrappedLine>>,
    /// Width `transcript_rows` was calculated for.
    layout_cols: usize,
    /// Rows the history occupies at `layout_cols`, used by the scrollbar
    /// without re-measuring every line on every paint.
    transcript_rows: usize,
    /// Absolute number of `lines[0]`: grows as old lines are discarded, so a
    /// selection or a search hit names the same text for as long as it exists.
    base: u64,
    selection: Option<Selection>,
    /// A mouse selection is being dragged.
    selecting: bool,
    last_click: Option<(u64, Pos)>,
    /// What the last paint drew, top to bottom.
    row_map: Vec<RowInfo>,
    /// Paint scratch buffers kept across paints; they hold only row
    /// references and geometry, so clearing them cannot keep text alive.
    visual: Vec<(RowInfo, RowRef)>,
    visible: Vec<(RowInfo, RowRef)>,
    find: Option<Find>,
    menu: ContextMenu,
    editor: LineEditor,
    cwd: String,
    vars: Vec<(String, String)>,
    /// Exit status of the last foreground command (`$?`).
    last_status: i64,
    /// Commands of the submitted line that have not run yet, each with the
    /// operator that guards it. Empty once the line has finished.
    pending: Vec<(String, ListOp)>,
    job: Option<RunningJob>,
    /// Output of the running program since its last newline (a prompt).
    partial: String,
    /// Bytes of an unfinished UTF-8 sequence at the end of the last read.
    utf8_tail: Vec<u8>,
    last_blink_ms: u64,
    /// Visual rows the view is scrolled up from the bottom.
    scroll_back: usize,
    size: Size,
    blink: bool,
    focused: bool,
    /// Where the block caret was last painted, so a blink can present only
    /// that cell instead of recomposing the whole window.
    caret_rect: Option<Rect>,
    /// Paints completed, for the bench-only paint attribution logs.
    #[cfg(feature = "paint-bench")]
    bench_paints: u32,
}

impl Default for Terminal {
    fn default() -> Self {
        Self::new()
    }
}

impl Terminal {
    pub fn new() -> Self {
        let mut term = Self {
            lines: Vec::new(),
            wrapped: Vec::new(),
            layout_cols: 0,
            transcript_rows: 0,
            base: 0,
            selection: None,
            selecting: false,
            last_click: None,
            row_map: Vec::new(),
            visual: Vec::new(),
            visible: Vec::new(),
            find: None,
            menu: ContextMenu::default(),
            editor: LineEditor::new(),
            cwd: String::from(HOME),
            vars: default_vars(),
            last_status: 0,
            pending: Vec::new(),
            job: None,
            partial: String::new(),
            utf8_tail: Vec::new(),
            last_blink_ms: 0,
            scroll_back: 0,
            size: AppKind::Terminal.default_size(),
            blink: true,
            focused: true,
            caret_rect: None,
            #[cfg(feature = "paint-bench")]
            bench_paints: 0,
        };
        term.lines.push(Line {
            spans: alloc::vec![
                Span::new("StoatOS", palette::TERM_OK),
                Span::new(alloc::format!(" {}", crate::sysinfo::Build::VERSION), palette::TERM_DIM)
            ],
        });
        term.lines.push(Line::plain("Type help to see the available commands.", palette::TERM_DIM));
        term.lines.push(Line::plain("", palette::TERM_TEXT));
        let (cell, line_h, _, _) = term.metrics();
        crate::log::info!("terminal", "metrics: cell={cell} line_h={line_h} padding={PADDING}");
        term
    }

    fn metrics(&self) -> (i32, i32, usize, usize) {
        let face = Fonts::MONO;
        let cell = face.cell_width();
        let line_h = face.line_height + 2;
        let cols = ((self.size.w - 2 * PADDING - SCROLLBAR_W) / cell).max(8) as usize;
        let rows = ((self.size.h - 2 * PADDING + 4 - self.find_inset(line_h)) / line_h).max(1) as usize;
        (cell, line_h, cols, rows)
    }

    /// Height the Find bar occupies above the output while it is open, so it
    /// never covers a row of the transcript.
    fn find_inset(&self, line_h: i32) -> i32 {
        if self.find.is_some() { line_h + 12 } else { 0 }
    }

    /// Where the first output row is drawn.
    fn top_pad(&self) -> i32 {
        PADDING + self.find_inset(Fonts::MONO.line_height + 2)
    }

    fn display_cwd(&self) -> String {
        match self.cwd.strip_prefix(HOME) {
            Some("") => String::from("~"),
            Some(rest) if rest.starts_with('/') => alloc::format!("~{rest}"),
            _ => self.cwd.clone(),
        }
    }

    /// What precedes the text being typed: the shell prompt, or, while a
    /// program runs, the unfinished line it printed (its own prompt).
    fn input_prefix(&self) -> Vec<Span> {
        if self.job.is_some() { alloc::vec![Span::new(self.partial.clone(), palette::TERM_TEXT)] } else { self.prompt_spans() }
    }

    fn lookup(&self, name: &str) -> Option<String> {
        if name == "?" {
            return Some(alloc::format!("{}", self.last_status));
        }
        commands::var(&self.vars, name).map(String::from)
    }

    fn prompt_spans(&self) -> Vec<Span> {
        alloc::vec![
            Span::new("stoat@stoatos", palette::TERM_OK),
            Span::new(":", palette::TERM_DIM),
            Span::new(self.display_cwd(), palette::TERM_DIR),
            Span::new("$ ", palette::TERM_DIM),
        ]
    }

    fn push(&mut self, line: Line) {
        // A view scrolled up stays on the same text while output arrives.
        if self.scroll_back > 0 {
            let (_, _, cols, _) = self.metrics();
            self.scroll_back += line.char_len().max(1).div_ceil(cols);
        }
        let added_rows = if self.layout_cols == 0 { 0 } else { line.char_len().max(1).div_ceil(self.layout_cols) };
        self.lines.push(line);
        self.wrapped.push(None);
        if self.layout_cols != 0 {
            self.transcript_rows += added_rows;
        }
        if self.lines.len() > MAX_LINES {
            let drop = self.lines.len() - MAX_LINES;
            self.lines.drain(..drop);
            self.wrapped.drain(..drop);
            self.base += drop as u64;
            self.transcript_rows = self.measure_transcript();
        }
    }

    /// Wraps and measures one history line once per width, then reuses it.
    /// Returns true when this call filled the cache.
    fn ensure_wrapped(&mut self, index: usize, cols: usize) -> bool {
        if self.wrapped.len() < self.lines.len() {
            self.wrapped.resize_with(self.lines.len(), || None);
        }
        if let Some(cached) = &self.wrapped[index]
            && cached.cols == cols
        {
            return false;
        }
        let line = &self.lines[index];
        let rows = wrap(line, cols);
        let starts = row_starts(&rows);
        self.wrapped[index] = Some(WrappedLine { cols, rows, starts, line_len: line.char_len() });
        true
    }

    fn measure_transcript(&self) -> usize {
        if self.layout_cols == 0 {
            return 0;
        }
        self.lines.iter().map(|line| line.char_len().max(1).div_ceil(self.layout_cols)).sum()
    }

    fn transcript_rows_for(&mut self, cols: usize) -> usize {
        if self.layout_cols != cols {
            self.layout_cols = cols;
            self.transcript_rows = self.measure_transcript();
        }
        self.transcript_rows
    }

    /// Empties the transcript. Absolute numbering continues, so nothing that
    /// pointed at the discarded lines can ever match new ones.
    fn clear_lines(&mut self) {
        self.base += self.lines.len() as u64;
        self.lines.clear();
        self.wrapped.clear();
        self.transcript_rows = 0;
        self.selection = None;
        self.selecting = false;
        self.find = None;
        self.scroll_back = 0;
    }

    /// Absolute number of the prompt line (the one after the transcript).
    fn prompt_abs(&self) -> u64 {
        self.base + self.lines.len() as u64
    }

    /// Text of an absolute line, or `None` once it has been discarded. The
    /// prompt line is the typed prompt plus the text being edited.
    fn line_string(&self, abs: u64) -> Option<String> {
        if abs == self.prompt_abs() {
            let mut text: String = self.input_prefix().iter().map(|s| s.text.as_str()).collect();
            text.push_str(&self.editor.text());
            return Some(text);
        }
        let index = abs.checked_sub(self.base)? as usize;
        self.lines.get(index).map(|line| line.spans.iter().map(|s| s.text.as_str()).collect())
    }

    /// The selected text, exactly as shown (nothing from discarded lines).
    fn selected_text(&self) -> Option<String> {
        let selection = self.selection.filter(|s| !s.is_empty())?;
        let (start, end) = selection.ordered();
        let texts: Vec<(u64, String)> =
            (start.line..=end.line.min(self.prompt_abs())).filter_map(|n| Some((n, self.line_string(n)?))).collect();
        let text = selection.extract(|n| texts.iter().find(|(line, _)| *line == n).map(|(_, text)| text.as_str()));
        (!text.is_empty()).then_some(text)
    }

    fn copy_selection(&mut self) -> bool {
        match self.selected_text() {
            Some(text) => {
                clipboard::set(&text);
                crate::log::info!("terminal", "copied {} character(s) of output to the clipboard", text.chars().count());
                true
            }
            None => false,
        }
    }

    fn select_all(&mut self) {
        let last = self.prompt_abs();
        let end = self.line_string(last).map_or(0, |t| t.chars().count());
        self.selection = Some(Selection { anchor: Pos::new(self.base, 0), head: Pos::new(last, end) });
        crate::log::info!("terminal", "selected all output");
    }

    /// The text position under a pointer position in the window.
    fn pos_at(&self, x: i32, y: i32) -> Option<Pos> {
        let (cell, line_h, _, _) = self.metrics();
        if self.row_map.is_empty() {
            return None;
        }
        let row = ((y - self.top_pad()).div_euclid(line_h)).clamp(0, self.row_map.len() as i32 - 1) as usize;
        let info = self.row_map[row];
        let col = ((x - PADDING).max(0) / cell) as usize;
        Some(Pos::new(info.line, info.start + col.min(info.len)))
    }

    /// Selects the word (run of non-space characters) at a position.
    fn word_at(&self, pos: Pos) -> Option<Selection> {
        let text = self.line_string(pos.line)?;
        let chars: Vec<char> = text.chars().collect();
        let at = pos.col.min(chars.len().saturating_sub(1));
        if chars.is_empty() || chars[at] == ' ' {
            return None;
        }
        let start = chars[..at].iter().rposition(|c| *c == ' ').map_or(0, |i| i + 1);
        let end = chars[at..].iter().position(|c| *c == ' ').map_or(chars.len(), |i| at + i);
        Some(Selection { anchor: Pos::new(pos.line, start), head: Pos::new(pos.line, end) })
    }

    fn pointer(&mut self, ev: PointerEvent, now_ms: u64) {
        let (_, line_h, _, rows) = self.metrics();
        match ev.kind {
            PointerKind::ButtonDown(Button::Right) => self.open_menu(Point::new(ev.x, ev.y)),
            PointerKind::ButtonDown(Button::Left) => {
                let Some(pos) = self.pos_at(ev.x, ev.y) else { return };
                let double = self.last_click.is_some_and(|(at, last)| now_ms.saturating_sub(at) < 450 && last == pos);
                self.last_click = Some((now_ms, pos));
                if double && let Some(word) = self.word_at(pos) {
                    self.selection = Some(word);
                    self.selecting = false;
                    return;
                }
                self.selection = Some(Selection::new(pos));
                self.selecting = true;
            }
            PointerKind::Move if self.selecting => {
                // Dragging past an edge scrolls the view a row at a time.
                if ev.y < self.top_pad() {
                    self.scroll_back += 1;
                } else if ev.y > self.top_pad() + rows as i32 * line_h {
                    self.scroll_back = self.scroll_back.saturating_sub(1);
                }
                if let Some(pos) = self.pos_at(ev.x, ev.y)
                    && let Some(selection) = self.selection.as_mut()
                {
                    selection.head = pos;
                }
            }
            PointerKind::ButtonUp(Button::Left) if self.selecting => {
                self.selecting = false;
                if self.selection.is_some_and(|s| s.is_empty()) {
                    self.selection = None;
                } else if let Some(text) = self.selected_text() {
                    crate::log::info!("terminal", "selected {} character(s) of output", text.chars().count());
                }
            }
            _ => {}
        }
    }

    // ---- Context menu ----

    fn open_menu(&mut self, anchor: Point) {
        let has_selection = self.selection.is_some_and(|s| !s.is_empty());
        let copy = MenuItem::new("Copy", "Ctrl+Shift+C");
        let items = alloc::vec![
            if has_selection { copy } else { copy.disabled() },
            MenuItem::new("Paste", "Ctrl+Shift+V"),
            MenuItem::new("Select all", "Ctrl+Shift+A").separated(),
            MenuItem::new("Find", "Ctrl+Shift+F"),
            MenuItem::new("Clear", "Ctrl+L").separated(),
        ];
        self.menu.open(items, anchor, Rect::new(0, 0, self.size.w, self.size.h));
        let rect = self.menu.rect();
        crate::log::info!("terminal", "context menu opened rect={},{},{},{}", rect.x, rect.y, rect.w, rect.h);
    }

    fn paste_from_clipboard(&mut self) {
        let text = clipboard::get();
        // Pasted line breaks must not run commands unseen: they become spaces,
        // and the user presses Enter.
        let single: String = text.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect();
        self.editor.insert_str(single.trim_end());
        self.scroll_back = 0;
    }

    fn menu_event(&mut self, event: MenuEvent) {
        if let MenuEvent::Chosen(index) = event {
            crate::log::info!("terminal", "context menu chose entry {index}");
            match index {
                0 => {
                    self.copy_selection();
                }
                1 => self.paste_from_clipboard(),
                2 => self.select_all(),
                3 => {
                    self.open_find();
                    self.refind(None);
                }
                _ => self.clear_lines(),
            }
        }
    }

    // ---- Find ----

    fn open_find(&mut self) {
        if self.find.is_none() {
            self.find = Some(Find { query: String::new(), current: None, hits: Vec::new() });
            let line_h = Fonts::MONO.line_height + 2;
            crate::log::info!("terminal", "find bar: bottom={} output_top={}", 4 + line_h + 8, self.top_pad());
        }
    }

    /// Recomputes the hits for the current query and jumps to the nearest one
    /// at or after `from` (the newest one when `None`).
    fn refind(&mut self, from: Option<(u64, usize)>) {
        let Some(find) = self.find.as_ref() else { return };
        let query = find.query.clone();
        let mut hits = Vec::new();
        for abs in self.base..=self.prompt_abs() {
            if let Some(text) = self.line_string(abs) {
                hits.extend(textsel::find_all(&text, &query, true).into_iter().map(|(s, e)| (abs, s, e)));
            }
        }
        let current = match from {
            _ if hits.is_empty() => None,
            Some(at) => Some(hits.iter().position(|(l, s, _)| (*l, *s) >= at).unwrap_or(0)),
            None => Some(hits.len() - 1),
        };
        if let Some(find) = self.find.as_mut() {
            find.hits = hits;
            find.current = current;
        }
        self.show_current_hit();
    }

    fn step_find(&mut self, forward: bool) {
        let Some(find) = self.find.as_mut() else { return };
        if find.hits.is_empty() {
            return;
        }
        let n = find.hits.len();
        let next = match find.current {
            Some(i) if forward => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            None => 0,
        };
        find.current = Some(next);
        self.show_current_hit();
    }

    /// Selects the current hit and scrolls it into view.
    fn show_current_hit(&mut self) {
        let Some((abs, start, end)) = self.find.as_ref().and_then(|f| f.current.and_then(|i| f.hits.get(i).copied())) else {
            return;
        };
        self.selection = Some(Selection { anchor: Pos::new(abs, start), head: Pos::new(abs, end) });
        let (_, _, cols, rows) = self.metrics();
        // Rows between the hit and the bottom of the transcript.
        let mut below = 0usize;
        for n in abs + 1..=self.prompt_abs() {
            below += self.line_string(n).map_or(1, |t| t.chars().count().max(1).div_ceil(cols));
        }
        let rows_in_line = self.line_string(abs).map_or(1, |t| t.chars().count().max(1).div_ceil(cols));
        let from_bottom = below + rows_in_line.saturating_sub(1 + start / cols);
        if from_bottom < self.scroll_back || from_bottom >= self.scroll_back + rows {
            self.scroll_back = from_bottom.saturating_sub(rows / 2);
        }
        crate::log::info!(
            "terminal",
            "find: match {} of {}",
            self.find.as_ref().and_then(|f| f.current).map_or(0, |i| i + 1),
            self.find.as_ref().map_or(0, |f| f.hits.len())
        );
    }

    /// Keys while the Find bar is open. Always consumes the key.
    fn find_key(&mut self, ev: KeyEvent) {
        let shift = ev.modifiers.shift();
        let ctrl = ev.modifiers.ctrl();
        match ev.key {
            Key::Escape => {
                self.find = None;
                crate::log::info!("terminal", "find closed");
            }
            Key::Enter | Key::KeypadEnter => self.step_find(!shift),
            Key::F if ctrl && shift => {}
            Key::C if ctrl && shift => {
                self.copy_selection();
            }
            Key::Backspace => {
                let at = self.find.as_mut().and_then(|f| {
                    f.query.pop();
                    f.hits.get(f.current?).map(|(l, s, _)| (*l, *s))
                });
                self.refind(at);
            }
            Key::PageUp => self.scroll_back = self.scroll_back.saturating_add(self.metrics().3.saturating_sub(1)),
            Key::PageDown => self.scroll_back = self.scroll_back.saturating_sub(self.metrics().3.saturating_sub(1)),
            _ => {
                if !ctrl && let Some(c) = ev.character.filter(|c| !c.is_control()) {
                    let at = self.find.as_mut().and_then(|f| {
                        f.query.push(c);
                        f.hits.get(f.current?).map(|(l, s, _)| (*l, *s))
                    });
                    self.refind(at);
                }
            }
        }
    }

    /// Runs a submitted line: echoes it, splits it into the commands joined by
    /// `;`, `&&` and `||`, and starts the first one. The rest wait in `pending`
    /// and are expanded only when their turn comes, so an assignment or `$?`
    /// earlier on the line is visible to the commands after it.
    fn execute(&mut self, text: String, ctx: &mut AppCtx) {
        let mut echo = self.prompt_spans();
        echo.push(Span::new(text.clone(), palette::TERM_TEXT));
        self.push(Line { spans: echo });

        let mut list = match list::split_list(&text) {
            Ok(list) => list.into_iter(),
            Err(e) => {
                self.pending.clear();
                self.last_status = 2;
                crate::log::info!("terminal", "error shown: parse error: {e}");
                return self.push(Line::plain(alloc::format!("parse error: {e}"), palette::TERM_ERROR));
            }
        };
        let Some((first, _)) = list.next() else { return };
        self.pending = list.collect();
        if !self.pending.is_empty() {
            crate::log::info!("terminal", "list: {} command(s)", self.pending.len() + 1);
        }
        self.run_command(first, ctx);
        self.advance_list(ctx);
    }

    /// Runs one command of a line.
    fn run_command(&mut self, text: String, ctx: &mut AppCtx) {
        let parsed = cmdline::parse_with(&text, &|name| self.lookup(name));
        let command = match parsed {
            Ok(c) => c,
            Err(e) => {
                self.last_status = 2;
                crate::log::info!("terminal", "error shown: parse error: {e}");
                return self.push(Line::plain(alloc::format!("parse error: {e}"), palette::TERM_ERROR));
            }
        };
        if command.args.is_empty() {
            return;
        }
        // NAME=value on its own sets a variable.
        if command.args.len() == 1
            && command.pipe.is_empty()
            && command.redirect.is_none()
            && command.input.is_none()
            && let Some((name, value)) = command.args[0].split_once('=')
            && commands::valid_name(name)
        {
            commands::set_var(&mut self.vars, name, value);
            self.last_status = 0;
            return;
        }
        crate::log::info!("terminal", "exec: {text}");

        let mut out = Out::new();
        let mut pending: Option<(commands::ExternalPlan, commands::JobInput)> = None;
        let mut builtin_ran = false;
        let history: Vec<String> = self.editor.history().to_vec();
        let flow = {
            let mut shell = Shell { cwd: &mut self.cwd, history: &history, ctx, vars: &mut self.vars };
            match commands::external_plan(&command, shell.cwd) {
                Some(Ok(plan)) => {
                    if let Some(input) = commands::prepare_input(&plan, &mut shell, &mut out) {
                        pending = Some((plan, input));
                    }
                    Flow::Continue
                }
                Some(Err(message)) => {
                    out.error(message);
                    Flow::Continue
                }
                None => {
                    builtin_ran = true;
                    commands::run(&command.args, &mut shell, &mut out)
                }
            }
        };
        if flow == Flow::ClearScreen {
            self.clear_lines();
            self.last_status = 0;
            return;
        }
        // A builtin's status is 0 unless it reported an error line.
        let failed = out.lines.iter().any(|line| line.spans.iter().any(|span| span.color == palette::TERM_ERROR));
        if let Some(first) = out.lines.iter().find(|line| line.spans.iter().any(|span| span.color == palette::TERM_ERROR)) {
            let text: String = first.spans.iter().map(|span| span.text.as_str()).collect();
            crate::log::info!("terminal", "error shown: {text}");
        }
        if builtin_ran || pending.is_none() {
            self.last_status = if failed { 1 } else { 0 };
        }
        if let Some((plan, input)) = pending {
            self.begin_job(&text, plan, input, command.redirect.clone());
            // Lines already in `out` (none for a job that started) are shown below.
            if self.job.is_some() {
                return;
            }
        }

        match command.redirect {
            Some(redirect) => {
                let result = path::normalize(&self.cwd, &redirect.target).and_then(|full| {
                    let data = out.to_plain_text();
                    crate::fs::with(|v| {
                        if redirect.append { v.append_file(&full, data.as_bytes()) } else { v.write_file(&full, data.as_bytes()) }
                    })
                });
                if let Err(e) = result {
                    self.last_status = 1;
                    self.push(Line::plain(alloc::format!("{}: {e}", redirect.target), palette::TERM_ERROR));
                }
            }
            None => {
                for line in out.lines {
                    self.push(line);
                }
            }
        }
    }

    /// Runs the commands left on the line until the list is empty or a program
    /// starts. A command whose operator's condition does not hold for the
    /// status of the command before it is skipped, as a shell does.
    fn advance_list(&mut self, ctx: &mut AppCtx) {
        while self.job.is_none() {
            if self.pending.is_empty() {
                return;
            }
            let (text, op) = self.pending.remove(0);
            if !op.allows(self.last_status) {
                crate::log::info!("terminal", "skipped: {text} (previous status {})", self.last_status);
                continue;
            }
            self.run_command(text, ctx);
        }
    }

    /// Starts a program or pipeline in the foreground.
    fn begin_job(&mut self, text: &str, plan: commands::ExternalPlan, input: commands::JobInput, redirect: Option<cmdline::Redirect>) {
        let mut env: Vec<String> = self.vars.iter().map(|(name, value)| alloc::format!("{name}={value}")).collect();
        env.push(alloc::format!("PWD={}", self.cwd));
        match crate::process::start_job(&plan.stages, &self.cwd, input.path.as_deref(), &env) {
            Ok(job) => {
                crate::log::info!("terminal", "foreground program started: {text}");
                self.partial.clear();
                self.utf8_tail.clear();
                self.job = Some(RunningJob {
                    job,
                    stages: plan.stages.len(),
                    redirect,
                    captured: Vec::new(),
                    temporary: input.temporary,
                    first_line: None,
                    command: String::from(text),
                    saw_output: false,
                    input_sent_ms: None,
                });
            }
            Err(message) => {
                if let Some(temporary) = input.temporary {
                    let _ = crate::fs::with(|v| v.remove(&temporary));
                }
                self.last_status = 126;
                crate::log::info!("terminal", "error shown: {message}");
                self.push(Line::plain(message, palette::TERM_ERROR));
            }
        }
    }

    /// Moves what the running program has written into the transcript and
    /// notices when it has ended. Returns whether anything changed.
    fn pump(&mut self, ctx: &mut AppCtx) -> bool {
        let Some(running) = self.job.as_mut() else { return false };
        let mut bytes = Vec::new();
        let ended = running.job.read(&mut bytes, PUMP_BYTES);
        let mut changed = !bytes.is_empty();
        if !bytes.is_empty() {
            // Latency figures for the performance report (guest clock).
            if let Some(running) = self.job.as_mut() {
                if !running.saw_output {
                    running.saw_output = true;
                    crate::log::info!("terminal", "perf: first output {} ms after the program started", running.job.elapsed_ms());
                }
                if let Some(sent) = running.input_sent_ms.take() {
                    crate::log::info!(
                        "terminal",
                        "perf: program reply {} ms after the typed line was sent",
                        ctx.now_ms.saturating_sub(sent)
                    );
                }
            }
            self.absorb(bytes);
        }
        if ended {
            self.finish_job(ctx);
            changed = true;
        }
        changed
    }

    /// Appends program output: text becomes transcript lines (the unfinished
    /// last line stays in `partial`), or is kept for a redirection.
    fn absorb(&mut self, bytes: Vec<u8>) {
        let Some(running) = self.job.as_mut() else { return };
        if running.redirect.is_some() {
            let room = MAX_CAPTURE.saturating_sub(running.captured.len());
            running.captured.extend_from_slice(&bytes[..bytes.len().min(room)]);
            return;
        }
        self.utf8_tail.extend_from_slice(&bytes);
        let valid = match core::str::from_utf8(&self.utf8_tail) {
            Ok(_) => self.utf8_tail.len(),
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            Err(_) => self.utf8_tail.len(),
        };
        let text = String::from_utf8_lossy(&self.utf8_tail[..valid]).into_owned();
        self.utf8_tail.drain(..valid);
        for ch in text.chars() {
            match ch {
                '\n' => {
                    let line = core::mem::take(&mut self.partial);
                    if let Some(running) = self.job.as_mut() {
                        running.first_line.get_or_insert_with(|| line.chars().take(160).collect());
                    }
                    self.push(Line::plain(line, palette::TERM_TEXT));
                }
                '\r' => {}
                '\t' => {
                    let next = (self.partial.chars().count() / 8 + 1) * 8;
                    while self.partial.chars().count() < next {
                        self.partial.push(' ');
                    }
                }
                c => self.partial.push(c),
            }
            if self.partial.chars().count() >= 4096 {
                let line = core::mem::take(&mut self.partial);
                self.push(Line::plain(line, palette::TERM_TEXT));
            }
        }
    }

    /// The program's output closed: collect its status and report it.
    fn finish_job(&mut self, ctx: &mut AppCtx) {
        let Some(running) = self.job.take() else { return };
        let RunningJob { job, stages, redirect, captured, temporary, first_line, command, .. } = running;
        let end = job.finish();
        if let Some(temporary) = temporary {
            let _ = crate::fs::with(|v| v.remove(&temporary));
        }
        if !self.partial.is_empty() {
            let line = core::mem::take(&mut self.partial);
            self.push(Line::plain(line, palette::TERM_TEXT));
        }
        let status = end.statuses.last().copied().unwrap_or(-1);
        let mut line = describe_status(status);
        if end.statuses.len() > 1 {
            let all: Vec<String> = end.statuses.iter().map(|s| alloc::format!("{s}")).collect();
            line.push_str(&alloc::format!(" [stages: {}]", all.join(" ")));
        }
        let first = first_line
            .or_else(|| String::from_utf8_lossy(&captured).lines().next().map(|l| l.trim_end_matches('\r').chars().take(160).collect()));
        if let Some(first) = first {
            // Programs write to a pipe, not the log; this keeps the first line of
            // their output in the system log for diagnostics and automated checks.
            crate::log::info!("terminal", "output: {first}");
        }
        crate::log::info!("terminal", "ran {stages} program(s): {line}");
        let mut ok = status == 0;
        if let Some(redirect) = redirect {
            let result = path::normalize(&self.cwd, &redirect.target).and_then(|full| {
                crate::fs::with(|v| if redirect.append { v.append_file(&full, &captured) } else { v.write_file(&full, &captured) })
            });
            match result {
                Ok(()) => crate::log::info!("terminal", "redirected {} byte(s) of '{command}' to {}", captured.len(), redirect.target),
                Err(e) => {
                    ok = false;
                    self.push(Line::plain(alloc::format!("{}: {e}", redirect.target), palette::TERM_ERROR));
                }
            }
        }
        self.last_status = status;
        // A program that finished while the user was elsewhere is worth a notice.
        if !self.focused {
            let name = command.split_whitespace().next().unwrap_or("program");
            if ok {
                ctx.notify(&alloc::format!("{name} finished"), "The program completed without errors.");
            } else {
                ctx.notify(&alloc::format!("{name} stopped with an error"), &line);
            }
        }
        // A program that succeeded and printed its own output needs no epilogue.
        if !ok || end.statuses.iter().any(|&s| s != 0) {
            self.push(Line::plain(line, palette::TERM_ERROR));
        }
        // A `;`/`&&`/`||` line waits for the program to finish before deciding
        // whether the next command runs.
        self.advance_list(ctx);
    }

    /// Keys while a program runs: they feed the program, not the shell.
    /// Returns whether the key was fully handled.
    fn job_key(&mut self, ev: KeyEvent, now_ms: u64) -> bool {
        let ctrl = ev.modifiers.ctrl();
        match ev.key {
            Key::C if ctrl => {
                crate::log::info!("terminal", "Ctrl+C ends the running program");
                // Ctrl+C abandons the rest of the line, not just its program.
                if !self.pending.is_empty() {
                    crate::log::info!("terminal", "list: {} remaining command(s) cancelled", self.pending.len());
                    self.pending.clear();
                }
                let mut echo = self.input_prefix();
                echo.push(Span::new(self.editor.text(), palette::TERM_TEXT));
                echo.push(Span::new("^C", palette::TERM_ERROR));
                self.partial.clear();
                self.push(Line { spans: echo });
                self.editor.cancel();
                if let Some(running) = self.job.as_mut() {
                    running.job.kill();
                }
                true
            }
            Key::D if ctrl => {
                if self.editor.is_empty() {
                    crate::log::info!("terminal", "Ctrl+D closes the program's input");
                    if let Some(running) = self.job.as_mut() {
                        running.job.close_input();
                    }
                    true
                } else {
                    false
                }
            }
            Key::Enter | Key::KeypadEnter => {
                let typed = self.editor.text();
                self.editor.cancel();
                let mut echo = self.input_prefix();
                echo.push(Span::new(typed.clone(), palette::TERM_TEXT));
                self.partial.clear();
                self.push(Line { spans: echo });
                if let Some(running) = self.job.as_mut()
                    && running.job.accepts_input()
                {
                    let mut line = typed.into_bytes();
                    line.push(b'\n');
                    crate::log::info!("terminal", "sent {} byte(s) of keyboard input to the running program", line.len());
                    running.job.send(&line);
                    running.input_sent_ms = Some(now_ms);
                }
                true
            }
            Key::Tab | Key::Up | Key::Down => true,
            _ => false,
        }
    }

    /// Tab completion for the word under the cursor.
    fn complete(&mut self) {
        let text = self.editor.text();
        let chars: Vec<char> = text.chars().collect();
        let cursor = self.editor.cursor();
        let word_start = chars[..cursor].iter().rposition(|c| *c == ' ').map_or(0, |i| i + 1);
        let word: String = chars[word_start..cursor].iter().collect();
        let first_word = chars[..word_start].iter().all(|c| *c == ' ');

        let mut candidates: Vec<(String, bool)> = Vec::new(); // (completion text, is directory)
        if first_word && !word.contains('/') {
            candidates.extend(commands::command_names().filter(|n| n.starts_with(&word)).map(|n| (String::from(n), false)));
            for program in commands::installed_programs() {
                if program.starts_with(&word) && !candidates.iter().any(|(known, _)| *known == program) {
                    candidates.push((program, false));
                }
            }
            candidates.sort();
        } else {
            let (dir_part, prefix) = match word.rfind('/') {
                Some(i) => (&word[..=i], &word[i + 1..]),
                None => ("", word.as_str()),
            };
            let dir = commands::resolve(&self.cwd, if dir_part.is_empty() { "." } else { dir_part });
            if let Ok(dir) = dir
                && let Ok(entries) = crate::fs::with(|v| v.read_dir(&dir))
            {
                candidates.extend(
                    entries
                        .into_iter()
                        .filter(|e| e.name.starts_with(prefix))
                        .map(|e| (alloc::format!("{dir_part}{}", e.name), e.kind == NodeKind::Directory)),
                );
            }
        }
        match candidates.len() {
            0 => {}
            1 => {
                let (mut completion, is_dir) = candidates.remove(0);
                completion.push(if is_dir { '/' } else { ' ' });
                self.replace_word(word_start, cursor, &completion);
            }
            _ => {
                // Extend to the longest common prefix, then list the options.
                let common = common_prefix(candidates.iter().map(|(c, _)| c.as_str()));
                if common.chars().count() > word.chars().count() {
                    self.replace_word(word_start, cursor, &common);
                } else {
                    let names: Vec<&str> = candidates.iter().map(|(c, _)| c.as_str()).collect();
                    let mut echo = self.prompt_spans();
                    echo.push(Span::new(text, palette::TERM_TEXT));
                    self.push(Line { spans: echo });
                    self.push(Line::plain(names.join("  "), palette::TERM_DIR));
                }
            }
        }
    }

    fn replace_word(&mut self, start: usize, end: usize, replacement: &str) {
        let chars: Vec<char> = self.editor.text().chars().collect();
        let mut new_text: String = chars[..start].iter().collect();
        new_text.push_str(replacement);
        new_text.extend(chars[end..].iter());
        let new_cursor = start + replacement.chars().count();
        self.editor.cancel();
        self.editor.insert_str(&new_text);
        self.editor.home();
        for _ in 0..new_cursor {
            self.editor.right();
        }
    }

    fn key(&mut self, ev: KeyEvent, ctx: &mut AppCtx) {
        if !ev.pressed {
            return;
        }
        let (_, _, _, rows) = self.metrics();
        let ctrl = ev.modifiers.ctrl();
        let shift = ev.modifiers.shift();
        // Find owns the keyboard while it is open; a running program keeps
        // running and its output keeps arriving.
        if self.find.is_some() {
            self.find_key(ev);
            return;
        }
        // Ctrl+Shift chords are terminal commands, never program input.
        if ctrl && shift {
            match ev.key {
                Key::C => {
                    self.copy_selection();
                }
                Key::V => self.paste_from_clipboard(),
                Key::A => self.select_all(),
                Key::F => {
                    self.open_find();
                    let at = None;
                    self.refind(at);
                }
                _ => return,
            }
            return;
        }
        if ev.key == Key::Escape && self.selection.is_some() {
            self.selection = None;
            return;
        }
        // Typing replaces nothing in the transcript, so it only drops the highlight.
        if !ctrl && (ev.character.is_some() || matches!(ev.key, Key::Enter | Key::KeypadEnter | Key::Backspace)) {
            self.selection = None;
        }
        if self.job.is_some() && self.job_key(ev, ctx.now_ms) {
            self.scroll_back = 0;
            self.blink = true;
            return;
        }
        if ctrl {
            match ev.key {
                Key::Left => self.editor.word_left(),
                Key::Right => self.editor.word_right(),
                Key::Delete => self.editor.delete_word_forward(),
                Key::Backspace => self.editor.kill_word(),
                Key::C => {
                    let mut echo = self.prompt_spans();
                    echo.push(Span::new(self.editor.text(), palette::TERM_TEXT));
                    echo.push(Span::new("^C", palette::TERM_ERROR));
                    self.push(Line { spans: echo });
                    self.editor.cancel();
                }
                Key::L => self.clear_lines(),
                Key::U => self.editor.kill_to_start(),
                Key::K => self.editor.kill_to_end(),
                Key::W => self.editor.kill_word(),
                Key::A => self.editor.home(),
                Key::E => self.editor.end(),
                Key::V => self.editor.insert_str(&clipboard::get()),
                _ => return,
            }
            self.scroll_back = 0;
            return;
        }
        match ev.key {
            Key::Enter | Key::KeypadEnter => {
                let text = self.editor.submit();
                self.execute(text, ctx);
            }
            Key::Backspace => self.editor.backspace(),
            Key::Delete => self.editor.delete(),
            Key::Left => self.editor.left(),
            Key::Right => self.editor.right(),
            Key::Home => self.editor.home(),
            Key::End => self.editor.end(),
            Key::Up => self.editor.history_prev(),
            Key::Down => self.editor.history_next(),
            Key::Tab => self.complete(),
            Key::PageUp => {
                self.scroll_back = self.scroll_back.saturating_add(rows.saturating_sub(1));
                return;
            }
            Key::PageDown => {
                self.scroll_back = self.scroll_back.saturating_sub(rows.saturating_sub(1));
                return;
            }
            _ => {
                if let Some(c) = ev.character.filter(|c| !c.is_control()) {
                    self.editor.insert(c);
                } else {
                    return;
                }
            }
        }
        self.scroll_back = 0;
        self.blink = true;
    }
}

fn common_prefix<'a>(items: impl Iterator<Item = &'a str>) -> String {
    let mut iter = items;
    let Some(first) = iter.next() else { return String::new() };
    let mut prefix: Vec<char> = first.chars().collect();
    for item in iter {
        let len = prefix.iter().zip(item.chars()).take_while(|(a, b)| **a == *b).count();
        prefix.truncate(len);
    }
    prefix.into_iter().collect()
}

impl App for Terminal {
    fn kind(&self) -> AppKind {
        AppKind::Terminal
    }

    fn title(&self) -> String {
        match &self.job {
            Some(running) => alloc::format!("Terminal — {} (running)", running.command.split_whitespace().next().unwrap_or("program")),
            None => alloc::format!("Terminal — {}", self.display_cwd()),
        }
    }

    /// Frequent while a program runs so its output appears promptly; the slow
    /// caret blink otherwise.
    fn tick_interval_ms(&self) -> Option<u64> {
        Some(if self.job.is_some() { 25 } else { BLINK_MS })
    }

    fn request_close(&mut self, _now_ms: u64) -> bool {
        self.pending.clear();
        if let Some(running) = self.job.as_mut() {
            running.job.kill();
        }
        if let Some(running) = self.job.take() {
            let _ = running.job.finish();
            if let Some(temporary) = running.temporary {
                let _ = crate::fs::with(|v| v.remove(&temporary));
            }
        }
        true
    }

    fn cursor_at(&self, _p: Point) -> CursorKind {
        CursorKind::IBeam
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        if self.menu.is_open() {
            match *event {
                AppEvent::Pointer(ev) if !matches!(ev.kind, PointerKind::Scroll(_)) => {
                    let outcome = self.menu.on_pointer(ev);
                    self.menu_event(outcome);
                    return ctx.invalidate();
                }
                AppEvent::Key(ev) => {
                    let outcome = self.menu.on_key(ev);
                    if outcome == MenuEvent::Ignored {
                        self.menu.close();
                    } else {
                        self.menu_event(outcome);
                    }
                    return ctx.invalidate();
                }
                AppEvent::FocusChanged(false) => self.menu.close(),
                _ => {}
            }
        }
        match *event {
            AppEvent::Key(ev) => self.key(ev, ctx),
            AppEvent::Pointer(PointerEvent { kind: PointerKind::Scroll(n), .. }) => {
                self.scroll_back = (self.scroll_back as i32 + n * 3).max(0) as usize;
            }
            AppEvent::Pointer(ev) => self.pointer(ev, ctx.now_ms),
            AppEvent::PointerLeft => return,
            AppEvent::FocusChanged(focused) => {
                self.focused = focused;
                self.blink = true;
                // The window manager animates the frame and focus material
                // itself. The client-side picture only changes at the caret,
                // so do not turn a focus change into a full client repaint.
                if let Some(caret) = self.caret_rect {
                    ctx.invalidate_rect(caret.outset(1));
                }
                return;
            }
            AppEvent::Resized(size) => self.size = size,
            AppEvent::Tick => {
                let changed = self.pump(ctx);
                let mut blinked = false;
                if self.focused {
                    if ctx.now_ms.saturating_sub(self.last_blink_ms) >= BLINK_MS {
                        self.blink = !self.blink;
                        self.last_blink_ms = ctx.now_ms;
                        blinked = true;
                    }
                } else {
                    // An unfocused caret is never drawn, so only content still
                    // needs a frame.
                    self.blink = true;
                }
                if changed {
                    ctx.invalidate();
                    return;
                }
                if !blinked {
                    return;
                }
                // A blink changes one cell: presenting only that rectangle
                // keeps the compositor from recomposing the whole window.
                if let Some(caret) = self.caret_rect {
                    ctx.invalidate_rect(caret.outset(1));
                    return;
                }
            }
            AppEvent::Drag { .. } => {}
        }
        ctx.invalidate();
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        self.size = canvas.size();
        let (cell, line_h, cols, rows) = self.metrics();
        // Attribution for `cargo xtask bench --tcg`: how much of a scroll paint
        // is re-wrapping and allocation versus drawing, and how many rows were
        // wrapped to fill the view. Compiled only into bench images.
        #[cfg(feature = "paint-bench")]
        let bench = (stoat_rt::time_us(), stoat_rt::allocation_count(), self.bench_paints);
        #[cfg(feature = "paint-bench")]
        let mut bench_wrapped = 0usize;
        canvas.clear(palette::TERM_BG);
        let face = Fonts::MONO;

        // The prompt line (prompt + input) is the last logical line.
        let mut prompt = self.input_prefix();
        let prompt_prefix: usize = prompt.iter().map(|s| s.text.chars().count()).sum();
        prompt.push(Span::new(self.editor.text(), palette::TERM_TEXT));
        let prompt_line = Line { spans: prompt };
        let caret_index = prompt_prefix + self.editor.cursor();

        // Collect visual rows from the bottom until the view (plus scroll-back) is full.
        let wanted = rows + self.scroll_back;
        // Newest row first; each carries a small reference to cached spans.
        let mut visual = core::mem::take(&mut self.visual);
        visual.clear();
        visual.reserve(wanted);
        let prompt_rows = wrap(&prompt_line, cols);
        let prompt_starts = row_starts(&prompt_rows);
        // A caret at the very end of a full row needs one more row.
        let caret_row = caret_index / cols;
        let prompt_rows_count = prompt_rows.len().max(caret_row + 1);
        let prompt_len = prompt_line.char_len();
        let prompt_abs = self.prompt_abs();
        let row_info = |abs: u64, start: usize, len: usize, line_len: usize| RowInfo { line: abs, start, len, line_len };
        for index in (0..prompt_rows.len()).rev() {
            visual.push((row_info(prompt_abs, prompt_starts[index], span_width(&prompt_rows[index]), prompt_len), RowRef::Prompt(index)));
        }
        for _ in visual.len()..prompt_rows_count {
            visual.insert(0, (RowInfo { line: prompt_abs, start: prompt_len, len: 0, line_len: prompt_len }, RowRef::Empty));
        }
        for index in (0..self.lines.len()).rev() {
            if visual.len() >= wanted {
                break;
            }
            #[cfg(feature = "paint-bench")]
            let built = self.ensure_wrapped(index, cols);
            #[cfg(not(feature = "paint-bench"))]
            self.ensure_wrapped(index, cols);
            #[cfg(feature = "paint-bench")]
            {
                bench_wrapped += usize::from(built);
            }
            let cached = self.wrapped[index].as_ref().expect("terminal wrapped row cache");
            let abs = self.base + index as u64;
            for i in (0..cached.rows.len()).rev() {
                visual
                    .push((row_info(abs, cached.starts[i], span_width(&cached.rows[i]), cached.line_len), RowRef::Line { index, row: i }));
            }
        }
        let total_rows_before_prompt = self.transcript_rows_for(cols);
        let total_rows = total_rows_before_prompt + prompt_rows_count;
        let max_back = total_rows.saturating_sub(rows);
        self.scroll_back = self.scroll_back.min(max_back);

        // Visible slice: rows [scroll_back, scroll_back + rows) counted from the
        // bottom, drawn top-down from the padding edge. A short transcript
        // therefore hugs the top like a real terminal; a long one fills the view.
        let mut visible = core::mem::take(&mut self.visible);
        visible.clear();
        visible.extend(visual.iter().skip(self.scroll_back).take(rows).copied());
        visible.reverse();
        self.row_map.clear();
        self.row_map.extend(visible.iter().map(|(info, _)| *info));
        #[cfg(feature = "paint-bench")]
        let bench_layout_us = stoat_rt::time_us().saturating_sub(bench.0);
        let start_y = self.top_pad();
        let mut view = canvas.sub(Rect::new(0, 0, self.size.w - SCROLLBAR_W, self.size.h));
        let selection = self.selection.filter(|s| !s.is_empty());
        // Matches other than the one selected get a quieter highlight.
        let hits: &[(u64, usize, usize)] = self.find.as_ref().map_or(&[], |f| f.hits.as_slice());
        for (i, (info, row_ref)) in visible.iter().enumerate() {
            let row: &[Span] = match row_ref {
                RowRef::Prompt(index) => &prompt_rows[*index],
                RowRef::Line { index, row } => &self.wrapped[*index].as_ref().expect("cached terminal row").rows[*row],
                RowRef::Empty => &[],
            };
            let y = start_y + i as i32 * line_h;
            let row_end = info.start + info.len;
            for &(_, from, to) in hits.iter().filter(|h| h.0 == info.line) {
                let (from, to) = (from.max(info.start), to.min(row_end));
                if from < to {
                    let rect = Rect::new(PADDING + (from - info.start) as i32 * cell, y, (to - from) as i32 * cell, line_h);
                    view.fill_rect(rect, match_color().with_alpha(110));
                }
            }
            if let Some((from, to)) = selection.and_then(|s| s.columns(info.line, info.line_len)) {
                // The newline column only shows on the last row of its line.
                let last_row = row_end >= info.line_len;
                let to = if to > info.line_len && !last_row { row_end } else { to.min(row_end + usize::from(last_row)) };
                let from = from.max(info.start);
                if from < to {
                    let rect = Rect::new(PADDING + (from - info.start) as i32 * cell, y, (to - from) as i32 * cell, line_h);
                    view.fill_rect(rect, ctx.theme.accent.with_alpha(120));
                }
            }
            let baseline = y + (line_h + face.cap_height()) / 2;
            let mut col = 0;
            for span in row.iter() {
                view.draw_text_grid(face, PADDING + col * cell, baseline, &span.text, span.color);
                col += span.text.chars().count() as i32;
            }
        }

        // Caret on the prompt line (only when viewing the bottom). Its cell is
        // remembered even while the caret is hidden, so the blink that shows
        // it can present just this rectangle.
        self.caret_rect = if self.scroll_back == 0 && ctx.focused {
            let prompt_row_from_bottom = prompt_rows_count - 1 - caret_row;
            if prompt_row_from_bottom < visible.len() {
                let row_index = visible.len() - 1 - prompt_row_from_bottom;
                let x = PADDING + (caret_index % cols) as i32 * cell;
                let y = start_y + row_index as i32 * line_h;
                Some(Rect::new(x, y + 1, cell, line_h - 2))
            } else {
                None
            }
        } else {
            None
        };
        if let Some(caret) = self.caret_rect
            && self.blink
        {
            view.fill_rect(caret, ctx.theme.accent.with_alpha(210));
            // Redraw the glyph under the block caret in a dark colour for contrast.
            if let Some(ch) = prompt_line.spans.iter().flat_map(|s| s.text.chars()).nth(caret_index) {
                let baseline = caret.y - 1 + (line_h + face.cap_height()) / 2;
                let mut buf = [0u8; 4];
                view.draw_text_grid(face, caret.x, baseline, ch.encode_utf8(&mut buf), ctx.theme.on_accent);
            }
        }

        // Scrollbar.
        if let Some((start, len)) =
            scroll::thumb(self.size.h - 2 * PADDING, total_rows as i32, rows as i32, (max_back - self.scroll_back) as i32)
        {
            let track = Rect::new(self.size.w - SCROLLBAR_W - 2, PADDING, SCROLLBAR_W - 2, self.size.h - 2 * PADDING);
            crate::ui::widgets::scrollbar(canvas, track, Rect::new(track.x, track.y + start, track.w, len), false, ctx.theme);
        }

        // Find bar.
        if let Some(find) = &self.find {
            let bar = Rect::new(PADDING, 4, self.size.w - 2 * PADDING - SCROLLBAR_W, line_h + 8);
            canvas.fill_rounded_rect(bar, metrics::CONTROL_RADIUS, palette::surface_hover());
            canvas.stroke_rounded_rect(bar, metrics::CONTROL_RADIUS, 1, ctx.theme.accent);
            let status = if find.query.is_empty() {
                String::from("type to search")
            } else if find.hits.is_empty() {
                String::from("no matches")
            } else {
                alloc::format!("{} of {}", find.current.map_or(0, |i| i + 1), find.hits.len())
            };
            let hint = alloc::format!("{status}   Enter next · Esc close");
            let hint_width = face.text_width(&hint);
            let query_width = (bar.w - 24 - hint_width).max(24);
            let text = face.ellipsize(&alloc::format!("Find: {}", find.query), query_width);
            let baseline = bar.y + 4 + (line_h + face.cap_height()) / 2;
            canvas.draw_text_grid(face, bar.x + 8, baseline, &text, palette::text());
            canvas.draw_text_grid(face, bar.right() - 8 - hint_width, baseline, &hint, palette::text_dim());
        }
        self.menu.paint(canvas, ctx.theme);
        self.visual = visual;
        self.visible = visible;
        #[cfg(feature = "paint-bench")]
        {
            let total_us = stoat_rt::time_us().saturating_sub(bench.0);
            let allocations = stoat_rt::allocation_count().saturating_sub(bench.1);
            self.bench_paints = bench.2.wrapping_add(1);
            if self.bench_paints % 16 == 0 {
                crate::log::info!(
                    "terminal",
                    "bench paint rows={rows} wrapped={bench_wrapped} layout_us={bench_layout_us} draw_us={} allocs={allocations} scroll_back={}",
                    total_us.saturating_sub(bench_layout_us),
                    self.scroll_back
                );
            }
        }
    }
}
