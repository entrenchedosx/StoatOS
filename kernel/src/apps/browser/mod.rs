//! Tiger Browser: a native web browser written for TigerOS.
//!
//! It fetches pages over the system's TCP stack (HTTP/1.1), parses HTML and CSS,
//! lays pages out with its own engine and paints them into a TigerGlass window.
//! The engine is Tiger's own, not Gecko or any other: see `docs/BROWSER.md` for
//! what it does and does not support (no JavaScript, no TLS, no images yet).

// Nested `if let` blocks read better than let-chains in the event handlers here.
#![allow(clippy::collapsible_if)]

pub mod css;
pub mod html;
pub mod http;
pub mod layout;
pub mod url;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use tiger_gfx::canvas::Canvas;
use tiger_gfx::color::Color;
use tiger_gfx::font::Align;
use tiger_gfx::geom::{Point, Rect, Size};
use tiger_input::{Button, Key, PointerEvent, PointerKind};

use self::html::Document;
use self::http::{Cookies, Response};
use self::layout::{Item, Layout};
use self::url::Url;
use super::{App, AppCtx, AppEvent, AppKind, PaintCtx};
use crate::browser_net::{Connection, Recv, TlsContext};
use crate::ui::cursor::CursorKind;
use crate::ui::icons::{self, Glyph};
use crate::ui::theme::{Fonts, Theme, palette};
use crate::ui::widgets;

const TAB_BAR: i32 = 32;
const NAV_BAR: i32 = 38;
const CHROME: i32 = TAB_BAR + NAV_BAR;
const STATUS_BAR: i32 = 22;
const SCROLLBAR: i32 = 12;
const MAX_TABS: usize = 12;
const MAX_REDIRECTS: u8 = 8;
const PROFILE_PATH: &str = "/home/.tiger-browser";
const LOAD_TIMEOUT_MS: u64 = 30_000;
const CONNECT_TIMEOUT_MS: u64 = 12_000;

#[derive(Clone, Debug, Default)]
struct FieldState {
    value: String,
    checked: bool,
    selected: usize,
}

enum Purpose {
    Page { push_history: bool },
    Sheet,
}

struct Fetch {
    url: Url,
    body: Option<(String, Vec<u8>)>,
    purpose: Purpose,
    redirects: u8,
    conn: Option<Connection>,
    /// The request has been written to the connection.
    sent: bool,
    raw: Vec<u8>,
    started_ms: u64,
}

struct Tab {
    url: Option<Url>,
    title: String,
    doc: Option<Document>,
    layout: Layout,
    styles: Vec<css::Style>,
    sheets: Vec<String>,
    scroll: i32,
    layout_width: i32,
    history: Vec<(String, i32)>,
    position: usize,
    fetch: Option<Fetch>,
    queued_sheets: Vec<Url>,
    fields: BTreeMap<usize, FieldState>,
    focus: Option<usize>,
    status: String,
    failed: bool,
    /// The page arrived over a TLS connection whose certificate verified.
    secure: bool,
}

impl Tab {
    fn new() -> Tab {
        Tab {
            url: None,
            title: String::from("New Tab"),
            doc: None,
            layout: Layout::default(),
            styles: Vec::new(),
            sheets: Vec::new(),
            scroll: 0,
            layout_width: 0,
            history: Vec::new(),
            position: 0,
            fetch: None,
            queued_sheets: Vec::new(),
            fields: BTreeMap::new(),
            focus: None,
            status: String::new(),
            failed: false,
            secure: false,
        }
    }

    fn relayout(&mut self, width: i32) {
        let Some(doc) = &self.doc else { return };
        let mut author: Vec<Vec<css::Rule>> = doc.style_sheets().iter().map(|s| css::parse_stylesheet(s, width as f32)).collect();
        author.extend(self.sheets.iter().map(|s| css::parse_stylesheet(s, width as f32)));
        self.styles = css::compute_styles(doc, &author, width as f32);
        self.layout = layout::layout(doc, &self.styles, width);
        self.layout_width = width;
    }

    fn max_scroll(&self, page_h: i32) -> i32 {
        (self.layout.height + 16 - page_h).max(0)
    }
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
    pointer: Point,
    chrome_hover: Option<usize>,
    /// TLS configuration, built on the first https load.
    tls: Option<TlsContext>,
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
        "<html><head><title>Tiger Browser</title><style>body{{background:#f6f6f8;color:#222;font-family:sans-serif}} .wrap{{max-width:640px;margin:40px auto;padding:0 16px}} h1{{font-size:34px;margin-bottom:4px}} .u{{color:#777;font-size:12px}} .cols{{display:flex;gap:24px}} .cols div{{flex:1;background:#fff;border:1px solid #d8d8de;padding:12px}} h2{{font-size:16px;margin-top:0}} ul{{padding-left:18px}}</style></head><body><div class=wrap><h1>Tiger Browser</h1><p class=u>Type an address in the bar above. Pages load over HTTP; HTTPS is not available yet.</p><div class=cols><div><h2>Bookmarks</h2><ul>{marks}</ul></div><div><h2>Recently visited</h2><ul>{recent}</ul></div></div><p class=u>Shortcuts: Ctrl+T new tab, Ctrl+W close tab, Ctrl+L address bar, Ctrl+D bookmark, Alt+Left/Right back and forward, F5 reload.</p></div></body></html>"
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
            pointer: Point::new(0, 0),
            chrome_hover: None,
            tls: None,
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
        for (domain, name, value) in self.cookies.entries() {
            if !value.contains(['\t', '\n']) && !name.contains(['\t', '\n']) {
                text.push_str(&format!("C\t{domain}\t{name}\t{value}\n"));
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
        let now = 0;
        let tab = self.tab();
        tab.queued_sheets.clear();
        tab.fetch = None;
        tab.failed = false;
        match url.scheme.as_str() {
            "about" | "file" => {
                self.finish_local(url, push_history);
            }
            _ => {
                let tab = self.tab();
                tab.status = format!("Connecting to {}...", url.host);
                tab.fetch = Some(Fetch {
                    url: url.clone(),
                    body,
                    purpose: Purpose::Page { push_history },
                    redirects,
                    conn: None,
                    sent: false,
                    raw: Vec::new(),
                    started_ms: now,
                });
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

    /// Displays `html` as the current page of the active tab.
    fn show_html(&mut self, url: Url, html: &str, push_history: bool) {
        let width = self.page_width();
        let doc = html::parse(html);
        let title = doc.title();
        let fragment = url.fragment.clone();
        let text = url.to_text();
        let (host_title, queued) = {
            let mut sheets: Vec<Url> = Vec::new();
            for i in 0..doc.nodes.len() {
                if doc.tag(i) == Some("link")
                    && doc.attr(i, "rel").is_some_and(|r| r.to_ascii_lowercase().split_whitespace().any(|t| t == "stylesheet"))
                {
                    if let Some(href) = doc.attr(i, "href").and_then(|h| url.join(h)) {
                        if matches!(href.scheme.as_str(), "http" | "https" | "file") && Self::may_open(&url, &href) && sheets.len() < 6 {
                            sheets.push(href);
                        }
                    }
                }
            }
            (if title.is_empty() { text.clone() } else { title.clone() }, sheets)
        };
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
        {
            let tab = &mut self.tabs[at_tab];
            tab.doc = Some(doc);
            tab.sheets.clear();
            tab.fields = fields;
            tab.focus = None;
            tab.title = host_title.clone();
            tab.secure = url.scheme == "https";
            tab.url = Some(url.clone());
            tab.scroll = 0;
            tab.queued_sheets = queued;
            tab.status = String::new();
            if push_history {
                tab.history.truncate(tab.position + usize::from(!tab.history.is_empty()));
                tab.history.push((text.clone(), 0));
                tab.position = tab.history.len() - 1;
            } else if let Some(entry) = tab.history.get_mut(tab.position) {
                entry.0 = text.clone();
            }
            tab.relayout(width);
        }
        {
            let tab = &self.tabs[at_tab];
            crate::log::info!(
                "browser",
                "loaded {text} title={host_title:?} nodes={} items={} links={} height={}",
                tab.doc.as_ref().map_or(0, |d| d.nodes.len()),
                tab.layout.items.len(),
                tab.layout.links.len(),
                tab.layout.height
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
            self.save_profile();
        }
        self.pump_sheets();
    }

    fn scroll_to_anchor(&mut self, fragment: &str) {
        let page_h = self.page_height();
        let tab = self.tab();
        if let Some((_, y)) = tab.layout.anchors.iter().find(|(id, _)| id == fragment) {
            tab.scroll = (*y).clamp(0, tab.max_scroll(page_h));
        }
    }

    /// Starts fetching the next queued stylesheet if the tab is idle.
    fn pump_sheets(&mut self) {
        let tab = self.tab();
        if tab.fetch.is_some() || tab.queued_sheets.is_empty() {
            return;
        }
        let url = tab.queued_sheets.remove(0);
        if url.scheme == "file" {
            if let Ok(bytes) = crate::fs::with(|fs| fs.read_file(url.path_only())) {
                let width = self.page_width();
                let tab = self.tab();
                tab.sheets.push(String::from_utf8_lossy(&bytes).into_owned());
                tab.relayout(width);
            }
            self.pump_sheets();
            return;
        }
        tab.fetch =
            Some(Fetch { url, body: None, purpose: Purpose::Sheet, redirects: 0, conn: None, sent: false, raw: Vec::new(), started_ms: 0 });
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

    fn drive_fetch(&mut self, now_ms: u64) -> bool {
        let at = self.active.min(self.tabs.len() - 1);
        // Take the fetch out so the rest of `self` stays usable.
        let Some(mut fetch) = self.tabs[at].fetch.take() else { return false };
        if fetch.started_ms == 0 {
            fetch.started_ms = now_ms.max(1);
        }
        let mut changed = false;
        if fetch.conn.is_none() {
            let secure = fetch.url.scheme == "https";
            if secure && self.tls.is_none() {
                match TlsContext::load() {
                    Ok(context) => {
                        crate::log::info!(
                            "browser",
                            "tls: ready, {} installed root(s) besides the built-in list",
                            context.roots_installed()
                        );
                        self.tls = Some(context);
                    }
                    Err(error) => {
                        self.fail(at, fetch, &error);
                        return true;
                    }
                }
            }
            match Connection::begin(&fetch.url.host, fetch.url.port, if secure { self.tls.as_ref() } else { None }) {
                Ok(conn) => {
                    fetch.conn = Some(conn);
                    self.tabs[at].status = format!("Connecting to {}...", fetch.url.host);
                    changed = true;
                }
                Err(error) => {
                    self.fail(at, fetch, &error);
                    return true;
                }
            }
        }
        if !fetch.sent {
            let ready = fetch.conn.as_mut().map_or(Ok(false), Connection::connected);
            match ready {
                Ok(true) => {
                    let cookies = self.cookies.header_for(&fetch.url.host);
                    let request = http::build_request(&fetch.url, &cookies, fetch.body.as_ref().map(|(t, b)| (t.as_str(), b.as_slice())));
                    let sent = fetch.conn.as_mut().map_or(Err(String::from("not connected")), |conn| conn.send_all(&request));
                    if let Err(error) = sent {
                        self.fail(at, fetch, &error);
                        return true;
                    }
                    fetch.sent = true;
                    self.tabs[at].status = format!("Waiting for {}...", fetch.url.host);
                    changed = true;
                }
                Ok(false) => {
                    if now_ms.saturating_sub(fetch.started_ms) > CONNECT_TIMEOUT_MS {
                        self.fail(at, fetch, "The server did not accept the connection in time");
                        return true;
                    }
                    self.tabs[at].fetch = Some(fetch);
                    return changed;
                }
                Err(error) => {
                    self.fail(at, fetch, &error);
                    return true;
                }
            }
        }
        let mut closed = false;
        if let Some(conn) = fetch.conn.as_mut() {
            let mut buffer = [0u8; 4096];
            for _ in 0..64 {
                match conn.recv(&mut buffer) {
                    Ok(Recv::Data(n)) => {
                        fetch.raw.extend_from_slice(&buffer[..n]);
                        changed = true;
                        if fetch.raw.len() > http::MAX_RESPONSE {
                            self.fail(at, fetch, "The response is larger than the browser accepts");
                            return true;
                        }
                    }
                    Ok(Recv::Pending) => break,
                    Ok(Recv::Closed) => {
                        closed = true;
                        break;
                    }
                    Err(error) => {
                        self.fail(at, fetch, &error);
                        return true;
                    }
                }
            }
        }
        match http::parse_response(&fetch.raw, closed) {
            Ok(Some(response)) => {
                self.complete(at, fetch, response);
                return true;
            }
            Ok(None) => {}
            Err(error) => {
                self.fail(at, fetch, error);
                return true;
            }
        }
        if now_ms.saturating_sub(fetch.started_ms) > LOAD_TIMEOUT_MS {
            self.fail(at, fetch, "The server took too long to answer");
            return true;
        }
        if !fetch.raw.is_empty() {
            self.tabs[at].status = format!("Loading {}... {} KiB", fetch.url.host, fetch.raw.len() / 1024);
        }
        self.tabs[at].fetch = Some(fetch);
        changed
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
                        "Tiger Browser will not load a page whose identity it cannot verify, and there is no way to bypass this check.",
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
                self.tabs[at].status = format!("A stylesheet could not be loaded: {error}");
                let saved = self.active;
                self.active = at;
                self.pump_sheets();
                self.active = saved;
            }
        }
    }

    fn complete(&mut self, at: usize, fetch: Fetch, response: Response) {
        for cookie in response.set_cookies() {
            self.cookies.store(&fetch.url.host, cookie);
        }
        if !self.cookies.entries().is_empty() {
            self.save_profile();
        }
        let saved = self.active;
        self.active = at;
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
                        let tab = self.tab();
                        tab.queued_sheets.insert(0, next);
                        self.pump_sheets();
                    }
                }
                self.active = saved;
                return;
            }
        }
        match fetch.purpose {
            Purpose::Sheet => {
                if response.status == 200 {
                    let width = self.page_width();
                    let text = String::from_utf8_lossy(&response.body).into_owned();
                    let tab = self.tab();
                    tab.sheets.push(text);
                    tab.relayout(width);
                }
                self.pump_sheets();
            }
            Purpose::Page { push_history } => {
                let kind = response.header("content-type").unwrap_or("text/html").to_ascii_lowercase();
                let text = String::from_utf8_lossy(&response.body).into_owned();
                let html = if response.status >= 400 && response.body.is_empty() {
                    message_page(
                        &format!("Error {}", response.status),
                        &format!("{} answered with status {}.", fetch.url.to_text(), response.status),
                        "The page may have moved or may not exist.",
                    )
                } else if kind.contains("html") || kind.contains("xml") && text.contains("<html") {
                    text
                } else if kind.starts_with("text/") || kind.contains("json") || kind.contains("javascript") || kind.contains("xml") {
                    plain_text_page(&text)
                } else {
                    message_page(
                        "This file type cannot be displayed",
                        &format!("{} is {} ({} bytes).", fetch.url.to_text(), kind.split(';').next().unwrap_or(&kind), response.body.len()),
                        "Images, downloads and other media are not supported yet.",
                    )
                };
                self.show_html(fetch.url, &html, push_history);
            }
        }
        self.active = saved;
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
            }
            PointerKind::Scroll(notches) => {
                let page_h = self.page_height();
                let tab = self.tab();
                tab.scroll = (tab.scroll - notches * 56).clamp(0, tab.max_scroll(page_h));
                ctx.invalidate();
            }
            PointerKind::ButtonDown(Button::Left) => {
                self.click(p, ctx);
                ctx.invalidate();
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
        self.tab().focus = None;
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

    fn key_event(&mut self, key: &tiger_input::KeyEvent, ctx: &mut AppCtx) {
        if !key.pressed {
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
                Key::R => {
                    self.reload();
                    ctx.invalidate();
                    return;
                }
                Key::Tab => {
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
            let was_loading = self.tab().fetch.is_some();
            if was_loading {
                self.tab().fetch = None;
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
        if let Some(node) = self.tab().focus {
            if self.edit_field(node, key) {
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

    fn edit_address(&mut self, key: &tiger_input::KeyEvent) {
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
    fn edit_field(&mut self, node: usize, key: &tiger_input::KeyEvent) -> bool {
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
        for item in &tab.layout.items {
            let bounds = match item {
                Item::Rect { rect, .. } | Item::Frame { rect, .. } | Item::Image { rect, .. } | Item::Field { rect, .. } => *rect,
                Item::Text { x, y, face, .. } => Rect::new(*x, *y, 4000, face.line_height),
            };
            let top = bounds.y + oy;
            if top > page.bottom() || top + bounds.h < page.y {
                continue;
            }
            match item {
                Item::Rect { rect, color } => view.fill_rect(rect.translate(0, oy), *color),
                Item::Frame { rect, widths, color } => {
                    let r = rect.translate(0, oy);
                    view.fill_rect(Rect::new(r.x, r.y, r.w, widths[0]), *color);
                    view.fill_rect(Rect::new(r.right() - widths[1], r.y, widths[1], r.h), *color);
                    view.fill_rect(Rect::new(r.x, r.bottom() - widths[2], r.w, widths[2]), *color);
                    view.fill_rect(Rect::new(r.x, r.y, widths[3], r.h), *color);
                }
                Item::Text { x, y, text, face, color, underline } => {
                    let end = view.draw_text(face, Point::new(*x, *y + oy), text, *color);
                    if *underline {
                        view.hline(*x, *y + oy + face.ascent + 2, end - *x, *color);
                    }
                }
                Item::Image { rect, alt } => {
                    let r = rect.translate(0, oy);
                    view.fill_rect(r, Color::hex(0xEEEEF2));
                    view.stroke_rect(r, 1, Color::hex(0xBBBBC4));
                    if !alt.is_empty() {
                        view.draw_text_in(Fonts::SMALL, r.inset_xy(4, 0), Align::Left, alt, Color::hex(0x666670));
                    }
                }
                Item::Field { rect, node } => {
                    let r = rect.translate(0, oy);
                    paint_field(&mut view, tab, *node, r, tab.focus == Some(*node), theme);
                }
            }
        }
        // Scrollbar.
        let track = Rect::new(self.size.w - SCROLLBAR, page.y, SCROLLBAR, page.h);
        canvas.fill_rect(track, palette::SURFACE_SUNKEN);
        let total = (tab.layout.height + 16).max(page.h);
        if total > page.h {
            let thumb_h = (page.h * page.h / total).max(24);
            let thumb_y = page.y + (page.h - thumb_h) * tab.scroll / (total - page.h).max(1);
            canvas.fill_rounded_rect(Rect::new(track.x + 2, thumb_y, SCROLLBAR - 4, thumb_h), 3, palette::BORDER_STRONG);
        }
    }

    fn paint_chrome(&mut self, canvas: &mut Canvas, theme: &Theme) {
        let size = canvas.size();
        canvas.fill_rect(Rect::new(0, 0, size.w, TAB_BAR), palette::SURFACE_SUNKEN);
        canvas.fill_rect(Rect::new(0, TAB_BAR, size.w, NAV_BAR), palette::SURFACE_RAISED);
        canvas.hline(0, CHROME - 1, size.w, palette::BORDER);
        for index in 0..self.tabs.len() {
            let rect = self.tab_rect(index);
            let active = index == self.active;
            let hover = self.chrome_hover == Some(100 + index);
            canvas.fill_rounded_rect(
                rect,
                6,
                if active {
                    palette::SURFACE_RAISED
                } else if hover {
                    palette::SURFACE_HOVER
                } else {
                    palette::SURFACE_SUNKEN
                },
            );
            if active {
                canvas.fill_rect(Rect::new(rect.x + 6, rect.y, rect.w - 12, 2), theme.accent);
            }
            let title = if self.tabs[index].fetch.is_some() {
                format!("Loading {}", self.tabs[index].title)
            } else {
                self.tabs[index].title.clone()
            };
            canvas.draw_text_in(
                Fonts::SMALL,
                Rect::new(rect.x + 10, rect.y, rect.w - 36, rect.h),
                Align::Left,
                &title,
                if active { palette::TEXT } else { palette::TEXT_DIM },
            );
            let x = Rect::new(rect.right() - 20, rect.y + 6, 14, 14);
            canvas.line(Point::new(x.x + 3, x.y + 3), Point::new(x.right() - 3, x.bottom() - 3), palette::TEXT_DIM);
            canvas.line(Point::new(x.right() - 3, x.y + 3), Point::new(x.x + 3, x.bottom() - 3), palette::TEXT_DIM);
        }
        let plus = self.plus_rect();
        let hover = self.chrome_hover == Some(200);
        canvas.fill_rounded_rect(plus, 6, if hover { palette::SURFACE_HOVER } else { palette::SURFACE_SUNKEN });
        canvas.hline(plus.x + 7, plus.y + 12, 10, palette::TEXT);
        canvas.vline(plus.x + 12, plus.y + 7, 10, palette::TEXT);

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
                canvas.fill_rounded_rect(rect.inset(1), 6, if hover { palette::SURFACE_HOVER } else { palette::SURFACE_RAISED });
                let color = if enabled { palette::TEXT } else { palette::TEXT_FAINT };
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
            canvas.fill_rounded_rect(lock, 2, palette::SUCCESS);
            canvas.line(Point::new(lock.x + 2, lock.y), Point::new(lock.x + 2, lock.y - 4), palette::SUCCESS);
            canvas.line(Point::new(lock.right() - 3, lock.y), Point::new(lock.right() - 3, lock.y - 4), palette::SUCCESS);
            canvas.hline(lock.x + 2, lock.y - 5, lock.w - 4, palette::SUCCESS);
        }
        let star = self.star_rect();
        let marked = tab.url.as_ref().is_some_and(|u| self.bookmarks.iter().any(|(b, _)| *b == u.without_fragment()));
        let hover = self.chrome_hover == Some(4);
        canvas.fill_rounded_rect(star, 6, if hover { palette::SURFACE_HOVER } else { palette::SURFACE_RAISED });
        let color = if marked { theme.accent } else { palette::TEXT_DIM };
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
        canvas.fill_rect(bar, palette::SURFACE_RAISED);
        canvas.hline(0, bar.y, size.w, palette::BORDER);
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
        canvas.draw_text_in(Fonts::CAPTION, bar.inset_xy(10, 0), Align::Left, &text, palette::TEXT_DIM);
    }
}

fn paint_field(c: &mut Canvas, tab: &Tab, node: usize, r: Rect, focused: bool, theme: &Theme) {
    let Some(doc) = &tab.doc else { return };
    let state = tab.fields.get(&node).cloned().unwrap_or_default();
    let tag = doc.tag(node).unwrap_or("");
    let kind = doc.attr(node, "type").unwrap_or("text").to_ascii_lowercase();
    let border = if focused { theme.accent } else { Color::hex(0x767676) };
    let ink = Color::hex(0x1B1B1F);
    match (tag, kind.as_str()) {
        ("input", "checkbox") => {
            c.fill_rect(r, Color::WHITE);
            c.stroke_rect(r, 1, border);
            if state.checked {
                c.line(Point::new(r.x + 3, r.y + 8), Point::new(r.x + 6, r.y + 12), ink);
                c.line(Point::new(r.x + 6, r.y + 12), Point::new(r.right() - 3, r.y + 3), ink);
            }
        }
        ("input", "radio") => {
            c.fill_rounded_rect(r, r.w / 2, border);
            c.fill_rounded_rect(r.inset(1), r.w / 2, Color::WHITE);
            if state.checked {
                c.fill_rounded_rect(r.inset(4), r.w / 2, ink);
            }
        }
        ("input", "submit" | "button" | "reset") | ("button", _) => {
            c.fill_rounded_rect(r, 4, Color::hex(0xEFEFF3));
            c.stroke_rounded_rect(r, 4, 1, border);
            let label = if tag == "button" {
                doc.text_content(node).split_whitespace().collect::<Vec<_>>().join(" ")
            } else {
                String::from(doc.attr(node, "value").unwrap_or(if kind == "reset" { "Reset" } else { "Submit" }))
            };
            c.draw_text_in(Fonts::BODY, r, Align::Center, &label, ink);
        }
        ("select", _) => {
            c.fill_rounded_rect(r, 4, Color::WHITE);
            c.stroke_rounded_rect(r, 4, 1, border);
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
            c.fill_rect(r, Color::WHITE);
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
            c.fill_rect(r, Color::WHITE);
            c.stroke_rect(r, 1, border);
            let shown: String = if kind == "password" { state.value.chars().map(|_| '\u{2022}').collect() } else { state.value.clone() };
            let inner = r.inset_xy(6, 0);
            let mut view = c.clipped(inner);
            let baseline = r.y + (r.h + Fonts::BODY.cap_height()) / 2;
            if shown.is_empty() {
                let placeholder = doc.attr(node, "placeholder").unwrap_or("");
                view.draw_text_baseline(Fonts::BODY, inner.x, baseline, placeholder, Color::hex(0x8A8A94));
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
                if self.hover.take().is_some() || self.chrome_hover.take().is_some() {
                    ctx.invalidate();
                }
            }
            AppEvent::Resized(size) => {
                self.size = *size;
                let width = self.page_width();
                let page_h = self.page_height();
                let tab = self.tab();
                tab.relayout(width);
                tab.scroll = tab.scroll.clamp(0, tab.max_scroll(page_h));
                ctx.invalidate();
            }
            // The active tab is driven here; others continue when brought to the front.
            AppEvent::Tick if self.drive_fetch(ctx.now_ms) => ctx.invalidate(),
            _ => {}
        }
    }

    fn take_notice(&mut self) -> Option<(String, String)> {
        self.notice.take()
    }

    fn tick_interval_ms(&self) -> Option<u64> {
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
        let width = self.page_width();
        let page_h = self.page_height();
        {
            let tab = self.tab();
            if tab.doc.is_some() && tab.layout_width != width {
                tab.relayout(width);
                tab.scroll = tab.scroll.clamp(0, tab.max_scroll(page_h));
            }
        }
        canvas.clear(palette::SURFACE);
        self.paint_page(canvas, ctx.theme);
        self.paint_chrome(canvas, ctx.theme);
        self.paint_status(canvas);
        let _ = icons::AppIcon::Browser;
    }
}

/// Host-side hostile-input tests. This module is compiled by the userspace
/// `tiger-client-apps` test target (which includes this file with `#[path]`),
/// so it runs under `cargo xtask test` even though the kernel binary itself has
/// `test = false`.
#[cfg(test)]
mod hostile_input_tests {
    use super::{css, html, http, layout, url};
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;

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
        let layout = layout::layout(&doc, &styles, 640);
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
}
