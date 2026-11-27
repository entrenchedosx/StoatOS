//! The genuine JavaScript boundary for a document.
//!
//! The browser never interprets JavaScript itself. It writes the page's scripts,
//! in document order, into a small driver, launches the pinned SpiderMonkey
//! shell as a separate process, and applies the protocol lines it prints. The
//! shell stores no page state between documents: every document gets a fresh
//! process, and the browser owns the live DOM that mutations are applied to.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sha2::{Digest, Sha256};

use super::html::{Document, NodeKind};
use super::url::Url;

/// Installed by the user (or by a test image's data disk); never part of the
/// 128 MiB boot module. Keep this path in docs/BROWSER.md in sync.
pub const HELPER_PATH: &str = "/home/tiger/.tiger-browser/js";
/// Temporary driver written for each document. It contains page source only,
/// never a cached result, and is overwritten before every launch.
pub const DRIVER_PATH: &str = "/home/tiger/.tiger-js-run.js";
/// SHA-256 of the stripped static shell used for the integration pass. A
/// mismatch is refused rather than executing an unexpected binary.
pub const HELPER_SHA256: [u8; 32] = [
    0x75, 0x02, 0x49, 0xa6, 0xa0, 0x8d, 0x71, 0xc5, 0x32, 0x6e, 0x47, 0xb9, 0x69, 0x96, 0xc3, 0x3c, 0x95, 0xff, 0x5d,
    0xce, 0x59, 0x44, 0x70, 0x8b, 0x67, 0x87, 0x3c, 0x44, 0x77, 0xdf, 0x75, 0xcf,
];
pub const TIMEOUT_MS: u64 = 30_000;
const MAX_DRIVER_BYTES: usize = 1_500_000;
const MAX_NODES: usize = 4_000;

/// One `<script>` in page order. `src` is set for an external script; `text`
/// stays `None` until the browser has fetched it (or reports failure).
#[derive(Clone, Debug)]
pub struct Script {
    pub inline: Option<String>,
    pub src: Option<Url>,
    pub key: String,
    pub text: Option<String>,
    pub failed: bool,
}

impl Script {
    pub fn ready(&self) -> Option<&str> {
        self.inline.as_deref().or(self.text.as_deref())
    }
}

/// Collects scripts in document order and the unique external URLs to fetch.
pub fn collect(doc: &Document, base: &Url) -> (Vec<Script>, Vec<Url>) {
    let mut scripts = Vec::new();
    let mut queued = Vec::new();
    let mut seen = Vec::new();
    for index in 0..doc.nodes.len() {
        if doc.tag(index) != Some("script") {
            continue;
        }
        if let Some(src) = doc.attr(index, "src") {
            let Some(url) = base.join(src) else { continue };
            if !matches!(url.scheme.as_str(), "http" | "https") {
                continue;
            }
            let key = url.without_fragment();
            if seen.len() < 16 && !seen.iter().any(|have| have == &key) {
                seen.push(key.clone());
                queued.push(url.clone());
            }
            if scripts.len() < 32 {
                scripts.push(Script { inline: None, src: Some(url), key, text: None, failed: false });
            }
        } else {
            let text = doc.text_content(index);
            if !text.trim().is_empty() && scripts.len() < 32 {
                scripts.push(Script { inline: Some(text), src: None, key: String::new(), text: None, failed: false });
            }
        }
    }
    (scripts, queued)
}

fn js_string(value: &str, out: &mut String) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Generates the JavaScript driver. It contains the page's scripts verbatim, so
/// this is the code SpiderMonkey actually parses and executes; the surrounding
/// shim only exposes the documented DOM subset and the protocol emitter.
pub fn driver(doc: &Document, scripts: &[Script]) -> Result<String, String> {
    let mut out = String::new();
    out.push_str("/* TigerOS document driver: generated, not a cached page result. */\n");
    out.push_str("(function(){\n");
    out.push_str("var __body = ");
    out.push_str(&doc.find_tag("body").unwrap_or(0).to_string());
    out.push_str(";\nvar __nodes = [\n");
    let count = doc.nodes.len().min(MAX_NODES);
    for index in 0..count {
        let parent = doc.nodes[index].parent.map_or(-1i64, |p| p as i64);
        out.push('[');
        out.push_str(&index.to_string());
        out.push(',');
        out.push_str(&parent.to_string());
        out.push(',');
        match &doc.nodes[index].kind {
            NodeKind::Text(text) => {
                out.push_str("\"#text\",{},");
                js_string(text, &mut out);
            }
            NodeKind::Element { tag, attrs } => {
                js_string(tag, &mut out);
                out.push_str(",{");
                for (at, (name, value)) in attrs.iter().enumerate() {
                    if at > 0 {
                        out.push(',');
                    }
                    js_string(name, &mut out);
                    out.push(':');
                    js_string(value, &mut out);
                }
                out.push_str("},\"\"");
            }
        }
        out.push_str("],\n");
    }
    out.push_str("];\n");

    out.push_str(
        r##"
var __byId = Object.create(null);
var __next = 1;
var __max = 0;
function __hex(s) {
  s = String(s == null ? "" : s);
  var e = encodeURIComponent(s), o = "";
  for (var i = 0; i < e.length; i++) {
    // encodeURIComponent percent-escapes '#' and other punctuation; the wire
    // format is raw UTF-8 bytes, so expand those escapes back to hex bytes.
    if (e.charAt(i) === "%") { o += e.substr(i + 1, 2); i += 2; continue; }
    var h = e.charCodeAt(i).toString(16);
    o += h.length < 2 ? "0" + h : h;
  }
  return o;
}
function __emit(kind) {
  var line = "__TB|" + kind;
  for (var i = 1; i < arguments.length; i++) line += "|" + arguments[i];
  print(line);
}
function __make(id, parent, tag, attrs, text) {
  var n = {id: String(id), parent: parent == null || parent < 0 ? null : String(parent),
           tag: String(tag), attrs: attrs || {}, children: [], text: text || "", created: false};
  __byId[n.id] = n;
  return n;
}
for (var __i = 0; __i < __nodes.length; __i++) {
  var __row = __nodes[__i];
  __make(__row[0], __row[1], __row[2], __row[3], __row[4]);
}
for (var __i = 0; __i < __nodes.length; __i++) {
  var __n = __byId[String(__nodes[__i][0])];
  if (__n.parent !== null && __byId[__n.parent]) __byId[__n.parent].children.push(__n);
}
__max = __nodes.length;
function __node(id) { return __byId[String(id)]; }
function __attr(node, name) { return Object.prototype.hasOwnProperty.call(node.attrs, name) ? node.attrs[name] : null; }
function __setAttr(node, name, value, report) {
  node.attrs[name] = String(value);
  if (report !== false) __emit("ATTR", node.id, __hex(name), __hex(value));
}
function __removeNode(node) {
  if (!node || !node.parent) return false;
  var p = __byId[node.parent];
  if (p) for (var i = 0; i < p.children.length; i++) if (p.children[i] === node) { p.children.splice(i, 1); break; }
  node.parent = null;
  __emit("REMOVE", node.id);
  return true;
}
function __append(parent, child, before) {
  if (!parent || !child) return child;
  if (child.parent) __removeNode(child);
  var at = parent.children.length;
  if (before) for (var i = 0; i < parent.children.length; i++) if (parent.children[i] === before) { at = i; break; }
  parent.children.splice(at, 0, child);
  child.parent = parent.id;
  if (before) __emit("INSERT", parent.id, before.id, child.id);
  else __emit("APPEND", parent.id, child.id);
  return child;
}
function __text(node) {
  if (!node) return "";
  if (node.tag === "#text") return node.text;
  var s = "";
  for (var i = 0; i < node.children.length; i++) s += __text(node.children[i]);
  return s;
}
function __setText(node, value) {
  if (!node) return;
  node.children = [];
  node.text = String(value);
  __emit("TEXT", node.id, __hex(value));
}
function __style(node) {
  var o = {};
  var props = ["width","height","color","background","backgroundColor","display","margin","padding","fontSize","fontWeight","border","left","top","right","bottom"];
  for (var i = 0; i < props.length; i++) {
    (function(p) {
      Object.defineProperty(o, p, {
        get: function() { var s = __attr(node, "style") || ""; var k = p === "backgroundColor" ? "background-color" : p; var at = s.lastIndexOf(k + ":"); return at < 0 ? "" : s.slice(at + k.length + 1).split(";")[0].trim(); },
        set: function(v) { var k = p === "backgroundColor" ? "background-color" : p; __emit("STYLE", node.id, k, __hex(v)); }
      });
    })(props[i]);
  }
  o.setProperty = function(k, v) { __emit("STYLE", node.id, String(k), __hex(v)); };
  o.removeProperty = function(k) { __emit("STYLE", node.id, String(k), __hex("")); };
  return o;
}
function __classList(node) {
  function get() { var c = __attr(node, "class"); return c ? String(c).split(/\s+/).filter(Boolean) : []; }
  function put(list) { __setAttr(node, "class", list.join(" ")); }
  return {
    contains: function(n) { return get().indexOf(String(n)) >= 0; },
    add: function(n) { var l = get(); n = String(n); if (l.indexOf(n) < 0) { l.push(n); put(l); __emit("CLASS", node.id, "add", __hex(n)); } },
    remove: function(n) { var l = get(); n = String(n); var at = l.indexOf(n); if (at >= 0) { l.splice(at, 1); put(l); __emit("CLASS", node.id, "remove", __hex(n)); } },
    toggle: function(n) { if (this.contains(n)) { this.remove(n); return false; } this.add(n); return true; }
  };
}
function __wrap(n) {
  if (!n) return null;
  if (n.wrapped) return n.wrapped;
  var w = {
    get id() { return __attr(n, "id") || ""; },
    set id(v) { __setAttr(n, "id", v); },
    get className() { return __attr(n, "class") || ""; },
    set className(v) { __setAttr(n, "class", v); },
    get tagName() { return n.tag === "#text" ? "#text" : n.tag.toUpperCase(); },
    get nodeName() { return this.tagName; },
    get textContent() { return __text(n); },
    set textContent(v) { __setText(n, v); },
    get innerText() { return __text(n); },
    set innerText(v) { __setText(n, v); },
    get parentNode() { return n.parent ? __wrap(__byId[n.parent]) : null; },
    get firstChild() { return n.children.length ? __wrap(n.children[0]) : null; },
    get children() { return n.children.map(function(c) { return __wrap(c); }); },
    appendChild: function(c) { return __wrap(__append(n, c && c.__raw)); },
    insertBefore: function(c, before) { return __wrap(__append(n, c && c.__raw, before && before.__raw)); },
    removeChild: function(c) { if (c && c.__raw) __removeNode(c.__raw); return c; },
    remove: function() { __removeNode(n); },
    setAttribute: function(k, v) { __setAttr(n, String(k), v); },
    getAttribute: function(k) { var v = __attr(n, String(k)); return v == null ? null : v; },
    hasAttribute: function(k) { return __attr(n, String(k)) != null; },
    removeAttribute: function(k) { delete n.attrs[String(k)]; __emit("ATTR", n.id, __hex(String(k)), __hex("")); },
    get classList() { return __classList(n); },
    get style() { return __style(n); },
    __raw: n
  };
  n.wrapped = w;
  return w;
}
function __lookup(sel) {
  sel = String(sel).trim();
  if (!sel) return null;
  var mode = "tag", value = sel;
  if (sel[0] === "#") { mode = "id"; value = sel.slice(1); }
  else if (sel[0] === ".") { mode = "class"; value = sel.slice(1); }
  else {
    var hash = sel.indexOf("#"), dot = sel.indexOf(".");
    if (hash > 0) { mode = "tag-id"; value = sel.slice(0, hash) + "\u0000" + sel.slice(hash + 1); }
    else if (dot > 0) { mode = "tag-class"; value = sel.slice(0, dot) + "\u0000" + sel.slice(dot + 1); }
  }
  for (var id in __byId) {
    var n = __byId[id];
    if (n.tag === "#text") continue;
    var ok = false;
    if (mode === "id") ok = __attr(n, "id") === value;
    else if (mode === "class") ok = (__attr(n, "class") || "").split(/\s+/).indexOf(value) >= 0;
    else if (mode === "tag") ok = n.tag === value.toLowerCase();
    else { var p = value.split("\u0000"); ok = n.tag === p[0].toLowerCase() && (mode === "tag-id" ? __attr(n, "id") === p[1] : (__attr(n, "class") || "").split(/\s+/).indexOf(p[1]) >= 0); }
    if (ok) return __wrap(n);
  }
  return null;
}
var document = {
  get body() { return __wrap(__byId[String(__body)]); },
  get documentElement() { for (var id in __byId) if (__byId[id].tag === "html") return __wrap(__byId[id]); return null; },
  getElementById: function(id) { for (var key in __byId) { var n = __byId[key]; if (n.tag !== "#text" && __attr(n, "id") === String(id)) return __wrap(n); } return null; },
  querySelector: function(sel) { return __lookup(sel); },
  querySelectorAll: function(sel) { var one = __lookup(sel); return one ? [one] : []; },
  createElement: function(tag) { var n = __make("n" + (__next++), null, String(tag).toLowerCase(), {}, ""); __emit("CREATE", n.id, n.tag, __hex("")); return __wrap(n); },
  createTextNode: function(text) { var n = __make("n" + (__next++), null, "#text", {}, String(text)); __emit("CREATE", n.id, "#text", __hex(text)); return __wrap(n); }
};
var console = {
  log: function() { var a = []; for (var i = 0; i < arguments.length; i++) a.push(String(arguments[i])); __emit("LOG", __hex(a.join(" "))); },
  error: function() { var a = []; for (var i = 0; i < arguments.length; i++) a.push(String(arguments[i])); __emit("ERR", __hex(a.join(" "))); }
};
var window = this;
window.document = document;
window.console = console;
function __error(e) { __emit("ERR", __hex(e && e.message ? e.message : String(e))); }
"##,
    );
    for script in scripts {
        let Some(source) = script.ready() else { continue };
        if out.len().saturating_add(source.len()) > MAX_DRIVER_BYTES {
            return Err(String::from("page scripts exceed the document driver limit"));
        }
        out.push_str("\ntry {\n");
        out.push_str(source);
        out.push_str("\n} catch (__e) { __error(__e); }\n");
    }
    out.push_str("__emit(\"DONE\", \"\");\n})();\n");
    if out.len() > MAX_DRIVER_BYTES {
        return Err(String::from("page scripts exceed the document driver limit"));
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Log(String),
    Error(String),
    Create { id: String, tag: String, text: String },
    Append { parent: String, child: String },
    Insert { parent: String, reference: String, child: String },
    Text { id: String, text: String },
    Attr { id: String, name: String, value: String },
    Style { id: String, name: String, value: String },
    Class { id: String, action: String, name: String },
    Remove { id: String },
    Done,
}

fn unhex(value: &str) -> String {
    let bytes = value.as_bytes();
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

pub fn parse(line: &str) -> Option<Op> {
    let rest = line.strip_prefix("__TB|")?;
    let mut parts = rest.split('|');
    let kind = parts.next()?;
    let arg = |parts: &mut core::str::Split<'_, char>| parts.next().unwrap_or("").to_string();
    Some(match kind {
        "LOG" => Op::Log(unhex(parts.next().unwrap_or(""))),
        "ERR" => Op::Error(unhex(parts.next().unwrap_or(""))),
        "CREATE" => Op::Create { id: arg(&mut parts), tag: arg(&mut parts), text: unhex(parts.next().unwrap_or("")) },
        "APPEND" => Op::Append { parent: arg(&mut parts), child: arg(&mut parts) },
        "INSERT" => Op::Insert { parent: arg(&mut parts), reference: arg(&mut parts), child: arg(&mut parts) },
        "TEXT" => Op::Text { id: arg(&mut parts), text: unhex(parts.next().unwrap_or("")) },
        "ATTR" => Op::Attr { id: arg(&mut parts), name: unhex(parts.next().unwrap_or("")), value: unhex(parts.next().unwrap_or("")) },
        "STYLE" => Op::Style { id: arg(&mut parts), name: arg(&mut parts), value: unhex(parts.next().unwrap_or("")) },
        "CLASS" => Op::Class { id: arg(&mut parts), action: arg(&mut parts), name: unhex(parts.next().unwrap_or("")) },
        "REMOVE" => Op::Remove { id: arg(&mut parts) },
        "DONE" => Op::Done,
        _ => return None,
    })
}

/// A live shell process and the protocol text it has produced but not yet
/// delivered. Only the browser's event loop reads it; waiting never blocks the
/// UI thread.
pub struct Session {
    job: crate::process::Job,
    buffer: String,
    started_ms: u64,
    pub exited: bool,
}

impl Session {
    pub fn start(source: &str) -> Result<Session, String> {
        crate::log::info!("browser", "js helper read start path={HELPER_PATH}");
        let started = crate::time::uptime_ms();
        let info = tiger_rt::stat(HELPER_PATH).map_err(|error| format!("SpiderMonkey helper is not installed at {HELPER_PATH}: {error:?}"))?;
        crate::log::info!("browser", "js helper stat size={} allocating", info.size);
        let mut bytes = alloc::vec![0u8; info.size as usize];
        crate::log::info!("browser", "js helper buffer allocated in {} ms; reading", crate::time::uptime_ms().saturating_sub(started));
        let read = tiger_rt::read_file(HELPER_PATH, &mut bytes).map_err(|error| format!("SpiderMonkey helper read failed: {error:?}"))?;
        if read > bytes.len() {
            return Err(String::from("SpiderMonkey helper read overflow"));
        }
        bytes.truncate(read);
        crate::log::info!("browser", "js helper read {} bytes in {} ms; hashing", bytes.len(), crate::time::uptime_ms().saturating_sub(started));
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        crate::log::info!("browser", "js helper hash done in {} ms", crate::time::uptime_ms().saturating_sub(started));
        if digest != HELPER_SHA256 {
            return Err(String::from("SpiderMonkey helper integrity check failed (SHA-256 mismatch)"));
        }
        crate::log::info!("browser", "js helper sha256 verified; writing driver");
        crate::fs::with(|fs| fs.write_file(DRIVER_PATH, source.as_bytes()))
            .map_err(|error| format!("cannot write the JavaScript driver: {error}"))?;
        crate::log::info!("browser", "js driver written {} bytes; spawning helper", source.len());
        let stage = tiger_util::exec::Stage {
            path: String::from(HELPER_PATH),
            args: alloc::vec![String::from(HELPER_PATH), String::from(DRIVER_PATH)],
        };
        let job = crate::process::start_job(&[stage], "/home/tiger", None, &[])?;
        Ok(Session { job, buffer: String::new(), started_ms: crate::time::uptime_ms(), exited: false })
    }

    /// Reads available protocol lines. Returns operations and whether the
    /// helper has closed standard output. The caller must not call this after
    /// it returns `true`.
    pub fn drain(&mut self) -> (Vec<Op>, bool) {
        let mut bytes = Vec::new();
        let ended = self.job.read(&mut bytes, 32 * 1024);
        if !bytes.is_empty() {
            self.buffer.push_str(&String::from_utf8_lossy(&bytes));
        }
        let mut ops = Vec::new();
        while let Some(at) = self.buffer.find('\n') {
            let line: String = self.buffer.drain(..=at).collect();
            if let Some(op) = parse(line.trim_end_matches(['\r', '\n'])) {
                ops.push(op);
            }
        }
        if ended {
            self.exited = true;
            if let Some(op) = parse(self.buffer.trim_end_matches(['\r', '\n'])) {
                ops.push(op);
            }
            self.buffer.clear();
        }
        (ops, ended)
    }

    pub fn timed_out(&self) -> bool {
        !self.exited && crate::time::uptime_ms().saturating_sub(self.started_ms) > TIMEOUT_MS
    }

    pub fn finish(self) -> crate::process::JobEnd {
        self.job.finish()
    }

    pub fn kill(mut self) -> crate::process::JobEnd {
        self.job.kill();
        self.job.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_contains_page_code_and_protocol() {
        let doc = super::super::html::parse("<body><div id=x>before</div><script>console.log('hi')</script></body>");
        let (scripts, _) = collect(&doc, &Url::parse("http://example.com/").expect("url"));
        let source = driver(&doc, &scripts).expect("driver");
        assert!(source.contains("console.log('hi')"));
        assert!(source.contains("\"#text\""));
        assert!(source.contains("__TB|"));
    }

    #[test]
    fn protocol_parses_hex_text_and_ignores_noise() {
        assert_eq!(parse("__TB|LOG|6869"), Some(Op::Log(String::from("hi"))));
        assert_eq!(
            parse("__TB|STYLE|3|color|23666630303030"),
            Some(Op::Style { id: String::from("3"), name: String::from("color"), value: String::from("#ff0000") })
        );
        assert_eq!(parse("warning: something"), None);
        assert_eq!(parse("__TB|DONE|"), Some(Op::Done));
    }
}
