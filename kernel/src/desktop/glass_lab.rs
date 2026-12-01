//! The StoatGlass comparison scene: an App-Library-like field painted below
//! the window layer, so every panel here is real compositor glass over real
//! pixels. It is a diagnostic scene, not a second desktop: Ctrl+Alt+G shows
//! it, Ctrl+Alt+L switches its background between dark and light.
//!
//! The scene deliberately contains the reference's shapes: a capsule search
//! surface, two rounded application groups, bright application tiles below the
//! glass and a colourful field that makes refraction and colour bleed visible.
//! Real windows still paint above it, so dragging one across the groups is a
//! live test of the backdrop-sampling contract rather than a static mock-up.

use stoat_gfx::canvas::{Canvas, Paint};
use stoat_gfx::color::Color;
use stoat_gfx::font::Align;
use stoat_gfx::geom::Rect;
use stoat_gfx::liquid::Hotspot;

use crate::ui::glass::{self, Material, Touch};
use crate::ui::icons::{self, AppIcon};
use crate::ui::theme::{Fonts, Theme};

const LEFT_GROUP: [(AppIcon, &str); 6] = [
    (AppIcon::Terminal, "Terminal"),
    (AppIcon::Files, "Files"),
    (AppIcon::Notes, "Notes"),
    (AppIcon::Settings, "Settings"),
    (AppIcon::Calculator, "Calculator"),
    (AppIcon::Help, "Help"),
];
const RIGHT_GROUP: [(AppIcon, &str); 5] = [
    (AppIcon::Browser, "Browser"),
    (AppIcon::About, "About"),
    (AppIcon::Processes, "Processes"),
    (AppIcon::Package, "Apps"),
    (AppIcon::Files, "Recent"),
];
const BACKGROUND_ICONS: [(AppIcon, i32, i32, i32); 9] = [
    (AppIcon::Terminal, 70, 190, 82),
    (AppIcon::Files, 170, 430, 66),
    (AppIcon::Notes, 480, 560, 76),
    (AppIcon::Settings, 390, 205, 58),
    (AppIcon::Browser, 740, 205, 74),
    (AppIcon::About, 1040, 390, 68),
    (AppIcon::Processes, 930, 585, 82),
    (AppIcon::Package, 610, 390, 54),
    (AppIcon::Calculator, 1170, 600, 60),
];

/// State of the comparison scene. It owns no pixels: the desktop's normal
/// glass pipeline paints it on each recomposition.
#[derive(Clone, Copy, Debug, Default)]
pub struct GlassLab {
    visible: bool,
    light: bool,
    /// Animation phase of one background tile. 80 steps at 50 ms per step is a
    /// four-second loop; the tile moves about 36 px horizontally and 20 px
    /// vertically behind the frosted group.
    phase: u8,
}

impl GlassLab {
    pub fn is_visible(self) -> bool {
        self.visible
    }

    pub fn is_light(self) -> bool {
        self.light
    }

    /// Returns the new visibility.
    pub fn toggle(&mut self) -> bool {
        self.visible = !self.visible;
        self.visible
    }

    /// Returns the new appearance.
    pub fn toggle_light(&mut self) -> bool {
        self.light = !self.light;
        self.light
    }

    /// Advances the one animated background tile. Callers damage the returned
    /// region and invalidate window caches that intersect it.
    pub fn advance(&mut self) {
        self.phase = (self.phase + 1) % 80;
    }

    /// The union of the moving tile's old and new positions, plus the glass
    /// reach needed to repaint the frosted group over it exactly.
    pub fn motion_extent(&self, screen: Rect) -> Rect {
        Rect::new(
            screen.x + screen.w * 350 / 1280,
            screen.y + screen.h * 175 / 800,
            screen.w * 128 / 1280,
            screen.h * 118 / 800,
        )
        .outset(36)
    }

    /// A ping-pong offset in [-18, 18] x [-10, 10].
    fn tile_offset(&self) -> (i32, i32) {
        let wave = |phase: i32| {
            let p = phase.rem_euclid(80);
            let p = if p < 40 { p } else { 80 - p };
            p * 2 - 39
        };
        let x = wave(self.phase as i32) * 18 / 39;
        let y = wave(self.phase as i32 + 20) * 10 / 39;
        (x, y)
    }

    pub fn paint(&self, canvas: &mut Canvas, screen: Rect, theme: &Theme) {
        let w = screen.w;
        let h = screen.h;
        let ink = if self.light { Color::hex(0x111827) } else { Color::hex(0xF5F7FB) };
        let dim = if self.light { Color::hex(0x4A5568) } else { Color::hex(0xC1C9D8) };
        let (top, bottom) = if self.light {
            (Color::hex(0xF7F3EC), Color::hex(0xDCE7F2))
        } else {
            (Color::hex(0x070B16), Color::hex(0x10192C))
        };
        canvas.fill_rect_paint(screen, Paint::Vertical(top, bottom));

        // Broad colour wells, deliberately saturated: the body blur turns them
        // into the tinted, colour-bleeding interiors of the glass above.
        let alpha = if self.light { 82 } else { 118 };
        canvas.fill_circle(w * 17 / 100, h * 34 / 100, w / 8, Color::rgba(255, 113, 92, alpha));
        canvas.fill_circle(w * 76 / 100, h * 22 / 100, w / 7, Color::rgba(74, 155, 255, alpha));
        canvas.fill_circle(w * 83 / 100, h * 72 / 100, w / 6, Color::rgba(47, 205, 151, alpha));
        canvas.fill_circle(w * 35 / 100, h * 76 / 100, w / 7, Color::rgba(196, 104, 255, alpha));
        canvas.fill_circle(w * 57 / 100, h * 48 / 100, w / 10, Color::rgba(255, 211, 74, alpha));

        // Bright application tiles *below* the glass. The groups cover most of
        // them, so their colours arrive blurred and displaced through the rim.
        let (tile_dx, tile_dy) = self.tile_offset();
        for (index, (icon, x, y, size)) in BACKGROUND_ICONS.into_iter().enumerate() {
            // One tile drifts behind the frosted group: the scene then proves
            // that a changing lower layer is re-read, not cached as wallpaper.
            let (dx, dy) = if index == 3 && self.visible { (tile_dx, tile_dy) } else { (0, 0) };
            let tile = Rect::new(w * x / 1280 + dx, h * y / 800 + dy, size, size);
            icons::draw_app_icon(canvas, icon, tile, theme);
        }

        canvas.draw_text_in(Fonts::HEADING, Rect::new(0, 42, w, 38), Align::Center, "App Library", ink);
        canvas.draw_text_in(
            Fonts::CAPTION,
            Rect::new(0, 78, w, 22),
            Align::Center,
            "StoatGlass  ·  clear  ·  regular  ·  smoked  ·  frosted",
            dim,
        );

        let search = Rect::new(w / 2 - 330, 112, 660, 58);
        glass::shadow(canvas, search, 29, Material::Smoked, 320);
        glass::frost(canvas, search, 29, Material::Smoked);
        let (mx, my) = (search.x + 34, search.y + 29);
        let search_ink = Color::WHITE.with_alpha(196);
        for (dx, dy) in [(6, 0), (5, 3), (3, 5), (0, 6), (-3, 5), (-5, 3), (-6, 0), (-5, -3), (-3, -5), (0, -6), (3, -5), (5, -3)] {
            canvas.fill_circle(mx + dx, my + dy, 1, search_ink);
        }
        for i in 0..7 {
            canvas.fill_circle(mx + 6 + i, my + 6 + i, 1, search_ink);
        }
        canvas.draw_text_in(Fonts::BODY, Rect::new(search.x + 64, search.y, search.w - 96, search.h), Align::Left, "Search apps, files and actions", Color::WHITE.with_alpha(186));
        glass::light(
            canvas,
            search,
            29,
            Material::Smoked,
            Touch { boost: 20, hot: Some(Hotspot { x: search.x + 96, y: search.y + 2, radius: 90, strength: 120 }), ..Touch::default() },
        );

        let gap = 36;
        let margin = 96;
        let card_w = (w - 2 * margin - gap) / 2;
        let card_h = 350;
        let card_y = 216;
        let left = Rect::new(margin, card_y, card_w, card_h);
        let right = Rect::new(left.right() + gap, card_y, card_w, card_h);
        self.group(canvas, left, "Productivity", "glass.frosted", Material::Frosted, &LEFT_GROUP, theme);
        self.group(canvas, right, "Utilities", "glass.regular", Material::Regular, &RIGHT_GROUP, theme);

        // A restrained footer note makes the scene self-describing without
        // turning it into an application window. It sits on the same type of
        // smoked glass as the search field.
        let note = Rect::new(w / 2 - 220, card_y + card_h + 34, 440, 42);
        glass::shadow(canvas, note, 21, Material::Smoked, 190);
        glass::frost(canvas, note, 21, Material::Smoked);
        canvas.draw_text_in(Fonts::SMALL, note, Align::Center, "Drag a window across the glass to see it refract", Color::WHITE.with_alpha(190));
        glass::light(canvas, note, 21, Material::Smoked, Touch::default());

        // A faint wash keeps the reference's dark field from looking flat while
        // preserving enough contrast for the rim highlights.
        if !self.light {
            canvas.fill_rect(Rect::new(0, screen.y, w, 2), Color::BLACK.with_alpha(80));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn group(
        &self,
        canvas: &mut Canvas,
        rect: Rect,
        title: &str,
        material_name: &str,
        material: Material,
        apps: &[(AppIcon, &str)],
        theme: &Theme,
    ) {
        // Both group materials are dark-tinted, even on the light scene, so
        // their labels stay light. Tie text to the surface, not to the desktop
        // wallpaper: this was visibly unreadable in the first light capture.
        let ink = Color::WHITE.with_alpha(236);
        let dim = Color::WHITE.with_alpha(146);
        glass::shadow(canvas, rect, 30, material, 280);
        glass::frost(canvas, rect, 30, material);
        let header = Rect::new(rect.x + 28, rect.y + 18, rect.w - 56, 36);
        canvas.draw_text_in(Fonts::HEADING, header, Align::Left, title, ink);
        canvas.draw_text_in(
            Fonts::CAPTION,
            Rect::new(header.x + 2, header.y + 28, header.w, 20),
            Align::Left,
            material_name,
            dim,
        );
        let columns = 3;
        let cell_w = (rect.w - 56) / columns;
        let start_y = rect.y + 84;
        for (index, (icon, label)) in apps.iter().enumerate() {
            let row = index as i32 / columns;
            let column = index as i32 % columns;
            let cell = Rect::new(rect.x + 28 + column * cell_w, start_y + row * 118, cell_w, 112);
            let tile = Rect::new(cell.x + (cell.w - 58) / 2, cell.y, 58, 58);
            icons::draw_app_icon(canvas, *icon, tile, theme);
            canvas.draw_text_in(Fonts::CAPTION, Rect::new(cell.x, cell.y + 64, cell.w, 20), Align::Center, label, ink);
        }
        glass::light(canvas, rect, 30, material, Touch::default());
    }
}