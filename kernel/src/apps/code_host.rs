//! Compatibility-desktop page for Stoat Code.
//!
//! The real editor is `crates/stoat-client-apps/src/apps/stoat_code.rs`, which
//! runs as a separate Ring 3 ELF (`/bin/stoat-code.elf`). The legacy desktop
//! builds a kernel-hosted application set for tests and the compatibility
//! image; it cannot host that editor, so this page says where the real one
//! lives rather than pretending to be it.

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::ui::theme::palette;
use crate::ui::widgets;
use alloc::string::String;
use stoat_gfx::canvas::Canvas;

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

    fn paint(&mut self, canvas: &mut Canvas<'_>, ctx: &PaintCtx) {
        canvas.clear(palette::surface());
        widgets::empty_state(
            canvas,
            canvas.bounds(),
            "Code runs in the desktop",
            "Open Code from the launcher or type \"open code\".",
            ctx.theme,
        );
    }
}
