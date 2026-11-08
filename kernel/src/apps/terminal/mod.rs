//! Tiger Terminal: an interactive command line over the kernel's services.

mod commands;

use alloc::string::String;
use alloc::vec::Vec;

use tiger_gfx::canvas::Canvas;
use tiger_gfx::color::Color;
use tiger_gfx::geom::{Point, Rect, Size};
use tiger_input::{Key, KeyEvent, PointerEvent, PointerKind};
use tiger_util::cmdline;
use tiger_util::lineedit::LineEditor;
use tiger_util::scroll;
use tiger_vfs::{NodeKind, path};

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::clipboard;
use crate::ui::cursor::CursorKind;
use crate::ui::theme::{Fonts, palette};
use commands::{Flow, Out, Shell};

/// Scrollback limit in logical lines.
const MAX_LINES: usize = 600;
const PADDING: i32 = 12;
const SCROLLBAR_W: i32 = 8;
const HOME: &str = "/home/tiger";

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

pub struct Terminal {
    lines: Vec<Line>,
    editor: LineEditor,
    cwd: String,
    /// Visual rows the view is scrolled up from the bottom.
    scroll_back: usize,
    size: Size,
    blink: bool,
    focused: bool,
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
            editor: LineEditor::new(),
            cwd: String::from(HOME),
            scroll_back: 0,
            size: AppKind::Terminal.default_size(),
            blink: true,
            focused: true,
        };
        term.lines.push(Line {
            spans: alloc::vec![
                Span::new("Tiger Terminal", palette::TERM_OK),
                Span::new(alloc::format!("  ·  TigerOS {}", crate::sysinfo::Build::VERSION), palette::TEXT_DIM)
            ],
        });
        term.lines.push(Line::plain("Type 'help' to list commands, 'about' for system details. Tab completes.", palette::TEXT_DIM));
        term.lines.push(Line::plain("", palette::TERM_TEXT));
        term
    }

    fn metrics(&self) -> (i32, i32, usize, usize) {
        let face = Fonts::MONO;
        let cell = face.cell_width();
        let line_h = face.line_height + 2;
        let cols = ((self.size.w - 2 * PADDING - SCROLLBAR_W) / cell).max(8) as usize;
        let rows = ((self.size.h - 2 * PADDING + 4) / line_h).max(1) as usize;
        (cell, line_h, cols, rows)
    }

    fn display_cwd(&self) -> String {
        match self.cwd.strip_prefix(HOME) {
            Some("") => String::from("~"),
            Some(rest) if rest.starts_with('/') => alloc::format!("~{rest}"),
            _ => self.cwd.clone(),
        }
    }

    fn prompt_spans(&self) -> Vec<Span> {
        alloc::vec![
            Span::new("tiger@tigeros", palette::TERM_OK),
            Span::new(":", palette::TEXT_DIM),
            Span::new(self.display_cwd(), palette::TERM_DIR),
            Span::new("$ ", palette::TEXT_DIM),
        ]
    }

    fn push(&mut self, line: Line) {
        self.lines.push(line);
        if self.lines.len() > MAX_LINES {
            self.lines.drain(..self.lines.len() - MAX_LINES);
        }
    }

    fn execute(&mut self, text: String, ctx: &mut AppCtx) {
        let mut echo = self.prompt_spans();
        echo.push(Span::new(text.clone(), palette::TERM_TEXT));
        self.push(Line { spans: echo });

        let command = match cmdline::parse(&text) {
            Ok(c) => c,
            Err(e) => return self.push(Line::plain(alloc::format!("parse error: {e}"), palette::TERM_ERROR)),
        };
        if command.args.is_empty() {
            return;
        }
        crate::log::info!("terminal", "exec: {text}");

        let mut out = Out::new();
        let mut status: Option<(String, bool)> = None;
        let history: Vec<String> = self.editor.history().to_vec();
        let flow = {
            let mut shell = Shell { cwd: &mut self.cwd, history: &history, ctx };
            match commands::external_plan(&command, shell.cwd) {
                Some(Ok(plan)) => {
                    status = commands::run_external(&plan, &mut shell, &mut out);
                    Flow::Continue
                }
                Some(Err(message)) => {
                    out.error(message);
                    Flow::Continue
                }
                None => commands::run(&command.args, &mut shell, &mut out),
            }
        };
        if flow == Flow::ClearScreen {
            self.lines.clear();
            return;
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
                    self.push(Line::plain(alloc::format!("{}: {e}", redirect.target), palette::TERM_ERROR));
                }
            }
            None => {
                for line in out.lines {
                    self.push(line);
                }
            }
        }
        if let Some((line, ok)) = status {
            self.push(Line::plain(line, if ok { palette::TEXT_DIM } else { palette::TERM_ERROR }));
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
        if first_word {
            candidates.extend(commands::command_names().filter(|n| n.starts_with(&word)).map(|n| (String::from(n), false)));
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
        if ctrl {
            match ev.key {
                Key::C => {
                    let mut echo = self.prompt_spans();
                    echo.push(Span::new(self.editor.text(), palette::TERM_TEXT));
                    echo.push(Span::new("^C", palette::TERM_ERROR));
                    self.push(Line { spans: echo });
                    self.editor.cancel();
                }
                Key::L => self.lines.clear(),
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
        alloc::format!("Terminal — {}", self.display_cwd())
    }

    fn tick_interval_ms(&self) -> Option<u64> {
        Some(530)
    }

    fn cursor_at(&self, _p: Point) -> CursorKind {
        CursorKind::IBeam
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match *event {
            AppEvent::Key(ev) => self.key(ev, ctx),
            AppEvent::Pointer(PointerEvent { kind: PointerKind::Scroll(n), .. }) => {
                self.scroll_back = (self.scroll_back as i32 + n * 3).max(0) as usize;
            }
            AppEvent::Pointer(_) | AppEvent::PointerLeft => return,
            AppEvent::FocusChanged(focused) => {
                self.focused = focused;
                self.blink = true;
            }
            AppEvent::Resized(size) => self.size = size,
            AppEvent::Tick => {
                if self.focused {
                    self.blink = !self.blink;
                } else if self.blink {
                    return;
                } else {
                    self.blink = true;
                }
            }
            AppEvent::Drag { .. } => {}
        }
        ctx.invalidate();
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        self.size = canvas.size();
        let (cell, line_h, cols, rows) = self.metrics();
        canvas.clear(palette::TERM_BG);
        let face = Fonts::MONO;

        // The prompt line (prompt + input) is the last logical line.
        let mut prompt = self.prompt_spans();
        prompt.push(Span::new(self.editor.text(), palette::TERM_TEXT));
        let prompt_line = Line { spans: prompt };
        let prompt_prefix: usize = self.prompt_spans().iter().map(|s| s.text.chars().count()).sum();
        let caret_index = prompt_prefix + self.editor.cursor();

        // Collect visual rows from the bottom until the view (plus scroll-back) is full.
        let wanted = rows + self.scroll_back;
        let mut visual: Vec<Vec<Span>> = Vec::new(); // newest first
        let mut total_rows_before_prompt = 0usize;
        let prompt_rows = wrap(&prompt_line, cols);
        // A caret at the very end of a full row needs one more row.
        let caret_row = caret_index / cols;
        let prompt_rows_count = prompt_rows.len().max(caret_row + 1);
        for row in prompt_rows.into_iter().rev() {
            visual.push(row);
        }
        for _ in visual.len()..prompt_rows_count {
            visual.insert(0, Vec::new());
        }
        for line in self.lines.iter().rev() {
            if visual.len() >= wanted {
                break;
            }
            for row in wrap(line, cols).into_iter().rev() {
                visual.push(row);
            }
        }
        // Estimate the total for the scrollbar (cheap upper bound for long scrollback).
        for line in &self.lines {
            total_rows_before_prompt += line.char_len().max(1).div_ceil(cols);
        }
        let total_rows = total_rows_before_prompt + prompt_rows_count;
        let max_back = total_rows.saturating_sub(rows);
        self.scroll_back = self.scroll_back.min(max_back);

        // Visible slice: rows [scroll_back, scroll_back + rows) counted from the
        // bottom, drawn top-down from the padding edge. A short transcript
        // therefore hugs the top like a real terminal; a long one fills the view.
        let mut y_rows: Vec<&Vec<Span>> = visual.iter().skip(self.scroll_back).take(rows).collect();
        y_rows.reverse();
        let start_y = PADDING;
        let mut view = canvas.sub(Rect::new(0, 0, self.size.w - SCROLLBAR_W, self.size.h));
        for (i, row) in y_rows.iter().enumerate() {
            let y = start_y + i as i32 * line_h;
            let baseline = y + (line_h + face.cap_height()) / 2;
            let mut col = 0;
            for span in row.iter() {
                view.draw_text_grid(face, PADDING + col * cell, baseline, &span.text, span.color);
                col += span.text.chars().count() as i32;
            }
        }

        // Caret on the prompt line (only when viewing the bottom).
        if self.scroll_back == 0 && ctx.focused && self.blink {
            let prompt_row_from_bottom = prompt_rows_count - 1 - caret_row;
            if prompt_row_from_bottom < y_rows.len() {
                let row_index = y_rows.len() - 1 - prompt_row_from_bottom;
                let x = PADDING + (caret_index % cols) as i32 * cell;
                let y = start_y + row_index as i32 * line_h;
                view.fill_rect(Rect::new(x, y + 1, cell, line_h - 2), ctx.theme.accent.with_alpha(210));
                // Redraw the glyph under the block caret in a dark colour for contrast.
                if let Some(ch) = prompt_line.spans.iter().flat_map(|s| s.text.chars()).nth(caret_index) {
                    let baseline = y + (line_h + face.cap_height()) / 2;
                    let mut buf = [0u8; 4];
                    view.draw_text_grid(face, x, baseline, ch.encode_utf8(&mut buf), ctx.theme.on_accent);
                }
            }
        }

        // Scrollbar.
        if let Some((start, len)) =
            scroll::thumb(self.size.h - 2 * PADDING, total_rows as i32, rows as i32, (max_back - self.scroll_back) as i32)
        {
            let track = Rect::new(self.size.w - SCROLLBAR_W - 2, PADDING, SCROLLBAR_W - 2, self.size.h - 2 * PADDING);
            crate::ui::widgets::scrollbar(canvas, track, Rect::new(track.x, track.y + start, track.w, len), false, ctx.theme);
        }
    }
}
