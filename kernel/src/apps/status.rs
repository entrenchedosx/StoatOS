//! Desktop adapter for process metadata and the bounded GUI_TEXT userspace IPC.
//!
//! The compositor owns drawing. Each message originates in a separate ring-3
//! ELF process; neither a user pointer nor executable user code enters the UI.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::geom::{Point, Rect};
use stoat_input::{Key, PointerKind};

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::ui::theme::{Fonts, palette};

pub struct Status {
    table: String,
    messages: Vec<(u64, String)>,
    scroll: usize,
    notice: String,
    owned_processes: Vec<u64>,
    input: String,
}

impl Status {
    pub fn new() -> Self {
        Self {
            table: crate::process::snapshot(),
            messages: crate::process::gui_snapshot(),
            scroll: 0,
            notice: String::new(),
            owned_processes: Vec::new(),
            input: String::new(),
        }
    }

    fn refresh(&mut self, ctx: &mut AppCtx) {
        let table = crate::process::snapshot();
        let messages = crate::process::gui_snapshot();
        if table != self.table || messages != self.messages {
            self.table = table;
            self.messages = messages;
            ctx.invalidate();
        }
    }
}

impl App for Status {
    fn kind(&self) -> AppKind {
        AppKind::Status
    }

    fn tick_interval_ms(&self) -> Option<u64> {
        Some(250)
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match event {
            AppEvent::Tick => self.refresh(ctx),
            AppEvent::Key(key) if key.pressed && key.key == Key::R && key.modifiers.ctrl() => {
                self.notice = match crate::process::spawn_path("/bin/stoat-status.elf") {
                    Ok(pid) => {
                        self.owned_processes.push(pid);
                        format!("Started userspace status process {pid}")
                    }
                    Err(error) => format!("Cannot start status process: {error}"),
                };
                self.refresh(ctx);
                ctx.invalidate();
            }
            AppEvent::Key(key) if key.pressed => {
                match key.key {
                    Key::Up => self.scroll = self.scroll.saturating_sub(1),
                    Key::Down => self.scroll = (self.scroll + 1).min(self.table.lines().count().saturating_sub(1)),
                    Key::Home => self.scroll = 0,
                    Key::Enter | Key::KeypadEnter => {
                        if let Some((pid, _)) = self.messages.first() {
                            let mut line = self.input.clone();
                            line.push('\n');
                            self.notice = match crate::process::send_input(*pid, line.as_bytes()) {
                                Ok(()) => {
                                    self.input.clear();
                                    format!("Sent {} bytes to PID {pid}", line.len())
                                }
                                Err(error) => format!("Cannot send to PID {pid}: {error}"),
                            };
                        } else {
                            self.notice = String::from("No userspace GUI process to receive input; Ctrl+R launches one");
                        }
                    }
                    Key::Backspace => {
                        self.input.pop();
                    }
                    Key::A if key.modifiers.ctrl() => self.input.clear(),
                    _ => {
                        if let Some(c) = key.character.filter(|c| !c.is_control() && !key.modifiers.ctrl() && !key.modifiers.alt()) {
                            if self.input.len() + c.len_utf8() <= 255 {
                                self.input.push(c);
                            }
                        } else {
                            return;
                        }
                    }
                }
                ctx.invalidate();
            }
            AppEvent::Pointer(pointer) => {
                if let PointerKind::Scroll(notches) = pointer.kind {
                    self.scroll = (self.scroll as i64 - i64::from(notches) * 3)
                        .clamp(0, self.table.lines().count().saturating_sub(1) as i64) as usize;
                    ctx.invalidate();
                }
            }
            AppEvent::Resized(_) => ctx.invalidate(),
            _ => {}
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        let size = canvas.size();
        canvas.clear(palette::surface());
        canvas.fill_rect(Rect::new(0, 0, size.w, 66), palette::surface_raised());
        canvas.draw_text(Fonts::HEADING, Point::new(18, 10), "Processes", palette::text());
        canvas.draw_text(
            Fonts::SMALL,
            Point::new(18, 40),
            "Ctrl+R launches status | Type and Enter sends to first GUI process",
            palette::text_dim(),
        );
        canvas.hline(0, 66, size.w, palette::border());

        let line_h = Fonts::MONO.line_height + 4;
        let table_bottom = (size.h * 3 / 5).max(100);
        let rows = ((table_bottom - 82) / line_h).max(1) as usize;
        let mut table_view = canvas.clipped(Rect::new(16, 78, size.w - 32, (table_bottom - 78).max(0)));
        for (i, line) in self.table.lines().skip(self.scroll).take(rows).enumerate() {
            let baseline = 80 + i as i32 * line_h + Fonts::MONO.cap_height();
            table_view.draw_text_grid(Fonts::MONO, 18, baseline, line, palette::text());
        }

        canvas.hline(16, table_bottom, size.w - 32, palette::border());
        canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(18, table_bottom + 12), "Userspace messages", ctx.theme.accent);
        let mut y = table_bottom + 44;
        if self.messages.is_empty() {
            canvas.draw_text(
                Fonts::SMALL,
                Point::new(18, y),
                "No GUI_TEXT messages received. Ctrl+R starts a test program.",
                palette::text_dim(),
            );
        }
        let mut message_view = canvas.clipped(Rect::new(16, y, size.w - 32, (size.h - y - 58).max(0)));
        for (pid, message) in &self.messages {
            for (i, line) in message.lines().enumerate() {
                if y + line_h > size.h - 58 {
                    break;
                }
                let text = if i == 0 { format!("[{pid}] {line}") } else { format!("    {line}") };
                message_view.draw_text_grid(Fonts::MONO, 18, y + Fonts::MONO.cap_height(), &text, palette::text());
                y += line_h;
            }
        }
        let input = format!("Input: {}", self.input);
        canvas.draw_text(Fonts::SMALL, Point::new(18, size.h - 48), &input, palette::text());
        if !self.notice.is_empty() {
            canvas.draw_text(Fonts::SMALL, Point::new(18, size.h - 24), &self.notice, palette::text_dim());
        }
    }
}

impl Drop for Status {
    fn drop(&mut self) {
        for &pid in &self.owned_processes {
            let _ = crate::process::kill(pid);
        }
    }
}
