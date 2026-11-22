//! Compatibility-desktop placeholder for Tiger Code.
//!
//! The real editor is `crates/tiger-client-apps/src/apps/tiger_code.rs`, which
//! runs as a separate Ring 3 ELF (`/bin/tiger-code.elf`). The legacy desktop
//! builds a kernel-hosted application set for tests and the compatibility
//! image; it cannot host that editor, so this page says where the real one
//! lives rather than pretending to be it.

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::ui::theme::Fonts;
use alloc::string::String;
use tiger_gfx::canvas::Canvas;
use tiger_gfx::color::Color;
use tiger_gfx::geom::{Point, Size};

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
        String::from("Tiger Code")
    }

    fn on_event(&mut self, _event: &AppEvent, _ctx: &mut AppCtx) {}

    fn paint(&mut self, canvas: &mut Canvas<'_>, _ctx: &PaintCtx) {
        let size: Size = canvas.size();
        canvas.fill_rect(canvas.bounds(), Color::hex(0x14181F));
        canvas.draw_text(&Fonts::HEADING, Point::new(28, 40), "Tiger Code", Color::WHITE);
        canvas.draw_text(&Fonts::BODY, Point::new(28, 80), "The editor runs in Ring 3 as /bin/tiger-code.elf.", Color::hex(0xD8DDE6));
        canvas.draw_text(&Fonts::BODY, Point::new(28, 104), "Use the Tiger Desktop launcher, or type: open code", Color::hex(0xD8DDE6));
        canvas.draw_text(&Fonts::BODY, Point::new(28, 128), "This compatibility window cannot host the real editor.", Color::hex(0x989FAB));
        let _ = size;
    }
}
