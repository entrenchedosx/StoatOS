//! Turn a layout tree into an ordered display list.

use std::sync::Arc;

use tigerweb_core::{Color, Rect};
use tigerweb_layout::{LayoutId, LayoutKind, LayoutTree};

use crate::display_list::{DisplayCommand, DisplayList};

/// Build a display list with a white canvas.
pub fn build_display_list(tree: &LayoutTree, scroll_y: f32) -> DisplayList {
    build_display_list_with_background(tree, scroll_y, Color::WHITE)
}

/// Build a display list. `scroll_y` is the vertical scroll offset in CSS
/// pixels; painting translates document coordinates into viewport coordinates.
/// The canvas is filled with `background` by the rasteriser.
pub fn build_display_list_with_background(tree: &LayoutTree, scroll_y: f32, background: Color) -> DisplayList {
    let viewport = tree.viewport();
    let mut list = DisplayList::new(background);
    list.push(DisplayCommand::PushClip { rect: Rect::new(0.0, 0.0, viewport.width, viewport.height) });
    if let Some(root) = tree.root() {
        paint_tree(tree, root, scroll_y, &mut list);
    }
    list.push(DisplayCommand::PopClip);
    list
}

/// Paint one layout subtree into `list`.
pub fn paint_tree(tree: &LayoutTree, root: LayoutId, scroll_y: f32, list: &mut DisplayList) {
    let viewport = tree.viewport();
    paint_node(tree, root, scroll_y, viewport.height, list);
}

fn paint_node(tree: &LayoutTree, id: LayoutId, scroll_y: f32, viewport_height: f32, list: &mut DisplayList) {
    let Some(node) = tree.node(id) else {
        return;
    };

    let rect = node.rect.translate(0.0, -scroll_y);
    if node.background.a > 0 && rect.width > 0.0 && rect.height > 0.0 {
        list.push(DisplayCommand::FillRect { rect, color: node.background });
    }

    match &node.kind {
        LayoutKind::Text { lines } => {
            for line in lines {
                let line_rect = line.rect.translate(0.0, -scroll_y);
                if line_rect.bottom() < 0.0 || line_rect.y > viewport_height {
                    continue;
                }
                list.push(DisplayCommand::DrawText {
                    rect: line_rect,
                    text: line.text.clone(),
                    color: node.color,
                    font_size: node.font_size,
                    decoration: node.decoration,
                });
            }
        }
        LayoutKind::Image { image } => {
            let image_rect = node.content.translate(0.0, -scroll_y);
            if image_rect.width > 0.0 && image_rect.height > 0.0 {
                list.push(DisplayCommand::DrawImage { rect: image_rect, image: Arc::clone(image) });
            }
        }
        LayoutKind::Block => {
            for child in &node.children {
                paint_node(tree, *child, scroll_y, viewport_height, list);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::BitmapFont;
    use tigerweb_core::{ResourceLimits, Viewport};
    use tigerweb_css::{parse_stylesheet, resolve_styles};
    use tigerweb_html::parse_html;
    use tigerweb_layout::layout_document;

    fn tree(html: &str, css: &str, width: f32, height: f32) -> LayoutTree {
        let limits = ResourceLimits::default();
        let parsed = parse_html(html, &limits).unwrap();
        let sheet = parse_stylesheet(css, &limits).unwrap();
        let styles = resolve_styles(&parsed.dom, &[&sheet], &limits).unwrap();
        layout_document(&parsed.dom, &styles, Viewport::new(width, height), &BitmapFont, &limits).unwrap()
    }

    #[test]
    fn text_and_background_commands_are_produced() {
        let tree = tree("<body><h1>Title</h1><p style=\"background-color: #ff0000\">Hello page</p></body>", "", 800.0, 600.0);
        let list = build_display_list(&tree, 0.0);
        assert!(list.len() >= 3);
        assert_eq!(list.commands.first(), Some(&DisplayCommand::PushClip { rect: Rect::new(0.0, 0.0, 800.0, 600.0) }));
        assert!(matches!(list.commands.last(), Some(DisplayCommand::PopClip)));
        assert!(list.fill_count() >= 1);
        assert!(list.text_count() >= 2);
    }

    #[test]
    fn scroll_translates_text() {
        let tree = tree("<body><div style=\"height: 100px\"></div><p>Below</p></body>", "", 400.0, 200.0);
        let top = build_display_list(&tree, 0.0);
        let scrolled = build_display_list(&tree, 50.0);
        let y_at = |list: &DisplayList| {
            list.commands.iter().find_map(|command| match command {
                DisplayCommand::DrawText { rect, .. } => Some(rect.y),
                _ => None,
            })
        };
        let unscrolled = y_at(&top).expect("text");
        let shifted = y_at(&scrolled).expect("text");
        assert!((unscrolled - shifted - 50.0).abs() < 0.01);
    }

    #[test]
    fn links_are_painted_with_underlines() {
        let tree = tree("<body><p><a href=\"/x\">link</a></p></body>", "", 400.0, 300.0);
        let list = build_display_list(&tree, 0.0);
        let has_underline = list
            .commands
            .iter()
            .any(|command| matches!(command, DisplayCommand::DrawText { decoration: tigerweb_css::TextDecoration::Underline, .. }));
        assert!(has_underline);
    }
}
