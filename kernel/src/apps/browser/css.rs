//! CSS: stylesheet parsing, selector matching, the cascade and computed styles
//! for the properties the layout engine understands.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use stoat_gfx::color::Color;

use super::html::{Document, Node, NodeKind};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Len {
    Auto,
    Px(f32),
    Percent(f32),
    /// A math result with both an absolute and a percentage part, e.g.
    /// `calc(100% - 32px)`. The percentage is resolved against the property's
    /// own basis at layout time, not at parse time.
    Calc(f32, f32),
}

impl Len {
    /// Resolves this length against `extent` (the containing block width or
    /// height, or the font size for font-relative percentages).
    pub fn at(self, extent: f32) -> Option<f32> {
        match self {
            Len::Px(p) => Some(p),
            Len::Percent(p) => Some(extent * p / 100.0),
            Len::Calc(px, pct) => Some(px + extent * pct / 100.0),
            Len::Auto => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    None,
    Block,
    Inline,
    InlineBlock,
    ListItem,
    Flex,
    Grid,
    Table,
    TableRow,
    TableCell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Justify {
    Start,
    Center,
    End,
    SpaceBetween,
    SpaceAround,
    /// Grid-only: the item fills its grid area. This is the `normal`/`stretch`
    /// value of `justify-items` and `justify-self`.
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cross {
    Stretch,
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    NoWrap,
    Wrap,
    WrapReverse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignContent {
    Start,
    Center,
    End,
    SpaceBetween,
    SpaceAround,
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
}

/// One CSS transform function. Percentages in translations resolve against the
/// element's own border box when layout builds the matrix.
#[derive(Clone, Debug, PartialEq)]
pub enum TransformOp {
    Translate(Len, Len),
    Scale(f32, f32),
    Rotate(f32),
    Matrix(Affine),
}

/// A 2D affine matrix in the same order as CSS `matrix(a, b, c, d, e, f)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Affine {
    pub const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    pub fn translate(x: f32, y: f32) -> Self {
        Affine { e: x, f: y, ..Affine::IDENTITY }
    }

    pub fn scale(x: f32, y: f32) -> Self {
        Affine { a: x, d: y, ..Affine::IDENTITY }
    }

    pub fn rotate_deg(deg: f32) -> Self {
        let (sin, cos) = (sin_deg(deg), sin_deg(deg + 90.0));
        Affine { a: cos, b: sin, c: -sin, d: cos, e: 0.0, f: 0.0 }
    }

    /// Composition: `self.then(other)` applies `other` first, then `self`.
    pub fn then(self, other: Affine) -> Self {
        Affine {
            a: self.a * other.a + self.c * other.b,
            b: self.b * other.a + self.d * other.b,
            c: self.a * other.c + self.c * other.d,
            d: self.b * other.c + self.d * other.d,
            e: self.a * other.e + self.c * other.f + self.e,
            f: self.b * other.e + self.d * other.f + self.f,
        }
    }

    pub fn apply(self, x: f32, y: f32) -> (f32, f32) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }

    pub fn is_identity(self) -> bool {
        (self.a - 1.0).abs() < 0.0001
            && self.b.abs() < 0.0001
            && self.c.abs() < 0.0001
            && (self.d - 1.0).abs() < 0.0001
            && self.e.abs() < 0.0001
            && self.f.abs() < 0.0001
    }
}

/// libm-free sine for CSS angles, range-reduced Taylor series. The browser is
/// freestanding and does not link a floating-point math library.
fn sin_deg(mut deg: f32) -> f32 {
    while deg > 180.0 {
        deg -= 360.0;
    }
    while deg < -180.0 {
        deg += 360.0;
    }
    if deg > 90.0 {
        deg = 180.0 - deg;
    } else if deg < -90.0 {
        deg = -180.0 - deg;
    }
    let x = deg * core::f32::consts::PI / 180.0;
    let x2 = x * x;
    x * (1.0 - x2 / 6.0 + x2 * x2 / 120.0 - x2 * x2 * x2 / 5040.0 + x2 * x2 * x2 * x2 / 362880.0)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientKind {
    Linear { angle_deg: f32 },
    Radial,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    pub kind: GradientKind,
    /// Sorted `(offset, colour)` stops with offsets in 0..1.
    pub stops: Vec<(f32, Color)>,
    /// `background-position` shifted across the gradient in 0..1. This is the
    /// phase the gradient-text animation moves; `background-size` is not yet
    /// modelled, so the shift is applied directly to the sampled stop range.
    pub phase: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundClip {
    BorderBox,
    PaddingBox,
    ContentBox,
    Text,
}

/// How a `background-image: url(...)` bitmap is fitted into its box. `Auto`
/// keeps the intrinsic pixel size; `Stretch` is `background-size: 100% 100%`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundSize {
    Auto,
    Cover,
    Contain,
    Stretch,
}

/// How a `background-image` bitmap repeats inside its layer. `space` and
/// `round` tile like `repeat`; their fitting rules are not modelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundRepeat {
    Repeat,
    RepeatX,
    RepeatY,
    NoRepeat,
}

impl Default for BackgroundRepeat {
    fn default() -> Self {
        BackgroundRepeat::Repeat
    }
}

/// `overflow` / `overflow-x` / `overflow-y`. Any value other than `Visible`
/// establishes a rectangular clip at the element's padding box; `Auto` and
/// `Scroll` clip too, but there is no scrollable container yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overflow {
    Visible,
    Hidden,
    Clip,
    Auto,
    Scroll,
}

impl Overflow {
    pub fn clips(self) -> bool {
        !matches!(self, Overflow::Visible)
    }
}

/// A generated box. `::before` and `::after` are the only pseudo-elements the
/// engine creates, and they are ordinary document nodes at layout time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PseudoElement {
    Before,
    After,
}

impl PseudoElement {
    pub fn marker(self) -> &'static str {
        match self {
            PseudoElement::Before => "before",
            PseudoElement::After => "after",
        }
    }
}

/// A bitmap `background-image` layer after the first. CSS paints the first
/// layer on top, so these are stored in source order and painted in reverse.
#[derive(Clone, Debug, PartialEq)]
pub struct BackgroundLayer {
    pub src: String,
    pub size: BackgroundSize,
    pub position: [f32; 2],
    pub repeat: BackgroundRepeat,
}

/// One cascaded CSS transition. `property` is stored by name because the
/// transition set is small and this keeps unknown properties inert rather than
/// pretending to animate them.
#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    pub property: String,
    pub duration_ms: f32,
    pub delay_ms: f32,
    pub timing: TimingFunction,
}

impl Default for Transition {
    fn default() -> Transition {
        Transition { property: String::from("all"), duration_ms: 0.0, delay_ms: 0.0, timing: TimingFunction::Ease }
    }
}

/// Hover/focus state used by selector matching. The browser sets this from
/// real pointer and focus state; tests can set it directly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PseudoState {
    pub hovered: Option<usize>,
    pub focused: Option<usize>,
    pub active: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Color,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationDirection {
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationFill {
    None,
    Forwards,
    Backwards,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayState {
    Running,
    Paused,
}

/// CSS timing functions. `Steps` stores the step count and whether the jump
/// happens at the start (`true`) or the end of each interval.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TimingFunction {
    Linear,
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    CubicBezier(f32, f32, f32, f32),
    Steps(u32, bool),
}

impl TimingFunction {
    /// Maps an iteration progress in 0..1 to an eased progress in 0..1.
    pub fn ease(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            TimingFunction::Linear => t,
            TimingFunction::Ease => cubic_bezier(0.25, 0.1, 0.25, 1.0, t),
            TimingFunction::EaseIn => cubic_bezier(0.42, 0.0, 1.0, 1.0, t),
            TimingFunction::EaseOut => cubic_bezier(0.0, 0.0, 0.58, 1.0, t),
            TimingFunction::EaseInOut => cubic_bezier(0.42, 0.0, 0.58, 1.0, t),
            TimingFunction::CubicBezier(x1, y1, x2, y2) => cubic_bezier(x1, y1, x2, y2, t),
            TimingFunction::Steps(count, at_start) => {
                let count = count.max(1) as f32;
                // `t` is non-negative, so truncation is floor and avoids the
                // unavailable freestanding floating-point math library.
                let step = (t * count) as i64 as f32;
                if at_start { ((step + 1.0) / count).clamp(0.0, 1.0) } else { (step / count).clamp(0.0, 1.0) }
            }
        }
    }
}

impl Default for TimingFunction {
    fn default() -> Self {
        TimingFunction::Ease
    }
}

/// Solves a cubic-bezier timing curve for `x` by bisection. The x coordinates
/// of CSS beziers are bounded to 0..1, so bisection always converges and needs
/// no floating-point root finder.
fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let curve = |a: f32, b: f32, t: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    let mut low = 0.0f32;
    let mut high = 1.0f32;
    let mut t = x;
    for _ in 0..24 {
        let at = curve(x1, x2, t);
        if (at - x).abs() < 0.0005 {
            break;
        }
        if at < x {
            low = t;
        } else {
            high = t;
        }
        t = (low + high) * 0.5;
    }
    curve(y1, y2, t).clamp(0.0, 1.0)
}

/// One parsed `animation` value. Durations are milliseconds so the whole engine
/// uses the browser's monotonic clock directly.
#[derive(Clone, Debug, PartialEq)]
pub struct Animation {
    pub name: String,
    pub duration_ms: f32,
    pub delay_ms: f32,
    /// `f32::INFINITY` for `infinite`.
    pub iterations: f32,
    pub direction: AnimationDirection,
    pub fill: AnimationFill,
    pub timing: TimingFunction,
    pub play_state: PlayState,
}

impl Default for Animation {
    fn default() -> Self {
        Animation {
            name: String::new(),
            duration_ms: 0.0,
            delay_ms: 0.0,
            iterations: 1.0,
            direction: AnimationDirection::Normal,
            fill: AnimationFill::None,
            timing: TimingFunction::Ease,
            play_state: PlayState::Running,
        }
    }
}

impl Animation {
    fn running(&self) -> bool {
        self.play_state == PlayState::Running && self.duration_ms > 0.0 && self.iterations > 0.0
    }
}

/// One keyframe selector (`from`, `to` or a percentage) with its declarations.
#[derive(Clone, Debug)]
pub struct Keyframe {
    pub offset: f32,
    pub declarations: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct Keyframes {
    pub name: String,
    /// Sorted by offset.
    pub frames: Vec<Keyframe>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Track {
    Px(f32),
    Fr(f32),
    Percent(f32),
    Auto,
}

#[derive(Clone, Debug)]
pub struct Style {
    /// Cascaded custom properties (`--name`). Cloned by reference so inherited
    /// styles do not copy every root declaration for every node.
    pub vars: Rc<Vec<(String, String)>>,
    pub display: Display,
    pub color: Color,
    pub background: Option<Color>,
    pub font_px: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub mono: bool,
    pub align: TextAlign,
    /// top, right, bottom, left
    pub margin: [f32; 4],
    pub margin_auto: bool,
    pub padding: [f32; 4],
    pub border_w: [f32; 4],
    pub border_color: Color,
    pub width: Len,
    pub min_width: Len,
    pub max_width: Len,
    pub height: Len,
    pub min_height: Len,
    pub max_height: Len,
    pub line_height: Option<f32>,
    pub pre: bool,
    pub nowrap: bool,
    pub column: bool,
    pub grow: f32,
    pub shrink: f32,
    pub basis: Len,
    pub wrap: Wrap,
    pub align_content: AlignContent,
    pub justify: Justify,
    pub cross: Cross,
    pub gap: f32,
    pub columns: Vec<Track>,
    /// `grid-template-rows`. Rows without an entry size to their content.
    pub rows: Vec<Track>,
    /// Explicit grid placement. Starts are 1-based CSS lines; 0 means auto.
    pub row_start: i32,
    pub row_span: i32,
    pub col_start: i32,
    pub col_span: i32,
    /// Horizontal alignment of grid items in their area (`justify-items`).
    pub justify_items: Justify,
    /// Per-item `justify-self` / `align-self`; `None` inherits the container.
    pub justify_self: Option<Justify>,
    pub align_self: Option<Cross>,
    /// `repeat(auto-fit | auto-fill, minmax(N, 1fr))`: the minimum track width.
    pub auto_columns: Option<f32>,
    pub list_none: bool,
    pub hidden: bool,
    /// Top-left, top-right, bottom-right, bottom-left.
    pub radius: [f32; 4],
    pub position: Position,
    /// top, right, bottom, left
    pub inset: [Len; 4],
    pub z_index: i32,
    pub opacity: f32,
    pub transform: Vec<TransformOp>,
    /// Horizontal and vertical transform origin.
    pub transform_origin: [Len; 2],
    pub gradient: Option<Gradient>,
    /// The first `background-image: url(...)` layer, unresolved against the
    /// document. It is the top-most bitmap layer.
    pub background_image: Option<String>,
    pub background_size: BackgroundSize,
    /// Horizontal and vertical `background-position`, as percentages of the
    /// leftover space (0 = left/top, 50 = centre, 100 = right/bottom).
    pub background_position: [f32; 2],
    pub background_repeat: BackgroundRepeat,
    /// Further bitmap layers, painted below the first one.
    pub background_extra: Vec<BackgroundLayer>,
    /// Whether the gradient layer comes before the first bitmap layer, which
    /// makes it an overlay painted on top of the images.
    pub gradient_above_images: bool,
    /// `content` for a generated `::before`/`::after` box. `Some("")` still
    /// creates an empty box; `None` (including `content: none`) creates none.
    pub content: Option<String>,
    pub overflow_x: Overflow,
    pub overflow_y: Overflow,
    pub shadow: Option<Shadow>,
    /// `background-clip` / `-webkit-background-clip`. `Text` means the element's
    /// background is a glyph mask, not a box fill.
    pub background_clip: BackgroundClip,
    /// `-webkit-text-fill-color`; `None` keeps the inherited `color`.
    pub text_fill: Option<Color>,
    /// Cascaded `transition` values. Like animations, transitions are not
    /// inherited.
    pub transitions: Vec<Transition>,
    /// Cascaded `animation` values. Animations are not inherited; the keyframes
    /// themselves are supplied by the document's stylesheets.
    pub animations: Vec<Animation>,
}

impl Style {
    pub(crate) fn root() -> Style {
        Style {
            vars: Rc::new(Vec::new()),
            display: Display::Inline,
            color: Color::hex(0x000000),
            background: None,
            font_px: 16.0,
            bold: false,
            italic: false,
            underline: false,
            mono: false,
            align: TextAlign::Left,
            margin: [0.0; 4],
            margin_auto: false,
            padding: [0.0; 4],
            border_w: [0.0; 4],
            border_color: Color::hex(0x000000),
            width: Len::Auto,
            min_width: Len::Auto,
            max_width: Len::Auto,
            height: Len::Auto,
            min_height: Len::Auto,
            max_height: Len::Auto,
            line_height: None,
            pre: false,
            nowrap: false,
            column: false,
            grow: 0.0,
            shrink: 1.0,
            basis: Len::Auto,
            wrap: Wrap::NoWrap,
            align_content: AlignContent::Start,
            justify: Justify::Start,
            cross: Cross::Stretch,
            gap: 0.0,
            columns: Vec::new(),
            rows: Vec::new(),
            row_start: 0,
            row_span: 1,
            col_start: 0,
            col_span: 1,
            justify_items: Justify::Start,
            justify_self: None,
            align_self: None,
            auto_columns: None,
            list_none: false,
            hidden: false,
            radius: [0.0; 4],
            position: Position::Static,
            inset: [Len::Auto; 4],
            z_index: 0,
            opacity: 1.0,
            transform: Vec::new(),
            transform_origin: [Len::Percent(50.0), Len::Percent(50.0)],
            gradient: None,
            background_image: None,
            background_size: BackgroundSize::Auto,
            background_position: [0.0, 0.0],
            background_repeat: BackgroundRepeat::Repeat,
            background_extra: Vec::new(),
            gradient_above_images: false,
            content: None,
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            shadow: None,
            background_clip: BackgroundClip::BorderBox,
            text_fill: None,
            transitions: Vec::new(),
            animations: Vec::new(),
        }
    }

    fn resolve_len(len: Len, extent: f32) -> f32 {
        match len {
            Len::Px(p) => p,
            Len::Percent(p) => extent * p / 100.0,
            Len::Calc(px, pct) => px + extent * pct / 100.0,
            Len::Auto => 0.0,
        }
    }

    /// The resolved transform matrix for a border box of `w` x `h`.
    pub fn transform_affine(&self, w: f32, h: f32) -> Affine {
        let mut matrix = Affine::IDENTITY;
        for op in &self.transform {
            let next = match *op {
                TransformOp::Translate(x, y) => Affine::translate(Style::resolve_len(x, w), Style::resolve_len(y, h)),
                TransformOp::Scale(x, y) => Affine::scale(x, y),
                TransformOp::Rotate(deg) => Affine::rotate_deg(deg),
                TransformOp::Matrix(matrix) => matrix,
            };
            matrix = matrix.then(next);
        }
        matrix
    }

    pub fn transform_origin_point(&self, w: f32, h: f32) -> (f32, f32) {
        (Style::resolve_len(self.transform_origin[0], w), Style::resolve_len(self.transform_origin[1], h))
    }

    /// The style a child starts from: inherited properties kept, the rest reset.
    fn inherit(&self) -> Style {
        Style {
            vars: self.vars.clone(),
            color: self.color,
            text_fill: self.text_fill,
            font_px: self.font_px,
            bold: self.bold,
            italic: self.italic,
            underline: self.underline,
            mono: self.mono,
            align: self.align,
            line_height: self.line_height,
            pre: self.pre,
            nowrap: self.nowrap,
            list_none: self.list_none,
            hidden: self.hidden,
            ..Style::root()
        }
    }
}

// ---------------------------------------------------------------- selectors

#[derive(Clone, Debug, Default)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<(String, Option<(char, String)>)>,
    first_child: bool,
    last_child: bool,
    root: bool,
    /// `:hover` / `:focus` / `:focus-visible`. These depend on the browser's
    /// pointer and focus state, supplied to `compute_styles_with_state`.
    hover: bool,
    focus: bool,
    focus_visible: bool,
    /// `:active`: the pointer is pressed on this element or one of its
    /// descendants, or a focused `tabindex` element is being key-activated.
    active: bool,
    /// `an+b` from `:nth-child()` / `:nth-of-type()`.
    nth: Option<(i32, i32)>,
    nth_of_type: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Combinator {
    Descendant,
    Child,
    Adjacent,
}

#[derive(Clone, Debug)]
struct Selector {
    /// Left to right; each part carries the combinator that joins it to the part before it.
    parts: Vec<(Combinator, Compound)>,
    specificity: u32,
    /// `::before`/`::after`. Such a selector styles a generated box whose
    /// originating element matches the rest of the compound chain.
    pseudo: Option<PseudoElement>,
}

#[derive(Clone, Copy, Debug, Default)]
struct RuleMeta {
    has_custom: bool,
    has_animation: bool,
    hides_initially: bool,
    /// `font-size` declarations are moved to the front of `declarations` so
    /// the cascade can apply them first without scanning every value again
    /// for every matching element.
    font_size_count: usize,
}

#[derive(Clone, Debug)]
pub struct Rule {
    selectors: Vec<Selector>,
    declarations: Vec<(String, String)>,
    meta: RuleMeta,
    order: usize,
}

impl Rule {
    fn new(selectors: Vec<Selector>, declarations: Vec<(String, String)>, order: usize) -> Rule {
        let font_size_count = declarations.iter().filter(|(name, _)| name == "font-size").count();
        let declarations = if font_size_count == 0 {
            declarations
        } else {
            let mut ordered = Vec::with_capacity(declarations.len());
            ordered.extend(declarations.iter().filter(|(name, _)| name == "font-size").cloned());
            ordered.extend(declarations.iter().filter(|(name, _)| name != "font-size").cloned());
            ordered
        };
        let mut meta = RuleMeta { has_custom: false, has_animation: false, hides_initially: false, font_size_count };
        for (name, value) in &declarations {
            if name.starts_with("--") {
                meta.has_custom = true;
            }
            if matches!(name.as_str(), "animation" | "animation-name") && !value.trim().eq_ignore_ascii_case("none") {
                meta.has_animation = true;
            }
            if name == "opacity" && value.trim().parse::<f32>().map_or(false, |value| value <= 0.0) {
                meta.hides_initially = true;
            }
        }
        Rule { selectors, declarations, meta, order }
    }
}

fn parse_compound(text: &str) -> Option<(Compound, u32)> {
    let mut c = Compound::default();
    let mut spec = 0u32;
    let b = text.as_bytes();
    let mut i = 0;
    let mut parts = 0usize;
    let ident = |i: &mut usize| -> String {
        let start = *i;
        while *i < b.len() && (b[*i].is_ascii_alphanumeric() || matches!(b[*i], b'-' | b'_') || b[*i] >= 0x80) {
            *i += 1;
        }
        String::from(&text[start..*i])
    };
    while i < b.len() {
        match b[i] {
            b'*' => i += 1,
            b'#' => {
                i += 1;
                c.id = Some(ident(&mut i));
                spec = spec.saturating_add(1 << 16);
            }
            b'.' => {
                i += 1;
                c.classes.push(ident(&mut i));
                spec = spec.saturating_add(1 << 8);
            }
            b'[' => {
                let end = text[i..].find(']')? + i;
                let inner = &text[i + 1..end];
                let entry = match inner.find('=') {
                    Some(at) => {
                        let (mut name, value) = (&inner[..at], inner[at + 1..].trim().trim_matches(['"', '\'']));
                        let mut op = '=';
                        if let Some(last) = name.chars().last().filter(|c| matches!(c, '^' | '$' | '*' | '~' | '|')) {
                            op = last;
                            name = &name[..name.len() - 1];
                        }
                        (name.trim().to_ascii_lowercase(), Some((op, String::from(value))))
                    }
                    None => (inner.trim().to_ascii_lowercase(), None),
                };
                c.attrs.push(entry);
                spec = spec.saturating_add(1 << 8);
                i = end + 1;
            }
            b':' => {
                i += 1;
                if i < b.len() && b[i] == b':' {
                    return None; // pseudo-elements are not rendered
                }
                let name = ident(&mut i);
                match name.as_str() {
                    "first-child" => c.first_child = true,
                    "last-child" => c.last_child = true,
                    "root" => c.root = true,
                    "hover" => c.hover = true,
                    "focus" => c.focus = true,
                    "focus-visible" => c.focus_visible = true,
                    "active" => c.active = true,
                    "nth-child" | "nth-of-type" => {
                        if i >= b.len() || b[i] != b'(' {
                            return None;
                        }
                        let close = text[i..].find(')')? + i;
                        let expression = text[i + 1..close].trim().to_ascii_lowercase().replace(' ', "");
                        c.nth = Some(parse_nth(&expression)?);
                        c.nth_of_type = name == "nth-of-type";
                        i = close + 1;
                    }
                    _ => return None, // :not(...), :has(...) and the like never match here
                }
                spec = spec.saturating_add(1 << 8);
            }
            ch if ch.is_ascii_alphabetic() => {
                c.tag = Some(ident(&mut i).to_ascii_lowercase());
                spec = spec.saturating_add(1);
            }
            _ => return None,
        }
        parts += 1;
        if parts > MAX_COMPOUND_PARTS {
            return None;
        }
    }
    Some((c, spec))
}

/// Splits a trailing `::before`/`::after` (or the legacy single-colon form) off
/// a selector. CSS requires it to be last, so a suffix is the whole rule.
fn split_pseudo_element(source: &str) -> (&str, Option<PseudoElement>) {
    let lower = source.to_ascii_lowercase();
    for (suffix, kind) in [
        ("::before", PseudoElement::Before),
        ("::after", PseudoElement::After),
        (":before", PseudoElement::Before),
        (":after", PseudoElement::After),
    ] {
        if lower.ends_with(suffix) {
            let base = source[..source.len() - suffix.len()].trim_end();
            return (if base.is_empty() { "*" } else { base }, Some(kind));
        }
    }
    (source, None)
}

fn parse_selector(text: &str) -> Option<Selector> {
    let mut parts: Vec<(Combinator, Compound)> = Vec::new();
    let mut specificity = 0;
    let mut combinator = Combinator::Descendant;
    let (source, pseudo) = split_pseudo_element(text.trim());
    if pseudo.is_some() {
        // A pseudo-element counts like a type selector, as CSS specifies.
        specificity += 1;
    }
    let mut start: Option<usize> = None;
    let flush = |start: &mut Option<usize>,
                 end: usize,
                 combinator: Combinator,
                 parts: &mut Vec<(Combinator, Compound)>,
                 spec: &mut u32|
     -> Option<()> {
        if let Some(from) = start.take() {
            let (compound, s) = parse_compound(&source[from..end])?;
            *spec = spec.saturating_add(s);
            parts.push((combinator, compound));
            if parts.len() > MAX_SELECTOR_PARTS {
                return None;
            }
        }
        Some(())
    };
    let mut depth = 0;
    let mut parens = 0;
    for (i, ch) in source.char_indices() {
        match ch {
            '[' => {
                depth += 1;
                start.get_or_insert(i);
            }
            ']' => {
                // A stray closing bracket in a selector must not wrap the depth
                // counter or panic the kernel on hostile stylesheet text.
                if depth == 0 {
                    return None;
                }
                depth -= 1;
            }
            '(' => {
                parens += 1;
                start.get_or_insert(i);
            }
            ')' => {
                if parens == 0 {
                    return None;
                }
                parens -= 1;
            }
            c if depth > 0 || parens > 0 => {
                let _ = c;
            }
            ' ' | '\t' | '\n' | '\r' | '>' | '+' | '~' => {
                if start.is_some() {
                    flush(&mut start, i, combinator, &mut parts, &mut specificity)?;
                    combinator = Combinator::Descendant;
                }
                match ch {
                    '>' => combinator = Combinator::Child,
                    '+' => combinator = Combinator::Adjacent,
                    '~' => return None,
                    _ => {}
                }
            }
            _ => {
                start.get_or_insert(i);
            }
        }
    }
    if parens != 0 || depth != 0 {
        return None;
    }
    flush(&mut start, source.len(), combinator, &mut parts, &mut specificity)?;
    if parts.is_empty() { None } else { Some(Selector { parts, specificity, pseudo }) }
}

fn is_ancestor_or_self(doc: &Document, ancestor: usize, mut node: usize) -> bool {
    loop {
        if node == ancestor {
            return true;
        }
        match doc.nodes[node].parent {
            Some(parent) => node = parent,
            None => return false,
        }
    }
}

fn matches_compound(doc: &Document, node: usize, c: &Compound, state: PseudoState, cached_classes: Option<&[&str]>) -> bool {
    let Some(tag) = doc.tag(node) else { return false };
    if c.tag.as_deref().is_some_and(|t| t != tag) {
        return false;
    }
    if c.id.as_deref().is_some_and(|id| doc.attr(node, "id") != Some(id)) {
        return false;
    }
    if !c.classes.is_empty() {
        let matches = if let Some(list) = cached_classes {
            c.classes.iter().all(|class| list.contains(&class.as_str()))
        } else {
            let list = doc.attr(node, "class").unwrap_or("");
            c.classes.iter().all(|class| list.split_whitespace().any(|have| have == class))
        };
        if !matches {
            return false;
        }
    }
    for (name, test) in &c.attrs {
        let Some(value) = doc.attr(node, name) else { return false };
        let ok = match test {
            None => true,
            Some(('=', want)) => value == want,
            Some(('^', want)) => value.starts_with(want.as_str()),
            Some(('$', want)) => value.ends_with(want.as_str()),
            Some(('*', want)) => value.contains(want.as_str()),
            Some(('~', want)) => value.split_whitespace().any(|v| v == want),
            Some(('|', want)) => value == want || value.starts_with(&format!("{want}-")),
            Some(_) => false,
        };
        if !ok {
            return false;
        }
    }
    let parent = doc.nodes[node].parent;
    if c.first_child || c.last_child {
        let Some(p) = parent else { return false };
        let children = &doc.nodes[p].children;
        if c.first_child && !children.iter().copied().find(|&s| doc.tag(s).is_some()).is_some_and(|s| s == node) {
            return false;
        }
        if c.last_child && !children.iter().rev().copied().find(|&s| doc.tag(s).is_some()).is_some_and(|s| s == node) {
            return false;
        }
    }
    if c.root && doc.tag(node) != Some("html") {
        return false;
    }
    if c.hover && !state.hovered.is_some_and(|hovered| is_ancestor_or_self(doc, node, hovered)) {
        return false;
    }
    // Click focus and keyboard focus are treated alike. `:focus-visible` is
    // therefore an alias for now; a real heuristic needs input-modality state.
    if (c.focus || c.focus_visible) && state.focused != Some(node) {
        return false;
    }
    if c.active && !state.active.is_some_and(|active| is_ancestor_or_self(doc, node, active)) {
        return false;
    }
    if let Some((a, b)) = c.nth {
        let Some(p) = parent else { return false };
        let mut index = 0i32;
        let mut found = None;
        for &sibling in &doc.nodes[p].children {
            let Some(sibling_tag) = doc.tag(sibling) else { continue };
            if c.nth_of_type && sibling_tag != tag {
                continue;
            }
            index += 1;
            if sibling == node {
                found = Some(index);
                break;
            }
        }
        let Some(index) = found else { return false };
        let delta = index - b;
        let matches = if a == 0 { index == b } else { delta % a == 0 && delta / a >= 0 };
        if !matches {
            return false;
        }
    }
    true
}

/// Parses the `an+b` argument of `:nth-child()`, including `odd` and `even`.
fn parse_nth(expression: &str) -> Option<(i32, i32)> {
    match expression {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    Some(match expression.find('n') {
        Some(at) => {
            let a = match &expression[..at] {
                "" | "+" => 1,
                "-" => -1,
                coefficient => coefficient.parse().ok()?,
            };
            let b = match &expression[at + 1..] {
                "" => 0,
                offset => offset.parse().ok()?,
            };
            (a, b)
        }
        None => (0, expression.parse().ok()?),
    })
}

fn previous_element(doc: &Document, node: usize) -> Option<usize> {
    let parent = doc.nodes[node].parent?;
    let siblings = &doc.nodes[parent].children;
    let at = siblings.iter().position(|&s| s == node)?;
    siblings[..at].iter().rev().copied().find(|&s| doc.tag(s).is_some())
}

fn matches_selector(doc: &Document, node: usize, selector: &Selector, budget: &mut u64, node_classes: &[&str], state: PseudoState) -> bool {
    fn go(
        doc: &Document,
        node: usize,
        parts: &[(Combinator, Compound)],
        budget: &mut u64,
        cached_classes: Option<&[&str]>,
        state: PseudoState,
    ) -> bool {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        let Some(((combinator, compound), before)) = parts.split_last() else { return true };
        if !matches_compound(doc, node, compound, state, cached_classes) {
            return false;
        }
        if before.is_empty() {
            return true;
        }
        match combinator {
            Combinator::Child => doc.nodes[node].parent.is_some_and(|p| go(doc, p, before, budget, None, state)),
            Combinator::Adjacent => previous_element(doc, node).is_some_and(|p| go(doc, p, before, budget, None, state)),
            Combinator::Descendant => {
                let mut ancestor = doc.nodes[node].parent;
                while let Some(a) = ancestor {
                    if go(doc, a, before, budget, None, state) {
                        return true;
                    }
                    ancestor = doc.nodes[a].parent;
                }
                false
            }
        }
    }
    go(doc, node, &selector.parts, budget, Some(node_classes), state)
}

// ----------------------------------------------------------- stylesheet text

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("/*") {
        out.push_str(&rest[..at]);
        rest = match rest[at + 2..].find("*/") {
            Some(end) => &rest[at + 2 + end + 2..],
            None => "",
        };
    }
    out.push_str(rest);
    out
}

/// Index of the `}` matching the `{` at `open`.
fn matching_brace(text: &str, open: usize) -> usize {
    let mut depth = 0usize;
    for (i, b) in text.bytes().enumerate().skip(open) {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    text.len()
}

fn media_matches(query: &str, viewport_w: f32) -> bool {
    let query = query.to_ascii_lowercase();
    query.split(',').any(|alternative| {
        let mut ok = true;
        for part in alternative.split(" and ") {
            let part = part.trim();
            if part.is_empty() || part == "screen" || part == "all" || part == "only screen" {
                continue;
            }
            if part == "print" || part == "speech" {
                ok = false;
            } else if let Some(inner) = part.strip_prefix('(').and_then(|p| p.strip_suffix(')')) {
                let Some((feature, value)) = inner.split_once(':') else { continue };
                let px =
                    parse_length(value.trim(), 16.0, 16.0, viewport_w, 800.0).and_then(|l| if let Len::Px(v) = l { Some(v) } else { None });
                match (feature.trim(), px) {
                    ("min-width", Some(v)) => ok &= viewport_w >= v,
                    ("max-width", Some(v)) => ok &= viewport_w <= v,
                    ("prefers-color-scheme", _) => ok &= value.trim() == "light",
                    ("orientation", _) => {
                        ok &= value.trim() == "landscape" && viewport_w >= 800.0 || value.trim() == "portrait" && viewport_w < 800.0
                    }
                    _ => {}
                }
            }
        }
        ok
    })
}

pub fn parse_stylesheet(text: &str, viewport_w: f32) -> Vec<Rule> {
    parse_stylesheet_all(text, viewport_w).0
}

/// Parses both style rules and `@keyframes` blocks in one pass. The browser
/// keeps the keyframes per tab and applies them on the animation clock.
pub fn parse_stylesheet_all(text: &str, viewport_w: f32) -> (Vec<Rule>, Vec<Keyframes>) {
    let mut rules = Vec::new();
    let mut keyframes = Vec::new();
    let mut declarations = MAX_DECLARATIONS_TOTAL;
    parse_into(&strip_comments(text), viewport_w, &mut rules, &mut keyframes, 0, &mut declarations);
    (rules, keyframes)
}

/// Parses `from`, `to` and percentage selectors with their declaration blocks.
fn parse_keyframe_body(body: &str) -> Vec<Keyframe> {
    let mut frames = Vec::new();
    let mut at = 0usize;
    while at < body.len() && frames.len() < MAX_KEYFRAME_STEPS {
        let rest = &body[at..];
        let trimmed = rest.trim_start();
        at += rest.len() - trimmed.len();
        if trimmed.is_empty() {
            break;
        }
        let Some(open) = trimmed.find('{') else { break };
        let close = matching_brace(trimmed, open);
        let declarations = parse_declarations(&trimmed[open + 1..close.min(trimmed.len())]);
        at += (close + 1).min(trimmed.len());
        if declarations.is_empty() {
            continue;
        }
        for selector in trimmed[..open].split(',') {
            let selector = selector.trim().to_ascii_lowercase();
            let offset = match selector.as_str() {
                "from" => Some(0.0),
                "to" => Some(1.0),
                _ => selector
                    .strip_suffix('%')
                    .and_then(|percent| percent.trim().parse::<f32>().ok())
                    .map(|percent| (percent / 100.0).clamp(0.0, 1.0)),
            };
            if let Some(offset) = offset {
                frames.push(Keyframe { offset, declarations: declarations.clone() });
            }
        }
    }
    frames.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    frames
}

fn parse_into(
    text: &str,
    viewport_w: f32,
    rules: &mut Vec<Rule>,
    keyframes: &mut Vec<Keyframes>,
    depth: u32,
    declaration_budget: &mut usize,
) {
    let mut at = 0;
    while at < text.len() && rules.len() < MAX_RULES && *declaration_budget > 0 {
        let rest = &text[at..];
        let trimmed = rest.trim_start();
        at += rest.len() - trimmed.len();
        if trimmed.is_empty() {
            break;
        }
        let Some(open) = trimmed.find('{') else { break };
        let semi = trimmed.find(';');
        if trimmed.starts_with('@') {
            // Statement at-rules (@import, @charset) end at `;` before any block.
            if let Some(semi) = semi.filter(|&s| s < open) {
                at += semi + 1;
                continue;
            }
            let close = matching_brace(trimmed, open);
            let prelude = trimmed[..open].trim();
            if let Some(query) = prelude.strip_prefix("@media") {
                if depth < MAX_MEDIA_DEPTH && media_matches(query, viewport_w) {
                    parse_into(&trimmed[open + 1..close.min(trimmed.len())], viewport_w, rules, keyframes, depth + 1, declaration_budget);
                }
            } else if let Some(name) = prelude.strip_prefix("@keyframes").or_else(|| prelude.strip_prefix("@-webkit-keyframes")) {
                let name = name.trim().trim_matches(['"', '\'']);
                if !name.is_empty() && keyframes.len() < MAX_KEYFRAMES {
                    let frames = parse_keyframe_body(&trimmed[open + 1..close.min(trimmed.len())]);
                    if !frames.is_empty() {
                        keyframes.push(Keyframes { name: String::from(name), frames });
                    }
                }
            }
            // @font-face, @supports and the rest are not applied yet.
            at += (close + 1).min(trimmed.len());
            continue;
        }
        let close = matching_brace(trimmed, open);
        let selector_text = &trimmed[..open];
        let body = &trimmed[open + 1..close.min(trimmed.len())];
        at += (close + 1).min(trimmed.len());
        let selectors: Vec<Selector> = selector_text.split(',').take(MAX_SELECTORS_PER_RULE).filter_map(parse_selector).collect();
        if selectors.is_empty() {
            continue;
        }
        let mut declarations = parse_declarations(body);
        if declarations.len() > *declaration_budget {
            declarations.truncate(*declaration_budget);
        }
        *declaration_budget -= declarations.len();
        let order = rules.len();
        rules.push(Rule::new(selectors, declarations, order));
    }
}

pub fn parse_declarations(body: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut depth: i32 = 0;
    let mut start = 0;
    let bytes = body.as_bytes();
    let mut pieces: Vec<&str> = Vec::new();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b';' if depth <= 0 => {
                if pieces.len() < MAX_DECLARATION_PIECES {
                    pieces.push(&body[start..i]);
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    if pieces.len() < MAX_DECLARATION_PIECES {
        pieces.push(&body[start..]);
    }
    for piece in pieces {
        if out.len() >= MAX_DECLARATIONS_PER_RULE {
            break;
        }
        if let Some((name, value)) = piece.split_once(':') {
            let value = value.trim().trim_end_matches("!important").trim();
            // Custom property names are case-sensitive; ordinary property
            // names are ASCII case-insensitive.
            let raw_name = name.trim();
            let name = if raw_name.starts_with("--") { String::from(raw_name) } else { raw_name.to_ascii_lowercase() };
            if !name.is_empty() && !value.is_empty() {
                out.push((name, String::from(value)));
            }
        }
    }
    out
}

/// Maximum recursive `var()` substitutions for one declaration. This bounds
/// hostile chains independently of the declaration and value-size limits.
const MAX_VAR_DEPTH: usize = 16;
/// Maximum expanded declaration size. `var()` can otherwise expand
/// exponentially even with a small stylesheet.
const MAX_VAR_BYTES: usize = 64 * 1024;

fn lookup_var<'a>(vars: &'a [(String, String)], name: &str) -> Option<&'a str> {
    vars.iter().rev().find(|(have, _)| have == name).map(|(_, value)| value.as_str()).filter(|value| !value.trim().is_empty())
}

fn set_custom(vars: &mut Vec<(String, String)>, name: &str, raw: &str, parent: &[(String, String)]) {
    let value = raw.trim();
    let stored = if value.eq_ignore_ascii_case("initial") {
        // A guaranteed-invalid custom property. Keeping an explicit empty
        // entry also overrides an inherited value instead of reviving it.
        String::new()
    } else if value.eq_ignore_ascii_case("unset") || value.eq_ignore_ascii_case("inherit") {
        parent.iter().rev().find(|(have, _)| have == name).map_or_else(String::new, |(_, value)| value.clone())
    } else {
        String::from(value)
    };
    if let Some((_, slot)) = vars.iter_mut().find(|(have, _)| have == name) {
        *slot = stored;
    } else {
        vars.push((String::from(name), stored));
    }
}

fn has_var_function(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut quote = 0u8;
    let mut escaped = false;
    for i in 0..bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            continue;
        }
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = b;
            continue;
        }
        if (b == b'v' || b == b'V')
            && i + 4 <= bytes.len()
            && bytes[i + 1].eq_ignore_ascii_case(&b'a')
            && bytes[i + 2].eq_ignore_ascii_case(&b'r')
            && bytes[i + 3] == b'('
        {
            return true;
        }
    }
    false
}

/// Finds the `)` matching the `(` at `open`, skipping quoted strings and
/// parenthesised fallbacks.
fn matching_paren(value: &str, open: usize) -> Option<usize> {
    let bytes = value.as_bytes();
    let mut depth = 0i32;
    let mut quote = 0u8;
    let mut escaped = false;
    for i in open..bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            continue;
        }
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = b;
        } else if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// Splits `name, fallback` at the first top-level comma. Commas inside a
/// nested `var()` fallback or another function belong to that value.
fn split_var_args(args: &str) -> (&str, Option<&str>) {
    let bytes = args.as_bytes();
    let mut depth = 0i32;
    let mut quote = 0u8;
    let mut escaped = false;
    for i in 0..bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            continue;
        }
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = b;
        } else if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
        } else if b == b',' && depth == 0 {
            return (&args[..i], Some(&args[i + 1..]));
        }
    }
    (args, None)
}

fn resolve_var(name: &str, vars: &[(String, String)], stack: &mut Vec<String>, depth: usize) -> Option<String> {
    if depth >= MAX_VAR_DEPTH || stack.iter().any(|entry| entry == name) {
        return None;
    }
    let raw = lookup_var(vars, name)?;
    stack.push(String::from(name));
    let resolved = resolve_vars(raw, vars, stack, depth + 1);
    stack.pop();
    resolved
}

/// Substitutes every `var()` in `value` using the element's cascaded custom
/// properties. `None` means invalid at computed-value time: the caller drops
/// the declaration rather than passing a partially substituted string to a
/// property parser. Fallbacks are resolved recursively and may contain commas
/// or further `var()` references.
fn resolve_vars(value: &str, vars: &[(String, String)], stack: &mut Vec<String>, depth: usize) -> Option<String> {
    if depth > MAX_VAR_DEPTH || value.len() > MAX_VAR_BYTES {
        return None;
    }
    if !has_var_function(value) {
        return Some(String::from(value));
    }
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(value.len());
    let mut quote = 0u8;
    let mut escaped = false;
    let mut last = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
            i += 1;
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = b;
            i += 1;
            continue;
        }
        if (b == b'v' || b == b'V')
            && i + 4 <= bytes.len()
            && bytes[i + 1].eq_ignore_ascii_case(&b'a')
            && bytes[i + 2].eq_ignore_ascii_case(&b'r')
            && bytes[i + 3] == b'('
        {
            let close = matching_paren(value, i + 3)?;
            let (name, fallback) = split_var_args(&value[i + 4..close]);
            let name = name.trim();
            if !name.starts_with("--") {
                return None;
            }
            let replacement = resolve_var(name, vars, stack, depth).or_else(|| {
                let fallback = fallback?;
                resolve_vars(fallback, vars, stack, depth + 1)
            })?;
            out.push_str(&value[last..i]);
            out.push_str(&replacement);
            if out.len() > MAX_VAR_BYTES {
                return None;
            }
            last = close + 1;
            i = close + 1;
            continue;
        }
        i += 1;
    }
    out.push_str(&value[last..]);
    if out.len() > MAX_VAR_BYTES { None } else { Some(out) }
}

/// Applies one normal declaration after resolving `var()` against the element's
/// already-cascaded custom properties. Custom declarations are handled by the
/// cascade itself and never reach a property parser.
/// Extracts the first `url(...)` token from a background value. Quoted and
/// bare forms are accepted; data URLs are left to the network layer to refuse.
fn parse_url_value(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    let start = lower.find("url(")? + 4;
    let rest = value[start..].trim_start();
    let src = if let Some(stripped) = rest.strip_prefix('"') {
        &stripped[..stripped.find('"')?]
    } else if let Some(stripped) = rest.strip_prefix('\'') {
        &stripped[..stripped.find('\'')?]
    } else {
        rest[..rest.find(')')?].trim()
    };
    let src = src.trim();
    if src.is_empty() || src.len() > 2048 { None } else { Some(String::from(src)) }
}

fn parse_background_size(value: &str) -> BackgroundSize {
    let tokens: Vec<&str> = value.split_whitespace().collect();
    match tokens.as_slice() {
        [one] if one.eq_ignore_ascii_case("cover") => BackgroundSize::Cover,
        [one] if one.eq_ignore_ascii_case("contain") => BackgroundSize::Contain,
        [first, second] if first.trim() == "100%" && second.trim() == "100%" => BackgroundSize::Stretch,
        _ => BackgroundSize::Auto,
    }
}

fn parse_background_position(value: &str) -> [f32; 2] {
    let keyword = |token: &str| -> Option<f32> {
        match token.trim().to_ascii_lowercase().as_str() {
            "left" | "top" => Some(0.0),
            "center" => Some(50.0),
            "right" | "bottom" => Some(100.0),
            other => other.strip_suffix('%')?.parse::<f32>().ok().map(|v| v.clamp(0.0, 100.0)),
        }
    };
    let tokens: Vec<&str> = split_ws_top_level(value).into_iter().filter(|token| !token.is_empty()).collect();
    match tokens.as_slice() {
        [] => [0.0, 0.0],
        [one] => match one.to_ascii_lowercase().as_str() {
            "top" => [50.0, 0.0],
            "bottom" => [50.0, 100.0],
            _ => [keyword(one).unwrap_or(0.0), 50.0],
        },
        [x, y] => [keyword(x).unwrap_or(0.0), keyword(y).unwrap_or(50.0)],
        _ => [keyword(tokens[0]).unwrap_or(0.0), keyword(tokens[1]).unwrap_or(50.0)],
    }
}

/// CSS paints every comma-separated `background-image` layer; a hostile page
/// must not be able to make the browser keep an unbounded list.
pub(crate) const MAX_BACKGROUND_LAYERS: usize = 8;

fn split_background_layers(value: &str) -> Vec<&str> {
    split_top_level(value, ',')
}

/// Maps a CSS `background-*` layer index to a bitmap layer. A gradient declared
/// before the first bitmap occupies the first layer, so the bitmap indices shift
/// by one; CSS layer lists count gradients and bitmaps together.
/// CSS repeats a `background-size`/`-position`/`-repeat` list cyclically across
/// the layers, so one value applies to every layer.
fn cycle<'a>(values: &'a [&'a str], index: usize) -> Option<&'a str> {
    if values.is_empty() { None } else { Some(values[index % values.len()]) }
}

/// The number of `background-image` layers, counting the gradient layer.
fn background_layer_count(style: &Style) -> usize {
    1 + style.background_extra.len() + usize::from(style.gradient_above_images)
}

fn bitmap_layer_index(gradient_layer: bool, css_index: usize) -> Option<usize> {
    if gradient_layer { css_index.checked_sub(1) } else { Some(css_index) }
}

fn set_background_size(style: &mut Style, css_index: usize, size: BackgroundSize) {
    let Some(index) = bitmap_layer_index(style.gradient_above_images, css_index) else { return };
    if index == 0 {
        style.background_size = size;
    } else if let Some(extra) = style.background_extra.get_mut(index - 1) {
        extra.size = size;
    }
}

fn set_background_repeat(style: &mut Style, css_index: usize, repeat: BackgroundRepeat) {
    let Some(index) = bitmap_layer_index(style.gradient_above_images, css_index) else { return };
    if index == 0 {
        style.background_repeat = repeat;
    } else if let Some(extra) = style.background_extra.get_mut(index - 1) {
        extra.repeat = repeat;
    }
}

fn set_background_position(style: &mut Style, css_index: usize, position: [f32; 2]) {
    let Some(index) = bitmap_layer_index(style.gradient_above_images, css_index) else { return };
    if index == 0 {
        style.background_position = position;
    } else if let Some(extra) = style.background_extra.get_mut(index - 1) {
        extra.position = position;
    }
}

/// `repeat`, `repeat-x`, `repeat-y`, `no-repeat`, `space` and `round`, plus the
/// two-keyword `repeat no-repeat` form. `None` means the value was invalid and
/// leaves the existing layer untouched, as CSS does.
fn parse_background_repeat(value: &str) -> Option<BackgroundRepeat> {
    let text = value.trim().to_ascii_lowercase();
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let axis = |token: &str| -> Option<bool> {
        match token {
            "repeat" | "space" | "round" => Some(true),
            "no-repeat" => Some(false),
            _ => None,
        }
    };
    match tokens.as_slice() {
        ["repeat-x"] => Some(BackgroundRepeat::RepeatX),
        ["repeat-y"] => Some(BackgroundRepeat::RepeatY),
        [one] => axis(one).map(|repeat| if repeat { BackgroundRepeat::Repeat } else { BackgroundRepeat::NoRepeat }),
        [x, y] => match (axis(x)?, axis(y)?) {
            (true, true) => Some(BackgroundRepeat::Repeat),
            (true, false) => Some(BackgroundRepeat::RepeatX),
            (false, true) => Some(BackgroundRepeat::RepeatY),
            (false, false) => Some(BackgroundRepeat::NoRepeat),
        },
        _ => None,
    }
}

/// One layer of the `background` shorthand, split into the parts the engine
/// models. Everything except `src` is optional so `background: red` does not
/// imply a fit or position.
struct ShorthandBackground {
    gradient: Option<Gradient>,
    src: Option<String>,
    color: Option<Color>,
    size: Option<BackgroundSize>,
    position: Option<[f32; 2]>,
    repeat: Option<BackgroundRepeat>,
}

/// Removes every `url(...)` from a shorthand layer so its remaining tokens can
/// be read as position, size and repeat without the URL body interfering.
fn strip_background_urls(value: &str) -> String {
    let mut out = String::new();
    let mut rest = value;
    loop {
        let lower = rest.to_ascii_lowercase();
        let Some(at) = lower.find("url(") else { break };
        out.push_str(&rest[..at]);
        let after = &rest[at + 4..];
        match after.find(')') {
            Some(close) => rest = &after[close + 1..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

fn parse_overflow(value: &str) -> Overflow {
    match value.trim().to_ascii_lowercase().as_str() {
        "hidden" => Overflow::Hidden,
        "clip" => Overflow::Clip,
        "auto" => Overflow::Auto,
        "scroll" => Overflow::Scroll,
        _ => Overflow::Visible,
    }
}

/// `content` for a generated box: a single quoted string is supported and
/// `none`/`normal` generate nothing. `attr()`, counters and URL content are not
/// modelled, so they generate nothing rather than wrong text.
fn parse_content(value: &str) -> Option<String> {
    let text = value.trim();
    if text.eq_ignore_ascii_case("none") || text.eq_ignore_ascii_case("normal") {
        return None;
    }
    let mut chars = text.chars();
    let quote = chars.next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for ch in chars {
        if escaped {
            out.push(match ch {
                'n' => '\n',
                't' => '\t',
                other => other,
            });
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

fn parse_background_shorthand(value: &str, em: f32, vw: f32) -> ShorthandBackground {
    let gradient = parse_gradient(value, em, vw);
    let src = parse_url_value(value);
    let mut out = ShorthandBackground { gradient, src, color: None, size: None, position: None, repeat: None };
    if out.gradient.is_some() {
        // Gradient stops are colours of their own, not a background colour.
        return out;
    }
    let rest = strip_background_urls(value);
    let mut words: Vec<&str> = Vec::new();
    for token in rest.split_whitespace() {
        if let Some(repeat) = parse_background_repeat(token) {
            if out.repeat.is_none() {
                out.repeat = Some(repeat);
            }
            continue;
        }
        if let Some(parsed) = parse_color(token) {
            if let Some(color) = parsed {
                out.color = Some(color);
            }
            continue;
        }
        words.push(token);
    }
    if !words.is_empty() {
        let joined = words.join(" ");
        let (position, size) = match joined.split_once('/') {
            Some((position, size)) => (position.trim(), Some(size.trim())),
            None => (joined.trim(), None),
        };
        if !position.is_empty() {
            out.position = Some(parse_background_position(position));
        }
        if let Some(size) = size.filter(|size| !size.is_empty()) {
            out.size = Some(parse_background_size(size));
        }
    }
    out
}

fn apply_declaration(style: &mut Style, name: &str, value: &str, parent_font: f32, vw: f32) {
    if name.starts_with("--") {
        return;
    }
    if has_var_function(value) {
        let mut stack = Vec::new();
        let Some(resolved) = resolve_vars(value, &style.vars, &mut stack, 0) else { return };
        if resolved.trim().is_empty() {
            return;
        }
        apply(style, name, &resolved, parent_font, vw);
    } else {
        apply(style, name, value, parent_font, vw);
    }
}

// -------------------------------------------------------------- value parsing

const MAX_LENGTH: f32 = 1_000_000.0;
const MAX_MATH_DEPTH: u32 = 12;

/// A parsed math value: a unitless number, or a length split into absolute and
/// percentage components.
#[derive(Clone, Copy, Debug, PartialEq)]
enum MathValue {
    Number(f32),
    Length { px: f32, pct: f32 },
}

/// Recursive-descent parser for `calc()`, `min()`, `max()` and `clamp()`.
/// Additions and subtractions combine lengths or numbers; multiplication and
/// division require a unitless operand, as the CSS spec does.
struct MathParser<'a> {
    text: &'a str,
    at: usize,
    em: f32,
    rem: f32,
    vw: f32,
    vh: f32,
    depth: u32,
}

impl MathParser<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.at..].chars().next()
    }

    fn skip(&mut self) {
        while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            self.at += 1;
        }
    }

    fn eat(&mut self, wanted: char) -> bool {
        self.skip();
        if self.peek() == Some(wanted) {
            self.at += wanted.len_utf8();
            true
        } else {
            false
        }
    }

    fn ident(&mut self) -> String {
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic() || c == '-') {
            self.at += 1;
        }
        String::from(&self.text[start..self.at])
    }

    /// A number token. The sign is handled by `factor`, so `1e-3` keeps its
    /// exponent sign but a leading `-` stays a unary operator.
    fn number(&mut self) -> Option<f32> {
        self.skip();
        let start = self.at;
        let bytes = self.text.as_bytes();
        let mut at = self.at;
        let mut digits = 0usize;
        while at < bytes.len() && bytes[at].is_ascii_digit() {
            at += 1;
            digits += 1;
        }
        if at < bytes.len() && bytes[at] == b'.' {
            let decimal = at;
            at += 1;
            while at < bytes.len() && bytes[at].is_ascii_digit() {
                at += 1;
                digits += 1;
            }
            if digits == 0 {
                at = decimal;
            }
        }
        if digits > 0 && at < bytes.len() && matches!(bytes[at], b'e' | b'E') {
            let mut exponent = at + 1;
            if exponent < bytes.len() && matches!(bytes[exponent], b'+' | b'-') {
                exponent += 1;
            }
            let first = exponent;
            while exponent < bytes.len() && bytes[exponent].is_ascii_digit() {
                exponent += 1;
            }
            if exponent > first {
                at = exponent;
            }
        }
        if digits == 0 {
            return None;
        }
        let value = self.text[start..at].parse::<f32>().ok()?;
        if !value.is_finite() {
            return None;
        }
        self.at = at;
        Some(value)
    }

    fn expr(&mut self) -> Option<MathValue> {
        if self.depth >= MAX_MATH_DEPTH {
            return None;
        }
        self.depth += 1;
        let result = self.expr_inner();
        self.depth -= 1;
        result
    }

    fn expr_inner(&mut self) -> Option<MathValue> {
        let mut value = self.term()?;
        loop {
            self.skip();
            match self.peek() {
                Some('+') => {
                    self.at += 1;
                    let right = self.term()?;
                    value = math_add(value, right, 1.0)?;
                }
                Some('-') => {
                    self.at += 1;
                    let right = self.term()?;
                    value = math_add(value, right, -1.0)?;
                }
                _ => return Some(value),
            }
        }
    }

    fn term(&mut self) -> Option<MathValue> {
        let mut value = self.factor()?;
        loop {
            self.skip();
            match self.peek() {
                Some('*') => {
                    self.at += 1;
                    let right = self.factor()?;
                    value = math_mul(value, right)?;
                }
                Some('/') => {
                    self.at += 1;
                    let right = self.factor()?;
                    value = math_div(value, right)?;
                }
                _ => return Some(value),
            }
        }
    }

    fn factor(&mut self) -> Option<MathValue> {
        self.skip();
        let negative = if self.eat('-') {
            true
        } else {
            self.eat('+');
            false
        };
        let mut value = if self.eat('(') {
            let value = self.expr()?;
            if !self.eat(')') {
                return None;
            }
            value
        } else if self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            let name = self.ident().to_ascii_lowercase();
            if !self.eat('(') {
                return None;
            }
            self.at -= 1;
            match name.as_str() {
                "calc" => {
                    let args = self.args()?;
                    if args.len() != 1 {
                        return None;
                    }
                    args[0]
                }
                "min" | "max" => {
                    let args = self.args()?;
                    if args.is_empty() {
                        return None;
                    }
                    self.pick(name == "max", &args)?
                }
                "clamp" => {
                    let args = self.args()?;
                    if args.len() != 3 {
                        return None;
                    }
                    let upper = self.pick(false, &[args[1], args[2]])?;
                    self.pick(true, &[args[0], upper])?
                }
                _ => return None,
            }
        } else {
            let number = self.number()?;
            let unit_start = self.at;
            while self.peek().is_some_and(|c| c.is_ascii_alphabetic() || c == '%') {
                self.at += 1;
            }
            let unit = &self.text[unit_start..self.at];
            if unit.is_empty() {
                MathValue::Number(number)
            } else {
                let px = match unit.to_ascii_lowercase().as_str() {
                    "px" => number,
                    "%" => return Some(MathValue::Length { px: 0.0, pct: number.clamp(-MAX_LENGTH, MAX_LENGTH) }),
                    "em" => number * self.em,
                    "rem" => number * self.rem,
                    "vw" => number * self.vw / 100.0,
                    "vh" => number * self.vh / 100.0,
                    "vmin" => number * self.vw.min(self.vh) / 100.0,
                    "vmax" => number * self.vw.max(self.vh) / 100.0,
                    "pt" => number * 4.0 / 3.0,
                    "pc" => number * 16.0,
                    "in" => number * 96.0,
                    "cm" => number * 96.0 / 2.54,
                    "mm" => number * 96.0 / 25.4,
                    "q" => number * 96.0 / 101.6,
                    "ex" | "ch" => number * self.em / 2.0,
                    _ => return None,
                };
                if !px.is_finite() {
                    return None;
                }
                MathValue::Length { px: px.clamp(-MAX_LENGTH, MAX_LENGTH), pct: 0.0 }
            }
        };
        if negative {
            value = math_neg(value)?;
        }
        Some(value)
    }

    fn args(&mut self) -> Option<Vec<MathValue>> {
        if !self.eat('(') {
            return None;
        }
        let mut args = Vec::new();
        loop {
            args.push(self.expr()?);
            if args.len() > 8 {
                return None;
            }
            if self.eat(',') {
                continue;
            }
            break;
        }
        if !self.eat(')') {
            return None;
        }
        Some(args)
    }

    /// `min`/`max` over like-typed arguments. Absolute lengths and percentage
    /// lengths compare exactly; a mixed list is compared at the viewport basis,
    /// and the winning argument keeps its own components so layout still
    /// applies the property's basis.
    fn pick(&self, want_max: bool, args: &[MathValue]) -> Option<MathValue> {
        let first = *args.first()?;
        match first {
            MathValue::Number(_) => {
                let mut best = first;
                for &arg in args {
                    let MathValue::Number(value) = arg else { return None };
                    let MathValue::Number(current) = best else { return None };
                    if (want_max && value > current) || (!want_max && value < current) {
                        best = arg;
                    }
                }
                Some(best)
            }
            MathValue::Length { .. } => {
                if args.iter().any(|arg| !matches!(arg, MathValue::Length { .. })) {
                    return None;
                }
                let all_absolute = args.iter().all(|arg| matches!(arg, MathValue::Length { pct, .. } if *pct == 0.0));
                let all_percent = args.iter().all(|arg| matches!(arg, MathValue::Length { px, .. } if *px == 0.0));
                let absolute = all_absolute || !all_percent;
                let mut best = first;
                let mut best_key = math_key(first, absolute, self.vw)?;
                for &arg in args {
                    let key = math_key(arg, absolute, self.vw)?;
                    if (want_max && key > best_key) || (!want_max && key < best_key) {
                        best = arg;
                        best_key = key;
                    }
                }
                Some(best)
            }
        }
    }
}

fn math_key(value: MathValue, absolute: bool, basis: f32) -> Option<f32> {
    match value {
        MathValue::Number(value) => Some(value),
        MathValue::Length { px, pct } => {
            if absolute {
                Some(px + if pct == 0.0 { 0.0 } else { basis * pct / 100.0 })
            } else {
                Some(pct)
            }
        }
    }
}

fn math_neg(value: MathValue) -> Option<MathValue> {
    match value {
        MathValue::Number(value) => Some(MathValue::Number(-value)),
        MathValue::Length { px, pct } => Some(MathValue::Length { px: -px, pct: -pct }),
    }
}

fn math_add(left: MathValue, right: MathValue, sign: f32) -> Option<MathValue> {
    match (left, right) {
        (MathValue::Number(a), MathValue::Number(b)) => Some(MathValue::Number(a + sign * b)),
        (MathValue::Length { px: ax, pct: ap }, MathValue::Length { px: bx, pct: bp }) => {
            let px = ax + sign * bx;
            let pct = ap + sign * bp;
            if px.is_finite() && pct.is_finite() {
                Some(MathValue::Length { px: px.clamp(-MAX_LENGTH, MAX_LENGTH), pct: pct.clamp(-MAX_LENGTH, MAX_LENGTH) })
            } else {
                None
            }
        }
        _ => None,
    }
}

fn math_mul(left: MathValue, right: MathValue) -> Option<MathValue> {
    match (left, right) {
        (MathValue::Number(a), MathValue::Number(b)) => Some(MathValue::Number(a * b)),
        (MathValue::Length { px, pct }, MathValue::Number(b)) | (MathValue::Number(b), MathValue::Length { px, pct }) => {
            Some(MathValue::Length { px: px * b, pct: pct * b })
        }
        _ => None,
    }
}

fn math_div(left: MathValue, right: MathValue) -> Option<MathValue> {
    let MathValue::Number(divisor) = right else { return None };
    if divisor == 0.0 || !divisor.is_finite() {
        return None;
    }
    match left {
        MathValue::Number(value) => Some(MathValue::Number(value / divisor)),
        MathValue::Length { px, pct } => Some(MathValue::Length { px: px / divisor, pct: pct / divisor }),
    }
}

/// Evaluates a top-level length math function. A unitless result is not a
/// length, so the declaration is rejected rather than coerced.
fn parse_math(value: &str, em: f32, rem: f32, vw: f32, vh: f32) -> Option<Len> {
    let lower = value.trim().to_ascii_lowercase();
    if !["calc(", "min(", "max(", "clamp("].iter().any(|name| lower.starts_with(name)) {
        return None;
    }
    let mut parser = MathParser { text: value.trim(), at: 0, em, rem, vw, vh, depth: 0 };
    let result = parser.expr()?;
    parser.skip();
    if parser.at != parser.text.len() {
        return None;
    }
    match result {
        MathValue::Number(_) => None,
        MathValue::Length { px, pct } => {
            if px == 0.0 && pct != 0.0 {
                Some(Len::Percent(pct))
            } else if pct == 0.0 {
                Some(Len::Px(px))
            } else {
                Some(Len::Calc(px, pct))
            }
        }
    }
}

/// Evaluates a unitless number, including `calc()`/`min()`/`max()`/`clamp()`.
/// Non-finite values are rejected so they cannot reach layout or paint.
pub fn parse_number_expr(value: &str) -> Option<f32> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    if ["calc(", "min(", "max(", "clamp("].iter().any(|name| lower.starts_with(name)) {
        let mut parser = MathParser { text: value, at: 0, em: 16.0, rem: 16.0, vw: 800.0, vh: 600.0, depth: 0 };
        let result = parser.expr()?;
        parser.skip();
        if parser.at != parser.text.len() {
            return None;
        }
        match result {
            MathValue::Number(number) if number.is_finite() => Some(number),
            _ => None,
        }
    } else {
        value.parse::<f32>().ok().filter(|number| number.is_finite())
    }
}

/// Splits on whitespace outside parentheses, so `calc(100% - 32px)` is one
/// shorthand token instead of three.
fn split_ws_top_level(value: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (index, ch) in value.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = (depth - 1).max(0),
            ch if ch.is_whitespace() && depth == 0 => {
                if start < index {
                    out.push(value[start..index].trim());
                }
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    if start < value.len() {
        out.push(value[start..].trim());
    }
    out.retain(|token| !token.is_empty());
    out
}

pub fn parse_length(value: &str, em: f32, rem: f32, vw: f32, vh: f32) -> Option<Len> {
    let value = value.trim();
    if value == "auto" || value == "none" || value == "normal" {
        return Some(Len::Auto);
    }
    if value == "0" {
        return Some(Len::Px(0.0));
    }
    if let Some(math) = parse_math(value, em, rem, vw, vh) {
        return Some(math);
    }
    let split = value.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))?;
    let (number, unit) = value.split_at(split);
    let n: f32 = number.parse().ok()?;
    // A stylesheet may contain `1e999px` or NaN. Keep every length finite and
    // bounded so layout arithmetic cannot overflow on hostile CSS.
    const MAX_LENGTH: f32 = 1_000_000.0;
    if !n.is_finite() {
        return None;
    }
    let n = n.clamp(-MAX_LENGTH, MAX_LENGTH);
    let px = |value: f32| {
        if value.is_finite() { Some(Len::Px(value.clamp(-MAX_LENGTH, MAX_LENGTH))) } else { None }
    };
    Some(match unit {
        "px" => px(n)?,
        "em" => px(n * em)?,
        "rem" => px(n * rem)?,
        "%" => Len::Percent(n),
        "pt" => px(n * 4.0 / 3.0)?,
        "vw" => px(n * vw / 100.0)?,
        "vh" => px(n * vh / 100.0)?,
        "ex" => px(n * em / 2.0)?,
        _ => return None,
    })
}

const NAMED: &[(&str, u32)] = &[
    ("black", 0x000000),
    ("white", 0xffffff),
    ("red", 0xff0000),
    ("green", 0x008000),
    ("blue", 0x0000ff),
    ("yellow", 0xffff00),
    ("orange", 0xffa500),
    ("purple", 0x800080),
    ("gray", 0x808080),
    ("grey", 0x808080),
    ("silver", 0xc0c0c0),
    ("maroon", 0x800000),
    ("navy", 0x000080),
    ("teal", 0x008080),
    ("lime", 0x00ff00),
    ("aqua", 0x00ffff),
    ("cyan", 0x00ffff),
    ("fuchsia", 0xff00ff),
    ("magenta", 0xff00ff),
    ("olive", 0x808000),
    ("pink", 0xffc0cb),
    ("brown", 0xa52a2a),
    ("gold", 0xffd700),
    ("coral", 0xff7f50),
    ("tomato", 0xff6347),
    ("crimson", 0xdc143c),
    ("indigo", 0x4b0082),
    ("violet", 0xee82ee),
    ("lightgray", 0xd3d3d3),
    ("lightgrey", 0xd3d3d3),
    ("darkgray", 0xa9a9a9),
    ("darkgrey", 0xa9a9a9),
    ("lightblue", 0xadd8e6),
    ("lightgreen", 0x90ee90),
    ("darkblue", 0x00008b),
    ("darkgreen", 0x006400),
    ("darkred", 0x8b0000),
    ("skyblue", 0x87ceeb),
    ("steelblue", 0x4682b4),
    ("whitesmoke", 0xf5f5f5),
    ("beige", 0xf5f5dc),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("salmon", 0xfa8072),
    ("turquoise", 0x40e0d0),
    ("royalblue", 0x4169e1),
    ("slategray", 0x708090),
    ("dimgray", 0x696969),
    ("rebeccapurple", 0x663399),
];

/// `None` for an unknown colour; `Some(None)` for `transparent`.
pub fn parse_color(value: &str) -> Option<Option<Color>> {
    // This runs for every matching declaration of every element. Trimming and
    // lowercasing into a fresh String, then collecting hex digits into a Vec,
    // allocated twice per colour on a class-heavy page. Parse the borrowed
    // slice instead: a 1,000-card document repeats the same few colours.
    let value = value.trim();
    if value.eq_ignore_ascii_case("transparent") {
        return Some(None);
    }
    if let Some(hex) = value.strip_prefix('#') {
        let digit = |index: usize| hex.as_bytes().get(index).and_then(|byte| (*byte as char).to_digit(16));
        let (r, g, b, a) = match hex.len() {
            3 => (digit(0)? * 17, digit(1)? * 17, digit(2)? * 17, 255),
            4 => (digit(0)? * 17, digit(1)? * 17, digit(2)? * 17, digit(3)? * 17),
            6 => (digit(0)? * 16 + digit(1)?, digit(2)? * 16 + digit(3)?, digit(4)? * 16 + digit(5)?, 255),
            8 => (digit(0)? * 16 + digit(1)?, digit(2)? * 16 + digit(3)?, digit(4)? * 16 + digit(5)?, digit(6)? * 16 + digit(7)?),
            _ => return None,
        };
        return Some(if a == 0 { None } else { Some(Color::rgba(r as u8, g as u8, b as u8, a as u8)) });
    }
    let rgba_prefix = value.get(..5).filter(|prefix| prefix.eq_ignore_ascii_case("rgba("));
    let rgb_prefix = value.get(..4).filter(|prefix| prefix.eq_ignore_ascii_case("rgb("));
    let inner = if rgba_prefix.is_some() {
        value.get(5..)
    } else if rgb_prefix.is_some() {
        value.get(4..)
    } else {
        None
    };
    if let Some(inner) = inner.and_then(|body| body.strip_suffix(')')) {
        let inner = inner.trim_start();
        let parts: Vec<&str> = inner.split([',', ' ', '/']).filter(|p| !p.is_empty()).take(5).collect();
        if !(3..=4).contains(&parts.len()) {
            return None;
        }
        let channel = |p: &str| -> Option<u8> {
            let v = match p.strip_suffix('%') {
                Some(pct) => pct.parse::<f32>().ok()? * 2.55,
                None => p.parse::<f32>().ok()?,
            };
            Some(v.clamp(0.0, 255.0) as u8)
        };
        let alpha = match parts.get(3) {
            Some(p) => match p.strip_suffix('%') {
                Some(pct) => (pct.parse::<f32>().ok()? * 2.55).clamp(0.0, 255.0) as u8,
                None => (p.parse::<f32>().ok()? * 255.0).clamp(0.0, 255.0) as u8,
            },
            None => 255,
        };
        if alpha == 0 {
            return Some(None);
        }
        return Some(Some(Color::rgba(channel(parts[0])?, channel(parts[1])?, channel(parts[2])?, alpha)));
    }
    NAMED.iter().find(|(name, _)| name.eq_ignore_ascii_case(value)).map(|(_, rgb)| Some(Color::hex(*rgb)))
}

/// Split on `separator` only at parenthesis depth zero, so colour functions and
/// `minmax()` arguments survive. Used by gradients and shadows.
fn split_top_level(value: &str, separator: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (index, ch) in value.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = (depth - 1).max(0),
            ch if ch == separator && depth == 0 => {
                out.push(value[start..index].trim());
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    out.push(value[start..].trim());
    out.retain(|part| !part.is_empty());
    out
}

fn color_and_rest(part: &str) -> Option<(&str, &str)> {
    let part = part.trim();
    if part.starts_with("rgb(") || part.starts_with("rgba(") {
        let close = part.find(')')?;
        return Some((&part[..=close], part[close + 1..].trim()));
    }
    match part.split_once(char::is_whitespace) {
        Some((color, rest)) => Some((color, rest.trim())),
        None => Some((part, "")),
    }
}

fn stop_offset(text: &str) -> Option<f32> {
    let text = text.trim();
    if let Some(percent) = text.strip_suffix('%') {
        return Some((percent.parse::<f32>().ok()? / 100.0).clamp(0.0, 1.0));
    }
    if text == "0" {
        return Some(0.0);
    }
    None
}

/// Parses `linear-gradient()` and `radial-gradient()` into two or more stops.
/// Colours may be hex, functional or named. Unsupported image layers return
/// `None` rather than producing a fake fill.
pub fn parse_gradient(value: &str, em: f32, vw: f32) -> Option<Gradient> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    let (kind, open) = if lower.starts_with("linear-gradient(") {
        (GradientKind::Linear { angle_deg: 180.0 }, "linear-gradient(".len())
    } else if lower.starts_with("radial-gradient(") {
        (GradientKind::Radial, "radial-gradient(".len())
    } else {
        let at = lower.find("linear-gradient(")?;
        let start = at + "linear-gradient(".len();
        let close = value[start..].find(')')? + start;
        return parse_gradient(&value[at..=close], em, vw);
    };
    let close = value.rfind(')').filter(|&end| end >= open)?;
    let parts = split_top_level(&value[open..close], ',');
    if parts.len() < 2 {
        return None;
    }
    let mut kind = kind;
    let mut first_stop = 0usize;
    let prelude = parts[0].trim();
    if parse_color(prelude).is_none() {
        first_stop = 1;
        let prelude = prelude.to_ascii_lowercase();
        if prelude.starts_with("to ") {
            let angle = match prelude.as_str() {
                "to top" => 0.0,
                "to right" => 90.0,
                "to bottom" => 180.0,
                "to left" => 270.0,
                "to top right" | "to right top" => 45.0,
                "to bottom right" | "to right bottom" => 135.0,
                "to bottom left" | "to left bottom" => 225.0,
                "to top left" | "to left top" => 315.0,
                _ => 180.0,
            };
            kind = GradientKind::Linear { angle_deg: angle };
        } else if let Some(angle) = prelude.strip_suffix("deg") {
            if let Ok(angle) = angle.trim().parse::<f32>() {
                kind = GradientKind::Linear { angle_deg: angle };
            }
        } else if prelude.starts_with("circle") || prelude.starts_with("ellipse") || prelude.contains(" at ") {
            kind = GradientKind::Radial;
        } else if parse_color(parts[0].split_whitespace().next().unwrap_or("")).is_none() {
            // A bare angle without a unit is invalid CSS; keep the default.
            let _ = em;
            let _ = vw;
        }
    }
    let mut raw: Vec<(Option<f32>, Color)> = Vec::new();
    for part in parts.iter().skip(first_stop) {
        let (color_text, rest) = color_and_rest(part)?;
        let color = parse_color(color_text)??;
        raw.push((stop_offset(rest), color));
    }
    if raw.len() < 2 {
        return None;
    }
    if raw[0].0.is_none() {
        raw[0].0 = Some(0.0);
    }
    let last = raw.len() - 1;
    if raw[last].0.is_none() {
        raw[last].0 = Some(1.0);
    }
    let mut at = 0;
    while at < raw.len() {
        if raw[at].0.is_some() {
            at += 1;
            continue;
        }
        let start = at;
        while at < raw.len() && raw[at].0.is_none() {
            at += 1;
        }
        let left = raw[start.saturating_sub(1)].0.unwrap_or(0.0);
        let right = raw[at.min(raw.len() - 1)].0.unwrap_or(1.0);
        let span = (at - start + 1) as f32;
        for (offset, entry) in raw[start..at].iter_mut().enumerate() {
            entry.0 = Some(left + (right - left) * (offset + 1) as f32 / span);
        }
    }
    let mut stops: Vec<(f32, Color)> = raw.into_iter().map(|(offset, color)| (offset.unwrap_or(0.0), color)).collect();
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    Some(Gradient { kind, stops, phase: 0.0 })
}

fn parse_transform(value: &str, em: f32, vw: f32) -> Vec<TransformOp> {
    let mut out = Vec::new();
    let lower = value.to_ascii_lowercase();
    let mut at = 0usize;
    while let Some(open_rel) = lower[at..].find('(') {
        let open = at + open_rel;
        let name = lower[at..open].trim().trim_start_matches(|c| c == ';' || c == ' ');
        let Some(close_rel) = lower[open..].find(')') else { break };
        let close = open + close_rel;
        let body = &value[open + 1..close];
        let args: Vec<&str> = body.split([',', ' ']).filter(|part| !part.trim().is_empty()).collect();
        let len = |text: &str| parse_length(text, em, 16.0, vw, 800.0).unwrap_or(Len::Auto);
        match name {
            "translate" => {
                let x = len(args.first().copied().unwrap_or("0"));
                let y = if args.len() > 1 { len(args[1]) } else { Len::Px(0.0) };
                out.push(TransformOp::Translate(x, y));
            }
            "translatex" => out.push(TransformOp::Translate(len(args.first().copied().unwrap_or("0")), Len::Px(0.0))),
            "translatey" => out.push(TransformOp::Translate(Len::Px(0.0), len(args.first().copied().unwrap_or("0")))),
            "scale" => {
                let x = args.first().and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
                let y = args.get(1).and_then(|v| v.parse::<f32>().ok()).unwrap_or(x);
                out.push(TransformOp::Scale(x, y));
            }
            "scalex" => out.push(TransformOp::Scale(args.first().and_then(|v| v.parse().ok()).unwrap_or(1.0), 1.0)),
            "scaley" => out.push(TransformOp::Scale(1.0, args.first().and_then(|v| v.parse().ok()).unwrap_or(1.0))),
            "rotate" => {
                let angle = args.first().copied().unwrap_or("0").trim();
                let deg = angle.strip_suffix("deg").and_then(|v| v.parse::<f32>().ok()).unwrap_or_else(|| {
                    angle.strip_suffix("rad").and_then(|v| v.parse::<f32>().ok()).map(|r| r * 180.0 / core::f32::consts::PI).unwrap_or(0.0)
                });
                out.push(TransformOp::Rotate(deg));
            }
            "matrix" if args.len() >= 6 => {
                let mut values = [0.0f32; 6];
                for (slot, arg) in values.iter_mut().zip(args.iter()) {
                    *slot = arg.parse().unwrap_or(0.0);
                }
                out.push(TransformOp::Matrix(Affine {
                    a: values[0],
                    b: values[1],
                    c: values[2],
                    d: values[3],
                    e: values[4],
                    f: values[5],
                }));
            }
            _ => {}
        }
        at = close + 1;
    }
    out
}

// ---------------------------------------------------------- animations

/// Splits whitespace-separated animation tokens while keeping a function such
/// as `cubic-bezier(0.2, 0.8, 0.2, 1)` in one piece.
fn animation_tokens(value: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (index, ch) in value.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = (depth - 1).max(0),
            ch if ch.is_whitespace() && depth == 0 => {
                if start < index {
                    tokens.push(value[start..index].trim());
                }
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    if start < value.len() {
        tokens.push(value[start..].trim());
    }
    tokens.retain(|token| !token.is_empty());
    tokens
}

fn parse_time_ms(token: &str) -> Option<f32> {
    let token = token.trim();
    let (number, scale) = if let Some(value) = token.strip_suffix("ms") {
        (value, 1.0)
    } else if let Some(value) = token.strip_suffix('s') {
        (value, 1000.0)
    } else {
        return None;
    };
    let value: f32 = number.trim().parse().ok()?;
    if !value.is_finite() {
        return None;
    }
    // A whole day is the largest delay the browser honours; anything beyond is
    // clamped so the animation clock cannot overflow.
    Some((value * scale).clamp(-86_400_000.0, 86_400_000.0))
}

fn parse_timing(token: &str) -> Option<TimingFunction> {
    let lower = token.trim().to_ascii_lowercase();
    Some(match lower.as_str() {
        "linear" => TimingFunction::Linear,
        "ease" => TimingFunction::Ease,
        "ease-in" => TimingFunction::EaseIn,
        "ease-out" => TimingFunction::EaseOut,
        "ease-in-out" => TimingFunction::EaseInOut,
        "step-start" => TimingFunction::Steps(1, true),
        "step-end" => TimingFunction::Steps(1, false),
        _ => {
            if let Some(args) = lower.strip_prefix("cubic-bezier(").and_then(|rest| rest.strip_suffix(')')) {
                let values: Vec<f32> = args.split(',').filter_map(|part| part.trim().parse().ok()).collect();
                match values.as_slice() {
                    [x1, y1, x2, y2] if values.iter().all(|value| value.is_finite()) => {
                        TimingFunction::CubicBezier(x1.clamp(0.0, 1.0), *y1, x2.clamp(0.0, 1.0), *y2)
                    }
                    _ => return None,
                }
            } else if let Some(args) = lower.strip_prefix("steps(").and_then(|rest| rest.strip_suffix(')')) {
                let mut parts = args.split(',');
                let count: u32 = parts.next()?.trim().parse().ok()?;
                let position = parts.next().unwrap_or("end").trim();
                TimingFunction::Steps(count.clamp(1, 1000), matches!(position, "start" | "jump-start" | "jump-both"))
            } else {
                return None;
            }
        }
    })
}

fn parse_animation_group(group: &str) -> Animation {
    let mut animation = Animation::default();
    let mut duration_set = false;
    for token in animation_tokens(group) {
        if let Some(ms) = parse_time_ms(token) {
            if duration_set {
                animation.delay_ms = ms;
            } else {
                animation.duration_ms = ms.max(0.0);
                duration_set = true;
            }
            continue;
        }
        if let Some(timing) = parse_timing(token) {
            animation.timing = timing;
            continue;
        }
        match token.to_ascii_lowercase().as_str() {
            "infinite" => {
                animation.iterations = f32::INFINITY;
                continue;
            }
            "normal" => {
                animation.direction = AnimationDirection::Normal;
                continue;
            }
            "reverse" => {
                animation.direction = AnimationDirection::Reverse;
                continue;
            }
            "alternate" => {
                animation.direction = AnimationDirection::Alternate;
                continue;
            }
            "alternate-reverse" => {
                animation.direction = AnimationDirection::AlternateReverse;
                continue;
            }
            "forwards" => {
                animation.fill = AnimationFill::Forwards;
                continue;
            }
            "backwards" => {
                animation.fill = AnimationFill::Backwards;
                continue;
            }
            "both" => {
                animation.fill = AnimationFill::Both;
                continue;
            }
            "none" => {
                animation.fill = AnimationFill::None;
                continue;
            }
            "running" => {
                animation.play_state = PlayState::Running;
                continue;
            }
            "paused" => {
                animation.play_state = PlayState::Paused;
                continue;
            }
            _ => {}
        }
        if let Ok(count) = token.parse::<f32>() {
            if count.is_finite() && count >= 0.0 {
                animation.iterations = count;
                continue;
            }
        }
        animation.name = String::from(token.trim_matches(['"', '\'']));
    }
    animation
}

fn parse_animations(value: &str) -> Vec<Animation> {
    split_top_level(value, ',').iter().map(|group| parse_animation_group(group)).filter(|animation| !animation.name.is_empty()).collect()
}

fn animation_slots<'a>(style: &Style, value: &'a str) -> Vec<(Animation, &'a str)> {
    split_top_level(value, ',')
        .into_iter()
        .enumerate()
        .map(|(index, token)| (style.animations.get(index).cloned().unwrap_or_default(), token))
        .collect()
}

fn parse_transition_group(group: &str) -> Option<Transition> {
    let mut transition = Transition::default();
    let mut duration_set = false;
    let mut property_set = false;
    for token in animation_tokens(group) {
        let lower = token.trim().to_ascii_lowercase();
        if lower == "none" {
            return None;
        }
        if let Some(ms) = parse_time_ms(token) {
            if duration_set {
                transition.delay_ms = ms;
            } else {
                transition.duration_ms = ms.max(0.0);
                duration_set = true;
            }
            continue;
        }
        if let Some(timing) = parse_timing(token) {
            transition.timing = timing;
            continue;
        }
        if lower == "all" || lower.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
            transition.property = lower;
            property_set = true;
        }
    }
    if !property_set && !duration_set {
        return None;
    }
    Some(transition)
}

fn parse_transitions(value: &str) -> Vec<Transition> {
    if value.trim().eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    split_top_level(value, ',').into_iter().filter_map(parse_transition_group).collect()
}

fn transition_slots<'a>(style: &Style, value: &'a str) -> Vec<(Transition, &'a str)> {
    let tokens = split_top_level(value, ',');
    // A longhand list may be shorter than the existing set: `transition-delay:
    // 50ms` after two properties updates the first delay and leaves the second
    // intact instead of truncating the transition list.
    let count = style.transitions.len().max(tokens.len());
    (0..count).map(|index| (style.transitions.get(index).cloned().unwrap_or_default(), tokens.get(index).copied().unwrap_or(""))).collect()
}

fn set_transition_token(transition: &mut Transition, property: &str, token: &str) {
    match property {
        "transition-property" => transition.property = token.trim().to_ascii_lowercase(),
        "transition-duration" => {
            if let Some(ms) = parse_time_ms(token) {
                transition.duration_ms = ms.max(0.0);
            }
        }
        "transition-delay" => {
            if let Some(ms) = parse_time_ms(token) {
                transition.delay_ms = ms;
            }
        }
        "transition-timing-function" => {
            if let Some(timing) = parse_timing(token) {
                transition.timing = timing;
            }
        }
        _ => {}
    }
}

/// Properties the transition engine can interpolate. `all` expands to this
/// list; unsupported names are kept in the cascade but never start a frame.
const TRANSITION_PROPERTIES: &[&str] = &[
    "width",
    "height",
    "opacity",
    "color",
    "background-color",
    "background",
    "transform",
    "box-shadow",
    "border-color",
    "border-radius",
    "border-width",
    "margin",
    "padding",
    "gap",
    "font-size",
];

fn transitionable(property: &str) -> bool {
    property == "all" || TRANSITION_PROPERTIES.contains(&property)
}

fn color_lerp(from: Color, to: Color, t: f32) -> Color {
    from.lerp(to, (t.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
}

/// Whether `property` changes between two computed styles in a way the
/// transition engine can interpolate.
pub fn transition_differs(from: &Style, to: &Style, property: &str) -> bool {
    let differs = |name: &str| -> bool {
        match name {
            "width" => from.width != to.width && lerp_len(from.width, to.width, 0.5).is_some(),
            "height" => from.height != to.height && lerp_len(from.height, to.height, 0.5).is_some(),
            "opacity" => from.opacity != to.opacity,
            "color" => from.color != to.color,
            "background-color" | "background" => from.gradient.is_none() && to.gradient.is_none() && from.background != to.background,
            "transform" => from.transform != to.transform,
            "box-shadow" => from.shadow != to.shadow,
            "border-color" => from.border_color != to.border_color,
            "border-radius" => from.radius != to.radius,
            "border-width" => from.border_w != to.border_w,
            "margin" => from.margin != to.margin,
            "padding" => from.padding != to.padding,
            "gap" => from.gap != to.gap,
            "font-size" => from.font_px != to.font_px,
            _ => false,
        }
    };
    if property == "all" { TRANSITION_PROPERTIES.iter().any(|name| differs(name)) } else { transitionable(property) && differs(property) }
}

/// Writes the interpolated value of one animated property into `out`, which is
/// otherwise the target style. `t` is already eased.
pub fn apply_transition(out: &mut Style, from: &Style, to: &Style, property: &str, t: f32) {
    if property == "all" {
        for name in TRANSITION_PROPERTIES {
            apply_transition(out, from, to, name, t);
        }
        return;
    }
    match property {
        "width" => {
            if let Some(value) = lerp_len(from.width, to.width, t) {
                out.width = value;
            }
        }
        "height" => {
            if let Some(value) = lerp_len(from.height, to.height, t) {
                out.height = value;
            }
        }
        "opacity" => out.opacity = lerp(from.opacity, to.opacity, t),
        "color" => out.color = color_lerp(from.color, to.color, t),
        "background-color" | "background" => {
            if from.gradient.is_none() && to.gradient.is_none() {
                if let (Some(a), Some(b)) = (from.background, to.background) {
                    out.background = Some(color_lerp(a, b, t));
                } else {
                    out.background = if t < 0.5 { from.background } else { to.background };
                }
            }
        }
        "transform" => out.transform = interpolate_transform(&from.transform, &to.transform, t),
        "box-shadow" => {
            let empty = Shadow { dx: 0.0, dy: 0.0, blur: 0.0, spread: 0.0, color: Color::TRANSPARENT };
            let a = from.shadow.unwrap_or(empty);
            let b = to.shadow.unwrap_or(empty);
            out.shadow = Some(Shadow {
                dx: lerp(a.dx, b.dx, t),
                dy: lerp(a.dy, b.dy, t),
                blur: lerp(a.blur, b.blur, t),
                spread: lerp(a.spread, b.spread, t),
                color: color_lerp(a.color, b.color, t),
            });
        }
        "border-color" => out.border_color = color_lerp(from.border_color, to.border_color, t),
        "border-radius" => out.radius = lerp_sides(from.radius, to.radius, t),
        "border-width" => out.border_w = lerp_sides(from.border_w, to.border_w, t),
        "margin" => out.margin = lerp_sides(from.margin, to.margin, t),
        "padding" => out.padding = lerp_sides(from.padding, to.padding, t),
        "gap" => out.gap = lerp(from.gap, to.gap, t),
        "font-size" => out.font_px = lerp(from.font_px, to.font_px, t),
        _ => {}
    }
}

fn len_text(len: Len) -> String {
    match len {
        Len::Px(value) => format!("{value:.1}px"),
        Len::Percent(value) => format!("{value:.1}%"),
        Len::Calc(px, pct) => format!("calc({px:.1}px + {pct:.1}%)"),
        Len::Auto => String::from("auto"),
    }
}

/// Human-readable value for transition logging. Only the properties a fixture
/// can assert need precise text; the rest name themselves.
pub fn transition_value_text(style: &Style, property: &str) -> String {
    match property {
        "width" => len_text(style.width),
        "height" => len_text(style.height),
        "opacity" => format!("{:.2}", style.opacity),
        "background-color" | "background" => match style.background {
            Some(color) => format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b()),
            None => String::from("none"),
        },
        "color" => format!("#{:02x}{:02x}{:02x}", style.color.r(), style.color.g(), style.color.b()),
        "border-color" => format!("#{:02x}{:02x}{:02x}", style.border_color.r(), style.border_color.g(), style.border_color.b()),
        "transform" => format!("{}op", style.transform.len()),
        "box-shadow" => {
            if style.shadow.is_some() {
                String::from("shadow")
            } else {
                String::from("none")
            }
        }
        _ => String::from(property),
    }
}

fn set_animation_token(animation: &mut Animation, property: &str, token: &str) {
    match property {
        "animation-name" => animation.name = String::from(token.trim().trim_matches(['"', '\''])),
        "animation-duration" => {
            if let Some(ms) = parse_time_ms(token) {
                animation.duration_ms = ms.max(0.0);
            }
        }
        "animation-delay" => {
            if let Some(ms) = parse_time_ms(token) {
                animation.delay_ms = ms;
            }
        }
        "animation-timing-function" => {
            if let Some(timing) = parse_timing(token) {
                animation.timing = timing;
            }
        }
        "animation-iteration-count" => {
            if token.trim().eq_ignore_ascii_case("infinite") {
                animation.iterations = f32::INFINITY;
            } else if let Ok(count) = token.trim().parse::<f32>() {
                if count.is_finite() && count >= 0.0 {
                    animation.iterations = count;
                }
            }
        }
        "animation-direction" => {
            animation.direction = match token.trim().to_ascii_lowercase().as_str() {
                "reverse" => AnimationDirection::Reverse,
                "alternate" => AnimationDirection::Alternate,
                "alternate-reverse" => AnimationDirection::AlternateReverse,
                _ => AnimationDirection::Normal,
            }
        }
        "animation-fill-mode" => {
            animation.fill = match token.trim().to_ascii_lowercase().as_str() {
                "forwards" => AnimationFill::Forwards,
                "backwards" => AnimationFill::Backwards,
                "both" => AnimationFill::Both,
                _ => AnimationFill::None,
            }
        }
        "animation-play-state" => {
            animation.play_state = if token.trim().eq_ignore_ascii_case("paused") { PlayState::Paused } else { PlayState::Running };
        }
        _ => {}
    }
}

/// The iteration progress (already eased) for an animation at `elapsed_ms`.
fn iteration_progress(animation: &Animation, elapsed_ms: f64) -> f32 {
    let duration = animation.duration_ms.max(0.0001) as f64;
    let raw = elapsed_ms.max(0.0) / duration;
    let iteration = raw as i64;
    let local = raw - iteration as f64;
    let progress = match animation.direction {
        AnimationDirection::Normal => local,
        AnimationDirection::Reverse => 1.0 - local,
        AnimationDirection::Alternate => {
            if (iteration as i64) % 2 == 0 {
                local
            } else {
                1.0 - local
            }
        }
        AnimationDirection::AlternateReverse => {
            if (iteration as i64) % 2 == 0 {
                1.0 - local
            } else {
                local
            }
        }
    };
    animation.timing.ease(progress as f32)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn len_components(len: Len) -> Option<(f32, f32)> {
    match len {
        Len::Px(value) => Some((value, 0.0)),
        Len::Percent(value) => Some((0.0, value)),
        Len::Calc(px, pct) => Some((px, pct)),
        Len::Auto => None,
    }
}

fn make_len(px: f32, pct: f32) -> Len {
    if pct == 0.0 { Len::Px(px) } else { Len::Calc(px, pct) }
}

fn lerp_len(a: Len, b: Len, t: f32) -> Option<Len> {
    if a == Len::Auto && b == Len::Auto {
        return Some(Len::Auto);
    }
    let (ax, ap) = if a == Len::Auto { (0.0, 0.0) } else { len_components(a)? };
    let (bx, bp) = if b == Len::Auto { (0.0, 0.0) } else { len_components(b)? };
    Some(make_len(lerp(ax, bx, t), lerp(ap, bp, t)))
}

fn lerp_sides(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t), lerp(a[3], b[3], t)]
}

/// Interpolates two transforms. Matching function lists interpolate argument by
/// argument (so a rotation turns the short way); `none` is treated as the
/// identity counterpart of the other list.
fn interpolate_transform(from: &[TransformOp], to: &[TransformOp], t: f32) -> Vec<TransformOp> {
    let identity = |op: &TransformOp| match *op {
        TransformOp::Translate(_, _) => TransformOp::Translate(Len::Px(0.0), Len::Px(0.0)),
        TransformOp::Scale(_, _) => TransformOp::Scale(1.0, 1.0),
        TransformOp::Rotate(_) => TransformOp::Rotate(0.0),
        TransformOp::Matrix(_) => TransformOp::Matrix(Affine::IDENTITY),
    };
    let (left, right): (Vec<TransformOp>, Vec<TransformOp>) = if from.is_empty() {
        (to.iter().map(identity).collect(), to.to_vec())
    } else if to.is_empty() {
        (from.to_vec(), from.iter().map(identity).collect())
    } else if from.len() == to.len() {
        (from.to_vec(), to.to_vec())
    } else {
        // Different function lists cannot be interpolated op by op. Holding the
        // destination for the second half matches CSS's discrete fallback.
        return if t < 0.5 { from.to_vec() } else { to.to_vec() };
    };
    let mut out = Vec::with_capacity(left.len());
    for (a, b) in left.iter().zip(right.iter()) {
        out.push(match (a, b) {
            (TransformOp::Translate(ax, ay), TransformOp::Translate(bx, by)) => {
                let x = lerp_len(*ax, *bx, t).unwrap_or(*ax);
                let y = lerp_len(*ay, *by, t).unwrap_or(*ay);
                TransformOp::Translate(x, y)
            }
            (TransformOp::Scale(ax, ay), TransformOp::Scale(bx, by)) => TransformOp::Scale(lerp(*ax, *bx, t), lerp(*ay, *by, t)),
            (TransformOp::Rotate(a), TransformOp::Rotate(b)) => TransformOp::Rotate(lerp(*a, *b, t)),
            (TransformOp::Matrix(a), TransformOp::Matrix(b)) => TransformOp::Matrix(Affine {
                a: lerp(a.a, b.a, t),
                b: lerp(a.b, b.b, t),
                c: lerp(a.c, b.c, t),
                d: lerp(a.d, b.d, t),
                e: lerp(a.e, b.e, t),
                f: lerp(a.f, b.f, t),
            }),
            _ => {
                if t < 0.5 {
                    a.clone()
                } else {
                    b.clone()
                }
            }
        });
    }
    out
}

fn keyframe_style(base: &Style, declarations: &[(String, String)], viewport_w: f32) -> Style {
    let mut style = base.clone();
    for (name, value) in declarations {
        apply_declaration(&mut style, name, value, base.font_px, viewport_w);
    }
    style
}

/// Blends every property the engine knows how to interpolate between two
/// fully-applied keyframe styles. Everything else is discrete at 50%.
fn blend_sampled(from: &Style, to: &Style, t: f32) -> Style {
    let discrete = if t < 0.5 { from } else { to };
    let mut out = discrete.clone();
    out.opacity = lerp(from.opacity, to.opacity, t);
    out.transform = interpolate_transform(&from.transform, &to.transform, t);
    out.color = from.color.lerp(to.color, (t.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
    out.border_color = from.border_color.lerp(to.border_color, (t.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
    if from.background != to.background {
        match (from.background, to.background) {
            (Some(a), Some(b)) => out.background = Some(a.lerp(b, (t.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)),
            _ => out.background = discrete.background,
        }
    }
    out.margin = lerp_sides(from.margin, to.margin, t);
    out.padding = lerp_sides(from.padding, to.padding, t);
    out.border_w = lerp_sides(from.border_w, to.border_w, t);
    out.radius = lerp_sides(from.radius, to.radius, t);
    out.gap = lerp(from.gap, to.gap, t);
    out.font_px = lerp(from.font_px, to.font_px, t);
    let phase =
        lerp(from.gradient.as_ref().map_or(0.0, |gradient| gradient.phase), to.gradient.as_ref().map_or(0.0, |gradient| gradient.phase), t);
    if let Some(gradient) = out.gradient.as_mut() {
        gradient.phase = phase;
    }
    if let Some(value) = lerp_len(from.width, to.width, t) {
        out.width = value;
    }
    if let Some(value) = lerp_len(from.height, to.height, t) {
        out.height = value;
    }
    if let Some(value) = lerp_len(from.min_width, to.min_width, t) {
        out.min_width = value;
    }
    if let Some(value) = lerp_len(from.max_width, to.max_width, t) {
        out.max_width = value;
    }
    for index in 0..4 {
        if let Some(value) = lerp_len(from.inset[index], to.inset[index], t) {
            out.inset[index] = value;
        }
    }
    out
}

/// Properties the animation engine can put on screen. An animation whose
/// keyframes only change unsupported properties (for example
/// `background-position`) must not keep requesting frames forever.
fn animatable_declaration(name: &str) -> bool {
    matches!(
        name,
        "opacity"
            | "transform"
            | "color"
            | "background"
            | "background-color"
            | "background-image"
            | "background-position"
            | "border-color"
            | "border-radius"
            | "box-shadow"
            | "width"
            | "height"
            | "min-width"
            | "max-width"
            | "margin"
            | "margin-top"
            | "margin-right"
            | "margin-bottom"
            | "margin-left"
            | "padding"
            | "padding-top"
            | "padding-right"
            | "padding-bottom"
            | "padding-left"
            | "border"
            | "border-top"
            | "border-right"
            | "border-bottom"
            | "border-left"
            | "border-width"
            | "inset"
            | "top"
            | "right"
            | "bottom"
            | "left"
            | "gap"
            | "grid-gap"
            | "column-gap"
            | "font-size"
            | "display"
    )
}

fn keyframes_are_animatable(keyframes: &Keyframes) -> bool {
    keyframes.frames.iter().any(|frame| frame.declarations.iter().any(|(name, _)| animatable_declaration(name)))
}

/// Copies the fields named by a keyframe declaration from the sampled style
/// onto the accumulating animated style. Applying only declared properties lets
/// an element run several animations whose property sets do not overlap.
fn copy_animated_field(out: &mut Style, sampled: &Style, name: &str) {
    let side = [
        "margin-top",
        "margin-right",
        "margin-bottom",
        "margin-left",
        "padding-top",
        "padding-right",
        "padding-bottom",
        "padding-left",
        "top",
        "right",
        "bottom",
        "left",
    ]
    .iter()
    .position(|candidate| *candidate == name);
    match name {
        "opacity" => out.opacity = sampled.opacity,
        "transform" => out.transform = sampled.transform.clone(),
        "color" => out.color = sampled.color,
        "background" | "background-color" | "background-image" | "background-position" => {
            out.background = sampled.background;
            out.gradient = sampled.gradient.clone();
            out.background_image = sampled.background_image.clone();
            out.background_size = sampled.background_size;
            out.background_position = sampled.background_position;
            out.background_repeat = sampled.background_repeat;
            out.background_extra = sampled.background_extra.clone();
            out.gradient_above_images = sampled.gradient_above_images;
        }
        "border-color" => out.border_color = sampled.border_color,
        "border" | "border-top" | "border-right" | "border-bottom" | "border-left" => {
            out.border_w = sampled.border_w;
            out.border_color = sampled.border_color;
        }
        "border-width" => out.border_w = sampled.border_w,
        "border-radius" => out.radius = sampled.radius,
        "box-shadow" => out.shadow = sampled.shadow,
        "width" => out.width = sampled.width,
        "height" => out.height = sampled.height,
        "min-width" => out.min_width = sampled.min_width,
        "max-width" => out.max_width = sampled.max_width,
        "margin" => out.margin = sampled.margin,
        "padding" => out.padding = sampled.padding,
        "inset" => out.inset = sampled.inset,
        "gap" | "grid-gap" | "column-gap" => out.gap = sampled.gap,
        "font-size" => out.font_px = sampled.font_px,
        "display" => out.display = sampled.display,
        _ => {
            if let Some(index) = side {
                if index < 4 {
                    out.margin[index] = sampled.margin[index];
                } else if index < 8 {
                    out.padding[index - 4] = sampled.padding[index - 4];
                } else {
                    out.inset[index - 8] = sampled.inset[index - 8];
                }
            }
        }
    }
}

fn sample_keyframes(base: &Style, keyframes: &Keyframes, progress: f32, viewport_w: f32) -> Style {
    let frames = &keyframes.frames;
    let lower = frames.iter().rev().find(|frame| frame.offset <= progress);
    let upper = frames.iter().find(|frame| frame.offset >= progress);
    match (lower, upper) {
        (Some(lower), Some(upper)) => {
            let span = (upper.offset - lower.offset).max(0.0001);
            let from = keyframe_style(base, &lower.declarations, viewport_w);
            let to = keyframe_style(base, &upper.declarations, viewport_w);
            blend_sampled(&from, &to, ((progress - lower.offset) / span).clamp(0.0, 1.0))
        }
        (Some(lower), None) => keyframe_style(base, &lower.declarations, viewport_w),
        (None, Some(upper)) => {
            // A keyframe list starting after 0% takes its start value from the
            // element's underlying style, exactly as `from { }` would.
            let to = keyframe_style(base, &upper.declarations, viewport_w);
            blend_sampled(base, &to, (progress / upper.offset.max(0.0001)).clamp(0.0, 1.0))
        }
        (None, None) => base.clone(),
    }
}

/// Applies every running animation to the computed styles. Returns how many
/// animations were sampled and whether another frame is still needed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnimationFrame {
    pub applied: usize,
    pub running: bool,
}

/// Applies animations to one element. `style` must be the element's cascaded
/// style, not a previously animated frame: a page that keeps a reusable frame
/// buffer restores animated elements from the cascade first.
pub fn apply_animations_to(style: &mut Style, keyframes: &[Keyframes], epoch_ms: u64, now_ms: u64, viewport_w: f32) -> AnimationFrame {
    let mut applied = 0usize;
    let mut running = false;
    if !style.animations.is_empty() {
        let base = style.clone();
        for animation in &base.animations {
            if !animation.running() {
                continue;
            }
            let Some(frames) = keyframes.iter().rev().find(|entry| entry.name == animation.name) else { continue };
            if frames.frames.is_empty() || !keyframes_are_animatable(frames) {
                continue;
            }
            let start = epoch_ms as f64 + animation.delay_ms as f64;
            let total = animation.duration_ms as f64 * animation.iterations as f64;
            let end = start + total;
            let now = now_ms as f64;
            let elapsed = if now < start {
                running = true;
                if !matches!(animation.fill, AnimationFill::Backwards | AnimationFill::Both) {
                    continue;
                }
                0.0
            } else if now >= end {
                if !matches!(animation.fill, AnimationFill::Forwards | AnimationFill::Both) {
                    continue;
                }
                (total - 0.001).max(0.0)
            } else {
                running = true;
                now - start
            };
            if animation.play_state == PlayState::Paused {
                continue;
            }
            let progress = iteration_progress(animation, elapsed);
            let sampled = sample_keyframes(&base, frames, progress, viewport_w);
            // Later animations in the list win for every property they touch;
            // each animation copies only the fields its keyframes declare.
            for frame in &frames.frames {
                for (name, _) in &frame.declarations {
                    copy_animated_field(style, &sampled, name);
                }
            }
            applied += 1;
        }
        // With no matching keyframe list the cascaded style is left untouched,
        // so an unknown animation name never blanks a property.
    }
    AnimationFrame { applied, running }
}

/// Applies every running animation to a complete cascaded style slice.
#[cfg(test)]
pub fn apply_animations(styles: &mut [Style], keyframes: &[Keyframes], epoch_ms: u64, now_ms: u64, viewport_w: f32) -> AnimationFrame {
    let mut total = AnimationFrame::default();
    for style in styles.iter_mut() {
        let frame = apply_animations_to(style, keyframes, epoch_ms, now_ms, viewport_w);
        total.applied += frame.applied;
        total.running |= frame.running;
    }
    total
}

fn parse_shadow(value: &str, em: f32, vw: f32) -> Option<Shadow> {
    if value.trim() == "none" {
        return None;
    }
    let first = split_top_level(value, ',').first().copied()?;
    let lower = first.to_ascii_lowercase();
    let color = if let Some(start) = lower.find("rgb") {
        let close = first[start..].find(')')? + start;
        parse_color(&first[start..=close])??
    } else {
        first.split_whitespace().filter_map(parse_color).next_back().flatten().unwrap_or(Color::rgba(0, 0, 0, 85))
    };
    let mut lengths = Vec::new();
    for token in split_ws_top_level(first) {
        if let Some(px) = parse_length(token, em, 16.0, vw, 800.0).and_then(|length| length.at(vw)) {
            lengths.push(px);
        }
    }
    if lengths.len() < 2 {
        return None;
    }
    Some(Shadow {
        dx: lengths[0],
        dy: lengths[1],
        blur: lengths.get(2).copied().unwrap_or(0.0).max(0.0),
        spread: lengths.get(3).copied().unwrap_or(0.0),
        color,
    })
}

/// `align-items` / `align-self` keywords. `normal` stretches, as it does for
/// grid and flex items.
fn cross_keyword(value: &str) -> Cross {
    match value.split_whitespace().next().unwrap_or("") {
        "center" => Cross::Center,
        "flex-start" | "start" | "self-start" => Cross::Start,
        "flex-end" | "end" | "self-end" => Cross::End,
        _ => Cross::Stretch,
    }
}

/// `justify-items` / `justify-self` keywords. Space distribution is a
/// container-only value, so those keywords fall back to start here.
fn justify_keyword(value: &str) -> Justify {
    match value.split_whitespace().next().unwrap_or("") {
        "center" => Justify::Center,
        "end" | "flex-end" | "right" | "self-end" => Justify::End,
        "stretch" | "normal" => Justify::Stretch,
        _ => Justify::Start,
    }
}

/// Parses one `grid-row` / `grid-column` line list: `<start> / <end>`,
/// `<start> / span N`, or `span N`. Start lines are 1-based; 0 means auto.
fn parse_grid_line(value: &str) -> (i32, i32) {
    fn part(token: &str) -> (i32, i32) {
        let token = token.trim();
        if let Some(rest) = token.strip_prefix("span") {
            return (0, rest.trim().parse::<i32>().unwrap_or(1).clamp(1, 64));
        }
        match token.parse::<i32>() {
            Ok(line) if line >= 1 => (line.clamp(1, 64), 1),
            _ => (0, 1),
        }
    }
    let mut lines = value.split('/').map(str::trim);
    let (start, span) = part(lines.next().unwrap_or(""));
    if let Some(end) = lines.next() {
        let (end_start, end_span) = part(end);
        if start > 0 && end_start > start {
            return (start, (end_start - start).clamp(1, 64));
        }
        if end_span > 1 {
            return (start, end_span);
        }
    }
    (start, span)
}

fn parse_tracks(value: &str, em: f32, vw: f32, nesting: u32) -> (Vec<Track>, Option<f32>) {
    if nesting > MAX_TRACK_DEPTH {
        return (Vec::new(), None);
    }
    let mut tracks = Vec::new();
    let mut auto_min = None;
    let mut rest = value.trim();
    while !rest.is_empty() {
        if let Some(inner) = rest.strip_prefix("repeat(") {
            let mut depth = 1;
            let end = inner
                .bytes()
                .position(|b| {
                    depth += (b == b'(') as i32 - (b == b')') as i32;
                    depth == 0
                })
                .unwrap_or(inner.len());
            let body = &inner[..end];
            rest = inner[(end + 1).min(inner.len())..].trim_start();
            let Some((count, spec)) = body.split_once(',') else { continue };
            let (count, spec) = (count.trim(), spec.trim());
            if count == "auto-fit" || count == "auto-fill" {
                if let Some(min) = spec.strip_prefix("minmax(").and_then(|s| s.split(',').next()) {
                    if let Some(px) = parse_length(min, em, 16.0, vw, 800.0).and_then(|length| length.at(vw)) {
                        auto_min = Some(px.max(1.0));
                    }
                }
            } else if let Ok(n) = count.parse::<usize>() {
                let (inner_tracks, _) = parse_tracks(spec, em, vw, nesting + 1);
                for _ in 0..n.min(24) {
                    tracks.extend(inner_tracks.iter().copied());
                }
            }
            continue;
        }
        let end =
            if rest.starts_with("minmax(") { rest.find(')').map_or(rest.len(), |e| e + 1) } else { rest.find(' ').unwrap_or(rest.len()) };
        let token = &rest[..end];
        rest = rest[end..].trim_start();
        if let Some(inner) = token.strip_prefix("minmax(") {
            let upper = inner.trim_end_matches(')').split(',').nth(1).unwrap_or("auto").trim();
            tracks.push(track_of(upper, em, vw));
        } else {
            tracks.push(track_of(token, em, vw));
        }
        if tracks.len() >= 24 {
            break;
        }
    }
    (tracks, auto_min)
}

fn track_of(token: &str, em: f32, vw: f32) -> Track {
    if let Some(fr) = token.strip_suffix("fr") {
        return Track::Fr(fr.parse().unwrap_or(1.0));
    }
    match parse_length(token, em, 16.0, vw, 800.0) {
        Some(Len::Px(px)) => Track::Px(px),
        Some(Len::Percent(p)) => Track::Percent(p),
        Some(Len::Calc(px, pct)) => Track::Px(px + vw * pct / 100.0),
        _ => Track::Auto,
    }
}

/// Applies one declaration to `style`. `parent_font` is the parent's font size
/// (for `em` on `font-size` itself).
fn apply(style: &mut Style, name: &str, value: &str, parent_font: f32, vw: f32) {
    // Vendor-prefixed aliases name the same properties; `-webkit-animation`
    // must animate exactly like `animation`.
    let name = name.strip_prefix("-webkit-").unwrap_or(name);
    let em = style.font_px;
    let len = |v: &str| parse_length(v, em, 16.0, vw, 800.0);
    let px = |v: &str| len(v).and_then(|length| length.at(vw));
    let sides = |v: &str, auto: &mut bool| -> Option<[f32; 4]> {
        let list: Vec<&str> = split_ws_top_level(v);
        let get = |token: &str, auto: &mut bool| -> Option<f32> {
            if token == "auto" {
                *auto = true;
                return Some(0.0);
            }
            match len(token)? {
                Len::Auto => Some(0.0),
                length => length.at(vw),
            }
        };
        let values: Option<Vec<f32>> = list.iter().map(|t| get(t, auto)).collect();
        let v = values?;
        Some(match v.len() {
            1 => [v[0], v[0], v[0], v[0]],
            2 => [v[0], v[1], v[0], v[1]],
            3 => [v[0], v[1], v[2], v[1]],
            4 => [v[0], v[1], v[2], v[3]],
            _ => return None,
        })
    };
    match name {
        "display" => {
            style.display = match value.split_whitespace().next().unwrap_or("") {
                "none" => Display::None,
                "block" | "flow-root" => Display::Block,
                "inline" => Display::Inline,
                "inline-block" | "inline-flex" | "inline-grid" => Display::InlineBlock,
                "list-item" => Display::ListItem,
                "flex" => Display::Flex,
                "grid" => Display::Grid,
                "table" => Display::Table,
                "table-row" => Display::TableRow,
                "table-cell" => Display::TableCell,
                "contents" => Display::Block,
                _ => style.display,
            }
        }
        "color" => {
            if let Some(Some(color)) = parse_color(value) {
                style.color = color;
            }
        }
        "content" => style.content = parse_content(value),
        "overflow" => {
            let overflow = parse_overflow(value);
            style.overflow_x = overflow;
            style.overflow_y = overflow;
        }
        "overflow-x" => style.overflow_x = parse_overflow(value),
        "overflow-y" => style.overflow_y = parse_overflow(value),
        "background-color" => {
            if let Some(color) = parse_color(value) {
                style.background = color;
            }
        }
        "background" => {
            // The shorthand resets background-clip and every background layer,
            // exactly as CSS does.
            style.background_clip = BackgroundClip::BorderBox;
            style.background_image = None;
            style.background_extra.clear();
            style.background_size = BackgroundSize::Auto;
            style.background_position = [0.0, 0.0];
            style.background_repeat = BackgroundRepeat::Repeat;
            style.gradient = None;
            style.gradient_above_images = false;
            for layer in split_background_layers(value) {
                let parsed = parse_background_shorthand(layer, em, vw);
                if let Some(gradient) = parsed.gradient {
                    if style.gradient.is_none() {
                        style.background = gradient.stops.first().map(|(_, color)| *color);
                        style.gradient = Some(gradient);
                    }
                    continue;
                }
                if let Some(color) = parsed.color {
                    style.background = Some(color);
                }
                let Some(src) = parsed.src else { continue };
                let (size, position, repeat) = (
                    parsed.size.unwrap_or(BackgroundSize::Auto),
                    parsed.position.unwrap_or([0.0, 0.0]),
                    parsed.repeat.unwrap_or(BackgroundRepeat::Repeat),
                );
                if style.background_image.is_none() {
                    style.background_image = Some(src);
                    style.background_size = size;
                    style.background_position = position;
                    style.background_repeat = repeat;
                } else if style.background_extra.len() < MAX_BACKGROUND_LAYERS {
                    style.background_extra.push(BackgroundLayer { src, size, position, repeat });
                }
            }
        }
        "background-image" => {
            style.background_image = None;
            style.background_extra.clear();
            style.gradient = None;
            style.gradient_above_images = false;
            for layer in split_background_layers(value) {
                if layer.eq_ignore_ascii_case("none") {
                    continue;
                }
                if let Some(gradient) = parse_gradient(layer, em, vw) {
                    if style.gradient.is_none() {
                        // A gradient before the first bitmap is an overlay.
                        style.gradient_above_images = style.background_image.is_none();
                        style.gradient = Some(gradient);
                    }
                    continue;
                }
                let Some(src) = parse_url_value(layer) else { continue };
                if style.background_image.is_none() {
                    style.background_image = Some(src);
                } else if style.background_extra.len() < MAX_BACKGROUND_LAYERS {
                    style.background_extra.push(BackgroundLayer {
                        src,
                        size: style.background_size,
                        position: style.background_position,
                        repeat: style.background_repeat,
                    });
                }
            }
        }
        "background-size" => {
            let values = split_background_layers(value);
            for index in 0..background_layer_count(style) {
                if let Some(layer) = cycle(&values, index) {
                    let size = parse_background_size(layer);
                    set_background_size(style, index, size);
                }
            }
        }
        "background-repeat" => {
            let values = split_background_layers(value);
            for index in 0..background_layer_count(style) {
                let repeat = cycle(&values, index).and_then(parse_background_repeat);
                if let Some(repeat) = repeat {
                    set_background_repeat(style, index, repeat);
                }
            }
        }
        "background-position" => {
            let values = split_background_layers(value);
            for index in 0..background_layer_count(style) {
                if let Some(layer) = cycle(&values, index) {
                    let position = parse_background_position(layer);
                    set_background_position(style, index, position);
                }
            }
            // Only the horizontal percentage is meaningful for the gradient
            // phase the renderer implements. A percentage shifts the sampled
            // gradient; `background-size` is still not modelled for gradients.
            let phase = (style.background_position[0] / 400.0).clamp(0.0, 0.25);
            if let Some(gradient) = style.gradient.as_mut() {
                // A full 0..100% shift would slide the gradient off a box
                // that is not twice as wide; a quarter-range shift keeps all
                // of the colours on screen while the animation still moves.
                gradient.phase = phase;
            }
        }
        "background-clip" | "-webkit-background-clip" => {
            style.background_clip = match value.trim().to_ascii_lowercase().as_str() {
                "text" => BackgroundClip::Text,
                "padding-box" => BackgroundClip::PaddingBox,
                "content-box" => BackgroundClip::ContentBox,
                _ => BackgroundClip::BorderBox,
            };
        }
        // The vendor prefix is stripped above, so this arm serves both spellings.
        "text-fill-color" => match parse_color(value) {
            Some(Some(color)) => style.text_fill = Some(color),
            Some(None) => style.text_fill = Some(Color::TRANSPARENT),
            None => {}
        },
        "transition" => {
            style.transitions = parse_transitions(value);
        }
        "transition-property" | "transition-duration" | "transition-delay" | "transition-timing-function" => {
            let slots = transition_slots(style, value);
            style.transitions = slots
                .into_iter()
                .map(|(mut transition, token)| {
                    if !token.is_empty() {
                        set_transition_token(&mut transition, name, token);
                    }
                    transition
                })
                .collect();
        }
        "font-size" => {
            let size = match value {
                "xx-small" => Some(9.0),
                "x-small" => Some(10.0),
                "small" => Some(13.0),
                "medium" => Some(16.0),
                "large" => Some(18.0),
                "x-large" => Some(24.0),
                "xx-large" => Some(32.0),
                "smaller" => Some(parent_font * 0.83),
                "larger" => Some(parent_font * 1.2),
                other => match parse_length(other, parent_font, 16.0, vw, 800.0) {
                    Some(Len::Px(p)) => Some(p),
                    Some(Len::Percent(p)) => Some(parent_font * p / 100.0),
                    Some(Len::Calc(px, pct)) => Some(px + parent_font * pct / 100.0),
                    _ => None,
                },
            };
            if let Some(size) = size {
                style.font_px = size.clamp(4.0, 200.0);
            }
        }
        "font-weight" => style.bold = value == "bold" || value == "bolder" || value.parse::<u32>().is_ok_and(|w| w >= 600),
        "font-style" => style.italic = value == "italic" || value == "oblique",
        "font-family" => style.mono = value.to_ascii_lowercase().contains("mono") || value.to_ascii_lowercase().contains("courier"),
        "text-decoration" | "text-decoration-line" => style.underline = value.contains("underline"),
        "text-align" => {
            style.align = match value {
                "center" => TextAlign::Center,
                "right" | "end" => TextAlign::Right,
                _ => TextAlign::Left,
            }
        }
        "margin" => {
            let mut auto = false;
            if let Some(v) = sides(value, &mut auto) {
                style.margin = v;
                style.margin_auto = auto;
            }
        }
        "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
            let index = ["margin-top", "margin-right", "margin-bottom", "margin-left"].iter().position(|n| *n == name).unwrap_or(0);
            if value == "auto" {
                style.margin_auto |= index % 2 == 1;
            } else if let Some(p) = px(value) {
                style.margin[index] = p;
            }
        }
        "padding" => {
            let mut auto = false;
            if let Some(v) = sides(value, &mut auto) {
                style.padding = v;
            }
        }
        "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => {
            let index = ["padding-top", "padding-right", "padding-bottom", "padding-left"].iter().position(|n| *n == name).unwrap_or(0);
            if let Some(p) = px(value) {
                style.padding[index] = p;
            }
        }
        "border" | "border-top" | "border-right" | "border-bottom" | "border-left" => {
            let mut width = None;
            let mut none = false;
            for token in split_ws_top_level(value) {
                if matches!(token, "none" | "hidden") {
                    none = true;
                } else if let Some(p) = px(token) {
                    width = Some(p);
                } else if matches!(token, "thin" | "medium" | "thick") {
                    width = Some(match token {
                        "thin" => 1.0,
                        "medium" => 3.0,
                        _ => 5.0,
                    });
                } else if let Some(parsed) = parse_color(token) {
                    // `transparent` is a colour, not "leave the previous one":
                    // the border keeps its width and paints nothing.
                    style.border_color = parsed.unwrap_or_else(|| style.border_color.with_alpha(0));
                }
            }
            let w = if none { 0.0 } else { width.unwrap_or(3.0) };
            match name {
                "border" => style.border_w = [w; 4],
                "border-top" => style.border_w[0] = w,
                "border-right" => style.border_w[1] = w,
                "border-bottom" => style.border_w[2] = w,
                _ => style.border_w[3] = w,
            }
        }
        "border-color" => match parse_color(value.split_whitespace().next().unwrap_or("")) {
            Some(Some(color)) => style.border_color = color,
            Some(None) => style.border_color = style.border_color.with_alpha(0),
            None => {}
        },
        "border-width" => {
            if let Some(p) = px(value.split_whitespace().next().unwrap_or("")) {
                style.border_w = [p; 4];
            }
        }
        "border-radius" => {
            let horizontal = value.split('/').next().unwrap_or(value);
            let values: Vec<f32> = split_ws_top_level(horizontal).into_iter().filter_map(px).collect();
            style.radius = match values.as_slice() {
                [a] => [*a; 4],
                [a, b] => [*a, *b, *a, *b],
                [a, b, c] => [*a, *b, *c, *b],
                [a, b, c, d, ..] => [*a, *b, *c, *d],
                _ => style.radius,
            };
        }
        "width" => style.width = len(value).unwrap_or(Len::Auto),
        "min-width" => style.min_width = len(value).unwrap_or(Len::Auto),
        "max-width" => style.max_width = len(value).unwrap_or(Len::Auto),
        "height" => style.height = len(value).unwrap_or(Len::Auto),
        "min-height" => style.min_height = len(value).unwrap_or(Len::Auto),
        "max-height" => style.max_height = len(value).unwrap_or(Len::Auto),
        "line-height" => {
            style.line_height = match parse_number_expr(value) {
                Some(factor) => Some(factor * style.font_px),
                None => match parse_length(value, style.font_px, 16.0, vw, 800.0) {
                    Some(Len::Px(p)) => Some(p),
                    Some(Len::Percent(p)) => Some(style.font_px * p / 100.0),
                    Some(Len::Calc(px, pct)) => Some(px + style.font_px * pct / 100.0),
                    _ => None,
                },
            }
        }
        "white-space" => {
            style.pre = matches!(value, "pre" | "pre-wrap" | "pre-line");
            style.nowrap = matches!(value, "nowrap" | "pre");
        }
        "flex-direction" => style.column = value.starts_with("column"),
        "flex-grow" => style.grow = parse_number_expr(value).unwrap_or(0.0),
        "flex-shrink" => style.shrink = parse_number_expr(value).unwrap_or(1.0),
        "flex-basis" => style.basis = len(value).unwrap_or(Len::Auto),
        "flex-wrap" => {
            style.wrap = match value {
                "wrap" => Wrap::Wrap,
                "wrap-reverse" => Wrap::WrapReverse,
                _ => Wrap::NoWrap,
            }
        }
        "flex" => {
            let parts = split_ws_top_level(value);
            match parts.first().copied().unwrap_or("") {
                "auto" => {
                    style.grow = 1.0;
                    style.shrink = 1.0;
                    style.basis = Len::Auto;
                }
                "none" => {
                    style.grow = 0.0;
                    style.shrink = 0.0;
                    style.basis = Len::Auto;
                }
                "initial" => {
                    style.grow = 0.0;
                    style.shrink = 1.0;
                    style.basis = Len::Auto;
                }
                _ => {
                    let mut grow = None;
                    let mut shrink = None;
                    let mut basis = None;
                    for token in &parts {
                        if basis.is_none() {
                            if let Some(number) = parse_number_expr(token) {
                                if grow.is_none() {
                                    grow = Some(number);
                                } else if shrink.is_none() {
                                    shrink = Some(number);
                                }
                                continue;
                            }
                        }
                        if basis.is_none() {
                            basis = Some(len(token).unwrap_or(Len::Auto));
                        }
                    }
                    if grow.is_some() || shrink.is_some() {
                        style.grow = grow.unwrap_or(0.0);
                        style.shrink = shrink.unwrap_or(1.0);
                        style.basis = basis.unwrap_or(Len::Px(0.0));
                    } else if let Some(value) = basis {
                        // `flex: <length-percentage>` is `1 1 <value>`; a bare
                        // percentage basis is common on flex search fields.
                        style.grow = 1.0;
                        style.shrink = 1.0;
                        style.basis = value;
                    }
                }
            }
            style.grow = style.grow.max(0.0);
            style.shrink = style.shrink.max(0.0);
        }
        "justify-content" => {
            style.justify = match value {
                "center" => Justify::Center,
                "flex-end" | "end" => Justify::End,
                "space-between" => Justify::SpaceBetween,
                "space-around" | "space-evenly" => Justify::SpaceAround,
                _ => Justify::Start,
            }
        }
        "align-items" => style.cross = cross_keyword(value),
        "align-self" => style.align_self = Some(cross_keyword(value)),
        "justify-items" => style.justify_items = justify_keyword(value),
        "justify-self" => style.justify_self = Some(justify_keyword(value)),
        "align-content" => {
            style.align_content = match value {
                "center" => AlignContent::Center,
                "flex-end" | "end" => AlignContent::End,
                "space-between" => AlignContent::SpaceBetween,
                "space-around" | "space-evenly" => AlignContent::SpaceAround,
                "stretch" => AlignContent::Stretch,
                _ => AlignContent::Start,
            }
        }
        "gap" | "grid-gap" | "column-gap" => {
            if let Some(p) = px(split_ws_top_level(value).last().copied().unwrap_or("")) {
                style.gap = p;
            }
        }
        "grid-template-columns" => {
            let (tracks, auto) = parse_tracks(value, em, vw, 0);
            style.columns = tracks;
            style.auto_columns = auto;
        }
        "grid-template-rows" => style.rows = parse_tracks(value, em, vw, 0).0,
        "grid-row" => {
            let (start, span) = parse_grid_line(value);
            style.row_start = start;
            style.row_span = span;
        }
        "grid-column" => {
            let (start, span) = parse_grid_line(value);
            style.col_start = start;
            style.col_span = span;
        }
        "grid-area" => {
            // row-start / column-start / row-end / column-end. The two-value
            // form used by layered hero grids only sets the start lines.
            let lines: Vec<&str> = value.split('/').map(str::trim).collect();
            let (row_start, row_span) = parse_grid_line(lines.first().copied().unwrap_or(""));
            let (col_start, col_span) = parse_grid_line(lines.get(1).copied().unwrap_or(""));
            style.row_start = row_start;
            style.row_span = row_span;
            style.col_start = col_start;
            style.col_span = col_span;
            let end_line = |token: &str| token.parse::<i32>().ok().filter(|n| *n >= 1);
            if let (Some(start), Some(end)) =
                (end_line(lines.first().copied().unwrap_or("")), end_line(lines.get(2).copied().unwrap_or("")))
            {
                if end > start {
                    style.row_span = (end - start).clamp(1, 64);
                }
            }
            if let (Some(start), Some(end)) = (end_line(lines.get(1).copied().unwrap_or("")), end_line(lines.get(3).copied().unwrap_or("")))
            {
                if end > start {
                    style.col_span = (end - start).clamp(1, 64);
                }
            }
        }
        "list-style" | "list-style-type" => style.list_none = value.starts_with("none"),
        "visibility" => style.hidden = value == "hidden" || value == "collapse",
        "position" => {
            style.position = match value {
                "relative" => Position::Relative,
                "absolute" => Position::Absolute,
                "fixed" => Position::Fixed,
                _ => Position::Static,
            }
        }
        "top" | "right" | "bottom" | "left" => {
            let index = ["top", "right", "bottom", "left"].iter().position(|n| *n == name).unwrap_or(0);
            style.inset[index] = len(value).unwrap_or(Len::Auto);
        }
        "inset" => {
            let values: Vec<Len> = split_ws_top_level(value).into_iter().filter_map(len).collect();
            style.inset = match values.as_slice() {
                [a] => [*a; 4],
                [a, b] => [*a, *b, *a, *b],
                [a, b, c] => [*a, *b, *c, *b],
                [a, b, c, d, ..] => [*a, *b, *c, *d],
                _ => style.inset,
            };
        }
        "z-index" => style.z_index = parse_number_expr(value).map_or(0, |v| v as i32),
        "opacity" => style.opacity = parse_number_expr(value).unwrap_or(1.0).clamp(0.0, 1.0),
        "transform" => style.transform = parse_transform(value, em, vw),
        "transform-origin" => {
            let parts: Vec<Len> = split_ws_top_level(value).into_iter().filter_map(|v| parse_length(v, em, 16.0, vw, 800.0)).collect();
            if let Some(first) = parts.first() {
                style.transform_origin[0] = *first;
            }
            if let Some(second) = parts.get(1) {
                style.transform_origin[1] = *second;
            }
        }
        "box-shadow" => style.shadow = parse_shadow(value, em, vw),
        "animation" => {
            style.animations = parse_animations(value);
        }
        "animation-name"
        | "animation-duration"
        | "animation-delay"
        | "animation-timing-function"
        | "animation-iteration-count"
        | "animation-direction"
        | "animation-fill-mode"
        | "animation-play-state" => {
            let slots = animation_slots(style, value);
            style.animations = slots
                .into_iter()
                .map(|(mut animation, token)| {
                    set_animation_token(&mut animation, name, token);
                    animation
                })
                .collect();
        }
        _ => {}
    }
}

/// Recursion bounds for hostile stylesheets. Each nesting level of `@media` or
/// `repeat()` adds stack frames, and a selector's descendant compounds recurse
/// during matching; unbounded input would otherwise exhaust the kernel stack.
const MAX_MEDIA_DEPTH: u32 = 8;
const MAX_SELECTOR_PARTS: usize = 64;
const MAX_TRACK_DEPTH: u32 = 8;
/// Allocation bounds for a hostile stylesheet. A valid page needs nowhere near
/// these limits, while an 8 MiB body full of `a:b;` pairs must not expand into
/// millions of heap strings inside the kernel.
const MAX_RULES: usize = 4000;
const MAX_SELECTORS_PER_RULE: usize = 256;
const MAX_COMPOUND_PARTS: usize = 64;
const MAX_DECLARATIONS_PER_RULE: usize = 256;
const MAX_DECLARATION_PIECES: usize = 1024;
const MAX_DECLARATIONS_TOTAL: usize = 8192;
const MAX_KEYFRAMES: usize = 64;
const MAX_KEYFRAME_STEPS: usize = 64;
/// Upper bound on selector-matching steps per computed document. Without it a
/// maximum-size page and stylesheet can run hundreds of millions of
/// comparisons inside the kernel; past the budget, later rules are ignored.
const MAX_MATCH_STEPS: u64 = 50_000_000;

const USER_AGENT_SHEET: &str = "
html, body, div, p, blockquote, pre, section, article, aside, header, footer, nav, main, form, fieldset, address, figure, figcaption, details, summary, center, hgroup, legend { display: block }
head, script, style, title, meta, link, base, template, noscript, area, datalist, param, source, track { display: none }
body { margin: 8px }
p, ul, ol, dl, blockquote, pre, figure, fieldset, table { margin-top: 1em; margin-bottom: 1em }
ul ul, ul ol, ol ul, ol ol { margin-top: 0; margin-bottom: 0 }
h1 { display: block; font-size: 2em; font-weight: bold; margin-top: 0.67em; margin-bottom: 0.67em }
h2 { display: block; font-size: 1.5em; font-weight: bold; margin-top: 0.83em; margin-bottom: 0.83em }
h3 { display: block; font-size: 1.17em; font-weight: bold; margin-top: 1em; margin-bottom: 1em }
h4 { display: block; font-weight: bold; margin-top: 1.33em; margin-bottom: 1.33em }
h5 { display: block; font-size: 0.83em; font-weight: bold; margin-top: 1.67em; margin-bottom: 1.67em }
h6 { display: block; font-size: 0.67em; font-weight: bold; margin-top: 2.33em; margin-bottom: 2.33em }
ul, ol, dir, menu { display: block; padding-left: 40px }
li { display: list-item }
dl { display: block } dt { display: block } dd { display: block; margin-left: 40px }
blockquote { margin-left: 40px; margin-right: 40px }
pre, code, kbd, samp, tt { font-family: monospace }
pre { display: block; white-space: pre }
b, strong, th { font-weight: bold }
i, em, cite, var, dfn { font-style: italic }
u, ins { text-decoration: underline }
small { font-size: 0.83em }
sub, sup { font-size: 0.83em }
a { color: #0645ad; text-decoration: underline }
mark { background-color: #ffff00 }
hr { display: block; margin-top: 0.5em; margin-bottom: 0.5em; border-top: 1px solid #888888; height: 0 }
table { display: table; border-spacing: 2px }
tr, thead, tbody, tfoot { display: table-row }
thead, tbody, tfoot { display: block }
td, th { display: table-cell; padding: 1px }
th { text-align: center }
caption { display: block; text-align: center }
img { display: inline }
button, input, select, textarea { display: inline-block }
center { text-align: center }
";

/// A selector together with the rule and sheet it came from.
#[derive(Clone, Copy)]
struct SelectorRef<'a> {
    selector: &'a Selector,
    rule: &'a Rule,
    sheet: usize,
    order: usize,
    uid: usize,
}

/// Selectors bucketed by the most selective part of their rightmost compound.
/// A node only has to be tested against selectors that could match it, instead
/// of every rule in every stylesheet (a quadratic cost on real pages).
struct SelectorIndex<'a> {
    ids: BTreeMap<&'a str, Vec<SelectorRef<'a>>>,
    classes: BTreeMap<&'a str, Vec<SelectorRef<'a>>>,
    tags: BTreeMap<&'a str, Vec<SelectorRef<'a>>>,
    universal: Vec<SelectorRef<'a>>,
}

impl<'a> SelectorIndex<'a> {
    fn build(sheets: impl Iterator<Item = &'a Vec<Rule>>) -> SelectorIndex<'a> {
        let mut index = SelectorIndex { ids: BTreeMap::new(), classes: BTreeMap::new(), tags: BTreeMap::new(), universal: Vec::new() };
        let mut uid = 0usize;
        for (sheet, rules) in sheets.enumerate() {
            for rule in rules {
                for selector in &rule.selectors {
                    let entry = SelectorRef { selector, rule, sheet, order: rule.order, uid };
                    uid += 1;
                    let Some((_, compound)) = selector.parts.last() else {
                        index.universal.push(entry);
                        continue;
                    };
                    // One key is enough: a selector whose rightmost compound has
                    // an id can only match an element with that id, and so on.
                    if let Some(id) = compound.id.as_deref() {
                        index.ids.entry(id).or_default().push(entry);
                    } else if let Some(class) = compound.classes.first() {
                        index.classes.entry(class.as_str()).or_default().push(entry);
                    } else if let Some(tag) = compound.tag.as_deref() {
                        index.tags.entry(tag).or_default().push(entry);
                    } else {
                        index.universal.push(entry);
                    }
                }
            }
        }
        index
    }

    fn candidates(&self, doc: &Document, node: usize, out: &mut Vec<SelectorRef<'a>>) {
        out.clear();
        out.extend_from_slice(&self.universal);
        if let Some(tag) = doc.tag(node) {
            if let Some(list) = self.tags.get(tag) {
                out.extend_from_slice(list);
            }
        }
        if let Some(id) = doc.attr(node, "id") {
            if let Some(list) = self.ids.get(id) {
                out.extend_from_slice(list);
            }
        }
        if let Some(classes) = doc.attr(node, "class") {
            for class in classes.split_whitespace() {
                if let Some(list) = self.classes.get(class) {
                    out.extend_from_slice(list);
                }
            }
        }
    }
}

/// Computes the style of every node with no hover or focus. Text nodes take
/// their parent's style.
#[cfg(test)]
pub fn compute_styles(doc: &Document, author: &[Vec<Rule>], viewport_w: f32) -> Vec<Style> {
    compute_styles_with_state(doc, author, viewport_w, PseudoState::default())
}

fn pseudo_of(doc: &Document, node: usize) -> Option<PseudoElement> {
    match doc.attr(node, "data-stoat-pseudo")? {
        "before" => Some(PseudoElement::Before),
        "after" => Some(PseudoElement::After),
        _ => None,
    }
}

/// Creates the `::before`/`::after` boxes a document's stylesheets ask for.
///
/// A generated box is an ordinary document node (tag `__pseudo`) inserted at the
/// right position in its originating element's child list, so block flow,
/// inline flow, flex and grid place it with the existing layout code. Whether
/// it renders is decided by its cascaded `content`: without content the cascade
/// gives it `display:none`, which is how `content: none`/`normal` generate
/// nothing.
///
/// A pseudo node carries `data-probe` when its originating element does, so
/// acceptance tests can read the generated box's geometry.
pub fn generate_pseudo_elements(doc: &mut Document, author: &[Vec<Rule>]) {
    const MAX_PSEUDO_NODES: usize = 4_000;
    let index = SelectorIndex::build(author.iter());
    let mut budget = MAX_MATCH_STEPS;
    let mut work: Vec<(usize, PseudoElement)> = Vec::new();
    let mut candidates: Vec<SelectorRef<'_>> = Vec::new();
    for node in 0..doc.nodes.len() {
        if !matches!(doc.nodes[node].kind, NodeKind::Element { .. }) || doc.attr(node, "data-stoat-pseudo").is_some() {
            continue;
        }
        if matches!(doc.tag(node), Some("script" | "style" | "head" | "title" | "meta" | "link" | "template")) {
            continue;
        }
        let classes: Vec<&str> = doc.attr(node, "class").map(|list| list.split_whitespace().collect()).unwrap_or_default();
        for kind in [PseudoElement::Before, PseudoElement::After] {
            if budget == 0 {
                break;
            }
            index.candidates(doc, node, &mut candidates);
            let matched = candidates.iter().any(|candidate| {
                candidate.selector.pseudo == Some(kind)
                    && matches_selector(doc, node, candidate.selector, &mut budget, &classes, PseudoState::default())
            });
            if matched {
                work.push((node, kind));
            }
        }
    }
    let mut generated = 0usize;
    for (parent, kind) in work {
        if generated >= MAX_PSEUDO_NODES {
            break;
        }
        let marker = kind.marker();
        // Generation re-runs when an external stylesheet adds rules, so an
        // existing generated box must never be created twice.
        if doc.nodes[parent].children.iter().any(|&child| doc.attr(child, "data-stoat-pseudo") == Some(marker)) {
            continue;
        }
        let probe = doc.attr(parent, "data-probe").map(|probe| format!("{probe}-{marker}"));
        let mut attrs = Vec::new();
        attrs.push((String::from("data-stoat-pseudo"), String::from(marker)));
        if let Some(probe) = probe {
            attrs.push((String::from("data-probe"), probe));
        }
        let pseudo = doc.nodes.len();
        doc.nodes.push(Node {
            kind: NodeKind::Element { tag: String::from("__pseudo"), attrs },
            parent: Some(parent),
            children: Vec::new(),
        });
        match kind {
            PseudoElement::Before => doc.nodes[parent].children.insert(0, pseudo),
            PseudoElement::After => doc.nodes[parent].children.push(pseudo),
        }
        generated += 1;
    }
}

/// Computes the style of every node for a specific synthetic hover/focus
/// state. Selector matching itself is unchanged; only `:hover`, `:focus` and
/// `:focus-visible` consult `state`.
pub fn compute_styles_with_state(doc: &Document, author: &[Vec<Rule>], viewport_w: f32, state: PseudoState) -> Vec<Style> {
    let ua = parse_stylesheet(USER_AGENT_SHEET, viewport_w);
    let selector_index = SelectorIndex::build(core::iter::once(&ua).chain(author.iter()));
    let mut candidates: Vec<SelectorRef> = Vec::new();
    let mut node_classes: Vec<&str> = Vec::new();
    // (specificity, order, declarations) per matching rule, per element.
    let mut styles: Vec<Style> = Vec::with_capacity(doc.nodes.len());
    let mut match_budget = MAX_MATCH_STEPS;
    for index_node in 0..doc.nodes.len() {
        // Inherit directly from the already-computed parent style. Cloning the
        // whole parent first copied every non-inherited field (transform and
        // track vectors included) for every node and then discarded it.
        let base = doc.nodes[index_node].parent.map_or_else(Style::root, |p| Style::inherit(&styles[p]));
        if matches!(doc.nodes[index_node].kind, NodeKind::Text(_)) {
            styles.push(Style { display: Display::Inline, ..base });
            continue;
        }
        let mut style = base;
        if index_node == 0 {
            style.display = Display::Block;
        }
        // A generated box is styled by selectors that end in its pseudo-element
        // and match its originating element, and it inherits from that element.
        let pseudo = pseudo_of(doc, index_node);
        let match_node = pseudo.map_or(index_node, |_| doc.nodes[index_node].parent.unwrap_or(index_node));
        let parent_font = doc.nodes[index_node].parent.map_or(16.0, |p| styles[p].font_px);
        let mut matched: Vec<(u32, usize, &Rule)> = Vec::new();
        if match_budget > 0 {
            selector_index.candidates(doc, match_node, &mut candidates);
            // Splitting the class attribute once per node, rather than once per
            // candidate rule, removes the hottest allocation-free string scan
            // in the cascade on class-heavy pages such as Wikipedia.
            node_classes.clear();
            if let Some(list) = doc.attr(match_node, "class") {
                node_classes.extend(list.split_whitespace());
            }
            // Candidates are grouped by rule in sheet/order order, so the best
            // specificity among a rule's matching selectors is applied once.
            // One sort by the final key also makes duplicate selector uids
            // adjacent, so dedup still handles a repeated class token.
            candidates.sort_unstable_by_key(|candidate| (candidate.sheet, candidate.order, candidate.uid));
            candidates.dedup_by_key(|candidate| candidate.uid);
            let mut at = 0;
            while at < candidates.len() && match_budget > 0 {
                let (sheet, order) = (candidates[at].sheet, candidates[at].order);
                let rule = candidates[at].rule;
                let mut best: Option<u32> = None;
                while at < candidates.len() && candidates[at].sheet == sheet && candidates[at].order == order {
                    if match_budget == 0 {
                        break;
                    }
                    let candidate = candidates[at];
                    if candidate.selector.pseudo == pseudo
                        && matches_selector(doc, match_node, candidate.selector, &mut match_budget, &node_classes, state)
                    {
                        best = Some(best.map_or(candidate.selector.specificity, |value: u32| value.max(candidate.selector.specificity)));
                    }
                    at += 1;
                }
                if let Some(specificity) = best {
                    matched.push((specificity, sheet * 100_000 + order, rule));
                }
            }
        }
        matched.sort_by_key(|(specificity, order, _)| (*specificity, *order));
        // font-size first so that `em` in the same rule resolves against it.
        // Rule::new has already moved every font-size declaration to the front
        // of the list, so no per-property scan is needed here.
        let font_pass = |style: &mut Style, declarations: &[(String, String)]| {
            for (name, value) in declarations {
                apply_declaration(style, name, value, parent_font, viewport_w);
            }
        };
        let mut inline: Vec<(String, String)> = Vec::new();
        if let Some(text) = doc.attr(index_node, "style") {
            inline = parse_declarations(text);
        }
        // Custom properties follow the same cascade as ordinary declarations
        // and inherit from the parent. Copy-on-write keeps the common case (no
        // custom declarations on this element) allocation-free.
        let has_custom = matched.iter().any(|(_, _, rule)| rule.meta.has_custom) || inline.iter().any(|(n, _)| n.starts_with("--"));
        if has_custom {
            let parent_vars = style.vars.clone();
            let mut vars = (*parent_vars).clone();
            for (_, _, rule) in &matched {
                for (name, value) in rule.declarations.iter().filter(|(n, _)| n.starts_with("--")) {
                    set_custom(&mut vars, name, value, parent_vars.as_slice());
                }
            }
            for (name, value) in inline.iter().filter(|(n, _)| n.starts_with("--")) {
                set_custom(&mut vars, name, value, parent_vars.as_slice());
            }
            style.vars = Rc::new(vars);
        }
        for (_, _, rule) in &matched {
            font_pass(&mut style, &rule.declarations[..rule.meta.font_size_count]);
        }
        for (name, value) in inline.iter().filter(|(name, _)| name == "font-size") {
            apply_declaration(&mut style, name, value, parent_font, viewport_w);
        }
        // A rule that declares both a reveal initial state (`opacity:0` plus a
        // transform) and an animation is the CSS half of a JS reveal. If a later
        // declaration wins the animation cascade, keeping that rule's hidden
        // initial state would leave the element permanently invisible even
        // though the winning animation runs. The losing rule's opacity and
        // transform are therefore not applied; the winning animation is still
        // selected exactly by specificity and source order.
        let winning_animation = matched.iter().enumerate().filter(|(_, (_, _, rule))| rule.meta.has_animation).map(|(at, _)| at).last();
        let inline_animation = inline.iter().any(|(name, value)| name == "animation" && !value.trim().eq_ignore_ascii_case("none"));
        for (at, (_, _, rule)) in matched.iter().enumerate() {
            let losing_reveal = !inline_animation && winning_animation != Some(at) && rule.meta.has_animation && rule.meta.hides_initially;
            for (name, value) in &rule.declarations[rule.meta.font_size_count..] {
                if losing_reveal && matches!(name.as_str(), "opacity" | "transform") {
                    continue;
                }
                apply_declaration(&mut style, name, value, parent_font, viewport_w);
            }
        }
        for (name, value) in inline.iter().filter(|(n, _)| n != "font-size") {
            apply_declaration(&mut style, name, value, parent_font, viewport_w);
        }
        // Presentational attributes.
        if doc.tag(index_node) == Some("font") {
            if let Some(Some(color)) = doc.attr(index_node, "color").map(parse_color) {
                style.color = color.unwrap_or(style.color);
            }
        }
        if let Some(Some(Some(color))) = doc.attr(index_node, "bgcolor").map(parse_color) {
            style.background = Some(color);
        }
        if let Some(align) = doc.attr(index_node, "align") {
            style.align = match align {
                "center" => TextAlign::Center,
                "right" => TextAlign::Right,
                _ => style.align,
            };
        }
        if doc.tag(index_node) == Some("table") {
            if let Some(border) = doc.attr(index_node, "border").and_then(|b| b.parse::<f32>().ok()) {
                style.border_w = [border.min(4.0); 4];
                style.border_color = Color::hex(0x888888);
            }
        }
        if doc.attr(index_node, "hidden").is_some() {
            style.display = Display::None;
        }
        // A generated box exists only when its cascade produced content; the
        // node is created for every matching `::before`/`::after` rule so the
        // cascade can decide.
        if pseudo.is_some() && style.content.is_none() {
            style.display = Display::None;
        }
        styles.push(style);
    }
    let used = MAX_MATCH_STEPS - match_budget;
    if used > 10_000_000 || match_budget == 0 {
        crate::log::info!("browser", "css: selector match steps={used} exhausted={}", u8::from(match_budget == 0));
    }
    styles
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::browser::html::parse;

    fn style_of(source: &str, css: &str, tag: &str) -> Style {
        let doc = parse(source);
        let sheet = parse_stylesheet(css, 800.0);
        let styles = compute_styles(&doc, &[sheet], 800.0);
        styles[doc.find_tag(tag).expect("tag")].clone()
    }

    #[test]
    fn selector_index_preserves_the_cascade() {
        let doc = parse("<html><body><div id=x class='a b'><p class=b data-k=v>one</p><p>two</p></div></body></html>");
        let sheet = parse_stylesheet(
            "div { color:#111111 } .a { color:#222222 } .b { color:#333333 } #x { color:#444444 } \
             div p:first-child { color:#555555 } [data-k=v] { color:#666666 } p { color:#777777 }",
            800.0,
        );
        let styles = compute_styles(&doc, &[sheet], 800.0);
        let first_p = doc.find_tag("p").expect("p");
        let div = doc.find_tag("div").expect("div");
        // The id rule beats the class rules on the div; the first-child rule
        // beats the attribute and type rules on the first paragraph.
        assert_eq!(styles[div].color, Color::hex(0x444444));
        assert_eq!(styles[first_p].color, Color::hex(0x555555));
        let all_p: Vec<usize> = (0..doc.nodes.len()).filter(|&i| doc.tag(i) == Some("p")).collect();
        assert_eq!(styles[all_p[1]].color, Color::hex(0x777777));
    }

    #[test]
    fn colours_and_lengths() {
        assert_eq!(parse_color("#fff"), Some(Some(Color::rgba(255, 255, 255, 255))));
        assert_eq!(parse_color("RGB(10, 20, 30)"), Some(Some(Color::rgba(10, 20, 30, 255))));
        assert_eq!(parse_color("transparent"), Some(None));
        assert_eq!(parse_color("nonsense"), None);
        assert_eq!(parse_length("2em", 10.0, 16.0, 800.0, 600.0), Some(Len::Px(20.0)));
        assert_eq!(parse_length("50%", 10.0, 16.0, 800.0, 600.0), Some(Len::Percent(50.0)));
        assert_eq!(parse_length("10vw", 10.0, 16.0, 800.0, 600.0), Some(Len::Px(80.0)));
        assert_eq!(parse_length("NaNpx", 10.0, 16.0, 800.0, 600.0), None);
        assert_eq!(parse_length("1e999px", 10.0, 16.0, 800.0, 600.0), None);
    }

    #[test]
    fn cascade_specificity_and_inheritance() {
        let s = style_of("<div id=a class=b><p>x</p></div>", "p { color: red } .b p { color: blue } div { font-size: 20px }", "p");
        assert_eq!(s.color, Color::hex(0x0000ff));
        assert_eq!(s.font_px, 20.0);
        let important = style_of("<p style='color: green'>x</p>", "p { color: red }", "p");
        assert_eq!(important.color, Color::hex(0x008000));
        let id_wins = style_of("<p id=i class=c>x</p>", "#i { color: red } p.c { color: blue }", "p");
        assert_eq!(id_wins.color, Color::hex(0xff0000));
    }

    #[test]
    fn user_agent_defaults_and_shorthands() {
        let h1 = style_of("<h1>x</h1>", "", "h1");
        assert!(h1.bold && h1.font_px == 32.0 && h1.display == Display::Block);
        let b = style_of("<p>x</p>", "p { margin: 1px 2px 3px 4px; padding: 5px 6px; border: 2px solid red }", "p");
        assert_eq!(b.margin, [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(b.padding, [5.0, 6.0, 5.0, 6.0]);
        assert_eq!(b.border_w, [2.0; 4]);
        let auto = style_of("<div>x</div>", "div { margin: 0 auto; width: 300px }", "div");
        assert!(auto.margin_auto && auto.width == Len::Px(300.0));
    }

    #[test]
    fn a_transparent_border_keeps_its_width_and_clears_its_colour() {
        let s = style_of("<div>x</div>", "div { border: 2px solid red; border-bottom: 8px solid transparent }", "div");
        assert_eq!(s.border_w, [2.0, 2.0, 8.0, 2.0]);
        assert_eq!(s.border_color.a(), 0, "transparent replaces the earlier border colour");
    }

    #[test]
    fn media_queries_and_combinators() {
        let narrow = parse_stylesheet("@media (max-width: 600px) { p { color: red } } p { color: blue } @import url(x.css);", 500.0);
        let wide = parse_stylesheet("@media (max-width: 600px) { p { color: red } } p { color: blue }", 900.0);
        assert_eq!(narrow.len(), 2);
        assert_eq!(wide.len(), 1);
        let child = style_of("<div><span><p>x</p></span></div>", "div > p { color: red } div p { color: blue }", "p");
        assert_eq!(child.color, Color::hex(0x0000ff));
        let sibling = style_of("<h2>a</h2><p>x</p>", "h2 + p { color: red }", "p");
        assert_eq!(sibling.color, Color::hex(0xff0000));
        let hover = style_of("<p>x</p>", "p:hover { color: red }", "p");
        assert_eq!(hover.color, Color::hex(0x000000));
    }

    #[test]
    fn malformed_selectors_and_declarations_do_not_panic() {
        assert!(parse_stylesheet("] { color: red }", 800.0).is_empty());
        let rules = parse_stylesheet("p { color: red ) }", 800.0);
        assert_eq!(rules.len(), 1);
        // A compound selector with tens of thousands of IDs is rejected by the
        // part budget, so hostile specificity cannot overflow or bloat the heap.
        let many_ids = format!("{}{{}}", "#a".repeat(70_000));
        assert!(parse_stylesheet(&many_ids, 800.0).is_empty());
    }

    #[test]
    fn background_layers_repeat_and_shorthand_fit_parse() {
        let hero = style_of("<div id=hero>x</div>", "#hero { background:rgba(0,0,0,.6) url('/hero.jpg') center/cover no-repeat }", "div");
        assert_eq!(hero.background_image.as_deref(), Some("/hero.jpg"));
        assert_eq!(hero.background_size, BackgroundSize::Cover);
        assert_eq!(hero.background_position, [50.0, 50.0]);
        assert_eq!(hero.background_repeat, BackgroundRepeat::NoRepeat);
        assert_eq!(hero.background, Some(Color::rgba(0, 0, 0, 153)));

        let layers = style_of(
            "<div id=layers>x</div>",
            "#layers { background-image:linear-gradient(90deg,#ff0000,#0000ff),url(a.png),url(b.png); backgroun\
             d-repeat:no-repeat,repeat-x,repeat-y; background-size:auto,contain,cover }",
            "div",
        );
        assert!(layers.gradient.is_some(), "the gradient layer is kept");
        assert!(layers.gradient_above_images, "the first layer paints on top");
        assert_eq!(layers.background_image.as_deref(), Some("a.png"));
        assert_eq!(layers.background_repeat, BackgroundRepeat::RepeatX);
        assert_eq!(layers.background_extra.len(), 1);
        assert_eq!(layers.background_extra[0].src, "b.png");
        assert_eq!(layers.background_extra[0].repeat, BackgroundRepeat::RepeatY);
        assert_eq!(layers.background_extra[0].size, BackgroundSize::Cover);

        let tiled = style_of("<div id=t>x</div>", "#t { background:url(tile.png) repeat-x }", "div");
        assert_eq!(tiled.background_repeat, BackgroundRepeat::RepeatX);
        assert_eq!(tiled.background_image.as_deref(), Some("tile.png"));

        // One longhand value repeats across every layer, including the bitmap
        // below a gradient overlay.
        let overlay = style_of(
            "<div id=o>x</div>",
            "#o { background-image:linear-gradient(90deg,#000,#fff),url(photo.jpg); background-size:cover }",
            "div",
        );
        assert_eq!(overlay.background_size, BackgroundSize::Cover);
        assert_eq!(overlay.background_image.as_deref(), Some("photo.jpg"));
    }

    #[test]
    fn modern_layout_and_paint_declarations_parse() {
        let s = style_of(
            "<div>x</div>",
            "div { display:flex; flex-wrap:wrap; align-content:space-between; flex:1 1 100px; position:relative; left:12px; top:7px; z-index:3; opacity:.5; border-radius:12px; box-shadow:8px 9px 4px #000; transform:translate(20px,10px) scale(2) rotate(45deg); transform-origin:10% 20%; background:linear-gradient(90deg,#ff0000,#0000ff) }",
            "div",
        );
        assert_eq!(s.wrap, Wrap::Wrap);
        assert_eq!(s.align_content, AlignContent::SpaceBetween);
        assert_eq!(s.basis, Len::Px(100.0));
        assert_eq!(s.position, Position::Relative);
        assert_eq!(s.inset[3], Len::Px(12.0));
        assert_eq!(s.inset[0], Len::Px(7.0));
        assert_eq!(s.z_index, 3);
        assert!((s.opacity - 0.5).abs() < 0.001);
        assert_eq!(s.radius, [12.0; 4]);
        let shadow = s.shadow.expect("shadow");
        assert_eq!((shadow.dx, shadow.dy, shadow.blur), (8.0, 9.0, 4.0));
        assert_eq!(s.transform.len(), 3);
        let matrix = s.transform_affine(100.0, 50.0);
        assert!((matrix.a - 1.414).abs() < 0.02 && matrix.b > 0.0, "rotate+scale matrix {matrix:?}");
        let gradient = s.gradient.expect("gradient");
        assert_eq!(gradient.kind, GradientKind::Linear { angle_deg: 90.0 });
        assert_eq!(gradient.stops, alloc::vec![(0.0, Color::hex(0xff0000)), (1.0, Color::hex(0x0000ff))]);
        let radial = style_of("<div>x</div>", "div { background: radial-gradient(circle, #ffff00, #000000) }", "div");
        assert_eq!(radial.gradient.expect("radial").kind, GradientKind::Radial);
        let shorthand = style_of("<div>x</div>", "div { flex:1 }", "div");
        assert_eq!((shorthand.grow, shorthand.shrink, shorthand.basis), (1.0, 1.0, Len::Px(0.0)));
    }

    fn style_named(source: &str, css: &str, id: &str) -> Style {
        let doc = parse(source);
        let sheet = parse_stylesheet(css, 800.0);
        let styles = compute_styles(&doc, &[sheet], 800.0);
        styles[(0..doc.nodes.len()).find(|&i| doc.attr(i, "id") == Some(id)).expect("id")].clone()
    }

    #[test]
    fn custom_properties_cascade_inherit_and_resolve() {
        let css = ":root { --fg:#123456; --r:12px; --space:7px } \
                   body { color:var(--fg); margin-left:var(--space) } \
                   #p { --fg:#abcdef; --r:20px; color:var(--fg); border-radius:var(--r) } \
                   #c { color:var(--fg); border-radius:var(--r); width:var(--w, 90px) }";
        let source = "<html><body><div id=p><span id=c>x</span></div></body></html>";
        let body = style_named(source, css, "p");
        assert_eq!(body.color, Color::hex(0xabcdef));
        assert_eq!(body.radius, [20.0; 4]);
        let child = style_named(source, css, "c");
        assert_eq!(child.color, Color::hex(0xabcdef), "custom property inherits through the parent");
        assert_eq!(child.radius, [20.0; 4]);
        assert_eq!(child.width, Len::Px(90.0));

        let doc = parse("<html><body><p id=b>x</p></body></html>");
        let sheet = parse_stylesheet(&css, 800.0);
        let styles = compute_styles(&doc, &[sheet], 800.0);
        let b = doc.find_tag("p").expect("p");
        assert_eq!(styles[b].color, Color::hex(0x123456), ":root inherits to descendants");
    }

    #[test]
    fn custom_property_cascade_obeys_specificity_and_order() {
        let source = "<p id=i class=x>x</p>";
        let s = style_named(source, "p { --c:#111111; color:var(--c) } .x { --c:#222222 } #i { --c:#333333 }", "i");
        assert_eq!(s.color, Color::hex(0x333333));
        let later = style_named("<p id=y class=x>x</p>", "p { --c:#111111 } p { --c:#444444 } p { color:var(--c) }", "y");
        assert_eq!(later.color, Color::hex(0x444444), "a later rule wins at equal specificity");
    }

    #[test]
    fn custom_property_fallbacks_are_recursive_and_typed() {
        let s = style_named(
            "<html><body><div id=d>x</div></body></html>",
            ":root { --good:#abcdef } div { color:var(--missing, var(--good, #000000)); width:var(--absent, 42px); border-radius:var(--r, 7px); background:var(--bg, #102030) }",
            "d",
        );
        assert_eq!(s.color, Color::hex(0xabcdef));
        assert_eq!(s.width, Len::Px(42.0));
        assert_eq!(s.radius, [7.0; 4]);
        assert_eq!(s.background, Some(Color::hex(0x102030)));
        let comma =
            style_named("<html><body><div id=d>x</div></body></html>", "div { background-color:var(--missing, rgba(1, 2, 3, 0.5)) }", "d");
        assert_eq!(comma.background, Some(Color::rgba(1, 2, 3, 127)));
    }

    #[test]
    fn custom_property_cycles_and_invalid_values_drop_the_declaration() {
        let s = style_named(
            "<div id=d>x</div>",
            "div { --a:var(--b); --b:var(--a); --x:initial; width:55px; width:var(--missing); color:var(--a); background:var(--a, #112233); border-radius:var(--x, 9px) }",
            "d",
        );
        assert_eq!(s.width, Len::Px(55.0), "invalid var() leaves the earlier cascade winner");
        assert_eq!(s.color, Color::hex(0x000000), "an unresolvable cycle drops color");
        assert_eq!(s.background, Some(Color::hex(0x112233)), "a fallback breaks a cycle");
        assert_eq!(s.radius, [9.0; 4], "initial is a guaranteed-invalid custom property");
        let invalid =
            style_named("<div id=d>x</div>", "div { color:red; color:var(--missing); width:44px; width:var(--missing, 12px) }", "d");
        assert_eq!(invalid.color, Color::hex(0xff0000));
        assert_eq!(invalid.width, Len::Px(12.0));

        let unset =
            style_named("<html><body style='--u:#00ff00'><div id=d style='--u:unset;color:var(--u)'>x</div></body></html>", "", "d");
        assert_eq!(unset.color, Color::hex(0x00ff00), "unset restores the inherited custom property");
        let inherit =
            style_named("<html><body style='--u:#00ff00'><div id=d style='--u:inherit;color:var(--u)'>x</div></body></html>", "", "d");
        assert_eq!(inherit.color, Color::hex(0x00ff00), "inherit keeps the parent custom property");
        let initial_override = style_named(
            "<html><body style='--u:#00ff00'><div id=d style='--u:initial;color:var(--u,#123456)'>x</div></body></html>",
            "",
            "d",
        );
        assert_eq!(initial_override.color, Color::hex(0x123456), "initial overrides inheritance instead of reviving it");
    }

    #[test]
    fn custom_properties_feed_gradient_radius_shadow_and_opacity() {
        let s = style_named(
            "<html><body><div id=d>x</div></body></html>",
            ":root { --a:#ff0000; --b:#0000ff; --r:9px; --blur:3px; --shadow:#010203; --o:.4 } \
             div { background:linear-gradient(90deg, var(--a), var(--b)); border-radius:var(--r); box-shadow:2px 3px var(--blur) var(--shadow); opacity:var(--o) }",
            "d",
        );
        let gradient = s.gradient.expect("gradient");
        assert_eq!(gradient.stops, alloc::vec![(0.0, Color::hex(0xff0000)), (1.0, Color::hex(0x0000ff))]);
        assert_eq!(s.radius, [9.0; 4]);
        let shadow = s.shadow.expect("shadow");
        assert_eq!((shadow.dx, shadow.dy, shadow.blur), (2.0, 3.0, 3.0));
        assert_eq!(shadow.color, Color::hex(0x010203));
        assert!((s.opacity - 0.4).abs() < 0.001);
    }

    #[test]
    fn deeply_nested_hostile_css_is_bounded() {
        // Each of these used to recurse once per nesting level: a few thousand
        // levels exhausted the stack instead of being rejected.
        let depth = 20_000;
        let mut media = String::new();
        for _ in 0..depth {
            media.push_str("@media all{");
        }
        media.push_str("p{color:red}");
        for _ in 0..depth {
            media.push('}');
        }
        let rules = parse_stylesheet(&media, 800.0);
        assert!(rules.len() <= 4000);

        let selector = format!("{}p", "div ".repeat(depth));
        let _ = style_of("<div><p>x</p></div>", &format!("{selector} {{ color: red }}"), "p");

        let mut tracks = String::new();
        for _ in 0..depth {
            tracks.push_str("repeat(1,");
        }
        tracks.push_str("1fr");
        for _ in 0..depth {
            tracks.push(')');
        }
        let grid = style_of("<div>x</div>", &format!("div {{ display: grid; grid-template-columns: {tracks} }}"), "div");
        assert!(grid.columns.len() <= 24 * 24);
    }

    #[test]
    fn declaration_and_selector_floods_are_bounded() {
        let declarations = format!("p{{{}}}", "color:red;".repeat(20_000));
        let rules = parse_stylesheet(&declarations, 800.0);
        assert_eq!(rules.len(), 1);
        assert!(rules[0].declarations.len() <= MAX_DECLARATIONS_PER_RULE);

        let selectors = format!("{}{{color:red}}", "p,".repeat(20_000));
        let rules = parse_stylesheet(&selectors, 800.0);
        assert_eq!(rules.len(), 1);
        assert!(rules[0].selectors.len() <= MAX_SELECTORS_PER_RULE);
    }

    fn animated_source(css: &str, now_ms: u64) -> (Style, AnimationFrame) {
        let doc = parse("<html><body><div id=a>x</div></body></html>");
        let (rules, frames) = parse_stylesheet_all(css, 800.0);
        let mut styles = compute_styles(&doc, &[rules], 800.0);
        let frame = apply_animations(&mut styles, &frames, 0, now_ms, 800.0);
        let node = (0..doc.nodes.len()).find(|&i| doc.attr(i, "id") == Some("a")).expect("id");
        (styles[node].clone(), frame)
    }

    #[test]
    fn keyframes_and_animation_shorthands_parse() {
        let (rules, keyframes) = parse_stylesheet_all(
            "@keyframes rise { from { opacity: 0 } 50% { opacity: .5 } to { opacity: 1 } } \
             @-webkit-keyframes old { to { opacity: 1 } }",
            800.0,
        );
        assert!(rules.is_empty(), "a keyframe block is not a style rule");
        let rise = keyframes.iter().find(|entry| entry.name == "rise").expect("rise");
        assert_eq!(rise.frames.len(), 3);
        assert_eq!(rise.frames.iter().map(|frame| frame.offset).collect::<Vec<_>>(), alloc::vec![0.0, 0.5, 1.0]);
        assert!(keyframes.iter().any(|entry| entry.name == "old"), "-webkit-keyframes is accepted");

        let animation = parse_animation_group("fade-in-up 0.8s cubic-bezier(0.2, 0.8, 0.2, 1) 120ms 2 alternate both paused");
        assert_eq!(animation.name, "fade-in-up");
        assert_eq!(animation.duration_ms, 800.0);
        assert_eq!(animation.delay_ms, 120.0);
        assert_eq!(animation.iterations, 2.0);
        assert_eq!(animation.direction, AnimationDirection::Alternate);
        assert_eq!(animation.fill, AnimationFill::Both);
        assert_eq!(animation.play_state, PlayState::Paused);
        assert_eq!(animation.timing, TimingFunction::CubicBezier(0.2, 0.8, 0.2, 1.0));

        let infinite = parse_animation_group("float 3s ease-in-out infinite");
        assert!(infinite.iterations.is_infinite());
        assert_eq!(infinite.timing, TimingFunction::EaseInOut);
        assert_eq!(TimingFunction::Steps(2, false).ease(0.25), 0.0);
        assert_eq!(TimingFunction::Steps(2, false).ease(0.75), 0.5);
        assert_eq!(TimingFunction::Steps(2, true).ease(0.1), 0.5);
    }

    #[test]
    fn animations_advance_with_the_clock_and_fill_forwards() {
        let css = "#a { opacity: 0; animation: rise 1s linear forwards } \
                   @keyframes rise { from { opacity: 0 } to { opacity: 1 } }";
        let (start, frame) = animated_source(css, 0);
        assert!((start.opacity - 0.0).abs() < 0.001);
        assert!(frame.running && frame.applied == 1);
        let (half, frame) = animated_source(css, 500);
        assert!((half.opacity - 0.5).abs() < 0.01, "halfway opacity is {}", half.opacity);
        assert!(frame.running);
        let (end, frame) = animated_source(css, 1000);
        assert!((end.opacity - 1.0).abs() < 0.001);
        assert!(!frame.running, "a finite animation stops requesting frames at its end");
        let (later, frame) = animated_source(css, 50_000);
        assert!((later.opacity - 1.0).abs() < 0.001, "forwards fill holds the final value");
        assert!(!frame.running);

        let no_fill = "#a { opacity: .25; animation: rise 1s linear } \
                       @keyframes rise { to { opacity: 1 } }";
        let (after, frame) = animated_source(no_fill, 5000);
        assert!((after.opacity - 0.25).abs() < 0.001, "without a fill the base value returns");
        assert!(!frame.running);
    }

    #[test]
    fn animation_delays_backwards_fill_and_easing_are_honoured() {
        let css = "#a { opacity: 0; animation: rise 1s linear 500ms forwards } \
                   @keyframes rise { from { opacity: 0 } to { opacity: 1 } }";
        let (before, frame) = animated_source(css, 250);
        assert!((before.opacity - 0.0).abs() < 0.001, "the delay holds the start state");
        assert!(frame.running, "a delayed animation still needs a frame at its start");
        let (mid, _) = animated_source(css, 1000);
        assert!((mid.opacity - 0.5).abs() < 0.01);
        let (end, _) = animated_source(css, 1600);
        assert!((end.opacity - 1.0).abs() < 0.001);

        let backwards = "#a { opacity: .3; animation: rise 1s linear 500ms backwards } \
                         @keyframes rise { from { opacity: .1 } to { opacity: 1 } }";
        let (held, _) = animated_source(backwards, 100);
        assert!((held.opacity - 0.1).abs() < 0.001, "backwards fill shows the first keyframe during the delay");

        let linear = "#a { opacity: 0; animation: rise 1s linear } @keyframes rise { to { opacity: 1 } }";
        let eased = "#a { opacity: 0; animation: rise 1s ease } @keyframes rise { to { opacity: 1 } }";
        let (linear_half, _) = animated_source(linear, 500);
        let (eased_half, _) = animated_source(eased, 500);
        assert!((linear_half.opacity - 0.5).abs() < 0.01);
        assert!(eased_half.opacity > 0.6, "ease accelerates past linear at halfway: {}", eased_half.opacity);
    }

    #[test]
    fn infinite_alternate_animations_reverse_each_iteration() {
        let css = "#a { opacity: 0; animation: pulse 1s linear infinite alternate } \
                   @keyframes pulse { from { opacity: 0 } to { opacity: 1 } }";
        let (first, frame) = animated_source(css, 500);
        assert!((first.opacity - 0.5).abs() < 0.01);
        assert!(frame.running, "an infinite animation always needs the next frame");
        let (second, frame) = animated_source(css, 1500);
        assert!((second.opacity - 0.5).abs() < 0.01, "alternate plays iteration two backwards");
        assert!(frame.running);
        let (end_of_first, _) = animated_source(css, 999);
        assert!(end_of_first.opacity > 0.98);
        let (start_of_second, _) = animated_source(css, 1001);
        assert!(start_of_second.opacity > 0.98, "alternate starts its reverse pass at the far end");
    }

    #[test]
    fn keyframe_transforms_interpolate_and_partial_lists_use_the_base_value() {
        let css = "#a { transform: translateY(20px); animation: rise 1s linear forwards } \
                   @keyframes rise { to { transform: translateY(0) } }";
        let (half, _) = animated_source(css, 500);
        match half.transform.as_slice() {
            [TransformOp::Translate(Len::Px(0.0), Len::Px(y))] => assert!((y - 10.0).abs() < 0.5, "translateY halfway {y}"),
            other => panic!("unexpected transform {other:?}"),
        }
        let (end, _) = animated_source(css, 1200);
        match end.transform.as_slice() {
            [TransformOp::Translate(Len::Px(0.0), Len::Px(y))] => assert!(y.abs() < 0.01, "filled transform {y}"),
            other => panic!("unexpected transform {other:?}"),
        }
        // `scale` and a missing `from` list: `none` interpolates as the identity
        // counterpart of the other keyframe rather than snapping at halfway.
        let scale = "#a { transform: none; animation: grow 1s linear forwards } \
                     @keyframes grow { to { transform: scale(2, 4) } }";
        let (mid, _) = animated_source(scale, 500);
        match mid.transform.as_slice() {
            [TransformOp::Scale(x, y)] => assert!((*x - 1.5).abs() < 0.01 && (*y - 2.5).abs() < 0.01, "scale halfway {x},{y}"),
            other => panic!("unexpected transform {other:?}"),
        }
    }

    #[test]
    fn keyframes_resolve_custom_properties_and_later_definitions_win() {
        let css = "#a { --end: #00ff00; opacity: 0; animation: paint 1s linear forwards } \
                   @keyframes paint { to { opacity: 1; background-color: var(--end) } } \
                   @keyframes paint { to { opacity: .5; background-color: var(--end) } }";
        let (style, _) = animated_source(css, 2000);
        assert_eq!(style.background, Some(Color::hex(0x00ff00)), "var() resolves in a keyframe");
        assert!((style.opacity - 0.5).abs() < 0.001, "the later @keyframes definition replaces the first");
    }

    #[test]
    fn nth_child_matches_an_plus_b_and_of_type() {
        let doc = parse("<html><body><p id=p1></p><span></span><p id=p2></p><p id=p3></p></body></html>");
        let sheet = parse_stylesheet(
            "p:nth-child(2n+1) { color: red } p:nth-child(3) { background-color: blue } p:nth-of-type(3) { width: 33px } p:nth-child(even) { height: 7px }",
            800.0,
        );
        let styles = compute_styles(&doc, &[sheet], 800.0);
        let p = |id: &str| {
            let node = (0..doc.nodes.len()).find(|&i| doc.attr(i, "id") == Some(id)).expect("p");
            styles[node].clone()
        };
        assert_eq!(p("p1").color, Color::hex(0xff0000), "p1 is child 1 (2*0+1)");
        assert_eq!(p("p2").color, Color::hex(0xff0000), "p2 is child 3 (2*1+1)");
        assert_eq!(p("p2").background, Some(Color::hex(0x0000ff)));
        assert_eq!(p("p3").width, Len::Px(33.0), "p3 is the third paragraph (of-type)");
        assert_eq!(p("p3").height, Len::Px(7.0), "p3 is an even child");
        assert_eq!(p("p2").height, Len::Auto);
    }

    #[test]
    fn grid_placement_alignment_and_min_height_properties() {
        let s = style_of(
            "<div id=a></div>",
            "#a{justify-items:center;align-self:end;grid-template-rows:minmax(0,1fr) 40px;grid-area:2/3/4/5;min-height:50px;max-height:90px}",
            "div",
        );
        assert_eq!(s.justify_items, Justify::Center);
        assert_eq!(s.align_self, Some(Cross::End));
        assert_eq!(s.rows.len(), 2, "rows: {:?}", s.rows);
        assert_eq!((s.row_start, s.col_start), (2, 3));
        assert_eq!((s.row_span, s.col_span), (2, 2));
        assert_eq!(s.min_height, Len::Px(50.0));
        assert_eq!(s.max_height, Len::Px(90.0));
    }

    #[test]
    fn flex_and_grid_properties() {
        let f = style_of("<div>x</div>", "div { display: flex; justify-content: space-between; gap: 10px; flex-direction: column }", "div");
        assert!(f.display == Display::Flex && f.justify == Justify::SpaceBetween && f.gap == 10.0 && f.column);
        let g = style_of("<div>x</div>", "div { display: grid; grid-template-columns: 100px 1fr repeat(2, 50px) }", "div");
        assert_eq!(g.columns, [Track::Px(100.0), Track::Fr(1.0), Track::Px(50.0), Track::Px(50.0)]);
        let a = style_of("<div>x</div>", "div { display: grid; grid-template-columns: repeat(auto-fit, minmax(120px, 1fr)) }", "div");
        assert_eq!(a.auto_columns, Some(120.0));
    }

    #[test]
    fn hover_and_focus_come_from_the_supplied_state() {
        let doc = parse("<html><body><div id=a></div><div id=b tabindex=0></div></body></html>");
        let sheet = parse_stylesheet("#a:hover { color: #ff0000 } #b:focus { width: 44px } #b:focus-visible { height: 22px }", 800.0);
        let a = (0..doc.nodes.len()).find(|&i| doc.attr(i, "id") == Some("a")).expect("a");
        let b = (0..doc.nodes.len()).find(|&i| doc.attr(i, "id") == Some("b")).expect("b");
        let sheets = [sheet];
        let rest = compute_styles(&doc, &sheets, 800.0);
        assert_eq!(rest[a].color, Color::BLACK);
        assert_eq!(rest[b].width, Len::Auto);
        let hovered = compute_styles_with_state(&doc, &sheets, 800.0, PseudoState { hovered: Some(a), focused: None, active: None });
        assert_eq!(hovered[a].color, Color::hex(0xff0000), ":hover matches the synthetic node");
        let focused = compute_styles_with_state(&doc, &sheets, 800.0, PseudoState { hovered: None, focused: Some(b), active: None });
        assert_eq!(focused[b].width, Len::Px(44.0), ":focus matches the synthetic node");
        assert_eq!(focused[b].height, Len::Px(22.0), ":focus-visible matches the synthetic node");
    }

    #[test]
    fn active_matches_the_pressed_element_and_its_ancestors() {
        let doc = parse("<html><body><div id=p><p id=c>x</p></div><p id=other>y</p></body></html>");
        let sheet = parse_stylesheet("#p:active { width: 111px } p:active { height: 7px }", 800.0);
        let parent = (0..doc.nodes.len()).find(|&i| doc.attr(i, "id") == Some("p")).expect("parent");
        let child = (0..doc.nodes.len()).find(|&i| doc.attr(i, "id") == Some("c")).expect("child");
        let other = (0..doc.nodes.len()).find(|&i| doc.attr(i, "id") == Some("other")).expect("other");
        let styles = compute_styles_with_state(&doc, &[sheet], 800.0, PseudoState { hovered: None, focused: None, active: Some(child) });
        assert_eq!(styles[parent].width, Len::Px(111.0), "an ancestor of the pressed node matches :active");
        assert_eq!(styles[child].height, Len::Px(7.0), "the pressed node itself matches :active");
        assert_eq!(styles[other].height, Len::Auto, "an unrelated sibling does not match");
    }

    #[test]
    fn math_functions_resolve_units_nesting_and_clamping_order() {
        let (em, rem, vw, vh) = (10.0, 16.0, 800.0, 600.0);
        let length = |value: &str| parse_length(value, em, rem, vw, vh);
        // 6vw = 48px; clamp(40px, 48px, 64px) = 48px.
        assert_eq!(length("clamp(2.5rem, 6vw, 4rem)"), Some(Len::Px(48.0)));
        assert_eq!(length("calc(2 * 1.5rem + 4px)"), Some(Len::Px(52.0)));
        assert_eq!(length("calc(100% - 32px)"), Some(Len::Calc(-32.0, 100.0)));
        assert_eq!(length("min(max(20px, 2vw), calc(3rem + 1em))"), Some(Len::Px(20.0)));
        assert_eq!(length("calc(10px - 2 * 8px)"), Some(Len::Px(-6.0)));
        assert_eq!(length("min(20%, 50%)"), Some(Len::Percent(20.0)));
        // `clamp()` keeps its minimum when the minimum exceeds the maximum.
        assert_eq!(length("clamp(100px, 10px, 50px)"), Some(Len::Px(100.0)));
        // Invalid math is rejected, so the declaration keeps its earlier value.
        assert_eq!(length("calc(10px + 2)"), None);
        assert_eq!(length("calc(10px * 2px)"), None);
        assert_eq!(length("calc(1px / 0)"), None);
        assert_eq!(length("clamp(1px)"), None);
        assert_eq!(length("min(1px, 2)"), None);
        assert_eq!(length("calc(1px + ()"), None);
    }

    #[test]
    fn math_numbers_are_evaluated_not_special_cased() {
        assert_eq!(parse_number_expr("calc(1 + 2 * 3)"), Some(7.0));
        assert_eq!(parse_number_expr("clamp(0, 1.5, 1)"), Some(1.0));
        assert_eq!(parse_number_expr("min(3, 2)"), Some(2.0));
        assert_eq!(parse_number_expr("calc(1px)"), None);
        assert_eq!(parse_number_expr("NaN"), None);
        let doc = parse("<p id=o>x</p>");
        let sheet = parse_stylesheet("#o { opacity: clamp(0, 1.5, 1); flex-grow: calc(2 + 1) }", 800.0);
        let styles = compute_styles(&doc, &[sheet], 800.0);
        let o = doc.find_tag("p").expect("p");
        assert_eq!(styles[o].opacity, 1.0);
        assert_eq!(styles[o].grow, 3.0);
    }

    #[test]
    fn a_losing_reveal_animation_does_not_pin_the_element_hidden() {
        let doc = parse("<html><body><h1 id=t class='fade gradient'>Title</h1></body></html>");
        let sheet = parse_stylesheet(
            ".fade { opacity: 0; transform: translateY(20px); animation: fade-in-up .8s ease forwards }\
             .gradient { background: linear-gradient(90deg,#58a6ff,#a5d6ff); background-clip: text; -webkit-text-fill-color: transparent; animation: gradient-shift 4s ease infinite }\
             @keyframes fade-in-up { to { opacity: 1; transform: translateY(0) } }\
             @keyframes gradient-shift { 0% { background-position: 0% 50% } 50% { background-position: 100% 50% } 100% { background-position: 0% 50% } }",
            800.0,
        );
        let styles = compute_styles(&doc, &[sheet], 800.0);
        let t = doc.find_tag("h1").expect("h1");
        assert_eq!(styles[t].opacity, 1.0, "the losing reveal must not leave opacity 0");
        assert!(styles[t].transform.is_empty(), "the losing reveal transform is dropped too");
        assert_eq!(styles[t].animations.len(), 1, "the later animation declaration wins");
        assert_eq!(styles[t].animations[0].name, "gradient-shift");
        assert_eq!(styles[t].background_clip, BackgroundClip::Text);
        assert_eq!(styles[t].text_fill, Some(Color::TRANSPARENT));
        // A reveal with no competing animation still starts hidden.
        let single = style_of("<h1 class=fade>Title</h1>", ".fade { opacity: 0; animation: fade-in-up .8s forwards }", "h1");
        assert_eq!(single.opacity, 0.0);
    }

    #[test]
    fn multiple_animation_groups_are_all_kept() {
        let s =
            style_of("<div>x</div>", "div { animation: fade 1s linear forwards, drift 2s ease-in-out 100ms infinite alternate }", "div");
        assert_eq!(s.animations.len(), 2);
        assert_eq!(s.animations[0].name, "fade");
        assert_eq!(s.animations[1].name, "drift");
        assert_eq!(s.animations[1].delay_ms, 100.0);
        assert_eq!(s.animations[1].iterations, f32::INFINITY);
        assert_eq!(s.animations[1].direction, AnimationDirection::Alternate);
    }

    #[test]
    fn transitions_parse_shorthand_and_longhands() {
        let shorthand = style_of("<div>x</div>", "div { transition: width .6s linear .1s, background-color 400ms ease } ", "div");
        assert_eq!(shorthand.transitions.len(), 2);
        assert_eq!(shorthand.transitions[0].property, "width");
        assert_eq!(shorthand.transitions[0].duration_ms, 600.0);
        assert_eq!(shorthand.transitions[0].delay_ms, 100.0);
        assert_eq!(shorthand.transitions[0].timing, TimingFunction::Linear);
        assert_eq!(shorthand.transitions[1].property, "background-color");
        let longhand = style_of(
            "<div>x</div>",
            "div { transition-property: width, opacity; transition-duration: 1s, 2s; transition-delay: 50ms; transition-timing-function: linear, steps(2,end) }",
            "div",
        );
        assert_eq!(longhand.transitions.len(), 2);
        assert_eq!(longhand.transitions[0].property, "width");
        assert_eq!(longhand.transitions[0].duration_ms, 1000.0);
        assert_eq!(longhand.transitions[0].delay_ms, 50.0);
        assert_eq!(longhand.transitions[1].property, "opacity");
        assert_eq!(longhand.transitions[1].duration_ms, 2000.0);
        assert_eq!(longhand.transitions[1].timing, TimingFunction::Steps(2, false));
    }

    #[test]
    fn transition_values_interpolate_in_the_middle() {
        let from = style_of("<div id=x class=s>x</div>", ".s { width: 60px; background-color: #e53935; opacity: 1 }", "div");
        let to = style_of(
            "<div id=x class='s h'>x</div>",
            ".s { width: 60px; background-color: #e53935; opacity: 1 } .h { width: 140px; background-color: #1e88e5; opacity: .5 }",
            "div",
        );
        assert!(transition_differs(&from, &to, "width"));
        assert!(transition_differs(&from, &to, "background-color"));
        let mut middle = to.clone();
        apply_transition(&mut middle, &from, &to, "width", 0.5);
        apply_transition(&mut middle, &from, &to, "background-color", 0.5);
        apply_transition(&mut middle, &from, &to, "opacity", 0.5);
        assert_eq!(middle.width, Len::Px(100.0));
        assert!((middle.opacity - 0.75).abs() < 0.01);
        let colour = middle.background.expect("colour");
        assert!(colour.r() > 0x60 && colour.r() < 0xa0, "red is between the endpoints: {colour:?}");
        assert!(colour.b() > 0x80 && colour.b() < 0xd0, "blue is between the endpoints: {colour:?}");
    }

    #[test]
    fn pseudo_elements_generate_content_boxes_in_box_tree_order() {
        let mut doc = parse("<body><p id=p>hi</p></body>");
        let sheet =
            parse_stylesheet("p::before{content:'B';display:block;height:12px} p::after{content:\"\";display:block;height:7px}", 800.0);
        generate_pseudo_elements(&mut doc, core::slice::from_ref(&sheet));
        let p = doc.find_tag("p").expect("p");
        let children = doc.nodes[p].children.clone();
        assert_eq!(children.len(), 3, "before, the text, after");
        assert_eq!(doc.attr(children[0], "data-stoat-pseudo"), Some("before"));
        assert_eq!(doc.attr(children[2], "data-stoat-pseudo"), Some("after"));
        let styles = compute_styles(&doc, core::slice::from_ref(&sheet), 800.0);
        assert_eq!(styles[children[0]].content.as_deref(), Some("B"));
        assert_eq!(styles[children[0]].display, Display::Block);
        assert_eq!(styles[children[2]].content.as_deref(), Some(""));
        assert_eq!(styles[p].display, Display::Block, "the originating element keeps its own box");
    }

    #[test]
    fn content_keywords_and_pseudo_selectors_parse() {
        assert_eq!(parse_content("\"hi\""), Some(String::from("hi")));
        assert_eq!(parse_content("''"), Some(String::new()));
        assert_eq!(parse_content("none"), None);
        assert_eq!(parse_content("normal"), None);
        assert_eq!(parse_content("counter(x)"), None);
        let mut doc = parse("<body><div class=x>t</div></body>");
        let sheet = parse_stylesheet(".x::before{content:none;display:block;height:9px}", 800.0);
        assert_eq!(sheet[0].selectors[0].pseudo, Some(PseudoElement::Before));
        generate_pseudo_elements(&mut doc, core::slice::from_ref(&sheet));
        let div = doc.find_tag("div").expect("div");
        let pseudo = doc.nodes[div].children[0];
        assert_eq!(doc.attr(pseudo, "data-stoat-pseudo"), Some("before"), "the rule still creates the node");
        let styles = compute_styles(&doc, core::slice::from_ref(&sheet), 800.0);
        assert_eq!(styles[pseudo].display, Display::None, "content:none generates no box");
    }

    #[test]
    fn generation_is_idempotent_when_external_rules_arrive_late() {
        let mut doc = parse("<body><div class=x>t</div></body>");
        let inline = parse_stylesheet(".x::before{content:'A';display:block}", 800.0);
        generate_pseudo_elements(&mut doc, core::slice::from_ref(&inline));
        let div = doc.find_tag("div").expect("div");
        assert_eq!(doc.nodes[div].children.len(), 2, "the ::before plus the text");
        let external = parse_stylesheet(".x::after{content:'B';display:block}", 800.0);
        generate_pseudo_elements(&mut doc, &[inline.clone(), external.clone()]);
        let div = doc.find_tag("div").expect("div");
        assert_eq!(doc.nodes[div].children.len(), 3, "the late ::after is added, the ::before is not duplicated");
        assert_eq!(doc.attr(doc.nodes[div].children[0], "data-stoat-pseudo"), Some("before"));
        assert_eq!(doc.attr(doc.nodes[div].children[2], "data-stoat-pseudo"), Some("after"));
    }
}
