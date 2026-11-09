//! Tiger Terminal: an interactive command line over the kernel's services.

mod commands;

use alloc::string::String;
use alloc::vec::Vec;

use tiger_gfx::canvas::Canvas;
use tiger_gfx::color::Color;
use tiger_gfx::geom::{Point, Rect, Size};
use tiger_input::{Key, KeyEvent, PointerEvent, PointerKind};
use tiger_util::cmdline;
use tiger_util::exec::{MAX_OUTPUT, describe_status};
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

fn default_vars() -> Vec<(String, String)> {
    [("HOME", HOME), ("USER", "tiger"), ("PATH", "/bin:/home/tiger/bin"), ("TERM", "tiger"), ("SHELL", "/bin/tiger-terminal")]
        .into_iter()
        .map(|(name, value)| (String::from(name), String::from(value)))
        .collect()
}

pub struct Terminal {
    lines: Vec<Line>,
    editor: LineEditor,
    cwd: String,
    vars: Vec<(String, String)>,
    /// Exit status of the last foreground command (`$?`).
    last_status: i64,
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
            vars: default_vars(),
            last_status: 0,
            job: None,
            partial: String::new(),
            utf8_tail: Vec::new(),
            last_blink_ms: 0,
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

        let parsed = cmdline::parse_with(&text, &|name| self.lookup(name));
        let command = match parsed {
            Ok(c) => c,
            Err(e) => {
                self.last_status = 2;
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
            self.lines.clear();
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
            ctx.notify(if ok { "Program finished" } else { "Program failed" }, &alloc::format!("{name}: {line}"));
        }
        self.push(Line::plain(line, if ok { palette::TEXT_DIM } else { palette::TERM_ERROR }));
    }

    /// Keys while a program runs: they feed the program, not the shell.
    /// Returns whether the key was fully handled.
    fn job_key(&mut self, ev: KeyEvent, now_ms: u64) -> bool {
        let ctrl = ev.modifiers.ctrl();
        match ev.key {
            Key::C if ctrl => {
                crate::log::info!("terminal", "Ctrl+C ends the running program");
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
        if self.job.is_some() && self.job_key(ev, ctx.now_ms) {
            self.scroll_back = 0;
            self.blink = true;
            return;
        }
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
                let mut changed = self.pump(ctx);
                if self.focused {
                    if ctx.now_ms.saturating_sub(self.last_blink_ms) >= BLINK_MS {
                        self.blink = !self.blink;
                        self.last_blink_ms = ctx.now_ms;
                        changed = true;
                    }
                } else if !self.blink {
                    self.blink = true;
                    changed = true;
                }
                if !changed {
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
        canvas.clear(palette::TERM_BG);
        let face = Fonts::MONO;

        // The prompt line (prompt + input) is the last logical line.
        let mut prompt = self.input_prefix();
        prompt.push(Span::new(self.editor.text(), palette::TERM_TEXT));
        let prompt_line = Line { spans: prompt };
        let prompt_prefix: usize = self.input_prefix().iter().map(|s| s.text.chars().count()).sum();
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
