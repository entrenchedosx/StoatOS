//! Placeholder for the `External` window identity.
//!
//! Ordinary graphical C programs create their own window through the GUI
//! protocol with kind 11 and a title of their choosing. This app is never
//! listed in `AppKind::ALL` and is not launchable; it exists only so the enum's
//! exhaustive application methods remain total. If a future code path did
//! construct it, it says plainly that the owning Ring 3 process draws the
//! window rather than pretending to be an editor or an About page.

use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::ui::theme::Fonts;
use alloc::string::String;
use stoat_gfx::canvas::Canvas;
use stoat_gfx::color::Color;
use stoat_gfx::geom::Point;

pub struct ExternalHost;

impl ExternalHost {
    pub fn new() -> Self {
        Self
    }
}

impl App for ExternalHost {
    fn kind(&self) -> AppKind {
        AppKind::External
    }

    fn title(&self) -> String {
        String::from("External application")
    }

    fn on_event(&mut self, _event: &AppEvent, _ctx: &mut AppCtx) {}

    fn paint(&mut self, canvas: &mut Canvas<'_>, _ctx: &PaintCtx) {
        canvas.fill_rect(canvas.bounds(), Color::hex(0x14181F));
        canvas.draw_text(&Fonts::HEADING, Point::new(28, 40), "External application", Color::WHITE);
        canvas.draw_text(&Fonts::BODY, Point::new(28, 80), "This window is owned by a Ring 3 process.", Color::hex(0xD8DDE6));
    }
}
