//! Layout: turns a styled document into a flat display list. Block flow with
//! margin collapsing between siblings, inline formatting with line breaking,
//! shrink-to-fit inline blocks, flexbox rows and columns, simple grids and
//! tables.

use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::color::Color;
use stoat_gfx::font::FontFace;
use stoat_gfx::fonts::{
    INTER_REGULAR_11, INTER_REGULAR_12, INTER_REGULAR_13, INTER_REGULAR_14, INTER_REGULAR_16, INTER_REGULAR_20, INTER_REGULAR_28,
    INTER_SEMIBOLD_12, INTER_SEMIBOLD_13, INTER_SEMIBOLD_14, INTER_SEMIBOLD_16, INTER_SEMIBOLD_20, INTER_SEMIBOLD_28, INTER_SEMIBOLD_40,
    INTER_SEMIBOLD_56, MONO_BOLD_13, MONO_REGULAR_12, MONO_REGULAR_13, MONO_REGULAR_14, MONO_REGULAR_16,
};
use stoat_gfx::geom::Rect;

use super::css::{
    Affine, AlignContent, BackgroundClip, BackgroundRepeat, BackgroundSize, Cross, Display, Gradient, Justify, Len, MAX_BACKGROUND_LAYERS,
    Position, Style, TextAlign, Track, Wrap,
};
use super::html::{Document, NodeKind};
use super::url::Url;

const MAX_ITEMS: usize = 150_000;
const MAX_DEPTH: usize = 60;

#[derive(Clone, Debug)]
pub enum Item {
    Rect {
        rect: Rect,
        fill: Fill,
        /// Per-corner radius: top-left, top-right, bottom-right, bottom-left.
        radius: [i32; 4],
    },
    /// A soft shadow painted behind its element.
    Shadow {
        rect: Rect,
        radius: [i32; 4],
        dx: i32,
        dy: i32,
        blur: i32,
        spread: i32,
        color: Color,
    },
    /// Four borders around `rect`: top, right, bottom, left widths.
    Frame {
        rect: Rect,
        widths: [i32; 4],
        color: Color,
        radius: [i32; 4],
    },
    Text {
        x: i32,
        y: i32,
        text: String,
        face: &'static FontFace,
        color: Color,
        /// Present when `background-clip:text` and a transparent text fill make
        /// the element's background gradient the glyph fill.
        gradient: Option<Gradient>,
        underline: bool,
    },
    /// A replaced image: its box, resolved source URL and alternative text.
    Image {
        rect: Rect,
        src: String,
        alt: String,
    },
    /// An `<audio>` or `<video>` element. The painter reads its live playback
    /// state from the tab; the display list only carries the box and node.
    Media {
        rect: Rect,
        node: usize,
        video: bool,
    },
    /// A `background-image: url(...)` bitmap painted behind the element's
    /// content. `position` is the horizontal/vertical background-position in
    /// percent of the leftover space and `repeat` tiles it across the box.
    BackgroundImage {
        rect: Rect,
        src: String,
        size: BackgroundSize,
        position: [f32; 2],
        repeat: BackgroundRepeat,
    },
    /// A `<canvas>` backing store owned by the tab; the painter scales it into
    /// the element's layout box like a replaced image.
    Canvas {
        rect: Rect,
        node: usize,
    },
    /// A form control; the painter draws it from the node and its state.
    Field {
        rect: Rect,
        node: usize,
    },
    /// An inline SVG icon, flattened at layout time.
    Svg {
        rect: Rect,
        drawing: super::svg::Drawing,
    },
    /// Starts a rectangular clip (document coordinates) for every following
    /// item until the matching `ClipEnd`. Clips nest by intersection.
    ClipStart {
        rect: Rect,
    },
    ClipEnd,
    /// An isolated stacking layer. Opacity applies to the composited layer,
    /// not to each child separately, and `transform` moves every painted pixel.
    Group {
        /// Untransformed content bounds in document coordinates.
        bounds: Rect,
        /// Transformed axis-aligned bounds, used for culling and hit geometry.
        visual: Rect,
        transform: Affine,
        /// Transform origin in document coordinates.
        origin: (f32, f32),
        opacity: f32,
        fixed: bool,
        /// Element that owns this layer, used to resample an animation without
        /// rebuilding the whole document layout.
        node: usize,
        /// The element declares a CSS animation, so a compositor-only frame can
        /// update this layer while the cached static page stays untouched.
        animated: bool,
        /// This layer or any descendant is animated. Computed once per layout so
        /// an animation frame can skip a whole subtree in O(1).
        has_animated: bool,
        /// Untransformed border box, for re-resolving the transform.
        border_box: Rect,
        children: Vec<Item>,
    },
}

pub fn item_has_animated(item: &Item) -> bool {
    matches!(item, Item::Group { has_animated: true, .. })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fill {
    Solid(Color),
    Gradient(Gradient),
}

#[derive(Clone, Debug)]
pub struct Link {
    pub rect: Rect,
    pub href: String,
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub items: Vec<Item>,
    pub links: Vec<Link>,
    pub anchors: Vec<(String, i32)>,
    pub height: i32,
    pub canvas_background: Option<Color>,
    /// Elements carrying `data-probe`: their border box, for machine checks.
    pub probes: Vec<(String, Rect)>,
    /// Rendered element boxes and inline runs in document order, for pointer
    /// hit testing. Deeper boxes are later, so a reversed search finds the most
    /// specific element under the pointer.
    pub hits: Vec<(Rect, usize)>,
    /// Top-level heading border boxes, logged as `headingN` probes so the
    /// harness can assert glyph pixels inside the actual H1 rather than guessing
    /// a screen region.
    pub headings: Vec<Rect>,
    /// Computed font size for each entry in `headings`, so a harness can see
    /// what a length expression such as `clamp()` actually resolved to.
    pub heading_fonts: Vec<f32>,
    /// Top-level items that contain an animated layer. An animation frame
    /// paints only these roots instead of walking every static item in the
    /// document, which is the difference between a bounded frame and a frame
    /// proportional to a 10,000-item page.
    pub animated_roots: Vec<usize>,
}

impl Layout {
    /// Leaf display items, excluding the grouping nodes themselves. This is the
    /// count comparable with the flat display lists recorded before layers.
    pub fn painted_items(&self) -> usize {
        fn count(items: &[Item]) -> usize {
            items
                .iter()
                .map(|item| match item {
                    Item::Group { children, .. } => count(children),
                    Item::ClipStart { .. } | Item::ClipEnd => 0,
                    _ => 1,
                })
                .sum()
        }
        count(&self.items)
    }

    pub fn groups(&self) -> usize {
        fn count(items: &[Item]) -> usize {
            items
                .iter()
                .map(|item| match item {
                    Item::Group { children, .. } => 1 + count(children),
                    _ => 0,
                })
                .sum()
        }
        count(&self.items)
    }
}

#[derive(Clone, Debug)]
struct GroupRec {
    start: usize,
    end: usize,
    node: usize,
    animated: bool,
    border_box: Rect,
    opacity: f32,
    transform: Affine,
    origin: (f32, f32),
    fixed: bool,
    z: i32,
}

/// The font a style draws with: the nearest bundled size.
pub fn face_for(style: &Style) -> &'static FontFace {
    let px = style.font_px;
    if style.mono {
        if style.bold && px < 15.0 {
            return &MONO_BOLD_13;
        }
        return if px < 12.5 {
            &MONO_REGULAR_12
        } else if px < 13.5 {
            &MONO_REGULAR_13
        } else if px < 15.0 {
            &MONO_REGULAR_14
        } else {
            &MONO_REGULAR_16
        };
    }
    if style.bold {
        if px < 12.5 {
            &INTER_SEMIBOLD_12
        } else if px < 13.5 {
            &INTER_SEMIBOLD_13
        } else if px < 15.0 {
            &INTER_SEMIBOLD_14
        } else if px < 18.0 {
            &INTER_SEMIBOLD_16
        } else if px < 24.0 {
            &INTER_SEMIBOLD_20
        } else if px < 34.0 {
            &INTER_SEMIBOLD_28
        } else if px < 48.0 {
            &INTER_SEMIBOLD_40
        } else {
            &INTER_SEMIBOLD_56
        }
    } else if px < 11.5 {
        &INTER_REGULAR_11
    } else if px < 12.5 {
        &INTER_REGULAR_12
    } else if px < 13.5 {
        &INTER_REGULAR_13
    } else if px < 15.0 {
        &INTER_REGULAR_14
    } else if px < 18.0 {
        &INTER_REGULAR_16
    } else if px < 24.0 {
        &INTER_REGULAR_20
    } else {
        &INTER_REGULAR_28
    }
}

/// A length that does not need a containing block to resolve.
fn fixed_len(len: Len) -> Option<i32> {
    match len {
        Len::Px(p) => Some(round(p)),
        Len::Calc(px, pct) if pct == 0.0 => Some(round(px)),
        _ => None,
    }
}

fn round(v: f32) -> i32 {
    // CSS is attacker-controlled. A huge or non-finite length must not reach
    // layout as i32::MAX and overflow a later addition or multiplication.
    const MAX_PX: f32 = 10_000.0;
    if v.is_nan() {
        return 0;
    }
    let v = v.clamp(-MAX_PX, MAX_PX);
    if v >= 0.0 { (v + 0.5) as i32 } else { -((-v + 0.5) as i32) }
}

fn floor_i32(value: f32) -> i32 {
    let truncated = value as i32;
    if truncated as f32 > value { truncated - 1 } else { truncated }
}

fn ceil_i32(value: f32) -> i32 {
    let truncated = value as i32;
    if (truncated as f32) < value { truncated + 1 } else { truncated }
}

#[derive(Clone, Copy)]
struct Mark {
    items: usize,
    links: usize,
    probes: usize,
}

struct BoxInfo {
    height: i32,
    background: Option<usize>,
    /// Every bitmap background layer, bottom-most first.
    background_images: Vec<usize>,
    frame: Option<usize>,
    shadow: Option<usize>,
    /// The `ClipStart` this box opened, if `overflow` clips.
    clip: Option<usize>,
    /// This box's own `data-probe` entry, if it has one.
    probe: Option<usize>,
    /// End of this box's `data-probe` range in `Layout::probes`.
    probes_end: usize,
    /// Border box to padding box insets: top, right, bottom, left.
    clip_insets: [i32; 4],
    mark: Mark,
    end: usize,
    link_end: usize,
}

#[derive(Clone, Copy, Default)]
struct BoxOpts {
    /// Use exactly this border-box width instead of resolving `width`.
    border_width: Option<i32>,
}

enum Tok {
    Word { text: String, style: usize, link: Option<usize>, width: i32 },
    Space { style: usize, link: Option<usize>, width: i32 },
    Break,
    Atom { node: usize, style: usize, link: Option<usize>, w: i32, h: i32, content: Option<(Vec<Item>, Vec<Link>)> },
}

struct Ctx<'a> {
    doc: &'a Document,
    styles: &'a [Style],
    out: Layout,
    hrefs: Vec<String>,
    depth: usize,
    viewport: Rect,
    /// Nearest positioned ancestor's padding box, for absolute descendants.
    containing: Rect,
    groups: Vec<GroupRec>,
    /// The document URL, used to make every image source absolute while the
    /// display list is built. The painter then looks bitmaps up directly and
    /// never parses a URL per frame.
    base: Option<&'a Url>,
}

/// Resolves an image source against the document so the display list and the
/// image cache share one key.
fn source_url(base: Option<&Url>, raw: &str) -> String {
    // An installed image already carries its absolute key. Returning it
    // directly keeps animation frames from parsing every image URL again.
    if !raw.contains('#') && (raw.starts_with("http://") || raw.starts_with("https://") || raw.starts_with("file://")) {
        return String::from(raw);
    }
    match base.and_then(|base| base.join(raw)) {
        Some(url) => url.without_fragment(),
        None => String::from(raw),
    }
}

/// Lays out `doc` for a viewport of `width` pixels.
#[cfg(test)]
pub fn layout(doc: &Document, styles: &[Style], width: i32, height: i32) -> Layout {
    layout_with_base(doc, styles, width, height, None)
}

/// Lays out `doc` with a base URL so image sources become absolute keys.
pub fn layout_with_base(doc: &Document, styles: &[Style], width: i32, height: i32, base: Option<&Url>) -> Layout {
    let viewport = Rect::new(0, 0, width.max(50), height.max(50));
    let mut cx =
        Ctx { doc, styles, out: Layout::default(), hrefs: Vec::new(), depth: 0, viewport, containing: viewport, groups: Vec::new(), base };
    let info = cx.layout_box(0, 0, 0, width.max(50), BoxOpts::default());
    cx.out.height = info.height;
    // The canvas takes the root element's background, else the body's.
    for tag in ["html", "body"] {
        if let Some(i) = doc.find_tag(tag) {
            if let Some(color) = styles[i].background {
                cx.out.canvas_background = Some(color);
                break;
            }
        }
    }
    let flat = core::mem::take(&mut cx.out.items);
    let groups = core::mem::take(&mut cx.groups);
    cx.out.items = build_tree(flat, &groups);
    cx.out.animated_roots = cx.out.items.iter().enumerate().filter(|(_, item)| item_has_animated(item)).map(|(index, _)| index).collect();
    cx.out
}

impl<'a> Ctx<'a> {
    fn mark(&self) -> Mark {
        Mark { items: self.out.items.len(), links: self.out.links.len(), probes: self.out.probes.len() }
    }

    fn full(&self) -> bool {
        self.out.items.len() >= MAX_ITEMS
    }

    fn push(&mut self, item: Item) -> usize {
        self.out.items.push(item);
        self.out.items.len() - 1
    }

    fn shift_since(&mut self, mark: Mark, dx: i32, dy: i32) {
        if dx == 0 && dy == 0 {
            return;
        }
        for item in &mut self.out.items[mark.items..] {
            shift_item(item, dx, dy);
        }
        for link in &mut self.out.links[mark.links..] {
            link.rect = link.rect.translate(dx, dy);
        }
        for (_, rect) in &mut self.out.probes[mark.probes..] {
            *rect = rect.translate(dx, dy);
        }
    }

    /// Shifts exactly one box's own items and links, not later siblings.
    fn shift_box(&mut self, info: &BoxInfo, dx: i32, dy: i32) {
        if dx == 0 && dy == 0 {
            return;
        }
        for item in &mut self.out.items[info.mark.items..info.end] {
            shift_item(item, dx, dy);
        }
        for link in &mut self.out.links[info.mark.links..info.link_end] {
            link.rect = link.rect.translate(dx, dy);
        }
        for (_, rect) in &mut self.out.probes[info.mark.probes..info.probes_end] {
            *rect = rect.translate(dx, dy);
        }
    }

    fn is_inline_level(&self, node: usize) -> bool {
        match &self.doc.nodes[node].kind {
            NodeKind::Text(_) => true,
            NodeKind::Element { .. } => {
                let style = &self.styles[node];
                match style.display {
                    Display::None => true, // skipped later; never starts a block
                    Display::Inline | Display::InlineBlock => true,
                    _ => false,
                }
            }
        }
    }

    fn is_replaced(&self, node: usize) -> bool {
        matches!(self.doc.tag(node), Some("img" | "input" | "button" | "select" | "textarea" | "svg" | "canvas" | "audio" | "video"))
    }

    // ------------------------------------------------------------ box model

    /// Lays out `node` as a block-level box whose margin box starts at `(x, y)` and
    /// is at most `avail` wide. The caller handles vertical margins.
    fn layout_box(&mut self, node: usize, x: i32, y: i32, avail: i32, opts: BoxOpts) -> BoxInfo {
        let styles = self.styles;
        let style = &styles[node];
        let mark = self.mark();
        let parent_containing = self.containing;
        let (ml, mr) = (round(style.margin[3]), round(style.margin[1]));
        let (pt, pr, pb, pl) = (round(style.padding[0]), round(style.padding[1]), round(style.padding[2]), round(style.padding[3]));
        let (bt, br, bb, bl) = (round(style.border_w[0]), round(style.border_w[1]), round(style.border_w[2]), round(style.border_w[3]));
        let extras = pl + pr + bl + br;
        let resolve = |len: Len| -> Option<i32> {
            match len {
                Len::Px(p) => Some(round(p)),
                Len::Percent(p) => Some(round(avail as f32 * p / 100.0)),
                Len::Calc(px, pct) => Some(round(px + avail as f32 * pct / 100.0)),
                Len::Auto => None,
            }
        };
        let mut border_w = match opts.border_width {
            Some(w) => w,
            None => match resolve(style.width) {
                Some(content) => content + extras,
                None => avail - ml - mr,
            },
        };
        if opts.border_width.is_none() {
            if let Some(max) = resolve(style.max_width) {
                border_w = border_w.min(max + extras);
            }
            if let Some(min) = resolve(style.min_width) {
                border_w = border_w.max(min + extras);
            }
        }
        border_w = border_w.max(extras).max(0);
        let mut bx = x + ml;
        if style.margin_auto && opts.border_width.is_none() && avail - ml - mr > border_w {
            bx = x + (avail - border_w) / 2;
        }
        let content_x = bx + bl + pl;
        let content_w = (border_w - extras).max(0);
        let radius = style.radius.map(|value| round(value).max(0));
        let radius = [radius[0], radius[1], radius[2], radius[3]];
        let shadow = style.shadow.map(|shadow| {
            self.push(Item::Shadow {
                rect: Rect::new(bx, y, border_w, 0),
                radius,
                dx: round(shadow.dx),
                dy: round(shadow.dy),
                blur: round(shadow.blur),
                spread: round(shadow.spread),
                color: shadow.color,
            })
        });
        let fill = match &style.gradient {
            Some(gradient) => Some(Fill::Gradient(gradient.clone())),
            None => style.background.map(Fill::Solid),
        };
        let box_rect = Rect::new(bx, y, border_w, 0);
        let paints_boxes = style.background_clip != BackgroundClip::Text;
        // A gradient declared before the first bitmap is an overlay, so it is
        // painted after the images instead of behind them.
        let gradient_on_top = paints_boxes && style.gradient.is_some() && style.gradient_above_images;
        let mut background = None;
        if paints_boxes && !gradient_on_top {
            background = fill.clone().map(|fill| self.push(Item::Rect { rect: box_rect, fill, radius }));
        }
        let mut background_images = Vec::new();
        if paints_boxes {
            // CSS paints the last layer at the bottom: extras in reverse, then
            // the first (top-most) bitmap.
            let mut layers: Vec<(String, BackgroundSize, [f32; 2], BackgroundRepeat)> = Vec::new();
            for layer in style.background_extra.iter().rev() {
                layers.push((layer.src.clone(), layer.size, layer.position, layer.repeat));
            }
            if let Some(src) = style.background_image.as_deref().filter(|src| !src.is_empty()) {
                layers.push((String::from(src), style.background_size, style.background_position, style.background_repeat));
            }
            for (src, size, position, repeat) in layers.iter().take(MAX_BACKGROUND_LAYERS) {
                let src = source_url(self.base, src);
                background_images.push(self.push(Item::BackgroundImage {
                    rect: box_rect,
                    src,
                    size: *size,
                    position: *position,
                    repeat: *repeat,
                }));
            }
        }
        if gradient_on_top {
            background = fill.map(|fill| self.push(Item::Rect { rect: box_rect, fill, radius }));
        }
        let has_frame = bt + br + bb + bl > 0;
        let frame = has_frame.then(|| {
            self.push(Item::Frame { rect: Rect::new(bx, y, border_w, 0), widths: [bt, br, bb, bl], color: style.border_color, radius })
        });
        // `overflow: hidden`/`clip` (and auto/scroll, which have no scrolling
        // container yet) clip every descendant to the padding box. The rect's
        // height is filled in by `restretch` once the content height is known.
        let clip_insets = [bt, br, bb, bl];
        let clip = (style.overflow_x.clips() || style.overflow_y.clips())
            .then(|| self.push(Item::ClipStart { rect: Rect::new(bx + bl, y + bt, (border_w - bl - br).max(0), 0) }));
        if let Some(id) = self.doc.attr(node, "id") {
            self.out.anchors.push((String::from(id), y));
        }
        let content_y = y + bt + pt;
        // Absolute descendants resolve against this box's padding box. Its
        // height is not final yet when those descendants are laid out, so a
        // declared height wins and an auto height falls back to the viewport.
        let containing_height = resolve_height(style.height).map(|h| h + bt + bb).unwrap_or(self.viewport.h).max(1);
        self.containing = if style.position != Position::Static {
            Rect::new(bx + bl, y + bt, (border_w - bl - br).max(1), containing_height)
        } else {
            parent_containing
        };
        let generated = self.doc.attr(node, "data-stoat-pseudo").is_some();
        let content_h = if self.depth >= MAX_DEPTH || self.full() {
            0
        } else {
            self.depth += 1;
            let h = if generated {
                // A `::before`/`::after` box owns its `content` text directly;
                // it has no DOM children to flow.
                self.layout_generated_text(style, content_x, content_y, content_w)
            } else {
                match style.display {
                    Display::Flex => self.layout_flex(
                        node,
                        content_x,
                        content_y,
                        content_w,
                        resolve_height(style.height).or_else(|| resolve_height(style.min_height)),
                    ),
                    Display::Grid => self.layout_grid(
                        node,
                        content_x,
                        content_y,
                        content_w,
                        resolve_height(style.height).or_else(|| resolve_height(style.min_height)),
                    ),
                    Display::Table => self.layout_table(node, content_x, content_y, content_w),
                    Display::ListItem => self.layout_list_item(node, content_x, content_y, content_w),
                    _ => self.flow_children(node, content_x, content_y, content_w),
                }
            };
            self.depth -= 1;
            h
        };
        self.containing = parent_containing;
        let mut content_h = match resolve_height(style.height) {
            Some(h) => h,
            None => content_h,
        };
        // `min-height` wins over `max-height` when they conflict, matching CSS.
        if let Some(max) = resolve_height(style.max_height) {
            content_h = content_h.min(max.max(0));
        }
        if let Some(min) = resolve_height(style.min_height) {
            content_h = content_h.max(min.max(0));
        }
        let height = content_h + pt + pb + bt + bb;
        if clip.is_some() {
            // Close the clip after the content and any positioned descendants.
            self.push(Item::ClipEnd);
        }
        if border_w > 0 && height > 0 && self.out.hits.len() < MAX_ITEMS && self.doc.attr(node, "data-stoat-pseudo").is_none() {
            self.out.hits.push((Rect::new(bx, y, border_w, height), node));
        }
        if matches!(self.doc.tag(node), Some("h1" | "h2")) {
            self.out.headings.push(Rect::new(bx, y, border_w, height));
            self.out.heading_fonts.push(style.font_px);
        }
        let mut info = BoxInfo {
            height,
            background,
            background_images,
            frame,
            shadow,
            clip,
            probe: None,
            probes_end: 0,
            clip_insets,
            mark,
            end: self.out.items.len(),
            link_end: self.out.links.len(),
        };
        self.restretch(&info, bx, border_w, height);
        let mut offset = (0, 0);
        if style.position == Position::Relative {
            let parent_w = parent_containing.w as f32;
            let parent_h = parent_containing.h as f32;
            let resolve_inset = |len: Len, extent: f32| -> Option<i32> {
                match len {
                    Len::Px(p) => Some(round(p)),
                    Len::Percent(p) => Some(round(extent * p / 100.0)),
                    Len::Calc(px, pct) => Some(round(px + extent * pct / 100.0)),
                    Len::Auto => None,
                }
            };
            let dx = resolve_inset(style.inset[3], parent_w).or_else(|| resolve_inset(style.inset[1], parent_w).map(|v| -v)).unwrap_or(0);
            let dy = resolve_inset(style.inset[0], parent_h).or_else(|| resolve_inset(style.inset[2], parent_h).map(|v| -v)).unwrap_or(0);
            offset = (dx, dy);
            self.shift_since(mark, dx, dy);
        }
        let (bx, y) = (bx + offset.0, y + offset.1);
        info.probe = self.doc.attr(node, "data-probe").map(|name| {
            self.out.probes.push((String::from(name), Rect::new(bx, y, border_w, height)));
            self.out.probes.len() - 1
        });
        info.probes_end = self.out.probes.len();
        self.make_group(node, mark, bx, y, border_w, height);
        info
    }

    /// Records a stacking layer for a transformed, transparent or positioned
    /// element. The flat items stay in place until the whole layout is complete,
    /// so flex alignment can still adjust their geometry by index.
    fn make_group(&mut self, node: usize, mark: Mark, bx: i32, y: i32, border_w: i32, height: i32) {
        let style = &self.styles[node];
        let matrix = style.transform_affine(border_w as f32, height as f32);
        let positioned = style.position != Position::Static;
        let animated = !style.animations.is_empty();
        // An animated element needs a layer even at its neutral keyframe, so
        // later transform/opacity samples have something to composite.
        if !positioned && matrix.is_identity() && style.opacity >= 0.999 && !animated {
            return;
        }
        let (ox, oy) = style.transform_origin_point(border_w as f32, height as f32);
        let origin = (bx as f32 + ox, y as f32 + oy);
        if !matrix.is_identity() {
            for link in &mut self.out.links[mark.links..] {
                let (x0, y0) = matrix.apply(link.rect.x as f32 - origin.0, link.rect.y as f32 - origin.1);
                let (x1, y1) = matrix.apply(link.rect.right() as f32 - origin.0, link.rect.bottom() as f32 - origin.1);
                let (x2, y2) = matrix.apply(link.rect.x as f32 - origin.0, link.rect.bottom() as f32 - origin.1);
                let (x3, y3) = matrix.apply(link.rect.right() as f32 - origin.0, link.rect.y as f32 - origin.1);
                let min_x = x0.min(x1).min(x2).min(x3) + origin.0;
                let min_y = y0.min(y1).min(y2).min(y3) + origin.1;
                let max_x = x0.max(x1).max(x2).max(x3) + origin.0;
                let max_y = y0.max(y1).max(y2).max(y3) + origin.1;
                link.rect = Rect::from_ltrb(floor_i32(min_x), floor_i32(min_y), ceil_i32(max_x), ceil_i32(max_y));
            }
        }
        self.groups.push(GroupRec {
            start: mark.items,
            end: self.out.items.len(),
            node,
            animated,
            border_box: Rect::new(bx, y, border_w, height),
            opacity: style.opacity.clamp(0.0, 1.0),
            transform: matrix,
            origin,
            fixed: style.position == Position::Fixed,
            z: if positioned { style.z_index } else { 0 },
        });
    }

    fn restretch(&mut self, info: &BoxInfo, bx: i32, width: i32, height: i32) {
        if let Some(i) = info.background {
            if let Item::Rect { rect, .. } = &mut self.out.items[i] {
                rect.x = bx;
                rect.w = width;
                rect.h = height;
            }
        }
        for &i in &info.background_images {
            if let Item::BackgroundImage { rect, .. } = &mut self.out.items[i] {
                rect.x = bx;
                rect.w = width;
                rect.h = height;
            }
        }
        if let Some(i) = info.clip {
            if let Item::ClipStart { rect } = &mut self.out.items[i] {
                rect.x = bx + info.clip_insets[3];
                rect.w = (width - info.clip_insets[3] - info.clip_insets[1]).max(0);
                rect.h = (height - info.clip_insets[0] - info.clip_insets[2]).max(0);
            }
        }
        if let Some(i) = info.frame {
            if let Item::Frame { rect, .. } = &mut self.out.items[i] {
                rect.x = bx;
                rect.w = width;
                rect.h = height;
            }
        }
        if let Some(i) = info.shadow {
            if let Item::Shadow { rect, .. } = &mut self.out.items[i] {
                rect.x = bx;
                rect.w = width;
                rect.h = height;
            }
        }
    }

    fn stretch(&mut self, info: &BoxInfo, height: i32) {
        if height <= info.height {
            return;
        }
        if let Some(probe) = info.probe {
            if let Some((_, rect)) = self.out.probes.get_mut(probe) {
                rect.h = height;
            }
        }
        for index in
            info.background_images.iter().copied().chain([info.background, info.frame, info.shadow, info.clip].into_iter().flatten())
        {
            match &mut self.out.items[index] {
                Item::Rect { rect, .. } | Item::BackgroundImage { rect, .. } | Item::Frame { rect, .. } | Item::Shadow { rect, .. } => {
                    rect.h = height
                }
                Item::ClipStart { rect } => rect.h = (height - info.clip_insets[0] - info.clip_insets[2]).max(0),
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------- block flow

    /// Lays out an absolutely positioned child against its nearest positioned
    /// ancestor (or the viewport for `fixed`). It contributes no flow height.
    fn layout_absolute(&mut self, node: usize, fixed: bool) {
        let style = &self.styles[node];
        let cb = if fixed { self.viewport } else { self.containing };
        let resolve = |len: Len, extent: i32| -> Option<i32> {
            match len {
                Len::Px(p) => Some(round(p)),
                Len::Percent(p) => Some(round(extent as f32 * p / 100.0)),
                Len::Calc(px, pct) => Some(round(px + extent as f32 * pct / 100.0)),
                Len::Auto => None,
            }
        };
        let (ml, mr) = (round(style.margin[3]), round(style.margin[1]));
        let extras = round(style.padding[1] + style.padding[3] + style.border_w[1] + style.border_w[3]);
        let left = resolve(style.inset[3], cb.w);
        let right = resolve(style.inset[1], cb.w);
        let top = resolve(style.inset[0], cb.h);
        let bottom = resolve(style.inset[2], cb.h);
        let border_w = match style.width {
            Len::Px(p) => round(p) + extras,
            Len::Percent(p) => round(cb.w as f32 * p / 100.0) + extras,
            Len::Calc(px, pct) => round(px + cb.w as f32 * pct / 100.0) + extras,
            Len::Auto => match (left, right) {
                (Some(l), Some(r)) => (cb.w - l - r - ml - mr).max(1),
                _ => self.max_content(node).min(cb.w).max(1),
            },
        };
        let x = match (left, right) {
            (Some(l), _) => cb.x + l,
            (None, Some(r)) => cb.right() - r - border_w,
            _ => cb.x + ml,
        };
        let y = top.map_or(0, |t| cb.y + t);
        let info = self.layout_box(node, x, y, cb.w, BoxOpts { border_width: Some(border_w) });
        let dx = if left.is_none() { right.map_or(0, |r| cb.right() - r - border_w - x - ml) } else { 0 };
        let dy = if top.is_none() { bottom.map_or(0, |b| cb.bottom() - b - info.height - y) } else { 0 };
        if dx != 0 || dy != 0 {
            self.shift_box(&info, dx, dy);
            if let Some(name) = self.doc.attr(node, "data-probe") {
                if let Some((_, rect)) = self.out.probes.iter_mut().rev().find(|(probe, _)| probe == name) {
                    if let Some(r) = right {
                        if left.is_none() {
                            rect.x = cb.right() - r - border_w;
                        }
                    }
                    if let Some(b) = bottom {
                        if top.is_none() {
                            rect.y = cb.bottom() - b - info.height;
                        }
                    }
                }
            }
        }
    }

    /// Emits a generated `::before`/`::after` box's `content` and returns the
    /// height it occupies. `content: ""` creates the box but adds no line,
    /// which is what the clearfix and icon patterns rely on. A generated string
    /// is drawn as one or more explicit lines (split on `\n`, which is how
    /// `content: "a\Ab"` is written); it does not wrap.
    fn layout_generated_text(&mut self, style: &Style, x: i32, y: i32, w: i32) -> i32 {
        let Some(text) = style.content.as_deref() else { return 0 };
        if text.is_empty() || style.hidden {
            return 0;
        }
        let face = face_for(style);
        let line_h = style.line_height.map_or_else(|| round(face.line_height as f32 * 1.1), round);
        let mut cy = y;
        for line in text.split('\n') {
            if line.is_empty() {
                cy += line_h;
                continue;
            }
            let width = face.text_width(line);
            let line_x = match style.align {
                TextAlign::Center => x + ((w - width) / 2).max(0),
                TextAlign::Right => x + (w - width).max(0),
                TextAlign::Left => x,
            };
            let top = cy + ((line_h - face.line_height) / 2).max(0);
            self.push(Item::Text {
                x: line_x,
                y: top,
                text: String::from(line),
                face,
                color: style.text_fill.unwrap_or(style.color),
                gradient: None,
                underline: style.underline,
            });
            cy += line_h;
        }
        cy - y
    }

    fn layout_positioned_children(&mut self, node: usize) {
        let children = self.doc.nodes[node].children.clone();
        for child in children {
            if matches!(self.styles[child].position, Position::Absolute | Position::Fixed) {
                self.layout_absolute(child, self.styles[child].position == Position::Fixed);
            }
        }
    }

    /// Lays out the children of `parent`. Returns the content height.
    fn flow_children(&mut self, parent: usize, x: i32, y: i32, w: i32) -> i32 {
        let doc = self.doc;
        let styles = self.styles;
        let align = styles[parent].align;
        let mut cy = y;
        let mut pending = 0;
        let mut run: Vec<usize> = Vec::new();
        let children = doc.nodes[parent].children.clone();
        for child in children {
            if self.full() {
                break;
            }
            if matches!(styles[child].display, Display::None) {
                continue;
            }
            if matches!(styles[child].position, Position::Absolute | Position::Fixed) {
                self.layout_absolute(child, styles[child].position == Position::Fixed);
                continue;
            }
            let block_level = !self.is_inline_level(child);
            let block_replaced = self.is_replaced(child) && styles[child].display == Display::Block;
            if block_level || block_replaced {
                if !run.is_empty() {
                    let (h, _) = self.layout_inline(&run, x, cy + pending, w, align);
                    if h > 0 {
                        cy += pending + h;
                        pending = 0;
                    }
                    run.clear();
                }
                if block_replaced {
                    let st = &styles[child];
                    let top = round(st.margin[0]);
                    let left = round(st.margin[3]);
                    let right = round(st.margin[1]);
                    cy += pending.max(top);
                    let centered = if st.margin_auto { TextAlign::Center } else { align };
                    let (h, _) = self.layout_inline(&[child], x + left, cy, (w - left - right).max(1), centered);
                    cy += h;
                    pending = round(st.margin[2]);
                    continue;
                }
                let st = &styles[child];
                let top = round(st.margin[0]);
                cy += pending.max(top);
                let info = self.layout_box(child, x, cy, w, BoxOpts::default());
                cy += info.height;
                pending = round(st.margin[2]);
            } else {
                run.push(child);
            }
        }
        if !run.is_empty() {
            let (h, _) = self.layout_inline(&run, x, cy + pending, w, align);
            if h > 0 {
                cy += pending + h;
                pending = 0;
            }
        }
        cy + pending - y
    }

    // ------------------------------------------------------------ inline flow

    fn collect(&mut self, node: usize, link: Option<usize>, toks: &mut Vec<Tok>, avail: i32) {
        let doc = self.doc;
        let styles = self.styles;
        if toks.len() > 40_000 {
            return;
        }
        match &doc.nodes[node].kind {
            NodeKind::Text(text) => {
                let style_index = doc.nodes[node].parent.unwrap_or(0);
                let style = &styles[style_index];
                if style.hidden {
                    return;
                }
                let face = face_for(style);
                if style.pre {
                    let mut first = true;
                    for line in text.split('\n') {
                        if !first {
                            toks.push(Tok::Break);
                        }
                        first = false;
                        let line = line.trim_end_matches('\r').replace('\t', "    ").replace('\u{a0}', " ");
                        if !line.is_empty() {
                            let width = face.text_width(&line);
                            toks.push(Tok::Word { text: line, style: style_index, link, width });
                        }
                    }
                    return;
                }
                let space = face.text_width(" ");
                let mut at = 0;
                let bytes = text.as_bytes();
                while at < bytes.len() {
                    if bytes[at].is_ascii_whitespace() {
                        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                            at += 1;
                        }
                        toks.push(Tok::Space { style: style_index, link, width: space });
                    } else {
                        let start = at;
                        while at < bytes.len() && !bytes[at].is_ascii_whitespace() {
                            at += 1;
                        }
                        let word = text[start..at].replace('\u{a0}', " ");
                        let width = face.text_width(&word);
                        toks.push(Tok::Word { text: word, style: style_index, link, width });
                    }
                }
            }
            NodeKind::Element { tag, .. } => {
                let style = &styles[node];
                if style.display == Display::None {
                    return;
                }
                match tag.as_str() {
                    "br" => {
                        toks.push(Tok::Break);
                        return;
                    }
                    "img" | "input" | "button" | "select" | "textarea" | "svg" | "canvas" | "audio" | "video" => {
                        if tag == "input" && matches!(doc.attr(node, "type"), Some("hidden")) {
                            return;
                        }
                        let (w, h) = self.atom_size_in(node, avail);
                        toks.push(Tok::Atom { node, style: node, link, w, h, content: None });
                        return;
                    }
                    _ => {}
                }
                let link = if tag == "a" && doc.attr(node, "href").is_some() {
                    self.hrefs.push(String::from(doc.attr(node, "href").unwrap_or("")));
                    Some(self.hrefs.len() - 1)
                } else {
                    link
                };
                if style.display == Display::InlineBlock {
                    let natural = self.max_content(node);
                    let outer = natural.min(avail).max(1);
                    let saved_items = core::mem::take(&mut self.out.items);
                    let saved_links = core::mem::take(&mut self.out.links);
                    let info = self.layout_box(node, 0, 0, outer, BoxOpts::default());
                    let items = core::mem::replace(&mut self.out.items, saved_items);
                    let links = core::mem::replace(&mut self.out.links, saved_links);
                    let (ml, mr) = (round(style.margin[3]), round(style.margin[1]));
                    toks.push(Tok::Atom { node, style: node, link: None, w: outer.max(1), h: info.height, content: Some((items, links)) });
                    let _ = (ml, mr);
                    return;
                }
                if doc.attr(node, "data-stoat-pseudo").is_some() {
                    // A generated box is text, not a DOM subtree: its content
                    // joins the surrounding inline run with its own style.
                    if style.hidden || style.display == Display::None {
                        return;
                    }
                    let Some(text) = style.content.as_deref() else { return };
                    let face = face_for(style);
                    let space = face.text_width(" ");
                    let mut first = true;
                    for word in text.split_whitespace() {
                        if !first {
                            toks.push(Tok::Space { style: node, link, width: space });
                        }
                        first = false;
                        toks.push(Tok::Word { text: String::from(word), style: node, link, width: face.text_width(word) });
                    }
                    return;
                }
                let children = doc.nodes[node].children.clone();
                for child in children {
                    self.collect(child, link, toks, avail);
                }
            }
        }
    }

    fn atom_size(&self, node: usize) -> (i32, i32) {
        self.atom_size_in(node, self.viewport.w)
    }

    fn atom_size_in(&self, node: usize, avail: i32) -> (i32, i32) {
        let doc = self.doc;
        let style = &self.styles[node];
        let attr_px = |name: &str| doc.attr(node, name).and_then(|v| v.trim_end_matches("px").parse::<i32>().ok());
        // A percentage CSS size on an inline replaced element resolves against
        // the line box it sits in, not against the viewport. Google's 24 px
        // icon wrappers use `svg{width:100%;height:100%}`.
        let css = |len: Len| match len {
            Len::Px(p) => Some(round(p)),
            Len::Percent(p) => Some(round(avail as f32 * p / 100.0)),
            Len::Calc(px, pct) => Some(round(px + avail as f32 * pct / 100.0)),
            _ => None,
        };
        match doc.tag(node) {
            Some("img") => {
                // A decoded image leaves its intrinsic size in the width and
                // height attributes; CSS still overrides it. When only one CSS
                // dimension is given, the intrinsic ratio is preserved.
                let (attr_w, attr_h) = (attr_px("width"), attr_px("height"));
                let height_for = |w: i32| match (attr_w, attr_h) {
                    (Some(aw), Some(ah)) if aw > 0 && ah > 0 => (w * ah / aw).max(1),
                    _ => (w * 3 / 4).max(1),
                };
                let width_for = |h: i32| match (attr_w, attr_h) {
                    (Some(aw), Some(ah)) if aw > 0 && ah > 0 => (h * aw / ah).max(1),
                    _ => (h * 4 / 3).max(1),
                };
                match (css(style.width), css(style.height)) {
                    (Some(w), Some(h)) => (w.max(1), h.max(1)),
                    (Some(w), None) => (w.max(1), height_for(w.max(1))),
                    (None, Some(h)) => (width_for(h.max(1)), h.max(1)),
                    (None, None) => match (attr_w, attr_h) {
                        (Some(w), Some(h)) => (w.max(1), h.max(1)),
                        (Some(w), None) => (w.max(1), height_for(w.max(1))),
                        (None, Some(h)) => (width_for(h.max(1)), h.max(1)),
                        (None, None) => {
                            let alt = doc.attr(node, "alt").unwrap_or("");
                            if alt.is_empty() { (24, 24) } else { (face_for(style).text_width(alt) + 12, 22) }
                        }
                    },
                }
            }
            Some("audio") => {
                let width = css(style.width).or(attr_px("width")).unwrap_or(300).max(80);
                let height = css(style.height).or(attr_px("height")).unwrap_or(32).clamp(24, 120);
                (width, height)
            }
            Some("video") => {
                let attr_w = attr_px("width");
                let attr_h = attr_px("height");
                let (dw, dh) = match (attr_w, attr_h) {
                    (Some(w), Some(h)) if w > 0 && h > 0 => (w, h),
                    (Some(w), None) if w > 0 => (w, (w * 9 / 16).max(1)),
                    (_, _) => (300, 150),
                };
                let width_for = |h: i32| (h * dw / dh.max(1)).max(1);
                let height_for = |w: i32| (w * dh / dw.max(1)).max(1);
                match (css(style.width), css(style.height)) {
                    (Some(w), Some(h)) => (w.max(1), h.max(1)),
                    (Some(w), None) => (w.max(1), height_for(w.max(1))),
                    (None, Some(h)) => (width_for(h.max(1)), h.max(1)),
                    (None, None) => (dw, dh),
                }
            }
            Some("canvas") => {
                // A canvas is a replaced element with an intrinsic size from its
                // width/height content attributes (300x150 by default). CSS
                // size wins; with one CSS dimension the intrinsic ratio is kept.
                let attr_w = attr_px("width");
                let attr_h = attr_px("height");
                let (dw, dh) = super::canvas::default_size(attr_w, attr_h);
                let width_for = |h: i32| if dw > 0 && dh > 0 { (h * dw / dh).max(1) } else { dw.max(1) };
                let height_for = |w: i32| if dw > 0 && dh > 0 { (w * dh / dw).max(1) } else { dh.max(1) };
                match (css(style.width), css(style.height)) {
                    (Some(w), Some(h)) => (w.max(1), h.max(1)),
                    (Some(w), None) => (w.max(1), height_for(w.max(1))),
                    (None, Some(h)) => (width_for(h.max(1)), h.max(1)),
                    (None, None) => (dw.max(1), dh.max(1)),
                }
            }
            Some("input") => {
                let kind = doc.attr(node, "type").unwrap_or("text");
                match kind {
                    "checkbox" | "radio" => (16, 16),
                    "submit" | "button" | "reset" => {
                        let label = doc.attr(node, "value").unwrap_or(if kind == "reset" { "Reset" } else { "Submit" });
                        (face_for(style).text_width(label) + 28, 28)
                    }
                    _ => {
                        let chars = attr_px("size").unwrap_or(20).clamp(4, 80);
                        let w = css(style.width).unwrap_or(chars * 8 + 14);
                        (w, 26)
                    }
                }
            }
            Some("button") => {
                let label = self.doc.rendered_text(node);
                let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
                (face_for(style).text_width(&label) + 28, 28)
            }
            Some("select") => {
                let widest = self.options(node).iter().map(|o| face_for(style).text_width(o)).max().unwrap_or(40);
                (css(style.width).unwrap_or(widest + 36), 26)
            }
            Some("textarea") => {
                let cols = attr_px("cols").unwrap_or(30).clamp(5, 120);
                let rows = attr_px("rows").unwrap_or(4).clamp(1, 40);
                (css(style.width).unwrap_or(cols * 8 + 10), css(style.height).unwrap_or(rows * 17 + 10))
            }
            Some("svg") => {
                // Presentation attributes are the size here; a CSS width or
                // height wins as usual. Without either, use the viewBox size,
                // then the SVG default 300x150.
                let view = doc.attr(node, "viewbox").and_then(|value| {
                    let mut parts = value.split(|c: char| c == ',' || c.is_whitespace()).filter_map(|part| part.parse::<f32>().ok());
                    Some((parts.next()?, parts.next()?, parts.nth(0)?, parts.next()?))
                });
                let native = view.map_or((300, 150), |(_, _, w, h)| (w.max(1.0) as i32, h.max(1.0) as i32));
                let (aw, ah) = (attr_px("width"), attr_px("height"));
                match (css(style.width), css(style.height)) {
                    (Some(w), Some(h)) => (w.max(1), h.max(1)),
                    (Some(w), None) => (w.max(1), (w as f32 * native.1 as f32 / native.0.max(1) as f32 + 0.5).max(1.0) as i32),
                    (None, Some(h)) => ((h as f32 * native.0 as f32 / native.1.max(1) as f32 + 0.5).max(1.0) as i32, h.max(1)),
                    // With no attribute or CSS size, a viewBox is the icon's
                    // intrinsic size: a 0 0 24 24 icon is 24x24, not the
                    // 300x150 replaced default that clips into fragments at a
                    // viewport edge. The 300x150 default remains when the SVG
                    // declares no viewBox at all.
                    (None, None) => match (aw, ah) {
                        (Some(w), Some(h)) => (w.max(1), h.max(1)),
                        (Some(w), None) => (w.max(1), (w as f32 * native.1 as f32 / native.0.max(1) as f32 + 0.5).max(1.0) as i32),
                        (None, Some(h)) => ((h as f32 * native.0 as f32 / native.1.max(1) as f32 + 0.5).max(1.0) as i32, h.max(1)),
                        (None, None) => (native.0.max(1), native.1.max(1)),
                    },
                }
            }
            _ => (0, 0),
        }
    }

    /// The text of each `<option>` below a `<select>`.
    pub fn options(&self, select: usize) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = alloc::vec![select];
        while let Some(n) = stack.pop() {
            for &c in self.doc.nodes[n].children.iter().rev() {
                if self.doc.tag(c) == Some("option") {
                    out.push(self.doc.rendered_text(c).split_whitespace().collect::<Vec<_>>().join(" "));
                } else {
                    stack.push(c);
                }
            }
        }
        out
    }

    /// Lays out inline-level `nodes` in a column of width `w` starting at `(x, y)`.
    /// Returns the height and the number of lines.
    fn layout_inline(&mut self, nodes: &[usize], x: i32, y: i32, w: i32, align: TextAlign) -> (i32, usize) {
        let mut toks: Vec<Tok> = Vec::new();
        for &node in nodes {
            self.collect(node, None, &mut toks, w);
        }
        // Collapse leading/trailing and doubled spaces; they are not drawn.
        let styles = self.styles;
        let mut cy = y;
        let mut lines = 0;
        let mut line: Vec<(Tok, i32)> = Vec::new();
        let mut cx = 0;
        let flush = |cx_ctx: &mut Self, line: &mut Vec<(Tok, i32)>, cy: &mut i32, lines: &mut usize, force: bool| {
            while matches!(line.last(), Some((Tok::Space { .. }, _))) {
                line.pop();
            }
            if line.is_empty() && !force {
                return;
            }
            let (mut ascent, mut descent) = (0, 0);
            for (tok, _) in line.iter() {
                match tok {
                    Tok::Word { style, .. } | Tok::Space { style, .. } => {
                        let st = &styles[*style];
                        let face = face_for(st);
                        let lh = st.line_height.map_or_else(|| round(face.line_height as f32 * 1.1), round);
                        let lead = (lh - face.line_height).max(0) / 2;
                        ascent = ascent.max(face.ascent + lead);
                        descent = descent.max(lh - face.ascent - lead);
                    }
                    Tok::Atom { h, .. } => ascent = ascent.max(*h),
                    Tok::Break => {}
                }
            }
            if line.is_empty() {
                let face = face_for(&styles[nodes.first().copied().unwrap_or(0)]);
                ascent = face.ascent;
                descent = face.line_height - face.ascent;
            }
            let line_w: i32 = line.iter().map(|(_, w)| *w).sum();
            let offset = match align {
                TextAlign::Left => 0,
                TextAlign::Center => ((w - line_w) / 2).max(0),
                TextAlign::Right => (w - line_w).max(0),
            };
            let baseline = *cy + ascent;
            let mut px = x + offset;
            let tokens = core::mem::take(line);
            let mut run: Option<(usize, Option<usize>, String, i32, i32)> = None; // style, link, text, x, w
            let emit = |cx_ctx: &mut Self, run: &mut Option<(usize, Option<usize>, String, i32, i32)>| {
                if let Some((style, link, text, rx, rw)) = run.take() {
                    let st = &styles[style];
                    let face = face_for(st);
                    let top = baseline - face.ascent;
                    if let Some(bg) = st.background.filter(|_| st.display == Display::Inline && st.background_clip != BackgroundClip::Text)
                    {
                        cx_ctx.push(Item::Rect { rect: Rect::new(rx, top, rw, face.line_height), fill: Fill::Solid(bg), radius: [0; 4] });
                    }
                    if !st.hidden {
                        let mut color = st.text_fill.unwrap_or(st.color);
                        let mut gradient = None;
                        if st.background_clip == BackgroundClip::Text && st.text_fill.is_some_and(|fill| fill.a() == 0) {
                            if let Some(value) = &st.gradient {
                                gradient = Some(value.clone());
                            } else if let Some(background) = st.background {
                                color = background;
                            } else {
                                // Never render transparent text with no background:
                                // the visible fallback is the inherited colour.
                                color = st.color;
                            }
                        } else if color.a() == 0 {
                            color = st.color;
                        }
                        let rect = Rect::new(rx, top, rw, face.line_height);
                        if cx_ctx.out.hits.len() < MAX_ITEMS && cx_ctx.doc.attr(style, "data-stoat-pseudo").is_none() {
                            cx_ctx.out.hits.push((rect, style));
                        }
                        cx_ctx.push(Item::Text { x: rx, y: top, text, face, color, gradient, underline: st.underline });
                    }
                    if let Some(l) = link {
                        let href = cx_ctx.hrefs[l].clone();
                        let rect = Rect::new(rx, top, rw, face.line_height);
                        match cx_ctx.out.links.last_mut() {
                            Some(last) if last.href == href && last.rect.y == rect.y && last.rect.right() >= rect.x - 8 => {
                                last.rect = last.rect.union(&rect);
                            }
                            _ => cx_ctx.out.links.push(Link { rect, href }),
                        }
                    }
                }
            };
            for (tok, width) in tokens {
                match tok {
                    Tok::Word { text, style, link, .. } => {
                        let same = run.as_ref().is_some_and(|(s, l, ..)| *s == style && *l == link);
                        if !same {
                            emit(cx_ctx, &mut run);
                            run = Some((style, link, String::new(), px, 0));
                        }
                        if let Some((_, _, t, _, rw)) = run.as_mut() {
                            t.push_str(&text);
                            *rw += width;
                        }
                    }
                    Tok::Space { style, link, .. } => {
                        let same = run.as_ref().is_some_and(|(s, l, ..)| *s == style && *l == link);
                        if same {
                            if let Some((_, _, t, _, rw)) = run.as_mut() {
                                t.push(' ');
                                *rw += width;
                            }
                        } else {
                            emit(cx_ctx, &mut run);
                        }
                    }
                    Tok::Atom { node, link, w: aw, h: ah, content, .. } => {
                        emit(cx_ctx, &mut run);
                        let top = baseline - ah;
                        if let Some((items, links)) = content {
                            let mark = cx_ctx.mark();
                            for mut item in items {
                                shift_item(&mut item, px, top);
                                cx_ctx.out.items.push(item);
                            }
                            for mut l in links {
                                l.rect = l.rect.translate(px, top);
                                cx_ctx.out.links.push(l);
                            }
                            let _ = mark;
                        } else if cx_ctx.doc.tag(node) == Some("img") {
                            let alt = String::from(cx_ctx.doc.attr(node, "alt").unwrap_or(""));
                            let src = source_url(cx_ctx.base, cx_ctx.doc.attr(node, "src").unwrap_or(""));
                            cx_ctx.push(Item::Image { rect: Rect::new(px, top, aw, ah), src, alt });
                        } else if cx_ctx.doc.tag(node) == Some("canvas") {
                            cx_ctx.push(Item::Canvas { rect: Rect::new(px, top, aw, ah), node });
                        } else if matches!(cx_ctx.doc.tag(node), Some("audio" | "video")) {
                            cx_ctx.push(Item::Media {
                                rect: Rect::new(px, top, aw, ah),
                                node,
                                video: cx_ctx.doc.tag(node) == Some("video"),
                            });
                        } else if cx_ctx.doc.tag(node) == Some("svg") {
                            let drawing = super::svg::drawing(cx_ctx.doc, node, styles);
                            if !drawing.shapes.is_empty() {
                                cx_ctx.push(Item::Svg { rect: Rect::new(px, top, aw, ah), drawing });
                            }
                        } else {
                            cx_ctx.push(Item::Field { rect: Rect::new(px, top, aw, ah), node });
                        }
                        if let Some(l) = link {
                            let href = cx_ctx.hrefs[l].clone();
                            cx_ctx.out.links.push(Link { rect: Rect::new(px, top, aw, ah), href });
                        }
                        if let Some(name) = cx_ctx.doc.attr(node, "data-probe") {
                            cx_ctx.out.probes.push((String::from(name), Rect::new(px, top, aw, ah)));
                        }
                    }
                    Tok::Break => {}
                }
                px += width;
            }
            emit(cx_ctx, &mut run);
            *cy += ascent + descent;
            *lines += 1;
        };
        for tok in toks {
            if self.full() {
                break;
            }
            match tok {
                Tok::Break => {
                    flush(self, &mut line, &mut cy, &mut lines, true);
                    cx = 0;
                }
                Tok::Space { style, link, width } => {
                    let nowrap = styles[style].nowrap;
                    if line.is_empty() && !styles[style].pre {
                        continue;
                    }
                    if matches!(line.last(), Some((Tok::Space { .. }, _))) {
                        continue;
                    }
                    if cx + width > w && !nowrap {
                        flush(self, &mut line, &mut cy, &mut lines, false);
                        cx = 0;
                        continue;
                    }
                    cx += width;
                    line.push((Tok::Space { style, link, width }, width));
                }
                Tok::Word { text, style, link, width } => {
                    if cx + width > w && !line.is_empty() && !styles[style].nowrap {
                        flush(self, &mut line, &mut cy, &mut lines, false);
                        cx = 0;
                    }
                    cx += width;
                    line.push((Tok::Word { text, style, link, width }, width));
                }
                Tok::Atom { node, style, link, w: aw, h, content } => {
                    if cx + aw > w && !line.is_empty() {
                        flush(self, &mut line, &mut cy, &mut lines, false);
                        cx = 0;
                    }
                    cx += aw + 4;
                    line.push((Tok::Atom { node, style, link, w: aw, h, content }, aw + 4));
                }
            }
        }
        flush(self, &mut line, &mut cy, &mut lines, false);
        (cy - y, lines)
    }

    // ----------------------------------------------------------- content size

    /// Preferred (no-wrap) border-box width of `node`, margins excluded.
    fn max_content(&self, node: usize) -> i32 {
        self.max_content_depth(node, 0)
    }

    fn max_content_depth(&self, node: usize, depth: usize) -> i32 {
        let doc = self.doc;
        let style = &self.styles[node];
        if depth > 24 {
            return 0;
        }
        match &doc.nodes[node].kind {
            NodeKind::Text(text) => {
                let st = &self.styles[doc.nodes[node].parent.unwrap_or(0)];
                let face = face_for(st);
                let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
                let lead = text.starts_with(char::is_whitespace) as i32 * face.text_width(" ");
                if st.pre { text.split('\n').map(|l| face.text_width(l)).max().unwrap_or(0) } else { face.text_width(&collapsed) + lead }
            }
            NodeKind::Element { tag, .. } => {
                if style.display == Display::None {
                    return 0;
                }
                if matches!(tag.as_str(), "img" | "input" | "button" | "select" | "textarea" | "svg" | "canvas" | "audio" | "video") {
                    return self.atom_size(node).0;
                }
                let extras = round(style.padding[1] + style.padding[3] + style.border_w[1] + style.border_w[3]);
                // `min-width` and `max-width` are part of the preferred width
                // too. A flex item sized to its child's max-content otherwise
                // stays narrower than a pill whose min-width exceeds its text,
                // and the child paints past the container and the viewport.
                let clamp = |content: i32| {
                    let mut width = content;
                    if let Some(min) = fixed_len(style.min_width) {
                        width = width.max(min);
                    }
                    if let Some(max) = fixed_len(style.max_width) {
                        width = width.min(max);
                    }
                    width + extras
                };
                match style.width {
                    Len::Px(w) => return clamp(round(w)),
                    Len::Calc(px, pct) if pct == 0.0 => return clamp(round(px)),
                    _ => {}
                }
                let children = &doc.nodes[node].children;
                let mut best = 0;
                let mut inline_sum = 0;
                for &child in children {
                    let cs = &self.styles[child];
                    let block = matches!(doc.nodes[child].kind, NodeKind::Element { .. })
                        && !matches!(cs.display, Display::Inline | Display::InlineBlock | Display::None)
                        && !matches!(
                            doc.tag(child),
                            Some("img" | "input" | "button" | "select" | "textarea" | "svg" | "canvas" | "audio" | "video")
                        );
                    let margins = round(cs.margin[1] + cs.margin[3]);
                    if block {
                        best = best.max(inline_sum);
                        inline_sum = 0;
                        best = best.max(self.max_content_depth(child, depth + 1) + margins);
                    } else if doc.tag(child) == Some("br") {
                        best = best.max(inline_sum);
                        inline_sum = 0;
                    } else {
                        inline_sum += self.max_content_depth(child, depth + 1) + margins;
                    }
                }
                let content = if matches!(style.display, Display::Flex) && !style.column {
                    let gaps = round(style.gap) * (children.len().saturating_sub(1)) as i32;
                    children
                        .iter()
                        .map(|&c| self.max_content_depth(c, depth + 1) + round(self.styles[c].margin[1] + self.styles[c].margin[3]))
                        .sum::<i32>()
                        + gaps
                } else {
                    best.max(inline_sum)
                };
                clamp(content)
            }
        }
    }

    // ------------------------------------------------------------------ flex

    fn layout_flex(&mut self, node: usize, x: i32, y: i32, w: i32, container_height: Option<i32>) -> i32 {
        let styles = self.styles;
        let style = &styles[node];
        let doc = self.doc;
        let items: Vec<usize> = doc.nodes[node]
            .children
            .iter()
            .copied()
            .filter(|&c| {
                matches!(doc.nodes[c].kind, NodeKind::Element { .. })
                    && styles[c].display != Display::None
                    && !matches!(styles[c].position, Position::Absolute | Position::Fixed)
            })
            .collect();
        let gap = round(style.gap);
        if style.column {
            let start = self.mark();
            let mut cy = y;
            let mut placed: Vec<BoxInfo> = Vec::new();
            for (i, &item) in items.iter().enumerate() {
                if i > 0 {
                    cy += gap;
                }
                cy += round(styles[item].margin[0]);
                let info = self.layout_box(item, x, cy, w, BoxOpts::default());
                cy += info.height + round(styles[item].margin[2]);
                placed.push(info);
            }
            let natural = (cy - y).max(0);
            // `justify-content` distributes the leftover height of a column. A
            // page that centres its hero this way must not stay pinned to the
            // top just because the items already fit.
            let extra = container_height.map(|h| h - natural).unwrap_or(0).max(0);
            if extra > 0 && !placed.is_empty() {
                let count = placed.len() as i32;
                let (lead, between) = match style.justify {
                    Justify::Center => (extra / 2, 0),
                    Justify::End => (extra, 0),
                    Justify::SpaceBetween if count > 1 => (0, extra / (count - 1)),
                    Justify::SpaceAround => {
                        let each = extra / count;
                        (each / 2, each)
                    }
                    _ => (0, 0),
                };
                if lead != 0 {
                    self.shift_since(start, 0, lead);
                }
                if between != 0 {
                    for (index, info) in placed.iter().enumerate() {
                        self.shift_box(info, 0, between * index as i32);
                    }
                }
            }
            self.layout_positioned_children(node);
            return natural + extra;
        }
        let basis_of = |cx: &Self, item: usize| -> i32 {
            let st = &styles[item];
            let basis = if st.basis == Len::Auto { st.width } else { st.basis };
            match basis {
                Len::Px(p) => round(p) + round(st.padding[1] + st.padding[3] + st.border_w[1] + st.border_w[3]),
                Len::Percent(p) => round(w as f32 * p / 100.0),
                Len::Calc(px, pct) => round(px + w as f32 * pct / 100.0),
                Len::Auto => cx.max_content(item),
            }
        };
        let margin_x = |item: usize| round(styles[item].margin[1] + styles[item].margin[3]);
        // Greedy line breaking uses each item's flex base size. A line is
        // broken before an item that would overflow, except for the first item.
        let bases: Vec<i32> = items.iter().map(|&i| basis_of(self, i)).collect();
        let mut lines: Vec<Vec<usize>> = Vec::new();
        let mut line: Vec<usize> = Vec::new();
        let mut line_used = 0;
        for (index, &item) in items.iter().enumerate() {
            let outer = bases[index] + margin_x(item);
            if style.wrap != Wrap::NoWrap && !line.is_empty() && line_used + gap + outer > w {
                lines.push(core::mem::take(&mut line));
                line_used = 0;
            }
            line_used += outer + if line.is_empty() { 0 } else { gap };
            line.push(item);
        }
        if !line.is_empty() {
            lines.push(line);
        }
        let mut line_tops: Vec<i32> = Vec::new();
        let mut line_heights: Vec<i32> = Vec::new();
        let mut placed: Vec<(BoxInfo, i32, usize, usize)> = Vec::new();
        let mut natural_y = y;
        for (line_index, line) in lines.iter().enumerate() {
            let mut sizes: Vec<i32> = line
                .iter()
                .map(|&item| {
                    let st = &styles[item];
                    let basis = if st.basis == Len::Auto { st.width } else { st.basis };
                    match basis {
                        Len::Px(p) => round(p) + round(st.padding[1] + st.padding[3] + st.border_w[1] + st.border_w[3]),
                        Len::Percent(p) => round(w as f32 * p / 100.0),
                        Len::Calc(px, pct) => round(px + w as f32 * pct / 100.0),
                        Len::Auto => self.max_content(item),
                    }
                })
                .collect();
            let margins: i32 = line.iter().map(|&item| margin_x(item)).sum();
            let gaps = gap * line.len().saturating_sub(1) as i32;
            let used = sizes.iter().sum::<i32>() + margins + gaps;
            let free = w - used;
            let grow_total: f32 = line.iter().map(|&item| styles[item].grow).sum();
            if free > 0 && grow_total > 0.0 {
                for (size, &item) in sizes.iter_mut().zip(line) {
                    *size += round(free as f32 * styles[item].grow / grow_total);
                }
            } else if free < 0 {
                let shrink_total: f32 = line.iter().zip(&sizes).map(|(&item, &size)| styles[item].shrink.max(0.0) * size as f32).sum();
                if shrink_total > 0.0 {
                    for (size, &item) in sizes.iter_mut().zip(line) {
                        let cut = round((-free) as f32 * styles[item].shrink.max(0.0) * *size as f32 / shrink_total);
                        *size = (*size - cut).max(0);
                    }
                }
            }
            let line_free = (w - (sizes.iter().sum::<i32>() + margins + gaps)).max(0);
            let (mut lead, mut between) = (0, 0);
            if line_free > 0 && grow_total <= 0.0 {
                match style.justify {
                    Justify::Start => {}
                    Justify::Center => lead = line_free / 2,
                    Justify::End => lead = line_free,
                    Justify::SpaceBetween if line.len() > 1 => between = line_free / (line.len() as i32 - 1),
                    Justify::SpaceAround => {
                        between = line_free / line.len().max(1) as i32;
                        lead = between / 2;
                    }
                    _ => {}
                }
            }
            let mut px = x + lead;
            let mut row_h = 0;
            for (size, &item) in sizes.iter().zip(line) {
                let st = &styles[item];
                let top = round(st.margin[0]);
                let outer = *size + margin_x(item);
                let info = self.layout_box(item, px, natural_y + top, outer, BoxOpts { border_width: Some(*size) });
                row_h = row_h.max(info.height + top + round(st.margin[2]));
                placed.push((info, top, item, line_index));
                px += outer + gap + between;
            }
            line_tops.push(natural_y);
            line_heights.push(row_h.max(1));
            natural_y += row_h + gap;
        }
        let natural_total = (natural_y - gap - y).max(0);
        let target_total = container_height.unwrap_or(natural_total).max(0);
        let extra = (target_total - (line_heights.iter().sum::<i32>() + gap * line_heights.len().saturating_sub(1) as i32)).max(0);
        let mut between_lines = gap;
        let mut content_lead = 0;
        if extra > 0 && !line_heights.is_empty() {
            match style.align_content {
                AlignContent::Start | AlignContent::Stretch => {
                    if style.align_content == AlignContent::Stretch {
                        let add = extra / line_heights.len() as i32;
                        for height in &mut line_heights {
                            *height += add;
                        }
                    }
                }
                AlignContent::Center => content_lead = extra / 2,
                AlignContent::End => content_lead = extra,
                AlignContent::SpaceBetween => {
                    if line_heights.len() > 1 {
                        between_lines += extra / (line_heights.len() as i32 - 1);
                    }
                }
                AlignContent::SpaceAround => {
                    between_lines += extra / line_heights.len().max(1) as i32;
                    content_lead = (between_lines - gap) / 2;
                }
            }
        }
        let mut target_tops: Vec<i32> = Vec::new();
        let mut cursor = y + content_lead;
        for height in &line_heights {
            target_tops.push(cursor);
            cursor += *height + between_lines;
        }
        if style.wrap == Wrap::WrapReverse && !target_tops.is_empty() {
            let total = target_total.max(cursor - y - between_lines);
            for (index, top) in target_tops.iter_mut().enumerate() {
                *top = y + total - (*top - y) - line_heights[index];
            }
        }
        for (info, top, item, line_index) in &placed {
            let target_top = target_tops[*line_index];
            let dy = target_top - line_tops[*line_index];
            if dy != 0 {
                self.shift_box(info, 0, dy);
            }
            let st = &styles[*item];
            let line_h = line_heights[*line_index];
            let slack = line_h - info.height - top - round(st.margin[2]);
            match style.cross {
                Cross::Stretch => self.stretch(info, line_h - top - round(st.margin[2])),
                Cross::Center => self.shift_box(info, 0, slack / 2),
                Cross::End => self.shift_box(info, 0, slack),
                Cross::Start => {}
            }
        }
        self.layout_positioned_children(node);
        target_total
    }

    // ------------------------------------------------------------------ grid

    fn layout_grid(&mut self, node: usize, x: i32, y: i32, w: i32, container_height: Option<i32>) -> i32 {
        let styles = self.styles;
        let style = &styles[node];
        let doc = self.doc;
        let items: Vec<usize> = doc.nodes[node]
            .children
            .iter()
            .copied()
            .filter(|&c| {
                matches!(doc.nodes[c].kind, NodeKind::Element { .. })
                    && styles[c].display != Display::None
                    && !matches!(styles[c].position, Position::Absolute | Position::Fixed)
            })
            .collect();
        let gap = round(style.gap);
        let mut columns = style.columns.clone();
        if let Some(min) = style.auto_columns {
            let n = ((w + gap) / (round(min) + gap).max(1)).clamp(1, 24) as usize;
            columns = alloc::vec![Track::Fr(1.0); n];
        }
        if columns.is_empty() {
            columns.push(Track::Fr(1.0));
        }
        columns.truncate(24);
        let column_count = columns.len().max(1);
        let fixed: i32 = columns
            .iter()
            .map(|t| match t {
                Track::Px(p) => round(*p),
                Track::Percent(p) => round(w as f32 * p / 100.0),
                _ => 0,
            })
            .sum();
        let fr_total: f32 = columns
            .iter()
            .map(|t| {
                if let Track::Fr(f) = t {
                    *f
                } else if matches!(t, Track::Auto) {
                    1.0
                } else {
                    0.0
                }
            })
            .sum();
        let left = (w - fixed - gap * (column_count as i32 - 1)).max(0);
        let widths: Vec<i32> = columns
            .iter()
            .map(|t| match t {
                Track::Px(p) => round(*p),
                Track::Percent(p) => round(w as f32 * p / 100.0),
                Track::Fr(f) => round(left as f32 * f / fr_total.max(0.0001)),
                Track::Auto => round(left as f32 / fr_total.max(0.0001)),
            })
            .collect();
        let mut column_x = Vec::with_capacity(column_count);
        let mut cursor_x = x;
        for width in &widths {
            column_x.push(cursor_x);
            cursor_x += *width + gap;
        }

        // Placement: explicit `grid-row`/`grid-column`/`grid-area` lines win,
        // then every remaining item flows row-major into a free cell. Layered
        // hero grids rely on several items sharing one cell.
        let mut cells: Vec<(usize, usize)> = alloc::vec![(usize::MAX, 0); items.len()];
        let mut occupied: Vec<(usize, usize)> = Vec::new();
        for (index, &item) in items.iter().enumerate() {
            let st = &styles[item];
            if st.col_start > 0 || st.row_start > 0 {
                let col = (st.col_start.max(1) as usize - 1).min(column_count - 1);
                let row = st.row_start.max(1) as usize - 1;
                cells[index] = (row, col);
                for r in row..row + st.row_span.clamp(1, 64) as usize {
                    for c in col..(col + st.col_span.clamp(1, 64) as usize).min(column_count) {
                        occupied.push((r, c));
                    }
                }
            }
        }
        let mut flow = 0usize;
        for (index, &item) in items.iter().enumerate() {
            if cells[index].0 != usize::MAX {
                continue;
            }
            let col_span = (styles[item].col_span.clamp(1, 64) as usize).min(column_count);
            let row_span = styles[item].row_span.clamp(1, 64) as usize;
            loop {
                let row = flow / column_count;
                let col = flow % column_count;
                flow += 1;
                if col + col_span > column_count {
                    continue;
                }
                let free = (row..row + row_span).all(|r| (col..col + col_span).all(|c| !occupied.contains(&(r, c))));
                if free {
                    cells[index] = (row, col);
                    for r in row..row + row_span {
                        for c in col..col + col_span {
                            occupied.push((r, c));
                        }
                    }
                    break;
                }
            }
        }
        let mut row_count = style.rows.len();
        for (index, &item) in items.iter().enumerate() {
            row_count = row_count.max(cells[index].0 + styles[item].row_span.clamp(1, 64) as usize);
        }
        let row_count = row_count.max(1).min(256);

        // Lay every item out once at its final width, then move it to its row.
        let mut placed: Vec<(BoxInfo, usize, usize, i32, usize)> = Vec::with_capacity(items.len());
        let mut heights = alloc::vec![0i32; row_count];
        for (index, &item) in items.iter().enumerate() {
            let st = &styles[item];
            let (row, col) = cells[index];
            let col_span = (st.col_span.clamp(1, 64) as usize).min(column_count - col);
            let row_span = st.row_span.clamp(1, 64) as usize;
            let span_w = (col..col + col_span).map(|c| widths[c]).sum::<i32>() + gap * (col_span as i32 - 1).max(0);
            let justify = st.justify_self.unwrap_or(style.justify_items);
            let margin_x = round(st.margin[1] + st.margin[3]);
            let natural = (self.max_content(item) + margin_x).min(span_w).max(1);
            let (avail, dx) = match justify {
                Justify::Center => (natural, (span_w - natural) / 2),
                Justify::End => (natural, span_w - natural),
                _ => (span_w, 0),
            };
            let info = self.layout_box(item, column_x[col], y, avail.max(1), BoxOpts::default());
            let share = (info.height + row_span as i32 - 1) / row_span as i32;
            for height in heights.iter_mut().skip(row).take(row_span.min(row_count - row)) {
                *height = (*height).max(share);
            }
            placed.push((info, row, row_span, dx, item));
        }

        // Explicit row tracks: fixed rows get their size, `fr` rows share what
        // a definite container height leaves over.
        let mut fr_rows = 0.0f32;
        for (index, track) in style.rows.iter().enumerate().take(row_count) {
            match track {
                Track::Px(p) => heights[index] = heights[index].max(round(*p)),
                Track::Percent(p) => heights[index] = heights[index].max(round(w as f32 * p / 100.0)),
                Track::Fr(f) => fr_rows += *f,
                Track::Auto => {}
            }
        }
        if fr_rows > 0.0 {
            if let Some(h) = container_height {
                let fixed_rows: i32 = heights
                    .iter()
                    .enumerate()
                    .map(|(index, height)| if matches!(style.rows.get(index), Some(Track::Fr(_))) { 0 } else { *height })
                    .sum();
                let avail = (h - fixed_rows - gap * (row_count as i32 - 1)).max(0);
                for (index, track) in style.rows.iter().enumerate().take(row_count) {
                    if let Track::Fr(f) = track {
                        heights[index] = heights[index].max(round(avail as f32 * f / fr_rows));
                    }
                }
            }
        }
        let mut row_tops = alloc::vec![0i32; row_count];
        let mut cursor_y = y;
        for (index, height) in heights.iter().enumerate() {
            row_tops[index] = cursor_y;
            cursor_y += *height + gap;
        }
        let natural_total = (cursor_y - y - gap).max(0);
        for (info, row, row_span, dx, item) in &placed {
            let st = &styles[*item];
            let total_h = heights[*row..(*row + *row_span).min(row_count)].iter().sum::<i32>() + gap * (*row_span as i32 - 1).max(0);
            let align = st.align_self.unwrap_or(style.cross);
            let slack = (total_h - info.height).max(0);
            let dy = row_tops[*row] - y
                + match align {
                    Cross::Center => slack / 2,
                    Cross::End => slack,
                    _ => 0,
                };
            self.shift_box(info, *dx, dy);
            if align == Cross::Stretch {
                self.stretch(info, total_h);
            }
        }
        self.layout_positioned_children(node);
        natural_total
    }

    // ----------------------------------------------------------------- table

    fn table_rows(&self, table: usize) -> Vec<usize> {
        let doc = self.doc;
        let mut rows = Vec::new();
        for &child in &doc.nodes[table].children {
            match doc.tag(child) {
                Some("tr") => rows.push(child),
                Some("thead" | "tbody" | "tfoot") => {
                    rows.extend(doc.nodes[child].children.iter().copied().filter(|&r| doc.tag(r) == Some("tr")))
                }
                _ => {}
            }
        }
        rows
    }

    fn layout_table(&mut self, node: usize, x: i32, y: i32, w: i32) -> i32 {
        let doc = self.doc;
        let styles = self.styles;
        let rows = self.table_rows(node);
        let cells_of = |row: usize| -> Vec<usize> {
            doc.nodes[row].children.iter().copied().filter(|&c| matches!(doc.tag(c), Some("td" | "th"))).collect()
        };
        let columns = rows.iter().map(|&r| cells_of(r).len()).max().unwrap_or(0);
        let mut cy = y;
        // A caption sits above the grid.
        for &child in &doc.nodes[node].children {
            if doc.tag(child) == Some("caption") {
                let info = self.layout_box(child, x, cy, w, BoxOpts::default());
                cy += info.height;
            }
        }
        if columns == 0 {
            return cy - y;
        }
        let spacing = 2;
        let table_border = doc.attr(node, "border").and_then(|b| b.parse::<i32>().ok()).unwrap_or(0) > 0;
        let mut natural = alloc::vec![0i32; columns];
        for &row in &rows {
            for (col, cell) in cells_of(row).into_iter().enumerate() {
                let st = &styles[cell];
                let pad = round(st.padding[1] + st.padding[3] + st.border_w[1] + st.border_w[3]) + if table_border { 2 } else { 0 };
                let preferred = match st.width {
                    Len::Px(p) => round(p) + pad,
                    Len::Calc(px, pct) => round(px + w as f32 * pct / 100.0) + pad,
                    _ => self.max_content(cell) + pad,
                };
                natural[col] = natural[col].max(preferred.max(12));
            }
        }
        let avail = w - spacing * (columns as i32 + 1);
        let sum: i32 = natural.iter().sum();
        let widths: Vec<i32> = if sum > avail && sum > 0 {
            natural.iter().map(|&n| (n as i64 * avail as i64 / sum as i64) as i32).map(|v| v.max(10)).collect()
        } else {
            natural
        };
        cy += spacing;
        for &row in &rows {
            if matches!(styles[row].display, Display::None) {
                continue;
            }
            let cells = cells_of(row);
            let mut px = x + spacing;
            let mut row_h = 0;
            let mut infos: Vec<BoxInfo> = Vec::new();
            let row_bg = styles[row]
                .background
                .map(|color| self.push(Item::Rect { rect: Rect::new(x, cy, w, 0), fill: Fill::Solid(color), radius: [0; 4] }));
            for (col, &cell) in cells.iter().enumerate() {
                let cw = widths[col.min(columns - 1)];
                let info = self.layout_box(cell, px, cy, cw, BoxOpts { border_width: Some(cw) });
                if table_border {
                    self.push(Item::Frame {
                        rect: Rect::new(px, cy, cw, info.height),
                        widths: [1; 4],
                        color: Color::hex(0x888888),
                        radius: [0; 4],
                    });
                }
                row_h = row_h.max(info.height);
                infos.push(info);
                px += cw + spacing;
            }
            for info in &infos {
                self.stretch(info, row_h);
            }
            if let Some(i) = row_bg {
                if let Item::Rect { rect, .. } = &mut self.out.items[i] {
                    rect.h = row_h;
                }
            }
            cy += row_h + spacing;
        }
        cy - y
    }

    // ------------------------------------------------------------- list items

    fn layout_list_item(&mut self, node: usize, x: i32, y: i32, w: i32) -> i32 {
        let styles = self.styles;
        let style = &styles[node];
        let doc = self.doc;
        if !style.list_none {
            let face = face_for(style);
            let marker = match doc.nodes[node].parent.and_then(|p| doc.tag(p).map(|t| (p, t))) {
                Some((parent, "ol")) => {
                    let start = doc.attr(parent, "start").and_then(|s| s.parse::<i32>().ok()).unwrap_or(1);
                    let index =
                        doc.nodes[parent].children.iter().filter(|&&c| doc.tag(c) == Some("li")).position(|&c| c == node).unwrap_or(0)
                            as i32;
                    alloc::format!("{}.", start + index)
                }
                _ => String::from("\u{2022}"),
            };
            let width = face.text_width(&marker);
            self.push(Item::Text { x: x - width - 8, y, text: marker, face, color: style.color, gradient: None, underline: false });
        }
        self.flow_children(node, x, y, w)
    }
}

fn resolve_height(len: Len) -> Option<i32> {
    match len {
        Len::Px(p) => Some(round(p)),
        Len::Calc(px, pct) if pct == 0.0 => Some(round(px)),
        _ => None,
    }
}

fn shift_item(item: &mut Item, dx: i32, dy: i32) {
    match item {
        Item::Rect { rect, .. }
        | Item::BackgroundImage { rect, .. }
        | Item::Frame { rect, .. }
        | Item::Shadow { rect, .. }
        | Item::Image { rect, .. }
        | Item::Media { rect, .. }
        | Item::Canvas { rect, .. }
        | Item::Field { rect, .. }
        | Item::Svg { rect, .. } => *rect = rect.translate(dx, dy),
        Item::Text { x, y, .. } => {
            *x += dx;
            *y += dy;
        }
        Item::ClipStart { rect } => *rect = rect.translate(dx, dy),
        Item::ClipEnd => {}
        Item::Group { bounds, visual, origin, border_box, children, .. } => {
            *bounds = bounds.translate(dx, dy);
            *visual = visual.translate(dx, dy);
            *border_box = border_box.translate(dx, dy);
            origin.0 += dx as f32;
            origin.1 += dy as f32;
            for child in children {
                shift_item(child, dx, dy);
            }
        }
    }
}

fn item_bounds(item: &Item) -> Rect {
    match item {
        Item::Rect { rect, .. }
        | Item::BackgroundImage { rect, .. }
        | Item::Frame { rect, .. }
        | Item::Image { rect, .. }
        | Item::Media { rect, .. }
        | Item::Canvas { rect, .. }
        | Item::Field { rect, .. }
        | Item::Svg { rect, .. }
        | Item::Group { visual: rect, .. } => *rect,
        Item::Shadow { rect, dx, dy, blur, spread, .. } => {
            Rect::new(rect.x + dx - spread - blur, rect.y + dy - spread - blur, rect.w + (spread + blur) * 2, rect.h + (spread + blur) * 2)
        }
        Item::Text { x, y, text, face, .. } => Rect::new(*x, *y, face.text_width(text), face.line_height),
        // Markers are not painted content and must not widen a layer.
        Item::ClipStart { .. } | Item::ClipEnd => Rect::new(0, 0, 0, 0),
    }
}

fn union_all(items: &[Item]) -> Rect {
    let mut bounds = Rect::new(0, 0, 0, 0);
    let mut first = true;
    for item in items {
        if matches!(item, Item::ClipStart { .. } | Item::ClipEnd) {
            continue;
        }
        let next = item_bounds(item);
        bounds = if first { next } else { bounds.union(&next) };
        first = false;
    }
    bounds
}

/// Re-samples every animated layer from the current frame styles. Only the
/// layer transform, origin and opacity change: the document boxes are the same,
/// so a transform/opacity animation needs no full layout. Returns the number of
/// layers updated.
pub fn update_compositor_groups(items: &mut [Item], styles: &[Style]) -> usize {
    fn update(items: &mut [Item], styles: &[Style]) -> usize {
        let mut updated = 0usize;
        for item in items {
            let Item::Group { node, animated, border_box, bounds, visual, transform, origin, opacity, children, .. } = item else {
                continue;
            };
            if *animated && *node < styles.len() {
                let style = &styles[*node];
                *transform = style.transform_affine(border_box.w as f32, border_box.h as f32);
                let (ox, oy) = style.transform_origin_point(border_box.w as f32, border_box.h as f32);
                *origin = (border_box.x as f32 + ox, border_box.y as f32 + oy);
                *opacity = style.opacity.clamp(0.0, 1.0);
                *visual = transformed_bounds(*bounds, *transform, *origin);
                updated += 1;
            }
            updated += update(children, styles);
        }
        updated
    }
    update(items, styles)
}

fn transformed_bounds(rect: Rect, matrix: Affine, origin: (f32, f32)) -> Rect {
    let points = [
        matrix.apply(rect.x as f32 - origin.0, rect.y as f32 - origin.1),
        matrix.apply(rect.right() as f32 - origin.0, rect.y as f32 - origin.1),
        matrix.apply(rect.x as f32 - origin.0, rect.bottom() as f32 - origin.1),
        matrix.apply(rect.right() as f32 - origin.0, rect.bottom() as f32 - origin.1),
    ];
    let min_x = points.iter().map(|p| p.0).fold(f32::MAX, f32::min) + origin.0;
    let min_y = points.iter().map(|p| p.1).fold(f32::MAX, f32::min) + origin.1;
    let max_x = points.iter().map(|p| p.0).fold(f32::MIN, f32::max) + origin.0;
    let max_y = points.iter().map(|p| p.1).fold(f32::MIN, f32::max) + origin.1;
    Rect::from_ltrb(floor_i32(min_x), floor_i32(min_y), ceil_i32(max_x), ceil_i32(max_y))
}

/// Turns the flat display list and its recorded range groups into a nested
/// layer tree. Direct children are stably ordered by stacking level: negative
/// z-index first, normal flow/auto next, positive z-index last.
fn build_tree(flat: Vec<Item>, groups: &[GroupRec]) -> Vec<Item> {
    if groups.is_empty() {
        return flat;
    }
    let mut slots: Vec<Option<Item>> = flat.into_iter().map(Some).collect();
    let mut order: Vec<usize> = (0..groups.len()).filter(|&i| groups[i].start < groups[i].end).collect();
    order.sort_by_key(|&i| (groups[i].start, core::cmp::Reverse(groups[i].end)));
    // Parent of each group is the innermost range that strictly contains it.
    let mut stack: Vec<usize> = Vec::new();
    let mut children: Vec<Vec<usize>> = alloc::vec![Vec::new(); groups.len()];
    let mut roots: Vec<usize> = Vec::new();
    for &index in &order {
        while stack.last().is_some_and(|&parent| groups[parent].end <= groups[index].start) {
            stack.pop();
        }
        match stack.last() {
            Some(&parent) => children[parent].push(index),
            None => roots.push(index),
        }
        stack.push(index);
    }
    let mut cursor = 0usize;
    let total = slots.len();
    let mut out = build_range(&mut slots, groups, &children, &roots, &mut cursor, total);
    out.shrink_to_fit();
    out
}

fn build_range(
    slots: &mut [Option<Item>],
    groups: &[GroupRec],
    children: &[Vec<usize>],
    direct: &[usize],
    cursor: &mut usize,
    end: usize,
) -> Vec<Item> {
    let mut units: Vec<(u8, i32, usize, Vec<Item>)> = Vec::new();
    let mut sequence = 0usize;
    let mut child_at = 0usize;
    while *cursor < end {
        if child_at < direct.len() && groups[direct[child_at]].start == *cursor {
            let index = direct[child_at];
            let rec = &groups[index];
            let start = rec.start;
            let stop = rec.end.min(end);
            *cursor = start;
            let mut kids = build_range(slots, groups, children, &children[index], cursor, stop);
            let bounds = union_all(&kids);
            let visual = transformed_bounds(bounds, rec.transform, rec.origin);
            let has_animated = rec.animated || kids.iter().any(item_has_animated);
            kids.shrink_to_fit();
            let layer = Item::Group {
                bounds,
                visual,
                transform: rec.transform,
                origin: rec.origin,
                opacity: rec.opacity,
                fixed: rec.fixed,
                node: rec.node,
                animated: rec.animated,
                has_animated,
                border_box: rec.border_box,
                children: kids,
            };
            units.push((
                if rec.z < 0 {
                    0
                } else if rec.z > 0 || rec.fixed {
                    // A fixed layer is painted over normal flow even with
                    // `z-index: auto`, matching the CSS painting order. Without
                    // this, a fixed badge is hidden by later in-flow content.
                    2
                } else {
                    1
                },
                rec.z,
                sequence,
                alloc::vec![layer],
            ));
            sequence += 1;
            child_at += 1;
            continue;
        }
        let stop = direct.get(child_at).map_or(end, |&index| groups[index].start.min(end)).max(*cursor + 1);
        let mut run = Vec::new();
        while *cursor < stop.min(end) {
            if let Some(item) = slots.get_mut(*cursor).and_then(Option::take) {
                // Clip markers are barriers: stacking must not move a box
                // across an `overflow` boundary that contains it.
                if matches!(item, Item::ClipStart { .. } | Item::ClipEnd) {
                    if !run.is_empty() {
                        units.push((1, 0, sequence, core::mem::take(&mut run)));
                        sequence += 1;
                    }
                    units.push((1, 0, sequence, alloc::vec![item]));
                    sequence += 1;
                } else {
                    run.push(item);
                }
            }
            *cursor += 1;
        }
        if !run.is_empty() {
            units.push((1, 0, sequence, run));
            sequence += 1;
        }
    }
    // Sort within each clip region, then emit the barrier itself in place.
    let mut out = Vec::new();
    let mut segment: Vec<(u8, i32, usize, Vec<Item>)> = Vec::new();
    let flush = |segment: &mut Vec<(u8, i32, usize, Vec<Item>)>, out: &mut Vec<Item>| {
        segment.sort_by_key(|(class, z, seq, _)| (*class, *z, *seq));
        for (_, _, _, items) in segment.drain(..) {
            out.extend(items);
        }
    };
    for unit in units {
        if matches!(unit.3.first(), Some(Item::ClipStart { .. } | Item::ClipEnd)) {
            flush(&mut segment, &mut out);
            out.extend(unit.3);
        } else {
            segment.push(unit);
        }
    }
    flush(&mut segment, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::browser::css::{compute_styles, parse_stylesheet};
    use crate::apps::browser::html::parse;

    fn lay(source: &str, width: i32) -> Layout {
        let doc = parse(source);
        let sheets: Vec<_> = doc.style_sheets().iter().map(|s| parse_stylesheet(s, width as f32)).collect();
        let styles = compute_styles(&doc, &sheets, width as f32);
        layout(&doc, &styles, width, 800)
    }

    #[test]
    fn generated_content_boxes_take_their_declared_size() {
        let mut doc = parse("<body style='margin:0'><div data-probe=c class=clear>x</div><div data-probe=empty class=icon></div></body>");
        let sheet = parse_stylesheet(
            ".clear::after{content:\"\";display:block;height:30px;background:#ff0000}\
             .icon::before{content:\"\";display:block;width:24px;height:18px;background:#0000ff}",
            320.0,
        );
        crate::apps::browser::css::generate_pseudo_elements(&mut doc, core::slice::from_ref(&sheet));
        let styles = compute_styles(&doc, core::slice::from_ref(&sheet), 320.0);
        let page = layout(&doc, &styles, 320, 400);
        let probe = |name: &str| page.probes.iter().find(|(n, _)| n == name).map(|(_, r)| *r).unwrap_or_else(|| panic!("{name}"));
        let after = probe("c-after");
        assert_eq!(after.h, 30, "content:\"\" still takes its declared height");
        assert!(after.w >= 300, "a block pseudo fills the content width: {after:?}");
        let clear = probe("c");
        assert!(clear.h >= after.h + 15, "the empty box grows its parent: {clear:?}");
        let before = probe("empty-before");
        assert_eq!((before.w, before.h), (24, 18), "the ::before box takes its declared size");
        let icon = probe("empty");
        assert!(icon.h >= 18, "an empty element with a sized ::before grows: {icon:?}");
    }

    #[test]
    fn background_images_keep_their_fit_and_resolve_against_the_page() {
        let source = "<body style='margin:0'><div data-probe=bg style='width:120px;height:80px;background-image:url(/hero.jpg);background-size:cover;background-position:center'></div></body>";
        let doc = parse(source);
        let sheets: Vec<_> = doc.style_sheets().iter().map(|s| parse_stylesheet(s, 320.0)).collect();
        let styles = compute_styles(&doc, &sheets, 320.0);
        let base = Url::parse("https://example.com/page").expect("base url");
        let page = layout_with_base(&doc, &styles, 320, 240, Some(&base));
        let (rect, src, size, position) = page
            .items
            .iter()
            .find_map(|item| match item {
                Item::BackgroundImage { rect, src, size, position, .. } => Some((*rect, src.clone(), *size, *position)),
                _ => None,
            })
            .expect("background image item");
        assert_eq!(src, "https://example.com/hero.jpg");
        assert_eq!(size, BackgroundSize::Cover);
        assert_eq!(position, [50.0, 50.0]);
        assert_eq!((rect.w, rect.h), (120, 80));
    }

    #[test]
    fn image_sources_are_absolute_keys_in_the_display_list() {
        let source = "<body style='margin:0'><img src='pics/a.png' width=20 height=10></body>";
        let doc = parse(source);
        let sheets: Vec<_> = doc.style_sheets().iter().map(|s| parse_stylesheet(s, 320.0)).collect();
        let styles = compute_styles(&doc, &sheets, 320.0);
        let base = Url::parse("https://example.com/dir/page.html").expect("base url");
        let page = layout_with_base(&doc, &styles, 320, 240, Some(&base));
        let src = page
            .items
            .iter()
            .find_map(|item| if let Item::Image { src, .. } = item { Some(src.clone()) } else { None })
            .expect("image item");
        assert_eq!(src, "https://example.com/dir/pics/a.png");
    }

    fn texts(layout: &Layout) -> Vec<(i32, i32, String)> {
        layout
            .items
            .iter()
            .filter_map(|i| if let Item::Text { x, y, text, .. } = i { Some((*x, *y, text.clone())) } else { None })
            .collect()
    }

    #[test]
    fn paragraphs_stack_and_wrap() {
        let narrow = lay("<p>one two three four five six seven eight nine ten eleven twelve</p>", 120);
        let lines = texts(&narrow);
        assert!(lines.len() > 1, "text must wrap: {lines:?}");
        assert!(lines.windows(2).all(|w| w[1].1 > w[0].1), "each line is lower than the one before");
        let wide = lay("<p>one two three</p><p>four</p>", 800);
        let t = texts(&wide);
        assert_eq!(t.len(), 2);
        assert!(t[1].1 > t[0].1);
        assert!(wide.height > t[1].1);
    }

    #[test]
    fn headings_are_larger_and_links_are_recorded() {
        let page = lay("<h1>Big</h1><p>go <a href='/x'>here now</a>!</p>", 400);
        let sizes: Vec<u32> =
            page.items.iter().filter_map(|i| if let Item::Text { face, .. } = i { Some(face.px) } else { None }).collect();
        assert!(sizes[0] > sizes[1], "h1 uses a larger face: {sizes:?}");
        assert_eq!(page.links.len(), 1);
        assert_eq!(page.links[0].href, "/x");
        assert!(page.links[0].rect.w > 20);
    }

    #[test]
    fn centring_and_margins() {
        let page = lay("<div style='width:200px; margin: 0 auto; background: #ff0000'>x</div>", 600);
        let rect = page.items.iter().find_map(|i| if let Item::Rect { rect, .. } = i { Some(*rect) } else { None }).expect("background");
        assert_eq!(rect.w, 200);
        assert_eq!(rect.x, 200);
        let text_page = lay("<p style='text-align:center'>hi</p>", 400);
        assert!(texts(&text_page)[0].0 > 150);
    }

    #[test]
    fn block_canvas_is_a_replaced_atom_with_its_css_size() {
        let page = lay(
            "<body style='margin:0'><canvas data-probe=csolid width=140 height=50 style='display:block;margin:5px 8px'></canvas></body>",
            300,
        );
        let rect = page.probes.iter().find(|(name, _)| name == "csolid").expect("canvas probe").1;
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (8, 5, 140, 50), "canvas keeps its attribute size: {rect:?}");
        assert!(
            page.items.iter().any(|item| matches!(item, Item::Canvas { rect, .. } if rect.w == 140 && rect.h == 50)),
            "a block canvas must emit a canvas paint item, not disappear from layout"
        );
    }

    #[test]
    fn media_elements_are_replaced_atoms_with_their_boxes() {
        let page = lay(
            "<body style='margin:0'><video data-probe=v width=200 height=100 style='display:block'></video><audio data-probe=a style='display:block'></audio></body>",
            400,
        );
        let video = page.probes.iter().find(|(name, _)| name == "v").expect("video probe").1;
        assert_eq!((video.x, video.y, video.w, video.h), (0, 0, 200, 100), "video keeps its attribute size");
        let audio = page.probes.iter().find(|(name, _)| name == "a").expect("audio probe").1;
        assert_eq!((audio.x, audio.y, audio.w, audio.h), (0, 100, 300, 32), "audio has its control bar height");
        assert!(page.items.iter().any(|item| matches!(item, Item::Media { video: true, .. })));
        assert!(page.items.iter().any(|item| matches!(item, Item::Media { video: false, .. })));
    }

    #[test]
    fn flex_row_distributes_space() {
        let page = lay(
            "<body style='margin:0'><div style='display:flex; justify-content: space-between'><div style='width:50px;background:#f00'>a</div><div style='width:50px;background:#0f0'>b</div></div></body>",
            300,
        );
        let rects: Vec<Rect> = page.items.iter().filter_map(|i| if let Item::Rect { rect, .. } = i { Some(*rect) } else { None }).collect();
        assert_eq!(rects.len(), 2);
        assert_eq!(rects[0].x, 0);
        assert_eq!(rects[1].right(), 300);
        let grow = lay(
            "<body style='margin:0'><div style='display:flex'><div style='flex:1;background:#f00'>a</div><div style='flex:2;background:#0f0'>b</div></div></body>",
            300,
        );
        let g: Vec<Rect> = grow.items.iter().filter_map(|i| if let Item::Rect { rect, .. } = i { Some(*rect) } else { None }).collect();
        assert!(g[1].w > g[0].w && (g[0].w + g[1].w) >= 298, "grow factors split the row: {g:?}");
    }

    #[test]
    fn grid_columns() {
        let page = lay(
            "<div style='display:grid; grid-template-columns: 1fr 1fr 1fr; gap: 10px'><div style='background:#f00'>a</div><div style='background:#0f0'>b</div><div style='background:#00f'>c</div><div style='background:#ff0'>d</div></div>",
            320,
        );
        let r: Vec<Rect> = page.items.iter().filter_map(|i| if let Item::Rect { rect, .. } = i { Some(*rect) } else { None }).collect();
        assert_eq!(r.len(), 4);
        assert_eq!(r[0].y, r[1].y);
        assert!(r[3].y > r[0].y, "fourth item wraps to a second row");
        assert_eq!(r[0].w, r[1].w);
    }

    #[test]
    fn tables_lists_and_forms() {
        let page = lay(
            "<table border=1><tr><td>a</td><td>bb</td></tr><tr><td>c</td><td>d</td></tr></table><ol><li>x<li>y</ol><form><input name=q><input type=submit value=Go></form>",
            400,
        );
        let t = texts(&page);
        let a = t.iter().find(|(_, _, s)| s == "a").expect("a");
        let c = t.iter().find(|(_, _, s)| s == "c").expect("c");
        assert!(c.1 > a.1);
        assert!(t.iter().any(|(_, _, s)| s == "1.") && t.iter().any(|(_, _, s)| s == "2."));
        let fields = page.items.iter().filter(|i| matches!(i, Item::Field { .. })).count();
        assert_eq!(fields, 2);
    }

    #[test]
    fn media_queries_change_the_layout() {
        let source = "<style>div{background:#f00;height:10px} @media (max-width: 500px){ div{height:50px} }</style><div></div>";
        let narrow = lay(source, 400);
        let wide = lay(source, 900);
        assert!(narrow.height > wide.height + 30, "narrow {} wide {}", narrow.height, wide.height);
    }

    #[test]
    fn flex_wrap_places_lines_and_alignment() {
        let page = lay(
            "<body style='margin:0'><div style='display:flex;flex-wrap:wrap;width:210px;height:200px;gap:10px;align-content:space-between;align-items:flex-start'>\
             <div id=a style='flex:1 1 90px;height:30px;background:#f00'></div>\
             <div id=b style='flex:1 1 90px;height:30px;background:#0f0'></div>\
             <div id=c style='flex:1 1 90px;height:30px;background:#00f'></div>\
             <div id=d style='flex:1 1 90px;height:30px;background:#ff0'></div></div></body>",
            300,
        );
        let rects: Vec<Rect> =
            page.items.iter().filter_map(|item| if let Item::Rect { rect, .. } = item { Some(*rect) } else { None }).collect();
        assert_eq!(rects.len(), 4, "four flex items: {rects:?}");
        assert_eq!(rects[0].y, rects[1].y, "first line shares a top: {rects:?}");
        assert!(rects[2].y > rects[0].y + 20, "third item wraps: {rects:?}");
        assert_eq!(rects[0].x, 0);
        assert!(rects[1].x >= 95, "second item follows the gap: {rects:?}");
        assert_eq!(rects[2].x, 0);
        assert!(rects[2].y >= 160, "space-between pushes the second line down: {rects:?}");
        assert!(rects[3].x >= 95 && rects[3].y == rects[2].y, "fourth item stays on the second line: {rects:?}");
        assert!(rects.iter().all(|r| (r.w - 100).abs() <= 3), "line grow shares free space: {rects:?}");
    }

    #[test]
    fn flex_basis_and_shrink_apply_per_line() {
        let page = lay(
            "<body style='margin:0'><div style='display:flex;width:170px;gap:10px'>\
             <div style='flex:1 1 100px;height:20px;background:#f00'></div>\
             <div style='flex:1 1 100px;height:20px;background:#0f0'></div></div></body>",
            300,
        );
        let rects: Vec<Rect> =
            page.items.iter().filter_map(|item| if let Item::Rect { rect, .. } = item { Some(*rect) } else { None }).collect();
        assert_eq!(rects.len(), 2);
        assert!(rects.iter().all(|r| (r.w - 80).abs() <= 2), "basis 100 shrinks to 80 each: {rects:?}");
        assert!(rects[1].right() <= 170, "shrunk items fit the line: {rects:?}");
    }

    #[test]
    fn positioned_boxes_use_offsets_and_stacking() {
        let page = lay(
            "<body style='margin:0'><div style='position:relative;width:200px;height:120px;background:#eee'>\
             <div id=rel data-probe=rel style='position:relative;left:20px;top:10px;width:60px;height:20px;background:#00bcd4'></div>\
             <div id=abs data-probe=abs style='position:absolute;left:40px;top:30px;width:50px;height:30px;background:#ff9800'></div>\
             <div id=top style='position:absolute;left:55px;top:35px;width:20px;height:20px;background:#e91e63;z-index:2'></div>\
             <div id=low style='position:absolute;left:50px;top:32px;width:30px;height:30px;background:#3f51b5;z-index:1'></div>\
             </div><div id=fixed data-probe=fixed style='position:fixed;right:10px;bottom:10px;width:30px;height:30px;background:#4caf50'></div></body>",
            300,
        );
        let probe = |name: &str| page.probes.iter().find(|(n, _)| n == name).map(|(_, r)| *r).expect(name);
        assert_eq!(probe("rel").x, 20);
        assert_eq!(probe("rel").y, 10);
        assert_eq!(probe("abs").x, 40);
        assert_eq!(probe("fixed").x, 260);
        assert_eq!(probe("fixed").y, 760);
        // z-index 2 must paint after z-index 1 even though it appears earlier.
        let mut order = Vec::new();
        fn walk(items: &[Item], order: &mut Vec<Color>) {
            for item in items {
                match item {
                    Item::Group { children, .. } => walk(children, order),
                    Item::Rect { fill: Fill::Solid(color), .. } => order.push(*color),
                    _ => {}
                }
            }
        }
        walk(&page.items, &mut order);
        let pink = order.iter().position(|c| *c == Color::hex(0xe91e63)).expect("pink");
        let blue = order.iter().position(|c| *c == Color::hex(0x3f51b5)).expect("blue");
        assert!(pink > blue, "higher z-index paints later: {order:?}");
    }

    #[test]
    fn custom_properties_drive_lengths_into_geometry() {
        let page = lay(
            "<html><body style='margin:0; --w:120px; --ml:17px; --h:24px'>\
             <div data-probe=box style='width:var(--w); margin-left:var(--ml); height:var(--h); background:#123456'></div>\
             </body></html>",
            320,
        );
        let rect = page.probes.iter().find(|(name, _)| name == "box").expect("probe").1;
        assert_eq!(rect.x, 17, "inherited var() margin reaches block layout");
        assert_eq!(rect.w, 120, "inherited var() width reaches block layout");
        assert_eq!(rect.h, 24, "inherited var() height reaches block layout");
    }

    #[test]
    fn transforms_change_visual_geometry() {
        let page = lay(
            "<body style='margin:0'><div style='width:100px;height:50px;transform:translate(20px,10px) scale(2);transform-origin:50% 50%;background:#f00'></div></body>",
            400,
        );
        let group = page
            .items
            .iter()
            .find_map(|item| if let Item::Group { visual, .. } = item { Some(*visual) } else { None })
            .expect("transform layer");
        assert_eq!(group.w, 200);
        assert_eq!(group.h, 100);
        assert_eq!(group.x, -30);
        assert_eq!(group.y, -15);
        let rotated = lay("<div style='width:100px;height:50px;transform:rotate(90deg);background:#00f'></div>", 400);
        let visual = rotated
            .items
            .iter()
            .find_map(|item| if let Item::Group { visual, .. } = item { Some(*visual) } else { None })
            .expect("rotation layer");
        assert!(visual.w <= 52 && visual.h >= 98, "90 degree rotation swaps the box: {visual:?}");
    }

    #[test]
    fn advanced_paint_items_are_emitted() {
        let page = lay(
            "<body style='margin:0'><div style='width:80px;height:40px;border-radius:12px;box-shadow:8px 8px 4px #000;background:linear-gradient(90deg,#f00,#00f)'></div>\
             <div style='width:40px;height:40px;opacity:.5;background:#0f0'></div></body>",
            300,
        );
        assert!(page.items.iter().any(|item| matches!(item, Item::Shadow { .. })));
        assert!(page.items.iter().any(|item| matches!(item, Item::Rect { fill: Fill::Gradient(_), radius, .. } if radius[0] == 12)));
        assert!(page.items.iter().any(|item| matches!(item, Item::Group { opacity, .. } if (*opacity - 0.5).abs() < 0.01)));
    }

    #[test]
    fn grid_rows_overlap_explicitly_placed_items() {
        let page = lay(
            "<body style='margin:0'><div style='display:grid;grid-template-rows:minmax(0,1fr);height:200px;width:300px'>\
             <div data-probe=back style='grid-area:1/1;background:#eeeeee'></div>\
             <div data-probe=front style='grid-area:1/1;width:100px;height:40px;background:#ff0000'></div>\
             </div></body>",
            300,
        );
        let probe = |name: &str| page.probes.iter().find(|(n, _)| n == name).map(|(_, r)| *r).expect(name);
        let (back, front) = (probe("back"), probe("front"));
        assert_eq!((back.x, back.y), (0, 0), "the first child fills row one, column one");
        assert_eq!(back.h, 200, "a 1fr row takes the definite container height");
        assert_eq!((front.x, front.y), (0, 0), "grid-area:1/1 places the second child in the same cell");
    }

    #[test]
    fn justify_items_centres_a_grid_item() {
        let page = lay(
            "<body style='margin:0'><div style='display:grid;grid-template-columns:1fr;justify-items:center;width:300px'>\
             <div data-probe=box style='width:80px;height:20px;background:#00c853'></div>\
             </div></body>",
            300,
        );
        let rect = page.probes.iter().find(|(name, _)| name == "box").expect("probe").1;
        assert_eq!(rect.x, 110, "justify-items:center puts the 80 px item in the middle of 300 px");
        assert_eq!(rect.w, 80, "centring keeps the declared width");
    }

    #[test]
    fn flex_percentage_basis_and_column_justify_reach_layout() {
        let page = lay(
            "<body style='margin:0'>\
             <div style='display:flex;width:300px'><textarea data-probe=q rows=1 style='flex:100%'></textarea></div>\
             <div style='display:flex;flex-direction:column;justify-content:flex-end;height:200px'>\
               <div data-probe=end style='width:10px;height:10px;background:#0000ff'></div></div></body>",
            300,
        );
        let probe = |name: &str| page.probes.iter().find(|(n, _)| n == name).map(|(_, r)| *r).expect(name);
        let field = probe("q");
        assert!(field.w >= 280, "flex:100% gives the search field the row width: {field:?}");
        let end = probe("end");
        assert_eq!(end.y, 190, "justify-content:flex-end pushes the item to the bottom: {end:?}");
    }

    #[test]
    fn min_height_pads_a_short_box() {
        let page = lay(
            "<body style='margin:0'><div data-probe=bar style='display:flex;min-height:50px;width:100px'><span>x</span></div></body>",
            300,
        );
        let bar = page.probes.iter().find(|(name, _)| name == "bar").expect("probe").1;
        assert_eq!(bar.h, 50, "min-height:50px raises a one-line flex bar");
    }

    /// An animation frame paints only the roots that contain the animated
    /// layer. On a page with thousands of static cards the full-list walk was
    /// several milliseconds per frame; the index must find the one layer.
    #[test]
    fn a_large_page_indexes_the_animated_root() {
        let mut source = String::from("<html><body style='margin:0'>");
        for index in 0..1200 {
            source.push_str(&alloc::format!("<div style='height:8px'>row {index}</div>"));
        }
        source.push_str(
            "<div style='position:fixed;left:4px;top:4px;width:40px;height:20px;background:#f00;\
             animation:pulse 700ms infinite alternate'><span>live</span></div>\
             <style>@keyframes pulse{from{transform:translateY(0);opacity:.5}to{transform:translateY(18px);opacity:1}}</style>\
             </body></html>",
        );
        let page = lay(&source, 300);
        assert!(page.items.len() > 1000, "the static list stays in the layout: {}", page.items.len());
        assert_eq!(page.animated_roots.len(), 1, "one root contains the animation: {:?}", page.animated_roots);
        let root = page.animated_roots[0];
        assert!(root < page.items.len());
        assert!(item_has_animated(&page.items[root]), "the indexed item is the animated root");
    }

    /// A right-aligned pill often sets a `min-width` larger than its text.
    /// The flex item must reserve that width, or the pill grows past the
    /// container and the viewport.
    #[test]
    fn a_right_aligned_pill_keeps_its_min_width_inside_the_container() {
        let page = lay(
            "<body style='margin:0'><div style='display:flex;justify-content:flex-end;width:300px'>\
             <a style='display:inline-block;background:#0b57d0;color:#fff;min-width:85px;padding:10px 12px'>Sign in</a></div></body>",
            300,
        );
        let pill = page
            .items
            .iter()
            .find_map(|item| match item {
                Item::Rect { rect, fill: Fill::Solid(color), .. } if color.b() > 150 => Some(*rect),
                _ => None,
            })
            .expect("the pill paints");
        assert_eq!(pill.right(), 300, "the pill sits on the container's right content edge: {pill:?}");
        assert!(pill.w >= 109, "the pill keeps its min-width and padding: {pill:?}");
    }

    /// The saved Google home document declares `<style>` blocks inside its
    /// body, including inside buttons. Their CSS text is not content: it must
    /// not paint and must not decide a control's intrinsic width. Before this
    /// was fixed, one search button measured 19,883 px and pushed the page
    /// 20,000 px wide.
    #[test]
    fn google_home_keeps_stylesheet_text_out_of_layout() {
        let source = include_str!("../../../../tests/fixtures/browser/google-home.html");
        let doc = parse(source);
        let sheets: Vec<_> = doc.style_sheets().iter().map(|s| parse_stylesheet(s, 968.0)).collect();
        let styles = compute_styles(&doc, &sheets, 968.0);
        let page = layout(&doc, &styles, 968, 640);
        let mut texts = Vec::new();
        fn walk(items: &[Item], texts: &mut Vec<String>) {
            for item in items {
                match item {
                    Item::Group { children, .. } => walk(children, texts),
                    Item::Text { text, .. } => texts.push(text.clone()),
                    _ => {}
                }
            }
        }
        walk(&page.items, &mut texts);
        // The apps-grid SVG declares only `viewbox="0 0 24 24"`; its CSS size
        // arrives from a stylesheet this saved copy does not have. The engine
        // must use the viewBox size, not the 300x150 replaced default that
        // painted clipped fragments at the right edge.
        let mut icon = None;
        let mut pill = None;
        for item in &page.items {
            match item {
                Item::Svg { rect, .. } => icon = Some(*rect),
                Item::Rect { rect, fill: Fill::Solid(color), .. } if color.b() > 150 && color.r() < 30 => pill = Some(*rect),
                _ => {}
            }
        }
        let icon = icon.expect("the apps-grid icon paints");
        assert_eq!((icon.w, icon.h), (24, 24), "a viewBox-only icon uses its coordinate size: {icon:?}");
        let pill = pill.expect("the Sign in pill paints");
        assert!(pill.right() <= 968, "the right-aligned pill stays inside the viewport: {pill:?}");
        assert!(texts.iter().any(|t| t == "Sign in"), "the header text paints: {texts:?}");
        assert!(!texts.iter().any(|t| t.contains('{') || t.contains("display:")), "stylesheet text never becomes page text: {texts:?}");
        let button = page
            .hits
            .iter()
            .find(|(_, node)| doc.attr(*node, "class") == Some("plR5qb"))
            .map(|(rect, _)| *rect)
            .expect("the AI Mode button");
        assert!(button.w < 200, "a control sizes to its label, not its inline stylesheet: {button:?}");
        assert!(page.height < 900, "the page height stays the document height: {}", page.height);
        for (rect, node) in &page.hits {
            if doc.tag(*node).is_some_and(|tag| tag != "html" && tag != "body") {
                assert!(rect.w <= 968, "no element is wider than the viewport: {:?} {:?}", doc.tag(*node), rect);
            }
        }
    }

    #[test]
    fn hostile_input_is_bounded() {
        let deep = "<div>".repeat(300) + "x";
        let _ = lay(&deep, 300);
        let wide = String::from("<span>") + &"word ".repeat(20_000) + "</span>";
        let page = lay(&wide, 300);
        assert!(page.items.len() <= MAX_ITEMS + 2000);
    }
}
