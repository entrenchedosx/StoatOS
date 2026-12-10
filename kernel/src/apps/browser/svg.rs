//! Inline SVG icons.
//!
//! This is a renderer for the static subset icons use: `<svg>` with a
//! `viewBox`, `<g>`, `<path>` (lines, cubics, quadratics and elliptical arcs),
//! `<rect>`, `<circle>`, `<ellipse>`, `<line>`, `<polyline>` and `<polygon>`,
//! presentation attributes for fill, stroke, stroke width, fill rule and
//! opacity, and `translate`/`scale`/`rotate`/`matrix` transforms. Shapes are
//! flattened to polygons in user space and rasterized with 2x2 coverage
//! sampling, so edges are anti-aliased without a full 2D library.
//!
//! Not supported: gradients/patterns/clip paths/masks/`<use>`, filters, text,
//! and SMIL/CSS animation of SVG attributes. Those elements are skipped rather
//! than painted as garbage.

use alloc::vec;
use alloc::vec::Vec;

use stoat_gfx::canvas::Canvas;
use stoat_gfx::color::Color;
use stoat_gfx::geom::Rect;

use super::css;
use super::html::{Document, NodeKind};

/// A parsed icon in its own user coordinate system.
#[derive(Clone, Debug)]
pub struct Drawing {
    pub view_box: Option<[f32; 4]>,
    pub preserve_aspect: bool,
    pub intrinsic: (f32, f32),
    pub shapes: Vec<Shape>,
}

#[derive(Clone, Debug)]
pub struct Shape {
    pub contours: Vec<Vec<(f32, f32)>>,
    pub fill: Option<Color>,
    pub stroke: Option<Color>,
    pub stroke_width: f32,
    pub round_caps: bool,
    pub even_odd: bool,
    pub opacity: f32,
}

#[derive(Clone, Copy, Debug)]
struct Paint {
    fill: Option<Color>,
    stroke: Option<Color>,
    stroke_width: f32,
    round_caps: bool,
    fill_opacity: f32,
    stroke_opacity: f32,
    opacity: f32,
}

impl Default for Paint {
    fn default() -> Self {
        Paint {
            fill: Some(Color::BLACK),
            stroke: None,
            stroke_width: 1.0,
            round_caps: false,
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
            opacity: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Affine {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Affine {
    const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    fn apply(self, p: (f32, f32)) -> (f32, f32) {
        (self.a * p.0 + self.c * p.1 + self.e, self.b * p.0 + self.d * p.1 + self.f)
    }

    /// `self` applied after `local`.
    fn combine(self, local: Affine) -> Affine {
        Affine {
            a: self.a * local.a + self.c * local.b,
            b: self.b * local.a + self.d * local.b,
            c: self.a * local.c + self.c * local.d,
            d: self.b * local.c + self.d * local.d,
            e: self.a * local.e + self.c * local.f + self.e,
            f: self.b * local.e + self.d * local.f + self.f,
        }
    }

    fn scale_factor(self) -> f32 {
        sqrtf((self.a * self.d - self.b * self.c).abs())
    }
}

/// Parses the `<svg>` node into a drawing. Never panics on malformed input;
/// unsupported children are skipped.
pub fn drawing(doc: &Document, node: usize, styles: &[css::Style]) -> Drawing {
    let current = styles.get(node).map_or(Color::BLACK, |style| style.color);
    let mut out = Drawing {
        view_box: parse_view_box(doc.attr(node, "viewbox")),
        preserve_aspect: !doc.attr(node, "preserveaspectratio").is_some_and(|v| v.eq_ignore_ascii_case("none")),
        intrinsic: (300.0, 150.0),
        shapes: Vec::new(),
    };
    if let Some(vb) = out.view_box {
        out.intrinsic = (vb[2].max(0.1), vb[3].max(0.1));
    }
    let paint = Paint::default();
    walk(doc, node, current, paint, Affine::IDENTITY, &mut out, 0);
    out
}

fn walk(doc: &Document, node: usize, current: Color, inherited: Paint, transform: Affine, out: &mut Drawing, depth: usize) {
    if depth > 16 || out.shapes.len() >= 512 {
        return;
    }
    let Some(tag) = doc.tag(node) else { return };
    let mut paint = inherited;
    apply_presentation(doc, node, current, &mut paint);
    let local = parse_transform(doc.attr(node, "transform").unwrap_or(""));
    let transform = transform.combine(local);
    if matches!(
        tag,
        "defs"
            | "clippath"
            | "mask"
            | "symbol"
            | "lineargradient"
            | "radialgradient"
            | "pattern"
            | "filter"
            | "title"
            | "desc"
            | "style"
            | "metadata"
    ) {
        return;
    }
    let contours = match tag {
        "path" => doc.attr(node, "d").map(parse_path).unwrap_or_default(),
        "rect" => shape_rect(doc, node),
        "circle" => shape_ellipse(doc, node, true),
        "ellipse" => shape_ellipse(doc, node, false),
        "line" => shape_line(doc, node),
        "polyline" | "polygon" => shape_points(doc, node, tag == "polygon"),
        _ => Vec::new(),
    };
    if !contours.is_empty() {
        let opacity = paint.opacity.clamp(0.0, 1.0);
        let fill = paint.fill.map(|c| c.fade((paint.fill_opacity.clamp(0.0, 1.0) * 255.0) as u8));
        let stroke = paint.stroke.map(|c| c.fade((paint.stroke_opacity.clamp(0.0, 1.0) * 255.0) as u8));
        // Bake the accumulated transform into user-space coordinates.
        let contours = contours.into_iter().map(|contour| contour.into_iter().map(|p| transform.apply(p)).collect()).collect();
        let scale = transform.scale_factor().clamp(0.01, 100.0);
        out.shapes.push(Shape {
            contours,
            fill,
            stroke,
            stroke_width: (paint.stroke_width * scale).max(0.0),
            round_caps: paint.round_caps,
            even_odd: doc.attr(node, "fill-rule").is_some_and(|v| v.eq_ignore_ascii_case("evenodd")),
            opacity,
        });
    }
    for &child in &doc.nodes[node].children {
        if matches!(doc.nodes[child].kind, NodeKind::Element { .. }) {
            walk(doc, child, current, paint, transform, out, depth + 1);
        }
    }
}

fn apply_presentation(doc: &Document, node: usize, current: Color, paint: &mut Paint) {
    let mut apply = |name: &str, value: &str| {
        let value = value.trim();
        match name {
            "fill" => paint.fill = parse_paint(value, current),
            "stroke" => paint.stroke = parse_paint(value, current),
            "stroke-width" => {
                if let Some(width) = parse_number(value) {
                    paint.stroke_width = width.max(0.0);
                }
            }
            "stroke-linecap" => paint.round_caps = value.eq_ignore_ascii_case("round"),
            "fill-opacity" => {
                if let Some(value) = parse_opacity(value) {
                    paint.fill_opacity = value;
                }
            }
            "stroke-opacity" => {
                if let Some(value) = parse_opacity(value) {
                    paint.stroke_opacity = value;
                }
            }
            "opacity" => {
                if let Some(value) = parse_opacity(value) {
                    paint.opacity *= value;
                }
            }
            _ => {}
        }
    };
    for name in ["fill", "stroke", "stroke-width", "stroke-linecap", "fill-opacity", "stroke-opacity", "opacity"] {
        if let Some(value) = doc.attr(node, name) {
            apply(name, value);
        }
    }
    if let Some(style) = doc.attr(node, "style") {
        for declaration in style.split(';') {
            if let Some((name, value)) = declaration.split_once(':') {
                apply(name.trim().to_ascii_lowercase().as_str(), value);
            }
        }
    }
}

fn parse_paint(value: &str, current: Color) -> Option<Color> {
    if value.eq_ignore_ascii_case("currentcolor") {
        return Some(current);
    }
    if value.eq_ignore_ascii_case("none") || value.to_ascii_lowercase().starts_with("url(") {
        return None;
    }
    css::parse_color(value).unwrap_or(None)
}

fn parse_opacity(value: &str) -> Option<f32> {
    let value = value.trim();
    let scaled = value.strip_suffix('%').and_then(|v| v.parse::<f32>().ok()).map(|v| v / 100.0);
    scaled.or_else(|| value.parse::<f32>().ok()).map(|v| v.clamp(0.0, 1.0))
}

fn parse_view_box(value: Option<&str>) -> Option<[f32; 4]> {
    let mut values = Vec::new();
    for part in value?.split(|c: char| c == ',' || c.is_whitespace()) {
        if part.is_empty() {
            continue;
        }
        values.push(part.parse::<f32>().ok()?);
        if values.len() == 4 {
            break;
        }
    }
    (values.len() == 4 && values[2] > 0.0 && values[3] > 0.0).then(|| [values[0], values[1], values[2], values[3]])
}

fn parse_transform(value: &str) -> Affine {
    let mut total = Affine::IDENTITY;
    let bytes = value.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        while at < bytes.len() && (bytes[at].is_ascii_whitespace() || bytes[at] == b',') {
            at += 1;
        }
        let start = at;
        while at < bytes.len() && (bytes[at].is_ascii_alphabetic()) {
            at += 1;
        }
        if start == at {
            break;
        }
        let name = value[start..at].to_ascii_lowercase();
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if at >= bytes.len() || bytes[at] != b'(' {
            break;
        }
        at += 1;
        let end = value[at..].find(')').map(|end| at + end).unwrap_or(bytes.len());
        let mut numbers = Vec::new();
        for part in value[at..end].split(|c: char| c == ',' || c.is_whitespace()) {
            if !part.is_empty() {
                if let Ok(number) = part.parse::<f32>() {
                    numbers.push(number);
                }
            }
        }
        at = (end + 1).min(bytes.len());
        let local = match name.as_str() {
            "translate" => {
                Affine { e: numbers.first().copied().unwrap_or(0.0), f: numbers.get(1).copied().unwrap_or(0.0), ..Affine::IDENTITY }
            }
            "scale" => {
                let x = numbers.first().copied().unwrap_or(1.0);
                let y = numbers.get(1).copied().unwrap_or(x);
                Affine { a: x, d: y, ..Affine::IDENTITY }
            }
            "rotate" => {
                let angle = radians(numbers.first().copied().unwrap_or(0.0));
                let (sin, cos) = (sinf(angle), cosf(angle));
                let rotation = Affine { a: cos, b: sin, c: -sin, d: cos, ..Affine::IDENTITY };
                if let (Some(cx), Some(cy)) = (numbers.get(1), numbers.get(2)) {
                    Affine { e: *cx, f: *cy, ..Affine::IDENTITY }.combine(rotation).combine(Affine { e: -*cx, f: -*cy, ..Affine::IDENTITY })
                } else {
                    rotation
                }
            }
            "matrix" if numbers.len() >= 6 => {
                Affine { a: numbers[0], b: numbers[1], c: numbers[2], d: numbers[3], e: numbers[4], f: numbers[5] }
            }
            "skewx" => Affine { c: tanf(radians(numbers.first().copied().unwrap_or(0.0))), ..Affine::IDENTITY },
            "skewy" => Affine { b: tanf(radians(numbers.first().copied().unwrap_or(0.0))), ..Affine::IDENTITY },
            _ => Affine::IDENTITY,
        };
        total = total.combine(local);
    }
    total
}

fn shape_rect(doc: &Document, node: usize) -> Vec<Vec<(f32, f32)>> {
    let number = |name: &str| doc.attr(node, name).and_then(parse_number).unwrap_or(0.0);
    let (x, y, w, h) = (number("x"), number("y"), number("width"), number("height"));
    if w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    let rx = doc.attr(node, "rx").and_then(parse_number).unwrap_or(0.0).clamp(0.0, w / 2.0);
    let ry = doc.attr(node, "ry").and_then(parse_number).unwrap_or(rx).clamp(0.0, h / 2.0);
    if rx <= 0.0 || ry <= 0.0 {
        return vec![vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]];
    }
    let mut points = Vec::new();
    for (cx, cy, start) in [
        (x + w - rx, y + ry, -core::f32::consts::FRAC_PI_2),
        (x + w - rx, y + h - ry, 0.0),
        (x + rx, y + h - ry, core::f32::consts::FRAC_PI_2),
        (x + rx, y + ry, core::f32::consts::PI),
    ] {
        for step in 0..=4 {
            let angle = start + core::f32::consts::FRAC_PI_2 * step as f32 / 4.0;
            points.push((cx + rx * cosf(angle), cy + ry * sinf(angle)));
        }
    }
    let first = points[0];
    points.push(first);
    vec![points]
}

fn shape_ellipse(doc: &Document, node: usize, circle: bool) -> Vec<Vec<(f32, f32)>> {
    let number = |name: &str| doc.attr(node, name).and_then(parse_number).unwrap_or(0.0);
    let (cx, cy) = (number("cx"), number("cy"));
    let (rx, ry) = if circle { (number("r"), number("r")) } else { (number("rx"), number("ry")) };
    if rx <= 0.0 || ry <= 0.0 {
        return Vec::new();
    }
    let mut points = Vec::with_capacity(33);
    for step in 0..=32 {
        let angle = core::f32::consts::TAU * step as f32 / 32.0;
        points.push((cx + rx * cosf(angle), cy + ry * sinf(angle)));
    }
    vec![points]
}

fn shape_line(doc: &Document, node: usize) -> Vec<Vec<(f32, f32)>> {
    let number = |name: &str| doc.attr(node, name).and_then(parse_number).unwrap_or(0.0);
    vec![vec![(number("x1"), number("y1")), (number("x2"), number("y2"))]]
}

fn shape_points(doc: &Document, node: usize, close: bool) -> Vec<Vec<(f32, f32)>> {
    let mut points = Vec::new();
    if let Some(value) = doc.attr(node, "points") {
        for part in value.split(|c: char| c == ',' || c.is_whitespace()) {
            if let Ok(number) = part.parse::<f32>() {
                points.push(number);
            }
        }
    }
    let mut contour: Vec<(f32, f32)> = points.chunks_exact(2).map(|pair| (pair[0], pair[1])).collect();
    if close && contour.len() >= 2 {
        contour.push(contour[0]);
    }
    if contour.is_empty() { Vec::new() } else { vec![contour] }
}

fn parse_number(value: &str) -> Option<f32> {
    let value = value.trim();
    let value = value.strip_suffix("px").unwrap_or(value);
    value.parse::<f32>().ok().filter(|v| v.is_finite())
}

// ------------------------------------------------------------------ path data

/// Path data is page-controlled and can be far larger than any real icon.
/// The limit bounds both parsing work and the number of flattened points.
const MAX_PATH_DATA: usize = 256 * 1024;
const MAX_PATH_POINTS: usize = 100_000;

fn parse_path(data: &str) -> Vec<Vec<(f32, f32)>> {
    if data.len() > MAX_PATH_DATA {
        return Vec::new();
    }
    let mut parser = PathParser { bytes: data.as_bytes(), at: 0 };
    let mut contours: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut current: Vec<(f32, f32)> = Vec::new();
    let mut point = (0.0f32, 0.0f32);
    let mut start = point;
    let mut last_cubic: Option<(f32, f32)> = None;
    let mut last_quad: Option<(f32, f32)> = None;
    let mut command = b'M';
    loop {
        parser.skip();
        if parser.at >= parser.bytes.len() || current.len() >= MAX_PATH_POINTS {
            break;
        }
        // A close-path (and any other command that consumes no arguments)
        // must make progress even when the next byte is not a command letter.
        // Without this guard `M0 0 Z.` re-enters the loop at the same offset
        // forever: a single hostile SVG attribute could hang the browser's
        // UI thread. Record the offset after whitespace and require the
        // command body to move it.
        let entry = parser.at;
        let byte = parser.bytes[parser.at];
        if byte.is_ascii_alphabetic() {
            command = byte;
            parser.at += 1;
        } else if command == b'M' {
            command = b'L';
        } else if command == b'm' {
            command = b'l';
        }
        let relative = command.is_ascii_lowercase();
        let upper = command.to_ascii_uppercase();
        let read = |parser: &mut PathParser| -> Option<f32> {
            parser.skip();
            parser.number()
        };
        match upper {
            b'Z' => {
                if !current.is_empty() {
                    if distance(*current.last().unwrap(), start) > 0.01 {
                        current.push(start);
                    }
                    contours.push(core::mem::take(&mut current));
                }
                point = start;
                last_cubic = None;
                last_quad = None;
            }
            b'M' | b'L' | b'T' => {
                let Some(mut x) = read(&mut parser) else { break };
                let Some(mut y) = read(&mut parser) else { break };
                if relative {
                    x += point.0;
                    y += point.1;
                }
                if upper == b'M' {
                    if !current.is_empty() {
                        contours.push(core::mem::take(&mut current));
                    }
                    point = (x, y);
                    start = point;
                    current.push(point);
                } else if upper == b'T' {
                    let control = match last_quad {
                        Some(previous) => (2.0 * point.0 - previous.0, 2.0 * point.1 - previous.1),
                        None => point,
                    };
                    for p in quadratic(point, control, (x, y)) {
                        current.push(p);
                    }
                    last_quad = Some(control);
                    point = (x, y);
                } else {
                    point = (x, y);
                    current.push(point);
                }
                last_cubic = None;
            }
            b'H' | b'V' => {
                let Some(mut value) = read(&mut parser) else { break };
                if upper == b'H' {
                    if relative {
                        value += point.0;
                    }
                    point.0 = value;
                } else {
                    if relative {
                        value += point.1;
                    }
                    point.1 = value;
                }
                current.push(point);
                last_cubic = None;
                last_quad = None;
            }
            b'C' | b'S' => {
                // A smooth (`S`) command's first control point is the
                // reflection of the previous one, already in absolute user
                // coordinates. Only the two explicit control values and the
                // endpoint are relative offsets. Adding the current point to
                // the reflection again sheared every circle of Google's
                // apps-grid icon into a shard.
                let smooth = upper == b'S';
                let (mut x1, mut y1, mut x2, mut y2, mut x, mut y) = if upper == b'C' {
                    let Some(x1) = read(&mut parser) else { break };
                    let Some(y1) = read(&mut parser) else { break };
                    let Some(x2) = read(&mut parser) else { break };
                    let Some(y2) = read(&mut parser) else { break };
                    let Some(x) = read(&mut parser) else { break };
                    let Some(y) = read(&mut parser) else { break };
                    (x1, y1, x2, y2, x, y)
                } else {
                    let (x1, y1) = match last_cubic {
                        Some(previous) => (2.0 * point.0 - previous.0, 2.0 * point.1 - previous.1),
                        None => point,
                    };
                    let Some(x2) = read(&mut parser) else { break };
                    let Some(y2) = read(&mut parser) else { break };
                    let Some(x) = read(&mut parser) else { break };
                    let Some(y) = read(&mut parser) else { break };
                    (x1, y1, x2, y2, x, y)
                };
                if relative {
                    x += point.0;
                    y += point.1;
                    x2 += point.0;
                    y2 += point.1;
                    if !smooth {
                        x1 += point.0;
                        y1 += point.1;
                    }
                }
                for p in cubic(point, (x1, y1), (x2, y2), (x, y)) {
                    current.push(p);
                }
                last_cubic = Some((x2, y2));
                last_quad = None;
                point = (x, y);
            }
            b'Q' => {
                let Some(mut cx) = read(&mut parser) else { break };
                let Some(mut cy) = read(&mut parser) else { break };
                let Some(mut x) = read(&mut parser) else { break };
                let Some(mut y) = read(&mut parser) else { break };
                if relative {
                    cx += point.0;
                    cy += point.1;
                    x += point.0;
                    y += point.1;
                }
                for p in quadratic(point, (cx, cy), (x, y)) {
                    current.push(p);
                }
                last_quad = Some((cx, cy));
                last_cubic = None;
                point = (x, y);
            }
            b'A' => {
                let Some(mut rx) = read(&mut parser) else { break };
                let Some(mut ry) = read(&mut parser) else { break };
                let Some(rotation) = read(&mut parser) else { break };
                parser.skip();
                let large = parser.flag();
                parser.skip();
                let sweep = parser.flag();
                let Some(mut x) = read(&mut parser) else { break };
                let Some(mut y) = read(&mut parser) else { break };
                if relative {
                    x += point.0;
                    y += point.1;
                }
                rx = rx.abs();
                ry = ry.abs();
                for p in arc(point, rx, ry, rotation, large, sweep, (x, y)) {
                    current.push(p);
                }
                last_cubic = None;
                last_quad = None;
                point = (x, y);
            }
            _ => break,
        }
        // A repeated command consumes only its own argument group. `M` becomes
        // `L` for subsequent pairs, as the spec requires.
        parser.skip();
        if parser.at <= entry {
            break;
        }
        if parser.at < parser.bytes.len() {
            let next = parser.bytes[parser.at];
            if next.is_ascii_alphabetic() {
                continue;
            }
        } else {
            break;
        }
    }
    if !current.is_empty() {
        contours.push(current);
    }
    contours
}

struct PathParser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl PathParser<'_> {
    fn skip(&mut self) {
        while self.at < self.bytes.len() && (self.bytes[self.at].is_ascii_whitespace() || self.bytes[self.at] == b',') {
            self.at += 1;
        }
    }

    fn number(&mut self) -> Option<f32> {
        self.skip();
        let start = self.at;
        if self.at < self.bytes.len() && (self.bytes[self.at] == b'+' || self.bytes[self.at] == b'-') {
            self.at += 1;
        }
        let mut digits = 0;
        while self.at < self.bytes.len() && self.bytes[self.at].is_ascii_digit() {
            self.at += 1;
            digits += 1;
        }
        if self.at < self.bytes.len() && self.bytes[self.at] == b'.' {
            self.at += 1;
            while self.at < self.bytes.len() && self.bytes[self.at].is_ascii_digit() {
                self.at += 1;
                digits += 1;
            }
        }
        if digits == 0 {
            self.at = start;
            return None;
        }
        if self.at < self.bytes.len() && (self.bytes[self.at] == b'e' || self.bytes[self.at] == b'E') {
            let mark = self.at;
            self.at += 1;
            if self.at < self.bytes.len() && (self.bytes[self.at] == b'+' || self.bytes[self.at] == b'-') {
                self.at += 1;
            }
            let mut exponent = 0;
            while self.at < self.bytes.len() && self.bytes[self.at].is_ascii_digit() {
                self.at += 1;
                exponent += 1;
            }
            if exponent == 0 {
                self.at = mark;
            }
        }
        core::str::from_utf8(&self.bytes[start..self.at]).ok()?.parse::<f32>().ok().filter(|v| v.is_finite())
    }

    fn flag(&mut self) -> bool {
        self.skip();
        if self.at < self.bytes.len() && (self.bytes[self.at] == b'0' || self.bytes[self.at] == b'1') {
            let value = self.bytes[self.at] == b'1';
            self.at += 1;
            value
        } else {
            false
        }
    }
}

fn cubic(p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), p3: (f32, f32)) -> Vec<(f32, f32)> {
    let length = distance(p0, p1) + distance(p1, p2) + distance(p2, p3);
    let steps = ceilf(length / 4.0).clamp(4.0, 48.0) as usize;
    let mut points = Vec::with_capacity(steps);
    for step in 1..=steps {
        let t = step as f32 / steps as f32;
        let u = 1.0 - t;
        let x = u * u * u * p0.0 + 3.0 * u * u * t * p1.0 + 3.0 * u * t * t * p2.0 + t * t * t * p3.0;
        let y = u * u * u * p0.1 + 3.0 * u * u * t * p1.1 + 3.0 * u * t * t * p2.1 + t * t * t * p3.1;
        points.push((x, y));
    }
    points
}

fn quadratic(p0: (f32, f32), p1: (f32, f32), p2: (f32, f32)) -> Vec<(f32, f32)> {
    let length = distance(p0, p1) + distance(p1, p2);
    let steps = ceilf(length / 4.0).clamp(4.0, 40.0) as usize;
    let mut points = Vec::with_capacity(steps);
    for step in 1..=steps {
        let t = step as f32 / steps as f32;
        let u = 1.0 - t;
        points.push((u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0, u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1));
    }
    points
}

/// Endpoint-to-centre elliptical arc from the SVG implementation notes.
fn arc(from: (f32, f32), rx: f32, ry: f32, rotation_deg: f32, large: bool, sweep: bool, to: (f32, f32)) -> Vec<(f32, f32)> {
    if rx <= 0.0 || ry <= 0.0 || (from.0 - to.0).abs() < 0.001 && (from.1 - to.1).abs() < 0.001 {
        return vec![to];
    }
    let phi = radians(rotation_deg);
    let phi = phi - core::f32::consts::PI * floorf(phi / core::f32::consts::PI);
    let (sin_phi, cos_phi) = (sinf(phi), cosf(phi));
    let dx = (from.0 - to.0) / 2.0;
    let dy = (from.1 - to.1) / 2.0;
    let x1 = cos_phi * dx + sin_phi * dy;
    let y1 = -sin_phi * dx + cos_phi * dy;
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        let scale = sqrtf(lambda);
        rx *= scale;
        ry *= scale;
    }
    let numerator = (rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1).max(0.0);
    let denominator = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut coefficient = if denominator > 0.0 { sqrtf(numerator / denominator) } else { 0.0 };
    if large == sweep {
        coefficient = -coefficient;
    }
    let cx1 = coefficient * rx * y1 / ry;
    let cy1 = -coefficient * ry * x1 / rx;
    let cx = cos_phi * cx1 - sin_phi * cy1 + (from.0 + to.0) / 2.0;
    let cy = sin_phi * cx1 + cos_phi * cy1 + (from.1 + to.1) / 2.0;
    let angle = |ux: f32, uy: f32, vx: f32, vy: f32| -> f32 {
        let dot = ux * vx + uy * vy;
        let length = sqrtf(ux * ux + uy * uy) * sqrtf(vx * vx + vy * vy);
        let mut value = if length > 0.0 { acosf((dot / length).clamp(-1.0, 1.0)) } else { 0.0 };
        if ux * vy - uy * vx < 0.0 {
            value = -value;
        }
        value
    };
    let start = angle(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut delta = angle((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry);
    if !sweep && delta > 0.0 {
        delta -= core::f32::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += core::f32::consts::TAU;
    }
    let steps = (ceilf(delta.abs() / (core::f32::consts::PI / 16.0)) as usize).clamp(2, 64);
    let mut points = Vec::with_capacity(steps);
    for step in 1..=steps {
        let theta = start + delta * step as f32 / steps as f32;
        let (sin_theta, cos_theta) = (sinf(theta), cosf(theta));
        points.push((cx + rx * cos_theta * cos_phi - ry * sin_theta * sin_phi, cy + rx * cos_theta * sin_phi + ry * sin_theta * cos_phi));
    }
    if let Some(last) = points.last_mut() {
        *last = to;
    }
    points
}

fn distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    sqrtf((a.0 - b.0) * (a.0 - b.0) + (a.1 - b.1) * (a.1 - b.1))
}

// The no_std targets have no libm, so the icon rasterizer carries the small
// float routines it needs. Accuracy is ample for pixel coverage and path
// flattening (about 1e-4 for the trigonometric approximations).
fn sqrtf(value: f32) -> f32 {
    if !(value > 0.0) {
        return 0.0;
    }
    let mut guess = if value >= 1.0 { value } else { 1.0 };
    // 16 Newton iterations from a rough start converge well below one pixel.
    for _ in 0..16 {
        guess = 0.5 * (guess + value / guess);
    }
    guess
}

fn floorf(value: f32) -> f32 {
    let integer = value as i32 as f32;
    if value < integer { integer - 1.0 } else { integer }
}

fn ceilf(value: f32) -> f32 {
    let integer = value as i32 as f32;
    if value > integer { integer + 1.0 } else { integer }
}

fn radians(degrees: f32) -> f32 {
    degrees * core::f32::consts::PI / 180.0
}

fn sinf(mut x: f32) -> f32 {
    x -= core::f32::consts::TAU * floorf(x / core::f32::consts::TAU + 0.5);
    let x2 = x * x;
    x * (1.0 - x2 / 6.0 + x2 * x2 / 120.0 - x2 * x2 * x2 / 5040.0 + x2 * x2 * x2 * x2 / 362880.0 - x2 * x2 * x2 * x2 * x2 / 39916800.0)
}

fn cosf(x: f32) -> f32 {
    sinf(x + core::f32::consts::FRAC_PI_2)
}

fn tanf(x: f32) -> f32 {
    let cosine = cosf(x);
    if cosine.abs() < 1e-6 { 0.0 } else { sinf(x) / cosine }
}

fn atanf(x: f32) -> f32 {
    let x2 = x * x;
    x * (0.999_866 + x2 * (-0.330_299_5 + x2 * (0.180_141 + x2 * (-0.085_133 + x2 * 0.020_835_1))))
}

fn atan2f(y: f32, x: f32) -> f32 {
    if x > 0.0 {
        atanf(y / x)
    } else if x < 0.0 {
        if y >= 0.0 { atanf(y / x) + core::f32::consts::PI } else { atanf(y / x) - core::f32::consts::PI }
    } else if y >= 0.0 {
        core::f32::consts::FRAC_PI_2
    } else {
        -core::f32::consts::FRAC_PI_2
    }
}

fn acosf(x: f32) -> f32 {
    atan2f(sqrtf((1.0 - x) * (1.0 + x)), x)
}

// -------------------------------------------------------------------- raster

/// Paints `drawing` into `rect` (document coordinates), offset by the page
/// origin `(ox, oy)`.
pub fn paint(canvas: &mut Canvas, rect: Rect, drawing: &Drawing, ox: i32, oy: i32) {
    if rect.w <= 0 || rect.h <= 0 || drawing.shapes.is_empty() {
        return;
    }
    let (mut sx, mut sy) = (1.0f32, 1.0f32);
    let (mut tx, mut ty) = (rect.x as f32 + ox as f32, rect.y as f32 + oy as f32);
    if let Some(vb) = drawing.view_box {
        if drawing.preserve_aspect {
            let scale = (rect.w as f32 / vb[2]).min(rect.h as f32 / vb[3]);
            sx = scale;
            sy = scale;
            tx += (rect.w as f32 - vb[2] * scale) / 2.0 - vb[0] * scale;
            ty += (rect.h as f32 - vb[3] * scale) / 2.0 - vb[1] * scale;
        } else {
            sx = rect.w as f32 / vb[2];
            sy = rect.h as f32 / vb[3];
            tx -= vb[0] * sx;
            ty -= vb[1] * sy;
        }
    }
    let device = Rect::new(rect.x + ox, rect.y + oy, rect.w, rect.h);
    if device.w as i64 * device.h as i64 > 4_000_000 {
        return;
    }
    for shape in &drawing.shapes {
        let contours: Vec<Vec<(f32, f32)>> =
            shape.contours.iter().map(|contour| contour.iter().map(|&(x, y)| (tx + x * sx, ty + y * sy)).collect()).collect();
        let opacity = shape.opacity.clamp(0.0, 1.0);
        if let Some(color) = shape.fill {
            let color = color.fade((opacity * 255.0) as u8);
            if color.a() > 0 {
                let mask = coverage(&contours, device, shape.even_odd);
                canvas.fill_mask(device, &mask, color);
            }
        }
        if let Some(color) = shape.stroke {
            let color = color.fade((opacity * 255.0) as u8);
            let width = (shape.stroke_width * (sx.abs() + sy.abs()) / 2.0).max(0.35);
            if color.a() > 0 && width > 0.0 {
                let outline = stroke_contours(&contours, width, shape.round_caps);
                let mask = coverage(&outline, device, false);
                canvas.fill_mask(device, &mask, color);
            }
        }
    }
}

fn coverage(contours: &[Vec<(f32, f32)>], rect: Rect, even_odd: bool) -> Vec<u8> {
    let mut mask = vec![0u8; rect.w as usize * rect.h as usize];
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for contour in contours {
        for &(x, y) in contour {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    let left = (floorf(min_x) as i32).max(rect.x);
    let top = (floorf(min_y) as i32).max(rect.y);
    let right = (ceilf(max_x) as i32).min(rect.right());
    let bottom = (ceilf(max_y) as i32).min(rect.bottom());
    if left >= right || top >= bottom {
        return mask;
    }
    for y in top..bottom {
        for x in left..right {
            let mut hits = 0u32;
            for sy in 0..2 {
                for sx in 0..2 {
                    let px = x as f32 + (sx as f32 + 0.5) / 2.0;
                    let py = y as f32 + (sy as f32 + 0.5) / 2.0;
                    if inside(contours, px, py, even_odd) {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                mask[(y - rect.y) as usize * rect.w as usize + (x - rect.x) as usize] = (hits * 255 / 4) as u8;
            }
        }
    }
    mask
}

fn inside(contours: &[Vec<(f32, f32)>], px: f32, py: f32, even_odd: bool) -> bool {
    let mut winding = 0i32;
    let mut crossings = 0i32;
    for contour in contours {
        if contour.len() < 2 {
            continue;
        }
        for index in 0..contour.len() {
            let a = contour[index];
            let b = contour[(index + 1) % contour.len()];
            if (a.1 <= py) != (b.1 <= py) {
                let x = a.0 + (py - a.1) * (b.0 - a.0) / (b.1 - a.1);
                if x > px {
                    if b.1 > a.1 {
                        winding += 1;
                    } else {
                        winding -= 1;
                    }
                    crossings += 1;
                }
            }
        }
    }
    if even_odd { crossings % 2 != 0 } else { winding != 0 }
}

fn stroke_contours(contours: &[Vec<(f32, f32)>], width: f32, round_caps: bool) -> Vec<Vec<(f32, f32)>> {
    let mut out = Vec::new();
    let half = width / 2.0;
    for contour in contours {
        if contour.len() < 2 {
            continue;
        }
        let closed = distance(contour[0], contour[contour.len() - 1]) < 0.01;
        let count = if closed { contour.len() - 1 } else { contour.len() - 1 };
        for index in 0..count {
            let a = contour[index];
            let b = contour[(index + 1) % contour.len()];
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let length = sqrtf(dx * dx + dy * dy);
            if length < 0.001 {
                continue;
            }
            let (nx, ny) = (-dy / length * half, dx / length * half);
            out.push(vec![(a.0 + nx, a.1 + ny), (b.0 + nx, b.1 + ny), (b.0 - nx, b.1 - ny), (a.0 - nx, a.1 - ny)]);
            // A small square at each join fills the wedge between segments.
            out.push(vec![(a.0 - half, a.1 - half), (a.0 + half, a.1 - half), (a.0 + half, a.1 + half), (a.0 - half, a.1 + half)]);
        }
        if !closed {
            if round_caps {
                for point in [contour[0], contour[contour.len() - 1]] {
                    let mut cap = Vec::with_capacity(9);
                    for step in 0..=8 {
                        let angle = core::f32::consts::TAU * step as f32 / 8.0;
                        cap.push((point.0 + half * cosf(angle), point.1 + half * sinf(angle)));
                    }
                    out.push(cap);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use stoat_gfx::canvas::Surface;

    fn styles(doc: &super::super::html::Document) -> Vec<css::Style> {
        vec![css::Style::root(); doc.nodes.len()]
    }

    #[test]
    fn close_path_followed_by_non_command_terminates() {
        // Regression: the loop used to re-enter at the same offset after `Z`
        // when the next byte was `.`, `,`, a sign or a digit, hanging the UI.
        for hostile in ["M0 0 Z.", "M0 0 Z,1", "M0 0 Z-1", "M0 0 Z 1", "M0 0 Z??"] {
            let contours = parse_path(hostile);
            assert!(!contours.is_empty(), "{hostile:?} produced no contour");
        }
        assert!(parse_path(&format!("M0 0 Z{}", "1".repeat(MAX_PATH_DATA))).is_empty());
    }

    #[test]
    fn path_commands_flatten_to_the_expected_endpoints() {
        let contours = parse_path("M10 10 H30 V20 h-10 v-5 Z");
        assert_eq!(contours.len(), 1);
        assert_eq!(contours[0][0], (10.0, 10.0));
        assert!(contours[0].contains(&(30.0, 10.0)));
        assert!(contours[0].contains(&(30.0, 20.0)));
        assert!(contours[0].contains(&(20.0, 20.0)));
        assert!(contours[0].contains(&(20.0, 15.0)));
    }

    #[test]
    fn a_relative_smooth_curve_matches_its_absolute_form() {
        let absolute = parse_path("M0 0 C0 10 10 10 10 0 S20 -10 20 0");
        let relative = parse_path("M0 0 c0 10 10 10 10 0 s10 -10 10 0");
        assert_eq!(absolute.len(), relative.len());
        assert_eq!(absolute[0].len(), relative[0].len());
        for (a, r) in absolute[0].iter().zip(&relative[0]) {
            assert!((a.0 - r.0).abs() < 0.01 && (a.1 - r.1).abs() < 0.01, "{a:?} != {r:?}");
        }
        assert_eq!(*relative[0].last().unwrap(), (20.0, 0.0));
    }

    #[test]
    fn curves_and_arcs_keep_their_endpoint() {
        let cubic = parse_path("M0 0 C0 10 10 10 10 0");
        assert_eq!(*cubic[0].last().unwrap(), (10.0, 0.0));
        let quad = parse_path("M0 0 Q5 10 10 0");
        assert_eq!(*quad[0].last().unwrap(), (10.0, 0.0));
        let arc = parse_path("M0 0 A10 10 0 0 1 20 0");
        assert_eq!(*arc[0].last().unwrap(), (20.0, 0.0));
        assert!(arc[0].len() > 4);
    }

    #[test]
    fn a_filled_square_covers_its_pixels_and_leaves_the_rest_clear() {
        let doc = super::super::html::parse("<svg viewBox='0 0 10 10'><path d='M2 2 H8 V8 H2 Z'/></svg>");
        let svg = doc.find_tag("svg").expect("svg");
        let drawing = drawing(&doc, svg, &styles(&doc));
        assert_eq!(drawing.view_box, Some([0.0, 0.0, 10.0, 10.0]));
        let mut surface = Surface::filled(20, 20, Color::WHITE);
        paint(&mut surface.canvas(), Rect::new(0, 0, 20, 20), &drawing, 0, 0);
        assert_eq!(surface.get(10, 10), Some(Color::BLACK.0));
        assert_eq!(surface.get(1, 1), Some(Color::WHITE.0));
    }

    #[test]
    fn view_box_preserves_aspect_and_centres_the_icon() {
        let doc = super::super::html::parse("<svg viewBox='0 0 10 20'><rect width='10' height='20' fill='#ff0000'/></svg>");
        let svg = doc.find_tag("svg").expect("svg");
        let drawing = drawing(&doc, svg, &styles(&doc));
        let mut surface = Surface::filled(40, 20, Color::WHITE);
        paint(&mut surface.canvas(), Rect::new(0, 0, 40, 20), &drawing, 0, 0);
        // 10x20 fits at 10x20, centred: x = 15..25, y = 0..20.
        assert_eq!(surface.get(20, 10), Some(Color::hex(0xff0000).0));
        assert_eq!(surface.get(5, 10), Some(Color::WHITE.0));
    }

    #[test]
    fn current_color_and_stroke_are_honoured() {
        let doc = super::super::html::parse(
            "<svg viewBox='0 0 10 10'><path d='M2 5 H8' stroke='currentColor' stroke-width='2' fill='none'/></svg>",
        );
        let svg = doc.find_tag("svg").expect("svg");
        let mut styles = styles(&doc);
        styles[svg].color = Color::hex(0x00aa00);
        let drawing = drawing(&doc, svg, &styles);
        assert!(drawing.shapes[0].fill.is_none());
        assert_eq!(drawing.shapes[0].stroke, Some(Color::hex(0x00aa00)));
        let mut surface = Surface::filled(10, 10, Color::WHITE);
        paint(&mut surface.canvas(), Rect::new(0, 0, 10, 10), &drawing, 0, 0);
        assert_eq!(surface.get(5, 5), Some(Color::hex(0x00aa00).0));
    }

    #[test]
    fn inline_svg_lays_out_at_its_attribute_size_and_paints() {
        let doc = super::super::html::parse(
            "<body><style>svg{display:block}</style><svg width=24 height=24 data-probe=icon viewBox='0 0 24 24'><rect x=4 y=4 width=16 height=16 fill='#00ff00'/></svg></body>",
        );
        let styles = css::compute_styles(&doc, &[], 800.0);
        let page = super::super::layout::layout(&doc, &styles, 800, 600);
        let (rect, drawing) = page
            .items
            .iter()
            .find_map(|item| match item {
                super::super::layout::Item::Svg { rect, drawing } => Some((*rect, drawing.clone())),
                _ => None,
            })
            .expect("svg item");
        assert_eq!((rect.w, rect.h), (24, 24), "inline SVG box");
        let mut surface = Surface::filled(40, 40, Color::WHITE);
        paint(&mut surface.canvas(), rect, &drawing, 0, 0);
        assert_eq!(surface.get(rect.x + 12, rect.y + 12), Some(Color::hex(0x00ff00).0));
        assert_eq!(surface.get(rect.x + 2, rect.y + 2), Some(Color::WHITE.0));
    }

    #[test]
    fn malformed_paths_and_shapes_do_not_panic_or_paint() {
        let doc = super::super::html::parse("<svg><path d='M nope'/><circle r='-1'/></svg>");
        let svg = doc.find_tag("svg").expect("svg");
        let drawing = drawing(&doc, svg, &styles(&doc));
        assert!(drawing.shapes.is_empty());
    }
}
