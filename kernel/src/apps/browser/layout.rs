//! Layout: turns a styled document into a flat display list. Block flow with
//! margin collapsing between siblings, inline formatting with line breaking,
//! shrink-to-fit inline blocks, flexbox rows and columns, simple grids and
//! tables.

use alloc::string::String;
use alloc::vec::Vec;

use tiger_gfx::color::Color;
use tiger_gfx::font::FontFace;
use tiger_gfx::fonts::{
    INTER_REGULAR_11, INTER_REGULAR_12, INTER_REGULAR_13, INTER_REGULAR_14, INTER_REGULAR_16, INTER_REGULAR_20, INTER_REGULAR_28,
    INTER_SEMIBOLD_12, INTER_SEMIBOLD_13, INTER_SEMIBOLD_14, INTER_SEMIBOLD_16, INTER_SEMIBOLD_20, INTER_SEMIBOLD_28, INTER_SEMIBOLD_40,
    INTER_SEMIBOLD_56, MONO_BOLD_13, MONO_REGULAR_12, MONO_REGULAR_13, MONO_REGULAR_14, MONO_REGULAR_16,
};
use tiger_gfx::geom::Rect;

use super::css::{Cross, Display, Justify, Len, Style, TextAlign, Track};
use super::html::{Document, NodeKind};

const MAX_ITEMS: usize = 150_000;
const MAX_DEPTH: usize = 60;

#[derive(Clone, Debug)]
pub enum Item {
    Rect {
        rect: Rect,
        color: Color,
    },
    /// Four borders around `rect`: top, right, bottom, left widths.
    Frame {
        rect: Rect,
        widths: [i32; 4],
        color: Color,
    },
    Text {
        x: i32,
        y: i32,
        text: String,
        face: &'static FontFace,
        color: Color,
        underline: bool,
    },
    /// A replaced image: its box, resolved source URL and alternative text.
    Image {
        rect: Rect,
        src: String,
        alt: String,
    },
    /// A form control; the painter draws it from the node and its state.
    Field {
        rect: Rect,
        node: usize,
    },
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

#[derive(Clone, Copy)]
struct Mark {
    items: usize,
    links: usize,
}

struct BoxInfo {
    height: i32,
    background: Option<usize>,
    frame: Option<usize>,
    mark: Mark,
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
}

/// Lays out `doc` for a viewport of `width` pixels.
pub fn layout(doc: &Document, styles: &[Style], width: i32) -> Layout {
    let mut cx = Ctx { doc, styles, out: Layout::default(), hrefs: Vec::new(), depth: 0 };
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
    cx.out
}

impl<'a> Ctx<'a> {
    fn mark(&self) -> Mark {
        Mark { items: self.out.items.len(), links: self.out.links.len() }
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
        matches!(self.doc.tag(node), Some("img" | "input" | "button" | "select" | "textarea"))
    }

    // ------------------------------------------------------------ box model

    /// Lays out `node` as a block-level box whose margin box starts at `(x, y)` and
    /// is at most `avail` wide. The caller handles vertical margins.
    fn layout_box(&mut self, node: usize, x: i32, y: i32, avail: i32, opts: BoxOpts) -> BoxInfo {
        let styles = self.styles;
        let style = &styles[node];
        let mark = self.mark();
        let (ml, mr) = (round(style.margin[3]), round(style.margin[1]));
        let (pt, pr, pb, pl) = (round(style.padding[0]), round(style.padding[1]), round(style.padding[2]), round(style.padding[3]));
        let (bt, br, bb, bl) = (round(style.border_w[0]), round(style.border_w[1]), round(style.border_w[2]), round(style.border_w[3]));
        let extras = pl + pr + bl + br;
        let resolve = |len: Len| -> Option<i32> {
            match len {
                Len::Px(p) => Some(round(p)),
                Len::Percent(p) => Some(round(avail as f32 * p / 100.0)),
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
        let background = style.background.map(|color| self.push(Item::Rect { rect: Rect::new(bx, y, border_w, 0), color }));
        let has_frame = bt + br + bb + bl > 0;
        let frame = has_frame
            .then(|| self.push(Item::Frame { rect: Rect::new(bx, y, border_w, 0), widths: [bt, br, bb, bl], color: style.border_color }));
        if let Some(id) = self.doc.attr(node, "id") {
            self.out.anchors.push((String::from(id), y));
        }
        let content_y = y + bt + pt;
        let content_h = if self.depth >= MAX_DEPTH || self.full() {
            0
        } else {
            self.depth += 1;
            let h = match style.display {
                Display::Flex => self.layout_flex(node, content_x, content_y, content_w),
                Display::Grid => self.layout_grid(node, content_x, content_y, content_w),
                Display::Table => self.layout_table(node, content_x, content_y, content_w),
                Display::ListItem => self.layout_list_item(node, content_x, content_y, content_w),
                _ => self.flow_children(node, content_x, content_y, content_w),
            };
            self.depth -= 1;
            h
        };
        let content_h = match resolve_height(style.height) {
            Some(h) => h,
            None => content_h,
        };
        let height = content_h + pt + pb + bt + bb;
        let info = BoxInfo { height, background, frame, mark };
        self.restretch(&info, bx, border_w, height);
        info
    }

    fn restretch(&mut self, info: &BoxInfo, bx: i32, width: i32, height: i32) {
        if let Some(i) = info.background {
            if let Item::Rect { rect, .. } = &mut self.out.items[i] {
                rect.x = bx;
                rect.w = width;
                rect.h = height;
            }
        }
        if let Some(i) = info.frame {
            if let Item::Frame { rect, .. } = &mut self.out.items[i] {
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
        for index in [info.background, info.frame].into_iter().flatten() {
            match &mut self.out.items[index] {
                Item::Rect { rect, .. } | Item::Frame { rect, .. } => rect.h = height,
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------- block flow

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
                    let centered = if styles[child].margin_auto { TextAlign::Center } else { align };
                    let (h, _) = self.layout_inline(&[child], x, cy + pending, w, centered);
                    cy += pending + h;
                    pending = round(styles[child].margin[2]);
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
                    "img" | "input" | "button" | "select" | "textarea" => {
                        if tag == "input" && matches!(doc.attr(node, "type"), Some("hidden")) {
                            return;
                        }
                        let (w, h) = self.atom_size(node);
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
                let children = doc.nodes[node].children.clone();
                for child in children {
                    self.collect(child, link, toks, avail);
                }
            }
        }
    }

    fn atom_size(&self, node: usize) -> (i32, i32) {
        let doc = self.doc;
        let style = &self.styles[node];
        let attr_px = |name: &str| doc.attr(node, name).and_then(|v| v.trim_end_matches("px").parse::<i32>().ok());
        let css = |len: Len| if let Len::Px(p) = len { Some(round(p)) } else { None };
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
                let label = self.doc.text_content(node);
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
                    out.push(self.doc.text_content(c).split_whitespace().collect::<Vec<_>>().join(" "));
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
                    if let Some(bg) = st.background.filter(|_| st.display == Display::Inline) {
                        cx_ctx.push(Item::Rect { rect: Rect::new(rx, top, rw, face.line_height), color: bg });
                    }
                    if !st.hidden {
                        cx_ctx.push(Item::Text { x: rx, y: top, text, face, color: st.color, underline: st.underline });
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
                            let src = String::from(cx_ctx.doc.attr(node, "src").unwrap_or(""));
                            cx_ctx.push(Item::Image { rect: Rect::new(px, top, aw, ah), src, alt });
                        } else {
                            cx_ctx.push(Item::Field { rect: Rect::new(px, top, aw, ah), node });
                        }
                        if let Some(l) = link {
                            let href = cx_ctx.hrefs[l].clone();
                            cx_ctx.out.links.push(Link { rect: Rect::new(px, top, aw, ah), href });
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
                if matches!(tag.as_str(), "img" | "input" | "button" | "select" | "textarea") {
                    return self.atom_size(node).0;
                }
                let extras = round(style.padding[1] + style.padding[3] + style.border_w[1] + style.border_w[3]);
                if let Len::Px(w) = style.width {
                    return round(w) + extras;
                }
                let children = &doc.nodes[node].children;
                let mut best = 0;
                let mut inline_sum = 0;
                for &child in children {
                    let cs = &self.styles[child];
                    let block = matches!(doc.nodes[child].kind, NodeKind::Element { .. })
                        && !matches!(cs.display, Display::Inline | Display::InlineBlock | Display::None)
                        && !matches!(doc.tag(child), Some("img" | "input" | "button" | "select" | "textarea"));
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
                content + extras
            }
        }
    }

    // ------------------------------------------------------------------ flex

    fn layout_flex(&mut self, node: usize, x: i32, y: i32, w: i32) -> i32 {
        let styles = self.styles;
        let style = &styles[node];
        let doc = self.doc;
        let items: Vec<usize> = doc.nodes[node]
            .children
            .iter()
            .copied()
            .filter(|&c| matches!(doc.nodes[c].kind, NodeKind::Element { .. }) && styles[c].display != Display::None)
            .collect();
        let gap = round(style.gap);
        if style.column {
            let mut cy = y;
            for (i, &item) in items.iter().enumerate() {
                if i > 0 {
                    cy += gap;
                }
                cy += round(styles[item].margin[0]);
                let info = self.layout_box(item, x, cy, w, BoxOpts::default());
                cy += info.height + round(styles[item].margin[2]);
            }
            return cy - y;
        }
        let basis_of = |cx: &Self, item: usize| -> i32 {
            let st = &styles[item];
            match st.width {
                Len::Px(p) => round(p) + round(st.padding[1] + st.padding[3] + st.border_w[1] + st.border_w[3]),
                Len::Percent(p) => round(w as f32 * p / 100.0),
                Len::Auto => cx.max_content(item),
            }
        };
        let margin_x = |item: usize| round(styles[item].margin[1] + styles[item].margin[3]);
        let mut sizes: Vec<i32> = items.iter().map(|&i| basis_of(self, i)).collect();
        let total_margin: i32 = items.iter().map(|&i| margin_x(i)).sum();
        let gaps = gap * items.len().saturating_sub(1) as i32;
        let used: i32 = sizes.iter().sum::<i32>() + total_margin + gaps;
        let free = w - used;
        let grow_total: f32 = items.iter().map(|&i| styles[i].grow).sum();
        let mut lead = 0;
        let mut between = 0;
        if free > 0 && grow_total > 0.0 {
            for (size, &item) in sizes.iter_mut().zip(&items) {
                *size += round(free as f32 * styles[item].grow / grow_total);
            }
        } else if free < 0 {
            let basis_total: i32 = sizes.iter().sum::<i32>().max(1);
            for size in sizes.iter_mut() {
                let cut = round((-free) as f32 * *size as f32 / basis_total as f32);
                *size = (*size - cut).max(8);
            }
        } else if free > 0 {
            match style.justify {
                Justify::Start => {}
                Justify::Center => lead = free / 2,
                Justify::End => lead = free,
                Justify::SpaceBetween => {
                    if items.len() > 1 {
                        between = free / (items.len() as i32 - 1);
                    }
                }
                Justify::SpaceAround => {
                    between = free / items.len().max(1) as i32;
                    lead = between / 2;
                }
            }
        }
        let mut px = x + lead;
        let mut row_h = 0;
        let mut placed: Vec<(BoxInfo, i32, usize)> = Vec::new();
        for (i, &item) in items.iter().enumerate() {
            let st = &styles[item];
            let top = round(st.margin[0]);
            let outer = sizes[i] + margin_x(item);
            let info = self.layout_box(item, px, y + top, outer, BoxOpts { border_width: Some(sizes[i]) });
            row_h = row_h.max(info.height + top + round(st.margin[2]));
            placed.push((info, top, item));
            px += outer + gap + between;
        }
        for (info, top, item) in &placed {
            let st = &styles[*item];
            let slack = row_h - info.height - top - round(st.margin[2]);
            match style.cross {
                Cross::Stretch => self.stretch(info, row_h - top - round(st.margin[2])),
                Cross::Center => self.shift_since(info.mark, 0, slack / 2),
                Cross::End => self.shift_since(info.mark, 0, slack),
                Cross::Start => {}
            }
        }
        row_h
    }

    // ------------------------------------------------------------------ grid

    fn layout_grid(&mut self, node: usize, x: i32, y: i32, w: i32) -> i32 {
        let styles = self.styles;
        let style = &styles[node];
        let doc = self.doc;
        let items: Vec<usize> = doc.nodes[node]
            .children
            .iter()
            .copied()
            .filter(|&c| matches!(doc.nodes[c].kind, NodeKind::Element { .. }) && styles[c].display != Display::None)
            .collect();
        let gap = round(style.gap);
        let mut tracks: Vec<Track> = style.columns.clone();
        if let Some(min) = style.auto_columns {
            let n = ((w + gap) / (round(min) + gap).max(1)).clamp(1, 24) as usize;
            tracks = alloc::vec![Track::Fr(1.0); n];
        }
        if tracks.is_empty() {
            tracks.push(Track::Fr(1.0));
        }
        let fixed: i32 = tracks
            .iter()
            .map(|t| match t {
                Track::Px(p) => round(*p),
                Track::Percent(p) => round(w as f32 * p / 100.0),
                _ => 0,
            })
            .sum();
        let fr_total: f32 = tracks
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
        let left = (w - fixed - gap * (tracks.len() as i32 - 1)).max(0);
        let widths: Vec<i32> = tracks
            .iter()
            .map(|t| match t {
                Track::Px(p) => round(*p),
                Track::Percent(p) => round(w as f32 * p / 100.0),
                Track::Fr(f) => round(left as f32 * f / fr_total.max(0.0001)),
                Track::Auto => round(left as f32 / fr_total.max(0.0001)),
            })
            .collect();
        let mut cy = y;
        for row in items.chunks(tracks.len()) {
            let mut row_h = 0;
            let mut px = x;
            let mut infos: Vec<(BoxInfo, i32)> = Vec::new();
            for (col, &item) in row.iter().enumerate() {
                let st = &styles[item];
                let outer = widths[col];
                let info = self.layout_box(
                    item,
                    px,
                    cy,
                    outer,
                    BoxOpts { border_width: Some((outer - round(st.margin[1] + st.margin[3])).max(0)) },
                );
                row_h = row_h.max(info.height);
                infos.push((info, outer));
                px += outer + gap;
            }
            for (info, _) in &infos {
                self.stretch(info, row_h);
            }
            cy += row_h + gap;
        }
        (cy - y - gap).max(0)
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
            let row_bg = styles[row].background.map(|color| self.push(Item::Rect { rect: Rect::new(x, cy, w, 0), color }));
            for (col, &cell) in cells.iter().enumerate() {
                let cw = widths[col.min(columns - 1)];
                let info = self.layout_box(cell, px, cy, cw, BoxOpts { border_width: Some(cw) });
                if table_border {
                    self.push(Item::Frame { rect: Rect::new(px, cy, cw, info.height), widths: [1; 4], color: Color::hex(0x888888) });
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
            self.push(Item::Text { x: x - width - 8, y, text: marker, face, color: style.color, underline: false });
        }
        self.flow_children(node, x, y, w)
    }
}

fn resolve_height(len: Len) -> Option<i32> {
    if let Len::Px(p) = len { Some(round(p)) } else { None }
}

fn shift_item(item: &mut Item, dx: i32, dy: i32) {
    match item {
        Item::Rect { rect, .. } | Item::Frame { rect, .. } | Item::Image { rect, .. } | Item::Field { rect, .. } => {
            *rect = rect.translate(dx, dy)
        }
        Item::Text { x, y, .. } => {
            *x += dx;
            *y += dy;
        }
    }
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
        layout(&doc, &styles, width)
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
    fn hostile_input_is_bounded() {
        let deep = "<div>".repeat(300) + "x";
        let _ = lay(&deep, 300);
        let wide = String::from("<span>") + &"word ".repeat(20_000) + "</span>";
        let page = lay(&wide, 300);
        assert!(page.items.len() <= MAX_ITEMS + 2000);
    }
}
