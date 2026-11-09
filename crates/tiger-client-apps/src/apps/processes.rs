//! Tiger Processes: the live process table, ending processes and the status
//! lines graphical processes publish, built from TigerUI controls.
//!
//! Everything here runs in the application's own Ring 3 address space. The
//! table comes from the PROCESS_INFO syscall, and ending a process uses KILL,
//! which the kernel only permits for processes this one started or when the
//! launcher granted it the KILL_ANY capability.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use tiger_gfx::canvas::Canvas;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect, Size};
use tiger_input::{Key, KeyEvent, PointerKind};
use tiger_ui::controls::{Button, ButtonEvent, ListEvent, ListView, TextField};
use tiger_util::human;

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::ui::theme::{Fonts, palette};
use crate::ui::widgets::ButtonKind;

const PAD: i32 = 16;
const HEADER_HEIGHT: i32 = 66;
const ROW_HEIGHT: i32 = 26;
const WORKER: &str = "/bin/tiger-status.elf";

/// One line of the kernel's process table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessRow {
    pub pid: u64,
    pub parent: u64,
    pub state: String,
    pub switches: u64,
    pub preemptions: u64,
    pub frames: u64,
    pub name: String,
}

impl ProcessRow {
    /// Frames are 4 KiB pages of private memory.
    pub fn memory_bytes(&self) -> u64 {
        self.frames.saturating_mul(4096)
    }
}

/// Parses PROCESS_INFO output. Malformed lines are skipped rather than
/// guessed at, so a short or corrupted reply never produces phantom processes.
pub fn parse_table(text: &str) -> Vec<ProcessRow> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let row = ProcessRow {
                pid: fields.next()?.parse().ok()?,
                parent: fields.next()?.parse().ok()?,
                state: String::from(fields.next()?),
                switches: fields.next()?.parse().ok()?,
                preemptions: fields.next()?.parse().ok()?,
                frames: fields.next()?.parse().ok()?,
                name: fields.collect::<Vec<_>>().join(" "),
            };
            (!row.name.is_empty()).then_some(row)
        })
        .collect()
}

/// Parses PROCESS_MESSAGES output: records of `pid`, newline, message, 0x1E.
pub fn parse_messages(text: &str) -> Vec<(u64, String)> {
    text.split('\u{1e}')
        .filter_map(|record| {
            let (pid, message) = record.split_once('\n')?;
            Some((pid.trim().parse().ok()?, String::from(message)))
        })
        .collect()
}

/// A readable scheduler state: the kernel prints Rust's debug form.
pub fn describe_state(raw: &str) -> String {
    let (name, argument) = raw.split_once('(').map_or((raw, ""), |(name, rest)| (name, rest.trim_end_matches(')')));
    match name {
        "Runnable" => String::from("Running"),
        "Sleeping" => String::from("Sleeping"),
        "Waiting" => format!("Waiting for PID {argument}"),
        "GuiWait" => String::from("Waiting for events"),
        "FsWait" => String::from("Waiting for the disk"),
        "KernelSleep" => String::from("Kernel thread asleep"),
        "Terminated" => format!("Exited ({argument})"),
        other => String::from(other),
    }
}

/// A key press without Ctrl or Alt held.
fn plain(key: &KeyEvent) -> bool {
    !key.modifiers.ctrl() && !key.modifiers.alt()
}

/// The reason an operation on a process failed, in words.
pub fn explain_error(code: i64) -> &'static str {
    match code {
        -1 => "not permitted: only processes started here can be controlled",
        -2 => "no such process",
        -11 => "its input queue is full",
        -13 => "the desktop cannot be ended",
        -12 => "out of memory",
        _ => "the kernel refused the request",
    }
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    columns: Rect,
    list: Rect,
    end: Rect,
    worker: Rect,
    messages: Rect,
    input: Rect,
    notice: Rect,
}

fn layout(size: Size) -> Layout {
    let width = (size.w - 2 * PAD).max(0);
    let list_height = (size.h - 98 - 214).max(78);
    let list = Rect::new(PAD, 98, width, list_height);
    let buttons_y = list.bottom() + 8;
    let messages_top = buttons_y + 30 + 34;
    let input = Rect::new(PAD, (size.h - 66).max(messages_top), width, 30);
    Layout {
        columns: Rect::new(PAD, 74, width, 24),
        list,
        end: Rect::new(PAD, buttons_y, 130, 30),
        worker: Rect::new(PAD + 140, buttons_y, 190, 30),
        messages: Rect::new(PAD, messages_top, width, (input.y - messages_top - 8).max(0)),
        input,
        notice: Rect::new(PAD, size.h - 30, width, 20),
    }
}

/// Column x offsets and widths inside a row of `width` pixels.
fn columns(width: i32) -> [(i32, i32); 6] {
    let fixed = [56, 0, 170, 60, 90, 80];
    let flexible = (width - fixed.iter().sum::<i32>()).max(80);
    let mut x = 0;
    core::array::from_fn(|i| {
        let w = if i == 1 { flexible } else { fixed[i] };
        let column = (x, w);
        x += w;
        column
    })
}

pub struct Processes {
    rows: Vec<ProcessRow>,
    messages: Vec<(u64, String)>,
    list: ListView,
    selected_pid: Option<u64>,
    end: Button,
    worker: Button,
    input: TextField,
    notice: String,
    size: Size,
    /// Processes this application started; they are ended when it exits.
    started: Vec<u64>,
    /// The process whose End request is waiting for a second press.
    confirm_end: Option<u64>,
}

impl Default for Processes {
    fn default() -> Self {
        Self::new()
    }
}

impl Processes {
    pub fn new() -> Self {
        let mut app = Self {
            rows: Vec::new(),
            messages: Vec::new(),
            list: ListView::new(ROW_HEIGHT),
            selected_pid: None,
            end: Button::new("End Process", ButtonKind::Primary),
            worker: Button::new("Start Status Worker", ButtonKind::Normal),
            input: TextField { focused: true, ..TextField::default() },
            notice: String::new(),
            size: AppKind::Status.default_size(),
            started: Vec::new(),
            confirm_end: None,
        };
        app.refresh();
        app
    }

    fn refresh(&mut self) -> bool {
        let rows = parse_table(&crate::process::snapshot());
        let messages = parse_messages(&crate::process::messages());
        let changed = rows != self.rows || messages != self.messages;
        self.rows = rows;
        self.messages = messages;
        // The selection follows the process, not the row number.
        self.list.selected = self.selected_pid.and_then(|pid| self.rows.iter().position(|row| row.pid == pid));
        if self.selected_pid.is_some() && self.list.selected.is_none() {
            self.notice = format!("PID {} has ended", self.selected_pid.unwrap_or(0));
            self.selected_pid = None;
        }
        self.list.clamp(self.rows.len(), layout(self.size).list.h);
        self.end.enabled = self.selected().is_some_and(|row| row.pid != 0 && !row.state.starts_with("Terminated"));
        changed
    }

    fn selected(&self) -> Option<&ProcessRow> {
        self.list.selected.and_then(|index| self.rows.get(index))
    }

    fn select_index(&mut self, index: usize) {
        let pid = self.rows.get(index).map(|row| row.pid);
        if pid != self.selected_pid && self.confirm_end.take().is_some() {
            self.notice = String::from("End cancelled");
        }
        self.selected_pid = pid;
    }

    fn end_selected(&mut self) {
        let Some((pid, name)) = self.selected().filter(|_| self.end.enabled).map(|row| (row.pid, row.name.clone())) else { return };
        // Ending a process loses its unsaved work: ask once.
        if self.confirm_end != Some(pid) {
            self.confirm_end = Some(pid);
            self.notice = format!("End PID {pid} ({name})? Press End Process or Delete again to confirm; select another row to cancel");
            return;
        }
        self.confirm_end = None;
        self.notice = match crate::process::kill_code(pid) {
            Ok(()) => format!("Ended PID {pid}"),
            Err(code) => format!("Cannot end PID {pid}: {}", explain_error(code)),
        };
        self.refresh();
    }

    fn start_worker(&mut self) {
        self.notice = match crate::process::spawn_path(WORKER) {
            Ok(pid) => {
                self.started.push(pid);
                self.select_pid(pid);
                format!("Started status worker as PID {pid}")
            }
            Err(error) => format!("Cannot start the status worker: {error}"),
        };
        self.refresh();
    }

    fn select_pid(&mut self, pid: u64) {
        self.refresh();
        if let Some(index) = self.rows.iter().position(|row| row.pid == pid) {
            self.list.select(index, self.rows.len(), layout(self.size).list.h);
            self.select_index(index);
        }
    }

    fn send_input(&mut self) {
        let Some(pid) = self.selected().map(|row| row.pid) else {
            self.notice = String::from("Select a process to send input to");
            return;
        };
        let mut line = self.input.text.clone();
        line.push('\n');
        self.notice = match crate::process::send_input_code(pid, line.as_bytes()) {
            Ok(()) => {
                self.input.text.clear();
                self.input.caret = 0;
                format!("Sent {} bytes to PID {pid}", line.len())
            }
            Err(code) => format!("Cannot send to PID {pid}: {}", explain_error(code)),
        };
    }

    fn sync_selection(&mut self, index: Option<usize>) {
        if let Some(index) = index {
            self.select_index(index);
        }
        self.end.enabled = self.selected().is_some_and(|row| row.pid != 0 && !row.state.starts_with("Terminated"));
    }
}

impl App for Processes {
    fn kind(&self) -> AppKind {
        AppKind::Status
    }

    fn tick_interval_ms(&self) -> Option<u64> {
        Some(500)
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        let lay = layout(self.size);
        match *event {
            AppEvent::Tick => {
                if self.refresh() {
                    ctx.invalidate();
                }
            }
            AppEvent::Resized(size) => {
                self.size = size;
                self.list.clamp(self.rows.len(), layout(size).list.h);
                ctx.invalidate();
            }
            AppEvent::FocusChanged(focused) => {
                self.input.focused = focused;
                ctx.invalidate();
            }
            AppEvent::PointerLeft => {
                let changed = self.list.pointer_left() | self.end.cancel() | self.worker.cancel();
                if changed {
                    ctx.invalidate();
                }
            }
            AppEvent::Pointer(pointer) => {
                let mut redraw = false;
                match self.list.on_pointer(lay.list, pointer, self.rows.len(), ctx.now_ms) {
                    ListEvent::Ignored => {}
                    ListEvent::Changed | ListEvent::Activated(_) => {
                        let selected = self.list.selected;
                        self.sync_selection(selected);
                        redraw = true;
                    }
                }
                if self.end.on_pointer(lay.end, pointer) == ButtonEvent::Clicked {
                    self.end_selected();
                    redraw = true;
                }
                if self.worker.on_pointer(lay.worker, pointer) == ButtonEvent::Clicked {
                    self.start_worker();
                    redraw = true;
                }
                // Button hover/press changes also need a repaint.
                if matches!(pointer.kind, PointerKind::Move | PointerKind::ButtonDown(_) | PointerKind::ButtonUp(_)) {
                    redraw = true;
                }
                if redraw {
                    ctx.invalidate();
                }
            }
            AppEvent::Key(key) if key.pressed => {
                match key.key {
                    Key::Delete if plain(&key) => self.end_selected(),
                    Key::R if key.modifiers.ctrl() => self.start_worker(),
                    Key::Enter | Key::KeypadEnter => self.send_input(),
                    Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End if plain(&key) => {
                        self.list.on_key(key, self.rows.len(), lay.list.h);
                        let selected = self.list.selected;
                        self.sync_selection(selected);
                    }
                    _ => {
                        if !self.input.on_key(key) {
                            return;
                        }
                    }
                }
                ctx.invalidate();
            }
            AppEvent::Key(_) | AppEvent::Drag { .. } => {}
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        let size = canvas.size();
        let lay = layout(size);
        canvas.clear(palette::SURFACE);
        canvas.fill_rect(Rect::new(0, 0, size.w, HEADER_HEIGHT), palette::SURFACE_RAISED);
        canvas.draw_text(Fonts::HEADING, Point::new(PAD + 2, 10), "Processes", palette::TEXT);
        let memory: u64 = self.rows.iter().map(ProcessRow::memory_bytes).sum();
        let summary = format!("{} processes · {} private memory", self.rows.len(), human::bytes(memory));
        canvas.draw_text(Fonts::SMALL, Point::new(PAD + 2, 40), &summary, palette::TEXT_DIM);
        canvas.hline(0, HEADER_HEIGHT, size.w, palette::BORDER);

        let cols = columns(lay.columns.w);
        let titles = ["PID", "Name", "State", "Parent", "Memory", "Switches"];
        for (i, title) in titles.iter().enumerate() {
            let align = if matches!(i, 0 | 3 | 4 | 5) { Align::Right } else { Align::Left };
            let cell = Rect::new(lay.columns.x + cols[i].0 + 6, lay.columns.y, cols[i].1 - 12, lay.columns.h);
            canvas.draw_text_in(Fonts::SMALL, cell, align, title, palette::TEXT_FAINT);
        }
        canvas.hline(lay.columns.x, lay.columns.bottom(), lay.columns.w, palette::BORDER);

        {
            let mut view = canvas.clipped(lay.list);
            for index in self.list.visible_rows(self.rows.len(), lay.list.h) {
                let row = &self.rows[index];
                let rect = self.list.row_rect(lay.list, index);
                let selected = self.list.selected == Some(index);
                if selected {
                    view.fill_rounded_rect(rect.inset(1), 4, ctx.theme.accent.with_alpha(46));
                } else if self.list.hover == Some(index) {
                    view.fill_rounded_rect(rect.inset(1), 4, palette::SURFACE_HOVER);
                }
                let dim = row.state.starts_with("Terminated");
                let ink = if dim { palette::TEXT_FAINT } else { palette::TEXT };
                let cells = [
                    (format!("{}", row.pid), Align::Right),
                    (row.name.clone(), Align::Left),
                    (describe_state(&row.state), Align::Left),
                    (format!("{}", row.parent), Align::Right),
                    (human::bytes(row.memory_bytes()), Align::Right),
                    (format!("{}", row.switches), Align::Right),
                ];
                for (i, (text, align)) in cells.iter().enumerate() {
                    let cell = Rect::new(lay.list.x + cols[i].0 + 6, rect.y, cols[i].1 - 12, rect.h);
                    let fitted = Fonts::BODY.ellipsize(text, cell.w);
                    view.draw_text_in(Fonts::BODY, cell, *align, &fitted, ink);
                }
            }
        }
        if self.rows.is_empty() {
            canvas.draw_text_in(Fonts::BODY, lay.list, Align::Center, "The process table is empty", palette::TEXT_DIM);
        }

        self.end.paint(canvas, lay.end, ctx.theme, false);
        self.worker.paint(canvas, lay.worker, ctx.theme, false);
        canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(PAD, lay.end.bottom() + 12), "Messages from graphical processes", ctx.theme.accent);

        {
            let mut messages = canvas.clipped(lay.messages);
            let mut y = lay.messages.y;
            if self.messages.is_empty() {
                messages.draw_text(
                    Fonts::SMALL,
                    Point::new(lay.messages.x, y),
                    "None yet. Start the status worker to see one.",
                    palette::TEXT_DIM,
                );
            }
            let line = Fonts::MONO.line_height + 2;
            'records: for (pid, message) in &self.messages {
                for (i, text) in message.lines().enumerate() {
                    if y + line > lay.messages.bottom() {
                        break 'records;
                    }
                    let text = if i == 0 { format!("[{pid}] {text}") } else { format!("     {text}") };
                    messages.draw_text_grid(Fonts::MONO, lay.messages.x, y + Fonts::MONO.cap_height(), &text, palette::TEXT);
                    y += line;
                }
            }
        }

        let target = self.selected().map_or(String::from("select a process"), |row| format!("PID {}", row.pid));
        self.input.paint(canvas, lay.input, &format!("Send a line to {target}"), ctx.theme);
        if !self.notice.is_empty() {
            canvas.draw_text_in(Fonts::SMALL, lay.notice, Align::Left, &self.notice, palette::TEXT_DIM);
        }
    }

    fn request_close(&mut self, _now_ms: u64) -> bool {
        for pid in self.started.drain(..) {
            let _ = crate::process::kill(pid);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "PID PPID STATE       SWITCH PREEMPT FRAMES NAME\n0 0 Runnable 100 5 0 desktop\n4 0 GuiWait(123) 9 1 40 tiger-notes\n7 4 Terminated(137) 3 0 0 worker a\n";

    #[test]
    fn process_table_parses_every_field_and_spaced_names() {
        let rows = parse_table(TABLE);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[1],
            ProcessRow {
                pid: 4,
                parent: 0,
                state: "GuiWait(123)".into(),
                switches: 9,
                preemptions: 1,
                frames: 40,
                name: "tiger-notes".into()
            }
        );
        assert_eq!(rows[2].name, "worker a");
        assert_eq!(rows[1].memory_bytes(), 40 * 4096);
    }

    #[test]
    fn malformed_process_lines_are_skipped_not_guessed() {
        let text = "PID PPID STATE SWITCH PREEMPT FRAMES NAME\n1 0 Runnable 1 1 1\nx 0 Runnable 1 1 1 bad\n2 0 Runnable 1 1 1 good\n\n3 0 Runnable\n";
        let rows = parse_table(text);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].pid, 2);
        assert!(parse_table("").is_empty());
        assert!(parse_table("scheduler starting\n").is_empty());
    }

    #[test]
    fn message_records_split_on_the_separator() {
        let text = "5\nhello\nsecond line\u{1e}9\nother\u{1e}";
        assert_eq!(parse_messages(text), alloc::vec![(5, "hello\nsecond line".into()), (9, "other".into())]);
        assert!(parse_messages("garbage without separator or pid").is_empty());
        assert!(parse_messages("notanumber\nx\u{1e}").is_empty());
    }

    #[test]
    fn states_are_described_in_words() {
        assert_eq!(describe_state("Runnable"), "Running");
        assert_eq!(describe_state("Waiting(12)"), "Waiting for PID 12");
        assert_eq!(describe_state("GuiWait(99)"), "Waiting for events");
        assert_eq!(describe_state("FsWait(5)"), "Waiting for the disk");
        assert_eq!(describe_state("KernelSleep(18446744073709551615)"), "Kernel thread asleep");
        assert_eq!(describe_state("Terminated(137)"), "Exited (137)");
        assert_eq!(describe_state("Mystery"), "Mystery");
    }

    #[test]
    fn layout_keeps_every_region_inside_the_window() {
        for size in [Size::new(800, 470), Size::new(640, 400), Size::new(1920, 1080), Size::new(300, 200)] {
            let l = layout(size);
            assert!(l.list.w >= 0 && l.list.h >= 78, "{size:?}");
            assert!(l.list.bottom() <= l.end.y, "buttons sit below the list");
            assert!(l.messages.y >= l.end.bottom(), "messages sit below the buttons");
            assert!(l.messages.bottom() <= l.input.y);
            if size.h >= 400 {
                assert!(l.input.bottom() <= l.notice.y, "{size:?}");
                assert!(l.notice.bottom() <= size.h, "{size:?}");
            }
        }
    }

    #[test]
    fn columns_fill_the_row_without_overlap() {
        for width in [400, 768, 1900] {
            let cols = columns(width);
            let mut x = 0;
            for (start, w) in cols {
                assert_eq!(start, x);
                assert!(w > 0);
                x += w;
            }
            assert!(x >= width.min(400) - 1);
        }
    }

    #[test]
    fn error_explanations_distinguish_permission_from_absence() {
        assert!(explain_error(-1).contains("not permitted"));
        assert!(explain_error(-2).contains("no such"));
        assert_ne!(explain_error(-1), explain_error(-999));
    }
}
