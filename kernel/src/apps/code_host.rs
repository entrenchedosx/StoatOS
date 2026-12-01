//! Compatibility-desktop page for Stoat Code.
//!
//! The real editor is `crates/stoat-client-apps/src/apps/stoat_code.rs`, which
//! runs as a separate Ring 3 ELF (`/bin/stoat-code.elf`). The legacy desktop
//! builds a kernel-hosted application set for tests and the compatibility
//! image; it cannot host that editor, so this page says where the real one
//! lives rather than pretending to be it.

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::ui::theme::Fonts;
use alloc::string::String;
use stoat_gfx::canvas::Canvas;
use stoat_gfx::color::Color;
use stoat_gfx::geom::{Point, Size};

pub struct CodeHost;

impl CodeHost {
    pub fn new() -> Self {
        Self
    }
}

impl App for CodeHost {
    fn kind(&self) -> AppKind {
        AppKind::Code
    }

    fn title(&self) -> String {
        String::from("Code")
    }

    fn on_event(&mut self, _event: &AppEvent, _ctx: &mut AppCtx) {}

    fn paint(&mut self, canvas: &mut Canvas<'_>, _ctx: &PaintCtx) {
        let size: Size = canvas.size();
        canvas.fill_rect(canvas.bounds(), Color::hex(0x14181F));
        canvas.draw_text(&Fonts::HEADING, Point::new(28, 40), "Code", Color::WHITE);
        canvas.draw_text(&Fonts::BODY, Point::new(28, 80), "The editor runs in Ring 3 as /bin/stoat-code.elf.", Color::hex(0xD8DDE6));
        canvas.draw_text(&Fonts::BODY, Point::new(28, 104), "Open Code from the launcher, or type: open code", Color::hex(0xD8DDE6));
        canvas.draw_text(&Fonts::BODY, Point::new(28, 128), "This compatibility window cannot host the real editor.", Color::hex(0x989FAB));
        let _ = size;
    }
}
