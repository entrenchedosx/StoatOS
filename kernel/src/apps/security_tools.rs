//! Tiger Security Tools: the installed security collection, read from the real
//! package registry.
//!
//! There are no demonstration rows here. Each entry is a package this system
//! knows how to use; the window asks TigerPKG what is actually installed, shows
//! the version it found, and launches the installed executable through the same
//! fork+exec path the Terminal's `launch` command uses. A tool that is not
//! installed is shown as unavailable with the package to install, and a tool
//! whose installation is incomplete is reported as such instead of being
//! offered.
//!
//! The window is kernel-hosted, like Tiger Installer, because reading the
//! installed-application registry and starting a registered executable are
//! trusted desktop actions. It grants no new privilege to any Ring 3 process,
//! and the tools it starts run unprivileged in Ring 3.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use tiger_gfx::canvas::Canvas;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect, Size};
use tiger_input::{Button, Key, PointerKind};

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::ui::theme::{Fonts, palette};
use crate::ui::widgets::{self, ButtonKind, Interaction};

/// The tools this build of the operating system knows how to present. An entry
/// is not a claim that the tool is installed: that comes from TigerPKG.
struct Known {
    id: &'static str,
    name: &'static str,
    category: &'static str,
    description: &'static str,
    usage: &'static str,
}

const KNOWN: [Known; 2] = [
    Known {
        id: "org.tigeros.yara",
        name: "YARA",
        category: "Malware analysis",
        description: "Compiles YARA rules and scans files with text, hexadecimal and regular-expression patterns. Upstream YARA 4.5.4.",
        usage: "yara RULES_FILE TARGET_FILE",
    },
    Known {
        id: "org.tigeros.ent",
        name: "ENT",
        category: "Entropy analysis",
        description: "Byte entropy, chi-square, arithmetic mean, Monte Carlo pi and serial correlation, used to spot packed or encrypted data.",
        usage: "ent FILE",
    },
];

struct Row {
    known: usize,
    installed: bool,
    version: String,
    publisher: String,
    exec: String,
}

pub struct SecurityTools {
    rows: Vec<Row>,
    broken: Vec<String>,
    selected: usize,
    notice: Option<(String, String)>,
    size: Size,
    hover_launch: bool,
    hover_refresh: bool,
}

impl Default for SecurityTools {
    fn default() -> Self {
        Self::new()
    }
}

impl SecurityTools {
    pub fn new() -> Self {
        let mut app = SecurityTools {
            rows: Vec::new(),
            broken: Vec::new(),
            selected: 0,
            notice: None,
            size: Size::new(720, 440),
            hover_launch: false,
            hover_refresh: false,
        };
        app.refresh();
        app
    }

    /// Reads the installed-application registry. This is the only source of the
    /// installed state shown in the window.
    fn refresh(&mut self) {
        let (apps, broken) = crate::fs::with(|fs| tiger_pkg::list(fs));
        self.broken = broken;
        self.rows = KNOWN
            .iter()
            .enumerate()
            .map(|(known, entry)| match apps.iter().find(|app| app.manifest.id == entry.id) {
                Some(app) => Row {
                    known,
                    installed: true,
                    version: format!("{}", app.manifest.version),
                    publisher: app.manifest.publisher.clone(),
                    exec: app.exec_path(),
                },
                None => Row { known, installed: false, version: String::new(), publisher: String::new(), exec: String::new() },
            })
            .collect();
        if self.selected >= self.rows.len() {
            self.selected = 0;
        }
        let installed = self.rows.iter().filter(|row| row.installed).count();
        crate::log::info!(
            "security-tools",
            "registry: {installed} installed of {} known, {} incomplete",
            self.rows.len(),
            self.broken.len()
        );
    }

    fn launch(&mut self) {
        let Some(row) = self.rows.get(self.selected) else { return };
        let entry = &KNOWN[row.known];
        if !row.installed {
            self.notice = Some((String::from("This tool is not installed"), format!("Install a signed {} package to use it.", entry.name)));
            return;
        }
        let id = entry.id;
        let Some(app) = crate::fs::with(|fs| tiger_pkg::load(fs, id)) else {
            self.notice = Some((String::from("The installation is incomplete"), String::from(id)));
            self.refresh();
            return;
        };
        let path = app.exec_path();
        let argv = alloc::vec![path.clone().into_bytes()];
        match crate::process::spawn_argv(&path, argv, Vec::new(), "/home/tiger") {
            Ok(pid) => {
                crate::log::info!("security-tools", "launched {} as PID {pid}", entry.id);
                self.notice = Some((format!("{} started", app.manifest.name), format!("{path} - PID {pid}")));
            }
            Err(error) => self.notice = Some((format!("Could not start {}", app.manifest.name), String::from(error))),
        }
    }

    fn row_rect(&self, index: usize) -> Rect {
        Rect::new(16, 74 + index as i32 * 52, 300, 46)
    }

    fn launch_rect(&self) -> Rect {
        Rect::new(self.size.w - 168, self.size.h - 52, 152, 34)
    }

    fn refresh_rect(&self) -> Rect {
        Rect::new(16, self.size.h - 52, 120, 34)
    }

    fn selected_row(&self) -> Option<&Row> {
        self.rows.get(self.selected)
    }
}

impl App for SecurityTools {
    fn kind(&self) -> AppKind {
        AppKind::SecurityTools
    }

    fn title(&self) -> String {
        String::from("Tiger Security Tools")
    }

    fn take_notice(&mut self) -> Option<(String, String)> {
        self.notice.take()
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match event {
            AppEvent::Key(key) if key.pressed && !key.repeat => match key.key {
                Key::Up => {
                    if self.selected > 0 {
                        self.selected -= 1;
                        ctx.invalidate();
                    }
                }
                Key::Down => {
                    if self.selected + 1 < self.rows.len() {
                        self.selected += 1;
                        ctx.invalidate();
                    }
                }
                Key::Enter => {
                    self.launch();
                    ctx.invalidate();
                }
                Key::R => {
                    self.refresh();
                    ctx.invalidate();
                }
                _ => {}
            },
            AppEvent::Pointer(pointer) => {
                match pointer.kind {
                    PointerKind::ButtonDown(Button::Left) => {
                        let p = Point::new(pointer.x, pointer.y);
                        if self.launch_rect().contains(p) {
                            self.launch();
                            ctx.invalidate();
                            return;
                        }
                        if self.refresh_rect().contains(p) {
                            self.refresh();
                            ctx.invalidate();
                            return;
                        }
                        for index in 0..self.rows.len() {
                            if self.row_rect(index).contains(p) {
                                self.selected = index;
                                ctx.invalidate();
                                return;
                            }
                        }
                    }
                    PointerKind::Move => {
                        let p = Point::new(pointer.x, pointer.y);
                        let launch = self.launch_rect().contains(p);
                        let refresh = self.refresh_rect().contains(p);
                        if launch != self.hover_launch || refresh != self.hover_refresh {
                            self.hover_launch = launch;
                            self.hover_refresh = refresh;
                            ctx.invalidate();
                        }
                    }
                    _ => {}
                }
            }
            AppEvent::Resized(size) => {
                self.size = *size;
                ctx.invalidate();
            }
            _ => {}
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        let size = canvas.size();
        self.size = size;
        canvas.clear(palette::SURFACE);
        canvas.fill_rect(Rect::new(0, 0, size.w, 56), palette::SURFACE_RAISED);
        canvas.hline(0, 56, size.w, palette::BORDER);
        canvas.draw_text(Fonts::HEADING, Point::new(18, 14), "Tiger Security Tools", palette::TEXT);
        let installed = self.rows.iter().filter(|row| row.installed).count();
        canvas.draw_text(
            Fonts::SMALL,
            Point::new(18, 38),
            &format!("{installed} of {} collection tools installed", self.rows.len()),
            palette::TEXT_DIM,
        );

        for (index, row) in self.rows.iter().enumerate() {
            let entry = &KNOWN[row.known];
            let rect = self.row_rect(index);
            let selected = index == self.selected;
            canvas.fill_rounded_rect(rect, 8, if selected { ctx.theme.accent_lo } else { palette::SURFACE_RAISED });
            if selected {
                canvas.stroke_rounded_rect(rect, 8, 1, ctx.theme.accent);
            }
            canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(rect.x + 12, rect.y + 6), entry.name, palette::TEXT);
            let status = if row.installed { format!("v{} - installed", row.version) } else { String::from("not installed") };
            canvas.draw_text(
                Fonts::SMALL,
                Point::new(rect.x + 12, rect.y + 26),
                &format!("{} - {status}", entry.category),
                if row.installed { palette::TEXT_DIM } else { palette::TEXT_FAINT },
            );
        }

        // Detail panel.
        let panel = Rect::new(332, 74, size.w - 348, size.h - 146);
        canvas.fill_rounded_rect(panel, 10, palette::SURFACE_RAISED);
        if let Some(row) = self.selected_row() {
            let entry = &KNOWN[row.known];
            let mut y = panel.y + 14;
            canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(panel.x + 14, y), entry.name, palette::TEXT);
            y += 26;
            canvas.draw_text(Fonts::SMALL, Point::new(panel.x + 14, y), entry.category, palette::TEXT_DIM);
            y += 24;
            for line in wrap(entry.description, (panel.w - 28) as usize) {
                canvas.draw_text(Fonts::SMALL, Point::new(panel.x + 14, y), &line, palette::TEXT);
                y += 18;
            }
            y += 10;
            canvas.draw_text(Fonts::SMALL, Point::new(panel.x + 14, y), "Usage", palette::TEXT_DIM);
            y += 20;
            canvas.draw_text(Fonts::MONO_SMALL, Point::new(panel.x + 14, y), entry.usage, palette::TEXT);
            y += 26;
            if row.installed {
                canvas.draw_text(Fonts::SMALL, Point::new(panel.x + 14, y), &format!("Publisher: {}", row.publisher), palette::TEXT_DIM);
                y += 18;
                canvas.draw_text(Fonts::SMALL, Point::new(panel.x + 14, y), &row.exec, palette::TEXT_FAINT);
            } else {
                canvas.draw_text(
                    Fonts::SMALL,
                    Point::new(panel.x + 14, y),
                    "Not installed. Signed packages install with Tiger Apps or `install`.",
                    palette::TEXT_FAINT,
                );
            }
        }

        if !self.broken.is_empty() {
            canvas.draw_text(
                Fonts::SMALL,
                Point::new(16, size.h - 86),
                &format!("{} incomplete installation(s): remove and reinstall", self.broken.len()),
                palette::DANGER,
            );
        }

        widgets::button(canvas, self.refresh_rect(), "Refresh", ButtonKind::Normal, Interaction::new(self.hover_refresh, false), ctx.theme);
        let can_launch = self.selected_row().is_some_and(|row| row.installed);
        if can_launch {
            widgets::button(
                canvas,
                self.launch_rect(),
                "Launch",
                ButtonKind::Primary,
                Interaction::new(self.hover_launch, false),
                ctx.theme,
            );
        } else {
            canvas.fill_rounded_rect(self.launch_rect(), 8, palette::SURFACE_RAISED);
            canvas.stroke_rounded_rect(self.launch_rect(), 8, 1, palette::BORDER);
            canvas.draw_text_in(Fonts::BODY, self.launch_rect(), Align::Center, "Launch", palette::TEXT_FAINT);
        }
    }
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        if !line.is_empty() && line.len() + 1 + word.len() > width {
            lines.push(core::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}
