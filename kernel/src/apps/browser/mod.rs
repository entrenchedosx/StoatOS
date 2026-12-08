//! StoatBrowser: a native web browser written for StoatOS.
//!
//! It fetches pages over the system's TCP stack (HTTP/1.1), parses HTML and CSS,
//! lays pages out with its own engine and paints them into a StoatGlass window.
//! The engine is Stoat's own, not Gecko or any other: see `docs/BROWSER.md` for
//! what it does and does not support (a bounded genuine JavaScript DOM shim;
//! PNG, baseline JPEG and GIF images).

// Nested `if let` blocks read better than let-chains in the event handlers here.
#![allow(clippy::collapsible_if)]

pub mod canvas;
pub mod cors;
pub mod css;
pub mod html;
pub mod http;
pub mod image;
pub mod js;
pub mod layout;
pub mod origin;
pub mod svg;
pub mod url;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use stoat_gfx::canvas::{Canvas, Surface};
use stoat_gfx::color::Color;
use stoat_gfx::font::Align;
use stoat_gfx::geom::{Point, Rect, Size};
use stoat_gfx::shape::Gradient as GfxGradient;
use stoat_input::{Button, Key, PointerEvent, PointerKind};

use self::html::Document;
use self::http::{Cookies, Framing, Response, ResponseHead};
use self::layout::{Fill, Item, Layout};
use self::url::Url;
use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::browser_net::{Connection, Recv, TlsContext};
use crate::ui::cursor::CursorKind;
use crate::ui::icons::{self, Glyph};
use crate::ui::theme::{Fonts, Theme, metrics, palette};
use crate::ui::widgets;

const TAB_BAR: i32 = 32;
const NAV_BAR: i32 = 38;
const CHROME: i32 = TAB_BAR + NAV_BAR;
const STATUS_BAR: i32 = 22;
const SCROLLBAR: i32 = 12;
const MAX_TABS: usize = 12;
const MAX_REDIRECTS: u8 = 8;
const PROFILE_PATH: &str = "/home/.stoat-browser";
const LOAD_TIMEOUT_MS: u64 = 30_000;
const CONNECT_TIMEOUT_MS: u64 = 12_000;
/// Stylesheets fetched at once. Six matches the per-origin connection budget
/// and covers the usual "HTML plus a handful of CSS files" page shape.
const MAX_SHEET_CONNECTIONS: usize = 6;
const MAX_IDLE_CONNECTIONS: usize = 6;
const DNS_TTL_MS: u64 = 120_000;
const POOL_IDLE_MS: u64 = 30_000;
/// In-memory cache bounds. Bounded so repeated navigation cannot grow memory.
const MAX_CACHE_BYTES: usize = 16 * 1024 * 1024;
const MAX_CACHE_ENTRY: usize = 4 * 1024 * 1024;
/// Repaint at most this often while a response streams in: a full window paint
/// costs more than the network progress it would show.
const PROGRESS_PAINT_MS: u64 = 100;
/// Wait at most this long for render-blocking styles before laying out anyway.
const CSS_SETTLE_MS: u64 = 600;
/// Total socket bytes drained per tick across every fetch. This bounds the
/// time spent in receive loops so typing and scrolling stay responsive while
/// six resources stream in; the page fetch gets the budget first.
const READ_BUDGET_PER_TICK: usize = 256 * 1024;
/// Per-stylesheet and total author CSS bounds, so six hostile 8 MiB sheets
/// cannot exhaust a small guest's memory.
const MAX_SHEET_TEXT: usize = 2 * 1024 * 1024;
const MAX_SHEET_TOTAL: usize = 8 * 1024 * 1024;
/// Image subresources fetched at once, and the most a page may queue. The
/// queue also carries CSS `background-image` bitmaps, so a real page with both
/// inline pictures and decorative backgrounds is not cut short at 32.
const MAX_IMAGE_CONNECTIONS: usize = 2;
const MAX_IMAGES: usize = 64;
/// Decoded image bytes held by one tab. The guest can boot with 128 MiB.
const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// Concurrent script fetch/XHR requests, and the total Web Storage quota per
/// origin. Both are real limits enforced by the browser process.
const MAX_JS_FETCHES: usize = 8;
const MAX_STORAGE_BYTES: usize = 5 * 1024 * 1024;
const MAX_STORAGE_KEY: usize = 1024;
/// Header bounds for a script request. The driver is a hostile peer: a page
/// could otherwise turn one protocol line into megabytes of header strings.
const MAX_FETCH_HEADERS: usize = 64;
const MAX_FETCH_HEADER_NAME: usize = 128;
const MAX_FETCH_HEADER_VALUE: usize = 4096;

#[derive(Clone, Debug, Default)]
struct FieldState {
    value: String,
    checked: bool,
    selected: usize,
}

#[derive(Clone, Copy, Debug)]
enum Purpose {
    Page { push_history: bool },
    Sheet,
    Image,
    Script,
}

/// One response body kept for reuse. Fresh entries are served without a
/// request; stale entries with a validator are revalidated conditionally.
#[derive(Clone, Debug)]
struct CacheEntry {
    url: String,
    content_type: String,
    body: Vec<u8>,
    stored_ms: u64,
    max_age_ms: u64,
    etag: Option<String>,
    last_modified: Option<String>,
    used_ms: u64,
}

impl CacheEntry {
    fn fresh(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.stored_ms) < self.max_age_ms
    }
}

#[derive(Default)]
struct Cache {
    entries: Vec<CacheEntry>,
    bytes: usize,
}

impl Cache {
    fn take(&mut self, url: &str) -> Option<CacheEntry> {
        let at = self.entries.iter().position(|entry| entry.url == url)?;
        self.bytes -= self.entries[at].body.len();
        Some(self.entries.remove(at))
    }

    fn put(&mut self, mut entry: CacheEntry, now_ms: u64) {
        if entry.body.len() > MAX_CACHE_ENTRY {
            return;
        }
        entry.used_ms = now_ms;
        if let Some(at) = self.entries.iter().position(|old| old.url == entry.url) {
            self.bytes -= self.entries[at].body.len();
            self.entries.remove(at);
        }
        self.bytes += entry.body.len();
        self.entries.push(entry);
        while self.bytes > MAX_CACHE_BYTES || self.entries.len() > 64 {
            let oldest = self.entries.iter().enumerate().min_by_key(|(_, entry)| entry.used_ms).map(|(at, _)| at);
            let Some(at) = oldest else { break };
            self.bytes -= self.entries[at].body.len();
            self.entries.remove(at);
        }
    }
}

#[derive(Clone, Debug)]
struct DnsEntry {
    host: String,
    address: [u8; 4],
    expires_ms: u64,
}

struct PooledConnection {
    key: String,
    conn: Connection,
    idle_since_ms: u64,
}

struct Fetch {
    url: Url,
    body: Option<(String, Vec<u8>)>,
    purpose: Purpose,
    /// Set when the subresource was requested with CORS (a `<img crossorigin>`
    /// load): the document origin the response must explicitly grant. The
    /// request carries `Origin`, and the response is checked with the same
    /// policy as fetch/XHR before any bitmap is recorded.
    cors: Option<origin::Origin>,
    redirects: u8,
    conn: Option<Connection>,
    /// The request has been written to the connection.
    sent: bool,
    raw: Vec<u8>,
    started_ms: u64,
    /// A pooled connection was reused, so a failed write may be retried once
    /// on a fresh socket before the page is reported as failed.
    reused: bool,
    retried: bool,
    /// A stale cache entry this request is revalidating.
    cached: Option<CacheEntry>,
    request_had_cookies: bool,
    /// Phase timings, all in milliseconds from the monotonic clock.
    dns_ms: u64,
    connect_started_ms: u64,
    handshake_ms: u64,
    sent_ms: u64,
    first_byte_ms: u64,
}

impl Fetch {
    fn new(url: Url, purpose: Purpose, body: Option<(String, Vec<u8>)>, redirects: u8, started_ms: u64) -> Fetch {
        Fetch {
            url,
            body,
            purpose,
            cors: None,
            redirects,
            conn: None,
            sent: false,
            raw: Vec::new(),
            started_ms,
            reused: false,
            retried: false,
            cached: None,
            request_had_cookies: false,
            dns_ms: 0,
            connect_started_ms: 0,
            handshake_ms: 0,
            sent_ms: 0,
            first_byte_ms: 0,
        }
    }

    fn key(&self) -> String {
        format!("{}:{}:{}", self.url.scheme, self.url.host, self.url.port)
    }
}

/// One queued `<img>` load. The CORS flag comes from the element's
/// `crossorigin` attribute and changes both the request and whether a
/// successful response can ever produce origin-clean pixels.
#[derive(Clone, Debug)]
struct QueuedImage {
    url: Url,
    cors: bool,
}

/// A script-originated fetch or XHR. It owns its own connection and decodes
/// the body incrementally, so a long response can reach the page before the
/// server has finished writing it.
/// How far a cross-origin request is through the CORS preflight protocol.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Preflight {
    /// Same-origin, or a CORS-safelisted request.
    NotNeeded,
    /// These non-safelisted header names must be granted before the request is
    /// written.
    Needed(Vec<String>),
    Passed,
}

struct JsFetch {
    id: String,
    url: Url,
    method: String,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
    /// The origin of the document that started the request, fixed at request
    /// time, and its wire form. A navigation cannot retarget a live request.
    document_origin: origin::Origin,
    document_origin_text: String,
    credentials: cors::Credentials,
    /// The target is a different origin from the document.
    cross_origin: bool,
    /// Send `Origin`: always when crossing an origin, and on same-origin
    /// requests whose method is not GET or HEAD.
    origin_header: bool,
    preflight: Preflight,
    preflight_sent: bool,
    conn: Option<Connection>,
    sent: bool,
    reused: bool,
    retried: bool,
    raw: Vec<u8>,
    head: Option<ResponseHead>,
    body_start: usize,
    emitted: usize,
    chunk_pos: usize,
    gzip_body: Vec<u8>,
    redirects: u8,
    started_ms: u64,
    sent_ms: u64,
    first_byte_ms: u64,
    /// Protocol lines waiting for the shell's stdin. They are collected while
    /// polling so the fetch loop never holds a borrow of the tab's session.
    out: Vec<String>,
    done: bool,
}

impl JsFetch {
    fn new(
        id: String,
        url: Url,
        method: String,
        headers: Vec<(String, String)>,
        body: Option<Vec<u8>>,
        now_ms: u64,
        document_origin: origin::Origin,
        credentials: cors::Credentials,
    ) -> JsFetch {
        let cross_origin = !document_origin.same_origin(&origin::Origin::of(&url, 0));
        let origin_header = cross_origin || !matches!(method.as_str(), "GET" | "HEAD");
        let preflight = if cross_origin && cors::needs_preflight(&method, &headers) {
            Preflight::Needed(cors::preflight_header_names(&headers))
        } else {
            Preflight::NotNeeded
        };
        let document_origin_text = document_origin.serialize();
        JsFetch {
            id,
            url,
            method,
            headers,
            body,
            document_origin,
            document_origin_text,
            credentials,
            cross_origin,
            origin_header,
            preflight,
            preflight_sent: false,
            conn: None,
            sent: false,
            reused: false,
            retried: false,
            raw: Vec::new(),
            head: None,
            body_start: 0,
            emitted: 0,
            chunk_pos: 0,
            gzip_body: Vec::new(),
            redirects: 0,
            started_ms: now_ms.max(1),
            sent_ms: 0,
            first_byte_ms: 0,
            out: Vec::new(),
            done: false,
        }
    }

    fn key(&self) -> String {
        format!("{}:{}:{}", self.url.scheme, self.url.host, self.url.port)
    }

    /// Recomputes the cross-origin policy after a redirect changed the target.
    /// A redirect can land back on the document's own origin or on a third
    /// origin that needs its own preflight; the `Origin` header stays once the
    /// request has crossed an origin, so a chain cannot shed it.
    fn retarget(&mut self) {
        self.cross_origin = !self.document_origin.same_origin(&origin::Origin::of(&self.url, 0));
        self.origin_header = self.origin_header || self.cross_origin || !matches!(self.method.as_str(), "GET" | "HEAD");
        self.preflight = if self.cross_origin && cors::needs_preflight(&self.method, &self.headers) {
            Preflight::Needed(cors::preflight_header_names(&self.headers))
        } else {
            Preflight::NotNeeded
        };
        self.preflight_sent = false;
    }

    fn error(&mut self, message: &str) {
        self.out.push(format!("X|{}|{}\n", self.id, hex_text(message)));
        self.done = true;
    }

    fn chunk(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.out.push(format!("C|{}|{}\n", self.id, hex_bytes(bytes)));
    }

    fn end(&mut self) {
        if !self.done {
            self.out.push(format!("Z|{}\n", self.id));
            self.done = true;
        }
    }
}

enum JsPoll {
    Pending,
    Done,
}

#[derive(Clone)]
struct TransitionRun {
    from: css::Style,
    to: css::Style,
    specs: Vec<css::Transition>,
    started_ms: u64,
    /// One flag per spec, so a long transition logs its measured midpoint once.
    midpoint_logged: Vec<bool>,
}

struct Tab {
    url: Option<Url>,
    title: String,
    doc: Option<Document>,
    layout: Layout,
    /// Parsed author rules: inline `<style>` sheets first, then external sheets
    /// in arrival order. Parsed once per stylesheet, not once per relayout.
    rules: Vec<Vec<css::Rule>>,
    /// Number of parsed author rules the generated boxes were last created
    /// from. External sheets arrive after the inline batch, so generation runs
    /// again when this count changes; existing boxes are never duplicated.
    pseudo_rule_count: usize,
    /// Parsed `@keyframes` blocks in stylesheet order. A later definition of
    /// the same name wins, matching the cascade.
    keyframes: Vec<css::Keyframes>,
    /// Cascaded styles, reused until the document, rules or width change. An
    /// animation frame then costs layout, not selector matching.
    base_styles: Option<Vec<css::Style>>,
    /// Reusable frame buffer for animation. Only elements that declare an
    /// animation are restored from `base_styles` and re-sampled, so a frame on
    /// a large page does not clone every computed style.
    frame_styles: Option<Vec<css::Style>>,
    /// Monotonic origin for CSS animations. Set when the first stylesheet with
    /// keyframes arrives, so a late stylesheet does not start already finished.
    animation_epoch_ms: u64,
    animation_started: bool,
    animation_running: bool,
    animation_next_ms: u64,
    /// Element under the pointer, for `:hover` matching.
    hover_node: Option<usize>,
    /// Element the pointer is pressed on (or a key-activated `tabindex`
    /// element), for `:active` matching. Ancestors match through the selector.
    active_node: Option<usize>,
    /// Running CSS transitions, keyed by node. The frame clock keeps ticking
    /// while this map is non-empty and stops when the last run is removed.
    transitions: BTreeMap<usize, TransitionRun>,
    transitions_applied: usize,
    inline_css: Vec<String>,
    sheet_css: Vec<String>,
    css_width: i32,
    layout_dirty: bool,
    /// One deadline-triggered layout has already run; later styles wait for the
    /// whole batch instead of forcing a layout each time one arrives.
    early_settled: bool,
    /// A settled (pending=0) layout has been logged for this cascade; animation
    /// frames must not flood the serial log once per frame.
    settle_logged: bool,
    css_deadline_ms: u64,
    scroll: i32,
    layout_width: i32,
    history: Vec<(String, i32)>,
    position: usize,
    page_fetch: Option<Fetch>,
    sheet_fetches: Vec<Fetch>,
    queued_sheets: Vec<Url>,
    seen_sheets: Vec<String>,
    image_fetches: Vec<Fetch>,
    queued_images: Vec<QueuedImage>,
    images: BTreeMap<String, image::DecodedImage>,
    image_bytes: usize,
    /// Live `<canvas>` backing stores, keyed by DOM node. A canvas has no
    /// surface until a script asks for a 2D context or the element is painted.
    canvases: BTreeMap<usize, canvas::CanvasState>,
    /// Scripts in document order, their external fetches, and the live shell
    /// process for this document. There is no script state shared between pages.
    scripts: Vec<js::Script>,
    script_fetches: Vec<Fetch>,
    queued_scripts: Vec<Url>,
    js: Option<js::Session>,
    js_started: bool,
    /// The next timer deadline reported by the shell, in absolute guest
    /// uptime milliseconds. The browser only sends a clock tick when it is due.
    js_wake_ms: Option<u64>,
    js_nodes: BTreeMap<String, usize>,
    /// Script fetch/XHR connections and their streaming output queue.
    js_fetches: Vec<JsFetch>,
    /// A rAF callback is pending; the browser keeps presenting frames.
    js_raf_pending: bool,
    /// Last compositor clock stamp that produced a frame command, so two
    /// paints in the same millisecond do not run callbacks twice.
    last_raf_frame_ms: u64,
    /// The document's origin, installed when the document is parsed. Script
    /// fetches, Web Storage and cookies key off this value; the content process
    /// never supplies it.
    origin: origin::Origin,
    /// sessionStorage is partitioned by origin inside this tab. It survives
    /// reloads and same-origin navigations and is invisible to every other
    /// origin.
    session_storage: BTreeMap<String, BTreeMap<String, String>>,
    fields: BTreeMap<usize, FieldState>,
    focus: Option<usize>,
    status: String,
    failed: bool,
    /// The page arrived over a TLS connection whose certificate verified.
    secure: bool,
}

impl Tab {
    /// Creates the `::before`/`::after` nodes once the document's rules are
    /// parsed. Returns whether nodes were added, which invalidates cached
    /// styles because the style vector is indexed by node.
    fn ensure_pseudo_elements(&mut self) -> bool {
        let total: usize = self.rules.iter().map(Vec::len).sum();
        if total == self.pseudo_rule_count {
            return false;
        }
        if total == 0 {
            return false;
        }
        let Some(doc) = self.doc.as_mut() else { return false };
        let before = doc.nodes.len();
        css::generate_pseudo_elements(doc, &self.rules);
        self.pseudo_rule_count = total;
        doc.nodes.len() != before
    }

    fn new() -> Tab {
        Tab {
            url: None,
            title: String::from("New Tab"),
            doc: None,
            layout: Layout::default(),
            rules: Vec::new(),
            pseudo_rule_count: 0,
            keyframes: Vec::new(),
            base_styles: None,
            frame_styles: None,
            animation_epoch_ms: 0,
            animation_started: false,
            animation_running: false,
            animation_next_ms: 0,
            hover_node: None,
            active_node: None,
            transitions: BTreeMap::new(),
            transitions_applied: 0,
            inline_css: Vec::new(),
            sheet_css: Vec::new(),
            css_width: 0,
            layout_dirty: false,
            early_settled: false,
            settle_logged: false,
            css_deadline_ms: 0,
            scroll: 0,
            layout_width: 0,
            history: Vec::new(),
            position: 0,
            page_fetch: None,
            sheet_fetches: Vec::new(),
            queued_sheets: Vec::new(),
            seen_sheets: Vec::new(),
            image_fetches: Vec::new(),
            queued_images: Vec::new(),
            images: BTreeMap::new(),
            image_bytes: 0,
            canvases: BTreeMap::new(),
            scripts: Vec::new(),
            script_fetches: Vec::new(),
            queued_scripts: Vec::new(),
            js: None,
            js_started: false,
            js_wake_ms: None,
            js_nodes: BTreeMap::new(),
            js_fetches: Vec::new(),
            js_raf_pending: false,
            last_raf_frame_ms: 0,
            origin: origin::Origin::Opaque(0),
            session_storage: BTreeMap::new(),
            fields: BTreeMap::new(),
            focus: None,
            status: String::new(),
            failed: false,
            secure: false,
        }
    }

    /// Creates or resizes a canvas backing store. A size change clears the
    /// pixels and resets the drawing state, as resizing a canvas must.
    fn resize_canvas(&mut self, node: usize, width: i32, height: i32) {
        let (width, height) = canvas::default_size(Some(width), Some(height));
        let same = self.canvases.get(&node).is_some_and(|state| state.width() == width && state.height() == height);
        if !same {
            if let Some(state) = canvas::CanvasState::new(width, height) {
                self.canvases.insert(node, state);
            }
        }
    }

    fn is_loading(&self) -> bool {
        self.page_fetch.is_some()
            || !self.sheet_fetches.is_empty()
            || !self.queued_sheets.is_empty()
            || !self.image_fetches.is_empty()
            || !self.queued_images.is_empty()
            || !self.script_fetches.is_empty()
            || !self.queued_scripts.is_empty()
    }

    /// Whether `node` is `ancestor` or a descendant of it.
    fn within(&self, ancestor: usize, node: usize) -> bool {
        let Some(doc) = self.doc.as_ref() else { return false };
        let mut at = Some(node);
        while let Some(index) = at {
            if index == ancestor {
                return true;
            }
            at = doc.nodes[index].parent;
        }
        false
    }

    fn cancel_loading(&mut self) {
        self.page_fetch = None;
        self.sheet_fetches.clear();
        self.queued_sheets.clear();
        self.image_fetches.clear();
        self.queued_images.clear();
        self.script_fetches.clear();
        self.queued_scripts.clear();
        if let Some(session) = self.js.take() {
            let _ = session.kill();
        }
        self.js_started = false;
        self.js_wake_ms = None;
        self.js_nodes.clear();
        self.js_fetches.clear();
        self.js_raf_pending = false;
        self.last_raf_frame_ms = 0;
    }

    fn relayout(&mut self, width: i32, height: i32) {
        let _ = self.relayout_timed(width, height);
    }

    /// Recomputes the cascade after a hover or focus change and starts a
    /// transition from the currently painted style to every property the new
    /// target changes. The old frame style is used when one exists, so reversing
    /// a hover mid-flight starts from the pixels on screen rather than snapping.
    fn refresh_state_styles(&mut self, width: i32, height: i32) {
        if self.ensure_pseudo_elements() {
            self.base_styles = None;
            self.frame_styles = None;
        }
        let Some(doc) = self.doc.as_ref() else { return };
        let old_base = self.base_styles.take();
        let old_frame = self.frame_styles.take();
        let target = css::compute_styles_with_state(
            doc,
            &self.rules,
            width as f32,
            css::PseudoState { hovered: self.hover_node, focused: self.focus, active: self.active_node },
        );
        if let Some(old) = old_base.as_deref() {
            let now = clock_ms();
            self.start_transitions(old, old_frame.as_deref(), &target, now);
        }
        self.base_styles = Some(target);
        self.frame_styles = None;
        self.settle_logged = false;
        self.layout_dirty = true;
        if !self.transitions.is_empty() {
            self.animation_running = true;
            self.animation_next_ms = clock_ms();
        }
        let _ = height;
    }

    fn start_transitions(&mut self, old_base: &[css::Style], old_frame: Option<&[css::Style]>, target: &[css::Style], now: u64) {
        self.transitions.clear();
        for (index, to) in target.iter().enumerate() {
            if to.transitions.is_empty() {
                continue;
            }
            let Some(from) = old_frame.and_then(|frame| frame.get(index)).or_else(|| old_base.get(index)) else { continue };
            let specs: Vec<css::Transition> = to
                .transitions
                .iter()
                .filter(|spec| spec.duration_ms > 0.0 && css::transition_differs(from, to, &spec.property))
                .cloned()
                .collect();
            if specs.is_empty() {
                continue;
            }
            let midpoint_logged = alloc::vec![false; specs.len()];
            self.transitions.insert(index, TransitionRun { from: from.clone(), to: to.clone(), specs, started_ms: now, midpoint_logged });
        }
        self.transitions_applied += self.transitions.len();
    }

    /// Recomputes styles and layout, returning (css parse, style, layout) in ms.
    /// The cascaded styles are cached; animation frames only re-sample them and
    /// rebuild the paint list.
    fn relayout_timed(&mut self, width: i32, height: i32) -> (u64, u64, u64) {
        if self.doc.is_none() {
            return (0, 0, 0);
        }
        let started = clock_ms();
        if self.css_width != width {
            self.rules.clear();
            self.keyframes.clear();
            self.transitions.clear();
            for text in self.inline_css.iter().chain(self.sheet_css.iter()) {
                let (rules, frames) = css::parse_stylesheet_all(text, width as f32);
                self.rules.push(rules);
                self.keyframes.extend(frames);
            }
            self.css_width = width;
            self.base_styles = None;
            self.frame_styles = None;
        }
        let css_ms = clock_ms().saturating_sub(started);
        let style_started = clock_ms();
        if self.ensure_pseudo_elements() {
            self.base_styles = None;
            self.frame_styles = None;
        }
        let doc = self.doc.as_ref().expect("document checked above");
        if self.base_styles.is_none() {
            let state = css::PseudoState { hovered: self.hover_node, focused: self.focus, active: self.active_node };
            self.base_styles = Some(css::compute_styles_with_state(doc, &self.rules, width as f32, state));
        }
        let now = clock_ms();
        if !self.animation_started && !self.keyframes.is_empty() {
            self.animation_epoch_ms = now;
            self.animation_started = true;
        }
        let mut animation_settled = false;
        let mut transitions_settled = false;
        let had_transitions = !self.transitions.is_empty();
        let has_transition_frames = had_transitions;
        if self.keyframes.is_empty() && !has_transition_frames {
            self.animation_running = false;
            self.frame_styles = None;
        } else {
            let (running, applied, any_animated) = {
                let base = self.base_styles.as_deref().unwrap_or(&[]);
                if self.frame_styles.as_ref().map_or(true, |styles| styles.len() != base.len()) {
                    self.frame_styles = Some(base.to_vec());
                }
                let frame_styles = self.frame_styles.as_mut().expect("frame buffer allocated");
                let mut running = false;
                let mut applied = 0usize;
                let mut any_animated = false;
                let mut finished = Vec::new();
                for index in 0..base.len() {
                    let has_animation = !base[index].animations.is_empty() && !self.keyframes.is_empty();
                    let has_transition = self.transitions.contains_key(&index);
                    if !has_animation && !has_transition {
                        continue;
                    }
                    any_animated = true;
                    frame_styles[index] = base[index].clone();
                    if has_animation {
                        let frame =
                            css::apply_animations_to(&mut frame_styles[index], &self.keyframes, self.animation_epoch_ms, now, width as f32);
                        running |= frame.running;
                        applied += frame.applied;
                    }
                    if let Some(run) = self.transitions.get_mut(&index) {
                        let (still, done) = apply_transition_run(&mut frame_styles[index], run, now);
                        running |= still;
                        if done {
                            finished.push(index);
                        }
                    }
                }
                for index in finished {
                    self.transitions.remove(&index);
                }
                (running, applied, any_animated)
            };
            if !any_animated {
                self.frame_styles = None;
            }
            if had_transitions && self.transitions.is_empty() {
                transitions_settled = true;
                crate::log::info!("browser", "transitions settled applied={}", self.transitions_applied);
            }
            if self.animation_running && !running && !self.keyframes.is_empty() {
                animation_settled = true;
                crate::log::info!(
                    "browser",
                    "animations settled applied={} after={}ms",
                    applied,
                    now.saturating_sub(self.animation_epoch_ms)
                );
            }
            self.animation_running = running;
        }
        let style_ms = clock_ms().saturating_sub(style_started);
        let layout_started = clock_ms();
        let styles: &[css::Style] = self.frame_styles.as_deref().or(self.base_styles.as_deref()).unwrap_or(&[]);
        self.layout = layout::layout_with_base(doc, styles, width, height, self.url.as_ref());
        if animation_settled || transitions_settled {
            // The ordinary probe lines are written when a document is shown,
            // before an animation has run. Log the settled geometry once so a
            // caller can assert what the animation actually produced.
            for (name, rect) in self.layout.probes.iter().take(32) {
                crate::log::info!("browser", "probe {name} x={} y={} w={} h={}", rect.x, rect.y, rect.w, rect.h);
            }
        }
        let layout_ms = clock_ms().saturating_sub(layout_started);
        self.layout_width = width;
        self.layout_dirty = false;
        // Pacing: never let animation frames monopolise the UI thread. A heavy
        // page animates at half the measured frame cost, capped at 10 fps.
        let cost = css_ms.saturating_add(style_ms).saturating_add(layout_ms).max(8);
        self.animation_next_ms = now.saturating_add(cost.saturating_mul(2).min(100));
        (css_ms, style_ms, layout_ms)
    }

    /// Adds one external stylesheet. It is parsed once; layout happens after
    /// the batch of stylesheets settles, not once per stylesheet.
    fn add_sheet(&mut self, text: String, width: i32) {
        let used: usize = self.sheet_css.iter().map(String::len).sum();
        if text.len() > MAX_SHEET_TEXT || used.saturating_add(text.len()) > MAX_SHEET_TOTAL {
            crate::log::info!("browser", "stylesheet ignored: {} bytes would exceed the page CSS limit", text.len());
            self.layout_dirty = true;
            return;
        }
        let (rules, frames) = css::parse_stylesheet_all(&text, width as f32);
        self.sheet_css.push(text);
        self.rules.push(rules);
        let had_kframe = !frames.is_empty();
        self.keyframes.extend(frames);
        // A stylesheet changes the cascade, so cached computed styles are stale.
        self.base_styles = None;
        self.frame_styles = None;
        self.hover_node = None;
        self.transitions.clear();
        self.settle_logged = false;
        self.layout_dirty = true;
        if had_kframe && !self.animation_started {
            self.animation_epoch_ms = clock_ms();
            self.animation_started = true;
        }
    }

    fn max_scroll(&self, page_h: i32) -> i32 {
        (self.layout.height + 16 - page_h).max(0)
    }
}

/// Applies one node's running transitions to its frame style. Returns
/// `(still_running, all_specs_finished)`. A midpoint line is written once per
/// spec so the harness can assert a measured intermediate value.
fn apply_transition_run(style: &mut css::Style, run: &mut TransitionRun, now: u64) -> (bool, bool) {
    let elapsed = now.saturating_sub(run.started_ms) as f32;
    let mut running = false;
    let mut all_done = true;
    for index in 0..run.specs.len() {
        let spec = run.specs[index].clone();
        let duration = spec.duration_ms.max(0.0001);
        let local = if elapsed < spec.delay_ms {
            running = true;
            all_done = false;
            0.0
        } else {
            ((elapsed - spec.delay_ms) / duration).clamp(0.0, 1.0)
        };
        if local < 1.0 {
            running = true;
            all_done = false;
        }
        let progress = spec.timing.ease(local);
        css::apply_transition(style, &run.from, &run.to, &spec.property, progress);
        if !run.midpoint_logged[index] && local >= 0.5 {
            run.midpoint_logged[index] = true;
            crate::log::info!(
                "browser",
                "transition {} from={} to={} value={} at={}ms delay={}ms duration={}ms",
                spec.property,
                css::transition_value_text(&run.from, &spec.property),
                css::transition_value_text(&run.to, &spec.property),
                css::transition_value_text(style, &spec.property),
                elapsed as u64,
                spec.delay_ms as u64,
                spec.duration_ms as u64
            );
        }
    }
    (running, all_done)
}

pub struct Browser {
    tabs: Vec<Tab>,
    active: usize,
    address: String,
    caret: usize,
    address_focus: bool,
    /// The address text is selected: the next character replaces it.
    address_selected: bool,
    size: Size,
    hover: Option<String>,
    bookmarks: Vec<(String, String)>,
    visited: Vec<(String, String)>,
    cookies: Cookies,
    notice: Option<(String, String)>,
    #[cfg(not(feature = "legacy-desktop"))]
    package_download: Option<(Url, String, Vec<u8>)>,
    pointer: Point,
    chrome_hover: Option<usize>,
    /// TLS configuration, built on the first https load.
    tls: Option<TlsContext>,
    cache: Cache,
    dns: Vec<DnsEntry>,
    pool: Vec<PooledConnection>,
    profile_dirty: bool,
    last_profile_save_ms: u64,
    last_progress_paint_ms: u64,
    /// localStorage is host-owned and persisted in the profile, keyed by the
    /// serialized document origin.
    storage: BTreeMap<String, BTreeMap<String, String>>,
    storage_bytes: usize,
    /// Makes every opaque (local) document's storage bucket unique without
    /// needing a random source on the parse path.
    opaque_serial: u64,
}

// -------------------------------------------------------------- built-in pages

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn message_page(title: &str, detail: &str, hint: &str) -> String {
    format!(
        "<html><head><title>{t}</title><style>body{{background:#f6f6f8;color:#222;font-family:sans-serif}} .box{{max-width:560px;margin:60px auto;padding:24px;background:#fff;border:1px solid #d8d8de}} h1{{font-size:22px;margin-top:0}} p{{color:#555}}</style></head><body><div class=box><h1>{t}</h1><p>{d}</p><p>{h}</p></div></body></html>",
        t = escape(title),
        d = escape(detail),
        h = escape(hint)
    )
}

fn home_page(bookmarks: &[(String, String)], visited: &[(String, String)]) -> String {
    let mut marks = String::new();
    for (url, title) in bookmarks.iter().take(40) {
        marks.push_str(&format!(
            "<li><a href=\"{u}\">{t}</a> <span class=u>{u}</span></li>",
            u = escape(url),
            t = escape(if title.is_empty() { url } else { title })
        ));
    }
    if marks.is_empty() {
        marks.push_str("<li class=u>No bookmarks yet. Press Ctrl+D on a page to add one.</li>");
    }
    let mut recent = String::new();
    for (url, title) in visited.iter().rev().take(8) {
        recent.push_str(&format!(
            "<li><a href=\"{u}\">{t}</a></li>",
            u = escape(url),
            t = escape(if title.is_empty() { url } else { title })
        ));
    }
    if recent.is_empty() {
        recent.push_str("<li class=u>Nothing visited yet.</li>");
    }
    format!(
        "<html><head><title>StoatBrowser</title><style>body{{background:#f6f6f8;color:#222;font-family:sans-serif}} .wrap{{max-width:640px;margin:40px auto;padding:0 16px}} h1{{font-size:34px;margin-bottom:4px}} .u{{color:#777;font-size:12px}} .cols{{display:flex;gap:24px}} .cols div{{flex:1;background:#fff;border:1px solid #d8d8de;padding:12px}} h2{{font-size:16px;margin-top:0}} ul{{padding-left:18px}}</style></head><body><div class=wrap><h1>StoatBrowser</h1><p class=u>Type an address in the bar above. Enter an HTTP or HTTPS address.</p><div class=cols><div><h2>Bookmarks</h2><ul>{marks}</ul></div><div><h2>Recently visited</h2><ul>{recent}</ul></div></div><p class=u>Shortcuts: Ctrl+T new tab, Ctrl+W close tab, Ctrl+L address bar, Ctrl+D bookmark, Alt+Left/Right back and forward, F5 reload.</p></div></body></html>"
    )
}

fn plain_text_page(text: &str) -> String {
    format!("<html><head><title>text</title></head><body><pre>{}</pre></body></html>", escape(text))
}

// ------------------------------------------------------------------- the app

impl Default for Browser {
    fn default() -> Self {
        Self::new(None)
    }
}

enum Poll {
    Pending,
    Complete(Response),
    Failed(String),
}

fn clock_ms() -> u64 {
    crate::time::uptime_ms()
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|window| window == needle)
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from_digit((byte >> 4) as u32, 16).unwrap_or('0'));
        out.push(char::from_digit((byte & 0xf) as u32, 16).unwrap_or('0'));
    }
    out
}

fn hex_text(text: &str) -> String {
    hex_bytes(text.as_bytes())
}

fn unhex_text(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut at = 0;
    while at + 1 < bytes.len() {
        let hi = (bytes[at] as char).to_digit(16);
        let lo = (bytes[at + 1] as char).to_digit(16);
        match (hi, lo) {
            (Some(hi), Some(lo)) => out.push((hi * 16 + lo) as u8),
            _ => break,
        }
        at += 2;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Browser {
    pub fn new(arg: Option<&str>) -> Browser {
        let mut browser = Browser {
            tabs: alloc::vec![Tab::new()],
            active: 0,
            address: String::new(),
            caret: 0,
            address_focus: false,
            address_selected: false,
            size: AppKind::Browser.default_size(),
            hover: None,
            bookmarks: Vec::new(),
            visited: Vec::new(),
            cookies: Cookies::default(),
            notice: None,
            #[cfg(not(feature = "legacy-desktop"))]
            package_download: None,
            pointer: Point::new(0, 0),
            chrome_hover: None,
            tls: None,
            cache: Cache::default(),
            dns: Vec::new(),
            pool: Vec::new(),
            profile_dirty: false,
            last_profile_save_ms: 0,
            last_progress_paint_ms: 0,
            storage: BTreeMap::new(),
            storage_bytes: 0,
            opaque_serial: 0,
        };
        browser.load_profile();
        let start = arg.filter(|a| !a.is_empty()).map_or_else(|| String::from("about:home"), String::from);
        browser.navigate(&start, true);
        browser
    }

    fn tab(&mut self) -> &mut Tab {
        let at = self.active.min(self.tabs.len() - 1);
        &mut self.tabs[at]
    }

    fn page_height(&self) -> i32 {
        (self.size.h - CHROME - STATUS_BAR).max(40)
    }

    fn page_width(&self) -> i32 {
        (self.size.w - SCROLLBAR).max(100)
    }

    // ---------------------------------------------------------------- profile

    fn load_profile(&mut self) {
        let Ok(bytes) = crate::fs::with(|fs| fs.read_file(PROFILE_PATH)) else {
            crate::log::info!("browser", "profile: none saved yet");
            return;
        };
        let text = String::from_utf8_lossy(&bytes);
        for line in text.lines() {
            let mut parts = line.split('\t');
            match (parts.next(), parts.next(), parts.next(), parts.next()) {
                (Some("B"), Some(url), title, _) if self.bookmarks.len() < 200 => {
                    self.bookmarks.push((String::from(url), String::from(title.unwrap_or(""))))
                }
                (Some("H"), Some(url), title, _) if self.visited.len() < 200 => {
                    self.visited.push((String::from(url), String::from(title.unwrap_or(""))))
                }
                (Some("C"), Some(domain), Some(name), Some(value)) => self.cookies.load(domain, name, value),
                (Some("L"), Some(origin), Some(key), Some(value)) => {
                    // Opaque documents get a fresh bucket per document and are
                    // never persisted; a stale `null#` line would otherwise be
                    // reloaded as if it were a real origin.
                    if origin.starts_with("null#") {
                        continue;
                    }
                    let (key, value) = (unhex_text(key), unhex_text(value));
                    if !key.is_empty() && self.storage_bytes.saturating_add(key.len() + value.len()) <= MAX_STORAGE_BYTES {
                        let entries = self.storage.entry(String::from(origin)).or_default();
                        if !entries.contains_key(&key) {
                            self.storage_bytes += key.len() + value.len();
                            entries.insert(key, value);
                        }
                    }
                }
                _ => {}
            }
        }
        crate::log::info!(
            "browser",
            "profile: {} bookmark(s), {} visited, {} cookie(s)",
            self.bookmarks.len(),
            self.visited.len(),
            self.cookies.entries().len()
        );
    }

    fn save_profile(&mut self) {
        let mut text = String::new();
        for (url, title) in &self.bookmarks {
            text.push_str(&format!("B\t{url}\t{}\n", title.replace(['\t', '\n'], " ")));
        }
        for (url, title) in self.visited.iter().rev().take(100).rev() {
            text.push_str(&format!("H\t{url}\t{}\n", title.replace(['\t', '\n'], " ")));
        }
        for cookie in self.cookies.entries() {
            if !cookie.value.contains(['\t', '\n']) && !cookie.name.contains(['\t', '\n']) {
                text.push_str(&format!("C\t{}\t{}\t{}\n", cookie.domain, cookie.name, cookie.value));
            }
        }
        for (origin, entries) in &self.storage {
            if origin.contains(['\t', '\n']) || origin.starts_with("null#") {
                continue;
            }
            for (key, value) in entries {
                text.push_str(&format!("L\t{origin}\t{}\t{}\n", hex_text(key), hex_text(value)));
            }
        }
        if crate::fs::with(|fs| fs.write_file(PROFILE_PATH, text.as_bytes())).is_err() {
            self.notice = Some((String::from("Browser"), String::from("Couldn't save your bookmarks and history.")));
        }
    }

    // ------------------------------------------------------------- navigation

    /// Starts loading `text` (an address-bar string or URL) in the current tab.
    pub fn navigate(&mut self, text: &str, push_history: bool) {
        let Some(url) = url::from_address_bar(text) else {
            let tab = self.tab();
            tab.status = String::from("That is not a valid address");
            return;
        };
        self.start_page(url, None, push_history, 0);
    }

    /// A web page may not steer the browser to the local filesystem. Local
    /// pages and the address bar can still open `file:` URLs.
    fn may_open(from: &Url, to: &Url) -> bool {
        !(matches!(from.scheme.as_str(), "http" | "https") && to.scheme == "file")
    }

    fn start_page(&mut self, url: Url, body: Option<(String, Vec<u8>)>, push_history: bool, redirects: u8) {
        let now = clock_ms();
        let tab = self.tab();
        tab.cancel_loading();
        tab.failed = false;
        tab.seen_sheets.clear();
        match url.scheme.as_str() {
            "about" | "file" => {
                tab.layout_dirty = false;
                self.finish_local(url, push_history);
            }
            _ => {
                // A fresh cache entry is served without touching the network;
                // a stale one with a validator is revalidated conditionally.
                let mut stale = None;
                if body.is_none() && self.cookies.header_for(&url.host).is_empty() {
                    if let Some(entry) = self.cache.take(&url.without_fragment()) {
                        if entry.fresh(now) {
                            let cached_body = entry.body.clone();
                            let content_type = entry.content_type.clone();
                            self.cache.put(entry, now);
                            crate::log::info!("browser", "cache hit {}", url.without_fragment());
                            self.display_body(url, &content_type, &cached_body, push_history);
                            return;
                        }
                        if entry.etag.is_some() || entry.last_modified.is_some() {
                            stale = Some(entry);
                        }
                    }
                }
                let mut fetch = Fetch::new(url.clone(), Purpose::Page { push_history }, body, redirects, now);
                fetch.cached = stale;
                let tab = self.tab();
                tab.status = format!("Connecting to {}...", url.host);
                tab.css_deadline_ms = 0;
                tab.early_settled = false;
                tab.page_fetch = Some(fetch);
                if self.active_is_current() {
                    self.address = url.to_text();
                    self.caret = self.address.len();
                }
            }
        }
    }

    fn active_is_current(&self) -> bool {
        true
    }

    fn finish_local(&mut self, url: Url, push_history: bool) {
        let html = if url.scheme == "about" {
            match url.path.as_str() {
                "home" | "" => home_page(&self.bookmarks, &self.visited),
                "blank" => String::from("<html><body></body></html>"),
                "bookmarks" => home_page(&self.bookmarks, &self.visited),
                other => message_page("Unknown page", &format!("about:{other} does not exist."), "Try about:home."),
            }
        } else {
            match crate::fs::with(|fs| fs.read_file(url.path_only())) {
                Ok(bytes) => {
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    let lower = url.path_only().to_ascii_lowercase();
                    if lower.ends_with(".html") || lower.ends_with(".htm") || lower.ends_with(".xhtml") {
                        text
                    } else {
                        plain_text_page(&text)
                    }
                }
                Err(_) => message_page("File not found", &format!("{} could not be read.", url.to_text()), "Check the path and try again."),
            }
        };
        self.show_html(url, &html, push_history);
    }

    /// Displays a decoded response body as the current page.
    fn display_body(&mut self, url: Url, kind: &str, body: &[u8], push_history: bool) {
        #[cfg(not(feature = "legacy-desktop"))]
        if url.scheme == "https" {
            let filename = url.path_only().rsplit('/').next().unwrap_or("");
            let catalogue = url.to_text() == stoat_pkg::repository::WEB_INDEX || filename.ends_with(".sidx");
            if catalogue || stoat_util::assoc::is_package_name(filename) {
                self.offer_package(url, body, catalogue, push_history);
                return;
            }
        }
        let text = String::from_utf8_lossy(body).into_owned();
        let html = if kind.contains("html") || kind.contains("xml") && text.contains("<html") {
            text
        } else if kind.starts_with("text/") || kind.contains("json") || kind.contains("javascript") || kind.contains("xml") {
            plain_text_page(&text)
        } else {
            message_page(
                "This file type cannot be displayed",
                &format!("{url} is {kind} ({} bytes).", body.len(), url = url.to_text(), kind = kind.split(';').next().unwrap_or(kind)),
                "Images, downloads and other media are not supported yet.",
            )
        };
        self.show_html(url, &html, push_history);
    }

    #[cfg(not(feature = "legacy-desktop"))]
    fn offer_package(&mut self, url: Url, bytes: &[u8], catalogue: bool, push_history: bool) {
        self.package_download = None;
        let filename = if catalogue { "stoatpackages.sidx" } else { url.path_only().rsplit('/').next().unwrap_or("") };
        let safe_name = !filename.starts_with('.')
            && filename.len() <= 128
            && filename.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'));
        let valid_header = if catalogue { stoat_pkg::repository::has_header(bytes) } else { stoat_pkg::has_magic(bytes) };
        let html = if safe_name && valid_header {
            self.package_download = Some((url.clone(), String::from(filename), bytes.to_vec()));
            if catalogue {
                message_page(
                    "StoatPackages catalogue",
                    filename,
                    "Press Ctrl+S to save. Run update with the saved path in Terminal to verify and apply it.",
                )
            } else {
                message_page(
                    "Application package",
                    filename,
                    "Press Ctrl+S to save to Downloads. Apps checks the publisher before installing.",
                )
            }
        } else {
            message_page("Package unavailable", "The server returned an invalid file or filename.", "Check the package link and try again.")
        };
        self.show_html(url, &html, push_history);
    }

    #[cfg(not(feature = "legacy-desktop"))]
    fn save_package(&mut self) -> bool {
        use stoat_rt::posix::{close, open, open_file, write};

        let Some((url, name, body)) = self.package_download.as_ref() else { return false };
        if self.tabs[self.active].url.as_ref() != Some(url) {
            return false;
        }
        let directory = "/home/stoat/Downloads";
        let mut saved = None;
        let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
        if crate::fs::with(|fs| stoat_vfs::fs::create_dir_all(fs, directory)).is_ok() {
            for copy in 0..100 {
                let target = if copy == 0 { format!("{directory}/{name}") } else { format!("{directory}/{stem}-{copy}.{extension}") };
                let fd = match open_file(&target, open::O_WRONLY | open::O_CREAT | open::O_EXCL) {
                    Ok(fd) => fd,
                    Err(stoat_rt::Error(stoat_rt::protocol::abi::errno::EEXIST)) => continue,
                    Err(_) => break,
                };
                let complete = body.chunks(16 * 1024).all(|chunk| write(fd, chunk) == Ok(chunk.len()));
                let closed = close(fd).is_ok();
                if complete && closed {
                    saved = Some(target);
                } else {
                    let _ = stoat_rt::remove(&target);
                }
                break;
            }
        }
        if let Some(target) = saved {
            self.tab().status = format!("Saved {target}");
            crate::log::info!("browser", "saved download {target}");
            self.package_download = None;
        } else {
            self.tab().status = format!("Could not save {name} in Downloads. Check available space and permissions.");
        }
        true
    }

    /// Displays `html` as the current page of the active tab.
    fn show_html(&mut self, url: Url, html: &str, push_history: bool) {
        let width = self.page_width();
        let height = self.page_height();
        let parse_started = clock_ms();
        let doc = html::parse(html);
        let parse_ms = clock_ms().saturating_sub(parse_started);
        let title = doc.title();
        let fragment = url.fragment.clone();
        let text = url.to_text();
        let inline_css = doc.style_sheets();
        let (scripts, queued_scripts) = js::collect(&doc, &url);
        let (host_title, queued) = {
            let mut sheets: Vec<Url> = Vec::new();
            let mut seen: Vec<String> = Vec::new();
            for i in 0..doc.nodes.len() {
                if doc.tag(i) == Some("link")
                    && doc.attr(i, "rel").is_some_and(|r| r.to_ascii_lowercase().split_whitespace().any(|t| t == "stylesheet"))
                {
                    if let Some(href) = doc.attr(i, "href").and_then(|h| url.join(h)) {
                        let key = href.without_fragment();
                        if matches!(href.scheme.as_str(), "http" | "https" | "file")
                            && Self::may_open(&url, &href)
                            && sheets.len() < 6
                            && !seen.iter().any(|have| have == &key)
                        {
                            seen.push(key);
                            sheets.push(href);
                        }
                    }
                }
            }
            (if title.is_empty() { text.clone() } else { title.clone() }, (sheets, seen))
        };
        let (queued, seen_sheets) = queued;
        // The origin is fixed when the document is installed. A local document
        // gets a fresh opaque bucket; two local files never share one.
        let document_origin = {
            self.opaque_serial = self.opaque_serial.saturating_add(1);
            origin::Origin::of(&url, self.opaque_serial)
        };
        let mut queued_images: Vec<QueuedImage> = Vec::new();
        let mut seen_images: Vec<String> = Vec::new();
        for i in 0..doc.nodes.len() {
            if doc.tag(i) != Some("img") {
                continue;
            }
            let Some(src) = doc.attr(i, "src").and_then(|src| url.join(src)) else { continue };
            let key = src.without_fragment();
            if matches!(src.scheme.as_str(), "http" | "https" | "file")
                && Self::may_open(&url, &src)
                && queued_images.len() < MAX_IMAGES
                && !seen_images.iter().any(|have| have == &key)
            {
                seen_images.push(key);
                let cors = doc.attr(i, "crossorigin").is_some();
                queued_images.push(QueuedImage { url: src, cors });
            }
        }
        let mut fields = BTreeMap::new();
        for i in 0..doc.nodes.len() {
            match doc.tag(i) {
                Some("input") => {
                    let kind = doc.attr(i, "type").unwrap_or("text");
                    fields.insert(
                        i,
                        FieldState {
                            value: String::from(doc.attr(i, "value").unwrap_or("")),
                            checked: doc.attr(i, "checked").is_some() && matches!(kind, "checkbox" | "radio"),
                            selected: 0,
                        },
                    );
                }
                Some("textarea") => {
                    fields.insert(i, FieldState { value: doc.text_content(i), checked: false, selected: 0 });
                }
                Some("select") => {
                    let options: Vec<usize> = (0..doc.nodes.len())
                        .filter(|&o| doc.tag(o) == Some("option") && doc.ancestor_with_tag(o, "select") == Some(i))
                        .collect();
                    let selected = options.iter().position(|&o| doc.attr(o, "selected").is_some()).unwrap_or(0);
                    fields.insert(i, FieldState { value: String::new(), checked: false, selected });
                }
                _ => {}
            }
        }
        // Run a local fetch of file:// sheets immediately; http sheets are queued.
        let at_tab = self.active.min(self.tabs.len() - 1);
        let old_scroll = {
            let tab = &mut self.tabs[at_tab];
            let previous = tab.url.as_ref().map(Url::to_text);
            if let Some(prev) = previous {
                if let Some(entry) = tab.history.get_mut(tab.position) {
                    if entry.0 == prev {
                        entry.1 = tab.scroll;
                    }
                }
            }
            0
        };
        let _ = old_scroll;
        let (css_ms, style_ms, layout_ms) = {
            let tab = &mut self.tabs[at_tab];
            tab.doc = Some(doc);
            tab.pseudo_rule_count = 0;
            tab.inline_css = inline_css;
            tab.sheet_css.clear();
            let inline_started = clock_ms();
            tab.rules.clear();
            tab.keyframes.clear();
            for text in tab.inline_css.iter() {
                let (rules, frames) = css::parse_stylesheet_all(text, width as f32);
                tab.rules.push(rules);
                tab.keyframes.extend(frames);
            }
            let inline_ms = clock_ms().saturating_sub(inline_started);
            tab.css_width = width;
            tab.base_styles = None;
            tab.frame_styles = None;
            tab.animation_epoch_ms = clock_ms();
            tab.animation_started = !tab.keyframes.is_empty();
            tab.animation_running = false;
            tab.animation_next_ms = 0;
            tab.settle_logged = false;
            tab.layout_dirty = false;
            tab.early_settled = false;
            tab.css_deadline_ms = 0;
            tab.fields = fields;
            tab.focus = None;
            tab.hover_node = None;
            tab.active_node = None;
            tab.transitions.clear();
            tab.transitions_applied = 0;
            tab.title = host_title.clone();
            tab.secure = url.scheme == "https";
            tab.url = Some(url.clone());
            tab.origin = document_origin.clone();
            tab.scroll = 0;
            tab.queued_sheets = queued;
            tab.seen_sheets = seen_sheets;
            tab.image_fetches.clear();
            tab.images.clear();
            tab.image_bytes = 0;
            tab.scripts = scripts;
            tab.script_fetches.clear();
            tab.queued_scripts = queued_scripts;
            if let Some(session) = tab.js.take() {
                let _ = session.kill();
            }
            tab.js_started = false;
            tab.js_wake_ms = None;
            tab.js_nodes.clear();
            tab.status = String::new();
            if push_history {
                tab.history.truncate(tab.position + usize::from(!tab.history.is_empty()));
                tab.history.push((text.clone(), 0));
                tab.position = tab.history.len() - 1;
            } else if let Some(entry) = tab.history.get_mut(tab.position) {
                entry.0 = text.clone();
            }
            let (css_ms, style_ms, layout_ms) = tab.relayout_timed(width, height);
            // Decorative backgrounds are discovered from the finished display
            // list: only images that a styled element actually uses are fetched.
            let mut backgrounds: Vec<Url> = Vec::new();
            collect_background_images(&tab.layout.items, &mut backgrounds);
            for src in backgrounds {
                let key = src.without_fragment();
                if queued_images.len() >= MAX_IMAGES || seen_images.iter().any(|have| have == &key) {
                    continue;
                }
                if !Self::may_open(&url, &src) {
                    continue;
                }
                seen_images.push(key);
                queued_images.push(QueuedImage { url: src, cors: false });
            }
            tab.queued_images = queued_images;
            (css_ms.saturating_add(inline_ms), style_ms, layout_ms)
        };
        {
            let tab = &self.tabs[at_tab];
            crate::log::info!(
                "browser",
                "loaded {text} title={host_title:?} nodes={} items={} links={} height={}",
                tab.doc.as_ref().map_or(0, |d| d.nodes.len()),
                tab.layout.painted_items(),
                tab.layout.links.len(),
                tab.layout.height
            );
            crate::log::info!(
                "browser",
                "layout groups={} items={} probes={} height={}",
                tab.layout.groups(),
                tab.layout.painted_items(),
                tab.layout.probes.len(),
                tab.layout.height
            );
            for (name, rect) in tab.layout.probes.iter().take(32) {
                crate::log::info!("browser", "probe {name} x={} y={} w={} h={}", rect.x, rect.y, rect.w, rect.h);
            }
            for (index, rect) in tab.layout.headings.iter().take(4).enumerate() {
                let font = tab.layout.heading_fonts.get(index).copied().unwrap_or(0.0);
                crate::log::info!("browser", "probe heading{index} x={} y={} w={} h={} font={font:.2}", rect.x, rect.y, rect.w, rect.h);
            }
            crate::log::info!(
                "browser",
                "render parse_ms={parse_ms} css_ms={css_ms} style_ms={style_ms} layout_ms={layout_ms} nodes={} items={}",
                tab.doc.as_ref().map_or(0, |d| d.nodes.len()),
                tab.layout.painted_items()
            );
            for (i, link) in tab.layout.links.iter().take(8).enumerate() {
                crate::log::info!(
                    "browser",
                    "link {i} {} at {},{} size {}x{}",
                    link.href,
                    link.rect.x + link.rect.w / 2,
                    link.rect.y + link.rect.h / 2 + CHROME,
                    link.rect.w,
                    link.rect.h
                );
            }
            for (rect, node) in
                tab.layout.items.iter().filter_map(|i| if let Item::Field { rect, node } = i { Some((rect, node)) } else { None }).take(6)
            {
                crate::log::info!("browser", "field {node} at {},{}", rect.x + rect.w / 2, rect.y + rect.h / 2 + CHROME);
            }
        }
        self.address = text.clone();
        self.caret = self.address.len();
        if let Some(fragment) = fragment {
            self.scroll_to_anchor(&fragment);
        }
        if matches!(url.scheme.as_str(), "http" | "file") && !host_title.is_empty() {
            self.visited.retain(|(u, _)| *u != text);
            self.visited.push((text, host_title));
            if self.visited.len() > 200 {
                self.visited.remove(0);
            }
            self.profile_dirty = true;
        }
        self.pump_sheets();
        self.pump_images();
        self.pump_scripts();
        self.maybe_start_js(at_tab);
    }

    fn scroll_to_anchor(&mut self, fragment: &str) {
        let page_h = self.page_height();
        let tab = self.tab();
        if let Some((_, y)) = tab.layout.anchors.iter().find(|(id, _)| id == fragment) {
            tab.scroll = (*y).clamp(0, tab.max_scroll(page_h));
        }
    }

    /// Starts queued stylesheet fetches up to the per-page connection budget.
    /// Cached sheets are applied without a request; file sheets are read here.
    fn pump_sheets(&mut self) {
        let at = self.active.min(self.tabs.len() - 1);
        if self.tabs[at].page_fetch.is_some() {
            return;
        }
        let width = self.page_width();
        let now = clock_ms();
        loop {
            if self.tabs[at].sheet_fetches.len() >= MAX_SHEET_CONNECTIONS {
                break;
            }
            let Some(url) = self.tabs[at].queued_sheets.first().cloned() else { break };
            self.tabs[at].queued_sheets.remove(0);
            if url.scheme == "file" {
                let text =
                    crate::fs::with(|fs| fs.read_file(url.path_only())).ok().map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
                if let Some(text) = text {
                    self.tabs[at].add_sheet(text, width);
                }
                continue;
            }
            let key = url.without_fragment();
            let mut stale = None;
            if self.cookies.header_for(&url.host).is_empty() {
                if let Some(entry) = self.cache.take(&key) {
                    if entry.fresh(now) {
                        let text = String::from_utf8_lossy(&entry.body).into_owned();
                        self.cache.put(entry, now);
                        crate::log::info!("browser", "cache hit {key}");
                        self.tabs[at].add_sheet(text, width);
                        continue;
                    }
                    if entry.etag.is_some() || entry.last_modified.is_some() {
                        stale = Some(entry);
                    }
                }
            }
            let mut fetch = Fetch::new(url.clone(), Purpose::Sheet, None, 0, now);
            fetch.cached = stale;
            if self.tabs[at].css_deadline_ms == 0 {
                self.tabs[at].css_deadline_ms = now.saturating_add(CSS_SETTLE_MS);
            }
            self.tabs[at].sheet_fetches.push(fetch);
        }
    }

    /// Starts queued image fetches up to the per-page connection budget.
    /// Cached images are decoded without a request; file images are read here.
    fn pump_images(&mut self) {
        let at = self.active.min(self.tabs.len() - 1);
        if self.tabs[at].page_fetch.is_some() {
            return;
        }
        let now = clock_ms();
        loop {
            if self.tabs[at].image_fetches.len() >= MAX_IMAGE_CONNECTIONS {
                break;
            }
            let Some(image) = self.tabs[at].queued_images.first().cloned() else { break };
            self.tabs[at].queued_images.remove(0);
            let url = image.url;
            if url.scheme == "file" {
                if let Ok(bytes) = crate::fs::with(|fs| fs.read_file(url.path_only())) {
                    // A local file read has no response origin to trust; mark it
                    // opaque so it always taints rather than silently comparing
                    // equal to another opaque document.
                    self.install_image(at, &url, &bytes, image::ImageOrigin::opaque());
                }
                continue;
            }
            let source_origin = origin::Origin::of(&url, 0);
            let key = url.without_fragment();
            let document = self.tabs[at].origin.clone();
            let same_origin = !document.is_opaque() && document.same_origin(&source_origin);
            let mut stale = None;
            // Cached bodies carry no CORS grant of their own, so a cross-origin
            // image is never served from the cache: its provenance is decided by
            // this response's headers, not by whoever filled the cache first.
            if same_origin && self.cookies.header_for(&url.host).is_empty() {
                if let Some(entry) = self.cache.take(&key) {
                    if entry.fresh(now) {
                        let body = entry.body.clone();
                        self.cache.put(entry, now);
                        crate::log::info!("browser", "cache hit {key}");
                        self.install_image(at, &url, &body, image::ImageOrigin::from_response(source_origin, false));
                        continue;
                    }
                    if entry.etag.is_some() || entry.last_modified.is_some() {
                        stale = Some(entry);
                    }
                }
            }
            let mut fetch = Fetch::new(url, Purpose::Image, None, 0, now);
            fetch.cached = stale;
            if image.cors {
                fetch.cors = Some(document);
            }
            self.tabs[at].image_fetches.push(fetch);
        }
    }

    /// Starts external script fetches. The order of `Tab::scripts` is the page
    /// order; fetches may finish out of order, but execution waits for every
    /// slot so inline and external code runs in the order the document author
    /// wrote it.
    fn pump_scripts(&mut self) {
        let at = self.active.min(self.tabs.len() - 1);
        if self.tabs[at].page_fetch.is_some() {
            return;
        }
        let now = clock_ms();
        loop {
            if self.tabs[at].script_fetches.len() >= 2 || self.tabs[at].queued_scripts.is_empty() {
                break;
            }
            let url = self.tabs[at].queued_scripts.remove(0);
            self.tabs[at].script_fetches.push(Fetch::new(url, Purpose::Script, None, 0, now));
        }
    }

    fn maybe_start_js(&mut self, at: usize) {
        if self.tabs[at].js_started || self.tabs[at].js.is_some() {
            return;
        }
        if self.tabs[at].page_fetch.is_some()
            || !self.tabs[at].script_fetches.is_empty()
            || !self.tabs[at].queued_scripts.is_empty()
            || self.tabs[at].scripts.is_empty()
            // A fetch can finish while another completion is rebuilding the
            // fetch queue. Never launch the helper with an external script whose
            // body has not arrived; wait for the text or an explicit failure.
            || self.tabs[at].scripts.iter().any(|s| s.inline.is_none() && s.text.is_none() && !s.failed)
        {
            return;
        }
        let source = {
            let tab = &self.tabs[at];
            let Some(doc) = tab.doc.as_ref() else { return };
            let base = tab.url.as_ref().map(|url| url.without_fragment()).unwrap_or_default();
            js::driver(doc, &tab.scripts, &base)
        };
        let source = match source {
            Ok(source) => source,
            Err(error) => {
                crate::log::error!("browser", "js unavailable: {error}");
                self.tabs[at].status = format!("JavaScript unavailable: {error}");
                self.tabs[at].js_started = true;
                return;
            }
        };
        let failed: Vec<&str> = self.tabs[at].scripts.iter().filter(|s| s.failed).map(|s| s.key.as_str()).collect();
        for key in failed {
            crate::log::error!("browser", "js external script failed: {key}");
        }
        match js::Session::start(&source) {
            Ok(session) => {
                let tabs = &mut self.tabs[at];
                tabs.js_nodes.clear();
                if let Some(doc) = tabs.doc.as_ref() {
                    for index in 0..doc.nodes.len() {
                        tabs.js_nodes.insert(index.to_string(), index);
                    }
                }
                tabs.js = Some(session);
                tabs.js_started = true;
                crate::log::info!("browser", "js engine started path={} sha256=verified scripts={}", js::HELPER_PATH, tabs.scripts.len());
            }
            Err(error) => {
                crate::log::error!("browser", "js unavailable: {error}");
                self.tabs[at].status = format!("JavaScript unavailable: {error}");
                self.tabs[at].js_started = true;
            }
        }
    }

    /// Applies one document's protocol operations to the live DOM. A mutation
    /// marks layout dirty; the ordinary style/layout/paint path then runs, so a
    /// script cannot claim a paint it did not trigger.
    fn apply_js_ops(&mut self, at: usize, ops: Vec<js::Op>) {
        let mut changed = false;
        // Text-only updates (the kerncode typing effect is one) must not cancel
        // an unrelated navigation hover transition. Structural/style changes do
        // invalidate the transition cache.
        let mut styles_changed = false;
        let mut logs = 0usize;
        let mut errors = 0usize;
        let mut done = false;
        let mut queries = Vec::new();
        let mut replies: Vec<String> = Vec::new();
        for op in ops {
            match op {
                js::Op::Log(text) => {
                    logs += 1;
                    crate::log::info!("browser", "js console: {text}");
                    self.tabs[at].status = format!("JavaScript: {text}");
                }
                js::Op::Error(message) => {
                    errors += 1;
                    crate::log::error!("browser", "js error: {message}");
                    self.tabs[at].status = format!("JavaScript error: {message}");
                }
                js::Op::Create { id, tag, text } => {
                    let tab = &mut self.tabs[at];
                    let Some(doc) = tab.doc.as_mut() else { continue };
                    let node = if tag == "#text" { doc.create_text(&text) } else { doc.create_element(&tag) };
                    if let Some(node) = node {
                        if tag != "#text" && !text.is_empty() {
                            if let Some(child) = doc.create_text(&text) {
                                let _ = doc.append_child(node, child);
                            }
                        }
                        tab.js_nodes.insert(id, node);
                        changed = true;
                        styles_changed = true;
                    }
                }
                js::Op::Append { parent, child } => {
                    let tab = &mut self.tabs[at];
                    let (Some(parent), Some(child)) = (tab.js_nodes.get(&parent).copied(), tab.js_nodes.get(&child).copied()) else {
                        continue;
                    };
                    let Some(doc) = tab.doc.as_mut() else { continue };
                    changed |= doc.append_child(parent, child);
                    styles_changed = true;
                }
                js::Op::Insert { parent, reference, child } => {
                    let tab = &mut self.tabs[at];
                    let (Some(parent), Some(reference), Some(child)) =
                        (tab.js_nodes.get(&parent).copied(), tab.js_nodes.get(&reference).copied(), tab.js_nodes.get(&child).copied())
                    else {
                        continue;
                    };
                    let Some(doc) = tab.doc.as_mut() else { continue };
                    changed |= doc.insert_before(parent, child, Some(reference));
                    styles_changed = true;
                }
                js::Op::Text { id, text } => {
                    let tab = &mut self.tabs[at];
                    let Some(node) = tab.js_nodes.get(&id).copied() else { continue };
                    let Some(doc) = tab.doc.as_mut() else { continue };
                    changed |= doc.set_text_content(node, &text);
                    // Text length is the visible typing effect's real progress;
                    // it proves a script's textContent writes reached the live
                    // document without logging page-specific strings.
                    crate::log::info!("browser", "js text id={id} len={}", text.chars().count());
                }
                js::Op::Attr { id, name, value } => {
                    let tab = &mut self.tabs[at];
                    let Some(node) = tab.js_nodes.get(&id).copied() else { continue };
                    let mut canvas_size = None;
                    if let Some(doc) = tab.doc.as_mut() {
                        doc.set_attr(node, &name, &value);
                        if doc.tag(node) == Some("canvas") && (name == "width" || name == "height") {
                            let read = |attr: &str| doc.attr(node, attr).and_then(|v| v.trim().parse::<i32>().ok());
                            canvas_size = Some((read("width"), read("height")));
                        }
                    }
                    if let Some((width, height)) = canvas_size {
                        let (width, height) = canvas::default_size(width, height);
                        tab.resize_canvas(node, width, height);
                    }
                    changed = true;
                    styles_changed = true;
                }
                js::Op::Style { id, name, value } => {
                    let tab = &mut self.tabs[at];
                    let Some(node) = tab.js_nodes.get(&id).copied() else { continue };
                    let Some(doc) = tab.doc.as_mut() else { continue };
                    set_inline_style(doc, node, &name, &value);
                    changed = true;
                    styles_changed = true;
                }
                js::Op::Class { id, action, name } => {
                    let tab = &mut self.tabs[at];
                    let Some(node) = tab.js_nodes.get(&id).copied() else { continue };
                    let Some(doc) = tab.doc.as_mut() else { continue };
                    let current = String::from(doc.attr(node, "class").unwrap_or(""));
                    let mut classes: Vec<&str> = current.split_whitespace().collect();
                    match action.as_str() {
                        "add" if !classes.iter().any(|c| *c == name) => classes.push(&name),
                        "remove" => classes.retain(|c| *c != name),
                        _ => {}
                    }
                    doc.set_attr(node, "class", &classes.join(" "));
                    changed = true;
                    styles_changed = true;
                }
                js::Op::Remove { id } => {
                    let tab = &mut self.tabs[at];
                    let Some(node) = tab.js_nodes.get(&id).copied() else { continue };
                    let Some(doc) = tab.doc.as_mut() else { continue };
                    changed |= doc.remove_child(node);
                    styles_changed = true;
                }
                js::Op::Canvas { id, command, args } => {
                    let tab = &mut self.tabs[at];
                    let Some(node) = tab.js_nodes.get(&id).copied() else { continue };
                    match command.as_str() {
                        "open" | "size" => {
                            let width = args.first().and_then(|v| v.parse::<i32>().ok()).unwrap_or(canvas::DEFAULT_WIDTH);
                            let height = args.get(1).and_then(|v| v.parse::<i32>().ok()).unwrap_or(canvas::DEFAULT_HEIGHT);
                            tab.resize_canvas(node, width, height);
                        }
                        "di" => {
                            let Some(doc) = tab.doc.as_ref() else { continue };
                            let Some(source_node) = args.first().and_then(|id| tab.js_nodes.get(id)).copied() else { continue };
                            let tag = doc.tag(source_node);
                            let src = doc.attr(source_node, "src").unwrap_or("");
                            let value = |i: usize| args.get(i).and_then(|v| v.parse::<f32>().ok()).unwrap_or(-1.0);
                            let (sx, sy, sw, sh, dx, dy, dw, dh) =
                                (value(1), value(2), value(3), value(4), value(5), value(6), value(7), value(8));
                            match tag {
                                Some("img") => {
                                    let Some(image) = tab.images.get(src) else { continue };
                                    // Origin-cleanliness is decided from the recorded response provenance,
                                    // against the origin of the document that owns this canvas.
                                    let taints = !image.origin.readable_by(&tab.origin);
                                    if let Some(state) = tab.canvases.get_mut(&node) {
                                        state.draw_image(&image.surface, sx, sy, sw, sh, dx, dy, dw, dh, taints);
                                    }
                                }
                                Some("canvas") => {
                                    // A canvas used as a drawImage source carries its own cleanliness:
                                    // drawing a tainted canvas onward taints the destination.
                                    let Some(source) = tab.canvases.remove(&source_node) else { continue };
                                    let taints = source.is_tainted();
                                    if source_node != node {
                                        if let Some(state) = tab.canvases.get_mut(&node) {
                                            state.draw_image(source.surface(), sx, sy, sw, sh, dx, dy, dw, dh, taints);
                                        }
                                    }
                                    tab.canvases.insert(source_node, source);
                                }
                                _ => continue,
                            }
                        }
                        _ => {
                            if let Some(state) = tab.canvases.get_mut(&node) {
                                state.apply(&command, &args);
                            }
                        }
                    }
                    changed = true;
                }
                js::Op::QueryCanvas { id, command, args } => {
                    queries.push(js::Op::QueryCanvas { id, command, args });
                }
                js::Op::Ready => {
                    crate::log::info!("browser", "js ready: startup scripts and load events finished");
                }
                js::Op::Wake(delay) => {
                    // The shell reports the delay until its next due timer. Turn
                    // that into an absolute guest deadline when the report arrives,
                    // so shell startup time never eats into the authored delay.
                    self.tabs[at].js_wake_ms = delay.map(|ms| clock_ms().saturating_add(ms));
                }
                js::Op::QueryRect(id) => queries.push(js::Op::QueryRect(id)),
                js::Op::QueryViewport => queries.push(js::Op::QueryViewport),
                js::Op::QueryScroll(y) => queries.push(js::Op::QueryScroll(y)),
                js::Op::QueryStorage { kind, op, key, value } => {
                    queries.push(js::Op::QueryStorage { kind, op, key, value });
                }
                js::Op::QueryCookie => queries.push(js::Op::QueryCookie),
                js::Op::SetCookie(value) => queries.push(js::Op::SetCookie(value)),
                js::Op::QueryResolve { base, spec } => queries.push(js::Op::QueryResolve { base, spec }),
                js::Op::Raf(pending) => self.tabs[at].js_raf_pending = pending,
                js::Op::Abort(id) => {
                    // Dropping the connection aborts the request at the socket
                    // level; no further head/chunk/end events can reach the page.
                    self.tabs[at].js_fetches.retain(|fetch| fetch.id != id);
                }
                js::Op::Fetch { id, kind: _, method, url, headers, body, credentials } => {
                    let base = self.tabs[at].url.clone();
                    let parsed = base.as_ref().and_then(|base| base.join(&url)).or_else(|| Url::parse(&url));
                    let Some(parsed) = parsed else {
                        replies.push(format!("X|{id}|{}\n", hex_text("invalid URL")));
                        continue;
                    };
                    // The method is a page-controlled string on the request
                    // line. Validate it here, not when it is written to a
                    // socket, so a CR/LF cannot become a second request.
                    if !http::method_ok(&method) {
                        replies.push(format!("X|{id}|{}\n", hex_text("invalid request method")));
                        continue;
                    }
                    let method = method.to_ascii_uppercase();
                    let allowed = matches!(parsed.scheme.as_str(), "http" | "https")
                        && base.as_ref().map_or(true, |from| Self::may_open(from, &parsed));
                    if !allowed {
                        replies.push(format!("X|{id}|{}\n", hex_text("the request URL is not allowed")));
                        continue;
                    }
                    if self.tabs[at].js_fetches.len() >= MAX_JS_FETCHES {
                        replies.push(format!("X|{id}|{}\n", hex_text("too many concurrent requests")));
                        continue;
                    }
                    let mut extra = Vec::new();
                    for line in headers.lines().take(MAX_FETCH_HEADERS) {
                        if let Some((name, value)) = line.split_once(':') {
                            let (name, value) = (name.trim(), value.trim());
                            // Forbidden headers are dropped here, before the CORS
                            // classification: a header the browser will never
                            // send must not force a preflight for a header the
                            // server can never allow.
                            if http::header_allowed_from_script(name)
                                && name.len() <= MAX_FETCH_HEADER_NAME
                                && value.len() <= MAX_FETCH_HEADER_VALUE
                            {
                                extra.push((String::from(name), String::from(value)));
                            }
                        }
                    }
                    let body = if method.eq_ignore_ascii_case("GET") || body.is_empty() { None } else { Some(body) };
                    let document_origin = self.tabs[at].origin.clone();
                    self.tabs[at].js_fetches.push(JsFetch::new(
                        id,
                        parsed,
                        method,
                        extra,
                        body,
                        clock_ms(),
                        document_origin,
                        cors::Credentials::parse(&credentials),
                    ));
                }
                js::Op::Done => done = true,
            }
        }
        let tab = &mut self.tabs[at];
        if changed {
            // The cascade is indexed by node id. New script nodes make the
            // cached vector shorter than the document, so the next layout must
            // recompute styles instead of indexing past the old slice.
            tab.base_styles = None;
            tab.frame_styles = None;
            if styles_changed {
                tab.transitions.clear();
            }
            tab.layout_dirty = true;
            tab.settle_logged = false;
        }
        // A synchronous query blocks the helper in readline. Apply the batch,
        // then recompute once before answering: a `getBoundingClientRect`
        // issued right after a style or text mutation must describe the
        // document the script just changed, not the previous frame.
        if !queries.is_empty() && self.tabs[at].layout_dirty && self.tabs[at].doc.is_some() {
            let width = self.page_width();
            let height = self.page_height();
            self.tabs[at].relayout_timed(width, height);
        }
        for line in replies {
            if let Some(session) = self.tabs[at].js.as_mut() {
                session.send_raw(&line);
            }
        }
        for query in queries {
            let reply = self.answer_js_query(at, query);
            if reply.is_empty() {
                continue;
            }
            if let Some(session) = self.tabs[at].js.as_mut() {
                session.send_raw(&reply);
            }
        }
        crate::log::info!("browser", "js protocol logs={logs} errors={errors} dom_changed={changed} done={done}");
    }

    /// Answers one synchronous query while the shell is blocked in `readline`.
    /// Storage and cookies live here, not in the shell, so a reload starts a new
    /// process but reads the same persisted values.
    fn answer_js_query(&mut self, at: usize, query: js::Op) -> String {
        match query {
            js::Op::QueryRect(id) => {
                let tab = &self.tabs[at];
                let rect = tab
                    .js_nodes
                    .get(&id)
                    .copied()
                    .and_then(|node| tab.layout.hits.iter().rev().find(|(_, hit)| *hit == node).map(|(rect, _)| *rect));
                let (x, y, w, h) = rect.map_or((0, 0, 0, 0), |r| (r.x, r.y, r.w, r.h));
                format!("R|{id}|{x}|{y}|{w}|{h}\n")
            }
            js::Op::QueryViewport => {
                let page_h = self.page_height();
                let tab = &self.tabs[at];
                format!("V|{}|{}|{}|{}\n", tab.scroll, page_h, self.page_width(), tab.layout.height)
            }
            js::Op::QueryScroll(y) => {
                let page_h = self.page_height();
                let tab = &mut self.tabs[at];
                let max = tab.max_scroll(page_h);
                tab.scroll = y.clamp(0, max);
                String::from("S|ok\n")
            }
            js::Op::QueryStorage { kind, op, key, value } => {
                // The key comes from the browser's origin model, never from a
                // string the content process could choose.
                let origin = self.tabs[at].origin.key();
                match kind.as_str() {
                    "local" => {
                        if op == "set" {
                            if key.len() > MAX_STORAGE_KEY || value.len() > MAX_STORAGE_BYTES {
                                return String::from("O|err|quota exceeded\n");
                            }
                            let old =
                                self.storage.get(&origin).and_then(|entries| entries.get(&key)).map_or(0, |value| key.len() + value.len());
                            let next = self.storage_bytes.saturating_sub(old).saturating_add(key.len() + value.len());
                            if next > MAX_STORAGE_BYTES {
                                return String::from("O|err|quota exceeded\n");
                            }
                            self.storage.entry(origin).or_default().insert(key, value);
                            self.storage_bytes = next;
                            self.profile_dirty = true;
                            return String::from("O|ok\n");
                        }
                        let entries = self.storage.get(&origin);
                        match op.as_str() {
                            "get" => entries
                                .and_then(|entries| entries.get(&key))
                                .map_or_else(|| String::from("G|0\n"), |value| format!("G|1|{}\n", hex_text(value))),
                            "length" => format!("O|{}\n", entries.map_or(0, |entries| entries.len())),
                            "key" => entries
                                .and_then(|entries| entries.keys().nth(key.parse().unwrap_or(usize::MAX)))
                                .map_or_else(|| String::from("G|0\n"), |key| format!("G|1|{}\n", hex_text(key))),
                            "remove" => {
                                if let Some(entries) = self.storage.get_mut(&origin) {
                                    if let Some(old) = entries.remove(&key) {
                                        self.storage_bytes = self.storage_bytes.saturating_sub(key.len() + old.len());
                                    }
                                }
                                self.profile_dirty = true;
                                String::from("O|ok\n")
                            }
                            "clear" => {
                                if let Some(entries) = self.storage.get_mut(&origin) {
                                    let used = entries.iter().map(|(key, value)| key.len() + value.len()).sum::<usize>();
                                    entries.clear();
                                    self.storage_bytes = self.storage_bytes.saturating_sub(used);
                                }
                                self.profile_dirty = true;
                                String::from("O|ok\n")
                            }
                            _ => String::from("O|err|unknown operation\n"),
                        }
                    }
                    "session" => {
                        let entries = self.tabs[at].session_storage.entry(origin.clone()).or_default();
                        match op.as_str() {
                            "get" => entries.get(&key).map_or_else(|| String::from("G|0\n"), |value| format!("G|1|{}\n", hex_text(value))),
                            "set" => {
                                if key.len() > MAX_STORAGE_KEY {
                                    return String::from("O|err|quota exceeded\n");
                                }
                                let old = entries.get(&key).map_or(0, |value| key.len() + value.len());
                                let used: usize = entries.iter().map(|(key, value)| key.len() + value.len()).sum();
                                if used.saturating_sub(old).saturating_add(key.len() + value.len()) > MAX_STORAGE_BYTES {
                                    return String::from("O|err|quota exceeded\n");
                                }
                                entries.insert(key, value);
                                String::from("O|ok\n")
                            }
                            "length" => format!("O|{}\n", entries.len()),
                            "key" => entries
                                .keys()
                                .nth(key.parse().unwrap_or(usize::MAX))
                                .map_or_else(|| String::from("G|0\n"), |key| format!("G|1|{}\n", hex_text(key))),
                            "remove" => {
                                entries.remove(&key);
                                String::from("O|ok\n")
                            }
                            "clear" => {
                                entries.clear();
                                String::from("O|ok\n")
                            }
                            _ => String::from("O|err|unknown operation\n"),
                        }
                    }
                    _ => String::from("O|err|unknown storage\n"),
                }
            }
            js::Op::QueryCookie => {
                let host = self.tabs[at].url.as_ref().map(|url| url.host.clone()).unwrap_or_default();
                format!("K|{}\n", hex_text(&self.cookies.script_header_for(&host)))
            }
            js::Op::QueryCanvas { id, command, args } => {
                let tab = &self.tabs[at];
                let Some(node) = tab.js_nodes.get(&id).copied() else { return String::from("C|0\n") };
                let number = |at: usize| args.get(at).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
                // Every pixel-read command refuses a tainted canvas here, in the browser
                // process that owns the pixels. The content process only ever receives
                // this error reply, so there is no script-visible check to skip and no
                // path that returns tainted bytes at all.
                let tainted = tab.canvases.get(&node).is_some_and(|state| state.is_tainted());
                let denied = || format!("C|!{}\n", hex_text("The canvas has been tainted by cross-origin data."));
                match command.as_str() {
                    "measure" => {
                        let text = unhex_text(args.first().map(String::as_str).unwrap_or(""));
                        let width = tab.canvases.get(&node).map_or(0, |state| state.measure(&text));
                        format!("C|{width}\n")
                    }
                    "row" if tainted => denied(),
                    "row" => {
                        let (x, y, w) = (number(0), number(1), number(2).max(0).min(canvas::MAX_DIMENSION));
                        let hex = match tab.canvases.get(&node) {
                            Some(state) => state.row_hex(x, y, w),
                            None => {
                                let mut blank = String::new();
                                for _ in 0..w * 4 {
                                    blank.push_str("00");
                                }
                                blank
                            }
                        };
                        format!("C|{hex}\n")
                    }
                    "pngsize" if tainted => denied(),
                    "pngsize" => format!("C|{}\n", tab.canvases.get(&node).map_or(0, |state| state.to_png().len())),
                    "pngchunk" if tainted => denied(),
                    "pngchunk" => {
                        let offset = number(0).max(0) as usize;
                        let Some(state) = tab.canvases.get(&node) else { return String::from("C|\n") };
                        let png = state.to_png();
                        let end = (offset + 2048).min(png.len());
                        let slice = png.get(offset..end).unwrap_or(&[]);
                        format!("C|{}\n", hex_bytes(slice))
                    }
                    _ => String::new(),
                }
            }
            js::Op::QueryResolve { base, spec } => {
                let resolved = Url::parse(&base)
                    .and_then(|base| base.join(&spec))
                    .filter(|url| matches!(url.scheme.as_str(), "http" | "https"))
                    .map(|url| url.without_fragment());
                match resolved {
                    Some(url) => format!("U|1|{}\n", hex_text(&url)),
                    None => format!("U|0|{}\n", hex_text("cannot resolve this module specifier")),
                }
            }
            js::Op::SetCookie(value) => {
                let Some(host) = self.tabs[at].url.as_ref().map(|url| url.host.clone()) else {
                    return String::from("O|err|no document origin\n");
                };
                self.cookies.store(&host, &value);
                self.profile_dirty = true;
                String::from("O|ok\n")
            }
            _ => String::new(),
        }
    }

    /// Polls the per-document shell process. Console output and DOM operations
    /// are consumed incrementally; a timeout kills the isolated process rather
    /// than freezing the browser.
    fn poll_js(&mut self, at: usize) -> bool {
        let mut ops = Vec::new();
        let mut ended = false;
        let mut timed_out = false;
        if let Some(session) = self.tabs[at].js.as_mut() {
            if session.timed_out() {
                timed_out = true;
            } else {
                let (read, closed) = session.drain();
                ops = read;
                ended = closed;
            }
        }
        let had_ops = !ops.is_empty();
        if had_ops {
            self.apply_js_ops(at, ops);
        }
        if timed_out {
            if let Some(session) = self.tabs[at].js.take() {
                let _ = session.kill();
            }
            crate::log::error!("browser", "js timeout after {} ms; the document script process was killed", js::TIMEOUT_MS);
            self.tabs[at].status = String::from("JavaScript stopped after the time limit");
            self.tabs[at].layout_dirty = true;
            return true;
        }
        if ended {
            if let Some(session) = self.tabs[at].js.take() {
                let end = session.finish();
                crate::log::info!("browser", "js engine finished statuses={:?}", end.statuses);
            }
            let width = self.page_width();
            let height = self.page_height();
            let (css_ms, style_ms, layout_ms) = self.tabs[at].relayout_timed(width, height);
            crate::log::info!(
                "browser",
                "js layout css_ms={css_ms} style_ms={style_ms} layout_ms={layout_ms} items={} height={}",
                self.tabs[at].layout.painted_items(),
                self.tabs[at].layout.height
            );
            if let Some(doc) = self.tabs[at].doc.as_ref() {
                for probe in ["target", "jsbox"] {
                    if let Some(node) = (0..doc.nodes.len()).find(|&index| doc.attr(index, "data-probe") == Some(probe)) {
                        let style = self.tabs[at].base_styles.as_ref().and_then(|styles| styles.get(node));
                        crate::log::info!(
                            "browser",
                            "js dom {probe} node={node} style={:?} class={:?} display={:?} background={:?}",
                            doc.attr(node, "style"),
                            doc.attr(node, "class"),
                            style.map(|s| s.display),
                            style.and_then(|s| s.background)
                        );
                    }
                }
            }
            for (name, rect) in self.tabs[at].layout.probes.iter().take(32) {
                crate::log::info!("browser", "probe {name} x={} y={} w={} h={}", rect.x, rect.y, rect.w, rect.h);
            }
            return true;
        }
        had_ops
    }

    /// Decodes one image and binds it to every `<img>` node that resolved to
    /// the same URL. The intrinsic size becomes the element's width/height
    /// attributes (CSS still wins), and a relayout paints the pixels.
    fn install_image(&mut self, at: usize, url: &Url, body: &[u8], source: image::ImageOrigin) {
        let key = url.without_fragment();
        if self.tabs[at].images.contains_key(&key) || self.tabs[at].image_bytes >= MAX_IMAGE_BYTES {
            return;
        }
        let mut decoded = match image::decode_image(body) {
            Ok(decoded) => decoded,
            Err(error) => {
                crate::log::info!("browser", "image {key} rejected: {error}");
                return;
            }
        };
        // Record provenance where the response is still known. The canvas draws
        // with this later, against the document origin that draws it.
        decoded.origin = source;
        let bytes = (decoded.width as usize).saturating_mul(decoded.height as usize).saturating_mul(4);
        if self.tabs[at].image_bytes.saturating_add(bytes) > MAX_IMAGE_BYTES {
            crate::log::info!("browser", "image {key} ignored: the page's image budget is full");
            return;
        }
        let (width, height, format) = (decoded.width, decoded.height, decoded.format);
        let base = self.tabs[at].url.clone();
        let mut nodes: Vec<usize> = Vec::new();
        if let (Some(doc), Some(base)) = (self.tabs[at].doc.as_ref(), base.as_ref()) {
            for i in 0..doc.nodes.len() {
                if doc.tag(i) != Some("img") {
                    continue;
                }
                if doc.attr(i, "src").and_then(|src| base.join(src)).map(|src| src.without_fragment()) == Some(key.clone()) {
                    nodes.push(i);
                }
            }
        }
        // An image whose element already declares both dimensions cannot change
        // the page's geometry. The display list already carries the resolved
        // source key, so a repaint is enough; a full relayout per image is the
        // slowest part of loading a picture-heavy page. Only an auto-sized image
        // needs the intrinsic size written back and a fresh layout.
        let mut geometry_changed = false;
        let tab = &mut self.tabs[at];
        if let Some(doc) = tab.doc.as_mut() {
            for node in nodes {
                doc.set_attr(node, "src", &key);
                if doc.attr(node, "width").is_none() {
                    doc.set_attr(node, "width", &width.to_string());
                    geometry_changed = true;
                }
                if doc.attr(node, "height").is_none() {
                    doc.set_attr(node, "height", &height.to_string());
                    geometry_changed = true;
                }
            }
        }
        tab.images.insert(key.clone(), decoded);
        tab.image_bytes = tab.image_bytes.saturating_add(bytes);
        if geometry_changed {
            tab.layout_dirty = true;
        }
        crate::log::info!(
            "browser",
            "image {key} {width}x{height} {format} decoded layout={}",
            if geometry_changed { "full" } else { "preserved" }
        );
    }

    fn go_back(&mut self) {
        self.history_step(-1);
    }

    fn go_forward(&mut self) {
        self.history_step(1);
    }

    fn history_step(&mut self, delta: i32) {
        let tab = self.tab();
        let target = tab.position as i32 + delta;
        if target < 0 || target as usize >= tab.history.len() {
            return;
        }
        let scroll = tab.scroll;
        if let Some(entry) = tab.history.get_mut(tab.position) {
            entry.1 = scroll;
        }
        tab.position = target as usize;
        let (url, saved_scroll) = tab.history[tab.position].clone();
        self.navigate(&url, false);
        // Restoring the scroll position happens once the page has loaded.
        self.tab().scroll = saved_scroll;
    }

    fn reload(&mut self) {
        if let Some(url) = self.tab().url.clone() {
            self.start_page(url, None, false, 0);
        }
    }

    fn new_tab(&mut self, text: &str) {
        if self.tabs.len() >= MAX_TABS {
            self.notice = Some((String::from("Browser"), String::from("Too many tabs are open. Close one to open another.")));
            return;
        }
        self.tabs.push(Tab::new());
        self.active = self.tabs.len() - 1;
        self.navigate(text, true);
    }

    fn close_tab(&mut self, index: usize) -> bool {
        if self.tabs.len() <= 1 {
            return true;
        }
        self.tabs.remove(index);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        } else if index < self.active {
            self.active -= 1;
        }
        self.sync_address();
        false
    }

    fn sync_address(&mut self) {
        let text = self.tab().url.as_ref().map(Url::to_text).unwrap_or_default();
        self.address = text;
        self.caret = self.address.len();
    }

    fn toggle_bookmark(&mut self) {
        let Some(url) = self.tab().url.clone() else { return };
        if matches!(url.scheme.as_str(), "about") {
            return;
        }
        let text = url.without_fragment();
        let title = self.tab().title.clone();
        if let Some(at) = self.bookmarks.iter().position(|(u, _)| *u == text) {
            self.bookmarks.remove(at);
            self.notice = Some((String::from("Bookmark removed"), title));
        } else if self.bookmarks.len() < 200 {
            self.bookmarks.push((text, title.clone()));
            self.notice = Some((String::from("Bookmark added"), title));
        }
        self.save_profile();
    }

    // ---------------------------------------------------------------- loading

    /// Drives the page fetch and every stylesheet fetch. Returns whether the
    /// window needs repainting; progress repaints are rate-limited separately.
    fn drive_fetch(&mut self, now_ms: u64) -> bool {
        let at = self.active.min(self.tabs.len() - 1);
        let mut redraw = self.poll_js(at);
        redraw |= self.poll_js_fetches(at, now_ms);
        let mut progress = false;

        let mut budget = READ_BUDGET_PER_TICK;
        if let Some(mut fetch) = self.tabs[at].page_fetch.take() {
            let before = fetch.raw.len();
            match self.poll_fetch(&mut fetch, now_ms, &mut budget) {
                Poll::Pending => {
                    progress |= fetch.raw.len() != before;
                    self.tabs[at].page_fetch = Some(fetch);
                }
                Poll::Complete(response) => {
                    self.complete(at, fetch, response, now_ms);
                    redraw = true;
                }
                Poll::Failed(error) => {
                    self.fail(at, fetch, &error);
                    redraw = true;
                }
            }
        }

        // Stylesheets are polled independently, so one slow sheet does not
        // hold up the others.
        let mut pending = core::mem::take(&mut self.tabs[at].sheet_fetches);
        let mut keep = Vec::with_capacity(pending.len());
        while !pending.is_empty() {
            let mut fetch = pending.remove(0);
            let before = fetch.raw.len();
            match self.poll_fetch(&mut fetch, now_ms, &mut budget) {
                Poll::Pending => {
                    progress |= fetch.raw.len() != before;
                    keep.push(fetch);
                }
                Poll::Complete(response) => {
                    self.complete(at, fetch, response, now_ms);
                    redraw = true;
                }
                Poll::Failed(error) => {
                    self.fail(at, fetch, &error);
                    redraw = true;
                }
            }
        }
        self.tabs[at].sheet_fetches = keep;

        // Images are polled independently too; a slow picture never holds up
        // the page text that has already laid out.
        let mut pending = core::mem::take(&mut self.tabs[at].image_fetches);
        let mut keep = Vec::with_capacity(pending.len());
        while !pending.is_empty() {
            let mut fetch = pending.remove(0);
            let before = fetch.raw.len();
            match self.poll_fetch(&mut fetch, now_ms, &mut budget) {
                Poll::Pending => {
                    progress |= fetch.raw.len() != before;
                    keep.push(fetch);
                }
                Poll::Complete(response) => {
                    self.complete(at, fetch, response, now_ms);
                    redraw = true;
                }
                Poll::Failed(error) => {
                    self.fail(at, fetch, &error);
                    redraw = true;
                }
            }
        }
        self.tabs[at].image_fetches = keep;

        let mut pending = core::mem::take(&mut self.tabs[at].script_fetches);
        let mut keep = Vec::with_capacity(pending.len());
        while !pending.is_empty() {
            let mut fetch = pending.remove(0);
            let before = fetch.raw.len();
            match self.poll_fetch(&mut fetch, now_ms, &mut budget) {
                Poll::Pending => {
                    progress |= fetch.raw.len() != before;
                    keep.push(fetch);
                }
                Poll::Complete(response) => {
                    self.complete(at, fetch, response, now_ms);
                    redraw = true;
                }
                Poll::Failed(error) => {
                    self.fail(at, fetch, &error);
                    redraw = true;
                }
            }
        }
        // Completing one script fetch can start the next queued external
        // script. Those new fetches live in the tab already, so merge them back
        // instead of dropping them with the pending list.
        keep.append(&mut self.tabs[at].script_fetches);
        self.tabs[at].script_fetches = keep;
        self.pump_scripts();
        self.maybe_start_js(at);

        if self.tabs[at].page_fetch.is_none() {
            self.pump_sheets();
            self.pump_images();
            let width = self.page_width();
            let height = self.page_height();
            let tab = &mut self.tabs[at];
            if tab.layout_dirty {
                let all_done = tab.sheet_fetches.is_empty()
                    && tab.queued_sheets.is_empty()
                    && tab.image_fetches.is_empty()
                    && tab.queued_images.is_empty();
                let early =
                    !tab.early_settled && !tab.sheet_fetches.is_empty() && tab.css_deadline_ms != 0 && now_ms >= tab.css_deadline_ms;
                let animating = tab.animation_running && now_ms >= tab.animation_next_ms;
                if all_done || early || animating {
                    let (css_ms, style_ms, layout_ms) = tab.relayout_timed(width, height);
                    tab.early_settled |= early;
                    // One settle line per cascade. Even an infinite animation
                    // relayouts many times per second; writing every frame to
                    // the serial log would slow the page it is measuring.
                    if !(animating && tab.settle_logged) {
                        crate::log::info!(
                            "browser",
                            "settle css_ms={css_ms} style_ms={style_ms} layout_ms={layout_ms} items={} height={} pending={}",
                            tab.layout.painted_items(),
                            tab.layout.height,
                            tab.sheet_fetches.len() + tab.queued_sheets.len() + tab.image_fetches.len() + tab.queued_images.len()
                        );
                        // One settle block per cascade. `all_done` stays false
                        // while an infinite animation runs, so OR-ing it in
                        // would print every animation frame.
                        tab.settle_logged = true;
                        for (index, rect) in tab.layout.headings.iter().take(4).enumerate() {
                            let font = tab.layout.heading_fonts.get(index).copied().unwrap_or(0.0);
                            crate::log::info!(
                                "browser",
                                "probe heading{index} x={} y={} w={} h={} font={font:.2}",
                                rect.x,
                                rect.y,
                                rect.w,
                                rect.h
                            );
                        }
                        for (index, link) in tab.layout.links.iter().take(8).enumerate() {
                            crate::log::info!(
                                "browser",
                                "link {index} {} at {},{} size {}x{}",
                                link.href,
                                link.rect.x + link.rect.w / 2,
                                link.rect.y + link.rect.h / 2 + CHROME,
                                link.rect.w,
                                link.rect.h
                            );
                        }
                        // Script-created nodes and existing probes must be visible
                        // to the guest acceptance harness after every settled
                        // cascade, not only when the shell exits.
                        for (name, rect) in tab.layout.probes.iter().take(32) {
                            crate::log::info!("browser", "probe {name} x={} y={} w={} h={}", rect.x, rect.y, rect.w, rect.h);
                        }
                    }
                    redraw = true;
                }
            }
        }

        // A full-window paint is expensive; while a body streams in, repaint at
        // most ten times a second so the UI thread keeps draining the socket.
        if !redraw && progress && now_ms.saturating_sub(self.last_progress_paint_ms) >= PROGRESS_PAINT_MS {
            redraw = true;
        }
        if redraw {
            self.last_progress_paint_ms = now_ms;
        }
        redraw
    }

    /// Initializes the shared TLS configuration once, logging the roots it
    /// found. Both page loads and script fetch/XHR use this context, so the
    /// ready line appears whichever request reaches HTTPS first.
    fn ensure_tls(&mut self) -> Result<(), String> {
        if self.tls.is_none() {
            let context = TlsContext::load()?;
            crate::log::info!("browser", "tls: ready, {} installed root(s) besides the built-in list", context.roots_installed());
            self.tls = Some(context);
        }
        Ok(())
    }

    /// Advances one non-blocking fetch. All sockets are polled, never waited on.
    fn poll_fetch(&mut self, fetch: &mut Fetch, now_ms: u64, budget: &mut usize) -> Poll {
        let secure = fetch.url.scheme == "https";
        if fetch.conn.is_none() {
            if secure && self.tls.is_none() {
                if let Err(error) = self.ensure_tls() {
                    return Poll::Failed(error);
                }
            }
            if let Some(conn) = self.take_connection(&fetch.key(), now_ms) {
                fetch.conn = Some(conn);
                fetch.reused = true;
            } else {
                let dns_started = clock_ms();
                let address = match self.resolve_host(&fetch.url.host, now_ms) {
                    Ok(address) => address,
                    Err(error) => return Poll::Failed(error),
                };
                fetch.dns_ms = clock_ms().saturating_sub(dns_started);
                fetch.connect_started_ms = now_ms.max(1);
                match Connection::begin_resolved(&fetch.url.host, fetch.url.port, if secure { self.tls.as_ref() } else { None }, address) {
                    Ok(conn) => fetch.conn = Some(conn),
                    Err(error) => return Poll::Failed(error),
                }
            }
        }
        if !fetch.sent {
            let ready = fetch.conn.as_mut().map_or(Ok(false), Connection::connected);
            match ready {
                Ok(true) => {
                    fetch.handshake_ms = if fetch.reused { 0 } else { now_ms.saturating_sub(fetch.connect_started_ms) };
                    let cookies = self.cookies.header_for(&fetch.url.host);
                    fetch.request_had_cookies = !cookies.is_empty();
                    let validators = http::Validators {
                        etag: fetch.cached.as_ref().and_then(|entry| entry.etag.as_deref()),
                        last_modified: fetch.cached.as_ref().and_then(|entry| entry.last_modified.as_deref()),
                    };
                    let origin_header = fetch.cors.as_ref().map(origin::Origin::serialize);
                    let request = http::build_request(
                        &fetch.url,
                        &cookies,
                        fetch.body.as_ref().map(|(kind, body)| (kind.as_str(), body.as_slice())),
                        validators,
                        origin_header.as_deref(),
                    );
                    let sent = fetch.conn.as_mut().map_or(Err(String::from("not connected")), |conn| conn.send_all(&request));
                    if let Err(error) = sent {
                        // A pooled connection may have been closed by the
                        // server while idle: retry once on a fresh socket.
                        if fetch.reused && !fetch.retried {
                            fetch.conn = None;
                            fetch.reused = false;
                            fetch.retried = true;
                            fetch.sent = false;
                            return Poll::Pending;
                        }
                        return Poll::Failed(error);
                    }
                    fetch.sent = true;
                    fetch.sent_ms = now_ms.max(1);
                }
                Ok(false) => {
                    if now_ms.saturating_sub(fetch.started_ms) > CONNECT_TIMEOUT_MS {
                        return Poll::Failed(String::from("The server did not accept the connection in time"));
                    }
                    return Poll::Pending;
                }
                Err(error) => {
                    if fetch.reused && !fetch.retried {
                        fetch.conn = None;
                        fetch.reused = false;
                        fetch.retried = true;
                        return Poll::Pending;
                    }
                    return Poll::Failed(error);
                }
            }
        }
        let mut closed = false;
        if let Some(conn) = fetch.conn.as_mut() {
            let mut buffer = [0u8; 16 * 1024];
            let mut reads = 0;
            while reads < 16 && *budget > 0 {
                reads += 1;
                match conn.recv(&mut buffer) {
                    Ok(Recv::Data(n)) => {
                        *budget = budget.saturating_sub(n);
                        if fetch.first_byte_ms == 0 {
                            fetch.first_byte_ms = now_ms.max(1);
                        }
                        fetch.raw.extend_from_slice(&buffer[..n]);
                        if fetch.raw.len() > http::MAX_RESPONSE + 64 * 1024 {
                            return Poll::Failed(String::from("The response is larger than the browser accepts"));
                        }
                    }
                    Ok(Recv::Pending) => break,
                    Ok(Recv::Closed) => {
                        closed = true;
                        break;
                    }
                    Err(error) => return Poll::Failed(error),
                }
            }
        }
        match http::parse_response(&fetch.raw, closed) {
            Ok(Some(mut response)) => {
                if response.status == 304 {
                    let Some(mut cached) = fetch.cached.take() else {
                        return Poll::Failed(String::from("the server answered 304 without a cached response"));
                    };
                    cached.stored_ms = now_ms.max(1);
                    cached.used_ms = now_ms.max(1);
                    let body = cached.body.clone();
                    let content_type = cached.content_type.clone();
                    self.cache.put(cached, now_ms);
                    response.status = 200;
                    response.headers = alloc::vec![
                        (String::from("content-type"), content_type),
                        (String::from("content-length"), body.len().to_string()),
                    ];
                    response.body = body;
                }
                if response.status == 304 || response.status / 100 == 1 || response.status == 204 {
                    return Poll::Complete(response);
                }
                let encoded = core::mem::replace(&mut response.body, Vec::new());
                match http::decode_body(&response.headers, encoded) {
                    Ok(body) => {
                        response.body = body;
                        response.headers.retain(|(key, _)| !key.eq_ignore_ascii_case("content-encoding"));
                        Poll::Complete(response)
                    }
                    Err(error) => Poll::Failed(String::from(error)),
                }
            }
            Ok(None) => {
                if now_ms.saturating_sub(fetch.started_ms) > LOAD_TIMEOUT_MS {
                    return Poll::Failed(String::from("The server took too long to answer"));
                }
                Poll::Pending
            }
            Err(error) => Poll::Failed(String::from(error)),
        }
    }

    /// Polls every script fetch/XHR. Each request owns its connection, so a
    /// slow streaming response never blocks a second fetch or the page itself.
    fn poll_js_fetches(&mut self, at: usize, now_ms: u64) -> bool {
        let mut pending = core::mem::take(&mut self.tabs[at].js_fetches);
        let mut keep = Vec::new();
        let mut budget = READ_BUDGET_PER_TICK;
        let mut redraw = false;
        for mut fetch in pending.drain(..) {
            let outcome = self.poll_js_fetch(&mut fetch, now_ms, &mut budget);
            if !fetch.out.is_empty() {
                redraw = true;
                if let Some(session) = self.tabs[at].js.as_mut() {
                    for line in fetch.out.drain(..) {
                        session.send_raw(&line);
                    }
                }
            }
            if matches!(outcome, JsPoll::Pending) {
                keep.push(fetch);
            }
        }
        self.tabs[at].js_fetches = keep;
        redraw
    }

    fn poll_js_fetch(&mut self, fetch: &mut JsFetch, now_ms: u64, budget: &mut usize) -> JsPoll {
        let secure = fetch.url.scheme == "https";
        if fetch.conn.is_none() {
            if secure && self.tls.is_none() {
                if let Err(error) = self.ensure_tls() {
                    fetch.error(&error);
                    return JsPoll::Done;
                }
            }
            if let Some(conn) = self.take_connection(&fetch.key(), now_ms) {
                fetch.conn = Some(conn);
                fetch.reused = true;
            } else {
                let address = match self.resolve_host(&fetch.url.host, now_ms) {
                    Ok(address) => address,
                    Err(error) => {
                        fetch.error(&error);
                        return JsPoll::Done;
                    }
                };
                match Connection::begin_resolved(&fetch.url.host, fetch.url.port, if secure { self.tls.as_ref() } else { None }, address) {
                    Ok(conn) => fetch.conn = Some(conn),
                    Err(error) => {
                        fetch.error(&error);
                        return JsPoll::Done;
                    }
                }
            }
        }
        if !fetch.sent && !fetch.preflight_sent {
            let ready = fetch.conn.as_mut().map_or(Ok(false), Connection::connected);
            match ready {
                Ok(true) => {
                    // A non-simple cross-origin request asks permission first.
                    // Until the preflight answers yes, not one byte of the real
                    // request reaches the server.
                    if let Preflight::Needed(names) = fetch.preflight.clone() {
                        let request = http::build_preflight_request(&fetch.url, &fetch.document_origin_text, &fetch.method, &names);
                        let sent = fetch.conn.as_mut().map_or(Err(String::from("not connected")), |conn| conn.send_all(&request));
                        if let Err(error) = sent {
                            fetch.error(&error);
                            return JsPoll::Done;
                        }
                        fetch.preflight_sent = true;
                        fetch.sent_ms = now_ms.max(1);
                        return JsPoll::Pending;
                    }
                    // Cookies follow the credentials mode: same-origin by
                    // default, cross-origin only for an explicit `include`
                    // grant that the response must later prove.
                    let cookies = if fetch.credentials.sends_cookies(!fetch.cross_origin) {
                        self.cookies.header_for(&fetch.url.host)
                    } else {
                        String::new()
                    };
                    let origin = fetch.origin_header.then_some(fetch.document_origin_text.as_str());
                    let request =
                        http::build_fetch_request(&fetch.url, &cookies, &fetch.method, &fetch.headers, fetch.body.as_deref(), origin);
                    let sent = fetch.conn.as_mut().map_or(Err(String::from("not connected")), |conn| conn.send_all(&request));
                    if let Err(error) = sent {
                        if fetch.reused && !fetch.retried {
                            fetch.conn = None;
                            fetch.reused = false;
                            fetch.retried = true;
                            fetch.sent = false;
                            return JsPoll::Pending;
                        }
                        fetch.error(&error);
                        return JsPoll::Done;
                    }
                    fetch.sent = true;
                    fetch.sent_ms = now_ms.max(1);
                }
                Ok(false) => {
                    if now_ms.saturating_sub(fetch.started_ms) > CONNECT_TIMEOUT_MS {
                        fetch.error("The server did not accept the connection in time");
                        return JsPoll::Done;
                    }
                    return JsPoll::Pending;
                }
                Err(error) => {
                    if fetch.reused && !fetch.retried {
                        fetch.conn = None;
                        fetch.reused = false;
                        fetch.retried = true;
                        return JsPoll::Pending;
                    }
                    fetch.error(&error);
                    return JsPoll::Done;
                }
            }
        }
        let mut closed = false;
        if let Some(conn) = fetch.conn.as_mut() {
            let mut buffer = [0u8; 16 * 1024];
            let mut reads = 0;
            while reads < 16 && *budget > 0 {
                reads += 1;
                match conn.recv(&mut buffer) {
                    Ok(Recv::Data(n)) => {
                        *budget = budget.saturating_sub(n);
                        if fetch.first_byte_ms == 0 {
                            fetch.first_byte_ms = now_ms.max(1);
                        }
                        fetch.raw.extend_from_slice(&buffer[..n]);
                        if fetch.raw.len() > http::MAX_RESPONSE + 64 * 1024 {
                            fetch.error("The response is larger than the browser accepts");
                            return JsPoll::Done;
                        }
                    }
                    Ok(Recv::Pending) => break,
                    Ok(Recv::Closed) => {
                        closed = true;
                        break;
                    }
                    Err(error) => {
                        fetch.error(&error);
                        return JsPoll::Done;
                    }
                }
            }
        }
        if fetch.head.is_none() {
            match http::parse_response_head(&fetch.raw) {
                Ok(Some(head)) => {
                    if fetch.preflight_sent {
                        let names = match &fetch.preflight {
                            Preflight::Needed(names) => names.clone(),
                            _ => Vec::new(),
                        };
                        let credentials_required = fetch.credentials.needs_allow_credentials(fetch.cross_origin);
                        if let Err(error) =
                            cors::preflight_allows(&head, &fetch.document_origin, credentials_required, &fetch.method, &names)
                        {
                            fetch.error(&format!("CORS: {error}"));
                            return JsPoll::Done;
                        }
                        // The real request gets a fresh connection: the
                        // preflight response may carry a body this request
                        // never reads, and reusing the socket would treat those
                        // bytes as the start of the real response.
                        fetch.preflight = Preflight::Passed;
                        fetch.preflight_sent = false;
                        fetch.conn = None;
                        fetch.raw.clear();
                        fetch.sent = false;
                        fetch.reused = false;
                        fetch.retried = false;
                        return JsPoll::Pending;
                    }
                    let credentials_required = fetch.credentials.needs_allow_credentials(fetch.cross_origin);
                    // The response policy is applied to the parsed head, before
                    // the status, any header or any body byte is written to the
                    // content process. A refusal therefore cannot leak data.
                    if fetch.cross_origin {
                        if let Err(error) = cors::allow_response(&head, &fetch.document_origin, credentials_required) {
                            fetch.error(&format!("CORS: {error}"));
                            return JsPoll::Done;
                        }
                    }
                    // A cross-origin `Set-Cookie` is honoured only for a
                    // credentialed request whose response passed the checks
                    // above; the default mode discards it.
                    if !fetch.cross_origin || credentials_required {
                        for cookie in head.set_cookies() {
                            self.cookies.store(&fetch.url.host, cookie);
                            self.profile_dirty = true;
                        }
                    }
                    if matches!(head.status, 301 | 302 | 303 | 307 | 308) && head.header("location").is_some() {
                        if fetch.redirects >= MAX_REDIRECTS {
                            fetch.error("Too many redirects");
                            return JsPoll::Done;
                        }
                        let Some(next) = head.header("location").and_then(|location| fetch.url.join(location)) else {
                            fetch.error("The redirect address is invalid");
                            return JsPoll::Done;
                        };
                        if !matches!(next.scheme.as_str(), "http" | "https") || !Self::may_open(&fetch.url, &next) {
                            fetch.error("Blocked a redirect to a local file");
                            return JsPoll::Done;
                        }
                        fetch.url = next;
                        fetch.retarget();
                        fetch.redirects += 1;
                        fetch.conn = None;
                        fetch.sent = false;
                        fetch.reused = false;
                        fetch.retried = false;
                        fetch.raw.clear();
                        fetch.body_start = 0;
                        fetch.emitted = 0;
                        fetch.chunk_pos = 0;
                        fetch.gzip_body.clear();
                        return JsPoll::Pending;
                    }
                    // Only headers the policy exposes reach the page. A
                    // cross-origin response shows the safelisted set plus what
                    // `Access-Control-Expose-Headers` names; `Set-Cookie` is
                    // never exposed in either case.
                    let exposed = cors::exposed_names(&head);
                    let header_text = head
                        .headers
                        .iter()
                        .filter(|(name, _)| cors::header_visible(name, fetch.cross_origin, &exposed))
                        .map(|(name, value)| format!("{name}: {value}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    fetch.out.push(format!(
                        "H|{}|{}|{}|{}|{}\n",
                        fetch.id,
                        head.status,
                        hex_text(&header_text),
                        hex_text(&fetch.url.to_text()),
                        u8::from(fetch.redirects > 0)
                    ));
                    fetch.body_start = head.body_start;
                    fetch.chunk_pos = head.body_start;
                    fetch.head = Some(head);
                }
                Ok(None) => {
                    if closed {
                        fetch.error("The server closed the connection before sending a response");
                        return JsPoll::Done;
                    }
                    if now_ms.saturating_sub(fetch.started_ms) > LOAD_TIMEOUT_MS {
                        fetch.error("The server took too long to answer");
                        return JsPoll::Done;
                    }
                    return JsPoll::Pending;
                }
                Err(error) => {
                    fetch.error(error);
                    return JsPoll::Done;
                }
            }
        }
        let (framing, gzip, head_headers, keep_alive) = {
            let head = fetch.head.as_ref().expect("head parsed above");
            let gzip = head.header("content-encoding").is_some_and(|value| {
                let value = value.to_ascii_lowercase();
                value.contains("gzip") || value.contains("deflate")
            });
            (head.framing(), gzip, head.headers.clone(), head.keep_alive())
        };
        match framing {
            Framing::None => fetch.end(),
            Framing::ContentLength(length) => {
                if length > http::MAX_RESPONSE {
                    fetch.error("The response is too large");
                    return JsPoll::Done;
                }
                let available = fetch.raw.len().saturating_sub(fetch.body_start).min(length);
                if gzip {
                    if available >= length {
                        let body = fetch.raw[fetch.body_start..fetch.body_start + length].to_vec();
                        match http::decode_body(&head_headers, body) {
                            Ok(decoded) => {
                                fetch.chunk(&decoded);
                                fetch.end();
                            }
                            Err(error) => fetch.error(error),
                        }
                    }
                } else {
                    if available > fetch.emitted {
                        let bytes = fetch.raw[fetch.body_start + fetch.emitted..fetch.body_start + available].to_vec();
                        fetch.chunk(&bytes);
                        fetch.emitted = available;
                    }
                    if available >= length {
                        fetch.end();
                    }
                }
            }
            Framing::Close => {
                let available = fetch.raw.len().saturating_sub(fetch.body_start);
                if available > fetch.emitted {
                    let bytes = fetch.raw[fetch.body_start + fetch.emitted..fetch.body_start + available].to_vec();
                    if gzip {
                        fetch.gzip_body.extend_from_slice(&bytes);
                    } else {
                        fetch.chunk(&bytes);
                    }
                    fetch.emitted = available;
                }
                if closed {
                    if gzip {
                        let body = core::mem::take(&mut fetch.gzip_body);
                        match http::decode_body(&head_headers, body) {
                            Ok(decoded) => {
                                fetch.chunk(&decoded);
                                fetch.end();
                            }
                            Err(error) => fetch.error(error),
                        }
                    } else {
                        fetch.end();
                    }
                }
            }
            Framing::Chunked => {
                let mut at = fetch.chunk_pos;
                loop {
                    let Some(rel_end) = find_bytes(&fetch.raw[at..], b"\r\n") else { break };
                    let line_end = at + rel_end;
                    let Ok(size_text) = core::str::from_utf8(&fetch.raw[at..line_end]) else {
                        fetch.error("The response chunking is malformed");
                        return JsPoll::Done;
                    };
                    let Ok(size) = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16) else {
                        fetch.error("The response chunking is malformed");
                        return JsPoll::Done;
                    };
                    if size == 0 {
                        let after = line_end + 2;
                        if fetch.raw.len() >= after + 2 && &fetch.raw[after..after + 2] == b"\r\n" {
                            fetch.chunk_pos = after + 2;
                            if gzip {
                                let body = core::mem::take(&mut fetch.gzip_body);
                                match http::decode_body(&head_headers, body) {
                                    Ok(decoded) => {
                                        fetch.chunk(&decoded);
                                        fetch.end();
                                    }
                                    Err(error) => fetch.error(error),
                                }
                            } else {
                                fetch.end();
                            }
                            return JsPoll::Done;
                        }
                        if let Some(end) = find_bytes(&fetch.raw[after..], b"\r\n\r\n") {
                            fetch.chunk_pos = after + end + 4;
                            if gzip {
                                let body = core::mem::take(&mut fetch.gzip_body);
                                match http::decode_body(&head_headers, body) {
                                    Ok(decoded) => {
                                        fetch.chunk(&decoded);
                                        fetch.end();
                                    }
                                    Err(error) => fetch.error(error),
                                }
                            } else {
                                fetch.end();
                            }
                            return JsPoll::Done;
                        }
                        break;
                    }
                    let data_start = line_end + 2;
                    let Some(end) = data_start.checked_add(size).and_then(|end| end.checked_add(2)) else {
                        fetch.error("The response chunking is malformed");
                        return JsPoll::Done;
                    };
                    if fetch.raw.len() < end {
                        break;
                    }
                    if &fetch.raw[end - 2..end] != b"\r\n" {
                        fetch.error("The response chunking is malformed");
                        return JsPoll::Done;
                    }
                    if gzip {
                        fetch.gzip_body.extend_from_slice(&fetch.raw[data_start..data_start + size]);
                    } else {
                        let bytes = fetch.raw[data_start..data_start + size].to_vec();
                        fetch.chunk(&bytes);
                    }
                    at = end;
                    fetch.chunk_pos = at;
                }
            }
        }
        if fetch.done {
            if keep_alive {
                if let Some(conn) = fetch.conn.take() {
                    self.pool.push(PooledConnection { key: fetch.key(), conn, idle_since_ms: now_ms });
                    while self.pool.len() > MAX_IDLE_CONNECTIONS {
                        self.pool.remove(0);
                    }
                }
            }
            return JsPoll::Done;
        }
        if now_ms.saturating_sub(fetch.started_ms) > LOAD_TIMEOUT_MS {
            fetch.error("The server took too long to answer");
            return JsPoll::Done;
        }
        JsPoll::Pending
    }

    fn resolve_host(&mut self, host: &str, now_ms: u64) -> Result<[u8; 4], String> {
        if let Some(entry) = self.dns.iter().find(|entry| entry.host == host && entry.expires_ms > now_ms) {
            return Ok(entry.address);
        }
        let address = crate::browser_net::resolve(host)?;
        self.dns.retain(|entry| entry.host != host && entry.expires_ms > now_ms);
        if self.dns.len() >= 32 {
            self.dns.remove(0);
        }
        self.dns.push(DnsEntry { host: String::from(host), address, expires_ms: now_ms.saturating_add(DNS_TTL_MS) });
        Ok(address)
    }

    fn take_connection(&mut self, key: &str, now_ms: u64) -> Option<Connection> {
        self.pool.retain(|entry| now_ms.saturating_sub(entry.idle_since_ms) <= POOL_IDLE_MS);
        let at = self.pool.iter().position(|entry| entry.key == key)?;
        Some(self.pool.remove(at).conn)
    }

    fn store_response(&mut self, fetch: &Fetch, response: &Response, now_ms: u64) {
        let policy = http::cache_policy(response, fetch.request_had_cookies);
        if !policy.store
            || response.status != 200
            || response.body.is_empty()
            || response.body.len() > MAX_CACHE_ENTRY
            || matches!(fetch.purpose, Purpose::Page { .. }) && fetch.body.is_some()
        {
            return;
        }
        let entry = CacheEntry {
            url: fetch.url.without_fragment(),
            content_type: String::from(response.header("content-type").unwrap_or("text/html")),
            body: response.body.clone(),
            stored_ms: now_ms.max(1),
            max_age_ms: policy.max_age_s.saturating_mul(1000),
            etag: response.header("etag").map(String::from),
            last_modified: response.header("last-modified").map(String::from),
            used_ms: now_ms.max(1),
        };
        self.cache.put(entry, now_ms);
    }

    fn flush_profile(&mut self, now_ms: u64, force: bool) {
        if !self.profile_dirty {
            return;
        }
        if !force && now_ms.saturating_sub(self.last_profile_save_ms) < 1_000 {
            return;
        }
        self.last_profile_save_ms = now_ms;
        self.profile_dirty = false;
        self.save_profile();
    }

    fn fail(&mut self, at: usize, fetch: Fetch, error: &str) {
        match fetch.purpose {
            Purpose::Page { push_history } => {
                crate::log::info!("browser", "failed {}: {error}", fetch.url.to_text());
                // A certificate or TLS failure is not a network failure: say so, and
                // never offer a way to continue anyway.
                let secure_failure = fetch.url.scheme == "https"
                    && ["certificate", "secure connection", "trustworthy clock", "no certificate"].iter().any(|word| error.contains(word));
                let html = if secure_failure {
                    message_page(
                        "Secure connection failed",
                        &format!("{}: {error}.", fetch.url.to_text()),
                        "StoatBrowser will not load a page whose identity it cannot verify, and there is no way to bypass this check.",
                    )
                } else {
                    message_page(
                        "This page could not be loaded",
                        &format!("{}: {error}", fetch.url.to_text()),
                        "Check the address, the network connection and that the server is running.",
                    )
                };
                let saved = self.active;
                self.active = at;
                self.show_html(fetch.url, &html, push_history);
                self.tabs[at].failed = true;
                self.tabs[at].secure = false;
                self.active = saved;
            }
            Purpose::Sheet => {
                crate::log::info!("browser", "stylesheet failed {}: {error}", fetch.url.to_text());
                self.tabs[at].status = format!("A stylesheet could not be loaded: {error}");
            }
            Purpose::Image => {
                crate::log::info!("browser", "image failed {}: {error}", fetch.url.to_text());
            }
            Purpose::Script => {
                let key = fetch.url.without_fragment();
                crate::log::error!("browser", "js external script failed {key}: {error}");
                for script in self.tabs[at].scripts.iter_mut().filter(|s| s.key == key) {
                    script.failed = true;
                }
                self.pump_scripts();
                self.maybe_start_js(at);
            }
        }
    }

    fn complete(&mut self, at: usize, mut fetch: Fetch, response: Response, now_ms: u64) {
        let saved = self.active;
        self.active = at;
        // Return the socket to the pool before any navigation/redirect starts,
        // so the next request to the same origin can reuse it.
        if response.keep_alive() {
            if let Some(conn) = fetch.conn.take() {
                self.pool.push(PooledConnection { key: fetch.key(), conn, idle_since_ms: now_ms });
                while self.pool.len() > MAX_IDLE_CONNECTIONS {
                    self.pool.remove(0);
                }
            }
        }
        for cookie in response.set_cookies() {
            self.cookies.store(&fetch.url.host, cookie);
            self.profile_dirty = true;
        }
        self.store_response(&fetch, &response, now_ms);
        if response.is_redirect() && fetch.redirects < MAX_REDIRECTS {
            if let Some(next) = response.header("location").and_then(|l| fetch.url.join(l)) {
                if !Self::may_open(&fetch.url, &next) {
                    self.fail(at, fetch, "Blocked a redirect to a local file");
                    self.active = saved;
                    return;
                }
                match fetch.purpose {
                    Purpose::Page { push_history } => {
                        // 301/302/303 turn a POST into a GET.
                        let body = if matches!(response.status, 307 | 308) { fetch.body } else { None };
                        self.start_page(next, body, push_history, fetch.redirects + 1);
                    }
                    Purpose::Sheet => {
                        self.tabs[at].queued_sheets.insert(0, next);
                    }
                    Purpose::Image => {
                        self.tabs[at].queued_images.insert(0, QueuedImage { url: next, cors: fetch.cors.is_some() });
                    }
                    Purpose::Script => {
                        self.tabs[at].queued_scripts.insert(0, next);
                    }
                }
                self.active = saved;
                return;
            }
        }
        // A CORS-requested image only produces a bitmap when the response
        // explicitly grants the loading document's origin; otherwise it fails
        // like any CORS failure and nothing is installed. A plain cross-origin
        // image still loads, but its provenance is recorded as unreadable, so
        // drawing it taints the canvas.
        let source = origin::Origin::of(&fetch.url, 0);
        let mut image_granted = false;
        let mut image_allowed = true;
        if let Some(document) = fetch.cors.as_ref().filter(|document| !document.same_origin(&source)) {
            match cors::allow_response_headers(&response.headers, document, false) {
                Ok(()) => image_granted = true,
                Err(error) => {
                    crate::log::info!("browser", "image CORS denied {}: {error}", fetch.url.to_text());
                    image_allowed = false;
                }
            }
        }
        let image_origin = image::ImageOrigin::from_response(source, image_granted);
        match fetch.purpose {
            Purpose::Sheet => {
                if response.status == 200 {
                    let width = self.page_width();
                    let text = String::from_utf8_lossy(&response.body).into_owned();
                    self.tabs[at].add_sheet(text, width);
                } else {
                    self.tabs[at].status = format!("A stylesheet answered with status {}", response.status);
                }
            }
            Purpose::Image => {
                if response.status == 200 && image_allowed {
                    self.install_image(at, &fetch.url, &response.body, image_origin);
                } else if response.status == 200 {
                    crate::log::info!("browser", "image {} not installed: CORS denied", fetch.url.to_text());
                } else {
                    crate::log::info!("browser", "image {} answered with status {}", fetch.url.to_text(), response.status);
                }
            }
            Purpose::Script => {
                let key = fetch.url.without_fragment();
                if response.status == 200 {
                    let text = String::from_utf8_lossy(&response.body).into_owned();
                    for script in self.tabs[at].scripts.iter_mut().filter(|s| s.key == key) {
                        script.text = Some(text.clone());
                    }
                    crate::log::info!("browser", "js external script {key} {} bytes", response.body.len());
                } else {
                    crate::log::error!("browser", "js external script {key} answered with status {}", response.status);
                    for script in self.tabs[at].scripts.iter_mut().filter(|s| s.key == key) {
                        script.failed = true;
                    }
                }
            }
            Purpose::Page { push_history } => {
                let total_ms = now_ms.saturating_sub(fetch.started_ms);
                let ttfb_ms = fetch.first_byte_ms.saturating_sub(fetch.sent_ms);
                crate::log::info!(
                    "browser",
                    "timing {} dns_ms={} handshake_ms={} ttfb_ms={} total_ms={} wire_bytes={} bytes={} reused={}",
                    fetch.url.to_text(),
                    fetch.dns_ms,
                    fetch.handshake_ms,
                    ttfb_ms,
                    total_ms,
                    fetch.raw.len(),
                    response.body.len(),
                    u8::from(fetch.reused)
                );
                if response.status >= 400 && response.body.is_empty() {
                    let html = message_page(
                        &format!("Error {}", response.status),
                        &format!("{} answered with status {}.", fetch.url.to_text(), response.status),
                        "The page may have moved or may not exist.",
                    );
                    self.show_html(fetch.url, &html, push_history);
                } else {
                    let kind = String::from(response.header("content-type").unwrap_or("text/html")).to_ascii_lowercase();
                    let url = fetch.url.clone();
                    self.display_body(url, &kind, &response.body, push_history);
                }
            }
        }
        self.pump_scripts();
        self.maybe_start_js(at);
        self.active = saved;
        self.flush_profile(now_ms, matches!(fetch.purpose, Purpose::Page { .. }));
    }

    // ------------------------------------------------------------------ input

    fn page_rect(&self) -> Rect {
        Rect::new(0, CHROME, self.size.w, self.page_height())
    }

    fn doc_point(&self, p: Point) -> Point {
        let scroll = self.tabs[self.active.min(self.tabs.len() - 1)].scroll;
        Point::new(p.x, p.y - CHROME + scroll)
    }

    fn link_at(&self, p: Point) -> Option<String> {
        if !self.page_rect().contains(p) {
            return None;
        }
        let d = self.doc_point(p);
        let tab = &self.tabs[self.active.min(self.tabs.len() - 1)];
        tab.layout.links.iter().rev().find(|l| l.rect.contains(d)).map(|l| l.href.clone())
    }

    /// Deepest rendered element under a page point, used for `:hover` and for
    /// focusing elements with `tabindex`.
    fn page_node_at(&self, p: Point) -> Option<usize> {
        if !self.page_rect().contains(p) {
            return None;
        }
        let d = self.doc_point(p);
        let tab = &self.tabs[self.active.min(self.tabs.len() - 1)];
        let doc = tab.doc.as_ref()?;
        tab.layout
            .hits
            .iter()
            .filter(|(rect, _)| rect.contains(d))
            .max_by_key(|(_, node)| {
                let mut depth = 0;
                let mut at = *node;
                while let Some(parent) = doc.nodes[at].parent {
                    depth += 1;
                    at = parent;
                }
                depth
            })
            .map(|(_, node)| *node)
    }

    /// The protocol id for a live document node. Initial nodes use their arena
    /// index; script-created nodes use the id assigned by the driver.
    fn js_node_id(&self, node: usize) -> Option<String> {
        let tab = &self.tabs[self.active.min(self.tabs.len() - 1)];
        tab.js_nodes.iter().find_map(|(id, mapped)| (*mapped == node).then(|| id.clone()))
    }

    /// Delivers a browser-originated event to the document's shell. The target
    /// was already chosen by the layout hit test, never by script or test code.
    fn js_input(&mut self, kind: &str, node: usize, key: &str) {
        let at = self.active.min(self.tabs.len() - 1);
        let Some(id) = self.js_node_id(node) else { return };
        if let Some(session) = self.tabs[at].js.as_mut() {
            session.send_event(kind, &id, key);
        }
    }

    /// Sends a clock tick only when the shell's reported timer deadline is due.
    fn js_tick(&mut self) {
        let at = self.active.min(self.tabs.len() - 1);
        let Some(deadline) = self.tabs[at].js_wake_ms else { return };
        let now = clock_ms();
        if now < deadline || self.tabs[at].js.is_none() {
            return;
        }
        self.tabs[at].js_wake_ms = None;
        if let Some(session) = self.tabs[at].js.as_mut() {
            session.send_tick(session.elapsed_ms());
        }
    }

    fn refresh_page_state(&mut self) {
        let width = self.page_width();
        let height = self.page_height();
        self.tab().refresh_state_styles(width, height);
    }

    fn field_at(&self, p: Point) -> Option<(usize, Rect)> {
        if !self.page_rect().contains(p) {
            return None;
        }
        let d = self.doc_point(p);
        let tab = &self.tabs[self.active.min(self.tabs.len() - 1)];
        tab.layout.items.iter().find_map(|item| match item {
            Item::Field { rect, node } if rect.contains(d) => Some((*node, *rect)),
            _ => None,
        })
    }

    fn tab_rect(&self, index: usize) -> Rect {
        let count = self.tabs.len() as i32;
        let each = ((self.size.w - 44) / count.max(1)).clamp(80, 190);
        Rect::new(4 + index as i32 * each, 4, each - 4, TAB_BAR - 4)
    }

    fn plus_rect(&self) -> Rect {
        let last = self.tab_rect(self.tabs.len() - 1);
        Rect::new(last.right() + 6, 6, 24, 24)
    }

    fn nav_rects(&self) -> [Rect; 3] {
        let y = TAB_BAR + 5;
        [Rect::new(8, y, 28, 28), Rect::new(40, y, 28, 28), Rect::new(72, y, 28, 28)]
    }

    fn address_rect(&self) -> Rect {
        Rect::new(108, TAB_BAR + 5, (self.size.w - 108 - 44).max(60), 28)
    }

    fn star_rect(&self) -> Rect {
        Rect::new(self.size.w - 36, TAB_BAR + 5, 28, 28)
    }

    fn pointer_event(&mut self, event: &PointerEvent, ctx: &mut AppCtx) {
        let p = Point::new(event.x, event.y);
        self.pointer = p;
        match event.kind {
            PointerKind::Move => {
                let hover = self.link_at(p);
                if hover != self.hover {
                    self.hover = hover;
                    ctx.invalidate();
                }
                let chrome = self.chrome_target(p);
                if chrome != self.chrome_hover {
                    self.chrome_hover = chrome;
                    ctx.invalidate();
                }
                let node = self.page_node_at(p);
                let hover_changed = node != self.tab().hover_node;
                let pressed = self.tab().active_node;
                let leaves_active = pressed.is_some_and(|pressed| node.is_none_or(|hit| !self.tab().within(pressed, hit)));
                if hover_changed {
                    self.tab().hover_node = node;
                }
                if leaves_active {
                    self.tab().active_node = None;
                }
                if hover_changed || leaves_active {
                    self.refresh_page_state();
                    ctx.invalidate();
                }
            }
            PointerKind::Scroll(notches) => {
                let page_h = self.page_height();
                let tab = self.tab();
                tab.scroll = (tab.scroll - notches * 56).clamp(0, tab.max_scroll(page_h));
                ctx.invalidate();
            }
            PointerKind::ButtonDown(Button::Left) => {
                let active = self.page_node_at(p);
                let active_changed = active != self.tab().active_node;
                if active_changed {
                    self.tab().active_node = active;
                }
                let before_focus = self.tab().focus;
                self.click(p, ctx);
                if active_changed || self.tab().focus != before_focus {
                    self.refresh_page_state();
                }
                ctx.invalidate();
            }
            PointerKind::ButtonUp(Button::Left) => {
                // A click is dispatched on release only when the real layout hit
                // test still finds the element the press started on. The shell
                // then performs capture/target/bubble dispatch on the DOM tree.
                let click_target = self.tab().active_node.filter(|&node| self.page_node_at(p) == Some(node));
                if let Some(node) = click_target {
                    self.js_input("click", node, "");
                }
                if self.tab().active_node.take().is_some() {
                    self.refresh_page_state();
                    ctx.invalidate();
                }
            }
            PointerKind::ButtonDown(Button::Middle) => {
                if let Some(href) = self.link_at(p) {
                    if let Some(target) = self.tab().url.clone().and_then(|u| u.join(&href)) {
                        if self.tab().url.as_ref().is_none_or(|from| Self::may_open(from, &target)) {
                            self.new_tab(&target.to_text());
                            ctx.invalidate();
                        } else {
                            self.tab().status = String::from("A web page cannot open local files");
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// 0..=2 navigation buttons, 3 address bar, 4 star, 100+ tabs, 200 plus.
    fn chrome_target(&self, p: Point) -> Option<usize> {
        if p.y >= CHROME {
            return None;
        }
        for (i, r) in self.nav_rects().iter().enumerate() {
            if r.contains(p) {
                return Some(i);
            }
        }
        if self.address_rect().contains(p) {
            return Some(3);
        }
        if self.star_rect().contains(p) {
            return Some(4);
        }
        if self.plus_rect().contains(p) {
            return Some(200);
        }
        (0..self.tabs.len()).find(|&i| self.tab_rect(i).contains(p)).map(|i| 100 + i)
    }

    fn click(&mut self, p: Point, ctx: &mut AppCtx) {
        if p.y < CHROME {
            self.address_focus = false;
            match self.chrome_target(p) {
                Some(0) => self.go_back(),
                Some(1) => self.go_forward(),
                Some(2) => self.reload(),
                Some(3) => {
                    self.address_focus = true;
                    self.address_selected = true;
                    self.caret = self.address.len();
                }
                Some(4) => self.toggle_bookmark(),
                Some(200) => self.new_tab("about:home"),
                Some(t) if t >= 100 => {
                    let index = t - 100;
                    let close = Rect::new(self.tab_rect(index).right() - 20, self.tab_rect(index).y + 6, 14, 14);
                    if close.contains(p) {
                        if self.close_tab(index) {
                            ctx.request(super::Request::CloseWindow);
                        }
                    } else {
                        self.tabs[self.active].active_node = None;
                        self.active = index;
                        self.sync_address();
                    }
                }
                _ => {}
            }
            return;
        }
        self.address_focus = false;
        if let Some((node, rect)) = self.field_at(p) {
            self.click_field(node, rect, p);
            return;
        }
        let focus_node =
            self.page_node_at(p).filter(|&node| self.tab().doc.as_ref().is_some_and(|doc| doc.attr(node, "tabindex").is_some()));
        self.tab().focus = focus_node;
        if let Some(href) = self.link_at(p) {
            crate::log::info!("browser", "click link {href}");
            let target = self.tab().url.clone().and_then(|u| u.join(&href));
            match target {
                Some(url) if self.tab().url.as_ref().is_none_or(|from| Self::may_open(from, &url)) => {
                    self.start_page(url, None, true, 0);
                }
                Some(_) => self.tab().status = String::from("A web page cannot open local files"),
                None => self.tab().status = format!("Cannot open {href}"),
            }
        }
    }

    fn click_field(&mut self, node: usize, _rect: Rect, _p: Point) {
        let tab = self.tab();
        let Some(doc) = &tab.doc else { return };
        let tag = doc.tag(node).unwrap_or("");
        let kind = doc.attr(node, "type").unwrap_or("text").to_ascii_lowercase();
        match (tag, kind.as_str()) {
            ("input", "checkbox") => {
                if let Some(state) = tab.fields.get_mut(&node) {
                    state.checked = !state.checked;
                }
            }
            ("input", "radio") => {
                let name = doc.attr(node, "name").map(String::from);
                let form = doc.ancestor_with_tag(node, "form");
                let group: Vec<usize> = (0..doc.nodes.len())
                    .filter(|&i| {
                        doc.tag(i) == Some("input")
                            && doc.attr(i, "type") == Some("radio")
                            && doc.attr(i, "name").map(String::from) == name
                            && doc.ancestor_with_tag(i, "form") == form
                    })
                    .collect();
                for i in group {
                    if let Some(state) = tab.fields.get_mut(&i) {
                        state.checked = i == node;
                    }
                }
            }
            ("input", "submit") | ("button", _) | ("input", "image") => {
                if kind == "reset" {
                    return;
                }
                let name = doc.attr(node, "name").map(|n| (String::from(n), String::from(doc.attr(node, "value").unwrap_or(""))));
                self.submit_form(node, name);
            }
            ("input", "reset") => {}
            ("select", _) => {
                let count = doc
                    .nodes
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| doc.tag(*i) == Some("option") && doc.ancestor_with_tag(*i, "select") == Some(node))
                    .count();
                if let Some(state) = tab.fields.get_mut(&node) {
                    if count > 0 {
                        state.selected = (state.selected + 1) % count;
                    }
                }
            }
            _ => tab.focus = Some(node),
        }
    }

    fn submit_form(&mut self, from: usize, button: Option<(String, String)>) {
        let tab = self.tab();
        let Some(doc) = &tab.doc else { return };
        let Some(form) = doc.ancestor_with_tag(from, "form") else { return };
        let mut pairs: Vec<(String, String)> = Vec::new();
        for i in 0..doc.nodes.len() {
            if doc.ancestor_with_tag(i, "form") != Some(form) {
                continue;
            }
            let Some(name) = doc.attr(i, "name").filter(|n| !n.is_empty()) else { continue };
            let state = tab.fields.get(&i);
            match doc.tag(i) {
                Some("input") => match doc.attr(i, "type").unwrap_or("text").to_ascii_lowercase().as_str() {
                    "submit" | "button" | "reset" | "image" | "file" => {}
                    "checkbox" | "radio" => {
                        if state.is_some_and(|s| s.checked) {
                            pairs.push((String::from(name), String::from(doc.attr(i, "value").unwrap_or("on"))));
                        }
                    }
                    _ => pairs.push((String::from(name), state.map(|s| s.value.clone()).unwrap_or_default())),
                },
                Some("textarea") => pairs.push((String::from(name), state.map(|s| s.value.clone()).unwrap_or_default())),
                Some("select") => {
                    let options: Vec<usize> = (0..doc.nodes.len())
                        .filter(|&o| doc.tag(o) == Some("option") && doc.ancestor_with_tag(o, "select") == Some(i))
                        .collect();
                    if let Some(&option) = options.get(state.map_or(0, |s| s.selected)) {
                        let value = doc.attr(option, "value").map(String::from).unwrap_or_else(|| doc.text_content(option).trim().into());
                        pairs.push((String::from(name), value));
                    }
                }
                _ => {}
            }
        }
        if let Some(pair) = button {
            pairs.push(pair);
        }
        let encoded: Vec<String> = pairs.iter().map(|(k, v)| format!("{}={}", url::form_encode(k), url::form_encode(v))).collect();
        let query = encoded.join("&");
        let post = doc.attr(form, "method").is_some_and(|m| m.eq_ignore_ascii_case("post"));
        let action = doc.attr(form, "action").unwrap_or("").to_string();
        let Some(base) = tab.url.clone() else { return };
        let Some(mut target) = base.join(&action) else { return };
        if !Self::may_open(&base, &target) {
            self.tab().status = String::from("A web page cannot open local files");
            return;
        }
        target.fragment = None;
        if post {
            self.start_page(target, Some((String::from("application/x-www-form-urlencoded"), query.into_bytes())), true, 0);
        } else {
            let path = target.path_only().to_string();
            target.path = if query.is_empty() { path } else { format!("{path}?{query}") };
            self.start_page(target, None, true, 0);
        }
    }

    fn key_event(&mut self, key: &stoat_input::KeyEvent, ctx: &mut AppCtx) {
        if !key.pressed {
            if !self.address_focus && !key.key.is_modifier() {
                let target = self.tab().focus.or_else(|| self.tab().doc.as_ref().and_then(|doc| doc.find_tag("body")));
                if let Some(node) = target {
                    self.js_input("keyup", node, &key_name(key));
                }
            }
            // `:active` from keyboard activation ends on key release.
            if matches!(key.key, Key::Enter | Key::KeypadEnter | Key::Space) && self.tab().active_node.take().is_some() {
                self.refresh_page_state();
                ctx.invalidate();
            }
            return;
        }
        let ctrl = key.modifiers.ctrl();
        let alt = key.modifiers.alt();
        // Browser-wide shortcuts.
        if ctrl {
            match key.key {
                Key::T => {
                    self.new_tab("about:home");
                    self.address_focus = true;
                    self.address_selected = false;
                    self.address.clear();
                    self.caret = 0;
                    ctx.invalidate();
                    return;
                }
                Key::W => {
                    let at = self.active;
                    if self.close_tab(at) {
                        ctx.request(super::Request::CloseWindow);
                    }
                    ctx.invalidate();
                    return;
                }
                Key::L => {
                    self.address_focus = true;
                    self.address_selected = true;
                    self.caret = self.address.len();
                    ctx.invalidate();
                    return;
                }
                Key::D => {
                    self.toggle_bookmark();
                    ctx.invalidate();
                    return;
                }
                #[cfg(not(feature = "legacy-desktop"))]
                Key::S if self.save_package() => {
                    ctx.invalidate();
                    return;
                }
                Key::R => {
                    self.reload();
                    ctx.invalidate();
                    return;
                }
                Key::Tab => {
                    self.tabs[self.active].active_node = None;
                    self.active = (self.active + 1) % self.tabs.len();
                    self.sync_address();
                    ctx.invalidate();
                    return;
                }
                Key::V if self.address_focus => {
                    let clip = crate::clipboard::get();
                    for c in clip.chars().filter(|c| c.is_ascii() && !c.is_ascii_control()) {
                        self.address.insert(self.caret, c);
                        self.caret += 1;
                    }
                    ctx.invalidate();
                    return;
                }
                _ => {}
            }
        }
        if alt {
            match key.key {
                Key::Left => {
                    self.go_back();
                    ctx.invalidate();
                    return;
                }
                Key::Right => {
                    self.go_forward();
                    ctx.invalidate();
                    return;
                }
                _ => {}
            }
        }
        if key.key == Key::F5 {
            self.reload();
            ctx.invalidate();
            return;
        }
        if key.key == Key::Escape {
            let was_loading = self.tab().is_loading();
            if was_loading {
                self.tab().cancel_loading();
                self.tab().status = String::from("Stopped");
            }
            self.address_focus = false;
            self.sync_address();
            ctx.invalidate();
            return;
        }
        if self.address_focus {
            self.edit_address(key);
            if matches!(key.key, Key::Enter | Key::KeypadEnter) {
                let text = self.address.clone();
                self.address_focus = false;
                self.navigate(&text, true);
            }
            ctx.invalidate();
            return;
        }
        // Page-level keydown listeners see the event after browser chrome has
        // had first refusal, and before the focused form control consumes it.
        if !key.key.is_modifier() {
            let target = self.tab().focus.or_else(|| self.tab().doc.as_ref().and_then(|doc| doc.find_tag("body")));
            if let Some(node) = target {
                self.js_input("keydown", node, &key_name(key));
            }
        }
        if let Some(node) = self.tab().focus {
            let leaves_focus = key.key == Key::Tab;
            if self.edit_field(node, key) {
                if leaves_focus {
                    self.refresh_page_state();
                }
                ctx.invalidate();
                return;
            }
        }
        // A focused `tabindex` element that is not an editable field is
        // key-activated while Enter or Space is held, the way a button is.
        if let Some(node) = self.tab().focus {
            if matches!(key.key, Key::Enter | Key::KeypadEnter | Key::Space) {
                if self.tab().active_node != Some(node) {
                    self.tab().active_node = Some(node);
                    self.refresh_page_state();
                }
                ctx.invalidate();
                return;
            }
        }
        let page_h = self.page_height();
        let tab = self.tab();
        let max = tab.max_scroll(page_h);
        let before = tab.scroll;
        match key.key {
            Key::Down => tab.scroll += 48,
            Key::Up => tab.scroll -= 48,
            Key::PageDown | Key::Space => tab.scroll += page_h - 40,
            Key::PageUp => tab.scroll -= page_h - 40,
            Key::Home => tab.scroll = 0,
            Key::End => tab.scroll = max,
            _ => {}
        }
        tab.scroll = tab.scroll.clamp(0, max);
        if tab.scroll != before {
            ctx.invalidate();
        }
    }

    fn edit_address(&mut self, key: &stoat_input::KeyEvent) {
        if self.address_selected {
            // Selected text is replaced by typing and merely deselected by movement.
            let typed =
                key.character.is_some_and(|c| c.is_ascii() && !c.is_ascii_control()) && !key.modifiers.ctrl() && !key.modifiers.alt();
            match key.key {
                Key::Backspace | Key::Delete => {
                    self.address.clear();
                    self.caret = 0;
                    self.address_selected = false;
                    return;
                }
                Key::Home => self.caret = 0,
                Key::Enter | Key::KeypadEnter => return,
                _ if typed => {
                    self.address.clear();
                    self.caret = 0;
                }
                _ => {}
            }
            self.address_selected = false;
            if !typed {
                return;
            }
        }
        match key.key {
            Key::Backspace => {
                if self.caret > 0 {
                    self.address.remove(self.caret - 1);
                    self.caret -= 1;
                }
            }
            Key::Delete => {
                if self.caret < self.address.len() {
                    self.address.remove(self.caret);
                }
            }
            Key::Left => self.caret = self.caret.saturating_sub(1),
            Key::Right => self.caret = (self.caret + 1).min(self.address.len()),
            Key::Home => self.caret = 0,
            Key::End => self.caret = self.address.len(),
            Key::A if key.modifiers.ctrl() => {
                self.address.clear();
                self.caret = 0;
            }
            _ => {
                if let Some(c) =
                    key.character.filter(|c| c.is_ascii() && !c.is_ascii_control() && !key.modifiers.ctrl() && !key.modifiers.alt())
                {
                    if self.address.len() < 2000 {
                        self.address.insert(self.caret, c);
                        self.caret += 1;
                    }
                }
            }
        }
    }

    /// Edits the focused form field. Returns whether the key was used.
    fn edit_field(&mut self, node: usize, key: &stoat_input::KeyEvent) -> bool {
        let tab = self.tab();
        let tag = tab.doc.as_ref().and_then(|d| d.tag(node)).unwrap_or("");
        let multiline = tag == "textarea";
        let Some(state) = tab.fields.get_mut(&node) else { return false };
        match key.key {
            Key::Backspace => {
                state.value.pop();
                true
            }
            Key::Enter | Key::KeypadEnter => {
                if multiline {
                    state.value.push('\n');
                    true
                } else {
                    self.submit_form(node, None);
                    true
                }
            }
            Key::Tab => {
                tab.focus = None;
                true
            }
            _ => {
                if let Some(c) = key.character.filter(|c| !c.is_control() && !key.modifiers.ctrl() && !key.modifiers.alt()) {
                    if state.value.len() < 4000 {
                        state.value.push(c);
                    }
                    true
                } else {
                    false
                }
            }
        }
    }

    // ---------------------------------------------------------------- painting

    fn paint_page(&mut self, canvas: &mut Canvas, theme: &Theme) {
        let page = self.page_rect();
        let at = self.active.min(self.tabs.len() - 1);
        let tab = &self.tabs[at];
        let background = tab.layout.canvas_background.unwrap_or(Color::WHITE);
        canvas.fill_rect(page, background);
        let oy = page.y - tab.scroll;
        let mut view = canvas.clipped(page);
        paint_items(&mut view, &tab.layout.items, tab, theme, 0, oy, page.y);
        // Scrollbar.
        let track = Rect::new(self.size.w - SCROLLBAR, page.y, SCROLLBAR, page.h);
        canvas.fill_rect(track, palette::surface_sunken());
        let total = (tab.layout.height + 16).max(page.h);
        if total > page.h {
            let thumb_h = (page.h * page.h / total).max(24);
            let thumb_y = page.y + (page.h - thumb_h) * tab.scroll / (total - page.h).max(1);
            canvas.fill_rounded_rect(Rect::new(track.x + 2, thumb_y, SCROLLBAR - 4, thumb_h), 3, palette::border_strong());
        }
    }

    fn paint_chrome(&mut self, canvas: &mut Canvas, theme: &Theme) {
        let size = canvas.size();
        canvas.fill_rect(Rect::new(0, 0, size.w, TAB_BAR), palette::surface_sunken());
        canvas.fill_rect(Rect::new(0, TAB_BAR, size.w, NAV_BAR), palette::surface_raised());
        canvas.hline(0, CHROME - 1, size.w, palette::border());
        for index in 0..self.tabs.len() {
            let rect = self.tab_rect(index);
            let active = index == self.active;
            let hover = self.chrome_hover == Some(100 + index);
            canvas.fill_rounded_rect(
                rect,
                6,
                if active {
                    palette::surface_raised()
                } else if hover {
                    palette::surface_hover()
                } else {
                    palette::surface_sunken()
                },
            );
            if active {
                canvas.fill_rect(Rect::new(rect.x + 6, rect.y, rect.w - 12, 2), theme.accent);
            }
            let title =
                if self.tabs[index].is_loading() { format!("Loading {}", self.tabs[index].title) } else { self.tabs[index].title.clone() };
            canvas.draw_text_in(
                Fonts::SMALL,
                Rect::new(rect.x + 10, rect.y, rect.w - 36, rect.h),
                Align::Left,
                &title,
                if active { palette::text() } else { palette::text_dim() },
            );
            let x = Rect::new(rect.right() - 20, rect.y + 6, 14, 14);
            canvas.line(Point::new(x.x + 3, x.y + 3), Point::new(x.right() - 3, x.bottom() - 3), palette::text_dim());
            canvas.line(Point::new(x.right() - 3, x.y + 3), Point::new(x.x + 3, x.bottom() - 3), palette::text_dim());
        }
        let plus = self.plus_rect();
        let hover = self.chrome_hover == Some(200);
        canvas.fill_rounded_rect(plus, metrics::RADIUS_SM, if hover { palette::surface_hover() } else { palette::surface_sunken() });
        canvas.hline(plus.x + 7, plus.y + 12, 10, palette::text());
        canvas.vline(plus.x + 12, plus.y + 7, 10, palette::text());

        let tab = &self.tabs[self.active.min(self.tabs.len() - 1)];
        let nav = self.nav_rects();
        let can_back = tab.position > 0;
        let can_forward = tab.position + 1 < tab.history.len();
        for (i, rect) in nav.iter().enumerate() {
            let hover = self.chrome_hover == Some(i);
            let enabled = match i {
                0 => can_back,
                1 => can_forward,
                _ => true,
            };
            widgets::icon_button(canvas, *rect, Glyph::Refresh, widgets::Interaction::new(hover, false), theme);
            // Overpaint the button face for the arrows (the chevrons are drawn by hand).
            if i < 2 {
                canvas.fill_rounded_rect(
                    rect.inset(1),
                    metrics::RADIUS_SM,
                    if hover { palette::surface_hover() } else { palette::surface_raised() },
                );
                let color = if enabled { palette::text() } else { palette::text_faint() };
                let (cx, cy) = (rect.x + rect.w / 2, rect.y + rect.h / 2);
                let d = if i == 0 { -1 } else { 1 };
                canvas.line(Point::new(cx - 3 * d, cy - 6), Point::new(cx + 3 * d, cy), color);
                canvas.line(Point::new(cx + 3 * d, cy), Point::new(cx - 3 * d, cy + 6), color);
                canvas.hline(cx - 5, cy, 10, color);
            }
        }
        let address = self.address_rect();
        let shown = if self.address_focus { self.address.clone() } else { tab.url.as_ref().map(Url::to_text).unwrap_or_default() };
        widgets::text_input(
            canvas,
            address,
            &shown,
            "Search or enter an address",
            self.address_focus.then_some(self.caret),
            self.address_focus,
            theme,
        );
        if self.address_focus && self.address_selected {
            let width = Fonts::BODY.text_width(&shown);
            canvas.fill_rect(Rect::new(address.x + 10, address.y + 5, width, address.h - 10), theme.accent.with_alpha(110));
        }
        if tab.secure {
            // A padlock at the right end of the address bar: body, then shackle.
            let lock = Rect::new(address.right() - 24, address.y + 8, 12, 9);
            canvas.fill_rounded_rect(lock, metrics::RADIUS_XS, palette::success());
            canvas.line(Point::new(lock.x + 2, lock.y), Point::new(lock.x + 2, lock.y - 4), palette::success());
            canvas.line(Point::new(lock.right() - 3, lock.y), Point::new(lock.right() - 3, lock.y - 4), palette::success());
            canvas.hline(lock.x + 2, lock.y - 5, lock.w - 4, palette::success());
        }
        let star = self.star_rect();
        let marked = tab.url.as_ref().is_some_and(|u| self.bookmarks.iter().any(|(b, _)| *b == u.without_fragment()));
        let hover = self.chrome_hover == Some(4);
        canvas.fill_rounded_rect(star, metrics::RADIUS_SM, if hover { palette::surface_hover() } else { palette::surface_raised() });
        let color = if marked { theme.accent } else { palette::text_dim() };
        let (cx, cy) = (star.x + 14, star.y + 14);
        for (a, b) in [
            ((0, -9), (3, -3)),
            ((3, -3), (9, -2)),
            ((9, -2), (4, 2)),
            ((4, 2), (6, 9)),
            ((6, 9), (0, 5)),
            ((0, 5), (-6, 9)),
            ((-6, 9), (-4, 2)),
            ((-4, 2), (-9, -2)),
            ((-9, -2), (-3, -3)),
            ((-3, -3), (0, -9)),
        ] {
            canvas.line(Point::new(cx + a.0, cy + a.1), Point::new(cx + b.0, cy + b.1), color);
        }
        if marked {
            canvas.fill_rect(Rect::new(cx - 2, cy - 2, 5, 5), color);
        }
    }

    fn paint_status(&mut self, canvas: &mut Canvas) {
        let size = canvas.size();
        let bar = Rect::new(0, size.h - STATUS_BAR, size.w, STATUS_BAR);
        canvas.fill_rect(bar, palette::surface_raised());
        canvas.hline(0, bar.y, size.w, palette::border());
        let tab = &self.tabs[self.active.min(self.tabs.len() - 1)];
        let text = if let Some(link) = &self.hover {
            tab.url.as_ref().and_then(|u| u.join(link)).map_or_else(|| link.clone(), |u| u.to_text())
        } else if !tab.status.is_empty() {
            tab.status.clone()
        } else if tab.failed {
            String::from("Page could not be shown")
        } else if tab.secure {
            String::from("Done - secure connection, certificate verified")
        } else {
            String::from("Done")
        };
        canvas.draw_text_in(Fonts::CAPTION, bar.inset_xy(10, 0), Align::Left, &text, palette::text_dim());
    }
}

fn paint_field(c: &mut Canvas, tab: &Tab, node: usize, r: Rect, focused: bool, theme: &Theme) {
    let Some(doc) = &tab.doc else { return };
    let state = tab.fields.get(&node).cloned().unwrap_or_default();
    let tag = doc.tag(node).unwrap_or("");
    let kind = doc.attr(node, "type").unwrap_or("text").to_ascii_lowercase();
    let border = if focused { theme.accent } else { palette::border_strong() };
    let ink = palette::text();
    match (tag, kind.as_str()) {
        ("input", "checkbox") => {
            c.fill_rect(r, palette::surface());
            c.stroke_rect(r, 1, border);
            if state.checked {
                c.line(Point::new(r.x + 3, r.y + 8), Point::new(r.x + 6, r.y + 12), ink);
                c.line(Point::new(r.x + 6, r.y + 12), Point::new(r.right() - 3, r.y + 3), ink);
            }
        }
        ("input", "radio") => {
            c.fill_rounded_rect(r, r.w / 2, border);
            c.fill_rounded_rect(r.inset(1), r.w / 2, palette::surface());
            if state.checked {
                c.fill_rounded_rect(r.inset(4), r.w / 2, ink);
            }
        }
        ("input", "submit" | "button" | "reset") | ("button", _) => {
            c.fill_rounded_rect(r, metrics::RADIUS_XS, palette::surface_raised());
            c.stroke_rounded_rect(r, metrics::RADIUS_XS, 1, border);
            let label = if tag == "button" {
                doc.text_content(node).split_whitespace().collect::<Vec<_>>().join(" ")
            } else {
                String::from(doc.attr(node, "value").unwrap_or(if kind == "reset" { "Reset" } else { "Submit" }))
            };
            c.draw_text_in(Fonts::BODY, r, Align::Center, &label, ink);
        }
        ("select", _) => {
            c.fill_rounded_rect(r, metrics::RADIUS_XS, palette::surface());
            c.stroke_rounded_rect(r, metrics::RADIUS_XS, 1, border);
            let options: Vec<usize> = (0..doc.nodes.len())
                .filter(|&o| doc.tag(o) == Some("option") && doc.ancestor_with_tag(o, "select") == Some(node))
                .collect();
            let label = options.get(state.selected).map(|&o| doc.text_content(o).trim().to_string()).unwrap_or_default();
            c.draw_text_in(Fonts::BODY, Rect::new(r.x + 8, r.y, r.w - 28, r.h), Align::Left, &label, ink);
            let (cx, cy) = (r.right() - 14, r.y + r.h / 2);
            c.line(Point::new(cx - 4, cy - 2), Point::new(cx, cy + 2), ink);
            c.line(Point::new(cx, cy + 2), Point::new(cx + 4, cy - 2), ink);
        }
        ("textarea", _) => {
            c.fill_rect(r, palette::surface());
            c.stroke_rect(r, 1, border);
            let mut view = c.clipped(r.inset(2));
            for (i, line) in state.value.split('\n').enumerate() {
                view.draw_text(Fonts::BODY, Point::new(r.x + 5, r.y + 4 + i as i32 * 17), line, ink);
            }
            if focused {
                let lines: Vec<&str> = state.value.split('\n').collect();
                let last = lines.last().copied().unwrap_or("");
                let x = r.x + 5 + Fonts::BODY.text_width(last);
                view.fill_rect(Rect::new(x, r.y + 4 + (lines.len() as i32 - 1) * 17, 1, 15), ink);
            }
        }
        _ => {
            c.fill_rect(r, palette::surface());
            c.stroke_rect(r, 1, border);
            let shown: String = if kind == "password" { state.value.chars().map(|_| '\u{2022}').collect() } else { state.value.clone() };
            let inner = r.inset_xy(6, 0);
            let mut view = c.clipped(inner);
            let baseline = r.y + (r.h + Fonts::BODY.cap_height()) / 2;
            if shown.is_empty() {
                let placeholder = doc.attr(node, "placeholder").unwrap_or("");
                view.draw_text_baseline(Fonts::BODY, inner.x, baseline, placeholder, palette::text_faint());
            } else {
                let width = Fonts::BODY.text_width(&shown);
                let scroll = (width - (inner.w - 4)).max(0);
                view.draw_text_baseline(Fonts::BODY, inner.x - scroll, baseline, &shown, ink);
            }
            if focused {
                let width = Fonts::BODY.text_width(&shown);
                let scroll = (width - (inner.w - 4)).max(0);
                view.fill_rect(Rect::new(inner.x + width - scroll, r.y + 5, 1, r.h - 10), ink);
            }
        }
    }
}

impl App for Browser {
    fn kind(&self) -> AppKind {
        AppKind::Browser
    }

    fn title(&self) -> String {
        let tab = &self.tabs[self.active.min(self.tabs.len() - 1)];
        if tab.title.is_empty() { String::from("Browser") } else { format!("{} - Browser", tab.title) }
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut AppCtx) {
        match event {
            AppEvent::Key(key) => self.key_event(key, ctx),
            AppEvent::Pointer(pointer) => self.pointer_event(pointer, ctx),
            AppEvent::PointerLeft => {
                let mut changed = self.hover.take().is_some() || self.chrome_hover.take().is_some();
                let hovered = self.tab().hover_node.take().is_some();
                let active = self.tab().active_node.take().is_some();
                if hovered || active {
                    self.refresh_page_state();
                    changed = true;
                }
                if changed {
                    ctx.invalidate();
                }
            }
            AppEvent::Resized(size) => {
                self.size = *size;
                let width = self.page_width();
                let page_h = self.page_height();
                let tab = self.tab();
                tab.relayout(width, page_h);
                tab.scroll = tab.scroll.clamp(0, tab.max_scroll(page_h));
                ctx.invalidate();
            }
            // The active tab is driven here; others continue when brought to the front.
            AppEvent::Tick => {
                self.flush_profile(ctx.now_ms, false);
                // A running CSS animation asks for the next frame at the paced
                // deadline; the page keeps its scroll position and focus.
                let at = self.active.min(self.tabs.len() - 1);
                if self.tabs[at].animation_running && ctx.now_ms >= self.tabs[at].animation_next_ms {
                    self.tabs[at].layout_dirty = true;
                }
                self.js_tick();
                if self.drive_fetch(ctx.now_ms) {
                    ctx.invalidate();
                }
                // A pending rAF callback must keep the compositor presenting
                // frames; the callback itself runs in `paint`, not here.
                if self.tabs[at].js_raf_pending {
                    ctx.invalidate();
                }
            }
            _ => {}
        }
    }

    fn take_notice(&mut self) -> Option<(String, String)> {
        self.notice.take()
    }

    fn tick_interval_ms(&self) -> Option<u64> {
        // 30 ms is deliberate. A 10 ms loading poll was measured and made both
        // the local fixture and real sites slower under TCG: the extra wakeups
        // and syscalls cost more than the connection latency they hide.
        Some(30)
    }

    fn cursor_at(&self, p: Point) -> CursorKind {
        if self.link_at(p).is_some() {
            CursorKind::Hand
        } else if self.address_rect().contains(p) || self.field_at(p).is_some() {
            CursorKind::IBeam
        } else if p.y < CHROME && self.chrome_target(p).is_some() {
            CursorKind::Hand
        } else {
            CursorKind::Arrow
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, ctx: &PaintCtx) {
        let size = canvas.size();
        if size != self.size {
            self.size = size;
        }
        // The animation frame clock is the present path: one F command per
        // composed frame, with the shell's timestamp at this paint. Callbacks
        // never run from the timer tick, so a rAF loop cannot free-run.
        let at = self.active.min(self.tabs.len() - 1);
        let first_frame = self.tabs[at].last_raf_frame_ms == 0;
        if self.tabs[at].js_raf_pending && (first_frame || ctx.now_ms > self.tabs[at].last_raf_frame_ms) {
            self.tabs[at].last_raf_frame_ms = ctx.now_ms.max(1);
            if let Some(session) = self.tabs[at].js.as_mut() {
                let timestamp = session.elapsed_ms();
                session.send_frame(timestamp);
            }
        }
        let width = self.page_width();
        let page_h = self.page_height();
        {
            let tab = self.tab();
            if tab.doc.is_some() && tab.layout_width != width {
                tab.relayout(width, page_h);
                tab.scroll = tab.scroll.clamp(0, tab.max_scroll(page_h));
            }
        }
        canvas.clear(palette::surface());
        self.paint_page(canvas, ctx.theme);
        self.paint_chrome(canvas, ctx.theme);
        self.paint_status(canvas);
        let _ = icons::AppIcon::Browser;
    }
}

/// A transformed or translucent layer larger than this is clipped to the
/// viewport before allocation, so a hostile huge transform cannot exhaust the
/// kernel heap.
const MAX_LAYER_PIXELS: i64 = 2_000_000;
/// A repeated background must not turn one element into an unbounded number of
/// blits; past this many tiles the painter falls back to a single fitted copy.
const MAX_BACKGROUND_TILES: i64 = 8_192;

/// Applies a script `style.property = value` write to the element's inline
/// style. It is the same `style` attribute the cascade reads, so the next
/// layout sees the change without a special script-only paint path.
fn set_inline_style(doc: &mut Document, node: usize, name: &str, value: &str) {
    let current = String::from(doc.attr(node, "style").unwrap_or(""));
    let mut declarations = Vec::new();
    for declaration in current.split(';') {
        let declaration = declaration.trim();
        if declaration.is_empty() {
            continue;
        }
        let key = declaration.split_once(':').map_or(declaration, |(key, _)| key).trim();
        if key.eq_ignore_ascii_case(name) {
            continue;
        }
        declarations.push(String::from(declaration));
    }
    if !value.trim().is_empty() {
        declarations.push(format!("{name}: {value}"));
    }
    doc.set_attr(node, "style", &declarations.join("; "));
}

/// DOM `KeyboardEvent.key` for a guest key event. Printable characters keep
/// the layout's character; navigation and control keys use their standard names.
fn key_name(key: &stoat_input::KeyEvent) -> String {
    if let Some(character) = key.character {
        return character.to_string();
    }
    String::from(match key.key {
        Key::Space => " ",
        Key::Enter | Key::KeypadEnter => "Enter",
        Key::Escape => "Escape",
        Key::Tab => "Tab",
        Key::Backspace => "Backspace",
        Key::Delete => "Delete",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::Up => "ArrowUp",
        Key::Down => "ArrowDown",
        Key::Left => "ArrowLeft",
        Key::Right => "ArrowRight",
        _ => "Unidentified",
    })
}

/// Collects the absolute `background-image` URLs from a display list. The
/// layout resolves them against the document, so no URL is parsed here.
fn collect_background_images(items: &[Item], out: &mut Vec<Url>) {
    for item in items {
        match item {
            Item::BackgroundImage { src, .. } => {
                if let Some(url) = Url::parse(src) {
                    if matches!(url.scheme.as_str(), "http" | "https" | "file") && !out.iter().any(|have| have.to_text() == url.to_text()) {
                        out.push(url);
                    }
                }
            }
            Item::Group { children, .. } => collect_background_images(children, out),
            _ => {}
        }
    }
}

fn paint_item_bounds(item: &Item) -> Rect {
    match item {
        Item::Rect { rect, .. }
        | Item::BackgroundImage { rect, .. }
        | Item::Frame { rect, .. }
        | Item::Image { rect, .. }
        | Item::Canvas { rect, .. }
        | Item::Field { rect, .. }
        | Item::Svg { rect, .. }
        | Item::Group { visual: rect, .. } => *rect,
        Item::Shadow { rect, dx, dy, blur, spread, .. } => {
            Rect::new(rect.x + dx - spread - blur, rect.y + dy - spread - blur, rect.w + (spread + blur) * 2, rect.h + (spread + blur) * 2)
        }
        Item::Text { x, y, text, face, .. } => Rect::new(*x, *y, face.text_width(text), face.line_height),
        // Clip markers paint nothing and have no bounds of their own.
        Item::ClipStart { .. } | Item::ClipEnd => Rect::new(0, 0, 0, 0),
    }
}

/// The largest document rectangle a clip stack starts from. Every real box is
/// far inside it, so the initial clip never changes what is painted.
const UNCAPPED_CLIP: Rect = Rect { x: -(1 << 28), y: -(1 << 28), w: 1 << 29, h: 1 << 29 };
const MAX_CLIP_DEPTH: usize = 32;

fn paint_items(canvas: &mut Canvas, items: &[Item], tab: &Tab, theme: &Theme, ox: i32, oy: i32, page_top: i32) {
    paint_items_clipped(canvas, items, tab, theme, ox, oy, page_top, UNCAPPED_CLIP);
}

/// Paints a display list with an inherited document-space clip. `overflow`
/// boundaries appear in the list as `ClipStart`/`ClipEnd` markers; the active
/// region is their intersection, so nested clips narrow rather than replace.
fn paint_items_clipped(canvas: &mut Canvas, items: &[Item], tab: &Tab, theme: &Theme, ox: i32, oy: i32, page_top: i32, inherited: Rect) {
    let mut stack = [UNCAPPED_CLIP; MAX_CLIP_DEPTH];
    let mut depth = 0usize;
    let mut clip = inherited;
    for item in items {
        match item {
            Item::ClipStart { rect } => {
                if depth < MAX_CLIP_DEPTH {
                    stack[depth] = clip;
                    depth += 1;
                }
                clip = clip.intersection(rect);
                continue;
            }
            Item::ClipEnd => {
                if depth > 0 {
                    depth -= 1;
                    clip = stack[depth];
                }
                continue;
            }
            _ => {}
        }
        let visible = canvas.visible_local();
        let bounds = paint_item_bounds(item).translate(ox, oy);
        let local_clip = clip.translate(ox, oy);
        if bounds.intersection(&visible).is_empty() || local_clip.is_empty() {
            continue;
        }
        let mut view = canvas.clipped(local_clip);
        match item {
            Item::Rect { rect, fill, radius } => {
                let r = rect.translate(ox, oy);
                let corner = radius.iter().copied().max().unwrap_or(0).clamp(0, r.w.min(r.h) / 2);
                match fill {
                    Fill::Solid(color) => view.fill_rounded_rect(r, corner, *color),
                    Fill::Gradient(gradient) => {
                        let kind = match gradient.kind {
                            css::GradientKind::Linear { angle_deg } => GfxGradient::Linear { angle_deg },
                            css::GradientKind::Radial => GfxGradient::Radial,
                        };
                        view.fill_gradient_rect_phase(r, kind, &gradient.stops, corner, gradient.phase);
                    }
                }
            }
            Item::Shadow { rect, radius, dx, dy, blur, spread, color } => {
                let r = rect.translate(ox, oy);
                let corner = radius.iter().copied().max().unwrap_or(0).clamp(0, r.w.min(r.h) / 2);
                view.fill_box_shadow(r, corner, *dx, *dy, *blur, *spread, *color);
            }
            Item::Frame { rect, widths, color, radius } => {
                let r = rect.translate(ox, oy);
                let corner = radius.iter().copied().max().unwrap_or(0).clamp(0, r.w.min(r.h) / 2);
                if corner > 0 {
                    view.stroke_rounded_rect(r, corner, widths.iter().copied().max().unwrap_or(0), *color);
                } else {
                    view.fill_rect(Rect::new(r.x, r.y, r.w, widths[0]), *color);
                    view.fill_rect(Rect::new(r.right() - widths[1], r.y, widths[1], r.h), *color);
                    view.fill_rect(Rect::new(r.x, r.bottom() - widths[2], r.w, widths[2]), *color);
                    view.fill_rect(Rect::new(r.x, r.y, widths[3], r.h), *color);
                }
            }
            Item::Text { x, y, text, face, color, gradient, underline } => {
                let pos = Point::new(*x + ox, *y + oy);
                let end = if let Some(gradient) = gradient {
                    let kind = match gradient.kind {
                        css::GradientKind::Linear { angle_deg } => GfxGradient::Linear { angle_deg },
                        css::GradientKind::Radial => GfxGradient::Radial,
                    };
                    view.draw_text_gradient(
                        face,
                        pos,
                        text,
                        kind,
                        &gradient.stops,
                        Rect::new(pos.x, pos.y, face.text_width(text), face.line_height),
                        gradient.phase,
                    )
                } else {
                    view.draw_text(face, pos, text, *color)
                };
                if *underline {
                    view.hline(*x + ox, *y + oy + face.ascent + 2, end - (*x + ox), *color);
                }
            }
            Item::Image { rect, src, alt } => {
                let r = rect.translate(ox, oy);
                if let Some(image) = tab.images.get(src) {
                    view.blit_image_scaled(&image.surface, r);
                } else {
                    view.fill_rect(r, palette::surface_sunken());
                    view.stroke_rect(r, 1, palette::border());
                    if !alt.is_empty() {
                        view.draw_text_in(Fonts::SMALL, r.inset_xy(4, 0), Align::Left, alt, palette::text_dim());
                    }
                }
            }
            Item::BackgroundImage { rect, src, size, position, repeat } => {
                let Some(image) = tab.images.get(src) else { continue };
                let r = rect.translate(ox, oy);
                if r.w <= 0 || r.h <= 0 || image.width == 0 || image.height == 0 {
                    continue;
                }
                // `f32::round` is not available in the no_std product build.
                // Scale with truncating integer math; the sub-pixel error is
                // invisible after nearest-neighbour sampling.
                let (iw, ih) = (image.width as i64, image.height as i64);
                let wide = r.w as i64 * ih >= r.h as i64 * iw;
                let scale = |extent: i32, from: i64, to: i64| ((from * extent as i64 / to) as i32).max(1);
                let (dw, dh) = match size {
                    css::BackgroundSize::Auto => (image.width as i32, image.height as i32),
                    css::BackgroundSize::Stretch => (r.w, r.h),
                    css::BackgroundSize::Cover if wide => (r.w, scale(r.w, ih, iw)),
                    css::BackgroundSize::Cover => (scale(r.h, iw, ih), r.h),
                    css::BackgroundSize::Contain if wide => (scale(r.h, iw, ih), r.h),
                    css::BackgroundSize::Contain => (r.w, scale(r.w, ih, iw)),
                };
                let off_x = ((r.w - dw) as f32 * position[0] / 100.0) as i32;
                let off_y = ((r.h - dh) as f32 * position[1] / 100.0) as i32;
                let repeat_x = matches!(repeat, css::BackgroundRepeat::Repeat | css::BackgroundRepeat::RepeatX);
                let repeat_y = matches!(repeat, css::BackgroundRepeat::Repeat | css::BackgroundRepeat::RepeatY);
                let mut tile_view = view.clipped(r);
                if !repeat_x && !repeat_y {
                    tile_view.blit_image_scaled(&image.surface, Rect::new(r.x + off_x, r.y + off_y, dw, dh));
                } else {
                    // `background-position` shifts the tile grid; wrapping it
                    // into one tile keeps the first row/column on screen when
                    // the offset is negative.
                    let wrap = |value: i32, tile: i32| {
                        let rem = value % tile;
                        if rem < 0 { rem + tile } else { rem }
                    };
                    let tile_w = dw.max(1);
                    let tile_h = dh.max(1);
                    let start_x = if repeat_x { r.x + wrap(off_x, tile_w) - tile_w } else { r.x + off_x };
                    let start_y = if repeat_y { r.y + wrap(off_y, tile_h) - tile_h } else { r.y + off_y };
                    let area = r.intersection(&visible);
                    if !area.is_empty() {
                        let cols = if repeat_x { (area.w + tile_w - 1).div_euclid(tile_w) + 1 } else { 1 };
                        let rows = if repeat_y { (area.h + tile_h - 1).div_euclid(tile_h) + 1 } else { 1 };
                        if (cols as i64) * (rows as i64) <= MAX_BACKGROUND_TILES {
                            let first_col = if repeat_x { (area.x - start_x).div_euclid(tile_w) } else { 0 };
                            let first_row = if repeat_y { (area.y - start_y).div_euclid(tile_h) } else { 0 };
                            for row in first_row..first_row + rows {
                                for col in first_col..first_col + cols {
                                    let x = start_x + col * tile_w;
                                    let y = start_y + row * tile_h;
                                    if x >= r.right() || y >= r.bottom() {
                                        continue;
                                    }
                                    tile_view.blit_image_scaled(&image.surface, Rect::new(x, y, dw, dh));
                                }
                            }
                        } else {
                            // A tiny tile over a huge box would mean millions of
                            // draws; one fitted copy keeps the frame bounded.
                            tile_view.blit_image_scaled(&image.surface, Rect::new(r.x + off_x, r.y + off_y, dw, dh));
                        }
                    }
                }
            }
            Item::Canvas { rect, node } => {
                let r = rect.translate(ox, oy);
                if let Some(state) = tab.canvases.get(node) {
                    view.blit_image_scaled(state.surface(), r);
                }
            }
            Item::Field { rect, node } => {
                paint_field(&mut view, tab, *node, rect.translate(ox, oy), tab.focus == Some(*node), theme);
            }
            Item::Svg { rect, drawing } => svg::paint(&mut view, *rect, drawing, ox, oy),
            Item::Group { bounds, transform, origin, opacity, fixed, children, .. } => {
                // The group paints through its own layer or recursively; hand
                // it the inherited clip instead of this item's clipped view.
                drop(view);
                let (gx, gy) = if *fixed { (0, page_top) } else { (ox, oy) };
                if transform.is_identity() && *opacity >= 0.999 {
                    paint_items_clipped(canvas, children, tab, theme, gx, gy, page_top, clip);
                    continue;
                }
                let visible_doc = Rect::new(visible.x - ox, visible.y - oy, visible.w, visible.h);
                let pixels = bounds.w as i64 * bounds.h as i64;
                let area = if pixels <= MAX_LAYER_PIXELS {
                    *bounds
                } else {
                    bounds.intersection(&Rect::new(visible_doc.x - 64, visible_doc.y - 64, visible_doc.w + 128, visible_doc.h + 128))
                };
                if area.is_empty() || area.w <= 0 || area.h <= 0 {
                    continue;
                }
                let Ok(mut layer) = Surface::try_new(area.w, area.h) else { continue };
                {
                    let mut layer_canvas = layer.canvas();
                    paint_items_clipped(&mut layer_canvas, children, tab, theme, -area.x, -area.y, page_top, clip);
                }
                let m = *transform;
                // CSS applies the whole matrix (including its translation) about
                // the transform origin: p' = origin + M * (p - origin).
                let e = m.a * (area.x as f32 - origin.0) + m.c * (area.y as f32 - origin.1) + m.e + origin.0 + gx as f32;
                let f = m.b * (area.x as f32 - origin.0) + m.d * (area.y as f32 - origin.1) + m.f + origin.1 + gy as f32;
                let opacity = (opacity.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                let mut composite = canvas.clipped(local_clip);
                composite.blit_transformed(&layer, [m.a, m.b, m.c, m.d, e, f], opacity);
            }
            // Markers are consumed above and never reach this match.
            Item::ClipStart { .. } | Item::ClipEnd => {}
        }
    }
}

/// Host-side hostile-input tests. This module is compiled by the userspace
/// `stoat-client-apps` test target (which includes this file with `#[path]`),
/// so it runs under `cargo xtask test` even though the kernel binary itself has
/// `test = false`.
#[cfg(test)]
mod hostile_input_tests {
    use super::{Tab, css, html, http, image, layout, paint_items, url};
    use crate::ui::theme::Theme;
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;
    use stoat_gfx::canvas::Surface;
    use stoat_gfx::color::Color;

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    const ALPHABET: &[u8] = b"<>/&;'\"= #{}[]():,.!-_0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ\\\n\r\t*+%|~@?$";

    fn random_text(rng: &mut Rng, max: usize) -> String {
        let len = rng.below(max + 1);
        let mut out = String::with_capacity(len);
        for _ in 0..len {
            if rng.below(64) == 0 {
                out.push(char::from_u32(rng.next() as u32).unwrap_or('x'));
            } else {
                out.push(ALPHABET[rng.below(ALPHABET.len())] as char);
            }
        }
        out
    }

    fn mutate(rng: &mut Rng, seed: &str) -> String {
        let mut bytes = seed.as_bytes().to_vec();
        for _ in 0..rng.below(12) + 1 {
            match rng.below(3) {
                0 if !bytes.is_empty() => {
                    let at = rng.below(bytes.len());
                    bytes[at] = ALPHABET[rng.below(ALPHABET.len())];
                }
                1 if !bytes.is_empty() => {
                    let at = rng.below(bytes.len());
                    bytes.remove(at);
                }
                _ => {
                    let at = rng.below(bytes.len() + 1);
                    bytes.insert(at, ALPHABET[rng.below(ALPHABET.len())]);
                }
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn exercise_html(css_in: &str, html_in: &str) {
        let doc = html::parse(html_in);
        let mut sheets: Vec<_> = doc.style_sheets().iter().map(|s| css::parse_stylesheet(s, 640.0)).collect();
        sheets.push(css::parse_stylesheet(css_in, 640.0));
        let styles = css::compute_styles(&doc, &sheets, 640.0);
        let layout = layout::layout(&doc, &styles, 640, 600);
        assert!(layout.height >= 0);
        for i in 0..doc.nodes.len() {
            let _ = doc.attr(i, "href");
            let _ = doc.attr(i, "style");
            let _ = doc.text_content(i);
        }
    }

    #[test]
    fn mutated_pages_are_stable() {
        const DOCS: &[&str] = &[
            "<!DOCTYPE html><html><body><div class=x><p>hello &amp; <a href='/a'>world</a></p></div></body></html>",
            "<style>p { color: #fff; margin: 1em 2px; display:flex }</style><p style='width:10px'>x</p>",
            "<table><tr><td>1<td>2<tr><td>3</table><ul><li>a<li>b</ul>",
            "<div style='display:grid;grid-template-columns:repeat(2,1fr);gap:1px'><span>x</span></div>",
        ];
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for _ in 0..2_000 {
            let seed = DOCS[rng.below(DOCS.len())];
            let html_in = if rng.below(2) == 0 { mutate(&mut rng, seed) } else { random_text(&mut rng, 800) };
            let css_in = random_text(&mut rng, 800);
            exercise_html(&css_in, &html_in);
        }
    }

    #[test]
    fn deeply_nested_html_is_bounded() {
        let depth = 20_000;
        let mut page = "<div>".repeat(depth);
        page.push('x');
        page.push_str(&"</div>".repeat(depth));
        exercise_html("div { color: red }", &page);

        let mut open = String::new();
        let mut close = String::new();
        for _ in 0..depth {
            open.push_str("<span><b><i>");
            close.push_str("</i></b></span>");
        }
        exercise_html("span b i { color: red }", &format!("{open}x{close}"));
    }

    #[test]
    fn web_pages_cannot_open_local_files() {
        let web = url::Url::parse("http://example.com/").expect("web");
        let secure = url::Url::parse("https://example.com/").expect("secure");
        let local = url::Url::parse("file:///etc/passwd").expect("local");
        assert!(!super::Browser::may_open(&web, &local));
        assert!(!super::Browser::may_open(&secure, &local));
        assert!(super::Browser::may_open(&local, &local));
        assert!(super::Browser::may_open(&web, &web));
    }

    #[test]
    fn url_and_http_hostile_inputs() {
        assert!(url::from_address_bar("http://example.com/a\r\nInjected: 1").is_none());
        assert!(url::from_address_bar("http://example.com/a\nb").is_none());
        assert!(url::Url::parse("http://exa\tmple.com/").is_none());

        let raw = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\nffffffffffffffff\r\n";
        let _ = http::parse_response(raw, true);
        let _ = http::parse_response(b"HTTP/1.1 200 OK\r\ncontent-length: 18446744073709551615\r\n\r\n", false);
        let _ = http::parse_response(b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\nshort", false);
        let _ = http::parse_response(b"HTTP/1.1 999999999999999999999\r\n\r\n", true);

        let mut rng = Rng(0x0123_4567_89ab_cdef);
        for _ in 0..2_000 {
            let raw = random_text(&mut rng, 400).into_bytes();
            let _ = http::parse_response(&raw, rng.below(2) == 0);
            let _ = url::from_address_bar(&random_text(&mut rng, 300));
        }
    }

    /// A host-side profile of the engine's CPU work on a page shaped like a
    /// real document (many elements, many class rules). Printed rather than
    /// asserted: guest timing under QEMU TCG is the end-to-end authority, but
    /// this separates parse, style and layout costs from the network.
    #[test]
    fn synthetic_document_engine_benchmark() {
        let mut page = String::from("<html><head><style>");
        for i in 0..400 {
            page.push_str(&format!(".c{i}{{color:#{:06x};margin:{}px 2px;padding:1px}}\n", (i * 7919) % 0xffffff, i % 7));
        }
        page.push_str("p{margin:4px 0}a{color:#0366d6}div{display:block}</style></head><body>");
        for i in 0..1500 {
            page.push_str(&format!(
                "<div class=\"c{}\"><p>Paragraph {i} with <a href=\"/x{i}\">a link to somewhere</a> and <b>bold</b> text.</p></div>",
                i % 400
            ));
        }
        page.push_str("</body></html>");
        let parse_started = std::time::Instant::now();
        let doc = html::parse(&page);
        let parse = parse_started.elapsed();
        let style_started = std::time::Instant::now();
        let sheets: Vec<Vec<css::Rule>> = doc.style_sheets().iter().map(|text| css::parse_stylesheet(text, 900.0)).collect();
        let css_parse = style_started.elapsed();
        let compute_started = std::time::Instant::now();
        let styles = css::compute_styles(&doc, &sheets, 900.0);
        let compute = compute_started.elapsed();
        let layout_started = std::time::Instant::now();
        let laid_out = layout::layout(&doc, &styles, 900, 700);
        let layout_time = layout_started.elapsed();
        std::println!(
            "browser engine benchmark: bytes={} nodes={} items={} parse_ms={} css_parse_ms={} style_ms={} layout_ms={} total_ms={}",
            page.len(),
            doc.nodes.len(),
            laid_out.items.len(),
            parse.as_millis(),
            css_parse.as_millis(),
            compute.as_millis(),
            layout_time.as_millis(),
            (parse + css_parse + compute + layout_time).as_millis()
        );
    }

    #[test]
    fn background_image_cover_scales_and_clips_to_the_element() {
        let source = Surface::filled(2, 2, Color::hex(0x1234_56));
        let mut tab = Tab::new();
        tab.images.insert(
            String::from("https://example.com/bg.png"),
            image::DecodedImage { width: 2, height: 2, format: "png", surface: source, origin: image::ImageOrigin::opaque() },
        );
        let items = [layout::Item::BackgroundImage {
            rect: stoat_gfx::geom::Rect::new(0, 0, 40, 40),
            src: String::from("https://example.com/bg.png"),
            size: css::BackgroundSize::Cover,
            position: [50.0, 50.0],
            repeat: css::BackgroundRepeat::NoRepeat,
        }];
        let mut surface = Surface::filled(80, 80, Color::WHITE);
        paint_items(&mut surface.canvas(), &items, &tab, &Theme::default(), 0, 0, 0);
        let pixel = |x: i32, y: i32| Color(surface.get(x, y).expect("pixel"));
        assert_eq!(pixel(20, 20), Color::hex(0x1234_56), "the cover bitmap fills the box");
        assert_eq!(pixel(50, 20), Color::WHITE, "the bitmap is clipped to its element");
    }

    #[test]
    fn repeated_background_tiles_across_the_box_and_is_clipped() {
        let source = Surface::filled(2, 2, Color::hex(0x00ff00));
        let mut tab = Tab::new();
        tab.images.insert(
            String::from("https://example.com/tile.png"),
            image::DecodedImage { width: 2, height: 2, format: "png", surface: source, origin: image::ImageOrigin::opaque() },
        );
        let item = |repeat| layout::Item::BackgroundImage {
            rect: stoat_gfx::geom::Rect::new(0, 0, 6, 4),
            src: String::from("https://example.com/tile.png"),
            size: css::BackgroundSize::Auto,
            position: [0.0, 0.0],
            repeat,
        };
        let mut surface = Surface::filled(12, 12, Color::WHITE);
        paint_items(&mut surface.canvas(), &[item(css::BackgroundRepeat::Repeat)], &tab, &Theme::default(), 0, 0, 0);
        let pixel = |x: i32, y: i32| Color(surface.get(x, y).expect("pixel"));
        assert_eq!(pixel(1, 1), Color::hex(0x00ff00), "the tile paints at the origin");
        assert_eq!(pixel(3, 1), Color::hex(0x00ff00), "the tile repeats on the x axis");
        assert_eq!(pixel(1, 3), Color::hex(0x00ff00), "the tile repeats on the y axis");
        assert_eq!(pixel(8, 1), Color::WHITE, "tiling is clipped to the box");

        let mut surface = Surface::filled(12, 12, Color::WHITE);
        paint_items(&mut surface.canvas(), &[item(css::BackgroundRepeat::NoRepeat)], &tab, &Theme::default(), 0, 0, 0);
        assert_eq!(Color(surface.get(1, 1).expect("pixel")), Color::hex(0x00ff00), "one tile paints");
        assert_eq!(Color(surface.get(3, 1).expect("pixel")), Color::WHITE, "no-repeat leaves the rest of the box empty");
    }

    #[test]
    fn browser_paint_rasterizes_gradients_radii_shadows_and_opacity() {
        let source = "<body style='margin:0'>\
            <div data-probe=grad style='width:80px;height:40px;background:linear-gradient(90deg,#ff0000,#0000ff)'></div>\
            <div data-probe=round style='width:44px;height:44px;border-radius:22px;background:#ff00ff'></div>\
            <div data-probe=shadow style='width:40px;height:20px;background:#00ff00;box-shadow:12px 10px 4px #000000'></div>\
            <div data-probe=opacity style='width:60px;height:20px;margin-top:40px;background:#ffffff;opacity:.5'><div style='width:60px;height:20px;background:#ff0000'></div></div>\
            </body>";
        let doc = html::parse(source);
        let sheets: Vec<Vec<css::Rule>> = doc.style_sheets().iter().map(|text| css::parse_stylesheet(text, 240.0)).collect();
        let styles = css::compute_styles(&doc, &sheets, 240.0);
        let page = layout::layout(&doc, &styles, 240, 240);
        let probe = |name: &str| page.probes.iter().find(|(n, _)| n == name).map(|(_, r)| *r).expect(name);
        let mut surface = Surface::filled(240, 240, Color::WHITE);
        let tab = Tab::new();
        paint_items(&mut surface.canvas(), &page.items, &tab, &Theme::default(), 0, 0, 0);
        let pixel = |x: i32, y: i32| Color(surface.get(x, y).expect("pixel"));
        let grad = probe("grad");
        let left = pixel(grad.x + 2, grad.y + 20);
        let right = pixel(grad.right() - 2, grad.y + 20);
        assert!(left.r() > 220 && left.b() < 30, "gradient start red: {left:?}");
        assert!(right.b() > 220 && right.r() < 30, "gradient end blue: {right:?}");
        let round = probe("round");
        assert_eq!(pixel(round.x + 1, round.y + 1), Color::WHITE, "radius corner is clipped");
        assert_eq!(pixel(round.x + 22, round.y + 22), Color::hex(0xff00ff), "radius centre");
        let shadow = probe("shadow");
        let shade = pixel(shadow.x + 50, shadow.y + 15);
        assert!(shade.r() < 245, "shadow is visible: {shade:?}");
        let opacity = probe("opacity");
        let pink = pixel(opacity.x + 30, opacity.y + 10);
        assert!(pink.r() > 240 && pink.g() > 100 && pink.g() < 160 && pink.b() > 100, "opacity blends to pink: {pink:?}");
    }

    #[test]
    fn animated_width_reaches_layout_geometry() {
        let (rules, frames) = css::parse_stylesheet_all(
            "#a{width:40px;height:20px;background:#e53935;animation:grow 1s linear forwards}\
             @keyframes grow{from{width:40px}to{width:140px}}",
            240.0,
        );
        let doc = html::parse("<html><body style='margin:0'><div id=a data-probe=a></div></body></html>");
        let mut styles = css::compute_styles(&doc, &[rules], 240.0);
        let frame = css::apply_animations(&mut styles, &frames, 0, 2000, 240.0);
        let page = layout::layout(&doc, &styles, 240, 160);
        let probe = page.probes.iter().find(|(name, _)| name == "a").map(|(_, rect)| *rect).expect("probe");
        assert_eq!((probe.w, probe.h), (140, 20), "frame={frame:?}");
    }

    #[test]
    fn transform_translation_moves_painted_pixels() {
        let plain = render_page("<body style='margin:0'><div style='width:40px;height:20px;background:#8e24aa'></div></body>");
        let moved = render_page(
            "<body style='margin:0'><div style='width:40px;height:20px;background:#8e24aa;transform:translateX(80px)'></div></body>",
        );
        assert_eq!(Color(plain.get(10, 10).expect("plain")), Color::hex(0x8e24aa));
        assert_eq!(Color(moved.get(10, 10).expect("origin")), Color::WHITE, "the untransformed position stays empty");
        assert_eq!(Color(moved.get(90, 10).expect("translated")), Color::hex(0x8e24aa), "translateX moves the layer");
    }

    #[test]
    fn animated_opacity_and_translation_reach_the_framebuffer() {
        let source = "<html><body style='margin:0'><div id=a></div></body></html>";
        let (rules, frames) = css::parse_stylesheet_all(
            "#a{width:40px;height:20px;background:#00ff00;animation:move 1s linear forwards}\
             @keyframes move { to { opacity: .5; transform: translateX(60px) } }",
            240.0,
        );
        let doc = html::parse(source);
        let mut styles = css::compute_styles(&doc, &[rules], 240.0);
        let frame = css::apply_animations(&mut styles, &frames, 0, 500, 240.0);
        assert!(frame.applied == 1 && frame.running);
        let page = layout::layout(&doc, &styles, 240, 160);
        let mut surface = Surface::filled(240, 160, Color::WHITE);
        let tab = Tab::new();
        paint_items(&mut surface.canvas(), &page.items, &tab, &Theme::default(), 0, 0, 0);
        let pixel = |x: i32, y: i32| Color(surface.get(x, y).expect("pixel"));
        assert_eq!(pixel(10, 10), Color::WHITE, "halfway, the untransformed area is empty");
        let blended = pixel(50, 10);
        assert!(
            blended.g() > 240 && blended.r() > 40 && blended.r() < 90 && blended.b() > 40 && blended.b() < 90,
            "halfway opacity 0.75 over white: {blended:?}"
        );
    }

    fn render_page(source: &str) -> Surface {
        let mut doc = html::parse(source);
        let sheets: Vec<Vec<css::Rule>> = doc.style_sheets().iter().map(|text| css::parse_stylesheet(text, 240.0)).collect();
        css::generate_pseudo_elements(&mut doc, &sheets);
        let styles = css::compute_styles(&doc, &sheets, 240.0);
        let page = layout::layout(&doc, &styles, 240, 160);
        let mut surface = Surface::filled(240, 160, Color::WHITE);
        let tab = Tab::new();
        paint_items(&mut surface.canvas(), &page.items, &tab, &Theme::default(), 0, 0, 0);
        surface
    }

    #[test]
    fn overflow_hidden_clips_nested_descendants_at_the_padding_box() {
        let surface = render_page(
            "<body style='margin:0;background:#ffffff'>\
             <div style='width:100px;height:60px;overflow:hidden;background:#eeeeee'>\
               <div style='width:40px;height:20px;overflow:hidden;background:#cccccc'>\
                 <div style='width:200px;height:200px;background:#ff0000'></div>\
               </div>\
             </div></body>",
        );
        let pixel = |x: i32, y: i32| Color(surface.get(x, y).expect("pixel"));
        assert_eq!(pixel(20, 10), Color::hex(0xff0000), "the child paints inside the inner box");
        assert_eq!(pixel(50, 10), Color::hex(0xeeeeee), "the inner overflow clips the child at 40px");
        assert_eq!(pixel(20, 30), Color::hex(0xeeeeee), "the inner overflow clips the child's height too");
        assert_eq!(pixel(150, 10), Color::WHITE, "the outer overflow clips everything at its edge");
    }

    #[test]
    fn overflow_clips_positioned_and_transformed_children() {
        let surface = render_page(
            "<body style='margin:0;background:#ffffff'>\
             <div style='width:100px;height:50px;overflow:hidden;background:#eeeeee'>\
               <div style='position:absolute;left:70px;top:0;width:60px;height:20px;background:#0000ff'></div>\
               <div style='width:20px;height:20px;background:#00aa00;transform:translate(30px,40px)'></div>\
             </div></body>",
        );
        let pixel = |x: i32, y: i32| Color(surface.get(x, y).expect("pixel"));
        assert_eq!(pixel(80, 10), Color::hex(0x0000ff), "the positioned child paints inside the clip");
        assert_eq!(pixel(110, 10), Color::WHITE, "the positioned child is clipped at the box edge");
        assert_eq!(pixel(40, 45), Color::hex(0x00aa00), "the transformed layer paints inside the clip");
        assert_eq!(pixel(40, 55), Color::WHITE, "the transformed layer is clipped at the box bottom");
    }

    #[test]
    fn generated_pseudo_element_boxes_paint_their_backgrounds() {
        let surface = render_page(
            "<html><head><style>\
             body{margin:0;background:#ffffff}\
             .gen{width:120px;background:#eeeeee}\
             .gen::before{content:\"B\";display:block;width:60px;height:12px;background:#00c853}\
             .gen::after{content:\"\";display:block;width:40px;height:8px;background:#d50000}\
             .none{width:80px;height:20px}\
             .none::before{content:none;display:block;width:80px;height:20px;background:#ff00ff}\
             </style></head><body><div class=gen></div><div class=none></div></body></html>",
        );
        let pixel = |x: i32, y: i32| Color(surface.get(x, y).expect("pixel"));
        assert_eq!(pixel(10, 6), Color::hex(0x00c853), "the ::before box paints at the top");
        assert_eq!(pixel(10, 16), Color::hex(0xd50000), "the ::after box paints below it");
        assert_eq!(pixel(110, 6), Color::hex(0xeeeeee), "the ::before box keeps its 60px width");
        assert_eq!(pixel(10, 30), Color::WHITE, "content:none generates no box to paint");
    }

    #[test]
    fn a_late_external_stylesheet_generates_pseudo_boxes_once() {
        let mut tab = Tab::new();
        tab.doc = Some(html::parse("<html><body><p class=x>t</p></body></html>"));
        tab.rules.push(css::parse_stylesheet("p{color:#000000}", 320.0));
        assert!(!tab.ensure_pseudo_elements(), "no pseudo rule, no generated box");
        // An external sheet arrives after the inline batch and adds the rule.
        tab.rules.push(css::parse_stylesheet("p.x::before{content:'X';display:block;height:9px}", 320.0));
        assert!(tab.ensure_pseudo_elements(), "the late rule adds the box");
        assert!(!tab.ensure_pseudo_elements(), "the same rule set does not add it twice");
        let doc = tab.doc.as_ref().expect("document");
        let p = doc.find_tag("p").expect("p");
        assert_eq!(doc.nodes[p].children.len(), 2, "the ::before plus the text");
        assert_eq!(doc.attr(doc.nodes[p].children[0], "data-stoat-pseudo"), Some("before"));
    }

    #[test]
    fn background_clip_text_paints_gradient_glyphs_not_a_box() {
        let surface = render_page(
            "<html><body style='margin:0;background:#ffffff'>\
             <h1 style='font-size:22px;margin:0;background:linear-gradient(90deg,#ff0000,#0000ff);background-clip:text;-webkit-text-fill-color:transparent'>Gradient</h1>\
             </body></html>",
        );
        let mut red = 0usize;
        let mut blue = 0usize;
        let mut ink = 0usize;
        for y in 0..70 {
            for x in 0..220 {
                let color = Color(surface.get(x, y).expect("pixel"));
                if i32::from(color.r()) > i32::from(color.b()) + 20 {
                    red += 1;
                }
                if i32::from(color.b()) > i32::from(color.r()) + 20 {
                    blue += 1;
                }
                if color.r() < 245 || color.g() < 245 || color.b() < 245 {
                    ink += 1;
                }
            }
        }
        assert!(ink > 60, "glyph ink is present: {ink}");
        assert!(red > 5 && blue > 5, "both ends of the gradient reach the glyphs: red={red} blue={blue}");
        assert_eq!(Color(surface.get(210, 60).expect("corner")), Color::WHITE, "no filled rectangle behind the text");
    }

    #[test]
    fn var_driven_paint_is_pixel_identical_to_literal_values() {
        let literal = "<html><body style='margin:0'>\
            <div style='width:90px;height:50px;background:linear-gradient(90deg,#ff0000,#0000ff);border-radius:15px;box-shadow:12px 10px 6px #000000;opacity:.75;color:#123456'>\
            <span style='color:#123456'>Var</span></div></body></html>";
        let variables = "<html><body style='margin:0;--a:#ff0000;--b:#0000ff;--r:15px;--blur:6px;--shadow:#000000;--o:.75;--fg:#123456'>\
            <div style='width:90px;height:50px;background:linear-gradient(90deg,var(--a),var(--b));border-radius:var(--r);box-shadow:12px 10px var(--blur) var(--shadow);opacity:var(--o);color:var(--fg)'>\
            <span style='color:var(--fg)'>Var</span></div></body></html>";
        let a = render_page(literal);
        let b = render_page(variables);
        for y in 0..160 {
            for x in 0..240 {
                assert_eq!(a.get(x, y), b.get(x, y), "var() pixel differs at {x},{y}");
            }
        }
    }
}
