//! Desktop shortcut icons (double-click to launch an application).

use tiger_gfx::canvas::Canvas;
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect};

use crate::apps::AppKind;
use crate::ui::icons;
use crate::ui::theme::{Fonts, Theme};

const CELL_W: i32 = 96;
const CELL_H: i32 = 100;
const ICON: i32 = 52;
const MARGIN: i32 = 18;
/// Two clicks on the same icon within this many milliseconds launch it.
const DOUBLE_CLICK_MS: u64 = 500;

pub struct Shortcuts {
    selected: Option<usize>,
    last_click: Option<(usize, u64)>,
}

impl Shortcuts {
    pub fn new() -> Self {
        Self { selected: None, last_click: None }
    }

    pub fn cell(index: usize) -> Rect {
        Rect::new(MARGIN, MARGIN + index as i32 * (CELL_H + 6), CELL_W, CELL_H)
    }

    /// Area covered by all shortcut cells.
    pub fn extent() -> Rect {
        let last = Self::cell(AppKind::ALL.len() - 1);
        Rect::from_ltrb(MARGIN, MARGIN, last.right(), last.bottom())
    }

    fn at(p: Point) -> Option<usize> {
        (0..AppKind::ALL.len()).find(|&i| Self::cell(i).contains(p))
    }

    /// Handles a primary-button press on the desktop background. Returns the
    /// application to launch on a double click; `damage` receives changed areas.
    pub fn press(&mut self, p: Point, now_ms: u64, damage: &mut impl FnMut(Rect)) -> Option<AppKind> {
        let hit = Self::at(p);
        if hit != self.selected {
            for i in self.selected.into_iter().chain(hit) {
                damage(Self::cell(i));
            }
            self.selected = hit;
        }
        let index = hit?;
        let launch = matches!(self.last_click, Some((last, at)) if last == index && now_ms.saturating_sub(at) <= DOUBLE_CLICK_MS);
        self.last_click = if launch { None } else { Some((index, now_ms)) };
        launch.then_some(AppKind::ALL[index])
    }

    /// Clears the selection (e.g. when a window takes focus).
    pub fn deselect(&mut self, damage: &mut impl FnMut(Rect)) {
        if let Some(i) = self.selected.take() {
            damage(Self::cell(i));
        }
    }

    pub fn paint(&self, canvas: &mut Canvas, clip: Rect, theme: &Theme) {
        if !Self::extent().intersects(&clip) {
            return;
        }
        let mut c = canvas.clipped(clip);
        for (i, kind) in AppKind::ALL.into_iter().enumerate() {
            let cell = Self::cell(i);
            if !cell.intersects(&clip) {
                continue;
            }
            if self.selected == Some(i) {
                c.fill_rounded_rect(cell, 10, Color::WHITE.with_alpha(34));
                c.stroke_rounded_rect(cell, 10, 1, theme.accent.with_alpha(150));
            }
            let icon = Rect::new(cell.x + (cell.w - ICON) / 2, cell.y + 8, ICON, ICON);
            c.fill_rounded_rect(icon.translate(0, 3).outset(1), 14, Color::BLACK.with_alpha(70));
            icons::draw_app_icon(&mut c, kind.icon(), icon, theme);
            let label = Rect::new(cell.x, cell.y + ICON + 14, cell.w, 18);
            // Drop shadow keeps the label readable on any wallpaper.
            c.draw_text_in(Fonts::SMALL, label.translate(1, 1), Align::Center, kind.name(), Color::BLACK.with_alpha(190));
            c.draw_text_in(Fonts::SMALL, label, Align::Center, kind.name(), Color::WHITE.with_alpha(240));
        }
    }
}
