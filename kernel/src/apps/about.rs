//! Tiger About: real build, hardware and runtime information.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use tiger_gfx::canvas::Canvas;
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect};
use tiger_util::human;

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::ui::icons;
use crate::ui::theme::{Fonts, palette};
use crate::ui::widgets;
use crate::{arch, boot, memory, sysinfo, time};

pub struct About;

impl About {
    pub fn new() -> Self {
        Self
    }

    /// Label/value rows describing the running system.
    fn rows() -> Vec<(&'static str, String)> {
        let boot = boot::info();
        let cpu = arch::cpu::info();
        let mem = memory::stats();
        let display = boot.framebuffer.map_or(String::from("none"), |fb| format!("{}x{} @ {} bpp", fb.width, fb.height, fb.bits_per_pixel));
        alloc::vec![
            ("Version", format!("TigerOS {}", sysinfo::Build::VERSION)),
            ("Build", format!("{} · {} profile", sysinfo::Build::revision(), sysinfo::Build::PROFILE)),
            ("Toolchain", String::from(sysinfo::Build::RUSTC)),
            ("Architecture", format!("x86-64 · {} · monolithic kernel", sysinfo::Build::TARGET)),
            ("Bootloader", format!("{} {} ({})", boot.bootloader_name, boot.bootloader_version, boot.firmware.name())),
            ("Processor", String::from(cpu.brand())),
            ("Memory", format!("{} used of {} usable", human::bytes(mem.used_bytes()), human::bytes(mem.usable_bytes))),
            (
                "Kernel heap",
                format!(
                    "{} in use, {} committed, {} allocations",
                    human::bytes(mem.heap_used),
                    human::bytes(mem.heap_size),
                    mem.heap_allocs
                )
            ),
            ("Display", display),
            ("Uptime", human::duration(time::uptime_ms() / 1000)),
            ("Applications", String::from("kernel-resident components (no ring-3 userspace yet)")),
            ("File system", String::from("RAM only · volatile · no disk persistence")),
        ]
    }
}

impl App for About {
    fn kind(&self) -> AppKind {
        AppKind::About
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        // The only dynamic content is uptime and memory, refreshed on the tick.
        if matches!(event, AppEvent::Tick | AppEvent::Resized(_)) {
            ctx.invalidate();
        }
    }

    fn tick_interval_ms(&self) -> Option<u64> {
        Some(1000)
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        let size = canvas.size();
        let area = Rect::new(0, 0, size.w, size.h);
        canvas.clear(palette::SURFACE);

        // Header band.
        let header = Rect::new(0, 0, area.w, 128);
        canvas.fill_rect_paint(header, tiger_gfx::canvas::Paint::Vertical(palette::SURFACE_RAISED, palette::SURFACE));
        let logo = Rect::new(28, 24, 80, 80);
        canvas.fill_rounded_rect(logo.translate(0, 4).outset(2), 24, Color::BLACK.with_alpha(70));
        icons::draw_logo(canvas, logo, ctx.theme);
        canvas.draw_text(Fonts::DISPLAY, Point::new(128, 20), "TigerOS", palette::TEXT);
        canvas.draw_text(Fonts::LARGE, Point::new(130, 70), "Tiger Desktop · Rust-native operating system", palette::TEXT_DIM);
        widgets::chip(canvas, Point::new(130, 98), "KERNEL-HOSTED APPS", ctx.theme.accent);
        canvas.hline(0, header.bottom(), area.w, palette::BORDER);

        // Information table.
        let mut y = header.bottom() + 14;
        let label_w = 116;
        for (label, value) in Self::rows() {
            if y + 24 > area.h {
                break;
            }
            canvas.draw_text_in(Fonts::BODY, Rect::new(28, y, label_w, 24), Align::Left, label, palette::TEXT_DIM);
            canvas.draw_text_in(
                Fonts::BODY,
                Rect::new(28 + label_w, y, area.w - 28 - label_w - 24, 24),
                Align::Left,
                &value,
                palette::TEXT,
            );
            y += 25;
        }
    }
}
