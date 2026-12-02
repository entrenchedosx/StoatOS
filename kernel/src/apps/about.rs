//! System Information: what this computer is and what it is running.
//!
//! The first page answers the everyday questions (version, processor, memory,
//! display, storage). Build, kernel and driver details are one click away on
//! the second page, so they are available without being in the way.
//!
//! Every value is read from the kernel's `/sys` text files, so the same source
//! runs inside the kernel (compatibility mode) and as an isolated Ring 3
//! process, where `/sys` is the only window onto kernel state it has.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::color::Color;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect};
use stoat_input::{Button, Key, PointerEvent, PointerKind};
use stoat_util::human;
use stoat_util::kv::labelled;

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::sysinfo;
use crate::ui::icons;
use crate::ui::theme::{Fonts, palette};
use crate::ui::widgets::{self, ButtonKind, Interaction};

const HEADER_H: i32 = 128;
const FOOTER_H: i32 = 52;
const ROW_H: i32 = 25;

pub struct About {
    /// Showing the technical page instead of the summary.
    details: bool,
    hover_button: bool,
    size: stoat_gfx::geom::Size,
}

impl Default for About {
    fn default() -> Self {
        Self::new()
    }
}

impl About {
    pub fn new() -> Self {
        Self { details: false, hover_button: false, size: AppKind::About.default_size() }
    }

    fn toggle_details(&mut self, ctx: &mut AppCtx) {
        self.details = !self.details;
        crate::log::info!("about", "showing {}", if self.details { "technical details" } else { "the summary" });
        ctx.invalidate();
    }

    fn button_rect(size: stoat_gfx::geom::Size) -> Rect {
        Rect::new(28, size.h - FOOTER_H + 10, 170, 30)
    }

    /// The everyday facts.
    fn summary_rows() -> Vec<(&'static str, String)> {
        let cpu = sysinfo::cpuinfo_text();
        let memory = sysinfo::meminfo_text();
        let display = sysinfo::display_text();
        let uptime = sysinfo::uptime_text();
        let release = sysinfo::os_release();
        alloc::vec![
            ("Processor", String::from(labelled(&cpu, "Model name").unwrap_or("Unknown"))),
            ("Memory", memory_summary(&memory)),
            ("Display", display_summary(&display)),
            ("Storage", storage_summary()),
            ("Running for", uptime_summary(&uptime)),
            ("License", String::from(release_value(&release, "LICENSE").unwrap_or("Unknown"))),
            ("Repository", String::from(release_value(&release, "HOME_URL").unwrap_or("Unavailable"))),
        ]
    }

    /// Build, kernel and driver details for people debugging or reporting a problem.
    fn detail_rows() -> Vec<(&'static str, String)> {
        let version = sysinfo::version_line();
        let release = sysinfo::os_release();
        let (revision, toolchain) = build_parts(&version);
        let boot = sysinfo::boot_text();
        let memory = sysinfo::meminfo_text();
        alloc::vec![
            ("Build", format!("{revision} · {} profile", release_value(&release, "BUILD_PROFILE").unwrap_or("unknown"))),
            ("Userspace ABI", String::from(release_value(&release, "ABI_VERSION").unwrap_or("Unknown"))),
            ("Toolchain", String::from(toolchain)),
            ("Architecture", format!("x86-64 · {}", release_value(&release, "BUILD_TARGET").unwrap_or("unknown target"))),
            (
                "Bootloader",
                format!(
                    "{} ({})",
                    labelled(&boot, "Bootloader").unwrap_or("unknown"),
                    labelled(&boot, "Firmware").unwrap_or("unknown firmware")
                )
            ),
            ("Processors", sysinfo::cpu_summary()),
            ("CPU ticks", sysinfo::cpu_tick_summary()),
            ("Memory", memory_summary(&memory)),
            (
                "Kernel heap",
                format!(
                    "{} in use, {} committed, {} allocations",
                    labelled(&memory, "Heap in use").unwrap_or("?"),
                    labelled(&memory, "Heap committed").unwrap_or("?"),
                    labelled(&memory, "Heap allocations").unwrap_or("?")
                )
            ),
            ("How apps run", String::from(sysinfo::applications())),
            ("File system", crate::fs::storage_description()),
            ("Disks", sysinfo::block_summary()),
            ("USB input", sysinfo::usb_summary()),
        ]
    }
}

/// The value of `KEY="value"` in os-release text, without the quotes.
fn release_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| Some(line.strip_prefix(key)?.strip_prefix('=')?.trim_matches('"')))
}

/// Splits `StoatOS 3.1.0 (abc1234 (clean)) x86_64, built with rustc ...` into
/// the revision text and the toolchain description.
fn build_parts(line: &str) -> (&str, &str) {
    let toolchain = line.split_once("built with ").map_or("unknown", |(_, tool)| tool.trim());
    let revision = line.split_once('(').and_then(|(_, rest)| rest.split_once(") x86_64")).map_or("unknown", |(revision, _)| revision);
    (revision, toolchain)
}

/// How much of the data disk is used, and whether files survive a restart.
fn storage_summary() -> String {
    match crate::fs::with(|v| v.space("/home")) {
        Ok(space) if space.persistent => {
            format!("{} used of {}", human::bytes(space.used_bytes), human::bytes(space.total_bytes))
        }
        _ => String::from("No data disk. Files are lost when the computer restarts."),
    }
}

/// `Frames used: 14336 (56.0 MiB)` and `Usable RAM: 503.0 MiB` as one sentence.
fn memory_summary(text: &str) -> String {
    let used = labelled(text, "Frames used").and_then(|v| v.split_once('(')).map(|(_, rest)| rest.trim_end_matches(')').trim());
    match (used, labelled(text, "Usable RAM")) {
        (Some(used), Some(total)) => format!("{used} used of {total}"),
        _ => String::from("Unavailable"),
    }
}

/// `Framebuffer: 1280x800, 32 bpp, pitch 5120 bytes` as `1280x800 @ 32 bpp`.
fn display_summary(text: &str) -> String {
    let Some(value) = labelled(text, "Framebuffer") else { return String::from("none") };
    let mut parts = value.split(',').map(str::trim);
    match (parts.next(), parts.next()) {
        (Some(size), Some(depth)) => format!("{size} @ {depth}"),
        _ => String::from(value),
    }
}

/// The parenthesised duration of `42 seconds (42s)`; falls back to the raw line.
fn uptime_summary(text: &str) -> String {
    let line = text.lines().next().unwrap_or("");
    line.split_once('(').map_or_else(|| String::from(line), |(_, rest)| String::from(rest.trim_end_matches(')')))
}

impl App for About {
    fn kind(&self) -> AppKind {
        AppKind::About
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match *event {
            // The only dynamic content is uptime and memory, refreshed on the tick.
            AppEvent::Tick => ctx.invalidate(),
            AppEvent::Resized(size) => {
                self.size = size;
                ctx.invalidate();
            }
            AppEvent::Pointer(PointerEvent { x, y, kind, .. }) => {
                let over = Self::button_rect(self.size).contains(Point::new(x, y));
                if over != self.hover_button {
                    self.hover_button = over;
                    ctx.invalidate();
                }
                if over && kind == PointerKind::ButtonDown(Button::Left) {
                    self.toggle_details(ctx);
                }
            }
            AppEvent::PointerLeft => {
                if self.hover_button {
                    self.hover_button = false;
                    ctx.invalidate();
                }
            }
            AppEvent::Key(key) if key.pressed && matches!(key.key, Key::Enter | Key::Space | Key::D) => self.toggle_details(ctx),
            _ => {}
        }
    }

    fn tick_interval_ms(&self) -> Option<u64> {
        Some(1000)
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        let size = canvas.size();
        self.size = size;
        let area = Rect::new(0, 0, size.w, size.h);
        canvas.clear(palette::surface());

        // Header band.
        let header = Rect::new(0, 0, area.w, HEADER_H);
        canvas.fill_rect_paint(header, stoat_gfx::canvas::Paint::Vertical(palette::surface_raised(), palette::surface()));
        let logo = Rect::new(28, 24, 80, 80);
        canvas.fill_rounded_rect(logo.translate(0, 4).outset(2), logo.h / 2, Color::BLACK.with_alpha(70));
        icons::draw_logo(canvas, logo, ctx.theme);
        canvas.draw_text(Fonts::DISPLAY, Point::new(128, 20), "StoatOS", palette::text());
        canvas.draw_text(Fonts::LARGE, Point::new(130, 72), &format!("Version {}", sysinfo::Build::VERSION), palette::text_dim());
        canvas.hline(0, header.bottom(), area.w, palette::border());

        // Information table.
        let mut y = header.bottom() + 14;
        let label_w = 116;
        let rows = if self.details { Self::detail_rows() } else { Self::summary_rows() };
        for (label, value) in rows {
            if y + 24 > area.h - FOOTER_H {
                break;
            }
            canvas.draw_text_in(Fonts::BODY, Rect::new(28, y, label_w, 24), Align::Left, label, palette::text_dim());
            let value_area = Rect::new(28 + label_w, y, area.w - 28 - label_w - 24, 24);
            let fitted = Fonts::BODY.ellipsize(&value, value_area.w);
            canvas.draw_text_in(Fonts::BODY, value_area, Align::Left, &fitted, palette::text());
            y += ROW_H;
        }

        // Footer: switch between the summary and the technical page.
        canvas.hline(0, area.h - FOOTER_H, area.w, palette::border());
        let label = if self.details { "Back to summary" } else { "Technical details" };
        widgets::button(canvas, Self::button_rect(size), label, ButtonKind::Normal, Interaction::new(self.hover_button, false), ctx.theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_line_is_split_into_revision_and_toolchain() {
        let line = "StoatOS 3.1.0 (abc1234 (clean)) x86_64, built with rustc 1.99.0 (deadbeef 2026-01-01)";
        assert_eq!(build_parts(line), ("abc1234 (clean)", "rustc 1.99.0 (deadbeef 2026-01-01)"));
        assert_eq!(build_parts("nonsense"), ("unknown", "unknown"));
    }

    #[test]
    fn release_values_are_unquoted_and_match_whole_keys() {
        let text = "NAME=\"StoatOS\"\nBUILD_ID=\"abc (clean)\"\nBUILD_PROFILE=\"debug\"\n";
        assert_eq!(release_value(text, "BUILD_PROFILE"), Some("debug"));
        assert_eq!(release_value(text, "BUILD_ID"), Some("abc (clean)"));
        assert_eq!(release_value(text, "BUILD"), None);
        assert_eq!(release_value(text, "MISSING"), None);
    }

    #[test]
    fn memory_text_becomes_one_sentence() {
        let text = "Usable RAM:       503.0 MiB\nFrame size:       4096 bytes\nFrames used:      14336 (56.0 MiB)\n";
        assert_eq!(memory_summary(text), "56.0 MiB used of 503.0 MiB");
        assert_eq!(memory_summary(""), "Unavailable");
    }

    #[test]
    fn display_and_uptime_are_summarised() {
        assert_eq!(display_summary("Framebuffer:  1280x800, 32 bpp, pitch 5120 bytes\n"), "1280x800 @ 32 bpp");
        assert_eq!(display_summary("no display"), "none");
        assert_eq!(uptime_summary("125 seconds (2m 5s)\ntimer ticks: 125000 at 1000 Hz\n"), "2m 5s");
        assert_eq!(uptime_summary("unavailable"), "unavailable");
    }
}
