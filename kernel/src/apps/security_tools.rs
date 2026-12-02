//! Stoat Security Tools: the installed security collection, read from the real
//! package registry.
//!
//! There are no demonstration rows here. Each entry is a package this system
//! knows how to use; the window asks StoatPKG what is actually installed, shows
//! the version it found, and launches the installed executable through the same
//! fork+exec path the Terminal's `launch` command uses. A tool that is not
//! installed is shown as unavailable with the package to install, and a tool
//! whose installation is incomplete is reported as such instead of being
//! offered.
//!
//! The window is kernel-hosted, like Stoat Installer, because reading the
//! installed-application registry and starting a registered executable are
//! trusted desktop actions. It grants no new privilege to any Ring 3 process,
//! and the tools it starts run unprivileged in Ring 3.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_input::{Button, Key, PointerKind};

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::ui::theme::{Fonts, metrics, palette};
use crate::ui::widgets::{self, ButtonKind, Interaction};

/// The tools this build of the operating system knows how to present. An entry
/// is not a claim that the tool is installed: that comes from StoatPKG.
struct Known {
    id: &'static str,
    name: &'static str,
    category: &'static str,
    description: &'static str,
    usage: &'static str,
}

const KNOWN: [Known; 2] = [
    Known {
        id: "yara",
        name: "YARA",
        category: "Malware detection",
        description: "Scans files for patterns described by rules you write, such as text, bytes and expressions. Version 4.5.4. Run it from Terminal.",
        usage: "yara RULES_FILE TARGET_FILE",
    },
    Known {
        id: "ent",
        name: "ENT",
        category: "File analysis",
        description: "Measures how random a file's bytes are. A very random file is often packed or encrypted. Run it from Terminal.",
        usage: "ent FILE",
    },
];

struct Row {
    known: usize,
    installed: bool,
    version: String,
    publisher: String,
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
        let (apps, broken) = crate::fs::with(|fs| stoat_pkg::list(fs));
        self.broken = broken;
        self.rows = KNOWN
            .iter()
            .enumerate()
            .map(|(known, entry)| match apps.iter().find(|app| app.manifest.id == entry.id) {
                Some(app) => {
                    Row { known, installed: true, version: format!("{}", app.manifest.version), publisher: app.manifest.publisher.clone() }
                }
                None => Row { known, installed: false, version: String::new(), publisher: String::new() },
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
            self.notice =
                Some((String::from("This tool isn't installed"), format!("Install the {} package from Apps to use it.", entry.name)));
            return;
        }
        let id = entry.id;
        let Some(app) = crate::fs::with(|fs| stoat_pkg::load(fs, id)) else {
            self.notice = Some((String::from("This tool didn't finish installing"), String::from(id)));
            self.refresh();
            return;
        };
        let path = app.exec_path();
        let argv = alloc::vec![path.clone().into_bytes()];
        match crate::process::spawn_argv(&path, argv, Vec::new(), "/home/stoat") {
            Ok(pid) => {
                crate::log::info!("security-tools", "launched {} as PID {pid}", entry.id);
                self.notice = Some((format!("{} started", app.manifest.name), format!("{path} - PID {pid}")));
            }
            Err(error) => self.notice = Some((format!("Couldn't open {}", app.manifest.name), String::from(error))),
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
        String::from("Security Tools")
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
            AppEvent::Pointer(pointer) => match pointer.kind {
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
            },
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
        canvas.clear(palette::surface());
        canvas.fill_rect(Rect::new(0, 0, size.w, 56), palette::surface_raised());
        canvas.hline(0, 56, size.w, palette::border());
        canvas.draw_text(Fonts::HEADING, Point::new(18, 14), "Security Tools", palette::text());
        let installed = self.rows.iter().filter(|row| row.installed).count();
        canvas.draw_text(
            Fonts::SMALL,
            Point::new(18, 38),
            &format!("{installed} of {} tools installed", self.rows.len()),
            palette::text_dim(),
        );

        for (index, row) in self.rows.iter().enumerate() {
            let entry = &KNOWN[row.known];
            let rect = self.row_rect(index);
            let selected = index == self.selected;
            canvas.fill_rounded_rect(rect, metrics::RADIUS_MD, if selected { ctx.theme.accent_lo } else { palette::surface_raised() });
            if selected {
                canvas.stroke_rounded_rect(rect, metrics::RADIUS_MD, 1, ctx.theme.accent);
            }
            canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(rect.x + 12, rect.y + 6), entry.name, palette::text());
            let status = if row.installed { format!("version {}", row.version) } else { String::from("Not installed") };
            canvas.draw_text(
                Fonts::SMALL,
                Point::new(rect.x + 12, rect.y + 26),
                &format!("{} · {status}", entry.category),
                if row.installed { palette::text_dim() } else { palette::text_faint() },
            );
        }

        // Detail panel.
        let panel = Rect::new(332, 74, size.w - 348, size.h - 146);
        canvas.fill_rounded_rect(panel, metrics::RADIUS_LG, palette::surface_raised());
        if let Some(row) = self.selected_row() {
            let entry = &KNOWN[row.known];
            let mut y = panel.y + 14;
            canvas.draw_text(Fonts::BODY_MEDIUM, Point::new(panel.x + 14, y), entry.name, palette::text());
            y += 26;
            canvas.draw_text(Fonts::SMALL, Point::new(panel.x + 14, y), entry.category, palette::text_dim());
            y += 24;
            for line in wrap(entry.description, (panel.w - 28) as usize) {
                canvas.draw_text(Fonts::SMALL, Point::new(panel.x + 14, y), &line, palette::text());
                y += 18;
            }
            y += 10;
            canvas.draw_text(Fonts::SMALL, Point::new(panel.x + 14, y), "Usage", palette::text_dim());
            y += 20;
            canvas.draw_text(Fonts::MONO_SMALL, Point::new(panel.x + 14, y), entry.usage, palette::text());
            y += 26;
            if row.installed {
                canvas.draw_text(Fonts::SMALL, Point::new(panel.x + 14, y), &format!("Publisher: {}", row.publisher), palette::text_dim());
            } else {
                canvas.draw_text(
                    Fonts::SMALL,
                    Point::new(panel.x + 14, y),
                    "Not installed. Install its package from Apps.",
                    palette::text_faint(),
                );
            }
        }

        if !self.broken.is_empty() {
            canvas.draw_text(
                Fonts::SMALL,
                Point::new(16, size.h - 86),
                &format!("{} didn't finish installing. Remove and reinstall.", stoat_util::human::count(self.broken.len(), "tool")),
                palette::danger(),
            );
        }

        widgets::button(canvas, self.refresh_rect(), "Refresh", ButtonKind::Normal, Interaction::new(self.hover_refresh, false), ctx.theme);
        let can_launch = self.selected_row().is_some_and(|row| row.installed);
        if can_launch {
            widgets::button(canvas, self.launch_rect(), "Open", ButtonKind::Primary, Interaction::new(self.hover_launch, false), ctx.theme);
        } else {
            canvas.fill_rounded_rect(self.launch_rect(), metrics::RADIUS_MD, palette::surface_raised());
            canvas.stroke_rounded_rect(self.launch_rect(), metrics::RADIUS_MD, 1, palette::border());
            canvas.draw_text_in(Fonts::BODY, self.launch_rect(), Align::Center, "Open", palette::text_faint());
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
